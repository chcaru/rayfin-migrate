//! The app's actions (`state/actions.ts`): the data plan's action record
//! ([`rfm_ir::plan::ActionPlan`]) and the semantic model's on-select parameter actions, as each
//! drawn source chart answers a selection of its marks.
//! A chart whose workbook filters its own selected mark away from one literal to another runs its
//! actions and clears them in the same click ([`selects_once`]).
//!
//! A filter action reads a mark through the pane its layer draws: the record says, pane by pane,
//! which result columns carry the action's fields, and each becomes a key of the sheet's query
//! fields. A parameter action reads its source field from each selected mark, on the sources
//! whose marks carry that field (Tableau's action on a field the marks do not carry sets
//! nothing; `rfm_pipeline::scenario`'s rule). Whatever the app cannot answer exactly is refused
//! on its sources by name ([`AppAction::Refused`]): a selection there changes nothing and the
//! chart says why, and the sheet carries an omission ([`Construct::Actions`]). Never a selection
//! that silently does something other than Tableau.
//!
//! Filter, parameter and named-field highlight actions on select are wired. A highlight dims
//! non-matching marks on its drawn targets. An action left out carries an omission on each
//! drawn source naming why ([`unwired`] and [`highlight_action`]):
//! one on hover (`activationHover`), from the tooltip menu (`activationMenu`, which the
//! workbook writes with no activation type) or with an activation the tool does not know
//! (`activationUnknown`); a URL, navigation or set action (`urlAction`, `navigationAction`,
//! `setAction`) or one of a kind the tool does not know (`actionTypeUnknown`). A highlight with
//! no usable plan record is left out as `highlightAction`; a drawn source missing from a record
//! is `highlightSourceUnplanned`, unless the plan refuses the whole action. Its record and charts
//! may leave all or part of it out as `activationHover`, `highlightAllFields`, `highlightField`
//! or `highlightTarget`. A filter action the data plan cannot serve is left out as
//! `filterTargetUnplanned` (absent from the plan's record: no worksheet it filters is planned
//! with its filter), `filterSourceUnplanned` (a drawn source with no planned query) or
//! `filterTargetNotDrawn` (no worksheet it filters is drawn from a planned query); one it can
//! serve as `selectionFieldAbsent`, on a source whose click also sets a parameter, when no mark
//! there carries all its fields; a parameter
//! action as `parameterUnread` (nothing the app draws reads the parameter). A parameter action
//! that sets the parameter the same way from the same marks as another is not left out: the
//! other is wired for it on that source and lists it (`standsFor`), and an info diagnostic names
//! the pair (`parameterDuplicate`). If no target is wired, one omission on the source joins the
//! reasons for leaving out its targets. On a source the app draws as a placeholder nothing can be
//! selected: each action naming it carries an omission there (`sourceNotDrawn`, [`undrawn_sources`]),
//! as a whole when it has no drawn source left.
//! None is a refusal of the selection: the kit applies every action of a
//! source together or none, and a click in Tableau still fires the source's actions on select.
//! An action whose workbook writes no activation type is Tableau's tooltip-menu action: a click
//! fired none of the six such actions captured, while the typed actions on the same click fired,
//! and its caption is a link in the mark's tooltip that runs it.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{
    AppAction, AppActionPane, AppActionSource, AppActionTarget, AppDomain, AppHighlightTarget,
    AppParameter, AppParameterClearing, AppParameterSource, AppSelection, Blocker, Construct,
    DashboardModule, ParameterCombine, QueryModule, SheetModule, ZoneRender,
};
use rfm_ir::calc::Expr;
use rfm_ir::plan::{
    ActionPlan, HighlightPlan, HighlightRefusal, HighlightTarget, Literal, PlanInput, ScalarType,
    SelectionSource, SourceGrain,
};
use rfm_ir::semantic::{
    ActionClearing, ActionInfo, ActionType, ParameterClearing, Place, ResolvedField, SemanticModel,
};
use rfm_ir::visual::WorksheetPlan;
use rfm_ir::workbook::{Activation, Workbook};
use rfm_ir::{Diagnostic, Diagnostics, NodeId, SupportLevel};

use crate::codes;
use crate::names::{Namespace, camel};

/// What the actions are built from.
pub struct Context<'a> {
    pub model: &'a SemanticModel,
    pub workbook: &'a Workbook,
    pub record: &'a [ActionPlan],
    pub highlights: &'a [HighlightPlan],
    pub sheets: &'a [SheetModule],
    pub queries: &'a [QueryModule],
    pub domains: &'a [AppDomain],
    pub inputs: &'a [AppParameter],
    /// The layers each drawn map leaves out (`mapLayer`), by worksheet: the pane each follows,
    /// and the layer described.
    pub undrawn: &'a BTreeMap<NodeId, Vec<(NodeId, String)>>,
}

/// The actions, the charts that apply them, and the omission of each sheet a refusal is on (by
/// index in [`Context::sheets`]).
pub struct Built {
    pub actions: Vec<AppAction>,
    pub selections: Vec<AppSelection>,
    pub omissions: Vec<(usize, Blocker)>,
    pub diagnostics: Diagnostics,
}

/// A drawn source chart.
struct Source<'a> {
    index: usize,
    sheet: &'a SheetModule,
    plan: &'a WorksheetPlan,
    query: &'a QueryModule,
    /// The pane each layer draws; `None` when one does not resolve.
    layer_panes: Option<Vec<usize>>,
    /// The layers of a map its component does not draw: no mark of theirs can be selected.
    undrawn: &'a [(NodeId, String)],
}

/// One action of the workbook, before its export is named.
enum Draft {
    Filter {
        id: NodeId,
        caption: String,
        sources: Vec<AppActionSource>,
        targets: Vec<AppActionTarget>,
    },
    Parameter {
        id: NodeId,
        caption: String,
        sources: Vec<AppParameterSource>,
        parameter: String,
        combine: ParameterCombine,
        clearing: AppParameterClearing,
    },
    Refused {
        id: NodeId,
        caption: String,
        sources: Vec<NodeId>,
        construct: &'static str,
        reason: String,
    },
    Highlight {
        id: NodeId,
        caption: String,
        fields: Vec<String>,
        sources: Vec<AppActionSource>,
        targets: Vec<AppHighlightTarget>,
    },
}

impl Draft {
    fn id(&self) -> &NodeId {
        match self {
            Self::Filter { id, .. }
            | Self::Parameter { id, .. }
            | Self::Refused { id, .. }
            | Self::Highlight { id, .. } => id,
        }
    }

    fn sources(&self) -> Vec<&NodeId> {
        match self {
            Self::Filter { sources, .. } | Self::Highlight { sources, .. } => {
                sources.iter().map(|s| &s.sheet).collect()
            }
            Self::Parameter { sources, .. } => sources.iter().map(|s| &s.sheet).collect(),
            Self::Refused { sources, .. } => sources.iter().collect(),
        }
    }

