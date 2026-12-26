use rfm_bounded::budget::{Budget, Spent};
use rfm_ir::app::AppAsset;
use rfm_ir::data_app::{
    Anchor, Binding, BorderStyle, Color, Control, ControlKind, ControlStyle, DatasheetColumn,
    Display, Font, FormExpr, FormView, Handler, HorizontalAnchor, ListModule, ListSource,
    PictureAlignment, RecordSource, ResidueItem, Section, SectionKind, SizeMode, SpecialEffect,
    SubformSource, TabStop, TextAlign, TwipsMargins, Unlinked, VerticalAnchor,
};
use rfm_ir::names::{camel, kebab};
use rfm_ir::{Diagnostics, Severity};

use super::defaults::{Defaults, Properties};
use super::entities::{Source, unbracket};
use super::locality::SourceUse;
use super::navigation::{reach, slot, subform_name, subform_slots};
use super::{AssemblyError, Build, Site, expression, index, projection};
use crate::inventory::{self, Design, ResourceMediaType};
use crate::number::parse_integer;
use crate::working::{BTreeSet, String, Vec};
use crate::{codes, resources};

struct FormControls<'a> {
    design: &'a Design,
    id: &'a str,
    view: &'a FormView,
    record: Option<&'a RecordSource>,
}

impl Build<'_> {
    pub(super) fn sections(
        &mut self,
        design: &Design,
        site: &Site<'_>,
    ) -> Result<Vec<Section>, Spent> {
        let budget = self.budget;
        let mut sections = Vec::new();
        for section in budget.visits(&design.sections) {
            let section = section?;
            if let Ok(kind) = section_kind(Some(section)) {
                budget.output_records::<Section>(1)?;
                let props = Properties::new(budget, &section.properties);
                let visible = Defaults {
                    site,
                    diagnostics: &mut self.diagnostics,
                }
                .flag(props, "Visible");
                sections.push(Section {
                    kind,
                    visible,
                    height: props.number("Height").unwrap_or_default(),
                    can_grow: props.flag("CanGrow", false).unwrap_or(false),
                    back: color(props, "Back", site, &mut self.diagnostics),
                    alternate_back: color(props, "AlternateBack", site, &mut self.diagnostics),
                });
            }
        }
        budget.sorting(sections.iter().map(|_| 1))?;
        sections.sort_by_key(|section| section_order(section.kind));
        Ok(sections)
    }

    pub(super) fn controls(
        &mut self,
        design: &Design,
        site: &Site<'_>,
        id: &str,
        view: &FormView,
        record: Option<&RecordSource>,
        reached: &mut BTreeSet<String>,
    ) -> Result<Vec<Control>, AssemblyError> {
        let context = FormControls {
            design,
            id,
            view,
            record,
        };
        let budget = self.budget;
        let mut ids = projection::Names::new(budget, false)?;
        budget.output_records::<Control>(design.controls.len())?;
        design
            .controls
            .iter()
            .enumerate()
            .map(|(position, control)| {
                let name = control.name.as_str();
                let slug = projection::derived(budget, name, || kebab(name, "control"))?;
                budget.charge_text(id.len().saturating_add(slug.len()).saturating_add(1))?;
                let dom_id = ids.claim(budget, &format!("{id}-{slug}"), "", "-")?;
                self.control(&context, &site.control(name)?, position, dom_id, reached)
            })
            .collect()
    }

    fn control(
        &mut self,
        context: &FormControls<'_>,
        site: &Site<'_>,
        position: usize,
        dom_id: String,
        reached: &mut BTreeSet<String>,
    ) -> Result<Control, AssemblyError> {
        let control = &context.design.controls[position];
        let budget = self.budget;
        let section = section_kind(context.design.sections.get(control.section));
        let inherited = projection::find(
            budget,
            &context.design.control_defaults,
            control.kind.as_str(),
            |default| default.kind.as_str(),
        )
        .map_or(&[][..], |default| &default.properties[..]);
        let properties = Properties::new(budget, &control.properties).inheriting(inherited);
        let mut defaults = Defaults {
            site,
            diagnostics: &mut self.diagnostics,
        };
        let rect = defaults.rect(control, properties);
        let visible = defaults.flag(properties, "Visible");
        let enabled = defaults.flag(properties, "Enabled");
        let locked = defaults.flag(properties, "Locked");
        let tab = defaults.flag(properties, "TabStop").then(|| TabStop {
            index: tab_index(properties, position, context.view),
        });
        let style = style(properties, site, &mut self.diagnostics);
        budget.check()?;
        let kind = match section {
            Ok(section) => {
                self.control_kind(context, site, position, section, properties, reached)?
            }
            Err(reason) => self.residue(context.id, control, site, reason)?,
        };
        budget.charge_text(site.node.as_str().len())?;
        Ok(Control {
            index: index(position),
            name: budget.own(control.name.as_str())?,
            dom_id,
            source: site.node.clone(),
            section: section.unwrap_or(SectionKind::Detail),
            rect,
            parent: control.parent.map(index),
            anchor: Anchor {
                horizontal: match properties.number::<u8>("HorizontalAnchor") {
                    Some(1) => HorizontalAnchor::Right,
                    Some(2) => HorizontalAnchor::Both,
                    _ => HorizontalAnchor::Left,
                },
                vertical: match properties.number::<u8>("VerticalAnchor") {
                    Some(1) => VerticalAnchor::Bottom,
                    Some(2) => VerticalAnchor::Both,
                    _ => VerticalAnchor::Top,
                },
            },
            visible,
            enabled,
            locked,
            tab,
            style,
            tip: properties.text("ControlTipText"),
            kind,
        })
    }

    fn control_kind(
        &mut self,
        context: &FormControls<'_>,
        site: &Site<'_>,
        position: usize,
        section: SectionKind,
        properties: Properties<'_>,
        reached: &mut BTreeSet<String>,
    ) -> Result<ControlKind, AssemblyError> {
        let control = &context.design.controls[position];
        let budget = self.budget;
        let column = || {
            (matches!(context.view, FormView::Datasheet) && section == SectionKind::Detail).then(
                || {
                    let label = budget
                        .visits(&context.design.controls)
                        .map_while(Result::ok)
                        .find(|child| {
                            child.parent == Some(position) && child.kind.as_str() == "Label"
                        });
                    DatasheetColumn {
                        order: properties.number("ColumnOrder").filter(|value| *value != 0),
                        tab_index: (properties.flag("TabStop", true) == Some(false))
                            .then(|| tab_index(properties, position, context.view)),
                        width: properties.number("ColumnWidth").filter(|value| *value >= 0),
                        hidden: properties.flag("ColumnHidden", false).unwrap_or(false),
                        caption: properties.text("DatasheetCaption").or_else(|| {
                            label.and_then(|label| {
                                Properties::new(budget, &label.properties).text("Caption")
                            })
                        }),
                    }
                },
            )
        };
        Ok(match control.kind.as_str() {
            "Label" => ControlKind::Label {
                caption: properties.text("Caption").unwrap_or_default(),
            },
            "TextBox" => {
                let binding = self.binding(context, site, position, section)?;
                let physical = if let Binding::Field { name } = &binding {
                    self.entities.field_design(context.design, name)
                } else {
                    None
                };
                let field = Properties::new(
                    budget,
                    physical.map_or(&[][..], |field| &field.properties[..]),
                );
                let decimals = Defaults {
                    site,
                    diagnostics: &mut self.diagnostics,
                }
                .decimals(properties, field);
                ControlKind::TextBox {
                    binding,
                    column: column(),
                    display: Display {
                        format: properties.text("Format").or_else(|| field.text("Format")),
                        decimals,
                        input_mask: properties
                            .text("InputMask")
                            .or_else(|| field.text("InputMask")),
                        rich_text: properties.flag("TextFormat", false).unwrap_or(false),
                        hyperlink: properties.flag("IsHyperlink", false).unwrap_or(false)
                            || physical.is_some_and(|field| field.hyperlink),
                        date_picker: properties.flag("ShowDatePicker", true).unwrap_or(true),
                        scroll_bar: properties
                            .number::<u8>("ScrollBars")
                            .is_some_and(|value| value != 0),
                    },
                }
            }
            "ComboBox" => {
                let binding = self.binding(context, site, position, section)?;
                let list = self.list(context, control, properties, site)?;
                ControlKind::ComboBox {
                    binding,
                    list,
                    column: column(),
                }
            }
            "CommandButton" => ControlKind::CommandButton {
                caption: properties.text("Caption"),
                picture: self.picture(properties, site)?,
                default: properties.flag("Default", false).unwrap_or(false),
            },
            "Rectangle" => ControlKind::Rectangle,
            "Image"
                if {
                    let name = properties.get("Picture").unwrap_or("");
                    let kind =
                        parse_integer::<u8>(properties.get("PictureType").unwrap_or("0").trim());
                    kind != Some(2)
                        && (!name.is_empty() && projection::folded(self.budget, name)? != "(none)"
                            || kind == Some(0) && control.has_picture_data)
                } =>
            {
                self.residue(context.id, control, site, "The picture is not shared.")?
            }
            "Image" => ControlKind::Image {
                picture: self.picture(properties, site)?.ok_or_else(|| {
                    AssemblyError::Unsupported(format!("no shared picture for {}", site.node))
                })?,
                size_mode: match properties.number::<u8>("SizeMode") {
                    Some(1) => SizeMode::Stretch,
                    Some(3) => SizeMode::Zoom,
                    _ => SizeMode::Clip,
                },
                alignment: match properties.number::<u8>("PictureAlignment") {
                    Some(0) => PictureAlignment::TopLeft,
                    Some(1) => PictureAlignment::TopRight,
                    Some(3) => PictureAlignment::BottomLeft,
                    Some(4) => PictureAlignment::BottomRight,
                    _ => PictureAlignment::Center,
                },
            },
            "OptionGroup" => ControlKind::OptionGroup {
                binding: self.binding(context, site, position, section)?,
                default: properties.get("DefaultValue").and_then(|value| {
                    parse_integer(value.strip_prefix('=').unwrap_or(value).trim())
                }),
            },
            "OptionButton" => ControlKind::OptionButton {
                value: properties.number("OptionValue").unwrap_or_default(),
            },
            "Subform" => ControlKind::Subform {
                source: self.subform(context, control, site, reached)?,
            },
            _ => self.residue(
                context.id,
                control,
                site,
                "This type of control is not supported.",
            )?,
        })
    }

    fn binding(
        &mut self,
        context: &FormControls<'_>,
        site: &Site<'_>,
        position: usize,
        section: SectionKind,
    ) -> Result<Binding, AssemblyError> {
        let budget = self.budget;
        let control = &context.design.controls[position];
        let Some(source) = control.control_source.as_ref().map(crate::Kept::as_str) else {
            return Ok(Binding::Unbound);
        };
        budget.work(source.len())?;
        let source = source.trim();
        if source.is_empty() {
            return Ok(Binding::Unbound);
        }
        let field = |name: &str| self.entities.field(context.record?.read.as_str(), name);
        let unread = |b: &Self| matches!(context.record, Some(r) if b.entities.unread(&r.read));
        if !source.starts_with('=') {
            let name = unbracket(source);
            let name = if let Some(field) = field(name) {
                &field.name
            } else if unread(self) {
                name
            } else {
                site.report(
                    &mut self.diagnostics,
                    codes::UNRESOLVED_CONTROL_FIELD,
                    Severity::Warning,
                    "ControlSource does not name a field in the record source.".into(),
                );
                name
            };
            return Ok(Binding::Field {
                name: budget.own(name)?,
            });
        }
        let control_by_name = |name: &str| {
            projection::find(budget, &context.design.controls, name, |control| {
                control.name.as_str()
            })
        };
        let mut expr = expression::parse(budget, source, |name| {
            if let Some(field) = field(name) {
                Some(FormExpr::Field {
                    name: budget.own(&field.name).ok()?,
                })
            } else {
                control_by_name(name).and_then(|control| {
                    Some(FormExpr::Control {
                        name: budget.own(control.name.as_str()).ok()?,
                    })
                })
            }
        })
        .filter(|expr| {
            !expression::exact_arithmetic(expr, &|expr| match expr {
                FormExpr::Field { name } => field(name).is_some_and(|field| field.exact),
                FormExpr::Control { name } => control_by_name(name)
                    .and_then(|control| field(unbracket(control.control_source.as_ref()?.as_str())))
                    .is_some_and(|field| field.exact),
                _ => false,
            })
        });
        if let Some(tree) = &mut expr
            && expression::contains_aggregate(tree)
            && (section == SectionKind::Detail
                || !self.aggregates(context.record, tree, position, site)?)
        {
            expr = None;
        }
        if expr.is_none() {
            let message = if unread(self) {
                "The control's value expression could not be checked, because the form's source was not read."
            } else {
                "The control's value expression is outside the supported subset."
            };
            site.report(
                &mut self.diagnostics,
                codes::EXPRESSION_NOT_ADMITTED,
                Severity::Warning,
                message.into(),
            );
            self.slots.push(slot(
                context.id,
                Some(control.name.as_str()),
                "Value",
                Handler::Expression,
                site,
            )?);
        }
        Ok(Binding::Expression {
            text: budget.own(source)?,
            expr,
        })
    }

    fn aggregates(
        &mut self,
        record: Option<&RecordSource>,
        tree: &mut FormExpr,
        position: usize,
        site: &Site<'_>,
    ) -> Result<bool, AssemblyError> {
        let Some(record) = record else {
            return Ok(false);
        };
        match tree {
            FormExpr::Aggregate { arg, .. } => {
                let Some(arg) = arg else {
                    return Ok(true);
                };
                if let FormExpr::Field { .. } = arg.as_ref() {
                    return Ok(true);
                }
                if !uses_only_fields(arg) {
                    return Ok(false);
                }
                let name = format!("rfm_sum_{position}");
                expression::charge_clone(self.budget, arg)?;
                self.budget.charge_text(name.len())?;
                self.entities.add_computed(
                    &record.read,
                    &name,
                    arg.as_ref().clone(),
                    &site.node,
                )?;
                **arg = FormExpr::Field { name };
                Ok(true)
            }
            FormExpr::Binary { left, right, .. } => {
                Ok(self.aggregates(Some(record), left, position, site)?
                    && self.aggregates(Some(record), right, position, site)?)
            }
            FormExpr::Call { args, .. } => {
                for arg in args {
                    if !self.aggregates(Some(record), arg, position, site)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(true),
        }
    }

    fn list(
        &mut self,
        context: &FormControls<'_>,
        control: &inventory::Control,
        properties: Properties<'_>,
        site: &Site<'_>,
    ) -> Result<String, AssemblyError> {
        let name = control.name.as_str();
        let budget = self.budget;
        budget.output_records::<ListModule>(1)?;
        budget.charge_text(
            context
                .id
                .len()
                .saturating_add(name.len())
                .saturating_add(1),
        )?;
        let id = format!("{}.{}", context.id, name);
        let text = control
            .row_source
            .as_ref()
            .map_or("", |source| source.as_str());
        let source_type = properties.get("RowSourceType").unwrap_or("Table/Query");
        budget.charge_text(
            context
                .design
                .name
                .as_str()
                .len()
                .saturating_add(name.len())
                .saturating_add(1),
        )?;
        let source_name = format!("{}.{name}", context.design.name.as_str());
        let source = if projection::same(budget, source_type, "Value List") == Some(true)
            || text.is_empty()
        {
            ListSource::Values {
                values: value_list(budget, text).ok_or_else(|| {
                    AssemblyError::Unsupported(format!("malformed value list for {}", site.node))
                })?,
            }
        } else if projection::same(budget, source_type, "Table/Query") == Some(true) {
            let source = self.entities.source(text).unwrap_or(Source::Rows {
                name: &source_name,
                text,
            });
            self.source_filter(context.design, SourceUse::Control(name), source)?;
            let (entity, order) = self.entities.read(source, &mut self.diagnostics)?;
            ListSource::Entity { entity, order }
        } else {
            return Err(AssemblyError::Unsupported(format!(
                "unsupported RowSourceType for {}",
                site.node
            )));
        };
        let widths = properties
            .get("ColumnWidths")
            .map_or_else(
                || Some(Vec::new()),
                |value| {
                    value
                        .split(';')
                        .map(|width| {
                            budget.output_records::<i64>(1).ok()?;
                            twips(width)
                        })
                        .collect()
                },
            )
            .ok_or_else(|| {
                AssemblyError::Unsupported(format!("invalid ColumnWidths for {}", site.node))
            })?;
        let (columns, bound_column, limit_to_list) = Defaults {
            site,
            diagnostics: &mut self.diagnostics,
        }
        .list(properties, &widths)
        .filter(|(columns, bound, _)| *columns != 0 && bound <= columns)
        .ok_or_else(|| {
            AssemblyError::Unsupported(format!(
                "invalid column count or bound column for {}",
                site.node
            ))
        })?;
        self.lists.push(ListModule {
            id: budget.own(&id)?,
            source,
            columns,
            bound_column,
            widths,
            limit_to_list,
        });
        Ok(id)
    }

    fn subform(
        &mut self,
        context: &FormControls<'_>,
        control: &inventory::Control,
        site: &Site<'_>,
        reached: &mut BTreeSet<String>,
    ) -> Result<SubformSource, AssemblyError> {
        let budget = self.budget;
        let object = control
            .source_object
            .as_ref()
            .map_or("", crate::Kept::as_str);
        budget.work(object.len())?;
        let object = object.trim();
        if object.is_empty() {
            let set_by = subform_slots(budget, context.design, context.id, control.name.as_str())?;
            site.report(
                &mut self.diagnostics,
                codes::SUBFORM_NOT_LINKED,
                Severity::Info,
                if set_by.is_empty() {
                    "The subform has no source object."
                } else {
                    "The subform has no source object until a slot sets it."
                }
                .into(),
            );
            return Ok(SubformSource::Empty { set_by });
        }
        let name = subform_name(object).ok_or_else(|| {
            AssemblyError::Unsupported(format!("unsupported source object for {}", site.node))
        })?;
        let target = self
            .named_form(name)
            .ok_or_else(|| AssemblyError::UnknownForm(object.to_owned()))?;
        let form = budget.own(&target.id)?;
        let target = target.design;
        reach(budget, reached, name)?;
        let links = |fields: Option<&crate::Kept>| -> Result<Vec<String>, Spent> {
            if let Some(fields) = fields {
                budget.work(fields.as_str().len())?;
            }
            fields
                .into_iter()
                .flat_map(|fields| fields.as_str().split(';'))
                .map(str::trim)
                .filter(|field| !field.is_empty())
                .map(|field| {
                    budget.output_records::<String>(1)?;
                    budget.own(unbracket(field))
                })
                .collect()
        };
        let master = links(control.link_master_fields.as_ref())?;
        let child = links(control.link_child_fields.as_ref())?;
        if master.len() != child.len() {
            return Err(AssemblyError::Unsupported(format!(
                "unpaired link fields for {}",
                site.node
            )));
        }
        if !master.is_empty() {
            return Ok(SubformSource::Linked {
                form,
                master,
                child,
            });
        }
        let filter = if let Some(name) = &target.record_source
            && let Some(source) = self.entities.source(name.as_str())
        {
            self.source_filter(target, SourceUse::Record(name.as_str()), source)?
        } else {
            None
        };
        let (why, text) = if let Some(filter) = filter {
            (
                Unlinked::FilteredByQuery { filter },
                "The unlinked subform is filtered by its query.",
            )
        } else {
            (
                Unlinked::ShowsAll,
                "The unlinked subform shows all records of its source.",
            )
        };
        site.report(
            &mut self.diagnostics,
            codes::SUBFORM_NOT_LINKED,
            Severity::Info,
            text.into(),
        );
        Ok(SubformSource::Unlinked { form, why })
    }

    fn picture(
        &mut self,
        properties: Properties<'_>,
        site: &Site<'_>,
    ) -> Result<Option<String>, AssemblyError> {
        let budget = self.budget;
        let kind = properties.number::<u8>("PictureType");
        let Some(name) = properties.get("Picture").filter(|value| {
            !value.is_empty() && projection::same(budget, value, "(none)") == Some(false)
        }) else {
            if kind == Some(0) && properties.get("PictureData").is_some() {
                return Err(AssemblyError::Unsupported(format!(
                    "embedded picture for {}",
                    site.node
                )));
            }
            return Ok(None);
        };
        if kind != Some(2) {
            return Err(AssemblyError::Unsupported(format!(
                "picture for {} is not shared",
                site.node
            )));
        }
        let key = projection::folded(budget, name)?;
        budget.ordered_probe(self.inventory.resources.len(), key.len())?;
        let resource = resources::find(&self.inventory.resources, &key).ok_or_else(|| {
            AssemblyError::Unsupported(format!(
                "shared picture {:?} for {} has no resource",
                name, site.node
            ))
        })?;
        let source = resource.part.as_str();
        for asset in budget.visits(self.assets.values()) {
            let asset = asset?;
            budget.work(asset.source.len().min(source.len()))?;
            if asset.source == source {
                return Ok(Some(budget.own(&asset.file)?));
            }
        }
        let ext = match resource.media_type {
            ResourceMediaType::Png => "png",
            ResourceMediaType::Jpeg => "jpg",
            ResourceMediaType::Gif => "gif",
            ResourceMediaType::Bmp => "bmp",
            ResourceMediaType::Unrecognised => {
                return Err(AssemblyError::Unsupported(format!(
                    "shared picture for {} has an unsupported media type",
                    site.node
                )));
            }
        };
        let name = resource.name.as_str();
        let name = name
            .rsplit_once('.')
            .filter(|(_, suffix)| {
                ["png", "jpg", "jpeg", "gif", "bmp"]
                    .iter()
                    .any(|ext| suffix.eq_ignore_ascii_case(ext))
            })
            .map_or(name, |(stem, _)| stem);
        let base = projection::derived(budget, name, || kebab(name, "picture"))?;
        let mut n = 1;
        let file = loop {
            let width = base.len().saturating_add(40);
            budget.work(width)?;
            budget.ordered_probe(self.assets.len(), width)?;
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            let file = format!("assets/forms/{base}{suffix}.{ext}");
            if !self.assets.contains_key(&file) {
                break file;
            }
            n += 1;
        };
        budget.charge_text(file.len())?;
        budget.output_records::<(String, AppAsset)>(1)?;
        self.assets.insert(
            file.clone(),
            AppAsset {
                file: budget.own(&file)?,
                name: if n == 1 {
                    projection::derived(budget, &base, || camel(&base, "picture"))?
                } else {
                    projection::derived(budget, &base, || camel(&format!("{base} {n}"), "picture"))?
                },
                source: budget.own(source)?,
                base64: budget.own(resource.base64.as_str())?,
            },
        );
        Ok(Some(file))
    }

    fn residue(
        &mut self,
        id: &str,
        control: &inventory::Control,
        site: &Site<'_>,
        reason: &str,
    ) -> Result<ControlKind, Spent> {
        let budget = self.budget;
        site.report(
            &mut self.diagnostics,
            codes::REFUSED_CONTROL,
            Severity::Warning,
            reason.into(),
        );
        let slot = slot(
            id,
            Some(control.name.as_str()),
            "Render",
            Handler::Render,
            site,
        )?;
        let item = budget.own(site.node.as_str())?;
        budget.output_records::<ResidueItem>(1)?;
        self.residue.push(ResidueItem {
            id: budget.own(&item)?,
            code: codes::REFUSED_CONTROL,
            location: site.keep_location()?,
            slot: Some(budget.own(&slot.id)?),
        });
        self.slots.push(slot);
        Ok(ControlKind::Residue {
            access_kind: budget.own(control.kind.as_str())?,
            item,
        })
    }
}

fn tab_index(properties: Properties<'_>, position: usize, view: &FormView) -> u32 {
    properties.number("TabIndex").unwrap_or_else(|| {
        if matches!(view, FormView::Datasheet) && properties.get("TabIndex").is_none() {
            0
        } else {
            index(position)
        }
    })
}

fn uses_only_fields(tree: &FormExpr) -> bool {
    match tree {
        FormExpr::Literal { .. } | FormExpr::Field { .. } => true,
        FormExpr::Binary { left, right, .. } => uses_only_fields(left) && uses_only_fields(right),
        FormExpr::Call { args, .. } => args.iter().all(uses_only_fields),
        _ => false,
    }
}

fn section_kind(section: Option<&inventory::Section>) -> Result<SectionKind, &'static str> {
    match section.map(|section| section.kind.as_str()) {
        Some("FormHeader") => Ok(SectionKind::Header),
        Some("Section") => Ok(SectionKind::Detail),
        Some("FormFooter") => Ok(SectionKind::Footer),
        Some("PageHeader" | "PageFooter") => Err("The control is in a print-only section."),
        Some(_) => Err("The control is in an unknown section."),
        None => Err("The control's section index is out of range."),
    }
}

