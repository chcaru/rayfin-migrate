use rfm_bounded::budget::{Budget, Spent};
use rfm_ir::Severity;
use rfm_ir::data_app::{
    AccessType, DataMode, FilterTerm, Handler, KeyMatch, NavItem, NavStep, ObjectRef, ObjectType,
    PageFilter, RecordMove, ReportView, Slot, SubformPath, ValueRef, WindowMode,
};

use super::entities::{identifier, primary_key, unbracket};
use super::expression;
use super::{AssemblyError, Build, Site, projection};
use crate::codes;
use crate::inventory::{Design, Event, EventHandler, EventOwner, InventoryEntry, MacroStep, Query};
use crate::number::parse_integer;
use crate::statement::has_form_reference;
use crate::working::{BTreeSet, String, Vec};

pub(super) fn subform_name(source: &str) -> Option<&str> {
    let (prefix, name) = source.split_once('.')?;
    prefix
        .eq_ignore_ascii_case("form")
        .then_some(unbracket(name))
}

fn slot_id(
    budget: &Budget,
    form: &str,
    control: Option<&str>,
    event: &str,
) -> Result<String, Spent> {
    let control = control.unwrap_or("form");
    budget.charge_text(
        form.len()
            .saturating_add(control.len())
            .saturating_add(event.len())
            .saturating_add(2),
    )?;
    Ok(format!("{form}.{control}.{event}"))
}

pub(super) fn reach(
    budget: &Budget,
    reached: &mut BTreeSet<String>,
    form: &str,
) -> Result<(), Spent> {
    budget.charge_text(form.len().saturating_mul(4))?;
    let key = projection::folded(budget, form)?;
    budget.ordered_probe(reached.len(), key.len())?;
    budget.output_records::<String>(1)?;
    reached.insert(key);
    Ok(())
}

pub(super) fn slot(
    form: &str,
    control: Option<&str>,
    event: &str,
    handler: Handler,
    site: &Site<'_>,
) -> Result<Slot, Spent> {
    let budget = site.budget;
    budget.output_records::<Slot>(1)?;
    Ok(Slot {
        id: slot_id(budget, form, control, event)?,
        form: budget.own(form)?,
        control: control.map(|name| budget.own(name)).transpose()?,
        event: budget.own(event)?,
        handler,
        location: site.keep_location()?,
        navigation: None,
    })
}

fn owner<'a>(design: &'a Design, event: &Event) -> Option<&'a str> {
    match event.on {
        Some(EventOwner::Control(index)) => design
            .controls
            .get(index)
            .map(|control| control.name.as_str()),
        Some(EventOwner::Section(index)) => design
            .sections
            .get(index)
            .map(|section| section.name.as_str()),
        None => None,
    }
}

fn argument<'a>(step: &'a MacroStep, name: &str) -> Option<&'a str> {
    step.arguments
        .iter()
        .find(|arg| arg.name.as_str().eq_ignore_ascii_case(name))
        .map(|arg| arg.value.as_str().trim())
        .filter(|text| !text.is_empty())
}

fn allowed(step: &MacroStep, names: &[&str]) -> Option<()> {
    let mut seen = BTreeSet::new();
    for arg in &step.arguments {
        let name = arg.name.as_str();
        if !names
            .iter()
            .any(|allowed| name.eq_ignore_ascii_case(allowed))
            || !seen.insert(name.to_ascii_lowercase())
        {
            return None;
        }
    }
    Some(())
}

