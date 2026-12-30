//! Zones whose visibility follows a value (Tableau's dynamic zone visibility).
//!
//! The app follows a parameter on a page when the zones it drives there take turns: those of one
//! place stand in one container at one rectangle, and each value the parameter can take shows
//! exactly one of them. `turns` holds the rest of the rule. No followed zone then moves another,
//! so the layout plan holds for every value. The app keeps every other such zone as it opens, and
//! names it where a parameter is known to decide about it.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{AppAction, AppParameter, Blocker, Construct, FollowedParameter, ToggleState};
use rfm_ir::calc::{BinaryOp, Expr};
use rfm_ir::layout::{DashboardPlan, ZoneContent, ZonePlan};
use rfm_ir::plan::{Literal, ParameterDomain, PlanInput};
use rfm_ir::semantic::FieldKind;
use rfm_ir::workbook::{FieldRef, GenericElement};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};

use crate::actions::field_caption;
use crate::buttons::Toggles;
use crate::names::Namespace;
use crate::{Builder, codes};

/// A zone and the containers around it, from the inside out.
pub(crate) fn path<'p>(
    plan: &'p DashboardPlan,
    zone: &'p ZonePlan,
) -> impl Iterator<Item = &'p ZonePlan> {
    std::iter::successors(Some(zone), |z| {
        let parent = z.parent.as_ref()?;
        plan.zones.iter().find(|other| other.id == *parent)
    })
}

/// Whether `test` holds for a parameter's `value`: the parameter itself, or its comparison with a
/// constant. `None` for any other test, and for texts that differ only in case.
fn holds(test: &Expr, value: &Literal) -> Option<bool> {
    let (op, constant) = match (test, value) {
        (Expr::Paren(e), _) => return holds(&e.inner, value),
        (Expr::Parameter(_), Literal::Boolean { value }) => return Some(*value),
        (Expr::Binary(e), _) => match (&*e.left, &*e.right) {
            (Expr::Parameter(_), other) | (other, Expr::Parameter(_)) => (e.op.normalized(), other),
            _ => return None,
        },
        _ => return None,
    };
    let equal = match (constant, value) {
        (Expr::Boolean(c), Literal::Boolean { value }) => c.value == *value,
        (Expr::Number(c), Literal::Integer { value }) => c.as_i64()? == *value,
        (Expr::String(c), Literal::String { value }) => {
            if c.value != *value && c.value.to_lowercase() == value.to_lowercase() {
                return None;
            }
            c.value == *value
        }
        _ => return None,
    };
    match op {
        BinaryOp::Eq => Some(equal),
        BinaryOp::Ne => Some(!equal),
        _ => None,
    }
}

