//! The builder of the assembly input ([`AppInput`]): everything a generated app draws, from the
//! workbook, its semantic IR, the layout and visual plans and the oracle capture.
//!
//! The builder decides; the TypeScript assembler (`packages/assembler`) only writes. Per
//! dashboard it keeps the zones that draw something, in drawing order; per worksheet a dashboard
//! shows it lowers the visual plan to the component library's chart grammar ([`chart`]) and
//! derives the query module's fields; per query it takes the rows Tableau showed from the capture
//! as the app's fixture. When the data path's queries are given ([`data`]), each query module
//! takes its DAX from them and each field the result column that carries its column instance.
//! Names (components, files, field keys, DOM ids) are derived from
//! Tableau's names ([`names`]), in a fixed order, so the same inputs give the same document.
//!
//! Anything the app cannot express yet is never left out silently: it becomes a visible
//! placeholder in the app and a diagnostic here (codes `ASM…`, see [`codes`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rfm_ir::app::{
    APP_INPUT_VERSION, AppAsset, AppDomain, AppFusedMember, AppFusedQuery, AppFusedVariant,
    AppIdentity, AppInput, AppOpening, AppParameter, AppQueryModule, AppRequest, AppRequestIssuer,
    AppVariant, Blocker, ChartSpec, Construct, ControlMode, DashboardModule, FilterShown, Fixture,
    ImageFit, LegendChannel, MARK_BUDGET, Paragraph, QueryField, QueryFieldRole, QueryModule,
    ScaleModule, SheetModule, SheetTotal, ShelfItem, TextAlign, ValueAlias, ZoneModule, ZoneRender,
};
use rfm_ir::layout::{DashboardPlan, LayoutPlan, ZoneContent, ZoneKind, ZonePlan};
use rfm_ir::oracle::{EvidenceCapture, OracleCapture};
use rfm_ir::plan::{
    FilterPredicate, FilterShape, FilterSource, FusedVariant, Literal, ParameterDomain, PlanInput,
    RequestIssuer, ScalarType, TotalKind,
};
use rfm_ir::semantic::{
    ControlDomain, DatePart, FilterInfo, FilterKind, FilterScope, InstanceDerivation, MemberMode,
    Place, SemanticModel,
};
use rfm_ir::visual::{
    Feature, FieldUse, Ordering, ReferenceValue, TemplatePart, VisualPlans, WorksheetPlan,
};
use rfm_ir::workbook::text::{TextReferenceTarget, TextRun};
use rfm_ir::workbook::{EncodingChannel, FieldRef};
use rfm_ir::workbook::{
    FilterClass, FormattedText, GroupFilterFunction, Parameter, ViewZoom, WindowClass, Workbook,
    Worksheet,
};
use rfm_ir::{Diagnostic, Diagnostics, NodeId, SupportLevel};

mod actions;
pub mod base64;
mod buttons;
mod chart;
pub mod codes;
pub mod data;
mod fields;
mod fixture;
mod literal;
mod map;
pub mod module;
pub mod names;
pub mod stages;
mod zone_visibility;
mod zones;

use crate::buttons::Toggles;
use crate::data::{
    DataQueries, PlannedMeasureControl, PlannedModule, PlannedQuery, PlannedVariant, SheetData,
};
use crate::fields::{QueryFields, instance_id, tableau_id};
use crate::names::{Namespace, camel, kebab, pascal, upper_snake};
use crate::zone_visibility::{Followed, stuck};
use crate::zones::{InputText, TextKind, ThemeText};

/// What the builder reads.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// The workbook.
    pub workbook: &'a Workbook,
    /// Its semantic IR.
    pub model: &'a SemanticModel,
    /// Its layout plan.
    pub layout: &'a LayoutPlan,
    /// Its visual plans.
    pub visual: &'a VisualPlans,
    /// The oracle capture of its published view, the source of the fixtures.
    pub capture: Option<&'a OracleCapture>,
    /// Tableau's rendered view (`oracle evidence`): its hovers decide the fixtures' cells under
    /// gate G1's layer-null rule, as they decide G1's (see [`fixture::padding`]).
    pub evidence: Option<&'a EvidenceCapture>,
    /// The packaged files the dashboards show (images), by their path in the package.
    pub assets: &'a BTreeMap<String, Vec<u8>>,
    /// The data path's queries. Without them every query module keeps the placeholder that
    /// fails when run, and no diagnostic says so (the app is built for fixture mode only).
    pub data: Option<&'a DataQueries>,
    /// Experimental: map worksheets drawn by the library's map component instead of a
    /// placeholder. Off by default; nothing else changes when it is on.
    pub maps: bool,
}

impl<'a> Inputs<'a> {
    /// The same inputs with the data path's queries.
    #[must_use]
    pub const fn with_data(mut self, data: &'a DataQueries) -> Self {
        self.data = Some(data);
        self
    }

    /// The same inputs with map worksheets drawn by the experimental map component.
    #[must_use]
    pub const fn with_maps(mut self, maps: bool) -> Self {
        self.maps = maps;
        self
    }

    /// The same inputs with Tableau's rendered view, whose hovers decide the fixtures' layer-null
    /// cells.
    #[must_use]
    pub const fn with_evidence(mut self, evidence: Option<&'a EvidenceCapture>) -> Self {
        self.evidence = evidence;
        self
    }
}

/// Builds the assembly input of a workbook.
#[must_use]
pub fn build(inputs: &Inputs<'_>) -> AppInput {
    let (mut held, mut unused) = (Followed::new(), BTreeSet::new());
    loop {
        let (app, panels, spare) = Builder::new(*inputs, held.clone(), unused.clone()).build();
        if !spare.is_empty() {
            // Ends: an input left out is not among the next round's. What was held back is asked
            // again: the action that stopped its way out may have gone with the input.
            unused.extend(spare);
            held.clear();
            continue;
        }
        let left_open = stuck(&app, &panels, inputs.data.is_some());
        if left_open.is_empty() {
            return app;
        }
        // Ends: a panel held back is not among the next round's.
        held.extend(left_open);
    }
}

/// Files of the app's template and the modules every app declares, which derived names must not
/// take.
const RESERVED_FILES: &[&str] = &[
    "App",
    "ErrorFallback",
    "Root",
    "main",
    "global",
    "vite-env",
    "sheets/SheetPlaceholder",
    "sheets/SheetStatus",
    "sheets/sheet-props",
    "state/parameters",
    "queries/requests",
    "Workbook",
];

struct Builder<'a> {
    inputs: Inputs<'a>,
    components: Namespace,
    values: Namespace,
    files: Namespace,
    dom: Namespace,
    diagnostics: Diagnostics,
    sheets: Vec<SheetModule>,
    queries: Vec<QueryModule>,
    scales: Vec<ScaleModule>,
    /// The Tableau id of each scale's field, by scale name.
    scale_fields: BTreeMap<String, String>,
    /// Per sheet, the fields its marks are sized or shaped by: the channel, the query field's key
    /// and the field's Tableau id.
    mark_fields: BTreeMap<NodeId, Vec<(LegendChannel, String, String)>>,
    assets: Vec<AppAsset>,
    fixtures: Vec<Fixture>,
    app_inputs: Vec<AppParameter>,
    /// The app input of each parameter text shows, by its reference.
    text_inputs: BTreeMap<FieldRef, InputText>,
    /// The queries that list filter controls' members.
    domains: Vec<AppDomain>,
    /// The domain query of each worksheet's filter, by worksheet and filter; `None` when it has
    /// none the app can send.
    domain_names: BTreeMap<(NodeId, NodeId), Option<String>>,
    /// The same, by the parameter's field in the model.
    field_inputs: BTreeMap<NodeId, InputText>,
    /// The saved value as Tableau shows it of each parameter that is no app input, by its field
    /// in the model: no viewer of the app can change it.
    field_constants: BTreeMap<NodeId, String>,
    /// The member controls said to list only the members their states name, by worksheet and
    /// filter.
    unlisted_controls: BTreeSet<(NodeId, NodeId)>,
    /// The layers each drawn map leaves out, by worksheet: the pane each follows, described.
    map_undrawn: BTreeMap<NodeId, Vec<(NodeId, String)>>,
    /// The parameters followed on a page although a value leaves a place empty.
    panels: Followed,
    /// The parameters not to follow on a page: a round before this one found no way to close what
    /// they open.
    held: Followed,
    /// The parameters that only zones read and that no page followed in a round before this one:
    /// no inputs of the app.
    unused: BTreeSet<String>,
}

fn no_query(plan: &WorksheetPlan, why: &str) -> Diagnostic {
    Diagnostic::warning(
        codes::NO_QUERY_PLAN,
        format!(
            "worksheet `{}` has no planned query ({why}): its query module fails when run",
            plan.name
        ),
    )
    .with_support(SupportLevel::Unsupported)
    .with_node(plan.id.clone())
}

/// A worksheet a dashboard shows, with the title its first zone draws.
struct ShownSheet<'p> {
    id: NodeId,
    zone: &'p ZonePlan,
}

impl<'a> Builder<'a> {
    fn new(inputs: Inputs<'a>, held: Followed, unused: BTreeSet<String>) -> Self {
        let mut files = Namespace::open();
        for file in RESERVED_FILES {
            files.reserve(file);
        }
        Self {
            inputs,
            components: Namespace::new(),
            values: Namespace::new(),
            files,
            dom: Namespace::open(),
            diagnostics: Diagnostics::new(),
            sheets: Vec::new(),
            queries: Vec::new(),
            scales: Vec::new(),
            scale_fields: BTreeMap::new(),
            mark_fields: BTreeMap::new(),
            assets: Vec::new(),
            fixtures: Vec::new(),
            app_inputs: Vec::new(),
            text_inputs: BTreeMap::new(),
            domains: Vec::new(),
            domain_names: BTreeMap::new(),
            field_inputs: BTreeMap::new(),
            field_constants: BTreeMap::new(),
            unlisted_controls: BTreeSet::new(),
            map_undrawn: BTreeMap::new(),
            panels: Followed::new(),
            held,
            unused,
        }
    }