pub(super) fn subform_slots(
    budget: &Budget,
    design: &Design,
    id: &str,
    control: &str,
) -> Result<Vec<String>, Spent> {
    let mut slots = Vec::new();
    for event in budget.visits(&design.events) {
        let event = event?;
        if let EventHandler::EmbeddedMacro { steps, .. } = &event.handler {
            for step in budget.visits(steps) {
                let step = step?;
                if step.action.as_str().eq_ignore_ascii_case("SetProperty") {
                    arguments_work(budget, step, 2)?;
                    if argument(step, "ControlName")
                        .is_some_and(|name| projection::same(budget, name, control) == Some(true))
                        && argument(step, "Property")
                            .is_some_and(|name| name.eq_ignore_ascii_case("SourceObject"))
                    {
                        budget.output_records::<String>(1)?;
                        slots.push(slot_id(
                            budget,
                            id,
                            owner(design, event),
                            event.event.as_str(),
                        )?);
                        break;
                    }
                }
            }
        }
    }
    budget.sorting(slots.iter().map(String::len))?;
    slots.sort_unstable();
    Ok(slots)
}

fn arguments_work(budget: &Budget, step: &MacroStep, probes: u64) -> Result<(), Spent> {
    budget.step((step.arguments.len() as u64).saturating_mul(probes))?;
    for arg in &step.arguments {
        budget.work(arg.value.as_str().len())?;
    }
    Ok(())
}

