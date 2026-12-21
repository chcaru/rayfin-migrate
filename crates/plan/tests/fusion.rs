#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Fusion of a dashboard's worksheets into fewer queries, on synthetic workbooks.
//!
//! `fixtures/view_fusion.twb` has one dashboard: two worksheets at one grouping with sums (one
//! grain, F2), a count at the same grouping (its own grain, F2), a sum at another grouping, the
//! same sum under a filter the others do not have (F3), a folded constant whose guard would
//! remove a row of the count (F5), two percents of total (one definition), two identical
//! running sums, which cannot be merged but share one query (F4), and four identical sums under
//! a measure filter, two saved (shared, F4) and two each changed by its own control (not). A
//! second dashboard has two worksheets under one shared control and a FIXED value computed after
//! a context filter (F3 over a filter input).
//!
//! `fixtures/view_fusion_guards.twb` has two sums and two reads of the same FIXED text extreme
//! at one grouping (F6).
//!
//! Each rule is asserted by name, each deliberate violation by what it changes, and the fused
//! queries are snapshot-tested.

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    DataPlan, FusedMember, FusedQuery, FusedStatus, FusedVariant, GuardKind, LodRealization,
    ResultSource, RuntimeGuard, WorksheetPlan,
};
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::Workbook;
use rfm_plan::{Deviation, NameMap, PlanOptions, dax, plan, unfuse};
use rfm_tableau::{Limits, extract, read};

#[derive(Clone, Copy)]
struct Fixture {
    name: &'static str,
    xml: &'static str,
}

const FUSION: Fixture = Fixture {
    name: "Fusion.twb",
    xml: include_str!("fixtures/view_fusion.twb"),
};
const FUSION_GUARDS: Fixture = Fixture {
    name: "Fusion Guards.twb",
    xml: include_str!("fixtures/view_fusion_guards.twb"),
};

impl Fixture {
    fn workbook(self) -> Workbook {
        let xml = self.xml.replace("\r\n", "\n");
        let raw = read(Cursor::new(xml.as_bytes()), self.name, &Limits::default()).unwrap();
        extract(&raw).unwrap().workbook
    }

    fn plan(self, deviation: Option<Deviation>) -> DataPlan {
        let workbook = self.workbook();
        let model = rfm_resolve::resolve(&workbook).model;
        plan(
            &model,
            &NameMap::synthetic(&workbook),
            &PlanOptions {
                deviation,
                ..PlanOptions::default()
            },
        )
        .plan
    }
}

fn model() -> &'static SemanticModel {
    static MODEL: OnceLock<SemanticModel> = OnceLock::new();
    MODEL.get_or_init(|| rfm_resolve::resolve(&FUSION.workbook()).model)
}

fn fusion() -> &'static DataPlan {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    PLAN.get_or_init(|| FUSION.plan(None))
}

fn fusion_guards() -> &'static DataPlan {
    static PLAN: OnceLock<DataPlan> = OnceLock::new();
    PLAN.get_or_init(|| FUSION_GUARDS.plan(None))
}

fn worksheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn id(name: &str) -> NodeId {
    worksheet(fusion(), name).worksheet.clone()
}

/// The fused query `name` is a member of, and its membership.
fn member<'p>(plan: &'p DataPlan, name: &str) -> Option<(&'p FusedQuery, &'p FusedMember)> {
    let ws = &worksheet(plan, name).worksheet;
    plan.fused.iter().find_map(|f| {
        f.members
            .iter()
            .find(|m| &m.worksheet == ws)
            .map(|m| (f, m))
    })
}

fn fused_column<'p>(m: &'p FusedMember, column: &str) -> &'p str {
    &m.columns
        .iter()
        .find(|c| c.member == column)
        .unwrap_or_else(|| panic!("no column {column}"))
        .fused
}

#[test]
fn f2_sums_at_one_grouping_share_a_grain() {
    let (q, amount) = member(fusion(), "Amount By Area").unwrap();
    let (q2, units) = member(fusion(), "Units By Area").unwrap();
    assert_eq!(q.name, q2.name);
    assert!(amount.grain.is_some());
    assert_eq!(amount.grain, units.grain);
}