fn section_order(kind: SectionKind) -> u8 {
    match kind {
        SectionKind::Header => 0,
        SectionKind::Detail => 1,
        SectionKind::Footer => 2,
    }
}

fn color(
    props: Properties<'_>,
    role: &str,
    site: &Site<'_>,
    diagnostics: &mut Diagnostics,
) -> Option<Color> {
    #[expect(
        clippy::disallowed_methods,
        reason = "checked conversion for forms colour codes"
    )]
    fn code(value: i64) -> Option<u32> {
        u32::try_from(value).ok().or_else(|| {
            i32::try_from(value)
                .ok()
                .map(|value| u32::from_ne_bytes(value.to_ne_bytes()))
        })
    }
    let stored = props.get(&format!("{role}Color"));
    if let Some(stored) = stored
        .and_then(|value| parse_integer::<i64>(value.trim()))
        .and_then(code)
    {
        if stored & 0x8000_0000 != 0 {
            return Some(Color::System {
                index: stored & 0x7fff_ffff,
            });
        }
        if stored <= 0x00ff_ffff {
            site.budget.charge_text(7).ok()?;
            let [r, g, b, _] = stored.to_le_bytes();
            return Some(Color::Rgb {
                hex: format!("#{r:02x}{g:02x}{b:02x}"),
            });
        }
    }
    let index_property = format!("{role}ThemeColorIndex");
    let index = props.get(&index_property);
    let Some(index) = index.and_then(|value| parse_integer(value.trim())) else {
        if stored.is_some()
            || index.is_some()
            || props.get(&format!("{role}Tint")).is_some()
            || props.get(&format!("{role}Shade")).is_some()
        {
            site.report(
                diagnostics,
                codes::THEME_COLOUR_UNRESOLVED,
                Severity::Warning,
                format!("{role}Color is unresolved: {index_property} is missing or invalid."),
            );
        }
        return None;
    };
    site.report(
        diagnostics,
        codes::THEME_COLOUR_UNRESOLVED,
        Severity::Warning,
        format!("{role} uses a theme colour without a stored RGB value."),
    );
    Some(Color::Theme {
        index,
        tint: props.text(&format!("{role}Tint")),
        shade: props.text(&format!("{role}Shade")),
    })
}

