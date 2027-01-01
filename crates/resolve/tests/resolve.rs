//! Resolution of a synthetic workbook (`fixtures/semantics.twb`): classification through
//! dependencies, volatility, cycles and unresolved references, reference forms, column-instance
//! derivations, grain, filter stages, reachability and actions.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::NodeId;
use rfm_ir::calc::LodKind;
use rfm_ir::semantic::{
    ActionType, AggregateFunction, Calc, CalcLevel, CalcStatus, ColumnInstance, DatePart, Field,
    FieldKind, FilterKind, FilterScope, InstanceDerivation, Place, ReferenceForm, SemanticModel,
    Stage, ViewRole, WorksheetSemantics,
};
use rfm_resolve::{Resolution, resolve};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/semantics.twb");
const ORDERS: &str = "federated.orders";
const TARGETS: &str = "federated.targets";

fn resolution() -> &'static Resolution {
    static RESOLUTION: OnceLock<Resolution> = OnceLock::new();
    RESOLUTION.get_or_init(|| {
        let xml = FIXTURE.replace("\r\n", "\n");
        let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
        resolve(&extract(&raw).unwrap().workbook)
    })
}

fn model() -> &'static SemanticModel {
    &resolution().model
}

fn id(text: &str) -> NodeId {
    NodeId::parse(text).unwrap()
}

fn field_id(datasource: &str, name: &str) -> NodeId {
    id(&format!("fld:{datasource}/{name}"))
}

fn field(datasource: &str, name: &str) -> &'static Field {
    model()
        .field(&field_id(datasource, name))
        .unwrap_or_else(|| panic!("no field {datasource}/{name}"))
}

fn calc(name: &str) -> &'static Calc {
    field(ORDERS, name).calc.as_ref().expect("a calculation")
}

fn sheet(name: &str) -> &'static WorksheetSemantics {
    model()
        .worksheet(&id(&format!("ws:{name}")))
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn instance(sheet: &str, name: &str) -> &'static ColumnInstance {
    model()
        .instance(&id(&format!("inst:{sheet}/{ORDERS}/{name}")))
        .unwrap_or_else(|| panic!("no instance {name} on {sheet}"))
}

/// Codes of the diagnostics attached to `node`.
fn codes_on(node: &NodeId) -> Vec<&'static str> {
    resolution()
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.node.as_ref() == Some(node))
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

fn url_source(source: &str) -> Vec<NodeId> {
    let action = format!(
        "<action name='[source-test]'><activation type='on-select' />{source}\
         <link expression='https://example.invalid/' /></action>"
    );
    let xml = FIXTURE.replacen("  <actions>", &format!("  <actions>\n{action}"), 1);
    let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
    resolve(&extract(&raw).unwrap().workbook)
        .model
        .actions
        .into_iter()
        .find(|a| a.id == id("action:source-test"))
        .expect("the URL fixture was read")
        .sources
}

#[test]
fn workbook_action_source_reads_every_nonexcluded_worksheet_once() {
    assert_eq!(
        url_source("<source type='all' />"),
        [
            "ws:Detail",
            "ws:Main",
            "ws:Orphan",
            "ws:Popup",
            "ws:Storied"
        ]
        .map(id),
        "all-source URL without exclusions must include every worksheet"
    );
    assert_eq!(
        url_source(
            "<source type='all'><exclude-sheet name='Main' /><exclude-sheet name='Main' />\
             <exclude-sheet name='Popup' /><exclude-sheet name='Missing' /></source>"
        ),
        ["ws:Detail", "ws:Orphan", "ws:Storied"].map(id),
        "all-source URL must include each nonexcluded worksheet once"
    );
}

#[test]
fn only_an_unnamed_all_action_source_reads_the_workbook() {
    for source in ["", "<source type='sheet' />"] {
        assert!(
            url_source(source).is_empty(),
            "a URL source that is not all must not expand to the workbook: {source:?}"
        );
    }
}