    fn warn(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// The totals a drawn sheet leaves out: the grand totals it does not draw (`drawn`: those it
    /// does), the corner where a drawn total row and column cross when it is not drawn, and the
    /// subtotals, which no sheet draws yet.
    fn totals_omission(&mut self, plan: &WorksheetPlan, drawn: &[TotalKind]) -> Option<Blocker> {
        if !plan.features.iter().any(|f| f.feature == Feature::Totals) {
            return None;
        }
        let mut parts = Vec::new();
        let known = self.inputs.model.worksheet(&plan.id);
        if let Some(sem) = known {
            if sem.grand_totals.rows && !drawn.contains(&TotalKind::Rows) {
                parts.push("a grand total row");
            }
            if sem.grand_totals.columns && !drawn.contains(&TotalKind::Columns) {
                parts.push("a grand total column");
            }
            if sem.grand_totals.rows
                && sem.grand_totals.columns
                && drawn.contains(&TotalKind::Rows)
                && drawn.contains(&TotalKind::Columns)
                && !drawn.contains(&TotalKind::Both)
            {
                parts.push("the cell where the grand totals cross");
            }
            if sem.usages.iter().any(|u| u.place == Place::Subtotal) {
                parts.push("subtotals");
            }
        }
        let what = match (known, parts.is_empty()) {
            (Some(_), true) => return None,
            (None, _) => "a grand total or subtotal".to_owned(),
            (Some(_), false) => parts.join(" and "),
        };
        let detail = format!("{what} is not drawn");
        self.warn(
            Diagnostic::warning(
                codes::TOTALS_LEFT_OUT,
                format!("worksheet `{}`: {detail}", plan.name),
            )
            .with_support(SupportLevel::Approximate)
            .with_node(plan.id.clone()),
        );
        Some(Blocker {
            construct: Construct::Totals,
            detail,
        })
    }

    /// The filter actions whose selection a drawn sheet does not follow: one omission per
    /// action and reason the data plan leaves unserved on it
    /// ([`rfm_ir::plan::DataPlan::unserved_actions`]).
    fn actions_omissions(&self, plan: &WorksheetPlan) -> Vec<Blocker> {
        let Some(data) = self.inputs.data else {
            return Vec::new();
        };
        data.unserved_actions()
            .iter()
            .filter(|u| u.targets.contains(&plan.id))
            .map(|u| Blocker {
                construct: Construct::Actions,
                detail: format!(
                    "a selection through the filter action `{}` is not followed \
                     (unservedAction:{}): {}",
                    u.caption,
                    u.reason.as_str(),
                    u.detail
                ),
            })
            .collect()
    }

    fn build(mut self) -> (AppInput, Followed, BTreeSet<String>) {
        let workbook = self.inputs.workbook;
        let layout = self.inputs.layout;
        let app = identity(&workbook.source.file_name);

        let mut headers = Vec::new();
        for plan in &layout.dashboards {
            let (component, file, dom_id) = if plan.page.is_dashboard() {
                let component = self
                    .components
                    .claim(&pascal(&plan.name, "dashboard"), "View", "");
                let file = self
                    .files
                    .claim(&format!("dashboards/{component}"), "", "-");
                (component, file, kebab(&plan.name, "dashboard"))
            } else {
                let component =
                    self.components
                        .claim(&format!("{}Tab", pascal(&plan.name, "sheet")), "", "");
                let file = self.files.claim(&format!("tabs/{component}"), "", "-");
                (
                    component,
                    file,
                    format!("{}-tab", kebab(&plan.name, "sheet")),
                )
            };
            let dom_id = self.dom.claim(&dom_id, "", "-");
            headers.push((component, file, dom_id));
        }

        self.report_unshown_sheets();
        let (app_inputs, read) = self.app_inputs();
        self.app_inputs = app_inputs;
        self.openings();
        (self.text_inputs, self.field_inputs) = self.text_inputs();
        self.field_constants = self.field_constants();
        let zones = layout.dashboards.iter().flat_map(|d| &d.zones);
        self.sheets_of(zones.filter(|z| z.visibility.initially_visible));

        let mut dashboards = Vec::new();
        for (plan, (component, file, dom_id)) in layout.dashboards.iter().zip(headers) {
            let mut toggles = self.toggles(plan);
            self.follow(plan, &mut toggles);
            self.sheets_of(
                plan.zones.iter().filter(|z| {
                    z.visibility.initially_visible || toggles.shown_by(plan, z).is_some()
                }),
            );
            let mut drawable = BTreeSet::new();
            let zones = self.zones(plan, &app.title, &toggles, &mut drawable);
            let module = DashboardModule {
                id: plan.id.clone(),
                name: plan.name.clone(),
                component,
                file,
                dom_id,
                plan: Some(plan.clone()),
                page: None,
                toggles: toggles.states(plan, &zones),
                zones,
                co_sources: Vec::new(),
                omissions: self.zone_visibility(plan, &toggles, &drawable),
            };
            dashboards.push((tab_order(workbook, plan), module));
        }
        dashboards.sort_by_key(|(order, _)| *order);
        let mut dashboards: Vec<_> = dashboards.into_iter().map(|(_, module)| module).collect();

        if self.queries.iter().any(|q| q.module.is_some()) {
            self.report_scenario_states();
        }
        let (fused, requests) = self.requests();
        let (actions, selections) = self.actions();
        actions::set_co_sources(
            self.inputs.model,
            &actions,
            &self.sheets,
            &selections,
            &mut dashboards,
        );
        let follows = |input: &AppParameter| {
            let mut states = dashboards.iter().flat_map(|d| &d.toggles);
            states.any(|t| t.follows.as_ref().is_some_and(|f| f.input == input.key))
        };
        let spare = self.app_inputs.iter().skip(read).filter(|p| !follows(p));
        let spare = spare.map(|p| p.input.id().to_owned()).collect();
        let input = AppInput {
            version: APP_INPUT_VERSION,
            workbook: workbook.id.clone(),
            app,
            locale: workbook.locale.clone(),
            dashboards,
            sheets: self.sheets,
            inputs: self.app_inputs,
            actions,
            selections,
            queries: self.queries,
            domains: self.domains,
            fused,
            requests,
            scales: self.scales,
            assets: self.assets,
            fixtures: self.fixtures,
            diagnostics: self.diagnostics,
        };
        (input, self.panels, spare)
    }

    /// The workbook's actions as the charts and value lists made so far answer them.
    fn built_actions(&self, values: &mut Namespace) -> actions::Built {
        let record = self.inputs.data.map_or(&[][..], DataQueries::actions);
        actions::build(
            &actions::Context {
                model: self.inputs.model,
                workbook: self.inputs.workbook,
                record,
                highlights: self.inputs.data.map_or(&[][..], DataQueries::highlights),
                sheets: &self.sheets,
                queries: &self.queries,
                domains: &self.domains,
                inputs: &self.app_inputs,
                undrawn: &self.map_undrawn,
            },
            values,
        )
    }

    /// The workbook's actions as the drawn charts answer them, and each
    /// source chart's selection registration; a refusal on a source is an omission of its sheet.
    fn actions(&mut self) -> (Vec<rfm_ir::app::AppAction>, Vec<rfm_ir::app::AppSelection>) {
        let mut values = std::mem::take(&mut self.values);
        let built = self.built_actions(&mut values);
        self.values = values;
        for diagnostic in built.diagnostics {
            self.diagnostics.push(diagnostic);
        }
        for (index, omission) in built.omissions {
            if let Some(sheet) = self.sheets.get_mut(index) {
                sheet.omissions.push(omission);
            }
        }
        (built.actions, built.selections)
    }

    /// The data plan's fused queries and requests as the app holds them, naming the sheets'
    /// query modules. A group with a member the app cannot send (no query module, or one without
    /// the planned text) is not fused: its members are issued on their own; a sheet the app
    /// cannot send is left out of its request. Each is reported (`ASM0404`).
    fn requests(&mut self) -> (Vec<AppFusedQuery>, Vec<AppRequest>) {
        let Some(data) = self.inputs.data else {
            return (Vec::new(), Vec::new());
        };
        let sendable: BTreeMap<NodeId, String> = self
            .queries
            .iter()
            .filter(|q| q.dax.is_some())
            .map(|q| (q.sheet.clone(), q.name.clone()))
            .collect();
        // The totals the sheets draw, by worksheet and kind: an app sends those only.
        let totals: BTreeMap<(NodeId, TotalKind), String> = self
            .sheets
            .iter()
            .flat_map(|s| {
                s.totals
                    .iter()
                    .filter(|t| t.query.dax.is_some())
                    .map(|t| ((s.id.clone(), t.kind), t.query.name.clone()))
            })
            .collect();
        let mut fused = Vec::new();
        let mut held: BTreeMap<String, String> = BTreeMap::new();
        for group in data.fused() {
            let missing: Vec<&NodeId> = group
                .members
                .iter()
                .filter(|m| !sendable.contains_key(*m))
                .collect();
            if !missing.is_empty() || group.variants.is_empty() {
                let why = if missing.is_empty() {
                    "its query cannot be emitted".to_owned()
                } else {
                    format!(
                        "{} has no query module the app can send",
                        missing
                            .iter()
                            .map(|m| format!("`{}`", sheet_name(m)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                self.warn(
                    Diagnostic::warning(
                        codes::REQUEST_MEMBER,
                        format!(
                            "fused query {} is not fused in the app: {why}; its members send \
                             their own queries",
                            group.name
                        ),
                    )
                    .with_node(group.dashboard.clone()),
                );
                continue;
            }
            let name = self
                .files
                .claim(&format!("queries/{}", group.name), "", "-")
                .trim_start_matches("queries/")
                .to_owned();
            let export = self.values.claim(&camel(&group.name, "fused"), "Fused", "");
            let variants = group
                .variants
                .iter()
                .map(|variant| match variant {
                    FusedVariant::Fused {
                        when,
                        template,
                        members,
                        ..
                    } => AppFusedVariant::Fused {
                        when: when.clone(),
                        template: template.clone(),
                        members: members
                            .iter()
                            .filter_map(|m| {
                                Some(AppFusedMember {
                                    query: sendable.get(&m.worksheet)?.clone(),
                                    grain: m.grain,
                                    columns: m.columns.clone(),
                                })
                            })
                            .collect(),
                    },
                    FusedVariant::Unfused { when } => {
                        AppFusedVariant::Unfused { when: when.clone() }
                    }
                })
                .collect();
            held.insert(group.name.clone(), name.clone());
            fused.push(AppFusedQuery {
                name,
                export,
                dashboard: group.dashboard.clone(),
                members: group
                    .members
                    .iter()
                    .filter_map(|m| sendable.get(m).cloned())
                    .collect(),
                inputs: group.inputs.clone(),
                variants,
            });
        }
        let mut requests = Vec::new();
        let planned = data
            .requests()
            .iter()
            .flat_map(|d| d.requests.iter().map(move |r| (&d.dashboard, r)));
        for (dashboard, request) in planned {
            let mut issuers = Vec::new();
            let own = |this: &mut Self, worksheet: &NodeId, issuers: &mut Vec<AppRequestIssuer>| {
                if let Some(query) = sendable.get(worksheet) {
                    issuers.push(AppRequestIssuer::Query {
                        query: query.clone(),
                    });
                } else {
                    this.warn(
                        Diagnostic::warning(
                            codes::REQUEST_MEMBER,
                            format!(
                                "request {} leaves out worksheet `{}`, which has no query module \
                                 the app can send",
                                request.name,
                                sheet_name(worksheet)
                            ),
                        )
                        .with_node(worksheet.clone()),
                    );
                }
            };
            for issuer in &request.issuers {
                match issuer {
                    RequestIssuer::Worksheet { worksheet, .. } => {
                        own(self, worksheet, &mut issuers);
                    }
                    // A total the sheet does not draw is not sent; its omission is reported.
                    RequestIssuer::Total {
                        worksheet, total, ..
                    } => {
                        if let Some(query) = totals.get(&(worksheet.clone(), *total)) {
                            issuers.push(AppRequestIssuer::Query {
                                query: query.clone(),
                            });
                        }
                    }
                    RequestIssuer::Fused { fused: group, .. } => {
                        if let Some(name) = held.get(group) {
                            issuers.push(AppRequestIssuer::Fused {
                                fused: name.clone(),
                            });
                        } else {
                            let members = data
                                .fused()
                                .iter()
                                .find(|f| &f.name == group)
                                .map(|f| f.members.clone())
                                .unwrap_or_default();
                            for member in &members {
                                own(self, member, &mut issuers);
                            }
                        }
                    }
                }
            }
            if issuers.is_empty() {
                continue;
            }
            let name = self
                .files
                .claim(&format!("queries/{}", request.name), "", "-")
                .trim_start_matches("queries/")
                .to_owned();
            let export = self
                .values
                .claim(&camel(&request.name, "request"), "Request", "");
            requests.push(AppRequest {
                name,
                export,
                dashboard: dashboard.clone(),
                issuers,
            });
        }
        (fused, requests)
    }

    /// Makes the modules of the worksheets `zones` show, except those already made. A scale is
    /// shared for a legend of any page, open or closed: the module is not made again for it.
    fn sheets_of<'p>(&mut self, zones: impl Iterator<Item = &'p ZonePlan>) {
        let layout = self.inputs.layout;
        let legends = legends(layout.dashboards.iter().flat_map(|d| &d.zones));
        for shown in shown_sheets(zones) {
            if self.sheets.iter().all(|s| s.id != shown.id) {
                let legends = legends.get(&shown.id).cloned().unwrap_or_default();
                self.sheet(&shown, &legends);
            }
        }
    }

    /// Worksheets published on their own that have no page (every tab the layout plans is one),
    /// and stories: not part of the app yet.
    fn report_unshown_sheets(&mut self) {
        let workbook = self.inputs.workbook;
        let shown: BTreeSet<&NodeId> = self
            .inputs
            .layout
            .dashboards
            .iter()
            .flat_map(|d| &d.zones)
            .filter_map(|z| match &z.content {
                Some(ZoneContent::Worksheet { worksheet }) => Some(worksheet),
                _ => None,
            })
            .collect();
        for window in workbook.windows.iter().filter(|w| !w.hidden) {
            let name = window.sheet.as_str();
            let Some(worksheet) = workbook.worksheets.iter().find(|w| w.name == name) else {
                continue;
            };
            if !shown.contains(&worksheet.id) {
                self.warn(
                    Diagnostic::warning(
                        codes::STANDALONE_SHEET,
                        format!("worksheet `{name}` is published on its own and has no page"),
                    )
                    .with_support(SupportLevel::Unsupported)
                    .with_node(worksheet.id.clone()),
                );
            }
        }
        for story in &workbook.stories {
            self.warn(
                Diagnostic::warning(
                    codes::STORY,
                    format!("story `{}` is not part of the app", story.name),
                )
                .with_support(SupportLevel::Unsupported)
                .with_node(story.id.clone()),
            );
        }
    }

    fn sheet(&mut self, shown: &ShownSheet<'_>, legends: &BTreeSet<String>) {
        let Some(plan) = self.inputs.visual.worksheet(&shown.id) else {
            self.warn(
                Diagnostic::warning(
                    codes::NO_VISUAL_PLAN,
                    format!(
                        "worksheet `{}` has no visual plan: it is drawn as a placeholder",
                        sheet_name(&shown.id)
                    ),
                )
                .with_support(SupportLevel::Unsupported)
                .with_node(shown.id.clone()),
            );
            return;
        };
        let model = self.inputs.model;
        let component = self
            .components
            .claim(&pascal(&plan.name, "sheet"), "Sheet", "");
        let file = self.files.claim(&format!("sheets/{component}"), "", "-");
        let dom_id = self.dom.claim(&kebab(&plan.name, "sheet"), "", "-");
        let query = self
            .files
            .claim(&format!("queries/{}", kebab(&plan.name, "query")), "", "-");
        let query = query.trim_start_matches("queries/").to_owned();
        let export = self.values.claim(&camel(&plan.name, "sheet"), "Query", "");
        let prepared = if self.inputs.maps {
            map::prepare(model, plan, self.inputs.workbook)
        } else {
            None
        };
        let mut fields = QueryFields::build(model, prepared.as_ref().map_or(plan, |p| &p.query));
        fields.add_column_formats(model, self.inputs.workbook, &plan.id);
        if let Some(prepared) = &prepared {
            prepared.coordinates_are_numbers(&mut fields);
        }
        let planned = self.join(plan, &mut fields);
        let grain = planned
            .filter(|q| !q.grains.is_empty())
            .and_then(|q| Some((q, q.columns.get(&plan.id)?)))
            .map(|(q, column)| (fields.add_grain(&plan.id, column.name.clone()), q));
        let (order_values, unlisted) = planned.map_or_else(
            || (Vec::new(), Vec::new()),
            |q| order_fields(model, plan, q, &mut fields),
        );
        let order_sources: Vec<fixture::OrderSource> = order_values
            .iter()
            .filter_map(|order| {
                Some(fixture::OrderSource {
                    key: order.key.clone(),
                    header: fields.key(&order.header)?.to_owned(),
                    enclosing: order
                        .enclosing
                        .iter()
                        .map(|e| fields.key(e).map(str::to_owned))
                        .collect::<Option<_>>()?,
                    using: instance_id(model, &order.using),
                })
            })
            .collect();
        let unlisted = fixture::Unlisted {
            keys: &unlisted,
            orders: &order_sources,
        };

        let mut worksheets = self.inputs.workbook.worksheets.iter();
        let lost_lines = worksheets
            .find(|ws| ws.id == plan.id)
            .map(|ws| rfm_visual::lost_reference_lines(self.inputs.visual, ws))
            .unwrap_or_default();

        let lowered = chart::lower(
            &chart::Sheet {
                model,
                plan: prepared.as_ref().map_or(plan, |p| &p.draw),
                fields: &fields,
                query: &query,
                file: &file,
                legends,
                palettes: &self.inputs.workbook.style.color_palettes,
                workbook: self.inputs.workbook,
                grain: grain.as_ref().map(|(key, q)| (key.as_str(), *q)),
                measure_members: planned.and_then(|query| query.measure_members.as_deref()),
                order_values: &order_values,
                parameters: &self.field_inputs,
                constants: &self.field_constants,
                coordinates: prepared
                    .as_ref()
                    .and_then(map::Prepared::authored_coordinates),
                map: prepared.is_some(),
                planned: planned.is_some(),
                lost_lines: &lost_lines,
            },
            &mut chart::Names {
                values: &mut self.values,
                files: &mut self.files,
            },
        );
        for diagnostic in lowered.diagnostics {
            self.diagnostics.push(diagnostic);
        }
        // A legend of a combination of fields is matched by its first field, which Tableau's
        // legend zone names.
        self.scale_fields.extend(lowered.scale_fields);
        self.scales.extend(lowered.scales);
        self.mark_fields
            .insert(plan.id.clone(), lowered.mark_fields);
        // A sheet refused for its layout keeps its chart for its legends but is drawn as a
        // placeholder, which shows no title.
        let drawn = lowered.blockers.is_empty();
        let mut chart = lowered.chart.map(|mut chart| {
            if drawn {
                chart.title = self.chart_title(shown.zone, plan, &fields);
            }
            chart
        });

        let captured = fixture::rows(self.inputs.capture, &plan.name);
        let padding = fixture::padding(
            self.inputs.capture,
            self.inputs.evidence,
            None,
            &plan.name,
            captured.as_ref().map(|d| *d),
        );
        let grains = grain.as_ref().map(|(key, q)| fixture::Grains {
            key,
            grains: &q.grains,
        });
        let (mut fixture, notes) = fixture::fixture(
            &query,
            &plan.id,
            fields.as_slice(),
            captured,
            grains.as_ref(),
            &padding,
            &unlisted,
        );
        for note in notes {
            self.diagnostics.push(note);
        }
        if let (Some(prepared), Some(chart)) = (&prepared, &mut chart) {
            let worksheet = self
                .inputs
                .workbook
                .worksheets
                .iter()
                .find(|w| w.name == plan.name);
            let streets = worksheet.is_some_and(map::streets);
            let (spec, note) = prepared.spec(
                fields.as_slice(),
                &fixture,
                chart,
                &plan.name,
                streets,
                self.inputs
                    .data
                    .and_then(|d| d.placed_by_geonames(&plan.id)),
                worksheet.and_then(map::look),
                &worksheet.map(map::pane_marks).unwrap_or_default(),
            );
            chart.map = Some(spec);
            if let Some(spec) = &mut chart.map {
                spec.labels_on_marks = worksheet.is_some_and(map::labels_on_marks);
                spec.label_ink =
                    worksheet.and_then(|w| map::label_ink(&self.inputs.workbook.style.rules, w));
            }
            self.diagnostics.push(note);
            if !prepared.undrawn_layers().is_empty() {
                self.map_undrawn
                    .insert(plan.id.clone(), prepared.undrawn_layers().to_vec());
            }
        }
        let scrolls_rows = chart
            .as_ref()
            .is_some_and(|c| c.map.is_none() && scrolls_rows(self.inputs.workbook, &plan.name, c));
        let row_height = if scrolls_rows {
            let height = self
                .inputs
                .workbook
                .worksheets
                .iter()
                .find(|w| w.id == plan.id)
                .map_or(Ok(None), row_height);
            match height {
                Ok(height) => height,
                Err(value) => {
                    self.warn(
                        Diagnostic::warning(
                            codes::ROW_HEIGHT,
                            format!(
                                "sheet `{}`: row height `{value}` is not a whole number of pixels; drawn at the default",
                                plan.name
                            ),
                        )
                        .with_node(plan.id.clone())
                        .with_support(SupportLevel::Approximate),
                    );
                    None
                }
            }
        } else {
            None
        };
        let over_budget = chart
            .as_ref()
            .filter(|c| !scrolls_rows && c.map.is_none())
            .and_then(|c| self.over_budget(plan, c, fixture.rows.len()));
        let module = planned
            .and_then(|q| q.module.as_ref())
            .map(|m| self.app_module(plan, fields.as_slice(), m));
        if let Some(module) = &module {
            fixture.dax = planned.map(|q| q.dax.clone());
            let scenario_fixtures = self.scenario_fixtures(
                plan,
                &query,
                fields.as_slice(),
                module,
                &fixture,
                grains.as_ref(),
                &unlisted,
            );
            self.fixtures.push(fixture);
            self.fixtures.extend(scenario_fixtures);
        } else {
            self.fixtures.push(fixture);
        }
        let remainder = self.remainder(plan, &query, fields.as_slice());
        let totals = match (planned, &chart) {
            (Some(planned), Some(chart)) if draws_totals(chart) => {
                self.sheet_totals(plan, &query, fields.as_slice(), planned)
            }
            _ => Vec::new(),
        };
        // The library applies a member's format to its total cells as well as detail marks.
        if drawn
            && totals.is_empty()
            && let Some(chart) = &mut chart
        {
            chart::fill_measure_value_formats(self.inputs.workbook, model, plan, &fields, chart);
        }
        self.queries.push(QueryModule {
            name: query.clone(),
            export,
            sheet: plan.id.clone(),
            fields: fields.into_vec(),
            dax: planned.map(|q| q.dax.clone()),
            module,
            remainder,
        });
        let mapped = prepared
            .as_ref()
            .filter(|_| chart.as_ref().is_some_and(|c| c.map.is_some()));
        let map_layers = mapped.and_then(map::Prepared::omission);
        let map_images =
            mapped
                .and_then(|p| p.shape_images(&plan.name))
                .map(|(diagnostic, blocker)| {
                    self.diagnostics.push(diagnostic);
                    blocker
                });
        // A placeholder already counts for the whole sheet; an omission is a part of a drawn one.
        let omissions = if chart.is_some() {
            let drawn: Vec<TotalKind> = totals.iter().map(|t| t.kind).collect();
            self.totals_omission(plan, &drawn)
                .into_iter()
                .chain(over_budget)
                .chain(map_layers)
                .chain(map_images)
                .chain(lowered.omissions)
                .chain(self.actions_omissions(plan))
                .collect()
        } else {
            Vec::new()
        };
        self.sheets.push(SheetModule {
            id: plan.id.clone(),
            name: plan.name.clone(),
            component,
            file,
            dom_id,
            query,
            plan: Some(plan.clone()),
            chart,
            blockers: lowered.blockers,
            omissions,
            scrolls_rows,
            row_height,
            totals,
        });
    }

    /// The omission of a sheet whose captured rows draw more marks than the library draws: it
    /// draws its first rows. A layer draws a mark per row, or only its own grain's rows when the
    /// query returns several grains.
    fn over_budget(
        &mut self,
        plan: &WorksheetPlan,
        chart: &ChartSpec,
        rows: usize,
    ) -> Option<Blocker> {
        let per_row = if chart.grain.is_some() {
            1
        } else {
            chart.layers.len().max(1)
        };
        let shown = (MARK_BUDGET / per_row).max(1);
        if rows <= shown {
            return None;
        }
        let detail = format!(
            "draws the first {shown} of {rows} rows: {per_row} marks a row, at most {MARK_BUDGET} marks"
        );
        self.warn(
            Diagnostic::warning(
                codes::MARK_BUDGET,
                format!("worksheet {} {detail}", plan.name),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(plan.id.clone()),
        );
        Some(Blocker {
            construct: Construct::MarkBudget,
            detail,
        })
    }

    /// The grand totals a sheet draws of those the data plan queries: each whose fields the
    /// sheet's query carries, as a query module of the sheet's fields less those it totals
    /// across, each named as the total's result names it.
    fn sheet_totals(
        &mut self,
        plan: &WorksheetPlan,
        query: &str,
        fields: &[QueryField],
        planned: &PlannedQuery,
    ) -> Vec<SheetTotal> {
        let mut out = Vec::new();
        for total in &planned.totals {
            let Some(across) = total
                .across
                .iter()
                .map(|id| fields.iter().find(|f| &f.instance == id))
                .collect::<Option<Vec<&QueryField>>>()
            else {
                continue;
            };
            let Some(total_fields) = fields
                .iter()
                .filter(|f| !total.across.contains(&f.instance))
                .map(|f| {
                    let column = total.columns.get(&f.instance)?;
                    let mut f = f.clone();
                    f.column.clone_from(&column.name);
                    Some(f)
                })
                .collect::<Option<Vec<QueryField>>>()
            else {
                continue;
            };
            if across.is_empty() {
                continue;
            }
            let kind = total.kind.as_str();
            let name = self
                .files
                .claim(&format!("queries/{query}-total-{kind}"), "", "-")
                .trim_start_matches("queries/")
                .to_owned();
            let export = self.values.claim(
                &camel(&format!("{} total {kind}", plan.name), "total"),
                "Total",
                "",
            );
            let module = total
                .module
                .as_ref()
                .map(|m| self.app_module(plan, &total_fields, m));
            let label = total_label(self.inputs.workbook, &plan.name, across[0])
                .unwrap_or_else(|| GRAND_TOTAL.to_owned());
            let across_ids: Vec<&str> = across.iter().map(|f| f.tableau_id.as_str()).collect();
            let mut fixture = fixture::total_fixture(
                self.inputs.evidence,
                &name,
                &plan.name,
                &total_fields,
                &across_ids,
            );
            if module.is_some() {
                fixture.dax = Some(total.dax.clone());
            }
            self.fixtures.push(fixture);
            out.push(SheetTotal {
                kind: total.kind,
                across: across.iter().map(|f| f.key.clone()).collect(),
                label,
                query: QueryModule {
                    name,
                    export,
                    sheet: plan.id.clone(),
                    fields: total_fields,
                    dax: Some(total.dax.clone()),
                    module,
                    remainder: None,
                },
            });
        }
        out
    }

    /// The remainder document of a worksheet without a query (`queries/<query>.remainder.md`):
    /// the data plan's, then the result columns the sheet reads.
    fn remainder(
        &self,
        plan: &WorksheetPlan,
        query: &str,
        fields: &[QueryField],
    ) -> Option<String> {
        let mut text = self.inputs.data?.remainder(&plan.id)?.to_owned();
        let _ = write!(
            text,
            "\n## Result\n\nThe query goes in `{query}.dax`, which `{query}.ts` passes as its \
             `text`. The sheet reads these result \
             columns:\n\n| Column | Type | Column instance |\n| --- | --- | --- |\n"
        );
        for field in fields {
            let value_type = serde_json::to_value(field.value_type)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let _ = writeln!(
                text,
                "| `{}` | {value_type} | `{}` |",
                rfm_plan::remainder::cell(&field.column),
                rfm_plan::remainder::cell(&field.tableau_id)
            );
        }
        Some(text)
    }

    /// Joins a sheet's fields to the data path's query: each field takes the name of the result
    /// column that carries its column instance. Returns the planned query, or None (the
    /// placeholder) when there is no query or a field has no result column; then the fields
    /// keep their names and a diagnostic says why.
    fn join(&mut self, plan: &WorksheetPlan, fields: &mut QueryFields) -> Option<&'a PlannedQuery> {
        let data = self.inputs.data?;
        let query = match data.get(&plan.id) {
            Some(SheetData::Planned(query)) => query,
            Some(SheetData::Unplanned { reasons, .. }) => {
                self.warn(no_query(plan, &reasons.join("; ")));
                return None;
            }
            None => {
                self.warn(no_query(plan, "the data plan does not cover it"));
                return None;
            }
        };
        let mut columns = Vec::new();
        let mut missing = Vec::new();
        for field in fields.as_slice() {
            match query.columns.get(&field.instance) {
                Some(column) => columns.push((field.instance.clone(), column)),
                None => missing.push(field),
            }
        }
        if !missing.is_empty() {
            for field in missing {
                self.warn(
                    Diagnostic::warning(
                        codes::NO_RESULT_COLUMN,
                        format!(
                            "field {} of worksheet {} (column instance {}) is carried by no \
                             result column of the planned query: the query module fails when run",
                            field.key, plan.name, field.instance
                        ),
                    )
                    .with_support(SupportLevel::Unsupported)
                    .with_node(plan.id.clone()),
                );
            }
            return None;
        }
        for (instance, column) in columns {
            let Some(field) = fields.get(&instance) else {
                continue;
            };
            if field.value_type != column.value_type {
                let message = format!(
                    "field {} of worksheet {} is {:?} but its result column {} is {:?}",
                    field.key, plan.name, field.value_type, column.name, column.value_type
                );
                self.warn(
                    Diagnostic::warning(codes::RESULT_TYPE, message).with_node(plan.id.clone()),
                );
            }
            fields.set_column(&instance, column.name.clone());
        }
        Some(query)
    }

    /// The fixtures of a module that reads inputs in the capture's other scenarios: per
    /// scenario whose state is known and served, Tableau's rows for the text the module renders
    /// there, once per distinct text (the saved state's text has the sheet's own fixture).
    #[allow(clippy::too_many_arguments)]
    fn scenario_fixtures(
        &mut self,
        plan: &WorksheetPlan,
        query: &str,
        fields: &[QueryField],
        module: &AppQueryModule,
        saved: &Fixture,
        grains: Option<&fixture::Grains<'_>>,
        unlisted: &fixture::Unlisted<'_>,
    ) -> Vec<Fixture> {
        let (Some(data), Some(capture)) = (self.inputs.data, self.inputs.capture) else {
            return Vec::new();
        };
        let mut out: Vec<Fixture> = Vec::new();
        for (scenario, state) in data.states().iter().skip(1) {
            let Ok(state) = state else { continue };
            let (text, columns) = match module::render(data.inputs(), module, state) {
                Ok(module::AppRendering::Query { text, columns }) => (text, columns),
                Ok(module::AppRendering::Empty | module::AppRendering::Unserved { .. }) => continue,
                Err(reason) => {
                    self.warn(
                        Diagnostic::warning(
                            codes::SCENARIO_STATE,
                            format!(
                                "query `{query}` cannot be rendered in scenario `{scenario}` \
                                 ({reason}): no fixture is written for it"
                            ),
                        )
                        .with_support(SupportLevel::Approximate)
                        .with_node(plan.id.clone()),
                    );
                    continue;
                }
            };
            if saved.dax.as_deref() == Some(text.as_str())
                || out.iter().any(|f| f.dax.as_deref() == Some(text.as_str()))
            {
                continue;
            }
            let fields: Vec<QueryField> = fields
                .iter()
                .map(|f| {
                    let mut f = f.clone();
                    if let Some(column) = columns.get(&f.key) {
                        f.column.clone_from(column);
                    }
                    f
                })
                .collect();
            let captured = fixture::rows_in(capture, scenario, &plan.name);
            let grains = grains.filter(|_| columns.is_empty());
            let padding = fixture::padding(
                Some(capture),
                self.inputs.evidence,
                Some(scenario),
                &plan.name,
                captured.as_ref().map(|d| *d),
            );
            let (mut fixture, notes) = fixture::fixture(
                query, &plan.id, &fields, captured, grains, &padding, unlisted,
            );
            for note in notes {
                self.diagnostics.push(note);
            }
            fixture.scenario = Some(scenario.clone());
            fixture.dax = Some(text);
            out.push(fixture);
        }
        out
    }

    /// Captured scenarios whose state of the inputs is not known: one diagnostic each.
    fn report_scenario_states(&mut self) {
        let Some(data) = self.inputs.data else { return };
        for (scenario, state) in data.states() {
            if let Err(reason) = state {
                self.warn(
                    Diagnostic::warning(
                        codes::SCENARIO_STATE,
                        format!(
                            "the inputs' state in scenario `{scenario}` is not known ({reason}): \
                             no fixture is written for it and no gate drives the app into it"
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                );
            }
        }
    }

    /// The app's inputs: the data plan's, then each parameter no query reads that a control or text
    /// shows or a reference line or band takes its value from, then each that only decides about
    /// zones, each under a camelCase key from its caption, unique in the app (`state/parameters.ts`
    /// and `state/filters.ts` declare them under it). With how many there are before the last kind.
    fn app_inputs(&self) -> (Vec<AppParameter>, usize) {
        let planned = self.inputs.data.map_or(&[][..], DataQueries::inputs);
        let shown = self
            .inputs
            .layout
            .dashboards
            .iter()
            .flat_map(|d| &d.zones)
            .filter_map(|z| match &z.content {
                Some(ZoneContent::Parameter {
                    parameter: Some(parameter),
                    ..
                }) => self.parameter_field(parameter),
                _ => None,
            })
            .chain(self.text_parameters())
            .chain(self.reference_parameters())
            .filter_map(|field| rfm_plan::parameter_input(self.inputs.model, &field));
        let mut all: Vec<PlanInput> = planned.to_vec();
        for input in shown {
            if !all.iter().any(|i| i.id() == input.id()) {
                all.push(input);
            }
        }
        let read = all.len();
        for input in self.zone_parameters() {
            if !all.iter().any(|i| i.id() == input.id()) {
                all.push(input);
            }
        }
        let mut keys = Namespace::new();
        let inputs = all
            .into_iter()
            .map(|input| {
                let name = match &input {
                    PlanInput::Parameter { caption, .. } => camel(caption, "parameter"),
                    PlanInput::Clock { value_type, .. } => clock_key(*value_type).to_owned(),
                    PlanInput::Filter { caption, .. } => camel(caption, "filter"),
                };
                let tableau_format = match &input {
                    PlanInput::Parameter { .. } => self
                        .inputs
                        .workbook
                        .parameters
                        .iter()
                        .find(|p| {
                            self.parameter_field(&p.id)
                                .is_some_and(|f| f.as_str() == input.id())
                        })
                        .and_then(|p| p.default_format.clone()),
                    _ => None,
                };
                AppParameter {
                    key: keys.claim(&name, "", ""),
                    input,
                    tableau_format,
                    opening: None,
                }
            })
            // After the keys are claimed, so that a key means one parameter in every round.
            .filter(|p| !self.unused.contains(p.input.id()))
            .collect();
        (inputs, read)
    }

    /// The opening of each parameter the data plan reads from the model when the app loads
    /// ([`rfm_ir::plan::OpeningQuery`]): the query under a name of its own
    /// (`queries/opening-<caption>`), with a fixture holding the value Tableau opened the
    /// parameter on in the capture.
    fn openings(&mut self) {
        let mut inputs = std::mem::take(&mut self.app_inputs);
        for app_input in &mut inputs {
            if let PlanInput::Parameter {
                caption,
                opening: Some(opening),
                ..
            } = &app_input.input
            {
                app_input.opening = Some(self.opening(caption, opening));
            }
        }
        self.app_inputs = inputs;
    }

    fn opening(&mut self, caption: &str, opening: &rfm_ir::plan::OpeningQuery) -> AppOpening {
        let column = opening
            .plan
            .result
            .iter()
            .find(|c| c.name == opening.column);
        let sent = rfm_plan::dax::query(&opening.plan)
            .map_err(|error| format!("its text cannot be emitted ({error})"))
            .and_then(|dax| {
                column
                    .map(|c| (dax, c))
                    .ok_or_else(|| format!("its result has no column `{}`", opening.column))
            });
        let (dax, column) = match sent {
            Ok(sent) => sent,
            Err(why) => {
                let reason = format!(
                    "parameter:fieldDefault: the query of the value `{caption}` opens on cannot \
                     be sent: {why}"
                );
                self.warn(
                    Diagnostic::warning(codes::OPENING_REFUSED, reason.clone())
                        .with_support(SupportLevel::Unsupported),
                );
                return AppOpening::Refused { reason };
            }
        };
        let name = self.files.claim(
            &format!("queries/opening-{}", kebab(caption, "parameter")),
            "",
            "-",
        );
        let query = name.trim_start_matches("queries/").to_owned();
        let column_name = rfm_plan::dax::result_name(column);
        self.fixtures.push(fixture::opening_fixture(
            self.inputs.capture,
            &query,
            caption,
            &column_name,
            data::field_type(column.value_type),
        ));
        AppOpening::Query {
            query,
            dax,
            column: column_name,
        }
    }

    /// The fields of the parameters text shows (`<[Parameters].[P]>`): in text zones, in zone
    /// titles and in worksheet titles.
    fn text_parameters(&self) -> Vec<NodeId> {
        let mut fields = Vec::new();
        for zone in self.inputs.layout.dashboards.iter().flat_map(|d| &d.zones) {
            let content = match &zone.content {
                Some(ZoneContent::Text { text }) => Some(text),
                _ => None,
            };
            let title = zone.title.as_ref().and_then(|t| t.text.as_ref());
            for text in [content, title].into_iter().flatten() {
                for reference in &text.references {
                    if let TextReferenceTarget::Field { field } = &reference.target
                        && let Some((_, id)) = self.parameter_by_reference(field)
                    {
                        fields.push(id);
                    }
                }
            }
        }
        for plan in &self.inputs.visual.worksheets {
            for part in plan.title.iter().flat_map(|t| &t.parts) {
                if let TemplatePart::Field { field, .. } = part
                    && self.parameter_reference(&field.field).is_some()
                {
                    fields.push(field.field.clone());
                }
            }
        }
        fields
    }

    /// The fields of the parameters reference lines and bands are drawn at that the chart can
    /// follow: a number or a date, at its value or at an aggregate of it.
    fn reference_parameters(&self) -> Vec<NodeId> {
        self.inputs
            .visual
            .worksheets
            .iter()
            .flat_map(|plan| &plan.reference_lines)
            .filter_map(|line| match &line.value {
                ReferenceValue::Parameter { field } | ReferenceValue::Aggregate { field, .. } => {
                    Some(field.field.clone())
                }
                ReferenceValue::Constant { .. } => None,
            })
            .filter(|field| {
                matches!(
                    rfm_plan::parameter_input(self.inputs.model, field),
                    Some(PlanInput::Parameter {
                        value_type: ScalarType::Integer
                            | ScalarType::Real
                            | ScalarType::Date
                            | ScalarType::DateTime,
                        ..
                    })
                )
            })
            .collect()
    }

    /// A workbook parameter by the reference text makes to it, with its field.
    fn parameter_by_reference(&self, reference: &FieldRef) -> Option<(&'a Parameter, NodeId)> {
        let parameter = self
            .inputs
            .workbook
            .parameters
            .iter()
            .find(|p| p.reference() == *reference)?;
        Some((parameter, self.parameter_field(&parameter.id)?))
    }

    /// The reference text makes to a parameter's field (`fld:Parameters/<name>`).
    fn parameter_reference(&self, field: &NodeId) -> Option<FieldRef> {
        let source = &self
            .inputs
            .model
            .parameters
            .iter()
            .find(|p| &p.field == field)?
            .source;
        let parameter = self
            .inputs
            .workbook
            .parameters
            .iter()
            .find(|p| &p.id == source)?;
        Some(parameter.reference())
    }

    /// What text shows of each parameter that is an app input: its key, its saved value as
    /// Tableau shows it, and its aliases.
    fn text_inputs(&self) -> (BTreeMap<FieldRef, InputText>, BTreeMap<NodeId, InputText>) {
        let mut out = BTreeMap::new();
        let mut by_field = BTreeMap::new();
        for parameter in &self.inputs.workbook.parameters {
            let Some(field) = self.parameter_field(&parameter.id) else {
                continue;
            };
            let Some(AppParameter {
                key,
                input:
                    PlanInput::Parameter {
                        domain, default, ..
                    },
                ..
            }) = self
                .app_inputs
                .iter()
                .find(|i| i.input.id() == field.as_str())
            else {
                continue;
            };
            let aliases = self.parameter_aliases(&parameter.id, domain);
            let text = aliases
                .iter()
                .find(|a| a.value == *default)
                .map_or_else(|| literal_text(default), |a| a.label.clone());
            let input = InputText {
                key: key.clone(),
                text,
                aliases,
                field: false,
            };
            by_field.insert(field, input.clone());
            out.insert(parameter.reference(), input);
        }
        (out, by_field)
    }

    /// What text shows of each parameter that is no app input, when its saved value is the value
    /// it opens with (no `default-value-field`) and is shown as written: its alias, a string, or
    /// an integer. A real or a date is left out: its display format is not applied here.
    fn field_constants(&self) -> BTreeMap<NodeId, String> {
        let mut out = BTreeMap::new();
        for parameter in &self.inputs.workbook.parameters {
            if parameter.value_field.is_some() {
                continue;
            }
            let Some(field) = self.parameter_field(&parameter.id) else {
                continue;
            };
            if self.field_inputs.contains_key(&field) {
                continue;
            }
            let Some(text) = parameter
                .alias
                .clone()
                .or_else(|| parameter.value.as_deref().and_then(constant_text))
            else {
                continue;
            };
            out.insert(field, text);
        }
        out
    }

    /// The field of a workbook parameter (`param:<name>`): `fld:Parameters/<name>`.
    fn parameter_field(&self, parameter: &NodeId) -> Option<NodeId> {
        self.inputs
            .model
            .parameters
            .iter()
            .find(|p| &p.source == parameter)
            .map(|p| p.field.clone())
    }

    /// A sheet's module as the app holds it: each served variant's result columns joined to the
    /// sheet's fields by column instance, recorded where a variant names one otherwise than the
    /// saved state's query. A field a served variant's result does not carry is a diagnostic: the
    /// module fails in those states when run.
    fn app_module(
        &mut self,
        plan: &WorksheetPlan,
        fields: &[QueryField],
        module: &PlannedModule,
    ) -> AppQueryModule {
        let mut variants = Vec::new();
        for variant in &module.variants {
            match variant {
                PlannedVariant::Served {
                    when,
                    template,
                    columns,
                } => {
                    let mut differing = BTreeMap::new();
                    for field in fields {
                        match columns.get(&field.instance) {
                            Some(name) if *name != field.column => {
                                differing.insert(field.key.clone(), name.clone());
                            }
                            Some(_) => {}
                            None => self.warn(
                                Diagnostic::warning(
                                    codes::NO_RESULT_COLUMN,
                                    format!(
                                        "field {} of worksheet {} (column instance {}) is carried \
                                         by no result column of the query in some states of its \
                                         inputs: the query module fails in them when run",
                                        field.key, plan.name, field.instance
                                    ),
                                )
                                .with_support(SupportLevel::Unsupported)
                                .with_node(plan.id.clone()),
                            ),
                        }
                    }
                    variants.push(AppVariant::Served {
                        when: when.clone(),
                        template: template.clone(),
                        columns: differing,
                    });
                }
                PlannedVariant::Empty { when } => {
                    variants.push(AppVariant::Empty { when: when.clone() });
                }
                PlannedVariant::Unserved {
                    when,
                    check,
                    constructs,
                } => variants.push(AppVariant::Unserved {
                    when: when.clone(),
                    check: check.clone(),
                    constructs: constructs.clone(),
                }),
            }
        }
        AppQueryModule {
            status: module.status,
            inputs: module.inputs.clone(),
            variants,
        }
    }

    /// The title a worksheet zone draws above the chart, when it shows one: the zone's title
    /// text, else the worksheet's title, else its name; paragraphs of runs in the workbook's
    /// styles. A field of the sheet's query in it is a run showing the field's value; any other
    /// shows the state of the sheet's filter on it. A title of only blank lines is none.
    fn chart_title(
        &mut self,
        zone: &ZonePlan,
        plan: &WorksheetPlan,
        fields: &QueryFields,
    ) -> Option<Vec<Paragraph>> {
        let title = zone.title.as_ref().filter(|t| t.shown)?;
        let model = self.inputs.model;
        let (text, fields_unshown) = match (&title.text, &plan.title) {
            (Some(text), _) => (text.clone(), false),
            (None, Some(template)) => template_text(&template.parts, &|field| {
                self.parameter_reference(&field.field).or_else(|| {
                    fields
                        .get(&field.instance)
                        .map(|_| FieldRef::parse(&tableau_id(model, field)))?
                })
            }),
            (None, None) => (plain(&plan.name, false), false),
        };
        let name = plan.name.clone();
        let text = zones::apply_title_rule(&text, &self.inputs.workbook.style.rules);
        let text = self.themed(&text, TextKind::WorksheetTitle);
        let (mut paragraphs, dynamic) = zones::paragraphs(
            &text,
            &|p| (p == "Sheet Name").then(|| name.clone()),
            &|field| {
                let shown = || {
                    let reference = field.to_xml();
                    let shown = fields
                        .as_slice()
                        .iter()
                        .find(|f| f.tableau_id == reference)?;
                    Some(InputText {
                        key: shown.key.clone(),
                        text: format!("<{reference}>"),
                        aliases: Vec::new(),
                        field: true,
                    })
                };
                let input = self.text_inputs.get(field).cloned();
                input
                    .or_else(shown)
                    .or_else(|| self.filter_text(&plan.id, field))
            },
        );
        if dynamic || fields_unshown {
            self.warn(dynamic_text(&plan.id, "the title of worksheet", &plan.name));
        }
        for setting in zones::unread_settings(&text) {
            self.zone_setting(zone, &format!("{setting} of its title"));
        }
        self.base_style(zone, TextKind::WorksheetTitle, &mut paragraphs);
        paragraphs
            .iter()
            .any(|p| p.runs.iter().any(|r| !r.text.trim().is_empty()))
            .then_some(paragraphs)
    }

    fn zones(
        &mut self,
        plan: &DashboardPlan,
        workbook_title: &str,
        toggles: &Toggles,
        drawable: &mut BTreeSet<NodeId>,
    ) -> Vec<ZoneModule> {
        let mut ordered: Vec<&ZonePlan> = plan.zones.iter().collect();
        ordered.sort_by_key(|z| z.z);
        let mut out = Vec::new();
        let mut used_sheets = BTreeSet::new();
        for zone in ordered {
            let frame = zones::frame(&zone.decoration);
            let content = self.zone_content(plan, zone, workbook_title, toggles);
            let draws = content.is_some() || zones::frame_draws(&frame);
            if !draws {
                continue;
            }
            drawable.insert(zone.id.clone());
            let shown_by = toggles.shown_by(plan, zone);
            if !zone.visibility.initially_visible && shown_by.is_none() {
                self.warn(
                    Diagnostic::info(
                        codes::HIDDEN_ZONE,
                        format!(
                            "zone {} of `{}` is hidden when the dashboard opens and is left out",
                            zone_label(zone),
                            plan.name
                        ),
                    )
                    .with_support(SupportLevel::Approximate)
                    .with_node(zone.id.clone()),
                );
                continue;
            }
            let content = content.unwrap_or(ZoneRender::Frame);
            let dom_id = self.zone_dom_id(zone, &content, &mut used_sheets);
            out.push(ZoneModule {
                zone: zone.id.clone(),
                zone_id: zone.zone_id,
                dom_id,
                rect: toggles.boxes.get(&zone.id).copied().unwrap_or(zone.outer),
                frame,
                content,
                shown_by,
            });
        }
        out
    }

    fn zone_dom_id(
        &mut self,
        zone: &ZonePlan,
        content: &ZoneRender,
        used_sheets: &mut BTreeSet<NodeId>,
    ) -> String {
        if let ZoneRender::Sheet { sheet, .. } = content
            && used_sheets.insert(sheet.clone())
            && let Some(module) = self.sheets.iter().find(|s| &s.id == sheet)
        {
            return module.dom_id.clone();
        }
        let prefix = match content {
            ZoneRender::Frame => "frame",
            ZoneRender::Sheet { .. } => "sheet",
            ZoneRender::Text { .. } if zone.kind == ZoneKind::DashboardTitle => "title",
            ZoneRender::Text { .. } => "text",
            ZoneRender::Image { .. } => "image",
            ZoneRender::Legend { .. } | ZoneRender::FieldLegend { .. } => "legend",
            ZoneRender::NavigationButton { .. } | ZoneRender::ShowHideButton { .. } => "button",
            ZoneRender::FilterControl { .. } => "filter",
            ZoneRender::ParameterControl { .. } => "parameter",
            ZoneRender::Placeholder { construct, .. } => match construct {
                Construct::FilterControl => "filter",
                Construct::ParameterControl => "parameter",
                Construct::Legend => "legend",
                Construct::Image => "image",
                _ => "object",
            },
        };
        let name = zone
            .zone_id
            .map_or_else(|| prefix.to_owned(), |id| format!("{prefix}-{id}"));
        self.dom.claim(&name, "", "-")
    }

    /// What a zone draws inside its frame; `None` for zones that draw only their frame.
    fn zone_content(
        &mut self,
        dashboard: &DashboardPlan,
        zone: &ZonePlan,
        workbook_title: &str,
        toggles: &Toggles,
    ) -> Option<ZoneRender> {
        let model = self.inputs.model;
        let untitled = self
            .workbook_zone(dashboard, &zone.id)
            .is_some_and(|z| z.show_title == Some(false));
        match (&zone.kind, &zone.content) {
            (ZoneKind::Worksheet, Some(ZoneContent::Worksheet { worksheet })) => {
                if let Some(module) = self.sheets.iter().find(|s| &s.id == worksheet) {
                    // A placeholder sheet draws no title, so it takes no `untitled`.
                    let titled = module.blockers.is_empty()
                        && module.chart.as_ref().is_some_and(|c| c.title.is_some());
                    let shows_title = zone.title.as_ref().is_some_and(|t| t.shown);
                    let standard = module.blockers.is_empty()
                        && module.chart.as_ref().is_some_and(standard_columns)
                        && standard_fit(self.inputs.workbook, dashboard, &module.name);
                    // The evidence of two workbooks' tabs (5 of 5 runs, bold or not) shows a lone
                    // worksheet's title in Tableau Light at weight 300; the sheet's one title is
                    // drawn as on a dashboard.
                    if titled
                        && shows_title
                        && !dashboard.page.is_dashboard()
                        && self.theme().is_none()
                    {
                        self.zone_setting(
                            zone,
                            "the style Tableau gives a lone worksheet's title (Tableau Light, weight 300)",
                        );
                    }
                    Some(ZoneRender::Sheet {
                        sheet: worksheet.clone(),
                        untitled: titled && !shows_title,
                        standard,
                    })
                } else {
                    Some(self.placeholder(
                        zone,
                        Construct::Sheet,
                        sheet_name(worksheet),
                        "the worksheet has no visual plan",
                    ))
                }
            }
            (ZoneKind::Text, Some(ZoneContent::Text { text })) => {
                Some(self.text(dashboard, zone, text, workbook_title))
            }
            // A text object with no text: Tableau draws only its frame.
            (ZoneKind::Text, None) => None,
            (ZoneKind::DashboardTitle, _) => {
                let text = self
                    .inputs
                    .workbook
                    .dashboards
                    .iter()
                    .find(|d| d.id == dashboard.id)
                    .and_then(|d| d.title.clone())
                    .unwrap_or_else(|| plain(&dashboard.name, false));
                Some(self.text(dashboard, zone, &text, workbook_title))
            }
            (
                ZoneKind::Image,
                Some(ZoneContent::Image {
                    path,
                    asset,
                    scaled,
                    centered,
                    url,
                }),
            ) => {
                let Some(file) = asset.as_deref().and_then(|a| self.asset(a)) else {
                    let reason = if asset.is_some() {
                        "the packaged image could not be read or is larger than the size limit"
                    } else {
                        "the image is not packaged with the workbook"
                    };
                    return Some(self.placeholder(
                        zone,
                        Construct::Image,
                        format!("Image {}", path.rsplit(['/', '\\']).next().unwrap_or(path)),
                        reason,
                    ));
                };
                if let Some(url) = url {
                    self.zone_setting(zone, &format!("the link `{url}` of its image"));
                }
                Some(ZoneRender::Image {
                    asset: file,
                    fit: if *scaled {
                        ImageFit::Fit
                    } else {
                        ImageFit::None
                    },
                    center: *centered,
                })
            }
            (
                ZoneKind::ColorLegend,
                Some(ZoneContent::Field {
                    reference,
                    worksheet,
                    ..
                }),
            ) => {
                let id = reference.to_xml();
                let scale = worksheet.as_ref().and_then(|ws| {
                    self.scales
                        .iter()
                        .find(|s| &s.sheet == ws && self.scale_fields.get(&s.name) == Some(&id))
                });
                match scale.cloned() {
                    Some(scale) => Some(ZoneRender::Legend {
                        channel: LegendChannel::Color,
                        title: if untitled {
                            None
                        } else {
                            self.legend_title(zone, &scale)
                        },
                        scale: scale.name,
                        untitled,
                    }),
                    // A colour legend left on a dashboard after its worksheet stopped colouring its
                    // marks by a field: Tableau draws no legend there.
                    None if worksheet
                        .as_ref()
                        .is_some_and(|ws| self.colours_by_no_field(ws)) =>
                    {
                        None
                    }
                    None => Some(self.placeholder(
                        zone,
                        Construct::Legend,
                        format!("Color legend: {}", zones::field_label(reference)),
                        "no color scale of a shown worksheet matches it",
                    )),
                }
            }
            (
                kind @ (ZoneKind::SizeLegend | ZoneKind::ShapeLegend),
                Some(ZoneContent::Field {
                    reference,
                    worksheet,
                    ..
                }),
            ) => {
                let channel = if *kind == ZoneKind::SizeLegend {
                    LegendChannel::Size
                } else {
                    LegendChannel::Shape
                };
                let id = reference.to_xml();
                let drawn = worksheet
                    .as_ref()
                    .and_then(|ws| Some((ws, self.mark_field(ws, channel, &id)?)));
                match drawn {
                    Some((sheet, field)) => Some(ZoneRender::FieldLegend {
                        channel,
                        title: if untitled {
                            None
                        } else {
                            self.field_legend_title(zone, sheet, channel, &id, &field)
                        },
                        sheet: sheet.clone(),
                        field,
                        untitled,
                    }),
                    None => Some(self.placeholder(
                        zone,
                        Construct::Legend,
                        format!(
                            "{} legend: {}",
                            legend_kind(kind),
                            zones::field_label(reference)
                        ),
                        "no chart of a shown worksheet draws its marks by it",
                    )),
                }
            }
            (
                ZoneKind::ColorLegend
                | ZoneKind::SizeLegend
                | ZoneKind::ShapeLegend
                | ZoneKind::MapLegend,
                content,
            ) => {
                let field = match content {
                    Some(ZoneContent::Field { reference, .. }) => {
                        format!(": {}", zones::field_label(reference))
                    }
                    _ => String::new(),
                };
                let label = format!("{} legend{field}", legend_kind(&zone.kind));
                Some(self.placeholder(
                    zone,
                    Construct::Legend,
                    label,
                    "the app draws no map legend, nor a legend without its field",
                ))
            }
            (ZoneKind::FilterControl, content) => {
                let (label, drawn) = match content {
                    Some(ZoneContent::Field {
                        reference,
                        field,
                        worksheet,
                        mode,
                    }) => {
                        let label = self
                            .control_title(dashboard, zone, Some((reference, worksheet.as_ref())))
                            .unwrap_or_else(|| filter_title(model, reference, field.as_ref()));
                        let drawn = self
                            .filter_shown(reference, field.as_ref(), worksheet.as_ref())
                            .and_then(|(filter, shown)| {
                                let input = filter.and_then(|f| self.filter_input(&f.id));
                                let members = filter.is_some_and(|f| {
                                    matches!(
                                        f.saved.as_ref().unwrap_or(&f.kind),
                                        FilterKind::MemberRange { .. }
                                    )
                                });
                                filter_mode(mode.as_deref(), &shown, members).map(|mode| {
                                    (mode, input, shown, filter, worksheet.as_ref(), members)
                                })
                            });
                        (label, drawn)
                    }
                    _ => ("Filter".to_owned(), Err("the zone names no field")),
                };
                Some(match drawn {
                    Ok(((mode, multiple), input, shown, filter, worksheet, members)) => {
                        if input.is_none() {
                            self.not_wired(zone, worksheet, filter, &label);
                        }
                        let search = matches!(mode, ControlMode::List | ControlMode::Slider)
                            && !untitled
                            && !label.trim().is_empty()
                            && !self
                                .workbook_zone(dashboard, &zone.id)
                                .and_then(|z| z.options.get("show-search"))
                                .is_some_and(|v| v == "false")
                            && filter
                                .is_some_and(|f| categorical_filter(self.inputs.workbook, &f.id));
                        let measures = (|| {
                            let _ = input.as_ref()?;
                            match self.inputs.data?.measure_control(worksheet?, &filter?.id)? {
                                PlannedMeasureControl::Members(members) => Some(members.clone()),
                                PlannedMeasureControl::Refused { .. } => None,
                            }
                        })();
                        let quantitative_range =
                            !members && matches!(shown, FilterShown::Range { .. });
                        let domain = match (worksheet, filter, &input) {
                            _ if measures.is_some() => None,
                            (Some(worksheet), Some(filter), Some(input))
                                if matches!(mode, ControlMode::List | ControlMode::Dropdown)
                                    && !quantitative_range =>
                            {
                                self.control_domain(worksheet, &filter.id, input, &label)
                            }
                            (Some(worksheet), Some(filter), Some(input))
                                if matches!(mode, ControlMode::Slider) && !quantitative_range =>
                            {
                                if filter.drivers.domain == Some(ControlDomain::Database)
                                    || self.defaulted_domain(worksheet, &filter.id)
                                {
                                    // A slider that lists all values in the database, named or
                                    // by default, lists them as a drop-down does.
                                    self.control_domain(worksheet, &filter.id, input, &label)
                                } else {
                                    self.unlisted(worksheet, &filter.id, &label, UNLISTED_SLIDER);
                                    None
                                }
                            }
                            _ => None,
                        };
                        let tableau_id = filter
                            .and_then(|f| f.field.instance.as_ref())
                            .and_then(|id| model.instance(id))
                            // A date part's members are written as its headers write them (a
                            // year `2015`, a month `May`); a week's control text and a whole
                            // date's have no capture.
                            .filter(|i| {
                                matches!(
                                    i.derivation,
                                    InstanceDerivation::DatePart { part }
                                        if !matches!(part, DatePart::Week | DatePart::Mdy)
                                )
                            })
                            .map(|i| FieldRef::new(Some(&i.datasource), &i.name).to_xml());
                        ZoneRender::FilterControl {
                            input,
                            tableau_id,
                            title: label,
                            mode,
                            multiple,
                            shown,
                            untitled,
                            search,
                            domain,
                            measures,
                        }
                    }
                    Err(reason) => self.placeholder(
                        zone,
                        Construct::FilterControl,
                        format!("Filter: {label}"),
                        reason,
                    ),
                })
            }
            (ZoneKind::ParameterControl, content) => {
                let (label, drawn) = match content {
                    Some(ZoneContent::Parameter {
                        parameter,
                        reference,
                        mode,
                    }) => (
                        parameter
                            .as_ref()
                            .and_then(|p| {
                                self.inputs.workbook.parameters.iter().find(|w| &w.id == p)
                            })
                            .and_then(|p| p.caption.clone())
                            .unwrap_or_else(|| zones::field_label(reference)),
                        parameter
                            .as_ref()
                            .ok_or("the parameter does not resolve")
                            .and_then(|p| {
                                let title = self.control_title(dashboard, zone, None);
                                self.parameter_control(p, mode.as_deref(), untitled, title)
                            }),
                    ),
                    _ => ("Parameter".to_owned(), Err("the zone names no parameter")),
                };
                Some(drawn.unwrap_or_else(|reason| {
                    self.placeholder(
                        zone,
                        Construct::ParameterControl,
                        format!("Parameter: {label}"),
                        reason,
                    )
                }))
            }
            (ZoneKind::NavigationButton, _) => Some(self.navigation_button(zone)),
            (ZoneKind::ShowHideButton, _) => Some(self.show_hide_button(zone, toggles)),
            (
                ZoneKind::Blank
                | ZoneKind::TiledContainer
                | ZoneKind::HorizontalContainer
                | ZoneKind::VerticalContainer,
                _,
            ) => None,
            (kind, _) => Some(self.placeholder(
                zone,
                Construct::DashboardObject,
                object_label(kind),
                "the app does not draw this kind of object yet",
            )),
        }
    }

    fn text(
        &mut self,
        dashboard: &DashboardPlan,
        zone: &ZonePlan,
        text: &FormattedText,
        workbook_title: &str,
    ) -> ZoneRender {
        let kind = if zone.kind == ZoneKind::DashboardTitle {
            TextKind::DashboardTitle
        } else {
            TextKind::Text
        };
        let mut text = text.clone();
        if let Some(align) = self.dashboard_text_align(dashboard, zone) {
            for run in text.runs.iter_mut().filter(|r| r.font_alignment.is_none()) {
                run.font_alignment = Some(align.clone());
            }
        }
        let text = self.themed(&text, kind);
        let name = dashboard.name.clone();
        let workbook_title = workbook_title.to_owned();
        let (mut paragraphs, dynamic) = zones::paragraphs(
            &text,
            &|p| match p {
                "Sheet Name" => Some(name.clone()),
                "Workbook Name" => Some(workbook_title.clone()),
                _ => None,
            },
            &|field| self.text_inputs.get(field).cloned(),
        );
        if dynamic {
            self.warn(dynamic_text(
                &zone.id,
                &format!("text zone {} of dashboard", zone_label(zone)),
                &dashboard.name,
            ));
        }
        for setting in zones::unread_settings(&text) {
            self.zone_setting(zone, &format!("{setting} of its text"));
        }
        self.base_style(zone, kind, &mut paragraphs);
        ZoneRender::Text { paragraphs }
    }

    /// Whether no pane of a worksheet has a field on Color: its marks take a fixed colour or the
    /// default one.
    fn colours_by_no_field(&self, sheet: &NodeId) -> bool {
        self.inputs
            .workbook
            .worksheets
            .iter()
            .find(|w| &w.id == sheet)
            .is_some_and(|w| {
                w.panes
                    .iter()
                    .flat_map(|p| &p.encodings)
                    .all(|e| e.channel != EncodingChannel::Color)
            })
    }

    /// The key of the query field a sheet's chart sizes or shapes its marks by, given the
    /// field's Tableau id.
    fn mark_field(&self, sheet: &NodeId, channel: LegendChannel, id: &str) -> Option<String> {
        let (_, key, _) = self
            .mark_fields
            .get(sheet)?
            .iter()
            .find(|(c, _, field)| *c == channel && field == id)?;
        let chart = self
            .sheets
            .iter()
            .find(|s| &s.id == sheet)?
            .chart
            .as_ref()?;
        chart
            .layers
            .iter()
            .any(|l| {
                let by = if channel == LegendChannel::Size {
                    &l.size
                } else {
                    &l.shape
                };
                by.as_ref().is_some_and(|f| &f.field == key)
            })
            .then(|| key.clone())
    }

    /// The format a sheet's `legend-title-text` gives the legend of a channel and a field.
    fn legend_title_format(
        &self,
        sheet: &NodeId,
        attr: &str,
        id: &str,
    ) -> Option<&rfm_ir::workbook::style::Format> {
        self.inputs
            .workbook
            .worksheets
            .iter()
            .find(|w| &w.id == sheet)?
            .style
            .iter()
            .filter(|rule| rule.element == "legend-title-text")
            .flat_map(|rule| &rule.formats)
            .find(|f| f.attr == attr && f.field.as_deref() == Some(id))
    }

    /// A color legend's title in the workbook's style, where that is not the library's legend
    /// title style: the sheet's `legend-title-text` for the field when it is formatted text, else
    /// the scale's title, with the style theme's defaults set where its runs leave them unset.
    fn legend_title(&mut self, zone: &ZonePlan, scale: &ScaleModule) -> Option<Vec<Paragraph>> {
        let field = self.scale_fields.get(&scale.name)?;
        let formatted = self
            .legend_title_format(&scale.sheet, "color", field)
            .and_then(|f| f.text.clone());
        let text = match formatted {
            Some(text) => text,
            None => {
                let title = match &scale.title {
                    Some(title) => title.clone(),
                    // Tableau titles a combination's legend with its fields' titles, as the
                    // library does.
                    None if !scale.combination.is_empty() => scale
                        .combination
                        .iter()
                        .map(|key| self.query_field_title(&scale.query, key))
                        .collect::<Option<Vec<_>>>()?
                        .join(", "),
                    None => self.query_field_title(&scale.query, &scale.field)?,
                };
                plain(&title, false)
            }
        };
        self.styled_legend_title(zone, &text)
    }

    /// A size or shape legend's title: the workbook's, where it renames the legend or styles its
    /// title; else the field's title in the library's legend title style.
    fn field_legend_title(
        &mut self,
        zone: &ZonePlan,
        sheet: &NodeId,
        channel: LegendChannel,
        id: &str,
        field: &str,
    ) -> Option<Vec<Paragraph>> {
        let attr = if channel == LegendChannel::Size {
            "size"
        } else {
            "shape"
        };
        let format = self.legend_title_format(sheet, attr, id);
        let (text, renamed) = match (
            format.and_then(|f| f.text.clone()),
            format.and_then(|f| f.value.clone()),
        ) {
            (Some(text), _) => (text, true),
            (None, Some(title)) => (plain(&title, false), true),
            (None, None) => {
                let query = &self.sheets.iter().find(|s| &s.id == sheet)?.query;
                (plain(&self.query_field_title(query, field)?, false), false)
            }
        };
        if renamed {
            let text = self.themed(&text, TextKind::LegendTitle);
            let (mut paragraphs, _) = zones::paragraphs(&text, &|_| None, &|_| None);
            self.base_style(zone, TextKind::LegendTitle, &mut paragraphs);
            return Some(paragraphs);
        }
        self.styled_legend_title(zone, &text)
    }

    /// The title of a query field.
    fn query_field_title(&self, query: &str, key: &str) -> Option<String> {
        let query = self.queries.iter().find(|q| q.name == query)?;
        Some(query.fields.iter().find(|f| f.key == key)?.title.clone())
    }

    /// A legend title in the workbook's style, the style theme's defaults set where its runs
    /// leave them unset; `None` where that is the library's legend title style.
    fn styled_legend_title(
        &mut self,
        zone: &ZonePlan,
        text: &FormattedText,
    ) -> Option<Vec<Paragraph>> {
        let text = self.themed(text, TextKind::LegendTitle);
        let (mut paragraphs, _) = zones::paragraphs(&text, &|_| None, &|_| None);
        self.base_style(zone, TextKind::LegendTitle, &mut paragraphs);
        let styled = paragraphs.iter().any(|p| {
            p.align.is_some_and(|a| a != TextAlign::Left)
                || p.runs.iter().any(|r| {
                    r.bold
                        || r.italic
                        || r.underline
                        || r.font_family.is_some()
                        || r.font_size.is_some()
                        || r.color.is_some()
                })
        });
        styled.then_some(paragraphs)
    }

    /// The workbook's style theme (`<style-theme name>`); absent: the default theme.
    fn theme(&self) -> Option<&str> {
        self.inputs.workbook.style.theme.as_ref()?.name.as_deref()
    }

    /// The text with its style theme's defaults for `kind` set where its runs leave them unset.
    fn themed(&self, text: &FormattedText, kind: TextKind) -> FormattedText {
        match zones::theme_text(self.theme(), kind) {
            Some(theme) => zones::apply_theme(text, &theme, &self.inputs.workbook.style.rules),
            None => text.clone(),
        }
    }

    /// The alignment the dashboard's style sets for a text zone (`dash-text_<zone id>`), which its
    /// runs take where they set none.
    fn dashboard_text_align(&self, dashboard: &DashboardPlan, zone: &ZonePlan) -> Option<String> {
        let id = format!("dash-text_{}", zone.zone_id?);
        self.inputs
            .workbook
            .dashboards
            .iter()
            .find(|d| d.id == dashboard.id)?
            .style
            .iter()
            .filter(|rule| rule.element == "dash-text")
            .flat_map(|rule| &rule.formats)
            .find(|f| f.attr == "text-align" && f.format_id.as_deref() == Some(id.as_str()))
            .and_then(|f| f.value.clone())
    }

    /// Fills what the workbook's `all` style rule sets and counts what is left to the library's
    /// defaults, which are Tableau's in the default theme, where the workbook's theme differs in a
    /// way the evidence does not establish.
    fn base_style(&mut self, zone: &ZonePlan, kind: TextKind, paragraphs: &mut [Paragraph]) {
        zones::apply_workbook_font(paragraphs, &self.inputs.workbook.style.rules);
        let theme = zones::theme_text(self.theme(), kind);
        let taken = zones::base_style_taken(paragraphs, kind, &theme.unwrap_or(ThemeText::UNKNOWN));
        if taken.is_empty() {
            return;
        }
        let what = match kind {
            TextKind::WorksheetTitle => "a worksheet title",
            TextKind::DashboardTitle => "a dashboard title",
            TextKind::Text => "a text object",
            TextKind::LegendTitle => "a legend title",
        };
        let why = match (self.theme(), theme) {
            (Some(name), Some(_)) => format!(
                "Tableau's default for {what} in the `{name}` style theme is not established"
            ),
            (name, _) => format!(
                "the workbook's style theme `{}` is not one whose defaults are established",
                name.unwrap_or_default()
            ),
        };
        self.warn(
            Diagnostic::info(
                codes::TEXT_BASE_STYLE,
                format!(
                    "zone {} takes the library's default for {what} in Tableau's default theme for {}: the workbook leaves it unset and {why}",
                    zone_label(zone),
                    taken.join(", ")
                ),
            )
            .with_support(SupportLevel::Approximate)
            .with_node(zone.id.clone()),
        );
    }

    fn zone_setting(&mut self, zone: &ZonePlan, setting: &str) {
        self.warn(
            Diagnostic::warning(
                codes::ZONE_SETTING,
                format!("zone {} is drawn without {setting}", zone_label(zone)),
            )
            .with_support(SupportLevel::Approximate)
            .with_node(zone.id.clone()),
        );
    }

    /// The app's file for a packaged image, once per image.
    fn asset(&mut self, source: &str) -> Option<String> {
        if let Some(existing) = self.assets.iter().find(|a| a.source == source) {
            return Some(existing.file.clone());
        }
        let bytes = self.inputs.assets.get(source)?;
        let leaf = source.rsplit(['/', '\\']).next().unwrap_or(source);
        let (stem, extension) = leaf.rsplit_once('.').unwrap_or((leaf, ""));
        let extension = extension.to_ascii_lowercase();
        let stem = self
            .files
            .claim(&format!("assets/{}", kebab(stem, "image")), "", "-");
        let stem = stem.trim_start_matches("assets/");
        let file = if extension.is_empty() {
            stem.to_owned()
        } else {
            format!("{stem}.{extension}")
        };
        let name = self.values.claim(&camel(stem, "image"), "Image", "");
        self.assets.push(AppAsset {
            file: file.clone(),
            name,
            source: source.to_owned(),
            base64: base64::encode(bytes),
        });
        Some(file)
    }

    /// A parameter control in Tableau's mode (`compact`, `list`, `slider`, `type_in`, `datetime`;
    /// none: a list for a list domain, a slider for a range, else a text box), or why it cannot be
    /// drawn.
    fn parameter_control(
        &self,
        parameter: &NodeId,
        mode: Option<&str>,
        untitled: bool,
        title: Option<String>,
    ) -> Result<ZoneRender, &'static str> {
        let field = self
            .parameter_field(parameter)
            .ok_or("the parameter has no field in the semantic model")?;
        let app_input = self
            .app_inputs
            .iter()
            .find(|i| i.input.id() == field.as_str())
            .ok_or("the parameter's type or saved value cannot be read")?;
        let PlanInput::Parameter { domain, unread, .. } = &app_input.input else {
            return Err("the parameter is a clock reading");
        };
        let noted = |construct: &str| unread.iter().any(|u| u.construct == construct);
        if noted("parameter:default") {
            return Err(
                "the parameter's saved value is not in its domain, so no state of the control \
                 holds it (parameter:default)",
            );
        }
        if noted("parameter:fieldDefault")
            && !matches!(app_input.opening, Some(AppOpening::Query { .. }))
        {
            return Err(
                "the parameter opens on a field's value, which the document does not hold, so \
                 the control's opening state is not known (parameter:fieldDefault)",
            );
        }
        let mode = match (mode, domain) {
            (Some("compact"), _) => ControlMode::Dropdown,
            (Some("list"), _) | (None, ParameterDomain::List { .. }) => ControlMode::List,
            (Some("slider"), ParameterDomain::List { .. })
            | (
                Some("slider") | None,
                ParameterDomain::Range {
                    min: Some(_),
                    max: Some(_),
                    ..
                },
            ) => ControlMode::Slider,
            (Some("slider"), _) => return Err("a slider over an unbounded domain"),
            (Some("type_in" | "datetime"), _) | (None, _) => ControlMode::TypeIn,
            (Some(_), _) => return Err("the control mode is not known"),
        };
        if matches!(mode, ControlMode::Dropdown | ControlMode::List)
            && !matches!(domain, ParameterDomain::List { .. })
        {
            if noted("parameter:fieldDomain") {
                return Err(
                    "the parameter's list is a field's values when the workbook opens, which \
                     the document does not hold (parameter:fieldDomain)",
                );
            }
            return Err("a list of a domain that is not a list");
        }
        let aliases = self.parameter_aliases(parameter, domain);
        let caption = self
            .inputs
            .workbook
            .parameters
            .iter()
            .find(|p| &p.id == parameter)
            .and_then(|p| p.caption.as_ref());
        Ok(ZoneRender::ParameterControl {
            input: app_input.key.clone(),
            mode,
            aliases,
            title: title.filter(|t| !untitled && Some(t) != caption),
            untitled,
        })
    }

    /// The title the author gave a control: the zone's own (`custom-title`), else the title the
    /// control's worksheet gives its field in the `quick-filter` style rule.
    fn control_title(
        &self,
        dashboard: &DashboardPlan,
        zone: &ZonePlan,
        field: Option<(&FieldRef, Option<&NodeId>)>,
    ) -> Option<String> {
        let own = self
            .workbook_zone(dashboard, &zone.id)
            .filter(|z| z.options.get("custom-title").is_some_and(|v| v == "true"))
            .and_then(|z| z.text.as_ref())
            .map(|text| {
                text.plain_text()
                    .split(['\n', '\r', 'Æ'])
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            });
        own.or_else(|| {
            let (reference, worksheet) = field?;
            let written = reference.to_xml();
            self.inputs
                .workbook
                .worksheets
                .iter()
                .find(|w| Some(&w.id) == worksheet)?
                .style
                .iter()
                .filter(|rule| rule.element == "quick-filter")
                .flat_map(|rule| &rule.formats)
                .find(|f| f.attr == "title" && f.field.as_deref() == Some(written.as_str()))
                .and_then(|f| f.value.clone())
        })
    }

    /// The labels Tableau shows for values of a parameter's list instead of the value, in the
    /// list's order: a member's alias where it differs from the value.
    fn parameter_aliases(&self, parameter: &NodeId, domain: &ParameterDomain) -> Vec<ValueAlias> {
        match domain {
            ParameterDomain::List { values } => self
                .inputs
                .workbook
                .parameters
                .iter()
                .find(|p| &p.id == parameter)
                .map(|p| {
                    // A list saved with aliases and no members is its saved value alone
                    // (`parameter:emptyList`), shown by that value's alias.
                    let saved =
                        p.members
                            .is_empty()
                            .then(|| rfm_ir::workbook::datasource::Member {
                                value: p.value.clone().unwrap_or_default(),
                                alias: None,
                            });
                    p.members
                        .iter()
                        .chain(saved.as_ref())
                        .zip(values)
                        .filter_map(|(member, value)| {
                            let label = member.alias.clone().or_else(|| {
                                p.aliases
                                    .iter()
                                    .find(|a| a.key == member.value)
                                    .map(|a| a.value.clone())
                            })?;
                            let same =
                                matches!(value, Literal::String { value } if *value == label);
                            (!same).then(|| ValueAlias {
                                value: value.clone(),
                                label,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// The worksheet filter a filter control shows (by its column instance, else by its field),
    /// and what it shows selected in the saved state.
    fn filter_shown(
        &self,
        reference: &FieldRef,
        field: Option<&NodeId>,
        worksheet: Option<&NodeId>,
    ) -> Result<(Option<&'a FilterInfo>, FilterShown), &'static str> {
        let candidates: Vec<&FilterInfo> = self
            .inputs
            .model
            .filters
            .iter()
            .filter(|f| match &f.scope {
                FilterScope::Worksheet { worksheet: w } => Some(w) == worksheet,
                FilterScope::DataSource { .. } => true,
                FilterScope::Extract { .. } => false,
            })
            .collect();
        let filter = candidates
            .iter()
            .find(|f| &f.field.reference == reference)
            .or_else(|| {
                candidates
                    .iter()
                    .find(|f| field.is_some() && f.field.field.as_ref() == field)
            });
        let Some(&filter) = filter else {
            return Ok((None, FilterShown::All));
        };
        let shown = match filter.saved.as_ref().unwrap_or(&filter.kind) {
            FilterKind::Members { ranges, .. } if !ranges.is_empty() => {
                return Err("filter controls over ranges of members are not drawn yet");
            }
            FilterKind::Members { mode, members, .. } => match mode {
                MemberMode::All => FilterShown::All,
                MemberMode::None => FilterShown::Members {
                    members: Vec::new(),
                    exclude: false,
                },
                MemberMode::Include | MemberMode::Exclude => FilterShown::Members {
                    members: members.iter().map(|m| member_text(m)).collect(),
                    exclude: *mode == MemberMode::Exclude,
                },
            },
            FilterKind::Range { min, max, .. } => FilterShown::Range {
                min: min.as_deref().map(member_text),
                max: max.as_deref().map(member_text),
            },
            FilterKind::MemberRange { from, to } => FilterShown::Range {
                min: from.as_deref().map(member_text),
                max: to.as_deref().map(member_text),
            },
            FilterKind::RelativeDate { .. } => {
                return Err("relative-date filter controls are not drawn yet");
            }
            FilterKind::TopN { .. }
            | FilterKind::Condition { .. }
            | FilterKind::Tuples { .. }
            | FilterKind::Other { .. } => FilterShown::All,
        };
        Ok((Some(filter), shown))
    }

    /// The app input that holds a worksheet filter's state: the control input that sets it.
    fn filter_input(&self, filter: &NodeId) -> Option<String> {
        self.app_inputs.iter().find_map(|p| match &p.input {
            PlanInput::Filter {
                source: FilterSource::Control { filters, .. },
                ..
            } if filters.contains(filter) => Some(p.key.clone()),
            _ => None,
        })
    }

    /// What a title shows of a field its sheet's query does not hold: the state of the sheet's
    /// filter on it (an action's filter: on the level it selects), as Tableau prints it, but for
    /// three members, whose form is the app's own. Without an app input the state is the saved
    /// one, printed only when it keeps every member and no action has emptied the sheet. `None`:
    /// no filter, two inputs, an action that sets the field in an input of its own, a date part
    /// other than a year, or a state whose text is not known.
    fn filter_text(&self, sheet: &NodeId, field: &FieldRef) -> Option<InputText> {
        let Inputs {
            workbook, model, ..
        } = self.inputs;
        let sheet = workbook.worksheets.iter().find(|w| w.id == *sheet)?;
        let held: Vec<_> = sheet
            .filters
            .iter()
            .filter(|f| {
                let level = f.selection.as_ref().and_then(|s| s.level.as_ref());
                f.field.datasource == field.datasource
                    && [Some(&f.field.name), level].contains(&Some(&field.name))
            })
            .collect();
        // An action sets the field too in an input that names no filter the sheet saved on it.
        let fields: Vec<_> = held
            .iter()
            .filter_map(|f| model.field(model.filter(&f.id)?.field.field.as_ref()?))
            .flat_map(|f| f.levels.iter().map(|l| &l.field).chain([&f.id]))
            .collect();
        let actions = self.inputs.data.map_or(&[][..], DataQueries::actions);
        if actions.iter().flat_map(|a| &a.writes).any(|w| {
            w.target == sheet.id
                && w.fields.iter().any(|f| fields.contains(&f))
                && !held.iter().any(|f| w.input == format!("action:{}", f.id))
        }) {
            return None;
        }
        let mut inputs = self.app_inputs.iter().filter(|i| match &i.input {
            PlanInput::Filter { id, source, .. } => held.iter().any(|f| match source {
                FilterSource::Control { filters, .. } => filters.contains(&f.id),
                FilterSource::Action { .. } => *id == format!("action:{}", f.id),
            }),
            _ => false,
        });
        let Some(input) = inputs.next() else {
            let selections = || sheet.filters.iter().filter_map(|f| f.selection.as_ref());
            let emptied = selections()
                .flat_map(|s| &s.children)
                .any(|c| c.function == GroupFilterFunction::EmptyLevel);
            let all = held.iter().all(|f| {
                f.selection
                    .as_ref()
                    .is_some_and(|s| s.function == GroupFilterFunction::LevelMembers)
            });
            return (all && !held.is_empty() && !emptied).then(|| InputText {
                key: String::new(),
                text: "All".to_owned(),
                aliases: Vec::new(),
                field: false,
            });
        };
        let PlanInput::Filter {
            shape: FilterShape::Members,
            value_types,
            default,
            ..
        } = &input.input
        else {
            return None;
        };
        // The members of a date part are its numbers; only a year is printed as one.
        let numbered = |derivation: &InstanceDerivation| match derivation {
            InstanceDerivation::DatePart { part } => *part != DatePart::Year,
            _ => false,
        };
        let numbered = held.iter().filter_map(|f| model.filter(&f.id)).any(|f| {
            let own = f.field.instance.as_ref().and_then(|i| model.instance(i));
            let action = f.field.field.as_ref().and_then(|id| model.field(id));
            own.is_some_and(|i| numbered(&i.derivation))
                || action.is_some_and(|a| a.levels.iter().any(|l| numbered(&l.derivation)))
        });
        if inputs.next().is_some()
            || numbered
            || !matches!(value_types[..], [ScalarType::String | ScalarType::Integer])
        {
            return None;
        }
        let names: BTreeSet<&String> = held
            .iter()
            .filter_map(|f| model.field(model.filter(&f.id)?.field.field.as_ref()?))
            .map(|f| &f.name)
            .chain([&field.name])
            .collect();
        let aliases: Vec<ValueAlias> = workbook
            .datasources
            .iter()
            .filter(|d| {
                Some(&d.name) == field.datasource.as_ref() && d.aliases_enabled != Some(false)
            })
            .flat_map(|d| &d.columns)
            .filter(|c| names.contains(&c.name))
            .flat_map(|c| &c.aliases)
            .filter_map(|a| {
                Some(ValueAlias {
                    value: literal::member(&a.key)?.plan_value()?,
                    label: a.value.clone(),
                })
            })
            .collect();
        let label = |value: &Literal| match aliases.iter().find(|a| a.value == *value) {
            Some(alias) => alias.label.clone(),
            None if *value == Literal::Null => "Null".to_owned(),
            None => literal_text(value),
        };
        let text = match default {
            FilterPredicate::All => "All".to_owned(),
            FilterPredicate::Empty => "None".to_owned(),
            FilterPredicate::In { values, ranges } if ranges.is_empty() => {
                let labels: Vec<String> = values.iter().map(label).collect();
                match labels.len() {
                    0..=2 => labels.join(" & "),
                    3 => labels.join(", "),
                    n => format!("{} and {} more", labels[..3].join(", "), n - 3),
                }
            }
            _ => return None,
        };
        Some(InputText {
            key: input.key.clone(),
            text,
            aliases,
            field: false,
        })
    }

    /// The query that lists the members of a worksheet filter's control, named once per
    /// worksheet and filter: the data plan's domain query with its fixture, or `None` (the
    /// control lists the members its states name) when the plan has none the app can send, which
    /// a diagnostic says once.
    fn control_domain(
        &mut self,
        worksheet: &NodeId,
        filter: &NodeId,
        input: &str,
        title: &str,
    ) -> Option<String> {
        let key = (worksheet.clone(), filter.clone());
        if let Some(name) = self.domain_names.get(&key) {
            return name.clone();
        }
        let name = self.new_domain(worksheet, filter, input, title);
        self.domain_names.insert(key, name.clone());
        name
    }

    /// Whether the data plan's domain query of a worksheet filter's control lists Tableau's
    /// default because the workbook names no domain.
    fn defaulted_domain(&self, worksheet: &NodeId, filter: &NodeId) -> bool {
        self.inputs
            .data
            .and_then(|data| data.domain(worksheet, filter))
            .is_some_and(|planned| planned.as_ref().is_ok_and(|p| p.defaulted))
    }

    /// Says once per worksheet and filter that a member control lists only the members its
    /// states name, and why: the app sends it no domain query.
    fn unlisted(&mut self, worksheet: &NodeId, filter: &NodeId, title: &str, why: &str) {
        if self.inputs.data.is_none()
            || !self
                .unlisted_controls
                .insert((worksheet.clone(), filter.clone()))
        {
            return;
        }
        let name = self
            .inputs
            .visual
            .worksheet(worksheet)
            .map_or_else(|| worksheet.to_string(), |plan| plan.name.clone());
        self.warn(no_domain_query(title, &name, filter, why));
    }

    fn new_domain(
        &mut self,
        worksheet: &NodeId,
        filter: &NodeId,
        input: &str,
        title: &str,
    ) -> Option<String> {
        let data = self.inputs.data?;
        let plan = self.inputs.visual.worksheet(worksheet)?;
        let Some(planned) = data.domain(worksheet, filter) else {
            // The input is shared through the filter's group: another worksheet's planned query
            // reads it, while this worksheet has no control of the filter in the data plan.
            let why = if matches!(data.get(worksheet), Some(SheetData::Planned(_))) {
                "the data plan lists no control of this filter on the worksheet"
            } else {
                "the worksheet does not plan, so the data path planned none of its controls; the \
                 control sets the filter of its group's planned worksheets"
            };
            self.warn(no_domain_query(title, &plan.name, filter, why));
            return None;
        };
        let planned = match planned {
            Ok(planned) => planned,
            Err(reasons) => {
                let why = format!(
                    "the data path planned no query of its members ({})",
                    reasons.join("; ")
                );
                self.warn(no_domain_query(title, &plan.name, filter, &why));
                return None;
            }
        };
        let stem = format!("{} {title}", plan.name);
        let name = self.files.claim(
            &format!("queries/domain-{}", kebab(&stem, "filter")),
            "",
            "-",
        );
        let name = name.trim_start_matches("queries/").to_owned();
        let export = self.values.claim(&camel(&stem, "filter"), "Domain", "");
        let fields = vec![QueryField {
            key: "member".to_owned(),
            instance: planned.instance.clone(),
            tableau_id: planned.oracle_field.clone(),
            column: planned.column.name.clone(),
            value_type: planned.column.value_type,
            role: QueryFieldRole::Dimension,
            title: title.to_owned(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        }];
        let module = planned
            .module
            .as_ref()
            .map(|m| self.app_module(plan, &fields, m));
        let mut fixture = fixture::domain_fixture(
            self.inputs.capture,
            &name,
            &plan.name,
            &planned.oracle_field,
            planned.domain == Some(ControlDomain::Database),
            &planned.column.name,
            planned.column.value_type,
        );
        if module.is_some() {
            fixture.dax = Some(planned.dax.clone());
        }
        self.fixtures.push(fixture);
        self.domains.push(AppDomain {
            input: input.to_owned(),
            domain: planned.domain,
            form: planned.form,
            query: QueryModule {
                name: name.clone(),
                export,
                sheet: worksheet.clone(),
                fields,
                dax: Some(planned.dax.clone()),
                module,
                remainder: None,
            },
        });
        Some(name)
    }

    /// Says why a filter control is drawn but not wired (`ASM0408`): the filter's own reason
    /// first, since planning its worksheet would not wire it, then its worksheet's. Nothing when
    /// the app is assembled without a data plan, where no control is wired.
    fn not_wired(
        &mut self,
        zone: &ZonePlan,
        worksheet: Option<&NodeId>,
        filter: Option<&FilterInfo>,
        title: &str,
    ) {
        let Some(data) = self.inputs.data else {
            return;
        };
        let name = worksheet.map(|w| {
            self.inputs
                .visual
                .worksheet(w)
                .map_or_else(|| w.to_string(), |plan| plan.name.clone())
        });
        let sheet = || match &name {
            Some(name) => format!("worksheet `{name}`"),
            None => "its worksheet".to_owned(),
        };
        let (key, why) = match (filter, worksheet.and_then(|w| data.get(w))) {
            (None, _) => (
                "noFilter".to_owned(),
                format!("its field matches no filter of {}", sheet()),
            ),
            (Some(filter), sheet_data) => {
                match (
                    rfm_plan::no_filter_input(self.inputs.model, filter),
                    sheet_data,
                ) {
                    (Some(no), _) => (no.key().to_owned(), no.message()),
                    (None, Some(SheetData::Unplanned { reasons, .. })) => {
                        let mut blockers: Vec<&str> = reasons
                            .iter()
                            .map(|r| r.split_once(": ").map_or(r.as_str(), |(head, _)| head))
                            .collect();
                        blockers.sort_unstable();
                        blockers.dedup();
                        (
                            "sheetUnplanned".to_owned(),
                            format!("{} does not plan ({})", sheet(), blockers.join("; ")),
                        )
                    }
                    (None, None) => (
                        "sheetNotInPlan".to_owned(),
                        format!("the data plan does not cover {}", sheet()),
                    ),
                    (None, Some(SheetData::Planned(_))) => {
                        match worksheet.and_then(|w| data.measure_control(w, &filter.id)) {
                            Some(PlannedMeasureControl::Refused { construct, message }) => {
                                (construct.clone(), message.clone())
                            }
                            _ => (
                                "inputUnread".to_owned(),
                                format!(
                                    "{} plans, and no planned query reads the filter's input",
                                    sheet()
                                ),
                            ),
                        }
                    }
                }
            }
        };
        let of = name
            .as_ref()
            .map_or_else(String::new, |n| format!(" of worksheet `{n}`"));
        self.warn(
            Diagnostic::warning(
                codes::CONTROL_NOT_WIRED,
                format!("the filter control `{title}`{of} is drawn but not wired ({key}): {why}"),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(zone.id.clone()),
        );
    }

    fn placeholder(
        &mut self,
        zone: &ZonePlan,
        construct: Construct,
        label: String,
        reason: &str,
    ) -> ZoneRender {
        self.warn(
            Diagnostic::warning(
                codes::ZONE_PLACEHOLDER,
                format!(
                    "zone {} ({}) is drawn as a placeholder: {reason}",
                    zone_label(zone),
                    construct.as_str()
                ),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(zone.id.clone()),
        );
        ZoneRender::Placeholder { construct, label }
    }
}

/// Why a member slider that does not list all values in the database is not given a query of its
/// members.
const UNLISTED_SLIDER: &str = "a slider over members is given a query of its members only where \
                               it lists all values in the database";

/// The fields a sheet's headers are ordered by that the view draws nowhere, added to `fields`
/// where its query returns them in every state it is served in: each field a header is sorted
/// by, and the values that order a header ([`rfm_ir::plan::OrderValue`]), which are returned
/// as fields of their own. Returns those values, and the keys of all the fields added: no
/// diagnostic says a capture lacks them, since Tableau lists a field the view does not draw
/// only sometimes, and an order value never as a column of its own (the fixture reads it from
/// the measure it is computed from where it can, [`fixture::Unlisted`]).
fn order_fields(
    model: &SemanticModel,
    plan: &WorksheetPlan,
    query: &PlannedQuery,
    fields: &mut QueryFields,
) -> (Vec<chart::OrderField>, Vec<String>) {
    let everywhere = |instance: &NodeId| {
        query.columns.contains_key(instance)
            && query.module.as_ref().is_none_or(|m| {
                m.variants.iter().all(|v| match v {
                    PlannedVariant::Served { columns, .. } => columns.contains_key(instance),
                    PlannedVariant::Empty { .. } | PlannedVariant::Unserved { .. } => true,
                })
            })
    };
    let mut keys = Vec::new();
    for order in &plan.orders {
        let Ordering::ByField { using, .. } = &order.order else {
            continue;
        };
        let instances = [
            Some(using.instance.clone()),
            chart::swapped(&using.instance),
        ];
        if instances.iter().flatten().any(|i| fields.get(i).is_some()) {
            continue;
        }
        let Some(instance) = instances.into_iter().flatten().find(|i| everywhere(i)) else {
            continue;
        };
        let Some(column) = query.columns.get(&instance) else {
            continue;
        };
        let field = FieldUse {
            instance,
            ..using.clone()
        };
        keys.push(fields.add_sort_field(model, &field, column.name.clone()));
    }
    let mut out = Vec::new();
    for order in &query.order_values {
        let Some(column) = query.columns.get(&order.instance) else {
            continue;
        };
        if !everywhere(&order.instance) || fields.get(&order.instance).is_some() {
            continue;
        }
        let key = fields.add_order_value(&order.instance, column.name.clone());
        keys.push(key.clone());
        out.push(chart::OrderField {
            key,
            header: order.header.clone(),
            using: order.using.clone(),
            enclosing: order.enclosing.clone(),
        });
    }
    (out, keys)
}

/// Why a wired member control lists only the members its states name (`ASM0405`); the zone counts
/// as unfinished (`filterControlDomain`).
fn no_domain_query(title: &str, worksheet: &str, filter: &NodeId, why: &str) -> Diagnostic {
    Diagnostic::warning(
        codes::NO_DOMAIN_QUERY,
        format!(
            "the filter control `{title}` of worksheet `{worksheet}` lists only the members its \
             states name: {why}"
        ),
    )
    .with_support(SupportLevel::Approximate)
    .with_node(filter.clone())
}

/// The app's identity, from the workbook's file name.
fn identity(file_name: &str) -> AppIdentity {
    let title = file_name
        .strip_suffix(".twbx")
        .or_else(|| file_name.strip_suffix(".twb"))
        .unwrap_or(file_name)
        .to_owned();
    let package = kebab(&title, "app");
    AppIdentity {
        env_prefix: upper_snake(&package, "app"),
        package,
        connector: "model".to_owned(),
        title,
    }
}

/// The worksheets `zones` show, in order, each with the first zone that shows its title, else the
/// first that shows it: the sheet's module draws that title, and a zone that hides it says so.
fn shown_sheets<'p>(zones: impl Iterator<Item = &'p ZonePlan>) -> Vec<ShownSheet<'p>> {
    let mut out: Vec<ShownSheet<'p>> = Vec::new();
    for zone in zones {
        if let (ZoneKind::Worksheet, Some(ZoneContent::Worksheet { worksheet })) =
            (&zone.kind, &zone.content)
        {
            let titled = |zone: &ZonePlan| zone.title.as_ref().is_some_and(|t| t.shown);
            match out.iter_mut().find(|s| &s.id == worksheet) {
                Some(shown) if titled(zone) && !titled(shown.zone) => shown.zone = zone,
                Some(_) => {}
                None => out.push(ShownSheet {
                    id: worksheet.clone(),
                    zone,
                }),
            }
        }
    }
    out
}

/// Per worksheet, the Tableau ids of the fields whose color legend one of `zones` shows.
fn legends<'p>(zones: impl Iterator<Item = &'p ZonePlan>) -> BTreeMap<NodeId, BTreeSet<String>> {
    let mut out: BTreeMap<NodeId, BTreeSet<String>> = BTreeMap::new();
    for zone in zones {
        if let (
            ZoneKind::ColorLegend,
            Some(ZoneContent::Field {
                reference,
                worksheet: Some(worksheet),
                ..
            }),
        ) = (&zone.kind, &zone.content)
        {
            out.entry(worksheet.clone())
                .or_default()
                .insert(reference.to_xml());
        }
    }
    out
}

/// The key a module names a clock input by: the kit's `clock.today` (a date) or `clock.now`.
fn clock_key(value_type: ScalarType) -> &'static str {
    if value_type == ScalarType::Date {
        "today"
    } else {
        "now"
    }
}

fn sheet_name(id: &NodeId) -> String {
    id.as_str()
        .strip_prefix("ws:")
        .unwrap_or(id.as_str())
        .to_owned()
}

fn zone_label(zone: &ZonePlan) -> String {
    zone.zone_id
        .map_or_else(|| zone.id.as_str().to_owned(), |id| id.to_string())
}

fn legend_kind(kind: &ZoneKind) -> &'static str {
    match kind {
        ZoneKind::SizeLegend => "Size",
        ZoneKind::ShapeLegend => "Shape",
        ZoneKind::MapLegend => "Map",
        _ => "Color",
    }
}

/// Tableau's default title for a filter control: the field's caption, with an aggregation or date
/// part when Tableau names it ("Avg. Sales", "Year of Order Date").
fn filter_title(model: &SemanticModel, reference: &FieldRef, field: Option<&NodeId>) -> String {
    let name = field
        .and_then(|f| model.field(f))
        .and_then(|f| f.caption.clone())
        .unwrap_or_else(|| zones::field_label(reference));
    let Some(instance) = model.instances.iter().find(|i| {
        reference.datasource.as_deref() == Some(i.datasource.as_str()) && i.name == reference.name
    }) else {
        return name;
    };
    match &instance.derivation {
        InstanceDerivation::Aggregate { function } => fields::aggregate_title(function, name),
        InstanceDerivation::DatePart { part } | InstanceDerivation::DateTrunc { part } => {
            format!("{} of {name}", fields::part_title(part))
        }
        _ => name,
    }
}

/// How a filter control is drawn, from its mode in the workbook (`dropdown`, `checklist`, …), and
/// whether it takes several values. Without a mode Tableau draws a check list, also for a range of
/// members; a slider for a quantitative range.
fn filter_mode(
    mode: Option<&str>,
    shown: &FilterShown,
    members: bool,
) -> Result<(ControlMode, bool), &'static str> {
    let range = matches!(shown, FilterShown::Range { .. });
    Ok(match mode {
        Some("dropdown") => (ControlMode::Dropdown, false),
        Some("checkdropdown") => (ControlMode::Dropdown, true),
        Some("radiolist") => (ControlMode::List, false),
        Some("checklist") => (ControlMode::List, true),
        Some("slider") => (ControlMode::Slider, false),
        Some("pattern") => (ControlMode::TypeIn, false),
        Some("typeinlist") => (ControlMode::TypeIn, true),
        None if range && !members => (ControlMode::Slider, false),
        None => (ControlMode::List, true),
        Some(_) => return Err("the filter control's mode is not known"),
    })
}

/// Whether the source declaration for a resolved filter is categorical.
fn categorical_filter(workbook: &Workbook, id: &NodeId) -> bool {
    workbook
        .worksheets
        .iter()
        .flat_map(|w| &w.filters)
        .chain(workbook.datasources.iter().flat_map(|ds| &ds.filters))
        .find(|f| &f.id == id)
        .is_some_and(|f| f.class == FilterClass::Categorical)
}

#[cfg(test)]
mod filter_mode_tests {
    use super::*;

    fn search_for_region(mode: &str, attributes: &str) -> Option<bool> {
        let xml = format!(
            "<workbook version='18.1'>
              <datasources>
                <datasource name='orders'>
                  <column name='[Region]' datatype='string' role='dimension' type='nominal'/>
                </datasource>
              </datasources>
              <worksheets>
                <worksheet name='Sales'>
                  <table><view>
                    <datasources><datasource name='orders'/></datasources>
                    <datasource-dependencies datasource='orders'>
                      <column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal'/>
                    </datasource-dependencies>
                    <filter class='categorical' column='[orders].[none:Region:nk]'>
                      <groupfilter function='member' level='[none:Region:nk]' member='&quot;East&quot;'/>
                    </filter>
                  </view></table>
                </worksheet>
              </worksheets>
              <dashboards>
                <dashboard name='Overview'><zones>
                  <zone id='1' type-v2='filter' name='Sales' param='[orders].[none:Region:nk]'
                    mode='{mode}' w='100000' h='100000' x='0' y='0' {attributes}/>
                </zones></dashboard>
              </dashboards>
            </workbook>"
        );
        let raw = rfm_tableau::read(
            std::io::Cursor::new(xml.as_bytes()),
            "controls.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let layout = rfm_layout::plan(&workbook, &model, &rfm_layout::Options::default()).plan;
        let visual = rfm_visual::plan(&workbook, &model, None);
        let input = build(&Inputs {
            workbook: &workbook,
            model: &model,
            layout: &layout,
            visual: &visual,
            capture: None,
            evidence: None,
            assets: &BTreeMap::new(),
            data: None,
            maps: false,
        });
        let control = input.dashboards[0]
            .zones
            .iter()
            .find(|zone| matches!(zone.content, ZoneRender::FilterControl { .. }))
            .expect("categorical filter control");
        serde_json::to_value(&control.content).unwrap()["search"].as_bool()
    }

    #[test]
    fn a_categorical_list_offers_search() {
        assert_eq!(search_for_region("checklist", ""), Some(true));
    }

    #[test]
    fn show_search_false_offers_none() {
        assert_eq!(
            search_for_region("checklist", "show-search='false'"),
            Some(false)
        );
    }

    #[test]
    fn a_hidden_title_offers_no_search() {
        assert_eq!(
            search_for_region("checklist", "show-title='false'"),
            Some(false)
        );
    }

    #[test]
    fn a_drop_down_offers_no_search() {
        assert_eq!(search_for_region("checkdropdown", ""), Some(false));
    }

    #[test]
    fn a_range_of_members_with_no_mode_is_a_check_list() {
        let shown = FilterShown::Range {
            min: Some("A".into()),
            max: Some("D".into()),
        };
        assert_eq!(
            filter_mode(None, &shown, true),
            Ok((ControlMode::List, true))
        );
    }

    #[test]
    fn a_quantitative_range_with_no_mode_is_a_slider() {
        let shown = FilterShown::Range {
            min: Some("1".into()),
            max: Some("12".into()),
        };
        assert_eq!(
            filter_mode(None, &shown, false),
            Ok((ControlMode::Slider, false))
        );
    }

    #[test]
    fn a_checkdropdown_range_of_members_is_a_multiple_drop_down() {
        let shown = FilterShown::Range {
            min: Some("A".into()),
            max: Some("D".into()),
        };
        assert_eq!(
            filter_mode(Some("checkdropdown"), &shown, true),
            Ok((ControlMode::Dropdown, true))
        );
    }
}

/// A member or bound as Tableau displays it, from how the workbook writes it: strings without their
/// quotes, dates without their `#`, `%null%` as `Null`.
fn member_text(written: &str) -> String {
    let unwrapped = ['"', '#']
        .iter()
        .find_map(|q| written.strip_prefix(*q).and_then(|w| w.strip_suffix(*q)))
        .unwrap_or(written);
    if unwrapped == "%null%" {
        return "Null".to_owned();
    }
    unwrapped.replace("\"\"", "\"")
}

fn object_label(kind: &ZoneKind) -> String {
    match kind {
        ZoneKind::WebPage => "Web page".to_owned(),
        ZoneKind::HighlightControl => "Highlight control".to_owned(),
        ZoneKind::NavigationButton => "Navigation button".to_owned(),
        ZoneKind::ShowHideButton => "Show/hide button".to_owned(),
        ZoneKind::DownloadButton => "Download button".to_owned(),
        ZoneKind::Button => "Button".to_owned(),
        ZoneKind::Extension => "Extension".to_owned(),
        ZoneKind::StoryNavigator => "Story navigator".to_owned(),
        ZoneKind::Unknown(kind) if kind == "currpage" => "Page player".to_owned(),
        ZoneKind::Unknown(kind) => format!("Object `{kind}`"),
        _ => "Object".to_owned(),
    }
}

/// Text in one run.
fn plain(text: &str, bold: bool) -> FormattedText {
    FormattedText {
        runs: vec![TextRun {
            text: text.to_owned(),
            bold: bold.then_some(true),
            ..TextRun::default()
        }],
        references: Vec::new(),
    }
}

/// A visual plan's text template as plain text, with placeholders and fields written as Tableau
/// writes them (`<Sheet Name>`, a parameter as `<[Parameters].[P]>`); the flag says whether it
/// holds a field other than a parameter.
/// A title template as formatted text: a field `reference` knows is written as Tableau writes a
/// field in text (`<[ds].[name]>`), any other by its name; the second value says whether there was
/// any other.
fn template_text(
    parts: &[TemplatePart],
    reference: &dyn Fn(&FieldUse) -> Option<FieldRef>,
) -> (FormattedText, bool) {
    let mut text = String::new();
    let mut fields = false;
    for part in parts {
        match part {
            TemplatePart::Text { text: t, .. } => text.push_str(t),
            TemplatePart::Placeholder { name, .. } => {
                text.push('<');
                text.push_str(name);
                text.push('>');
            }
            TemplatePart::Field { field, .. } => {
                if let Some(reference) = reference(field) {
                    text.push('<');
                    text.push_str(&reference.to_xml());
                    text.push('>');
                    continue;
                }
                fields = true;
                let name = field.instance.segments().last().map(|s| s.into_owned());
                text.push('<');
                text.push_str(name.as_deref().unwrap_or("field"));
                text.push('>');
            }
        }
    }
    (plain(&text, false), fields)
}

/// A literal as text, unformatted: what text shows of a parameter's saved value until the app
/// formats it.
fn literal_text(value: &Literal) -> String {
    match value {
        Literal::Null => String::new(),
        Literal::Boolean { value } => (if *value { "True" } else { "False" }).to_owned(),
        Literal::Integer { value } => value.to_string(),
        Literal::Real { value }
        | Literal::String { value }
        | Literal::Date { value }
        | Literal::DateTime { value } => value.clone(),
    }
}

/// A parameter's saved value (a Tableau literal) as Tableau shows it, for a string (`"East"`) or
/// an integer (`10`).
fn constant_text(value: &str) -> Option<String> {
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        return Some(inner.replace("\"\"", "\""));
    }
    let digits = value.strip_prefix('-').unwrap_or(value);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| value.to_owned())
}

fn dynamic_text(node: &NodeId, what: &str, name: &str) -> Diagnostic {
    Diagnostic::warning(
        codes::DYNAMIC_TEXT,
        format!(
            "{what} `{name}` shows values the app does not have: a field is left out, anything else is drawn as written"
        ),
    )
    .with_support(SupportLevel::Approximate)
    .with_node(node.clone())
}

/// Where a page's tab is in the workbook's tab order (its window's position); a page without a
/// window last.
fn tab_order(workbook: &Workbook, page: &DashboardPlan) -> usize {
    workbook
        .windows
        .iter()
        .position(|window| {
            window.sheet.0 == page.name
                && (window.class == Some(WindowClass::Dashboard)) == page.page.is_dashboard()
        })
        .unwrap_or(usize::MAX)
}

/// Whether a sheet's rows scroll as Tableau scrolls a table: its rows shelf is discrete with no
/// axis, and every dashboard showing it, and its own tab, size it standard (no zoom, also when the
/// dashboard lists no viewpoint for it) or to its width.
fn scrolls_rows(workbook: &Workbook, sheet: &str, chart: &ChartSpec) -> bool {
    let own_tab = workbook
        .windows
        .iter()
        .filter(|window| !window.hidden && window.class != Some(WindowClass::Dashboard))
        .filter(|window| window.sheet.0 == sheet)
        .map(|window| window.zoom.as_ref());
    !chart.rows.is_empty()
        && chart
            .rows
            .iter()
            .all(|item| matches!(item, ShelfItem::Discrete { .. }))
        && workbook
            .windows
            .iter()
            .flat_map(|window| &window.viewpoints)
            .filter(|viewpoint| viewpoint.sheet.0 == sheet)
            .map(|viewpoint| viewpoint.zoom.as_ref())
            .chain(own_tab)
            .all(|zoom| matches!(zoom, None | Some(ViewZoom::FitWidth)))
}

fn row_height(worksheet: &Worksheet) -> Result<Option<u32>, String> {
    let innermost = worksheet
        .rows
        .expr
        .as_ref()
        .and_then(|expr| expr.fields().last().map(|field| field.to_xml()));
    let cells = || {
        worksheet
            .style
            .iter()
            .filter(|rule| rule.element == "cell")
            .flat_map(|rule| &rule.formats)
            .rev()
            .filter_map(|format| format.value.as_ref().map(|value| (format, value)))
    };
    let height = innermost
        .as_deref()
        .and_then(|field| {
            cells().find_map(|(f, value)| {
                (f.attr == "height" && f.field.as_deref() == Some(field)).then_some(value)
            })
        })
        .or_else(|| {
            cells()
                .find_map(|(f, value)| (f.attr == "cell-h" && f.field.is_none()).then_some(value))
        });
    height
        .map(|value| {
            value
                .parse::<u32>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| value.clone())
        })
        .transpose()
}

/// Whether a chart's columns are what Tableau's Standard fit gives a fixed width per column: one
/// discrete field, over rows that are continuous only (an axis, no headers). Measure Names is left
/// out: its columns are not measured.
fn standard_columns(chart: &ChartSpec) -> bool {
    chart.map.is_none()
        && chart.measure_values.is_none()
        && matches!(chart.columns.as_slice(), [ShelfItem::Discrete { .. }])
        && !chart.rows.is_empty()
        && chart
            .rows
            .iter()
            .all(|item| !matches!(item, ShelfItem::Discrete { .. }))
}

/// Whether a page places a worksheet with Tableau's Standard fit (no fit chosen, or the height
/// only, which leaves the columns' width standard): a worksheet's own tab by its window's zoom, a
/// dashboard by its viewpoint of the sheet. A dashboard with no viewpoint of the sheet is not
/// counted: the workbook does not say.
fn standard_fit(workbook: &Workbook, page: &DashboardPlan, sheet: &str) -> bool {
    if page.page.is_dashboard() {
        workbook
            .windows
            .iter()
            .filter(|window| window.class == Some(WindowClass::Dashboard))
            .filter(|window| window.sheet.0 == page.name)
            .flat_map(|window| &window.viewpoints)
            .find(|viewpoint| viewpoint.sheet.0 == sheet)
            .is_some_and(|viewpoint| matches!(viewpoint.zoom, None | Some(ViewZoom::FitHeight)))
    } else {
        workbook
            .windows
            .iter()
            .filter(|window| window.class != Some(WindowClass::Dashboard))
            .find(|window| window.sheet.0 == sheet)
            .is_some_and(|window| matches!(window.zoom, None | Some(ViewZoom::FitHeight)))
    }
}

/// The label Tableau writes on a grand total when its style does not name one.
const GRAND_TOTAL: &str = "Grand Total";

/// Whether a chart draws the grand totals the data plan queries: a table of headers, every shelf
/// discrete (an axis draws no total), not a map and not over several grains.
fn draws_totals(chart: &ChartSpec) -> bool {
    chart.map.is_none()
        && chart.grain.is_none()
        && chart
            .rows
            .iter()
            .chain(&chart.columns)
            .all(|item| matches!(item, ShelfItem::Discrete { .. }))
}

/// The label a worksheet's style gives the grand total across a field (a header rule's
/// `total-label` of data class `total` on the field), when it gives one.
fn total_label(workbook: &Workbook, sheet: &str, across: &QueryField) -> Option<String> {
    workbook
        .worksheets
        .iter()
        .find(|w| w.name == sheet)?
        .style
        .iter()
        .filter(|rule| rule.element == "header")
        .flat_map(|rule| &rule.formats)
        .find(|f| {
            f.attr == "total-label"
                && f.data_class.as_deref() == Some("total")
                && f.field.as_deref() == Some(across.tableau_id.as_str())
        })
        .and_then(|f| f.value.clone())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rfm_ir::workbook::Worksheet;

    use super::{constant_text, row_height};

    fn worksheet(rows: &str, style: &str) -> Worksheet {
        let xml = format!(
            "<workbook><worksheets><worksheet name='Table'><table><view/><style>{style}</style>\
             <rows>{rows}</rows></table></worksheet></worksheets></workbook>"
        );
        let raw = rfm_tableau::read(
            Cursor::new(xml.into_bytes()),
            "table.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        rfm_tableau::extract(&raw)
            .unwrap()
            .workbook
            .worksheets
            .remove(0)
    }

    #[test]
    fn row_height_is_the_innermost_rows_fields_cell_height() {
        let sheet = worksheet(
            "[ds].[Outer] / [ds].[Inner]",
            "<style-rule element='cell'>\
             <format attr='height' field='[ds].[Inner]' value='26'/>\
             <format attr='height' field='[ds].[Outer]' value='89'/>\
             <format attr='cell-h' value='40'/>\
             </style-rule>",
        );
        assert_eq!(row_height(&sheet), Ok(Some(26)));
    }

    #[test]
    fn row_height_falls_back_to_cell_h() {
        let sheet = worksheet(
            "[ds].[Outer] / [ds].[Inner]",
            "<style-rule element='cell'>\
             <format attr='height' field='[ds].[Outer]' value='89'/>\
             <format attr='cell-h' value='45'/>\
             </style-rule>\
             <style-rule element='cell'>\
             <format attr='cell-h' value='20'/>\
             <format attr='cell-h' field='[ds].[Inner]' value='80'/>\
             </style-rule>",
        );
        assert_eq!(row_height(&sheet), Ok(Some(20)));
    }

    #[test]
    fn row_height_is_absent_without_a_setting() {
        let sheet = worksheet(
            "[ds].[Field]",
            "<style-rule element='header'><format attr='height' field='[ds].[Field]' value='60'/></style-rule>\
             <style-rule element='cell'><format attr='height' field='[ds].[Field]'/></style-rule>",
        );
        assert_eq!(row_height(&sheet), Ok(None));
    }

    #[test]
    fn row_height_of_a_hidden_innermost_field_counts() {
        let sheet = worksheet(
            "[ds].[Outer] / [ds].[Hidden]",
            "<style-rule element='label'><format attr='display' field='[ds].[Hidden]' value='false'/></style-rule>\
             <style-rule element='cell'><format attr='height' field='[ds].[Hidden]' value='32'/></style-rule>\
             <style-rule element='cell'><format attr='height' field='[ds].[Hidden]' value='29'/></style-rule>",
        );
        assert_eq!(row_height(&sheet), Ok(Some(29)));
    }

    #[test]
    fn row_height_that_is_not_a_whole_number_is_an_error() {
        let sheet = worksheet(
            "[ds].[Field]",
            "<style-rule element='cell'>\
             <format attr='height' field='[ds].[Field]' value='20.5'/>\
             <format attr='cell-h' value='40'/>\
             </style-rule>",
        );
        assert_eq!(row_height(&sheet), Err("20.5".to_owned()));
    }

    #[test]
    fn a_parameter_saved_value_is_shown_as_written_for_a_string_or_an_integer() {
        assert_eq!(constant_text("\"East\"").as_deref(), Some("East"));
        assert_eq!(constant_text("\"a \"\"b\"\"\"").as_deref(), Some("a \"b\""));
        assert_eq!(constant_text("-12").as_deref(), Some("-12"));
        for unformatted in ["1.", "0.25", "#2024-01-01#", "true", ""] {
            assert_eq!(constant_text(unformatted), None, "{unformatted}");
        }
    }
}