fn style(props: Properties<'_>, site: &Site<'_>, diagnostics: &mut Diagnostics) -> ControlStyle {
    let font = props.text("FontName").map(|name| {
        let mut defaults = Defaults { site, diagnostics };
        Font {
            name,
            size: defaults.number(props, "FontSize", 11),
            weight: defaults.number(props, "FontWeight", 400),
            italic: props.flag("FontItalic", false).unwrap_or(false),
            underline: props.flag("FontUnderline", false).unwrap_or(false),
        }
    });
    let border = props
        .number("BorderStyle")
        .filter(|width| *width > 0)
        .map(|style| BorderStyle {
            style,
            width: props.number("BorderWidth").unwrap_or_default(),
            color: color(props, "Border", site, diagnostics),
        });
    let top = props.number("TopMargin");
    let right = props.number("RightMargin");
    let bottom = props.number("BottomMargin");
    let left = props.number("LeftMargin");
    let margins =
        (top.is_some() || right.is_some() || bottom.is_some() || left.is_some()).then(|| {
            TwipsMargins {
                top: top.unwrap_or_default(),
                right: right.unwrap_or_default(),
                bottom: bottom.unwrap_or_default(),
                left: left.unwrap_or_default(),
            }
        });
    let align = match props.number::<u8>("TextAlign") {
        Some(0) => Some(TextAlign::General),
        Some(1) => Some(TextAlign::Left),
        Some(2) => Some(TextAlign::Center),
        Some(3) => Some(TextAlign::Right),
        Some(4) => Some(TextAlign::Distribute),
        _ => None,
    };
    let effect = match props.number::<u8>("SpecialEffect") {
        Some(0) => Some(SpecialEffect::Flat),
        Some(1) => Some(SpecialEffect::Raised),
        Some(2) => Some(SpecialEffect::Sunken),
        Some(3) => Some(SpecialEffect::Etched),
        Some(4) => Some(SpecialEffect::Shadowed),
        Some(5) => Some(SpecialEffect::Chiseled),
        _ => None,
    };
    ControlStyle {
        font,
        fore: color(props, "Fore", site, diagnostics),
        back: color(props, "Back", site, diagnostics),
        transparent: props.number::<u8>("BackStyle") == Some(0),
        border,
        margins,
        align,
        effect,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "checked unit conversion for forms output"
)]
fn twips(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(-1);
    }
    let (amount, unit) = if let Some(amount) = text.strip_suffix("cm") {
        (amount, 567)
    } else if let Some(amount) = text.strip_suffix("in").or_else(|| text.strip_suffix('"')) {
        (amount, 1440)
    } else {
        (text, 1)
    };
    let amount = amount.trim();
    let negative = amount.starts_with('-');
    let digits = amount.strip_prefix(['-', '+']).unwrap_or(amount);
    let (head, tail) = digits.split_once(['.', ',']).unwrap_or((digits, ""));
    let scale = 10_i128.checked_pow(u32::try_from(tail.len()).ok()?)?;
    let whole = if head.is_empty() {
        0
    } else {
        parse_integer::<i128>(head)?
    };
    let frac = if tail.is_empty() {
        0
    } else {
        parse_integer::<i128>(tail)?
    };
    if whole < 0
        || frac < 0
        || head.is_empty() && tail.is_empty()
        || !head
            .bytes()
            .chain(tail.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let numerator = whole
        .checked_mul(scale)?
        .checked_add(frac)?
        .checked_mul(unit)?;
    let rounded = numerator.checked_add(scale / 2)? / scale;
    i64::try_from(if negative { -rounded } else { rounded }).ok()
}

fn value_list(budget: &Budget, text: &str) -> Option<Vec<String>> {
    let mut values = Vec::new();
    if text.is_empty() {
        return Some(values);
    }
    budget.charge(text.len() as u64).ok()?;
    budget.work(text.len()).ok()?;
    let entry = || {
        budget.output_records::<String>(1).ok()?;
        budget.charge_text(0).ok()
    };
    entry()?;
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' => quoted = !quoted,
            ';' if !quoted => {
                entry()?;
                values.push(std::mem::take(&mut value));
            }
            _ => value.push(ch),
        }
    }
    values.push(value);
    (!quoted).then_some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_column_widths_and_value_list_delimiters() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        assert_eq!(twips("1440"), Some(1440));
        assert_eq!(twips("2 cm"), Some(1134));
        assert_eq!(twips("1.25 in"), Some(1800));
        assert_eq!(twips("0.5\""), Some(720));
        assert_eq!(twips("0"), Some(0));
        assert_eq!(twips("2 pt"), None);
        assert_eq!(
            value_list(&budget, r#""a;b";"quote ""one""";"#).unwrap(),
            ["a;b", "quote \"one\"", ""]
        );
        assert!(value_list(&budget, "\"open").is_none());
    }
}