impl Build<'_> {
    pub(super) fn events(
        &mut self,
        design: &Design,
        form_site: &Site<'_>,
        id: &str,
        reached: &mut BTreeSet<crate::working::String>,
    ) -> Result<(), AssemblyError> {
        let mut ids = BTreeSet::new();
        let budget = self.budget;
        for event in budget.visits(&design.events) {
            let event = event?;
            let control = owner(design, event);
            let control_site = control.map(|name| form_site.control(name)).transpose()?;
            let site = control_site.as_ref().unwrap_or(form_site);
            let handler = match &event.handler {
                EventHandler::Code => Handler::EventProcedure,
                EventHandler::EmbeddedMacro { .. } => Handler::EmbeddedMacro,
                EventHandler::Expression { .. } => Handler::Expression,
                EventHandler::Macro { name } => Handler::NamedMacro {
                    name: budget.own(name.as_str())?,
                },
            };
            let slot = slot(id, control, event.event.as_str(), handler, site)?;
            budget.output_records::<String>(1)?;
            budget.ordered_probe(ids.len(), slot.id.len())?;
            if !ids.insert(budget.own(&slot.id)?) {
                return Err(AssemblyError::Unsupported(format!(
                    "duplicate event slot {:?}",
                    slot.id
                )));
            }
            if let EventHandler::EmbeddedMacro { steps, .. } = &event.handler {
                let mut targets = BTreeSet::new();
                budget.output_records::<NavStep>(steps.len())?;
                let navigation = steps
                    .iter()
                    .map(|step| self.step(design, step, &mut targets))
                    .collect::<Option<Vec<_>>>();
                if let Some(steps) = navigation.filter(|steps| !steps.is_empty()) {
                    budget.output_records::<NavItem>(1)?;
                    self.navigation.push(NavItem {
                        slot: budget.own(&slot.id)?,
                        steps,
                    });
                    for target in targets {
                        budget.ordered_probe(reached.len(), target.len())?;
                        reached.insert(target);
                    }
                } else {
                    self.off_list(site, event.event.as_str())?;
                }
            } else if matches!(&event.handler, EventHandler::Macro { .. }) {
                self.off_list(site, event.event.as_str())?;
            }
            self.slots.push(slot);
        }
        Ok(())
    }

    fn off_list(&mut self, site: &Site<'_>, event: &str) -> Result<(), Spent> {
        self.budget.work(event.len())?;
        self.budget.charge_text(event.len().saturating_add(40))?;
        site.report(
            &mut self.diagnostics,
            codes::MACRO_OFF_LIST,
            Severity::Warning,
            format!("{event} is not a supported navigation macro."),
        );
        Ok(())
    }

    fn step(
        &self,
        current: &Design,
        step: &MacroStep,
        reached: &mut BTreeSet<crate::working::String>,
    ) -> Option<NavStep> {
        if step.condition.is_some() {
            return None;
        }
        // Each admitted action has a small, fixed list of argument probes.
        arguments_work(self.budget, step, 12).ok()?;
        match step.action.as_str() {
            "OpenForm" => self.open_form(current, step, reached),
            "OpenReport" => {
                allowed(
                    step,
                    &[
                        "ReportName",
                        "View",
                        "FilterName",
                        "WhereCondition",
                        "WindowMode",
                        "OpenArgs",
                    ],
                )?;
                if ["FilterName", "WhereCondition", "OpenArgs"]
                    .iter()
                    .any(|name| argument(step, name).is_some())
                    || !matches!(argument(step, "WindowMode"), None | Some("Normal" | "0"))
                {
                    return None;
                }
                let name = argument(step, "ReportName")?;
                let view = match argument(step, "View")? {
                    "Report" | "Report View" | "6" => ReportView::Report,
                    "Print Preview" | "Preview" | "2" => ReportView::PrintPreview,
                    _ => return None,
                };
                Some(NavStep::OpenReport {
                    report: self.report_name(name)?,
                    view,
                })
            }
            "Close" | "CloseWindow" => {
                allowed(step, &["ObjectType", "ObjectName", "Save"])?;
                if !matches!(
                    argument(step, "Save"),
                    None | Some("Yes" | "No" | "Prompt" | "0" | "1" | "2")
                ) {
                    return None;
                }
                Some(NavStep::Close {
                    object: self.navigation_object(step, reached, true)?,
                })
            }
            "GoToRecord" => {
                allowed(step, &["ObjectType", "ObjectName", "Record", "Offset"])?;
                let offset = || {
                    parse_integer::<u32>(argument(step, "Offset").unwrap_or("1"))
                        .filter(|number| *number > 0)
                };
                let to = match argument(step, "Record").unwrap_or("Next") {
                    "First" | "2" if argument(step, "Offset").is_none() => RecordMove::First,
                    "Last" | "3" if argument(step, "Offset").is_none() => RecordMove::Last,
                    "New" | "5" if argument(step, "Offset").is_none() => RecordMove::New,
                    "Next" | "1" => RecordMove::Next { by: offset()? },
                    "Previous" | "0" => RecordMove::Previous { by: offset()? },
                    "Go To" | "GoTo" | "4" => RecordMove::GoTo { record: offset()? },
                    _ => return None,
                };
                Some(NavStep::GoToRecord {
                    object: self.navigation_object(step, reached, false)?,
                    to,
                })
            }
            _ => None,
        }
    }

    fn navigation_object(
        &self,
        step: &MacroStep,
        reached: &mut BTreeSet<crate::working::String>,
        reports: bool,
    ) -> Option<Option<ObjectRef>> {
        match (argument(step, "ObjectType"), argument(step, "ObjectName")) {
            (None | Some("-1"), None) => Some(None),
            (Some("Form" | "2"), Some(name)) => {
                let form = self.named_form(name)?;
                reach(self.budget, reached, name).ok()?;
                let name = self.budget.own(&form.id).ok()?;
                Some(Some(ObjectRef {
                    object_type: ObjectType::Form,
                    name,
                }))
            }
            (Some("Report" | "3"), Some(name)) if reports => Some(Some(ObjectRef {
                object_type: ObjectType::Report,
                name: self.report_name(name)?,
            })),
            _ => None,
        }
    }

    fn report_name(&self, name: &str) -> Option<crate::working::String> {
        self.budget.step(self.inventory.reports.len() as u64).ok()?;
        let report = projection::find(
            self.budget,
            self.inventory
                .reports
                .iter()
                .filter_map(InventoryEntry::as_read),
            name,
            |report| report.design.name.as_str(),
        )?;
        let name = report.design.name.as_str();
        projection::derived(self.budget, name, || rfm_ir::names::kebab(name, "report")).ok()
    }

    fn open_form(
        &self,
        current: &Design,
        step: &MacroStep,
        reached: &mut BTreeSet<crate::working::String>,
    ) -> Option<NavStep> {
        allowed(
            step,
            &[
                "FormName",
                "View",
                "FilterName",
                "WhereCondition",
                "DataMode",
                "WindowMode",
                "OpenArgs",
            ],
        )?;
        if argument(step, "FilterName").is_some()
            || argument(step, "OpenArgs").is_some()
            || !matches!(argument(step, "View"), None | Some("Form" | "Normal" | "0"))
        {
            return None;
        }
        let target = self.named_form(argument(step, "FormName")?)?;
        let form = self.budget.own(&target.id).ok()?;
        let data_mode = match argument(step, "DataMode") {
            None | Some("Property Settings" | "PropertySettings" | "-1") => {
                DataMode::PropertySettings
            }
            Some("Add" | "0") => DataMode::Add,
            Some("Edit" | "1") => DataMode::Edit,
            Some("Read Only" | "ReadOnly" | "2") => DataMode::ReadOnly,
            _ => return None,
        };
        let window = match argument(step, "WindowMode") {
            None | Some("Normal" | "0") => WindowMode::Normal,
            Some("Dialog" | "3") => WindowMode::Dialog,
            _ => return None,
        };
        let at = if let Some(where_) = argument(step, "WhereCondition") {
            Some(self.key_match(current, target.design, where_)?)
        } else {
            None
        };
        reach(self.budget, reached, target.design.name.as_str()).ok()?;
        Some(NavStep::OpenForm {
            form,
            at,
            data_mode,
            window,
        })
    }

    fn key_match(&self, current: &Design, target: &Design, condition: &str) -> Option<KeyMatch> {
        let entity = self
            .entities
            .source(target.record_source.as_ref()?.as_str())?;
        let table = self.entities.write_table(entity)?;
        let [key] = primary_key(self.budget, table)? else {
            return None;
        };
        let key = key.name.as_str();
        let (left, right, as_text) = equality(self.budget, condition)?;
        let (qualifier, name) = identifier(left)?;
        if qualifier.is_some() || !projection::same(self.budget, name, key)? {
            return None;
        }
        if as_text {
            let field =
                projection::find(self.budget, &table.fields, key, |field| field.name.as_str())?;
            if !matches!(
                self.entities.field_type(table, field)?,
                AccessType::AutoNumber
                    | AccessType::Byte
                    | AccessType::Integer
                    | AccessType::LongInteger
                    | AccessType::LargeNumber
                    | AccessType::Single
                    | AccessType::Double
                    | AccessType::Decimal { .. }
                    | AccessType::Currency
            ) {
                return None;
            }
        }
        let from = self.value_ref(current, right, Some(current))?;
        Some(KeyMatch {
            key: self.budget.own(key).ok()?,
            from,
        })
    }

    fn value_ref(
        &self,
        current: &Design,
        text: &str,
        must_be: Option<&Design>,
    ) -> Option<ValueRef> {
        let budget = self.budget;
        let parts = path(budget, text)?;
        let (form, name, through) = match parts.as_slice() {
            &[name] => (current, name, None),
            &[forms, host, name] if projection::same(budget, forms, "Forms")? => {
                (self.form(host)?, name, None)
            }
            &[forms, host, sub, name] | &[forms, host, sub, "Form", name]
                if projection::same(budget, forms, "Forms")? =>
            {
                let host = self.named_form(host)?;
                let control = projection::find(budget, &host.design.controls, sub, |control| {
                    control.name.as_str()
                })?;
                let form = self.form(subform_name(control.source_object.as_ref()?.as_str())?)?;
                let host_id = budget.own(&host.id).ok()?;
                (
                    form,
                    name,
                    Some(SubformPath {
                        host: host_id,
                        control: budget.own(control.name.as_str()).ok()?,
                    }),
                )
            }
            _ => return None,
        };
        if let Some(wanted) = must_be
            && !projection::same(budget, wanted.name.as_str(), form.name.as_str())?
        {
            return None;
        }
        let form_id = budget.own(&self.named_form(form.name.as_str())?.id).ok()?;
        if let Some(control) = projection::find(budget, &form.controls, name, |control| {
            control.name.as_str()
        }) {
            if must_be.is_some() {
                let target = control.control_source.as_ref()?.as_str();
                if target.starts_with('=')
                    || !self.entities.has_source_field(form, unbracket(target))
                {
                    return None;
                }
            }
            Some(ValueRef::Control {
                form: form_id,
                control: budget.own(control.name.as_str()).ok()?,
                through,
            })
        } else if through.is_none() && self.entities.has_source_field(form, name) {
            Some(ValueRef::Field {
                form: form_id,
                field: budget.own(name).ok()?,
            })
        } else {
            None
        }
    }

    pub(super) fn query_filter(
        &self,
        query: &Query,
        current: &Design,
    ) -> Result<Option<PageFilter>, AssemblyError> {
        let Some(design) = &query.design else {
            return Ok(None);
        };
        let Some(filter) = &design.filter else {
            return Ok(None);
        };
        let text = filter.as_str();
        if !has_form_reference(self.budget, text)? {
            return Ok(None);
        }
        if let Some((left, right, false)) = equality(self.budget, text)
            && let Some(term) = self.query_filter_term(query, current, left, right)?
        {
            self.budget.output_records::<FilterTerm>(1)?;
            return Ok(Some(PageFilter {
                terms: [term].into(),
            }));
        }
        Ok(None)
    }

    pub(super) fn query_filter_term(
        &self,
        query: &Query,
        current: &Design,
        left: &str,
        right: &str,
    ) -> Result<Option<FilterTerm>, Spent> {
        if let Some(design) = &query.design
            && !has_form_reference(self.budget, left)?
            && let Some((qualifier, field)) = identifier(left)
            && let Some(field) = self
                .entities
                .filter_field(query, design, qualifier, field)?
            && let Some(equals) = self.value_ref(current, right, None)
        {
            return Ok(Some(FilterTerm {
                field: self.budget.own(field)?,
                equals,
            }));
        }
        Ok(None)
    }
}

