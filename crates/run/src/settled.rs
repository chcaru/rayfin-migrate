//! Whether a step's result is settled: one a later run with the same inputs may carry forward
//! instead of running the step again.
//!
//! The rule: a result is settled when it passed, or when what keeps it from passing lies in the
//! step's inputs (for example data Tableau did not return), so that running the step again on the
//! same inputs could only give the same answer. A failure is never settled, and neither is a
//! result that something outside the inputs spoiled: the browser not starting, a query that did
//! not answer, a load that did not finish. Those steps run again next time. The one exception is
//! a complete G5 measurement that fails: see [`g5`].

use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, G3Report, G4aReport, G4bReport, G4cReport,
    G5LimitReason, G5Report, G6Report, GateOutcome, LiveDataReport, ModuleConformanceReport,
    TableauTiming,
};
use rfm_validate::gates::g5::says_not_timed;

/// G6 is settled only when it passes: a failing typecheck, lint, test or build runs again.
pub fn g6(report: &G6Report) -> bool {
    report.outcome == GateOutcome::Pass
}

/// Whether a reason an app gate gives is one the inputs explain: not the app failing to render,
/// not its page read before it settled, and not the model failing, throttling or not answering a
/// query.
fn inherent(why: Option<&AppNotEvaluable>) -> bool {
    why.is_none_or(|w| !spoiled(w.reason))
}

/// A reason something outside the step's inputs gives.
const fn spoiled(reason: AppNotEvaluableReason) -> bool {
    matches!(
        reason,
        AppNotEvaluableReason::NoRender
            | AppNotEvaluableReason::NotSettled
            | AppNotEvaluableReason::QueryFailed
            | AppNotEvaluableReason::Throttled
            | AppNotEvaluableReason::Unanswered
    )
}

/// G4a and G4b on one data mode: no failure, and nothing left unevaluated because the app could
/// not be built, served or opened, its page did not settle, or a live query failed.
pub fn g4(a: &G4aReport, b: &G4bReport) -> bool {
    let a_ok = a.outcome != GateOutcome::Fail
        && inherent(a.not_evaluable.as_ref())
        && a.worksheets.iter().all(|w| {
            inherent(w.not_evaluable.as_ref())
                && w.data.iter().all(|d| inherent(d.not_evaluable.as_ref()))
        });
    let b_ok = b.outcome != GateOutcome::Fail
        && inherent(b.not_evaluable.as_ref())
        && b.dashboards.iter().all(|d| {
            inherent(d.not_evaluable.as_ref())
                && d.zones
                    .iter()
                    .all(|z| z.unchecked.iter().all(|u| !spoiled(u.reason)))
        });
    a_ok && b_ok
}

/// G4c on one data mode: no failure, and no zone left unevaluated because the app could not be
/// built, served or opened. Evidence that is absent or unreadable is an input: it settles.
pub fn g4c(c: &G4cReport) -> bool {
    c.outcome != GateOutcome::Fail
        && inherent(c.not_evaluable.as_ref())
        && c.dashboards.iter().all(|d| {
            inherent(d.not_evaluable.as_ref())
                && d.zones
                    .iter()
                    .flat_map(|z| &z.checks)
                    .all(|check| inherent(check.not_evaluable.as_ref()))
        })
}

/// The live gates: G4a and G4b settled, and every query answered and compared without failure.
pub fn live(a: &G4aReport, b: &G4bReport, data: &LiveDataReport) -> bool {
    g4(a, b)
        && data.outcome != GateOutcome::Fail
        && inherent(data.not_evaluable.as_ref())
        && data
            .queries
            .iter()
            .all(|q| q.error.is_none() && inherent(q.not_evaluable.as_ref()))
}

/// A G5 measurement: complete (every load finished, the idle load too, something was measured),
/// whatever its outcome. This is the one exception to "a failure is never settled": a failing G5
/// is a measurement of an app and a platform that have not changed, and measuring them again
/// until a run happens to pass would be selection, not evidence. `--force` measures again. A
/// dashboard that is not timed because it cannot finish drawing is part of a complete
/// measurement: the app's inputs explain it.
pub fn g5(report: &G5Report) -> bool {
    report
        .idle
        .as_ref()
        .is_none_or(|i| i.failure.as_deref().is_none_or(says_not_timed))
        && report
            .limits
            .iter()
            .all(|l| l.reason != G5LimitReason::NoMeasurement || says_not_timed(&l.message))
        && report
            .dashboards
            .iter()
            .all(|d| d.failures.iter().all(|f| says_not_timed(f)))
}