    fn named<'s>(
        self,
        values: &mut Namespace,
        sources: &BTreeMap<&'s NodeId, Source<'_>>,
        by_sheet: &mut BTreeMap<&'s NodeId, Vec<String>>,
    ) -> AppAction {
        let base = match &self {
            Self::Refused { caption, .. } => format!("{caption} refused"),
            Self::Filter { caption, .. }
            | Self::Parameter { caption, .. }
            | Self::Highlight { caption, .. } => caption.clone(),
        };
        let export = values.claim(&camel(&base, "action"), "Action", "");
        for sheet in self.sources() {
            if let Some((key, _)) = sources.get_key_value(sheet) {
                by_sheet.entry(key).or_default().push(export.clone());
            }
        }
        match self {
            Self::Filter {
                id,
                caption,
                sources,
                targets,
            } => AppAction::Filter {
                id,
                caption,
                export,
                sources,
                targets,
            },
            Self::Parameter {
                id,
                caption,
                sources,
                parameter,
                combine,
                clearing,
            } => AppAction::Parameter {
                id,
                caption,
                export,
                sources,
                parameter,
                combine,
                clearing,
            },
            Self::Refused {
                id,
                caption,
                sources,
                construct,
                reason,
            } => AppAction::Refused {
                id,
                caption,
                export,
                sources,
                construct: construct.to_owned(),
                reason,
            },
            Self::Highlight {
                id,
                caption,
                fields,
                sources,
                targets,
            } => AppAction::Highlight {
                id,
                caption,
                export,
                fields,
                sources,
                targets,
            },
        }
    }
}

fn caption_of(action: &ActionInfo) -> String {
    action
        .caption
        .clone()
        .unwrap_or_else(|| action.name.clone())
}