#[test]
fn named_all_action_sources_do_not_fall_back_to_the_workbook() {
    assert!(
        url_source("<source type='all' worksheet='Main'><exclude-sheet name='Main' /></source>")
            .is_empty(),
        "all-source URL with a named worksheet must not expand to the workbook"
    );
    assert!(
        url_source("<source type='all' dashboard='Missing' />").is_empty(),
        "all-source URL with a named dashboard must not expand to the workbook"
    );
    assert_eq!(
        url_source("<source type='all' datasource='federated.targets' />"),
        ["ws:Storied"].map(id),
        "all-source URL with a named data source must keep that data source's worksheets"
    );
    assert!(
        url_source("<source type='unknown' />").is_empty(),
        "a URL whose source type is unknown must not expand to the workbook"
    );
}

#[test]
fn diagnostics_are_exactly_the_planted_defects() {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for diagnostic in resolution().diagnostics.iter() {
        *counts.entry(diagnostic.code.as_str()).or_default() += 1;
    }
    let expected = BTreeMap::from([
        ("RES0003", 1),
        ("RES0101", 1),
        ("RES0102", 1),
        ("RES0202", 1),
    ]);
    assert_eq!(counts, expected);
}

#[test]
fn level_is_classified_through_dependencies() {
    let level = |name| calc(name).level;
    assert_eq!(level("Calc_Row"), Some(CalcLevel::RowLevel));
    assert_eq!(level("Calc_Agg"), Some(CalcLevel::Aggregate));
    // No aggregate in its own text; aggregate because it references an aggregate calc.
    assert_eq!(level("Calc_AggDep"), Some(CalcLevel::Aggregate));
    // An unaggregated level-of-detail expression is a row-level value.
    assert_eq!(level("Calc_Lod"), Some(CalcLevel::RowLevel));
    assert_eq!(level("Calc_AggLod"), Some(CalcLevel::AggregateWithLod));
    assert_eq!(level("Calc_Tc"), Some(CalcLevel::TableCalc));
    // A calc that references a table calc is a table calc.
    assert_eq!(level("Calc_TcDep"), Some(CalcLevel::TableCalc));

    let own = &calc("Calc_Lod").lod;
    assert!(own.own && own.in_closure);
    assert_eq!(own.kinds, [LodKind::Fixed]);
    assert_eq!(own.depth, 1);
    let inherited = &calc("Calc_AggLod").lod;
    assert!(!inherited.own && inherited.in_closure);
    assert_eq!(inherited.kinds, [LodKind::Fixed]);
    assert!(!calc("Calc_Agg").lod.in_closure);

    // Dependencies, direct and transitive.
    let dependencies = &calc("Calc_AggLod").dependencies;
    assert_eq!(dependencies.direct.calcs, [field_id(ORDERS, "Calc_Lod")]);
    assert!(dependencies.direct.fields.is_empty());
    assert_eq!(
        dependencies.transitive.fields,
        [field_id(ORDERS, "Region"), field_id(ORDERS, "Sales")]
    );
}

#[test]
fn calc_stages_follow_the_order_of_operations() {
    let stage = |name| calc(name).stage;
    assert_eq!(stage("Calc_Row"), Some(Stage::Row));
    assert_eq!(stage("Calc_Lod"), Some(Stage::FixedAndTopN));
    assert_eq!(stage("Calc_Include"), Some(Stage::IncludeExclude));
    assert_eq!(stage("Calc_Agg"), Some(Stage::Aggregate));
    assert_eq!(stage("Calc_Tc"), Some(Stage::TableCalc));
    assert_eq!(Stage::FixedAndTopN.number(), Some(3));
    assert_eq!(Stage::IncludeExclude.number(), Some(5));
    assert_eq!(Stage::TableCalc.number(), Some(7));
    // A worksheet lists the stage of every calc it reaches, including through dependencies.
    let main: BTreeMap<_, _> = sheet("Main")
        .calcs
        .iter()
        .map(|entry| (entry.calc.clone(), entry.stage))
        .collect();
    assert_eq!(
        main[&field_id(ORDERS, "Calc_Lod")],
        Some(Stage::FixedAndTopN)
    );
    assert_eq!(
        main[&field_id(ORDERS, "Calc_AggLod")],
        Some(Stage::Aggregate)
    );
}