#[test]
fn f2_a_count_has_its_own_grain_at_the_same_grouping() {
    let (q, amount) = member(fusion(), "Amount By Area").unwrap();
    let (_, count) = member(fusion(), "Orders By Area").unwrap();
    assert_ne!(amount.grain, count.grain);
    let grain = |m: &FusedMember| &q.query.grains[m.grain.unwrap() - 1];
    assert_eq!(grain(amount).group_by, grain(count).group_by);
}

#[test]
fn equal_measures_and_level_of_detail_values_are_defined_once() {
    let (q, by_area) = member(fusion(), "Amount By Area").unwrap();
    let (_, by_channel) = member(fusion(), "Amount By Channel").unwrap();
    assert_ne!(by_area.grain, by_channel.grain);
    assert_eq!(
        fused_column(by_area, "SUM(Amount)"),
        fused_column(by_channel, "SUM(Amount)")
    );
    let (_, a) = member(fusion(), "Share A").unwrap();
    let (_, b) = member(fusion(), "Share B").unwrap();
    let share = "% of Total SUM(Amount)";
    assert_eq!(fused_column(a, share), fused_column(b, share));
    assert_eq!(a.grain, b.grain);
    assert_eq!(q.query.lods.len(), 1);
}

#[test]
fn f3_a_worksheet_under_other_filters_is_not_fused() {
    assert!(member(fusion(), "North Amount By Area").is_none());
}

#[test]
fn f3_a_shared_control_fuses_and_a_fixed_value_removes_the_fused_querys_filter() {
    // Both worksheets read the control `control:21`; their FIXED value under a context filter
    // removes the control's column only where it filters, through the fused query's filter.
    let (q, _) = member(fusion(), "Fixed Control A").unwrap();
    let (q2, _) = member(fusion(), "Fixed Control B").unwrap();
    assert_eq!(q.name, q2.name);
    assert_eq!(q.query.lods.len(), 1);
    let LodRealization::Query {
        remove_where_filtered,
        ..
    } = &q.query.lods[0].realization
    else {
        panic!("a FIXED value under a context filter is computed in the query");
    };
    assert_eq!(remove_where_filtered.len(), 1);
    assert!(
        q.query
            .filters
            .iter()
            .any(|f| f.filter == remove_where_filtered[0])
    );
    assert_eq!(q.module.as_ref().unwrap().status, FusedStatus::Always);
}

#[test]
fn f5_a_guard_that_would_remove_a_neighbours_row_keeps_them_apart() {
    // The folded constant's query keeps only groups with rows; the count's query does not.
    assert!(member(fusion(), "Orders By Area").is_some());
    assert!(member(fusion(), "Zero By Area").is_none());
}

#[test]
fn f4_identical_queries_share_one_query() {
    let (q, a) = member(fusion(), "Running A").unwrap();
    let (q2, b) = member(fusion(), "Running B").unwrap();
    assert_eq!(q.name, q2.name);
    assert_eq!(q.members.len(), 2);
    let own = fusion()
        .worksheets
        .iter()
        .find(|w| w.name == "Running A")
        .and_then(|w| w.query.as_ref())
        .unwrap();
    assert_eq!(&q.query, own);
    assert_eq!((a.grain, b.grain), (None, None));
    assert!(a.columns.iter().all(|c| c.member == c.fused));
}

#[test]
fn f4_copies_share_only_when_a_viewer_changes_their_filters_alike() {
    // Four identical queries under a measure filter: C and D's are saved, A's and B's are each
    // changed by its own control on the dashboard.
    let (c, _) = member(fusion(), "Big Areas C").unwrap();
    let (d, _) = member(fusion(), "Big Areas D").unwrap();
    assert_eq!(c.name, d.name);
    assert_eq!(c.members.len(), 2);
    assert!(member(fusion(), "Big Areas A").is_none());
    assert!(member(fusion(), "Big Areas B").is_none());
}

#[test]
fn a_multi_grain_query_names_its_grain_column() {
    let (q, _) = member(fusion(), "Amount By Area").unwrap();
    assert_eq!(q.query.grains.len(), 4);
    assert!(
        q.query
            .result
            .iter()
            .any(|c| c.name == "@grain" && c.source == ResultSource::Grain)
    );
}