impl Builder<'_> {
    /// Gives each zone of `plan` that takes turns with others by a parameter's value a state that
    /// follows the parameter.
    pub(crate) fn follow(&mut self, plan: &DashboardPlan, toggles: &mut Toggles) {
        let drivers = self.zone_drivers(plan);
        let mut followed = Vec::new();
        for AppParameter { key, input, .. } in &self.app_inputs {
            let turns = self.turns(plan, toggles, &drivers, key, input);
            for (zone, values) in turns.unwrap_or_default() {
                let input = key.clone();
                followed.push((zone, FollowedParameter { input, values }));
            }
        }
        for (zone, follows) in followed {
            let state = ToggleState {
                name: self.toggle_name(plan, &[zone]),
                button: None,
                follows: Some(follows),
                initially_shown: zone.visibility.initially_visible,
            };
            toggles.followed.insert(zone.id.clone(), state);
        }
    }

    /// The zones the parameter of `input` drives on the page, each with the values that show it.
    /// `None` unless all of them take turns and a viewer can set the parameter there, so that no
    /// value leaves the page half changed.
    fn turns<'p>(
        &self,
        plan: &'p DashboardPlan,
        toggles: &Toggles,
        drivers: &BTreeMap<i64, NodeId>,
        key: &str,
        input: &PlanInput,
    ) -> Option<Vec<(&'p ZonePlan, Vec<Literal>)>> {
        let PlanInput::Parameter {
            parameter,
            domain,
            default,
            unread,
            opening: None,
            ..
        } = input
        else {
            return None;
        };
        let values = match (domain, default) {
            _ if !unread.is_empty() => return None,
            (_, Literal::Boolean { .. }) => [false, true]
                .map(|value| Literal::Boolean { value })
                .to_vec(),
            (
                ParameterDomain::List { values },
                Literal::Integer { .. } | Literal::String { .. },
            ) => values.clone(),
            _ => return None,
        };
        let driver = |zone: &ZonePlan| zone.zone_id.and_then(|id| drivers.get(&id));
        let mut shows: Vec<(&ZonePlan, Vec<Literal>)> = Vec::new();
        for zone in &plan.zones {
            let Some(field) = driver(zone) else { continue };
            let calc = self.inputs.model.field(field)?.calc.as_ref();
            let reads =
                calc.is_some_and(|c| c.dependencies.transitive.parameters.contains(parameter));
            if field != parameter && !reads {
                continue;
            }
            let mut on = Vec::new();
            for value in &values {
                let shown = match value {
                    Literal::Boolean { value } if field == parameter => *value,
                    _ => holds(calc?.expr.as_ref()?, value)?,
                };
                if shown {
                    on.push(value.clone());
                }
            }
            if on.contains(default) != zone.visibility.initially_visible {
                return None;
            }
            shows.push((zone, on));
        }
        let same_place = |a: &ZonePlan, b: &ZonePlan| a.parent == b.parent && a.outer == b.outer;
        let one_each = shows.iter().all(|(zone, _)| {
            values.iter().all(|value| {
                let here = shows
                    .iter()
                    .filter(|(z, on)| same_place(z, zone) && on.contains(value));
                here.count() == 1
            })
        });
        // No button and no other zone that a parameter drives decides about one of them or a zone
        // inside it.
        let alone = plan
            .zones
            .iter()
            .filter(|zone| path(plan, zone).any(|z| shows.iter().any(|(s, _)| s.id == z.id)))
            .all(|zone| {
                zone.visibility.toggled_by.is_empty()
                    && path(plan, zone).filter(|z| driver(z).is_some()).count() == 1
            });
        (!shows.is_empty() && one_each && alone && self.can_set(plan, toggles, key, parameter))
            .then_some(shows)
    }

    /// Whether a viewer can set `parameter`, the input `key`, on the page: by its control, or by a
    /// click that the app answers. A click applies all actions of its chart or none, so one that
    /// is refused stops the others.
    fn can_set(
        &self,
        plan: &DashboardPlan,
        toggles: &Toggles,
        key: &str,
        parameter: &NodeId,
    ) -> bool {
        // Only what is served or refused is read: these names are not the app's. The app can still
        // refuse a filter action served or left out here, once every chart and value list is made.
        // It also refuses a mark that lacks a field of a served one, which is not asked here.
        let actions = self.built_actions(&mut Namespace::new()).actions;
        let clicked = |sheet: &NodeId| {
            let sets = |action: &AppAction| match action {
                AppAction::Parameter {
                    parameter, sources, ..
                } => parameter == key && sources.iter().any(|s| s.sheet == *sheet),
                _ => false,
            };
            let stops = |action: &AppAction| match action {
                AppAction::Refused { sources, .. } => sources.contains(sheet),
                _ => false,
            };
            actions.iter().any(sets) && !actions.iter().any(stops)
        };
        plan.zones
            .iter()
            .filter(|z| z.visibility.initially_visible || toggles.shown_by(plan, z).is_some())
            .any(|zone| match &zone.content {
                Some(ZoneContent::Parameter {
                    parameter: Some(shown),
                    mode,
                    ..
                }) => {
                    let control = self.parameter_control(shown, mode.as_deref(), true, None);
                    self.parameter_field(shown).as_ref() == Some(parameter) && control.is_ok()
                }
                Some(ZoneContent::Worksheet { worksheet }) => clicked(worksheet),
                _ => false,
            })
    }

    /// One warning and one omission per field that shows or hides zones of `plan` by a parameter;
    /// `drawable` holds the zones that draw something, hidden or not.
    pub(crate) fn zone_visibility(
        &mut self,
        plan: &DashboardPlan,
        toggles: &Toggles,
        drawable: &BTreeSet<NodeId>,
    ) -> Vec<Blocker> {
        let drivers = self.zone_drivers(plan);
        let mut found: BTreeMap<_, BTreeMap<(bool, i64), BTreeSet<String>>> = BTreeMap::new();
        for leaf in plan.zones.iter().filter(|z| drawable.contains(&z.id)) {
            let mut next = Some(leaf);
            while let Some(zone) = next {
                let driver = zone
                    .zone_id
                    .filter(|_| !toggles.followed.contains_key(&zone.id))
                    .and_then(|id| Some((id, drivers.get(&id)?)));
                if let Some((id, field)) = driver {
                    let shown = zone.visibility.initially_visible;
                    let zones = found.entry(field).or_default();
                    let sheets = zones.entry((shown, id)).or_default();
                    if let Some(ZoneContent::Worksheet { worksheet }) = &leaf.content
                        && leaf.visibility.initially_visible == shown
                    {
                        sheets.insert(worksheet.segments().map(|s| format!("`{s}`")).collect());
                    }
                }
                let parent = zone.parent.as_ref();
                next = parent.and_then(|p| plan.zones.iter().find(|z| z.id == *p));
            }
        }
        let mut out = Vec::new();
        for (field, zones) in found {
            let mut detail = format!(
                "Tableau shows or hides zones of `{}` by `{}`, which the app does not follow",
                plan.name,
                field_caption(self.inputs.model, field)
            );
            for ((shown, zone), sheets) in zones {
                detail += &format!("; zone {zone}");
                if !sheets.is_empty() {
                    let sheets: Vec<_> = sheets.into_iter().collect();
                    detail += &format!(" ({})", sheets.join(", "));
                }
                detail += if shown {
                    " is always shown and may cover what Tableau would show in its place"
                } else {
                    " is never shown there"
                };
            }
            self.warn(
                Diagnostic::warning(codes::ZONE_VISIBILITY, detail.clone())
                    .with_support(SupportLevel::Unsupported)
                    .with_node(plan.id.clone()),
            );
            out.push(Blocker {
                construct: Construct::ZoneVisibility,
                detail,
            });
        }
        out
    }

    /// The parameter, or the calculation that reads one, that drives each zone of the dashboard in
    /// the workbook's data graph.
    fn zone_drivers(&self, plan: &DashboardPlan) -> BTreeMap<i64, NodeId> {
        let workbook = self.inputs.workbook;
        let dashboard = workbook.dashboards.iter().find(|d| d.id == plan.id);
        let Some(uuid) = dashboard.and_then(|d| d.uuid.as_ref()) else {
            return BTreeMap::new();
        };
        let graphs = workbook.datagraph.iter().flat_map(|d| &d.children);
        let nodes: Vec<&GenericElement> = graphs
            .flat_map(|g| &g.children)
            .flat_map(|list| &list.children)
            .collect();
        let at =
            |key: &str, value: &String| nodes.iter().find(|n| n.attributes.get(key) == Some(value));
        let driver = |zone: &GenericElement| {
            let edge = at("to", zone.attributes.get("visibility-input-guid")?)?;
            let source = at("value-output-guid", edge.attributes.get("from")?)?;
            let name = FieldRef::parse(source.attributes.get("fieldname")?)?;
            let field = self.inputs.model.fields.iter().find(|f| {
                name.datasource.as_deref() == Some(f.datasource.as_str()) && f.name == name.name
            })?;
            let calc = field.calc.as_ref();
            (field.kind == FieldKind::Parameter
                || calc.is_some_and(|c| !c.dependencies.transitive.parameters.is_empty()))
            .then(|| field.id.clone())
        };
        nodes
            .iter()
            .filter(|n| n.attributes.get("dashboard-identifier") == Some(uuid))
            .filter_map(|n| Some((n.attributes.get("zone-id")?.parse().ok()?, driver(n)?)))
            .collect()
    }
}