/// Builds the app's actions.
pub fn build(cx: &Context<'_>, values: &mut Namespace) -> Built {
    let mut sources: BTreeMap<&NodeId, Source<'_>> = BTreeMap::new();
    for (index, sheet) in cx.sheets.iter().enumerate() {
        // Only the Tableau builder calls this, and it writes a plan for every worksheet.
        debug_assert!(
            sheet.plan.is_some(),
            "the Tableau builder supplies a layout plan for every worksheet"
        );
        let Some(plan) = &sheet.plan else {
            continue;
        };
        let Some(chart) = sheet.chart.as_ref().filter(|_| sheet.blockers.is_empty()) else {
            continue;
        };
        let Some(query) = cx.queries.iter().find(|q| q.name == sheet.query) else {
            continue;
        };
        let panes = cx
            .workbook
            .worksheets
            .iter()
            .find(|w| w.id == sheet.id)
            .map(|w| &w.panes);
        let layer_panes = chart
            .layers
            .iter()
            .map(|layer| {
                let pane = &plan
                    .layers
                    .iter()
                    .find(|l| l.index == layer.plan_layer)?
                    .pane;
                panes?.iter().position(|p| p.id == *pane)
            })
            .collect::<Option<Vec<usize>>>();
        sources.insert(
            &sheet.id,
            Source {
                index,
                sheet,
                plan,
                query,
                layer_panes,
                undrawn: cx.undrawn.get(&sheet.id).map_or(&[][..], Vec::as_slice),
            },
        );
    }

    let mut drafts = Vec::new();
    let mut unselectable = Vec::new();
    let mut left_out = Vec::new();
    for action in cx.record {
        filter_action(
            cx,
            &sources,
            action,
            &mut drafts,
            &mut unselectable,
            &mut left_out,
        );
    }
    unrecorded_filter_actions(cx, &sources, &mut left_out);
    let mut parameter_actions: Vec<&ActionInfo> = cx
        .model
        .actions
        .iter()
        .filter(|a| a.action_type == ActionType::Parameter)
        .collect();
    parameter_actions.sort_by(|a, b| a.id.cmp(&b.id));
    let mut parameters = Vec::new();
    for action in parameter_actions {
        parameter_action(
            cx,
            &sources,
            action,
            &mut parameters,
            &mut unselectable,
            &mut left_out,
        );
    }
    let mut duplicates = Vec::new();
    refuse_conflicts(cx, &sources, &mut parameters, &mut duplicates);
    keep_parameter_clicks(&sources, &parameters, &mut drafts, &mut left_out);
    drafts.extend(parameters);
    drafts.sort_by(|a, b| a.id().cmp(b.id()));

    let mut built = Built {
        actions: Vec::new(),
        selections: Vec::new(),
        omissions: Vec::new(),
        diagnostics: Diagnostics::new(),
    };
    for note in duplicates {
        built.diagnostics.push(note);
    }
    unwired_actions(cx, &sources, &mut built);
    for note in left_out {
        action_omission(&mut built, note.source, note.detail());
    }
    undrawn_sources(cx, &sources, &mut built);
    let mut highlights = Vec::new();
    for action in cx.highlights {
        highlight_action(
            cx,
            &sources,
            action,
            &mut highlights,
            &mut built,
            &mut unselectable,
        );
    }
    for note in unselectable {
        let detail = format!(
            "a selection of the marks of the layer the map does not draw ({}) cannot drive the \
             action `{}`",
            note.layer, note.caption
        );
        built.diagnostics.push(
            Diagnostic::warning(
                codes::ACTION_REFUSED,
                format!("worksheet `{}`: {detail}", note.source.sheet.name),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(note.source.sheet.id.clone()),
        );
        built.omissions.push((
            note.source.index,
            Blocker {
                construct: Construct::Actions,
                detail,
            },
        ));
    }
    let mut by_sheet: BTreeMap<&NodeId, Vec<String>> = BTreeMap::new();
    for draft in drafts {
        if let Draft::Refused {
            caption,
            sources: refused,
            construct,
            reason,
            ..
        } = &draft
        {
            for sheet in refused {
                let Some(source) = sources.get(sheet) else {
                    continue;
                };
                let detail = format!(
                    "a selection through the action `{caption}` is refused ({construct}): {reason}"
                );
                built.diagnostics.push(
                    Diagnostic::warning(
                        codes::ACTION_REFUSED,
                        format!("worksheet `{}`: {detail}", source.sheet.name),
                    )
                    .with_support(SupportLevel::Unsupported)
                    .with_node(sheet.clone()),
                );
                built.omissions.push((
                    source.index,
                    Blocker {
                        construct: Construct::Actions,
                        detail,
                    },
                ));
            }
        }
        built
            .actions
            .push(draft.named(values, &sources, &mut by_sheet));
    }
    for draft in highlights {
        built
            .actions
            .push(draft.named(values, &sources, &mut by_sheet));
    }
    let mut ordered: Vec<&Source<'_>> = sources.values().collect();
    ordered.sort_by_key(|s| s.index);
    for source in ordered {
        let Some(actions) = by_sheet.remove(&source.sheet.id) else {
            continue;
        };
        let layers = source
            .sheet
            .chart
            .as_ref()
            .map_or(0, |chart| chart.layers.len());
        built.selections.push(AppSelection {
            sheet: source.sheet.id.clone(),
            export: values.claim_selection(&source.sheet.name),
            layer_panes: source
                .layer_panes
                .clone()
                .unwrap_or_else(|| vec![0; layers]),
            actions,
            once: selects_once(cx.model, &source.sheet.id),
        });
    }
    built
}

/// An unwired on-select filter can clear a co-source even though the app cannot apply the filter.
/// Only sources with an existing handler on the same dashboard can hold selections to clear.
pub fn set_co_sources(
    model: &SemanticModel,
    actions: &[AppAction],
    sheets: &[SheetModule],
    selections: &[AppSelection],
    dashboards: &mut [DashboardModule],
) {
    let registered: BTreeSet<_> = selections.iter().map(|s| &s.sheet).collect();
    let selectable: BTreeMap<_, _> = sheets
        .iter()
        .filter(|s| registered.contains(&s.id))
        .map(|s| (&s.id, &s.dom_id))
        .collect();
    let wired: BTreeSet<_> = actions
        .iter()
        .map(|action| match action {
            AppAction::Filter { id, .. }
            | AppAction::Parameter { id, .. }
            | AppAction::Refused { id, .. }
            | AppAction::Highlight { id, .. } => id,
        })
        .collect();
    let unwired: Vec<_> = model
        .actions
        .iter()
        .filter(|a| {
            a.action_type == ActionType::Filter
                && a.activation == Some(Activation::Select)
                && !wired.contains(&a.id)
        })
        .collect();
    for dashboard in dashboards {
        // Only the Tableau builder calls this, and it writes a plan for every page.
        debug_assert!(
            dashboard.plan.is_some() && dashboard.page.is_none(),
            "the Tableau builder supplies a layout plan for every page"
        );
        if !dashboard
            .page_spec()
            .is_ok_and(|page| page.kind.is_dashboard())
        {
            continue;
        }
        let drawn: BTreeSet<_> = dashboard
            .zones
            .iter()
            .filter_map(|z| match &z.content {
                ZoneRender::Sheet { sheet, .. } => Some(sheet),
                _ => None,
            })
            .collect();
        dashboard.co_sources = unwired
            .iter()
            .filter_map(|action| {
                let group: Vec<_> = action
                    .sources
                    .iter()
                    .filter(|source| drawn.contains(source))
                    .filter_map(|source| selectable.get(source).map(|id| (*id).clone()))
                    .collect();
                (group.len() >= 2).then_some(group)
            })
            .collect();
    }
}

/// The default reason the app leaves `action` out.
fn unwired(action: &ActionInfo) -> Option<(&'static str, String)> {
    let kind = match action.action_type {
        ActionType::Filter | ActionType::Parameter => None,
        ActionType::Highlight => Some(("highlightAction", "the app does not highlight marks")),
        ActionType::Url => Some(("urlAction", "the app opens no URL from a mark")),
        ActionType::Navigation => Some((
            "navigationAction",
            "the app does not open another sheet from a mark",
        )),
        ActionType::Set => Some((
            "setAction",
            "the app does not change a set's members from a selection",
        )),
        ActionType::Other => Some((
            "actionTypeUnknown",
            "the tool does not know what the action does",
        )),
    };
    if let Some((construct, reason)) = kind {
        return Some((construct, reason.to_owned()));
    }
    match &action.activation {
        Some(Activation::Select) => None,
        Some(Activation::Hover) => Some((
            "activationHover",
            "Tableau runs it when the pointer rests on a mark, and the app wires only actions on \
             select"
                .to_owned(),
        )),
        // Tableau writes no activation type for an action run from the tooltip menu.
        Some(Activation::Menu) | None => Some((
            "activationMenu",
            "Tableau runs it from a mark's tooltip menu, and the app wires only actions on select"
                .to_owned(),
        )),
        Some(Activation::Unknown(t)) => Some((
            "activationUnknown",
            format!("the workbook names an activation `{t}` the tool does not know"),
        )),
    }
}

/// An omission and a warning on each drawn source not covered by its highlight record,
/// or where the app otherwise does not wire the action ([`unwired`]), by action id.
/// A parameter action is left out only on sources whose marks carry its field, as
/// [`parameter_action`] declares it (Tableau's sets nothing on the others).
fn unwired_actions(cx: &Context<'_>, sources: &BTreeMap<&NodeId, Source<'_>>, built: &mut Built) {
    let mut actions: Vec<(&ActionInfo, (&'static str, String))> = cx
        .model
        .actions
        .iter()
        .filter_map(|a| Some((a, unwired(a)?)))
        .collect();
    actions.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    for (action, (construct, reason)) in actions {
        let highlight = if action.action_type == ActionType::Highlight {
            cx.highlights.iter().find(|plan| plan.id == action.id)
        } else {
            None
        };
        // highlight_action accounts for every drawn source of a whole refusal or invalid record.
        if highlight.is_some_and(|plan| {
            whole_highlight_refusals(plan).next().is_some()
                || highlight_record_error(plan).is_some()
        }) {
            continue;
        }
        let (construct, reason) = if highlight.is_some() {
            (
                "highlightSourceUnplanned",
                "its source worksheet has no planned query",
            )
        } else {
            (construct, reason.as_str())
        };
        let caption = caption_of(action);
        let mut drawn: Vec<&Source<'_>> = action
            .sources
            .iter()
            .filter_map(|s| sources.get(s))
            .filter(|s| {
                action.action_type != ActionType::Parameter
                    || marks_carry(cx.model, &s.sheet.id, action)
            })
            .filter(|s| {
                highlight.is_none_or(|plan| !plan.sources.iter().any(|p| p.worksheet == s.sheet.id))
            })
            .collect();
        drawn.sort_by_key(|s| s.index);
        drawn.dedup_by_key(|s| s.index);
        for source in drawn {
            let detail = format!("the action `{caption}` is left out ({construct}): {reason}");
            action_omission(built, source, detail);
        }
    }
}

/// An omission and a warning (`sourceNotDrawn`) on each source of an action that the app draws
/// as a placeholder, by action id: nothing there can be selected. The action is left out as a
/// whole when it has no drawn source, and on that worksheet otherwise. A parameter action counts
/// only sources whose marks carry its field, as [`unwired_actions`] does.
fn undrawn_sources(cx: &Context<'_>, sources: &BTreeMap<&NodeId, Source<'_>>, built: &mut Built) {
    let mut actions: Vec<&ActionInfo> = cx.model.actions.iter().collect();
    actions.sort_by(|a, b| a.id.cmp(&b.id));
    for action in actions {
        let carries = |sheet: &NodeId| {
            action.action_type != ActionType::Parameter || marks_carry(cx.model, sheet, action)
        };
        let undrawn: Vec<(usize, &SheetModule)> = cx
            .sheets
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                action.sources.contains(&s.id) && !sources.contains_key(&s.id) && carries(&s.id)
            })
            .filter(|(_, s)| s.chart.is_none() || !s.blockers.is_empty())
            .collect();
        if undrawn.is_empty() {
            continue;
        }
        let whole = !action
            .sources
            .iter()
            .any(|s| sources.contains_key(s) && carries(s));
        let caption = caption_of(action);
        let scope = if whole { "" } else { " on this worksheet" };
        for (index, sheet) in undrawn {
            let mut constructs: Vec<&str> = sheet
                .blockers
                .iter()
                .map(|b| b.construct.as_str())
                .collect();
            if constructs.is_empty() {
                constructs.push(Construct::Sheet.as_str());
            }
            constructs.sort_unstable();
            constructs.dedup();
            let detail = format!(
                "the action `{caption}` is left out{scope} (sourceNotDrawn): its source worksheet \
                 `{}` is drawn as a placeholder ({})",
                sheet.name,
                constructs.join(", ")
            );
            built.diagnostics.push(
                Diagnostic::warning(
                    codes::ACTION_REFUSED,
                    format!("worksheet `{}`: {detail}", sheet.name),
                )
                .with_support(SupportLevel::Unsupported)
                .with_node(sheet.id.clone()),
            );
            built.omissions.push((
                index,
                Blocker {
                    construct: Construct::Actions,
                    detail,
                },
            ));
        }
    }
}

fn action_omission(built: &mut Built, source: &Source<'_>, detail: String) {
    built.diagnostics.push(
        Diagnostic::warning(
            codes::ACTION_REFUSED,
            format!("worksheet `{}`: {detail}", source.sheet.name),
        )
        .with_support(SupportLevel::Unsupported)
        .with_node(source.sheet.id.clone()),
    );
    built.omissions.push((
        source.index,
        Blocker {
            construct: Construct::Actions,
            detail,
        },
    ));
}

/// An action left out on one drawn source for a reason found while wiring it: an omission and a
/// warning there ([`action_omission`]). `whole` when the action is wired on no source.
struct LeftOut<'s> {
    source: &'s Source<'s>,
    caption: String,
    construct: &'static str,
    reason: String,
    whole: bool,
}