fn equality<'a>(budget: &Budget, text: &'a str) -> Option<(&'a str, &'a str, bool)> {
    budget.work(text.len()).ok()?;
    let text = text.trim();
    let text = text.strip_prefix('=').unwrap_or(text).trim();
    let text = text
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
        .unwrap_or(text)
        .trim();
    if let Some(text) = text.strip_prefix('"') {
        let (left, right) = text.split_once('"')?;
        let left = left.trim().strip_suffix('=')?.trim();
        let right = right.trim().strip_prefix('&')?.trim();
        return Some((left, right, true));
    }
    if text.starts_with('#') || expression::literal(budget, text).is_some() {
        return None;
    }
    let (left, right) = text.split_once('=')?;
    Some((left.trim(), right.trim(), false))
}

fn path<'a>(budget: &Budget, mut text: &'a str) -> Option<Vec<&'a str>> {
    budget.work(text.len()).ok()?;
    let mut parts = Vec::new();
    loop {
        text = text.trim_start();
        let (part, rest) = if let Some(text) = text.strip_prefix('[') {
            text.split_once(']')?
        } else {
            let end = text
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(text.len());
            text.split_at(end)
        };
        if part.is_empty() || parts.len() == 5 {
            return None;
        }
        budget.output_records::<&str>(1).ok()?;
        parts.push(part);
        let rest = rest.trim_start();
        if rest.is_empty() {
            return Some(parts);
        }
        text = rest.strip_prefix(['!', '.'])?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_two_forms_of_key_equality_without_evaluating_arguments() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        let names = path(&budget, r#"[Forms]![Host]![Sub].Form![Pick]"#).unwrap();
        assert_eq!(names, ["Forms", "Host", "Sub", "Form", "Pick"]);
        assert_eq!(
            equality(&budget, r#""[Key] = " & [Pick]"#),
            Some(("[Key]", "[Pick]", true))
        );
        assert_eq!(
            equality(&budget, "[Key]=[Pick]"),
            Some(("[Key]", "[Pick]", false))
        );
        assert!(path(&budget, "[Pick]+2").is_none());
        assert!(path(&budget, "[Forms]![Wrong]()").is_none());
    }
}
