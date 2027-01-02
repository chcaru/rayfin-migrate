//! Zones whose visibility follows a value (Tableau's dynamic zone visibility).
//!
//! The app follows a parameter on a page when the zones it drives there take turns: those of one
//! place stand in one container at one rectangle, and each value the parameter can take shows
//! exactly one of them. A place of zones that float outside every container may also stand empty: a
//! panel that opens over the page. Two worksheets alone in a container may take turns in the box
//! of the one shown at opening (`turn_box`). `turns` holds the rest of the rule. No followed zone
//! moves another, and the layout plan keeps its saved rectangles. A panel a viewer cannot close
//! is not followed, which only the finished app can tell (`stuck`). The app keeps every other such
//! zone as it opens, and names it where a parameter is known to decide about it. A parameter that
//! nothing but zones reads is an input of the app only where a page follows it (`zone_parameters`).

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{
    AppAction, AppInput, AppParameter, AppQueryModule, Blocker, Construct, DashboardModule,
    FollowedParameter, ToggleState, ZoneModule, ZoneRender,
};
use rfm_ir::calc::{BinaryOp, Expr};
use rfm_ir::layout::{DashboardPlan, GeometrySource, Rect, ZoneContent, ZoneKind, ZonePlan};
use rfm_ir::plan::{Literal, ModuleStatus, ParameterDomain, PlanInput};
use rfm_ir::semantic::FieldKind;
use rfm_ir::workbook::{FieldRef, GenericElement};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};

use crate::actions::field_caption;
use crate::buttons::Toggles;
use crate::names::Namespace;
use crate::{Builder, codes};

/// The longest list of values the app follows. The page's code names each value, and its generated
/// tests render the whole dashboard once for each.
const MOST_VALUES: usize = 100;

/// Parameters by the page that follows them: the dashboard and the app input.
pub(crate) type Followed = BTreeSet<(NodeId, String)>;

/// Zones, each with the values that show it and the box the app draws it in.
type Shown<'p> = Vec<(&'p ZonePlan, Vec<Literal>, Rect)>;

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

/// Whether a click on a mark of `sheet` sets the input `key`. A click applies all actions of its
/// chart or none, so one that is refused stops the others.
fn clicked(actions: &[AppAction], key: &str, sheet: &NodeId) -> bool {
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
}

/// Those of `panels` that a viewer could not set again: at a value that shows one of the
/// parameter's zones, no control of it and no chart whose click sets it stands on the page clear of
/// the zones that value shows. With `planned` a chart needs its query: no marks without it. Not
/// asked: what else lies over it, always or by a button or another parameter.
pub(crate) fn stuck(app: &AppInput, panels: &Followed, planned: bool) -> Followed {
    let way = |page: &DashboardModule, key: &str, value: &Literal| {
        let shows = |f: &FollowedParameter| f.input == key && f.values.contains(value);
        let state = |zone: &ZoneModule| {
            let mut states = page.toggles.iter();
            states.find(|t| Some(&t.name) == zone.shown_by.as_ref())
        };
        let follows = |zone: &ZoneModule| state(zone)?.follows.as_ref();
        // On the page at that value and clear of the zones it shows.
        let in_reach = |at: usize| {
            let (zone, later) = (&page.zones[at], &page.zones[at + 1..]);
            let covers = |z: &ZoneModule| {
                let (a, b) = (&zone.rect, &z.rect);
                let across = a.x < b.right() && b.x < a.right();
                let down = a.y < b.bottom() && b.y < a.bottom();
                across && down && follows(z).is_some_and(shows)
            };
            follows(zone).is_none_or(shows) && !later.iter().any(covers)
        };
        // What a button opens counts as open where the viewer can reach the button.
        let button = |zone: &ZoneModule| {
            let id = state(zone)?.button.as_ref()?;
            page.zones.iter().position(|z| z.zone == *id)
        };
        page.zones.iter().enumerate().any(|(at, zone)| {
            let sets = match &zone.content {
                ZoneRender::ParameterControl { input, .. } => input == key,
                ZoneRender::Sheet { sheet, .. } => {
                    let mut own = app.queries.iter().filter(|q| q.sheet == *sheet);
                    let whole = |m: &AppQueryModule| m.status == ModuleStatus::Complete;
                    let sent = own.any(|q| q.dax.is_some() && q.module.as_ref().is_none_or(whole));
                    (sent || !planned) && clicked(&app.actions, key, sheet)
                }
                _ => false,
            };
            sets && in_reach(at) && button(zone).is_none_or(in_reach)
        })
    };
    let mut out = panels.clone();
    out.retain(|(id, key)| {
        app.dashboards.iter().filter(|d| d.id == *id).any(|page| {
            let states = page.toggles.iter().filter_map(|t| t.follows.as_ref());
            let mut values = states.filter(|f| f.input == *key).flat_map(|f| &f.values);
            values.any(|value| !way(page, key, value))
        })
    });
    out
}