impl LeftOut<'_> {
    fn detail(&self) -> String {
        let scope = if self.whole { "" } else { " on this worksheet" };
        format!(
            "the action `{}` is left out{scope} ({}): {}",
            self.caption, self.construct, self.reason
        )
    }
}

/// The drawn sources of `action` in the order of the sheets, once each.
fn drawn_sources<'s>(
    sources: &'s BTreeMap<&NodeId, Source<'s>>,
    action: &ActionInfo,
) -> Vec<&'s Source<'s>> {
    let mut drawn: Vec<&Source<'_>> = action
        .sources
        .iter()
        .filter_map(|s| sources.get(s))
        .collect();
    drawn.sort_by_key(|s| s.index);
    drawn.dedup_by_key(|s| s.index);
    drawn
}

/// Each on-select filter action the data plan's action record does not hold, on its drawn
/// sources (`filterTargetUnplanned`): the record holds every such action that sets an input, so
/// no worksheet it filters is planned with its filter, and a selection there filters nothing.
fn unrecorded_filter_actions<'s>(
    cx: &Context<'_>,
    sources: &'s BTreeMap<&NodeId, Source<'s>>,
    left_out: &mut Vec<LeftOut<'s>>,
) {
    let recorded: BTreeSet<&NodeId> = cx.record.iter().map(|a| &a.id).collect();
    let mut actions: Vec<&ActionInfo> = cx
        .model
        .actions
        .iter()
        .filter(|a| {
            a.action_type == ActionType::Filter
                && a.activation == Some(Activation::Select)
                && !recorded.contains(&a.id)
        })
        .collect();
    actions.sort_by(|a, b| a.id.cmp(&b.id));
    for action in actions {
        let caption = caption_of(action);
        left_out.extend(
            drawn_sources(sources, action)
                .into_iter()
                .map(|source| LeftOut {
                    source,
                    caption: caption.clone(),
                    construct: "filterTargetUnplanned",
                    reason: "no worksheet it filters is planned with its filter".to_owned(),
                    whole: true,
                }),
        );
    }
}

/// A layer of a served source whose marks Tableau lets a viewer select for an action, and the
/// map does not draw.
struct Unselectable<'s> {
    source: &'s Source<'s>,
    caption: String,
    layer: String,
}

fn whole_highlight_refusals(plan: &HighlightPlan) -> impl Iterator<Item = &HighlightRefusal> {
    plan.refused
        .iter()
        .filter(|r| r.construct != "highlightTarget")
}

fn highlight_record_error(plan: &HighlightPlan) -> Option<&'static str> {
    let mut whole = whole_highlight_refusals(plan);
    if let Some(first) = whole.next()
        && whole.any(|r| r.construct != first.construct)
    {
        return Some("the plan refuses it under different constructs");
    }
    if plan.targets.iter().any(|target| target.grains.is_empty()) {
        return Some("the plan carries a target without grains");
    }
    if plan
        .refused
        .iter()
        .any(|r| r.construct == "highlightTarget" && r.worksheet.is_none())
    {
        return Some("a target refusal does not name its target");
    }
    None
}

fn omit_highlight_on_drawn_sources(
    cx: &Context<'_>,
    sources: &BTreeMap<&NodeId, Source<'_>>,
    plan: &HighlightPlan,
    built: &mut Built,
    construct: &str,
    reason: &str,
) {
    let Some(action) = cx.model.actions.iter().find(|action| action.id == plan.id) else {
        return;
    };
    let caption = caption_of(action);
    let mut affected: Vec<_> = action
        .sources
        .iter()
        .filter_map(|id| sources.get(id))
        .collect();
    affected.sort_by_key(|s| s.index);
    affected.dedup_by_key(|s| s.index);
    for source in affected {
        action_omission(
            built,
            source,
            format!("the action `{caption}` is left out ({construct}): {reason}"),
        );
    }
}

fn highlight_target_name<'a>(cx: &'a Context<'_>, id: &'a NodeId) -> &'a str {
    cx.sheets
        .iter()
        .find(|s| &s.id == id)
        .map(|s| s.name.as_str())
        .or_else(|| cx.model.worksheet(id).map(|w| w.name.as_str()))
        .unwrap_or_else(|| id.as_str())
}