#[test]
fn volatility_flags_are_transitive() {
    let mode = [field_id("Parameters", "Parameter 2")];
    assert_eq!(calc("Calc_RowParam").volatility.parameters, mode);
    assert_eq!(calc("Calc_RowParamDep").volatility.parameters, mode);
    assert_eq!(calc("Calc_RowParamDep").level, Some(CalcLevel::RowLevel));
    assert!(calc("Calc_Clock").volatility.clock);
    assert!(calc("Calc_ClockDep").volatility.clock);
    assert!(!calc("Calc_ClockDep").volatility.user);
    assert!(calc("Calc_User").volatility.user);
    assert!(calc("Calc_UserDep").volatility.user);
    assert!(calc("Calc_Row").volatility.is_static());
}

#[test]
fn a_cycle_is_a_diagnostic_and_leaves_its_calcs_unresolved() {
    for name in ["Calc_CycleA", "Calc_CycleB"] {
        assert_eq!(calc(name).status, CalcStatus::Unresolved, "{name}");
        assert_eq!(calc(name).level, None, "{name}");
    }
    assert_eq!(codes_on(&field_id(ORDERS, "Calc_CycleA")), ["RES0101"]);
}

#[test]
fn an_unresolved_reference_is_kept_and_never_guessed() {
    let unresolved = calc("Calc_Unresolved");
    assert_eq!(unresolved.status, CalcStatus::Unresolved);
    assert_eq!(unresolved.level, None);
    assert_eq!(unresolved.references.len(), 1);
    assert_eq!(unresolved.references[0].raw, "[No Such Field]");
    assert_eq!(unresolved.references[0].target, None);
    assert_eq!(codes_on(&field_id(ORDERS, "Calc_Unresolved")), ["RES0003"]);
}

#[test]
fn mixed_levels_are_reported_as_tableau_rejects_them() {
    assert_eq!(calc("Calc_Mixed").status, CalcStatus::Invalid);
    assert_eq!(codes_on(&field_id(ORDERS, "Calc_Mixed")), ["RES0102"]);
}

#[test]
fn reference_forms_resolve_to_field_ids() {
    let bare = &calc("Calc_Bare").references[0];
    assert_eq!(bare.form, ReferenceForm::Bare);
    assert_eq!(bare.target, Some(field_id(ORDERS, "Sales")));
    assert_eq!((bare.span.start, bare.span.end), (0, 5));

    let cross = calc("Calc_Cross");
    assert_eq!(cross.references[0].form, ReferenceForm::Qualified);
    assert_eq!(
        cross.references[0].target,
        Some(field_id(TARGETS, "Target"))
    );
    assert_eq!(
        cross.dependencies.direct.fields,
        [field_id(TARGETS, "Target")]
    );

    let parameter = &calc("Calc_RowParam").references[0];
    assert_eq!(parameter.form, ReferenceForm::Parameter);
    assert_eq!(
        parameter.target,
        Some(field_id("Parameters", "Parameter 2"))
    );
    assert_eq!(
        field("Parameters", "Parameter 2").kind,
        FieldKind::Parameter
    );
}

