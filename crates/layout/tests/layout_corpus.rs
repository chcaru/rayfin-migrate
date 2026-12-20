//! Layout plans of the sample corpus. Asserts counts, tolerances and invariants only: nothing
//! derived from a corpus workbook is written to any committed file; details go to stderr.
//!
//! Without captures, every sample is checked for structural invariants. With captures (see
//! `cargo xtask corpus capture`), each plan is also compared with the rectangles Tableau drew.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::NodeId;
use rfm_ir::layout::{DashboardPlan, GeometrySource, LayoutPlan, PageKind, ZoneKind, ZonePlan};
use rfm_ir::oracle::OracleCapture;
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::dashboard::Zone;
use rfm_ir::workbook::{LayoutDirection, Workbook};
use rfm_layout::compare::{Comparison, compare, members, rendered_sizes};
use rfm_layout::{Options, Planning, plan};
use rfm_tableau::{ExtractOptions, extract_with, open};

/// Stack size for resolving: formulas nest deeply in some workbooks.
const STACK_BYTES: usize = 16 << 20;

fn load(path: &Path) -> (Workbook, SemanticModel) {
    let raw = open(path).unwrap();
    let workbook = extract_with(&raw, &ExtractOptions::default())
        .unwrap()
        .workbook;
    let model = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, || rfm_resolve::resolve(&workbook).model)
            .unwrap()
            .join()
            .unwrap()
    });
    (workbook, model)
}

/// Failures of the invariants, collected so that one run reports all of them.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn check(&mut self, ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(what());
        }
    }
}

fn is_container(kind: &ZoneKind) -> bool {
    matches!(
        kind,
        ZoneKind::TiledContainer | ZoneKind::HorizontalContainer | ZoneKind::VerticalContainer
    )
}

/// Every zone of a workbook's dashboards, by id.
fn source_zones(workbook: &Workbook) -> BTreeMap<NodeId, &Zone> {
    fn visit<'a>(zones: &'a [Zone], out: &mut BTreeMap<NodeId, &'a Zone>) {
        for zone in zones {
            out.insert(zone.id.clone(), zone);
            visit(&zone.children, out);
        }
    }
    let mut out = BTreeMap::new();
    for dashboard in &workbook.dashboards {
        visit(&dashboard.zones, &mut out);
    }
    out
}

/// Whether a flow container's children, as stored, fill it along its direction. Tableau leaves
/// the end of a container empty when its children do not fill it (all of them fixed-size, or
/// sized to their content).
fn fills(container: &Zone) -> bool {
    let vertical = container.direction == Some(LayoutDirection::Vertical);
    let extent = |zone: &Zone| if vertical { zone.h } else { zone.w };
    let children: Option<i64> = container.children.iter().map(extent).sum();
    children.is_some() && children == extent(container)
}