/// G3 in one data mode: no failure, the app rendered, and in live mode every drawn sheet's rows
/// were judged (a sheet whose text the endpoint did not answer is not carried forward).
pub fn g3(report: &G3Report) -> bool {
    report.outcome != GateOutcome::Fail
        && inherent(report.not_evaluable.as_ref())
        && report.scenarios.iter().all(|s| {
            s.sheets
                .iter()
                .all(|sheet| sheet.values != Some(GateOutcome::NotEvaluable))
        })
}

/// The modules gate's conformance half: no failure, and the app rendered.
pub fn modules(report: &ModuleConformanceReport) -> bool {
    report.outcome != GateOutcome::Fail && inherent(report.not_evaluable.as_ref())
}

/// Tableau's series: every load finished.
pub fn tableau(timing: &TableauTiming) -> bool {
    timing.failures.is_empty()
}

/// The deploy: every item it should create exists.
pub fn deploy(outcome: GateOutcome) -> bool {
    outcome == GateOutcome::Pass
}

/// The connector check: every query returned the validation endpoint's rows.
pub fn connector(outcome: Option<GateOutcome>) -> bool {
    outcome == Some(GateOutcome::Pass)
}

/// The fleet's checks: every one passed.
pub fn fleet_checks<'a>(outcomes: impl IntoIterator<Item = &'a GateOutcome>) -> bool {
    let mut any = false;
    for outcome in outcomes {
        any = true;
        if *outcome != GateOutcome::Pass {
            return false;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use rfm_ir::gates::{G5Limit, G5Series, G6Step, G6StepKind, RequestPath};

    use super::*;

    fn g6_report(outcome: GateOutcome) -> G6Report {
        G6Report {
            app: "a".into(),
            outcome,
            steps: vec![G6Step {
                step: G6StepKind::Build,
                outcome,
                exit_code: Some(1),
                errors: Vec::new(),
                warnings: Vec::new(),
                advisories: Vec::new(),
                retried: Vec::new(),
                threw: Vec::new(),
                not_evaluable: None,
            }],
            sheets: Vec::new(),
        }
    }

    #[test]
    fn a_failing_or_unrun_g6_is_not_settled() {
        assert!(g6(&g6_report(GateOutcome::Pass)));
        assert!(!g6(&g6_report(GateOutcome::Fail)));
        assert!(!g6(&g6_report(GateOutcome::NotEvaluable)));
    }

    fn a(outcome: GateOutcome, why: Option<AppNotEvaluableReason>) -> G4aReport {
        G4aReport {
            app: "a".into(),
            outcome,
            not_evaluable: why.map(|reason| AppNotEvaluable {
                reason,
                message: String::new(),
            }),
            worksheets: Vec::new(),
        }
    }

    fn b(outcome: GateOutcome) -> G4bReport {
        G4bReport {
            app: "a".into(),
            outcome,
            not_evaluable: None,
            dashboards: Vec::new(),
        }
    }

    #[test]
    fn g4_settles_on_a_pass_or_an_input_reason_never_on_a_failure_or_no_render() {
        let pass = GateOutcome::Pass;
        let fail = GateOutcome::Fail;
        let ne = GateOutcome::NotEvaluable;
        assert!(g4(&a(pass, None), &b(pass)));
        assert!(g4(
            &a(ne, Some(AppNotEvaluableReason::DataNotCaptured)),
            &b(pass)
        ));
        assert!(!g4(&a(fail, None), &b(pass)));
        assert!(!g4(&a(pass, None), &b(fail)));
        assert!(!g4(&a(ne, Some(AppNotEvaluableReason::NoRender)), &b(pass)));
        assert!(!g4(
            &a(ne, Some(AppNotEvaluableReason::NotSettled)),
            &b(pass)
        ));
        let mut failed = b(ne);
        failed.dashboards.push(rfm_ir::gates::G4bDashboard {
            dashboard: "d".into(),
            outcome: ne,
            not_evaluable: None,
            counts: rfm_ir::gates::G4bCounts::default(),
            threw: None,
            console: Vec::new(),
            zones: vec![rfm_ir::gates::G4bZone {
                zone: "z".into(),
                zone_id: None,
                kind: "sheet".into(),
                worksheet: None,
                expected: None,
                rendered: None,
                issues: Vec::new(),
                unchecked: vec![rfm_ir::gates::G4bUnchecked {
                    check: rfm_ir::gates::G4bIssueKind::QueryFailed,
                    reason: AppNotEvaluableReason::QueryFailed,
                    message: String::new(),
                }],
            }],
        });
        assert!(!g4(&a(pass, None), &failed));
    }

    #[test]
    fn live_does_not_settle_when_a_query_failed_to_run() {
        let data = |error: Option<&str>| LiveDataReport {
            app: "a".into(),
            outcome: GateOutcome::Pass,
            not_evaluable: None,
            queries: vec![rfm_ir::gates::LiveQuery {
                query: "q".into(),
                outcome: GateOutcome::Pass,
                not_evaluable: None,
                error: error.map(str::to_owned),
                rows: 0,
                expected_rows: 0,
                fields: Vec::new(),
            }],
            calls: Vec::new(),
        };
        let pass = GateOutcome::Pass;
        assert!(live(&a(pass, None), &b(pass), &data(None)));
        assert!(!live(&a(pass, None), &b(pass), &data(Some("timed out"))));
        for reason in [
            AppNotEvaluableReason::Throttled,
            AppNotEvaluableReason::Unanswered,
        ] {
            let mut throttled = data(None);
            throttled.queries[0].outcome = GateOutcome::NotEvaluable;
            throttled.queries[0].not_evaluable = Some(AppNotEvaluable {
                reason,
                message: String::new(),
            });
            assert!(!live(&a(pass, None), &b(pass), &throttled), "{reason:?}");
        }
    }

    fn g5_report(outcome: GateOutcome, limit: Option<G5LimitReason>) -> G5Report {
        G5Report {
            app: "a".into(),
            outcome,
            indicative: None,
            limits: limit
                .map(|reason| G5Limit {
                    reason,
                    message: String::new(),
                })
                .into_iter()
                .collect(),
            checks: Vec::new(),
            path: RequestPath::DeployedBundle,
            ceiling_ms: 5000.0,
            budget_ms: 300.0,
            dashboards: Vec::new(),
            floor: Some(G5Series::default()),
            queries: Vec::new(),
            separate: Vec::new(),
            idle: None,
            throttled: Vec::new(),
        }
    }

    #[test]
    fn g5_settles_on_a_complete_measurement_only() {
        let ne = GateOutcome::NotEvaluable;
        assert!(g5(&g5_report(ne, Some(G5LimitReason::HostingNotMeasured))));
        assert!(!g5(&g5_report(ne, Some(G5LimitReason::NoMeasurement))));
        // A complete measurement that fails is settled: measuring again is selection.
        assert!(g5(&g5_report(GateOutcome::Fail, None)));
        let mut unfinished = g5_report(GateOutcome::Pass, None);
        unfinished.dashboards.push(rfm_ir::gates::G5Dashboard {
            dashboard: "d".into(),
            cold: G5Series::default(),
            warm: G5Series::default(),
            tableau: None,
            indicative: None,
            stages: Vec::new(),
            throttled_cold: 0,
            throttled_warm: 0,
            failures: vec!["run 3 timed out".into()],
        });
        assert!(!g5(&unfinished));
        // A dashboard that cannot finish drawing is not timed: a fact of the app, so settled.
        let not_timed = "KPI was not timed: it cannot finish drawing, because Trend is drawn as a \
                         placeholder";
        let mut undrawable = g5_report(ne, None);
        undrawable.limits.push(G5Limit {
            reason: G5LimitReason::NoMeasurement,
            message: not_timed.into(),
        });
        undrawable.dashboards.push(rfm_ir::gates::G5Dashboard {
            dashboard: "KPI".into(),
            cold: G5Series::default(),
            warm: G5Series::default(),
            tableau: None,
            indicative: None,
            stages: Vec::new(),
            throttled_cold: 0,
            throttled_warm: 0,
            failures: vec![not_timed.into()],
        });
        assert!(g5(&undrawable));
        undrawable.dashboards[0]
            .failures
            .push("cold 3: did not settle".into());
        assert!(!g5(&undrawable));
        // An idle load slower than the ceiling is a measurement; one that did not finish is not.
        let mut idle = g5_report(ne, Some(G5LimitReason::HostingNotMeasured));
        idle.idle = Some(rfm_ir::gates::G5IdleLoad {
            dashboard: "d".into(),
            idle_seconds: 400.0,
            load_ms: Some(10_400.0),
            slowest_query_ms: Some(10_100.0),
            within_ceiling: Some(false),
            failure: None,
        });
        assert!(g5(&idle));
        idle.idle.as_mut().unwrap().failure = Some("cannot start a browser".into());
        assert!(!g5(&idle));
    }

    #[test]
    fn fleet_checks_settle_only_when_there_are_checks_and_all_pass() {
        let pass = GateOutcome::Pass;
        assert!(fleet_checks(&[pass, pass]));
        assert!(!fleet_checks(&[pass, GateOutcome::Fail]));
        assert!(!fleet_checks(&[]));
    }
}