#[test]
fn column_instances_carry_typed_derivations_and_view_roles() {
    let cases = [
        (
            "none:Region:nk",
            InstanceDerivation::None,
            ViewRole::Dimension,
        ),
        (
            "yr:Order Date:ok",
            InstanceDerivation::DatePart {
                part: DatePart::Year,
            },
            ViewRole::Dimension,
        ),
        (
            "tmn:Order Date:ok",
            InstanceDerivation::DateTrunc {
                part: DatePart::Month,
            },
            ViewRole::Dimension,
        ),
        (
            "sum:Sales:qk",
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Sum,
            },
            ViewRole::Measure,
        ),
        (
            "usr:Calc_Agg:qk",
            InstanceDerivation::UserAggregate,
            ViewRole::Measure,
        ),
    ];
    for (name, derivation, role) in cases {
        let found = instance("Main", name);
        assert_eq!(found.derivation, derivation, "{name}");
        assert_eq!(found.role, role, "{name}");
        assert!(found.field.is_some(), "{name}");
        assert!(!found.has_quick_table_calc(), "{name}");
    }
    let quick = instance("Main", "cum:sum:Sales:qk");
    assert!(quick.has_quick_table_calc());
    assert_eq!(quick.role, ViewRole::Measure);
    assert_eq!(quick.field, Some(field_id(ORDERS, "Sales")));

    let unknown = instance("Orphan", "bogus:Sales:qk");
    assert_eq!(
        unknown.derivation,
        InstanceDerivation::Unknown {
            value: "Bogus".to_owned()
        }
    );
    assert_eq!(unknown.field, Some(field_id(ORDERS, "Sales")));

    // The forecast indicator Tableau generates when a view shows a forecast.
    let forecast = instance("Orphan", "none:Forecast Indicator:nk");
    assert_eq!(forecast.forecast.as_deref(), Some("forecast-indicator"));
    assert_eq!(forecast.role, ViewRole::Dimension);
    assert_eq!(
        field(ORDERS, "Forecast Indicator").kind,
        FieldKind::ForecastIndicator
    );
}

#[test]
fn grain_counts_dimensions_on_shelves_and_every_marks_channel() {
    let main = sheet("Main");
    let expected: Vec<NodeId> = [
        "none:Customer:nk",  // color
        "none:Region:nk",    // rows
        "tmn:Order Date:ok", // detail
        "yr:Order Date:ok",  // rows
    ]
    .iter()
    .map(|name| instance("Main", name).id.clone())
    .collect();
    assert!(main.grain.complete);
    assert_eq!(main.grain.dimensions, expected);
    assert_eq!(main.grain.panes.len(), 1);
    assert_eq!(main.grain.panes[0].dimensions, expected);
    // Measures, wherever they are (columns, size, text, tooltip), never define the grain.
    let measures: Vec<NodeId> = [
        "cum:sum:Sales:qk",
        "sum:Calc_Include:qk",
        "sum:Sales:qk",
        "usr:Calc_Agg:qk",
        "usr:Calc_AggLod:qk",
    ]
    .iter()
    .map(|name| instance("Main", name).id.clone())
    .collect();
    assert_eq!(main.measures, measures);
}

#[test]
fn every_filter_gets_its_order_of_operations_stage() {
    let filter = |text: &str| model().filter(&id(text)).expect("filter");
    let extract = filter("filter:federated.orders/extract/1");
    assert!(matches!(extract.scope, FilterScope::Extract { .. }));
    assert_eq!(extract.stage, Some(Stage::DataSourceFilter));
    let source = filter("filter:federated.orders/1");
    assert!(matches!(source.scope, FilterScope::DataSource { .. }));
    assert_eq!(source.stage, Some(Stage::DataSourceFilter));

    let context = filter("filter:Main/1");
    assert!(context.context);
    assert_eq!(context.stage, Some(Stage::ContextFilter));

    let top = filter("filter:Main/2");
    assert!(matches!(top.kind, FilterKind::TopN { .. }));
    assert_eq!(top.stage, Some(Stage::FixedAndTopN));
    assert_eq!(
        top.drivers.parameters,
        [field_id("Parameters", "Parameter 1")]
    );

    let control = filter("filter:Main/3");
    assert_eq!(control.stage, Some(Stage::DimensionFilter));
    assert!(control.drivers.control);

    let measure = filter("filter:Main/4");
    assert!(matches!(measure.kind, FilterKind::Range { .. }));
    assert_eq!(measure.stage, Some(Stage::MeasureFilter));

    assert_eq!(filter("filter:Main/5").stage, Some(Stage::TableCalcFilter));

    let action = filter("filter:Detail/1");
    assert_eq!(action.stage, Some(Stage::DimensionFilter));
    assert_eq!(action.drivers.actions, [id("action:Action1")]);
    assert_eq!(
        field(ORDERS, "Action (Region)").kind,
        FieldKind::ActionFilter
    );

    // A worksheet lists its own filters and those of its data sources.
    let main = &sheet("Main").filters;
    assert!(main.contains(&extract.id) && main.contains(&source.id) && main.contains(&top.id));
}