/// Structural invariants of one dashboard plan.
fn check_dashboard(
    id: &str,
    dashboard: &DashboardPlan,
    source: &BTreeMap<NodeId, &Zone>,
    failures: &mut Failures,
) {
    let at = |index: usize| {
        format!(
            "{id}: dashboard {} zone #{index}",
            dashboard.id.as_str().len()
        )
    };
    let bounds = rfm_ir::layout::Rect {
        x: 0,
        y: 0,
        width: dashboard.size.width,
        height: dashboard.size.height,
    };
    let mut ids = BTreeSet::new();
    let by_id: BTreeMap<_, _> = dashboard
        .zones
        .iter()
        .map(|zone| (&zone.id, zone))
        .collect();
    for (index, zone) in dashboard.zones.iter().enumerate() {
        failures.check(ids.insert(&zone.id), || {
            format!("{}: duplicate id", at(index))
        });
        failures.check(usize::try_from(zone.z).unwrap() == index, || {
            format!("{}: z is not the drawing index", at(index))
        });
        failures.check(bounds.contains(&zone.outer), || {
            format!("{}: outside the dashboard {:?}", at(index), zone.outer)
        });
        failures.check(zone.outer.width >= 0 && zone.outer.height >= 0, || {
            format!("{}: negative size", at(index))
        });
        failures.check(zone.outer.contains(&zone.inner), || {
            format!("{}: inner rectangle outside the outer one", at(index))
        });
        if let Some(parent) = &zone.parent {
            let parent = by_id[parent];
            failures.check(parent.z < zone.z, || {
                format!("{}: drawn before its container", at(index))
            });
            failures.check(parent.inner.contains(&zone.outer), || {
                format!(
                    "{}: outside its container {:?} vs {:?}",
                    at(index),
                    zone.outer,
                    parent.inner
                )
            });
        }
    }
    // Tiled siblings in a container do not overlap and exactly fill a flow container.
    for container in dashboard
        .zones
        .iter()
        .filter(|zone| is_container(&zone.kind))
    {
        let children: Vec<&ZonePlan> = dashboard
            .zones
            .iter()
            .filter(|zone| zone.parent.as_ref() == Some(&container.id))
            .collect();
        if children.is_empty() {
            continue;
        }
        for (i, a) in children.iter().enumerate() {
            for b in &children[i + 1..] {
                let overlap = a.outer.x < b.outer.right()
                    && b.outer.x < a.outer.right()
                    && a.outer.y < b.outer.bottom()
                    && b.outer.y < a.outer.bottom();
                failures.check(!overlap, || {
                    format!("{id}: siblings overlap: {:?} {:?}", a.outer, b.outer)
                });
            }
        }
        // A worksheet tab's columns of cards are not in the workbook, and are not filled.
        if container.kind == ZoneKind::TiledContainer
            || !source.get(&container.id).is_some_and(|zone| fills(zone))
        {
            continue;
        }
        let area: i64 = children
            .iter()
            .map(|zone| zone.outer.width * zone.outer.height)
            .sum();
        failures.check(
            area == container.inner.width * container.inner.height,
            || {
                format!(
                    "{id}: children of a {:?} cover {area} of {} square pixels",
                    container.kind,
                    container.inner.width * container.inner.height
                )
            },
        );
    }
}

fn check_plan(
    id: &str,
    workbook: &Workbook,
    model: &SemanticModel,
    planning: &Planning,
    options: &Options,
    failures: &mut Failures,
) {
    let plan = &planning.plan;
    let source = source_zones(workbook);
    let dashboards = plan
        .dashboards
        .iter()
        .filter(|page| page.page == PageKind::Dashboard)
        .count();
    failures.check(dashboards == workbook.dashboards.len(), || {
        format!("{id}: not every dashboard is planned")
    });
    for dashboard in &plan.dashboards {
        check_dashboard(id, dashboard, &source, failures);
        for zone in &dashboard.zones {
            if zone.kind == ZoneKind::Worksheet {
                let visible = match &zone.content {
                    Some(rfm_ir::layout::ZoneContent::Worksheet { worksheet }) => model
                        .worksheet(worksheet)
                        .is_some_and(|ws| ws.visibility.visible),
                    _ => false,
                };
                failures.check(visible, || {
                    format!("{id}: a worksheet zone does not resolve to a visible worksheet")
                });
            }
        }
    }
    let json = serde_json::to_string(plan).unwrap();
    let back: LayoutPlan = serde_json::from_str(&json).unwrap();
    failures.check(&back == plan, || {
        format!("{id}: the plan does not round-trip")
    });
    let again = plan_with(workbook, model, options);
    failures.check(
        serde_json::to_string(&again).unwrap() == serde_json::to_string(planning).unwrap(),
        || format!("{id}: planning is not deterministic"),
    );
}

fn plan_with(workbook: &Workbook, model: &SemanticModel, options: &Options) -> Planning {
    plan(workbook, model, options)
}