/// Builds the drawn parts of a highlight action without refusing the source's selection.
fn highlight_action<'s>(
    cx: &Context<'_>,
    sources: &'s BTreeMap<&NodeId, Source<'s>>,
    plan: &HighlightPlan,
    drafts: &mut Vec<Draft>,
    built: &mut Built,
    unselectable: &mut Vec<Unselectable<'s>>,
) {
    if let Some(reason) = highlight_record_error(plan) {
        invalid_highlight(cx, sources, built, plan, reason);
        return;
    }
    let mut whole = whole_highlight_refusals(plan);
    if let Some(first) = whole.next() {
        let reasons = std::iter::once(first)
            .chain(whole)
            .map(|r| r.reason.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        omit_highlight_on_drawn_sources(cx, sources, plan, built, &first.construct, &reasons);
        return;
    }

    let caption = &plan.caption;
    let drawn = plan
        .sources
        .iter()
        .filter_map(|s| Some((sources.get(&s.worksheet)?, s)));
    let mut served = Vec::new();
    for (source, selection) in drawn {
        let panes = if selection.grains.is_empty() {
            Err(no_action_field())
        } else {
            selection_panes(cx, source, selection)
        };
        match panes {
            Ok(panes) => served.push((source, panes)),
            Err((construct, reason)) => action_omission(
                built,
                source,
                format!("the action `{caption}` is left out ({construct}): {reason}"),
            ),
        }
    }
    if served.is_empty() {
        return;
    }

    let mut targets = Vec::new();
    let mut missed = Vec::new();
    for target in &plan.targets {
        match highlight_target(sources, target, &plan.fields) {
            Ok(fields) => targets.push(AppHighlightTarget {
                sheet: target.worksheet.clone(),
                fields,
            }),
            Err(reason) => missed.push((&target.worksheet, reason)),
        }
    }
    missed.extend(
        plan.refused
            .iter()
            .filter(|r| r.construct == "highlightTarget")
            .filter_map(|r| Some((r.worksheet.as_ref()?, r.reason.clone()))),
    );
    if targets.is_empty() {
        let mut reasons = vec!["no target of the action is drawn".to_owned()];
        reasons.extend(
            missed
                .iter()
                .map(|(id, reason)| format!("`{}`: {reason}", highlight_target_name(cx, id))),
        );
        let reason = reasons.join("; ");
        for (source, _) in served {
            action_omission(
                built,
                source,
                format!("the action `{caption}` is left out (highlightTarget): {reason}"),
            );
        }
        return;
    }
    for (id, reason) in missed {
        let target = highlight_target_name(cx, id);
        for (source, _) in &served {
            action_omission(
                built,
                source,
                format!(
                    "the action `{caption}` does not highlight `{target}` (highlightTarget): {reason}"
                ),
            );
        }
    }
    for (source, _) in &served {
        unselectable.extend(source.undrawn.iter().map(|(_, layer)| Unselectable {
            source,
            caption: caption.clone(),
            layer: layer.clone(),
        }));
    }
    drafts.push(Draft::Highlight {
        id: plan.id.clone(),
        caption: caption.clone(),
        fields: plan
            .fields
            .iter()
            .map(|id| field_caption(cx.model, id))
            .collect(),
        sources: served
            .into_iter()
            .map(|(source, panes)| AppActionSource {
                sheet: source.sheet.id.clone(),
                panes,
            })
            .collect(),
        targets,
    });
}

fn invalid_highlight(
    cx: &Context<'_>,
    sources: &BTreeMap<&NodeId, Source<'_>>,
    built: &mut Built,
    plan: &HighlightPlan,
    reason: &str,
) {
    built.diagnostics.push(
        Diagnostic::error(
            codes::ACTION_REFUSED,
            format!("invalid highlight record for `{}`: {reason}", plan.caption),
        )
        .with_node(plan.id.clone()),
    );
    omit_highlight_on_drawn_sources(
        cx,
        sources,
        plan,
        built,
        "highlightAction",
        &format!("its plan record is invalid: {reason}"),
    );
}

fn highlight_target(
    sources: &BTreeMap<&NodeId, Source<'_>>,
    target: &HighlightTarget,
    fields: &[NodeId],
) -> Result<Vec<Option<String>>, String> {
    let Some(source) = sources.get(&target.worksheet) else {
        return Err("the app does not draw it as a chart".to_owned());
    };
    if source.sheet.chart.as_ref().is_some_and(|c| c.map.is_some()) {
        return Err("the app draws it as a map".to_owned());
    }
    if target
        .grains
        .iter()
        .all(|g| fields.iter().all(|id| g.absent.contains(id)))
    {
        return Ok(vec![None; fields.len()]);
    }
    if target.grains.iter().any(|g| !g.absent.is_empty()) {
        return Err("it carries only some of the action's fields".to_owned());
    }
    let mut keys = target
        .grains
        .iter()
        .map(|g| grain_keys(source, g))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter();
    let first = keys.next().unwrap_or_default();
    if keys.any(|other| other != first) {
        return Err("its panes give the action's fields different fields of the chart".to_owned());
    }
    Ok(first.into_iter().map(Some).collect())
}

/// The filter action of a record entry, on its drawn sources, and a refusal on each source it
/// cannot answer exactly.
fn filter_action<'s>(
    cx: &Context<'_>,
    sources: &'s BTreeMap<&NodeId, Source<'s>>,
    action: &ActionPlan,
    drafts: &mut Vec<Draft>,
    unselectable: &mut Vec<Unselectable<'s>>,
    left_out: &mut Vec<LeftOut<'s>>,
) {
    let drawn: Vec<(&Source<'_>, &SelectionSource)> = action
        .sources
        .iter()
        .filter_map(|s| Some((sources.get(&s.worksheet)?, s)))
        .collect();
    // A source the record does not list has no planned query, though the app draws its chart
    // (from Tableau's rows): its marks carry no value the action could read.
    let unplanned: Vec<&Source<'_>> = cx
        .model
        .actions
        .iter()
        .find(|a| a.id == action.id)
        .map(|a| drawn_sources(sources, a))
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !action.sources.iter().any(|r| r.worksheet == s.sheet.id))
        .collect();
    let named = left_out.len();
    left_out.extend(unplanned.into_iter().map(|source| LeftOut {
        source,
        caption: action.caption.clone(),
        construct: "filterSourceUnplanned",
        reason: "its source worksheet has no planned query".to_owned(),
        whole: drawn.is_empty(),
    }));
    if drawn.is_empty() {
        return;
    }
    let refuse_all = |construct: &'static str, reason: String| Draft::Refused {
        id: action.id.clone(),
        caption: action.caption.clone(),
        sources: drawn.iter().map(|(s, _)| s.sheet.id.clone()).collect(),
        construct,
        reason,
    };
    let mut targets = Vec::new();
    for write in &action.writes {
        if !cx
            .queries
            .iter()
            .chain(cx.domains.iter().map(|d| &d.query))
            .any(|q| {
                q.module.as_ref().is_some_and(|module| {
                    module.inputs.iter().any(|input| input.input == write.input)
                })
            })
        {
            // No query of a sheet or of a control's member list reads the input.
            // A grand-total query reads only what its sheet's query reads.
            continue;
        }
        let Some(clearing) = write.clearing else {
            for unplanned in left_out.iter_mut().skip(named) {
                unplanned.whole = true;
            }
            drafts.push(refuse_all(
                "actionClearing",
                format!(
                    "what clearing the selection does to `{}` is not known",
                    write.target.as_str()
                ),
            ));
            return;
        };
        let Some(input) = cx
            .inputs
            .iter()
            .find(|i| matches!(&i.input, PlanInput::Filter { id, .. } if *id == write.input))
        else {
            continue;
        };
        targets.push(AppActionTarget {
            filter: input.key.clone(),
            target: write.target.clone(),
            fields: write.fields.clone(),
            clearing,
            unserved: write.fields.is_empty(),
            sources: write.sources.clone(),
        });
    }
    if targets.is_empty() {
        for unplanned in left_out.iter_mut().skip(named) {
            unplanned.whole = true;
        }
        left_out.extend(drawn.iter().map(|&(source, _)| LeftOut {
            source,
            caption: action.caption.clone(),
            construct: "filterTargetNotDrawn",
            reason: "no worksheet it filters is drawn from a planned query".to_owned(),
            whole: true,
        }));
        return;
    }
    let mut served = Vec::new();
    let mut refused: BTreeMap<(&'static str, String), Vec<NodeId>> = BTreeMap::new();
    for (source, selection) in drawn {
        match source_panes(cx, source, selection, &targets) {
            Ok(panes) => {
                // Every layer's marks are a source in Tableau: a layer the map leaves out loses
                // its selections, whatever fields the record gives its pane.
                unselectable.extend(source.undrawn.iter().map(|(_, layer)| Unselectable {
                    source,
                    caption: action.caption.clone(),
                    layer: layer.clone(),
                }));
                served.push(AppActionSource {
                    sheet: source.sheet.id.clone(),
                    panes,
                });
            }
            Err((construct, reason)) => refused
                .entry((construct, reason))
                .or_default()
                .push(source.sheet.id.clone()),
        }
    }
    if served.is_empty() {
        for unplanned in left_out.iter_mut().skip(named) {
            unplanned.whole = true;
        }
    } else {
        drafts.push(Draft::Filter {
            id: action.id.clone(),
            caption: action.caption.clone(),
            sources: served,
            targets,
        });
    }
    for ((construct, reason), mut sheets) in refused {
        sheets.sort();
        drafts.push(Draft::Refused {
            id: action.id.clone(),
            caption: action.caption.clone(),
            sources: sheets,
            construct,
            reason,
        });
    }
}