#[test]
fn visibility_comes_from_dashboards_stories_and_tooltips() {
    let main = &sheet("Main").visibility;
    assert!(main.visible);
    assert_eq!(main.dashboards, [id("db:Board")]);
    let storied = &sheet("Storied").visibility;
    assert!(storied.visible && storied.dashboards.is_empty());
    assert_eq!(storied.stories.len(), 1);
    let popup = &sheet("Popup").visibility;
    assert!(popup.visible && popup.dashboards.is_empty() && popup.stories.is_empty());
    assert_eq!(popup.tooltips, [id("ws:Main")]);
    // Published as a tab of its own as well as on a dashboard.
    let detail = &sheet("Detail").visibility;
    assert!(detail.visible && detail.tab);
    assert_eq!(detail.dashboards, [id("db:Board")]);
    assert!(!main.tab);
    // Its tab is hidden and nothing else shows it.
    assert!(!sheet("Orphan").visibility.visible);
}

#[test]
fn reachability_follows_every_path_from_visible_worksheets() {
    let reached = |name: &str| field(ORDERS, name);
    let main = [id("ws:Main")];

    // Through a text template only (the tooltip).
    let text = reached("Calc_Text");
    assert!(text.reachable);
    assert_eq!(text.reached_by, main);
    let in_tooltip = sheet("Main").usages.iter().any(|usage| {
        matches!(usage.place, Place::Tooltip { pane: 0 })
            && usage.field.field == Some(text.id.clone())
    });
    assert!(in_tooltip);
    // Through an action whose source is a visible worksheet.
    let action = reached("Calc_ActionOnly");
    assert!(action.reachable);
    assert_eq!(action.reached_by, main);
    // Through a calc's dependencies.
    assert!(reached("Calc_Lod").reachable);
    // Through a story, and through a worksheet shown in a tooltip.
    assert!(reached("Calc_StoryOnly").reachable);
    assert_eq!(reached("Calc_StoryOnly").reached_by, [id("ws:Storied")]);
    assert!(reached("Calc_TcDep").reachable);
    assert!(reached("Calc_Tc").reachable);
    // A parameter named in a title and as a top-N count.
    assert!(field("Parameters", "Parameter 1").reachable);
    // Used only on a worksheet nobody sees.
    let hidden = reached("Calc_Hidden");
    assert!(!hidden.reachable);
    assert_eq!(hidden.reached_by, [id("ws:Orphan")]);
    // Used nowhere.
    assert!(!reached("Calc_RowParam").reachable && reached("Calc_RowParam").reached_by.is_empty());
}

#[test]
fn actions_form_an_interaction_graph() {
    let action = |name: &str| {
        model()
            .actions
            .iter()
            .find(|action| action.id == id(name))
            .expect("action")
    };
    let filter = action("action:Action1");
    assert_eq!(filter.action_type, ActionType::Filter);
    assert_eq!(filter.sources, [id("ws:Main")]);
    assert_eq!(filter.targets, [id("ws:Detail")]);
    assert_eq!(filter.filters, [id("filter:Detail/1")]);
    assert!(filter.all_fields);

    let parameter = action("action:Action2");
    assert_eq!(parameter.action_type, ActionType::Parameter);
    assert_eq!(parameter.sources, [id("ws:Main")]);
    assert_eq!(
        parameter.parameter,
        Some(field_id("Parameters", "Parameter 2"))
    );
    let source = parameter.source_field.as_ref().expect("source field");
    assert_eq!(source.field, Some(field_id(ORDERS, "Calc_ActionOnly")));
    // No worksheet computes anything from the parameter it sets.
    assert!(parameter.targets.is_empty());
}

#[test]
fn the_model_round_trips_through_json_and_is_deterministic() {
    let json = serde_json::to_string(&resolution().model).unwrap();
    let back: SemanticModel = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, model());
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
    let again = resolve(&extract(&raw).unwrap().workbook);
    assert_eq!(
        serde_json::to_string(&again).unwrap(),
        serde_json::to_string(resolution()).unwrap()
    );
}