fn print_comparison(id: &str, comparison: &Comparison) {
    let totals = &comparison.totals;
    eprintln!(
        "{id}: planned {} objects {} matched {} =0px {} =1px {} =2px {} >2px {} \
         visibility-mismatches {} plan-only {:?} capture-only {:?} worse-by-kind {:?} \
         not-captured {}",
        totals.planned,
        totals.objects,
        totals.matched,
        totals.within_0px,
        totals.within_1px,
        totals.within_2px,
        totals.worse,
        totals.visibility_mismatches,
        totals.plan_only,
        totals.capture_only,
        totals.worse_by_kind,
        comparison.not_captured.len(),
    );
    for dashboard in &comparison.dashboards {
        eprintln!(
            "  {id} dashboard ({}x{}{}): edges {:?}",
            dashboard.planned_size.width,
            dashboard.planned_size.height,
            if dashboard.via_story {
                ", via story"
            } else {
                ""
            },
            dashboard.edge_differences
        );
        for residual in &dashboard.residuals {
            eprintln!(
                "    {:?} {:?} planned {:?} captured {:?}",
                residual.kind, residual.geometry, residual.planned, residual.captured
            );
        }
    }
}

#[test]
fn corpus_plans_hold_their_invariants_and_match_tableau() {
    let mut failures = Failures::default();
    for (id, path) in rfm_testkit::corpus::all() {
        let (workbook, model) = load(&path);
        let planning = plan_with(&workbook, &model, &Options::default());
        check_plan(
            &id,
            &workbook,
            &model,
            &planning,
            &Options::default(),
            &mut failures,
        );
        let codes: BTreeMap<String, usize> =
            planning
                .diagnostics
                .iter()
                .fold(BTreeMap::new(), |mut codes, diagnostic| {
                    *codes
                        .entry(diagnostic.code.as_str().to_owned())
                        .or_default() += 1;
                    codes
                });
        eprintln!(
            "{id}: dashboards {} zones {} diagnostics {codes:?}",
            planning.plan.dashboards.len(),
            planning
                .plan
                .dashboards
                .iter()
                .map(|dashboard| dashboard.zones.len())
                .sum::<usize>()
        );
        let Some(capture_path) = rfm_testkit::corpus::capture(&id) else {
            continue;
        };
        let capture: OracleCapture =
            serde_json::from_str(&std::fs::read_to_string(capture_path).unwrap()).unwrap();
        // Dashboards that are not fixed-size are compared at the size Tableau drew them.
        let options = Options {
            targets: rendered_sizes(&planning.plan, &capture),
            members: members(&capture),
            ..Options::default()
        };
        let planning = plan_with(&workbook, &model, &options);
        check_plan(&id, &workbook, &model, &planning, &options, &mut failures);
        let comparison = compare(&planning.plan, &capture);
        print_comparison(&id, &comparison);
        let totals = &comparison.totals;
        failures.check(totals.worse == 0, || {
            format!("{id}: {} zones more than 2 px off", totals.worse)
        });
        failures.check(totals.capture_only.is_empty(), || {
            format!(
                "{id}: objects missing from the plan: {:?}",
                totals.capture_only
            )
        });
        // Tableau does not report every layout container (a container nested alone in another
        // with the same rectangle can be left out); every zone it does not report must be one.
        failures.check(
            totals
                .plan_only
                .keys()
                .all(|kind| kind.ends_with("Container")),
            || {
                format!(
                    "{id}: zones missing from the capture: {:?}",
                    totals.plan_only
                )
            },
        );
        failures.check(comparison.not_captured.is_empty(), || {
            format!("{id}: dashboards missing from the capture")
        });
        failures.check(totals.visibility_mismatches == 0, || {
            format!(
                "{id}: {} visibility mismatches",
                totals.visibility_mismatches
            )
        });
        let stored_off = comparison
            .dashboards
            .iter()
            .flat_map(|dashboard| &dashboard.residuals)
            .filter(|residual| residual.geometry == GeometrySource::Stored)
            .count();
        failures.check(stored_off == 0, || {
            format!("{id}: {stored_off} zones from stored coordinates more than 2 px off")
        });
    }
    assert!(failures.0.is_empty(), "{}", failures.0.join("\n"));
}