/// What each pane of a drawn source carries of a filter action's fields, as query field keys.
fn source_panes(
    cx: &Context<'_>,
    source: &Source<'_>,
    selection: &SelectionSource,
    targets: &[AppActionTarget],
) -> Result<Vec<AppActionPane>, (&'static str, String)> {
    if source.layer_panes.is_some()
        && selection.grains.is_empty()
        && targets.iter().any(|t| !t.unserved)
    {
        return Err(no_action_field());
    }
    selection_panes(cx, source, selection)
}

fn no_action_field() -> (&'static str, String) {
    (
        "actionField",
        "the plan carries no field of the action on the source".to_owned(),
    )
}

fn selection_panes(
    cx: &Context<'_>,
    source: &Source<'_>,
    selection: &SelectionSource,
) -> Result<Vec<AppActionPane>, (&'static str, String)> {
    if source.layer_panes.is_none() {
        return Err((
            "actionPane",
            "which pane a layer of the chart draws is not known".to_owned(),
        ));
    }
    let mut panes = Vec::new();
    for grain in &selection.grains {
        let fields = grain_keys(source, grain).map_err(|reason| ("actionField", reason))?;
        let absent = grain
            .absent
            .iter()
            .map(|id| field_caption(cx.model, id))
            .collect();
        panes.push(AppActionPane {
            pane: grain.pane,
            fields,
            absent,
            no_dimension: grain.no_dimension,
        });
    }
    // A mark of a layer whose pane has no grain in the record is refused at selection, naming
    // its pane.
    Ok(panes)
}

fn grain_keys(source: &Source<'_>, grain: &SourceGrain) -> Result<Vec<String>, String> {
    grain
        .columns
        .iter()
        .map(|column| {
            // A query field names its result column as DAX writes it (`[name]`).
            let written = format!("[{}]", column.column.replace(']', "]]"));
            source
                .query
                .fields
                .iter()
                .find(|f| f.column == written)
                .map(|f| f.key.clone())
                .ok_or_else(|| {
                    format!(
                        "the chart has no field of the result column {}",
                        column.column
                    )
                })
        })
        .collect()
}

pub(crate) fn field_caption(model: &SemanticModel, id: &NodeId) -> String {
    model.field(id).map_or_else(
        || id.as_str().to_owned(),
        |f| {
            f.caption
                .clone()
                .unwrap_or_else(|| rfm_ir::workbook::reference::unbracket(&f.name).to_owned())
        },
    )
}

/// Whether `sheet`'s marks carry a value of the action's source field: a use of the field on
/// the rows or columns shelf or on a marks-card channel (`rfm_pipeline::scenario`'s rule).
pub(crate) fn marks_carry(model: &SemanticModel, sheet: &NodeId, action: &ActionInfo) -> bool {
    action
        .source_field
        .as_ref()
        .is_some_and(|source| carries_field(model, sheet, source))
}

fn carries_field(model: &SemanticModel, sheet: &NodeId, source: &ResolvedField) -> bool {
    let Some(ws) = model.worksheet(sheet) else {
        return false;
    };
    ws.usages.iter().any(|u| {
        matches!(
            u.place,
            Place::Rows | Place::Columns | Place::Encoding { .. }
        ) && match (&u.field.field, &source.field) {
            (Some(a), Some(b)) => a == b,
            _ => u.field.reference.name == source.reference.name,
        }
    })
}

/// Whether a filter action on `sheet` itself sends only literals to fields that always hold
/// unlike ones and shows all values on clearing. Recognised by the fields, never by a caption.
fn selects_once(model: &SemanticModel, sheet: &NodeId) -> bool {
    let literal = |field: &ResolvedField| {
        model
            .field(field.field.as_ref()?)?
            .calc
            .as_ref()?
            .expr
            .as_ref()
    };
    model.actions.iter().any(|action| {
        action.action_type == ActionType::Filter
            && action.activation == Some(Activation::Select)
            && action.clearing == Some(ActionClearing::ShowAll)
            && !action.dashboard_target
            && action.sources.contains(sheet)
            && action.targets.contains(sheet)
            && !action.mappings.is_empty()
            && action.mappings.iter().all(|m| {
                m.source.as_ref().is_some_and(|sent| {
                    carries_field(model, sheet, sent)
                        && matches!((literal(sent), literal(&m.target)), (Some(a), Some(b)) if unlike(a, b))
                })
            })
    })
}

fn unlike(a: &Expr, b: &Expr) -> bool {
    match (a, b) {
        (Expr::Boolean(a), Expr::Boolean(b)) => a.value != b.value,
        (Expr::Number(a), Expr::Number(b)) => a.as_f64() != b.as_f64(),
        (Expr::String(a), Expr::String(b)) => a.value.to_lowercase() != b.value.to_lowercase(),
        _ => false,
    }
}

/// Whether the marks of the layer following `pane` carry a value of the action's source field:
/// the field splits its marks or is on one of its channels.
fn layer_carries(plan: &WorksheetPlan, pane: &NodeId, action: &ActionInfo) -> bool {
    let (Some(layer), Some(source)) = (
        plan.layers.iter().find(|l| l.pane == *pane),
        action.source_field.as_ref(),
    ) else {
        return false;
    };
    let instance = |i: &NodeId| source.instance.as_ref() == Some(i);
    layer.detail.iter().any(instance)
        || layer
            .channels
            .iter()
            .any(|b| instance(&b.field.instance) || source.field.as_ref() == Some(&b.field.field))
}

/// The value a clearing assigns (`clear-option@value`: `s:<collation>:<text>`, `i:<integer>`,
/// `r:<real>`, `b:<true|false>`), as a literal of the parameter's type.
fn assigned(value: &str, value_type: ScalarType) -> Option<Literal> {
    let (tag, rest) = value.split_once(':')?;
    match (tag, value_type) {
        ("s", ScalarType::String) => {
            let (collation, text) = rest.split_once(':')?;
            collation
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                .then(|| Literal::String {
                    value: text.to_owned(),
                })
        }
        ("i", ScalarType::Integer) => rest.parse().ok().map(|value| Literal::Integer { value }),
        ("i" | "r", ScalarType::Real) => {
            rest.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|_| Literal::Real {
                    value: rest.to_owned(),
                })
        }
        ("b", ScalarType::Boolean) => match rest {
            "true" => Some(Literal::Boolean { value: true }),
            "false" => Some(Literal::Boolean { value: false }),
            _ => None,
        },
        _ => None,
    }
}