#[test]
fn unfuse_takes_one_worksheet_out_and_leaves_the_query() {
    let mut plan = fusion().clone();
    let before = member(&plan, "Amount By Area").unwrap().0.clone();
    unfuse(model(), &mut plan, &id("Units By Area"));
    assert!(member(&plan, "Units By Area").is_none());
    let after = member(&plan, "Amount By Area").unwrap().0;
    assert_eq!(after.query, before.query);
    assert_eq!(after.members.len(), before.members.len() - 1);
    // The group's module forgets the worksheet in every state too.
    let module = after.module.as_ref().unwrap();
    for v in &module.variants {
        if let FusedVariant::Fused { members, .. } = v {
            assert!(members.iter().all(|m| m.worksheet != id("Units By Area")));
        }
    }
    unfuse(model(), &mut plan, &id("Running A"));
    assert!(member(&plan, "Running B").is_none());
}

#[test]
fn deviation_fusion_ignores_filters_fuses_the_filtered_worksheet() {
    let plan = FUSION.plan(Some(Deviation::FusionIgnoresFilters));
    assert!(member(&plan, "North Amount By Area").is_some());
}

#[test]
fn deviation_fusion_grain_ignored_gives_members_every_row() {
    let plan = FUSION.plan(Some(Deviation::FusionGrainIgnored));
    let (q, _) = member(&plan, "Amount By Area").unwrap();
    assert!(!q.query.grains.is_empty());
    assert!(q.members.iter().all(|m| m.grain.is_none()));
}

fn guard_set(guards: &[RuntimeGuard]) -> BTreeSet<(GuardKind, &str)> {
    guards
        .iter()
        .map(|g| (g.kind, g.subject.as_str()))
        .collect()
}

#[test]
fn f6_a_guard_stops_only_the_members_that_carry_it() {
    let plan = fusion_guards();
    let (a, _) = member(plan, "Plain A").unwrap();
    let (b, _) = member(plan, "Plain B").unwrap();
    assert_eq!(a.name, b.name);
    let guards = dax::runtime_guards(&a.query);
    assert!(
        guards.is_empty(),
        "{} carries {guards:?}:\n{}",
        a.name,
        dax::query(&a.query).unwrap()
    );
    for name in ["Extreme", "Extreme 2"] {
        let ws = &worksheet(plan, name).worksheet;
        assert!(!a.members.iter().any(|m| &m.worksheet == ws));
    }
}

#[test]
fn f6_members_with_one_guard_still_fuse() {
    let plan = fusion_guards();
    let (a, _) = member(plan, "Extreme").unwrap();
    let (b, _) = member(plan, "Extreme 2").unwrap();
    assert_eq!(a.name, b.name);
    let guards = dax::runtime_guards(&a.query);
    assert_eq!(guards.len(), 1);
    assert_eq!(guards[0].kind, GuardKind::TextExtremeUndecided);
    for name in ["Extreme", "Extreme 2"] {
        assert_eq!(guard_set(&guards), guard_set(&worksheet(plan, name).guards));
    }
    insta::assert_snapshot!("f6_fused_dax", fused_queries(plan));
}

#[test]
fn f6_fused_guards_match_each_member() {
    for fixture in [FUSION, FUSION_GUARDS] {
        for deviation in [
            None,
            Some(Deviation::FusionIgnoresFilters),
            Some(Deviation::FusionGrainIgnored),
        ] {
            let plan = fixture.plan(deviation);
            for fused in &plan.fused {
                let guards = dax::runtime_guards(&fused.query);
                let guards = guard_set(&guards);
                for member in &fused.members {
                    let sheet = plan
                        .worksheets
                        .iter()
                        .find(|w| w.worksheet == member.worksheet)
                        .unwrap();
                    assert_eq!(
                        guard_set(&sheet.guards),
                        guards,
                        "{} {deviation:?}: {} / {}",
                        fixture.name,
                        fused.name,
                        sheet.name
                    );
                }
            }
        }
    }
}

fn fused_queries(plan: &DataPlan) -> String {
    let mut queries = String::new();
    for f in &plan.fused {
        queries.push_str(&format!("-- {}\n", f.name));
        queries.push_str(&dax::query(&f.query).unwrap());
        queries.push('\n');
    }
    queries
}

#[test]
fn snapshots() {
    insta::assert_json_snapshot!("view_fusion_fused", &fusion().fused);
    insta::assert_snapshot!("view_fusion_dax", fused_queries(fusion()));
}