impl Builder<'_> {
    /// Gives each zone of `plan` that a parameter's value shows by the rule of `turns` a state
    /// that follows the parameter.
    pub(crate) fn follow(&mut self, plan: &DashboardPlan, toggles: &mut Toggles) {
        let drivers = self.zone_drivers(plan);
        let mut followed = Vec::new();
        let mut panels = Followed::new();
        for AppParameter { key, input, .. } in &self.app_inputs {
            let page = (plan.id.clone(), key.clone());
            let turns = self.turns(plan, toggles, &drivers, key, input);
            let Some((turns, empty)) = turns.filter(|_| !self.held.contains(&page)) else {
                continue;
            };
            if empty {
                panels.insert(page);
            }
            for (zone, values, rect) in turns {
                let input = key.clone();
                followed.push((zone, rect, FollowedParameter { input, values }));
            }
        }
        self.panels.append(&mut panels);
        for (zone, rect, follows) in followed {
            let state = ToggleState {
                name: self.toggle_name(plan, &[zone]),
                button: None,
                follows: Some(follows),
                initially_shown: zone.visibility.initially_visible,
            };
            toggles.followed.insert(zone.id.clone(), state);
            toggles.boxes.insert(zone.id.clone(), rect);
        }
    }

    /// The zones the parameter of `input` drives on the page, and whether a value leaves one of
    /// their places empty. `None` unless all of them take turns and a viewer can set the parameter
    /// there, so that no value leaves the page half changed.
    fn turns<'p>(
        &self,
        plan: &'p DashboardPlan,
        toggles: &Toggles,
        drivers: &BTreeMap<i64, NodeId>,
        key: &str,
        input: &PlanInput,
    ) -> Option<(Shown<'p>, bool)> {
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
            ) if values.len() <= MOST_VALUES => values.clone(),
            _ => return None,
        };
        let driver = |zone: &ZonePlan| zone.zone_id.and_then(|id| drivers.get(&id));
        let yes_no = matches!(default, Literal::Boolean { .. });
        let mut shows: Shown<'_> = Vec::new();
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
            let turn = if yes_no {
                self.turn_box(plan, zone)
            } else {
                None
            };
            shows.push((zone, on, turn.unwrap_or(zone.outer)));
        }
        // How many zones of a place are shown there, over the values.
        let counts = |zone: &ZonePlan, rect: Rect| -> BTreeSet<usize> {
            let here = |value: &Literal| {
                let place = shows
                    .iter()
                    .filter(|(z, _, r)| z.parent == zone.parent && *r == rect);
                place.filter(|(_, on, _)| on.contains(value)).count()
            };
            values.iter().map(here).collect()
        };
        // What is inside a container moves the rest of it, also when the container floats.
        let free = |zone: &ZonePlan| zone.floating && zone.parent.is_none();
        let empty = shows
            .iter()
            .any(|(zone, _, rect)| counts(zone, *rect).contains(&0));
        let one_each = shows.iter().all(|(zone, _, rect)| {
            let mut shown = counts(zone, *rect).into_iter();
            shown.all(|n| n == 1 || (n == 0 && free(zone)))
        });
        // No button and no other zone that a parameter drives decides about one of them or a zone
        // inside it.
        let alone = plan
            .zones
            .iter()
            .filter(|zone| path(plan, zone).any(|z| shows.iter().any(|(s, ..)| s.id == z.id)))
            .all(|zone| {
                zone.visibility.toggled_by.is_empty()
                    && path(plan, zone).filter(|z| driver(z).is_some()).count() == 1
            });
        (!shows.is_empty() && one_each && alone && self.can_set(plan, toggles, key, parameter))
            .then_some((shows, empty))
    }

    /// The box `zone` takes when its turn comes, if it is the closed one of two worksheets alone
    /// in a container: the box of the open one, which fills the container. Tableau gave it that
    /// room in all 12 places seen, wherever the file stored it: horizontal containers without
    /// padding, each inside one that floats. Asked only for a container that floats or lies in
    /// one that does: Tableau was not seen to do so elsewhere.
    fn turn_box(&self, plan: &DashboardPlan, zone: &ZonePlan) -> Option<Rect> {
        let around = path(plan, zone).nth(1)?;
        let inside: Vec<_> = plan
            .zones
            .iter()
            .filter(|z| z.parent == zone.parent)
            .collect();
        let [a, b] = inside[..] else { return None };
        let other = if a.id == zone.id { b } else { a };
        let flow = matches!(
            around.kind,
            ZoneKind::HorizontalContainer | ZoneKind::VerticalContainer
        );
        let worksheets = inside
            .iter()
            .all(|z| matches!(z.content, Some(ZoneContent::Worksheet { .. })));
        let keeps_its_size = self.workbook_zone(plan, &zone.id)?.is_fixed == Some(true);
        (flow
            && around.floating
            && around.geometry == GeometrySource::Stored
            && worksheets
            && !keeps_its_size
            && !zone.visibility.initially_visible
            && other.visibility.initially_visible
            && other.outer == around.inner)
            .then_some(other.outer)
    }

    /// Whether a viewer can set `parameter`, the input `key`, on the page: by its control, or by a
    /// click that the app answers.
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
                Some(ZoneContent::Worksheet { worksheet }) => clicked(&actions, key, worksheet),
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

    /// The parameters that decide about zones, each as the input it would be in the app. Some are
    /// inputs for another reason (`app_inputs`); the others are only where a page follows them.
    pub(crate) fn zone_parameters(&self) -> Vec<PlanInput> {
        let model = self.inputs.model;
        let pages = self.inputs.layout.dashboards.iter();
        pages
            .flat_map(|plan| self.zone_drivers(plan).into_values())
            .flat_map(|field| {
                // A parameter's own field has no calculation.
                let calc = model.field(&field).and_then(|f| f.calc.as_ref());
                calc.map_or_else(
                    || vec![field.clone()],
                    |c| c.dependencies.transitive.parameters.clone(),
                )
            })
            .filter_map(|field| rfm_plan::parameter_input(model, &field))
            .collect()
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