/// An on-select parameter action on its drawn sources whose marks carry its field, or a
/// refusal on them.
fn parameter_action<'s>(
    cx: &Context<'_>,
    sources: &'s BTreeMap<&NodeId, Source<'s>>,
    action: &ActionInfo,
    drafts: &mut Vec<Draft>,
    unselectable: &mut Vec<Unselectable<'s>>,
    left_out: &mut Vec<LeftOut<'s>>,
) {
    let caption = caption_of(action);
    let drawn: Vec<&Source<'_>> = action
        .sources
        .iter()
        .filter_map(|s| sources.get(s))
        .filter(|s| marks_carry(cx.model, &s.sheet.id, action))
        .collect();
    if drawn.is_empty() {
        return;
    }
    let refuse = |sheets: Vec<NodeId>, construct: &'static str, reason: String| Draft::Refused {
        id: action.id.clone(),
        caption: caption.clone(),
        sources: sheets,
        construct,
        reason,
    };
    let all: Vec<NodeId> = drawn.iter().map(|s| s.sheet.id.clone()).collect();
    if action.activation != Some(Activation::Select) {
        return;
    }
    let input = action.parameter.as_ref().and_then(|p| {
        cx.inputs
            .iter()
            .find(|i| matches!(&i.input, PlanInput::Parameter { parameter, .. } if parameter == p))
    });
    let Some(input) = input else {
        // Nothing the app draws reads the parameter: a selection there changes nothing drawn.
        left_out.extend(drawn.iter().map(|&source| LeftOut {
            source,
            caption: caption.clone(),
            construct: "parameterUnread",
            reason: "nothing the app draws reads the parameter it sets".to_owned(),
            whole: true,
        }));
        return;
    };
    let PlanInput::Parameter { value_type, .. } = &input.input else {
        return;
    };
    let combine = match action.aggregation.as_deref() {
        None | Some("attr") => ParameterCombine::Attr,
        Some("sum") => ParameterCombine::Sum,
        Some("min") => ParameterCombine::Min,
        Some("max") => ParameterCombine::Max,
        Some("count") => ParameterCombine::Count,
        Some(other) => {
            drafts.push(refuse(
                all,
                "actionAggregation",
                format!(
                    "what the aggregation `{other}` of the selected marks sets is not established"
                ),
            ));
            return;
        }
    };
    let clearing = match &action.parameter_clearing {
        None | Some(ParameterClearing::Keep) => AppParameterClearing::Keep,
        Some(ParameterClearing::Assign { value }) => match assigned(value, *value_type) {
            Some(value) => AppParameterClearing::Assign { value },
            None => {
                drafts.push(refuse(
                    all,
                    "actionClearing",
                    format!("the value `{value}` clearing assigns is not read"),
                ));
                return;
            }
        },
        Some(ParameterClearing::Other { option }) => {
            drafts.push(refuse(
                all,
                "actionClearing",
                format!("what the clearing option `{option}` does is not established"),
            ));
            return;
        }
    };
    let mut served = Vec::new();
    let mut refused: BTreeMap<(&'static str, String), Vec<NodeId>> = BTreeMap::new();
    for source in drawn {
        let field = action.source_field.as_ref().and_then(|f| {
            source.query.fields.iter().find(|q| {
                f.instance.as_ref() == Some(&q.instance) || q.tableau_id == f.reference.to_xml()
            })
        });
        match field {
            Some(field) => {
                // A layer whose marks do not carry the field sets nothing in Tableau either.
                unselectable.extend(
                    source
                        .undrawn
                        .iter()
                        .filter(|(pane, _)| layer_carries(source.plan, pane, action))
                        .map(|(_, layer)| Unselectable {
                            source,
                            caption: caption.clone(),
                            layer: layer.clone(),
                        }),
                );
                served.push(AppParameterSource {
                    sheet: source.sheet.id.clone(),
                    field: field.key.clone(),
                    stands_for: Vec::new(),
                });
            }
            None => refused
                .entry((
                    "actionField",
                    "the chart has no field of the action's source field".to_owned(),
                ))
                .or_default()
                .push(source.sheet.id.clone()),
        }
    }
    if !served.is_empty() {
        drafts.push(Draft::Parameter {
            id: action.id.clone(),
            caption: caption.clone(),
            sources: served,
            parameter: input.key.clone(),
            combine,
            clearing,
        });
    }
    for ((construct, reason), sheets) in refused {
        drafts.push(refuse(sheets, construct, reason));
    }
}

/// Leaves out a filter action on a source whose click sets a parameter, when no mark there carries
/// all its fields: the kit would refuse the whole click. It refuses nothing on marks without a
/// dimension, where a click changes nothing, so a source with only such marks keeps the action.
fn keep_parameter_clicks<'s>(
    sources: &'s BTreeMap<&NodeId, Source<'s>>,
    parameters: &[Draft],
    drafts: &mut Vec<Draft>,
    left_out: &mut Vec<LeftOut<'s>>,
) {
    let mut setters: BTreeSet<&NodeId> = BTreeSet::new();
    for draft in parameters {
        if matches!(draft, Draft::Parameter { .. }) {
            setters.extend(draft.sources());
        }
    }
    for draft in drafts.iter_mut() {
        let Draft::Filter {
            caption,
            sources: served,
            targets,
            ..
        } = draft
        else {
            continue;
        };
        let unread = |s: &AppActionSource| {
            setters.contains(&s.sheet)
                && s.panes.iter().any(|p| !p.no_dimension)
                && s.panes.iter().all(|p| !p.absent.is_empty())
                && targets
                    .iter()
                    .any(|t| !t.unserved && (t.sources.is_empty() || t.sources.contains(&s.sheet)))
        };
        let whole = served.iter().all(unread);
        for source in served.iter().filter(|s| unread(s)) {
            left_out.extend(sources.get(&source.sheet).map(|source| {
                LeftOut {
                    source,
                    caption: caption.clone(),
                    construct: "selectionFieldAbsent",
                    reason:
                        "no mark of it carries the action's field, and keeping it would stop the \
                         parameter action of the same click"
                            .to_owned(),
                    whole,
                }
            }));
        }
        served.retain(|s| !unread(s));
    }
    drafts.retain(|d| !matches!(d, Draft::Filter { sources, .. } if sources.is_empty()));
}

/// Refuses, on a source, the parameter actions that set one parameter differently: which one
/// Tableau applies last is not established. Actions that set it the same way are kept once: the
/// first by id is wired on that source and lists the others (`standsFor`), each named by an info
/// diagnostic (`parameterDuplicate`), since a selection applies them once in Tableau too.
fn refuse_conflicts(
    cx: &Context<'_>,
    sources: &BTreeMap<&NodeId, Source<'_>>,
    drafts: &mut Vec<Draft>,
    notes: &mut Vec<Diagnostic>,
) {
    type Setter = (String, ParameterCombine, AppParameterClearing);
    let mut setters: BTreeMap<(NodeId, String), Vec<(usize, Setter)>> = BTreeMap::new();
    for (i, draft) in drafts.iter().enumerate() {
        if let Draft::Parameter {
            sources,
            parameter,
            combine,
            clearing,
            ..
        } = draft
        {
            for source in sources {
                setters
                    .entry((source.sheet.clone(), parameter.clone()))
                    .or_default()
                    .push((i, (source.field.clone(), *combine, clearing.clone())));
            }
        }
    }
    let mut drop: Vec<(usize, NodeId)> = Vec::new();
    let mut duplicates: Vec<(usize, usize, NodeId, String)> = Vec::new();
    let mut refusals = Vec::new();
    for ((sheet, parameter), list) in setters {
        if list.len() < 2 {
            continue;
        }
        let caption = cx
            .inputs
            .iter()
            .find(|i| i.key == parameter)
            .map_or(parameter.as_str(), |i| match &i.input {
                PlanInput::Parameter { caption, .. } => caption.as_str(),
                _ => i.key.as_str(),
            })
            .to_owned();
        let first = &list[0];
        if list.iter().all(|(_, s)| *s == first.1) {
            for (i, _) in list.iter().skip(1) {
                drop.push((*i, sheet.clone()));
                duplicates.push((*i, first.0, sheet.clone(), caption.clone()));
            }
            continue;
        }
        for (i, _) in &list {
            drop.push((*i, sheet.clone()));
            if let Some(Draft::Parameter { id, caption: c, .. }) = drafts.get(*i) {
                refusals.push(Draft::Refused {
                    id: id.clone(),
                    caption: c.clone(),
                    sources: vec![sheet.clone()],
                    construct: "actionConflict",
                    reason: format!(
                        "several parameter actions of the sheet set {caption} differently, and \
                         which one Tableau applies last is not established"
                    ),
                });
            }
        }
    }
    for (i, sheet) in drop {
        if let Some(Draft::Parameter { sources, .. }) = drafts.get_mut(i) {
            sources.retain(|s| s.sheet != sheet);
        }
    }
    for (i, kept, sheet, parameter) in duplicates {
        let (Some(Draft::Parameter { id, caption, .. }), Some(source)) =
            (drafts.get(i), sources.get(&sheet))
        else {
            continue;
        };
        let (id, caption) = (id.clone(), caption.clone());
        let Some(Draft::Parameter {
            caption: kept_caption,
            sources: kept_sources,
            ..
        }) = drafts.get_mut(kept)
        else {
            continue;
        };
        if let Some(served) = kept_sources.iter_mut().find(|s| s.sheet == sheet) {
            served.stands_for.push(id);
            served.stands_for.sort();
        }
        notes.push(
            Diagnostic::info(
                codes::ACTION_REFUSED,
                format!(
                    "worksheet `{}`: the action `{caption}` is wired through the action \
                     `{kept_caption}` (parameterDuplicate): the two set {parameter} the same way \
                     from the same marks, and a selection applies them once",
                    source.sheet.name
                ),
            )
            .with_node(source.sheet.id.clone()),
        );
    }
    drafts.retain(|d| !matches!(d, Draft::Parameter { sources, .. } if sources.is_empty()));
    drafts.extend(refusals);
}

#[cfg(all(test, debug_assertions))]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test fixtures may panic")]

    use std::path::Path;

    use rfm_ir::app::AppInput;

    use super::*;

    fn golden() -> (crate::stages::Prepared, AppInput) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/golden-orders.twb");
        let prepared = crate::stages::prepare(&path, None).unwrap();
        let input = serde_json::from_str(include_str!("../tests/golden/app-input.json")).unwrap();
        (prepared, input)
    }

    #[test]
    #[should_panic(expected = "the Tableau builder supplies a layout plan for every worksheet")]
    fn actions_assert_that_tableau_supplies_a_sheet_plan() {
        let (prepared, mut input) = golden();
        input.sheets[0].plan = None;
        build(
            &Context {
                model: &prepared.model,
                workbook: &prepared.workbook,
                record: &[],
                highlights: &[],
                sheets: &input.sheets,
                queries: &input.queries,
                domains: &input.domains,
                inputs: &[],
                undrawn: &BTreeMap::new(),
            },
            &mut Namespace::new(),
        );
    }

    #[test]
    #[should_panic(expected = "the Tableau builder supplies a layout plan for every page")]
    fn actions_assert_that_tableau_supplies_a_page_plan() {
        let (prepared, mut input) = golden();
        input.dashboards[0].plan = None;
        set_co_sources(&prepared.model, &[], &[], &[], &mut input.dashboards);
    }

    #[test]
    fn a_filter_is_left_out_only_where_the_app_would_refuse_the_click() {
        let (_, input) = golden();
        let [
            AppAction::Filter {
                id,
                sources,
                targets,
                ..
            },
        ] = input.actions.as_slice()
        else {
            panic!("the golden action is a filter");
        };
        let sheet = sources[0].sheet.clone();
        let pane = |absent: &[&str], no_dimension| AppActionPane {
            pane: 0,
            fields: Vec::new(),
            absent: absent.iter().map(|&a| a.to_owned()).collect(),
            no_dimension,
        };
        let unread = pane(&["Segment"], false);
        let target = targets[0].clone();
        let unserved = AppActionTarget {
            unserved: true,
            ..target.clone()
        };
        let of_another = AppActionTarget {
            sources: vec!["ws:Totals".parse().unwrap()],
            ..target.clone()
        };
        for (why, panes, target, stays) in [
            (
                "no mark carries the field",
                vec![unread.clone()],
                target.clone(),
                false,
            ),
            (
                "the marks of one pane carry the field",
                vec![unread.clone(), pane(&[], false)],
                target.clone(),
                true,
            ),
            (
                "a click on a mark with a dimension would be refused",
                vec![unread.clone(), pane(&["Segment"], true)],
                target.clone(),
                false,
            ),
            (
                "this chart is among those that set the target",
                vec![unread.clone()],
                AppActionTarget {
                    sources: vec![sheet.clone()],
                    ..target.clone()
                },
                false,
            ),
            (
                "no query serves the target",
                vec![unread.clone()],
                unserved,
                true,
            ),
            (
                "another chart sets the target",
                vec![unread],
                of_another,
                true,
            ),
            (
                "a click on marks without a dimension changes nothing",
                vec![pane(&["Segment"], true)],
                target,
                true,
            ),
        ] {
            let parameters = [Draft::Parameter {
                id: "action:pick".parse().unwrap(),
                caption: "Pick".to_owned(),
                sources: vec![AppParameterSource {
                    sheet: sheet.clone(),
                    field: "region".to_owned(),
                    stands_for: Vec::new(),
                }],
                parameter: "breakdown".to_owned(),
                combine: ParameterCombine::Attr,
                clearing: AppParameterClearing::Keep,
            }];
            let mut drafts = vec![Draft::Filter {
                id: id.clone(),
                caption: "Filter".to_owned(),
                sources: vec![AppActionSource {
                    sheet: sheet.clone(),
                    panes,
                }],
                targets: vec![target],
            }];
            keep_parameter_clicks(&BTreeMap::new(), &parameters, &mut drafts, &mut Vec::new());
            assert_eq!(!drafts.is_empty(), stays, "{why}");
        }
    }

    #[test]
    fn a_recorded_but_unbuilt_filter_keeps_its_selectable_co_sources() {
        let (mut prepared, mut input) = golden();
        let totals = "ws:Totals".parse::<NodeId>().unwrap();
        let mut selection = input.selections[0].clone();
        selection.sheet = totals.clone();
        selection.export = "totalsSelection".to_owned();
        input.selections.push(selection);
        let AppAction::Filter { sources, .. } = &mut input.actions[0] else {
            panic!("the golden action is a filter");
        };
        let mut source = sources[0].clone();
        source.sheet = totals.clone();
        sources.push(source);
        let mut unbuilt = prepared.model.actions[0].clone();
        unbuilt.id = "action:unbuilt".parse().unwrap();
        unbuilt.sources.push(totals);
        prepared.model.actions.push(unbuilt);

        set_co_sources(
            &prepared.model,
            &input.actions,
            &input.sheets,
            &input.selections,
            &mut input.dashboards,
        );
        assert_eq!(
            input.dashboards[0].co_sources,
            [["sales-by-region", "totals"]]
        );
    }
}
