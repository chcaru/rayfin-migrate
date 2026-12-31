//! The scorecard page: one self-contained HTML file per run, generated from the JSON scorecard
//! alone. It loads nothing (no script, font, image or style sheet from anywhere) and carries its
//! own Content Security Policy, which allows only its one inline style block by hash; it reads
//! the same with styles blocked.

use std::fmt::Write as _;

use base64_sha::style_hash;
use rfm_ir::gates::{
    Coverage, GateCard, GateOutcome, ReportExclusion, ReportScore, ReportVisualRollup, RunResult,
    RunScorecard, ScorecardSource, SpeedTail, StepStatus,
};

use crate::drawn;

pub(crate) const STYLE: &str = "\
body{font:14px/1.45 system-ui,-apple-system,'Segoe UI',sans-serif;color:#1b1b1b;margin:0 auto;max-width:72rem;padding:1.5rem}\
h1{font-size:1.5rem;margin:0 0 .25rem}h2{font-size:1.1rem;margin:2rem 0 .5rem;border-bottom:1px solid #ddd;padding-bottom:.25rem}\
table{border-collapse:collapse;width:100%;margin:.25rem 0}th,td{text-align:left;padding:.3rem .5rem;border-bottom:1px solid #eee;vertical-align:top}\
th{background:#f6f6f6;font-weight:600}td.n{text-align:right;font-variant-numeric:tabular-nums}\
.o{display:inline-block;padding:0 .45rem;border-radius:.6rem;font-size:.85em;font-weight:600}\
.pass{background:#dff3e4;color:#0b5d1e}.fail{background:#fde2e1;color:#8a1c13}.acc{background:#fbe3f0;color:#7a1450}.ne{background:#fff4ce;color:#6b5000}.nr{background:#eee;color:#555}\
.verdict{padding:.75rem 1rem;border-radius:.4rem;margin:1rem 0;font-weight:600}\
.verdict.pass{border:1px solid #9bd3a9}.verdict.fail{border:1px solid #f1a9a3}.verdict.acc{border:1px solid #e3a3c6}\
dl{display:grid;grid-template-columns:max-content 1fr;gap:.2rem 1rem;margin:.5rem 0}dt{color:#555}dd{margin:0;word-break:break-all}\
code{font-family:ui-monospace,Consolas,monospace;font-size:.9em}ul{margin:.25rem 0;padding-left:1.25rem}.muted{color:#666}";

/// The page for a scorecard.
pub fn render(card: &RunScorecard) -> String {
    render_with(card, None)
}

/// The page for a provisional scorecard: the run has finished the step `after` and has
/// `pending` still to come, so the page says so in place of a verdict.
pub fn render_provisional(card: &RunScorecard, after: &str, pending: &[String]) -> String {
    render_with(card, Some((after, pending)))
}

fn render_with(card: &RunScorecard, provisional: Option<(&str, &[String])>) -> String {
    let mut h = String::new();
    let title = format!("Migration scorecard: {}", card.source.file());
    let _ = write!(
        h,
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src '{}'; base-uri 'none'; form-action 'none'\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n<title>{}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n",
        style_hash(STYLE),
        esc(&title)
    );
    let _ = writeln!(h, "<h1>{}</h1>", esc(&title));
    if let Some(app) = &card.app {
        let _ = writeln!(
            h,
            "<p class=\"muted\">App <code>{}</code> ({})</p>",
            esc(&app.package),
            esc(&app.title)
        );
    }
    match provisional {
        Some((after, pending)) => {
            let _ = writeln!(
                h,
                "<div class=\"verdict ne\">Provisional: the run is still going (last finished \
                 step: {}; still to come: {}). Nothing here is a verdict; a gate not yet run is \
                 listed as not run.</div>",
                esc(after),
                if pending.is_empty() {
                    "none".to_owned()
                } else {
                    esc(&pending.join(", "))
                }
            );
        }
        None => verdict(&mut h, card),
    }
    overview(&mut h, card);
    if let ScorecardSource::Report { report } = &card.source {
        report_sections(&mut h, report);
        h.push_str("</body>\n</html>\n");
        return h;
    }
    gates(&mut h, card);
    failed_checks(&mut h, card);
    worksheets(&mut h, card);
    unheld_dates(&mut h, card);
    dashboards(&mut h, card);
    speed(&mut h, card);
    deploy(&mut h, card);
    workspace_items(&mut h, card);
    fleet(&mut h, card);
    counts(
        &mut h,
        "Placeholders by construct",
        &card.placeholders,
        "No placeholder.",
    );
    counts(
        &mut h,
        "Omissions by construct (drawn without it; counted with the placeholders)",
        &card.omissions,
        "No omission.",
    );
    counts(
        &mut h,
        "Diagnostics by code",
        &card.diagnostics,
        "No diagnostic.",
    );
    steps(&mut h, card);
    artifacts(&mut h, card);
    h.push_str("</body>\n</html>\n");
    h
}

fn verdict(h: &mut String, card: &RunScorecard) {
    if let ScorecardSource::Report { report } = &card.source {
        let class = if card.result == RunResult::Failed {
            "fail"
        } else {
            "ne"
        };
        let _ = writeln!(
            h,
            "<div class=\"verdict {class}\">{}</div>",
            esc(&crate::score::report_verdict(card, report))
        );
        return;
    }
    match card.result {
        RunResult::Passed => {
            let _ = writeln!(
                h,
                "<div class=\"verdict pass\">Passed: every visible worksheet is planned, emitted \
                 without a placeholder and passes every gate that could be evaluated.</div>"
            );
        }
        RunResult::PassedWithAcceptedDeviations => {
            let accepted = card
                .failed_checks
                .iter()
                .filter(|c| c.accepted.is_some())
                .count();
            let _ = writeln!(
                h,
                "<div class=\"verdict acc\">Passed with accepted deviations: not a pass. {accepted} \
                 failed checks remain, each accepted as a deviation by a named person (listed \
                 under Failed checks); everything else passes or could not be evaluated.</div>"
            );
        }
        RunResult::PassedNotFullyEvaluated => {
            let all_missing_inputs = card
                .unevaluated
                .iter()
                .all(|u| crate::score::missing_input(&u.cause));
            let _ = writeln!(
                h,
                "<div class=\"verdict acc\">Passed, not fully evaluated: not a pass. Nothing \
                 failed{}, but these gates on how the app looks or behaves were not evaluated{}:<ul>",
                if card.failed_checks.is_empty() {
                    ""
                } else {
                    " that nobody accepted"
                },
                if all_missing_inputs {
                    " for want of an input"
                } else {
                    ""
                }
            );
            for u in &card.unevaluated {
                let gate = match u.mode {
                    Some(mode) => format!("{} ({})", u.gate.label(), mode.as_str()),
                    None => u.gate.label().to_owned(),
                };
                let _ = writeln!(
                    h,
                    "<li>{} ({}): {}{}</li>",
                    esc(&gate),
                    esc(&u.cause),
                    if crate::score::missing_input(&u.cause) {
                        "supply "
                    } else {
                        ""
                    },
                    esc(&u.supply)
                );
            }
            let _ = writeln!(h, "</ul></div>");
        }
        RunResult::NotFullyCompared => {
            let _ = writeln!(
                h,
                "<div class=\"verdict ne\">Not fully compared: not a pass.</div>"
            );
        }
        RunResult::Failed => {
            let _ = writeln!(h, "<div class=\"verdict fail\">Not passed.<ul>");
            for failure in &card.failures {
                let _ = writeln!(h, "<li>{}</li>", esc(failure));
            }
            let _ = writeln!(h, "</ul></div>");
            if let Some(line) = crate::score::unevaluated_line(&card.unevaluated) {
                let _ = writeln!(h, "<p>Also {}.</p>", esc(&line));
            }
        }
    }
    let not_evaluable: Vec<&GateCard> = card
        .gates
        .iter()
        .filter(|g| g.outcome != Some(GateOutcome::Pass) && g.outcome != Some(GateOutcome::Fail))
        .collect();
    if !not_evaluable.is_empty() {
        let _ = writeln!(
            h,
            "<p>Not counted as passes (not evaluable or not run):</p><ul>"
        );
        for gate in not_evaluable {
            let _ = writeln!(
                h,
                "<li><b>{}</b>: {}</li>",
                esc(&gate_name(gate)),
                esc(gate.reason.as_deref().unwrap_or("no reason recorded"))
            );
        }
        let _ = writeln!(h, "</ul>");
    }
}

fn overview(h: &mut String, card: &RunScorecard) {
    let kind = if card.source.workbook().is_some() {
        "Workbook"
    } else {
        "Report"
    };
    let _ = writeln!(h, "<h2>{kind}</h2>\n<dl>");
    let mut row = |k: &str, v: &str| {
        let _ = writeln!(h, "<dt>{}</dt><dd>{}</dd>", esc(k), v);
    };
    row("File", &esc(card.source.file()));
    if let Some(workbook) = card.source.workbook() {
        row(
            "SHA-256",
            &format!("<code>{}</code>", esc(&workbook.sha256)),
        );
        row("Tableau view", &esc(&workbook.view_url));
    }
    if let ScorecardSource::Report { report } = &card.source {
        row("Source kind", &esc(&report.kind));
        row("Capture evidence", &format!("{:?}", report.evidence_status));
    }
    row(
        "Tool",
        &format!(
            "{} at <code>{}</code>",
            esc(&card.tool.version),
            esc(&card.tool.commit)
        ),
    );
    if let Some(packages) = &card.packages {
        let short = |hash: &str| esc(hash.get(..12).unwrap_or(hash));
        row(
            "Packages",
            &format!(
                "from <code>{}</code>{}: kit <code>{}</code>, assembler <code>{}</code>",
                esc(&packages.commit),
                if packages.commit == card.tool.commit {
                    ""
                } else {
                    " (not the tool's commit)"
                },
                short(&packages.kit),
                short(&packages.assembler)
            ),
        );
    }
    if let Some(app) = &card.app {
        row("Semantic model", &esc(&app.model));
        row("Lakehouse", &esc(&app.lakehouse));
        let layers: Vec<String> = app.layers.iter().map(|(k, v)| format!("{k} {v}")).collect();
        row("Sheets by library layer", &esc(&layers.join(", ")));
    }
    row("Language-model tokens", &card.tokens.to_string());
    if let Some(m) = &card.migrated {
        let held = m
            .causes
            .iter()
            .map(|(c, n)| format!("{c} {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        row(
            "Wholly migrated (the app's worksheets, tooltips agreeing)",
            &if m.wholly() {
                format!("yes: {} worksheets", m.worksheets.len())
            } else {
                format!(
                    "no: {} of {} worksheets planned; held back by {}",
                    m.planned,
                    m.worksheets.len(),
                    esc(&held)
                )
            },
        );
        row(
            "Every worksheet of the plan also plans",
            &format!(
                "{}: {} of {}, app {}",
                if m.plan_wholly() { "yes" } else { "no" },
                m.plan_planned,
                m.plan_worksheets,
                if m.app_complete {
                    "complete"
                } else {
                    "not complete"
                }
            ),
        );
    }
    let total: f64 = card.steps.iter().map(|s| s.seconds).sum();
    row("Total time", &format!("{total:.1} s"));
    let _ = writeln!(h, "</dl>");
}

fn report_sections(h: &mut String, report: &ReportScore) {
    let r = &report.rollup;
    let _ = writeln!(
        h,
        "<h2>Page coverage</h2><p>{} expected, {} compared, {} missing, {} excluded.</p>",
        r.expected_pages, r.compared_pages, r.missing_pages, r.excluded_pages
    );
    report_rollup(h, &r.visuals);
    exclusions(h, "Excluded page", &report.excluded_pages);
    for page in &report.pages {
        let p = &page.input;
        let reason = p
            .missing_reason
            .map_or_else(String::new, |why| format!(" ({why:?})"));
        let _ = writeln!(h, "<h3>{}</h3><p>{:?}{reason}</p>", esc(&p.id), p.coverage);
        report_rollup(h, &page.rollup);
        exclusions(h, "Excluded visual", &p.exclusions);
    }
    h.push_str("<h2>Visual outcomes</h2>\n");
    for visual in &report.visuals {
        let reasons = visual
            .reasons
            .iter()
            .map(|r| r.as_str())
            .collect::<Vec<_>>();
        let _ = writeln!(
            h,
            "<h3>{} (page {})</h3><p>{:?}{}{}</p>",
            esc(&visual.id),
            esc(&visual.page_id),
            visual.outcome,
            if reasons.is_empty() {
                String::new()
            } else {
                format!(" ({})", reasons.join(", "))
            },
            visual
                .evidence
                .map_or_else(String::new, |e| format!(": {e:?}"))
        );
        if let Some(code) = &visual.refusal_code {
            let _ = writeln!(h, "<p>Refusal: {}</p>", esc(code));
        }
        if let Some(check) = visual.window_check {
            let _ = writeln!(h, "<p>Window check (not a value verdict): {check:?}</p>");
        }
        let _ = writeln!(
            h,
            "<p>Detail rows: capture {}, candidate {}; independent group count {}.</p>",
            report_count(visual.capture_rows),
            report_count(visual.candidate_rows),
            report_count(visual.independent_count)
        );
        if !visual.measures.is_empty() {
            h.push_str(
                "<table><thead><tr><th>Measure</th><th>Compared</th><th>Detail</th>\
                <th>Identical</th><th>Non-null</th><th>Mixed type</th>\
                <th>Maximum absolute difference</th></tr></thead><tbody>\n",
            );
            for m in &visual.measures {
                let _ = writeln!(
                    h,
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    esc(&m.column),
                    m.compared_cells,
                    m.compared_detail_cells,
                    m.identical_cells,
                    m.non_null_cells,
                    m.mixed_type_cells,
                    report_count(m.max_absolute_difference)
                );
            }
            h.push_str("</tbody></table>\n");
        }
    }
}

fn report_count(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "not measured".to_owned(), |n| n.to_string())
}

fn report_rollup(h: &mut String, tally: &ReportVisualRollup) {
    let _ = writeln!(
        h,
        "<p>{:?}: {} expected visuals, {} compared, {} substantive matches, {} all-null \
         matches, {} failed, {} not produced, {} excluded.</p>",
        tally.outcome,
        tally.expected_visuals,
        tally.compared_visuals,
        tally.substantive_matches,
        tally.all_null_matches,
        tally.failed_visuals,
        tally.not_produced_visuals,
        tally.excluded_visuals
    );
}

fn exclusions(h: &mut String, label: &str, exclusions: &[ReportExclusion]) {
    for entry in exclusions {
        let _ = writeln!(
            h,
            "<p>{label}: {} ({}, {:?})</p>",
            esc(&entry.id),
            esc(&entry.kind),
            entry.reason
        );
    }
}

fn gates(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(
        h,
        "<h2>Gates</h2>\n<table><thead><tr><th>Gate</th><th>Outcome</th><th>Passing</th>\
         <th>Notes</th><th>Report</th></tr></thead><tbody>"
    );
    for gate in &card.gates {
        let mut notes = esc(gate.reason.as_deref().unwrap_or(""));
        if let Some(coverage) = &gate.coverage {
            let text = coverage_text(coverage);
            if !text.is_empty() {
                if !notes.is_empty() {
                    notes.push_str("<br>");
                }
                notes.push_str(&text);
            }
        }
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td>{}</td><td>{}</td></tr>",
            esc(&gate_name(gate)),
            gate_badge(gate),
            gate.passing
                .map(|t| {
                    // The domain gate counts filter controls, not worksheets.
                    let unit = if gate.gate == rfm_ir::gates::GateId::Domains {
                        " filter controls"
                    } else {
                        ""
                    };
                    format!("{} of {}{unit}", t.pass, t.of)
                })
                .unwrap_or_default(),
            notes,
            gate.report
                .as_deref()
                .map(|r| format!("<code>{}</code>", esc(r)))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(h, "</tbody></table>");
    let mut charts = drawn::Charts::default();
    charts.add(card);
    for line in charts.lines() {
        let _ = writeln!(h, "<p>{}</p>", esc(&line));
    }
}

/// Every check that failed, and whether a person accepted it; then the accepted-deviation
/// entries that matched nothing.
fn failed_checks(h: &mut String, card: &RunScorecard) {
    let file = card.accepted_deviations.as_ref();
    if card.failed_checks.is_empty() && file.is_none() {
        return;
    }
    let _ = writeln!(h, "<h2>Failed checks</h2>");
    if let Some(file) = file {
        // Entries that accept a check failing only on the landed app are not stale: say where.
        let landed = card
            .fleet
            .as_ref()
            .and_then(|f| f.landed.as_ref())
            .map_or(0, |l| {
                l.failed_checks
                    .iter()
                    .filter(|c| c.accepted.is_some())
                    .filter(|c| !card.failed_checks.iter().any(|t| crate::landed::same(t, c)))
                    .count()
            });
        let elsewhere = if landed > 0 {
            format!(
                " {landed} more accepted a check that fails only on the app as it lands (under \
                 Fleet)."
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            h,
            "<p class=\"muted\">Accepted deviations: <code>{}</code> on {}{}: {} entries, {} \
             matched a failed check of the tool's output.{elsewhere} A failed, accepted check \
             is a failure a named person accepted; it is never a pass.</p>",
            esc(&file.file),
            esc(&file.source),
            file.commit
                .as_deref()
                .map(|c| format!(" at <code>{}</code>", esc(c)))
                .unwrap_or_default(),
            file.entries,
            file.matched
        );
        if let Some(error) = &file.error {
            let _ = writeln!(
                h,
                "<p><span class=\"o fail\">unreadable</span> {}</p>",
                esc(error)
            );
        }
    }
    if card.failed_checks.is_empty() {
        let _ = writeln!(h, "<p>No check of the tool's output failed.</p>");
    } else {
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Gate</th><th>Subject</th><th>Check</th><th>Failure</th>\
             <th>Outcome</th><th>Reason</th><th>Accepted by</th></tr></thead><tbody>"
        );
        for c in &card.failed_checks {
            let (outcome, reason, by) = match &c.accepted {
                Some(a) => (
                    "<span class=\"o acc\">fail, accepted</span>",
                    esc(&a.reason),
                    esc(&a.accepted_by),
                ),
                None => (
                    "<span class=\"o fail\">fail</span>",
                    String::new(),
                    String::new(),
                ),
            };
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td><code>{}</code></td><td>{}</td><td>{outcome}</td>\
                 <td>{reason}</td><td>{by}</td></tr>",
                esc(&crate::score::check_gate(c)),
                esc(&c.subject),
                esc(&c.check),
                esc(&c.message)
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
    let Some(file) = file else { return };
    if file.stale.is_empty() && file.unused.is_empty() && file.invalid.is_empty() {
        return;
    }
    let _ = writeln!(h, "<p>Accepted deviations that match nothing:</p><ul>");
    for (e, badge, why) in file
        .stale
        .iter()
        .map(|e| {
            (
                e,
                "<span class=\"o fail\">stale</span>",
                "the check passed in this run: a person must remove the entry",
            )
        })
        .chain(file.unused.iter().map(|e| {
            (
                e,
                "<span class=\"o ne\">unused</span>",
                "this run did not make the check, or cannot tell it passed",
            )
        }))
    {
        let _ = writeln!(
            h,
            "<li>{badge} {} {}{} <code>{}</code>: {why} ({})</li>",
            esc(&e.gate),
            e.mode
                .as_deref()
                .map(|m| format!("({}) ", esc(m)))
                .unwrap_or_default(),
            esc(&e.subject),
            esc(&e.check),
            esc(&e.accepted_by)
        );
    }
    for e in &file.invalid {
        let _ = writeln!(
            h,
            "<li><span class=\"o fail\">invalid</span> entry {}: {}</li>",
            e.entry,
            esc(&e.message)
        );
    }
    let _ = writeln!(h, "</ul>");
}

/// A gate's badge: `fail, accepted` only when every failed check at it is accepted.
fn gate_badge(gate: &GateCard) -> String {
    match (gate.outcome, gate.accepted) {
        (Some(GateOutcome::Fail), Some(t)) if t.pass == t.of => {
            "<span class=\"o acc\">fail, accepted</span>".to_owned()
        }
        (Some(GateOutcome::Fail), Some(t)) if t.pass > 0 => format!(
            "<span class=\"o fail\">fail</span> <span class=\"muted\">({} of {} accepted)</span>",
            t.pass, t.of
        ),
        (outcome, _) => badge(outcome),
    }
}

/// How much of a gate's outcome was actually checked, in one line of HTML.
fn coverage_text(coverage: &Coverage) -> String {
    let by_kind = |map: &std::collections::BTreeMap<String, usize>| {
        map.iter()
            .map(|(k, n)| format!("{} {n}", esc(k)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if let Some(n) = coverage.unchecked_zones {
        parts.push(format!("unchecked zones: {n}"));
    }
    if let Some(t) = coverage.scenarios {
        parts.push(format!("scenarios passing: {} of {}", t.pass, t.of));
    }
    if let Some(t) = coverage.states {
        parts.push(format!("states agreeing: {} of {}", t.pass, t.of));
    }
    if !coverage.not_evaluable.is_empty() {
        parts.push(format!("not checked: {}", by_kind(&coverage.not_evaluable)));
    }
    if !coverage.issues.is_empty() {
        parts.push(format!("issues: {}", by_kind(&coverage.issues)));
    }
    parts.join("; ")
}

fn worksheets(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(
        h,
        "<h2>Worksheets</h2>\n<table><thead><tr><th>Worksheet</th><th>Planned</th><th>Query</th>\
         <th>Drawn as</th><th>Rows</th><th>Query time</th><th>G1</th><th>G4a fixture</th>\
         <th>G4a live</th><th>Live data</th><th>Tooltips</th><th>Module</th><th>G3 fixture</th>\
         <th>G3 live</th><th>Notes</th></tr></thead><tbody>"
    );
    for w in &card.worksheets {
        let mut notes: Vec<String> = w.blockers.clone();
        match (w.data_complete, &w.query) {
            (Some(true), Some(q)) => {
                notes.push(format!("data in the model: complete ({q}.remainder.md)"))
            }
            (Some(false), Some(q)) => {
                notes.push(format!("data in the model: incomplete ({q}.remainder.md)"))
            }
            (Some(true), None) => notes.push("data in the model: complete".to_owned()),
            (Some(false), None) => notes.push("data in the model: incomplete".to_owned()),
            (None, _) => {}
        }
        notes.extend(w.live_mismatches.iter().cloned());
        for (mode, checks) in [
            ("fixture", &w.painted_outlines_fixture),
            ("live", &w.painted_outlines_live),
        ] {
            for check in checks {
                let outcome = if check.not_checked {
                    "not checked"
                } else {
                    match check.outcome {
                        GateOutcome::Pass => "pass",
                        GateOutcome::Fail => "fail",
                        GateOutcome::NotEvaluable => "not evaluable",
                    }
                };
                let dashboard = check
                    .dashboard
                    .as_ref()
                    .map_or_else(String::new, |name| format!(", {name}"));
                let counts = if check.not_checked {
                    String::new()
                } else {
                    format!(
                        "; {} of {} known rows verified against {} visible marks; {} unknown. \
                         Checks place and point containment, not equality with Tableau's boundary.",
                        check.matched, check.expected, check.rendered, check.unknown
                    )
                };
                notes.push(
                    format!(
                        "G4a painted outline ({mode}, layer {}{dashboard}): {outcome}{counts} {}",
                        check.layer,
                        check.details.join("; ")
                    )
                    .trim_end()
                    .to_owned(),
                );
            }
        }
        notes.extend(w.unserved.iter().map(|c| format!("unserved: {c}")));
        notes.extend(w.omissions.iter().map(|c| format!("drawn without: {c}")));
        if w.changed_by_hand {
            notes.push("query module changed by hand".to_owned());
        }
        let module = w.module.map_or_else(String::new, |status| {
            let status = match status {
                rfm_ir::plan::ModuleStatus::Complete => "complete",
                rfm_ir::plan::ModuleStatus::Partial => "partial",
            };
            match w.conformance {
                Some(outcome) => format!("{status}, conforms {}", badge(Some(outcome))),
                None => status.to_owned(),
            }
        });
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}{}</td><td class=\"n\">{}</td>\
             <td class=\"n\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&w.worksheet),
            yes_no(w.planned),
            w.query.as_deref().map_or_else(
                || "none".to_owned(),
                |q| format!(
                    "<code>{}</code> {}",
                    esc(q),
                    if w.dax {
                        "(generated DAX)"
                    } else {
                        "(placeholder)"
                    }
                )
            ),
            esc(&match (&w.component, &w.layer) {
                (Some(c), Some(l)) => format!("{c} ({l})"),
                (Some(c), None) => c.clone(),
                _ => String::new(),
            }),
            drawn::kind(w).map_or_else(String::new, |kind| format!(", {kind}")),
            w.rows.map(|r| r.to_string()).unwrap_or_default(),
            w.query_ms.map(|m| format!("{m} ms")).unwrap_or_default(),
            badge(w.g1),
            badge(w.g4a_fixture),
            badge(w.g4a_live),
            badge(w.live_data),
            tooltips(w.tooltips.as_ref()),
            module,
            badge(w.g3_fixture),
            badge(w.g3_live),
            list(&notes)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

/// A worksheet's tooltip line in its cell: the status, the counts compared, and why not.
fn tooltips(t: Option<&rfm_ir::gates::SheetTooltips>) -> String {
    use rfm_ir::gates::TooltipsStatus as S;
    let Some(t) = t else {
        return "<span class=\"o nr\">not recorded</span>".to_owned();
    };
    let l = &t.line;
    let counts = format!(
        "{} of {} agree, {} hovered",
        l.agreeing, l.compared, l.hovered
    );
    let (class, text) = match l.status {
        S::Agreeing => ("pass", format!("agreeing: {counts}")),
        S::SwitchedOff => ("pass", "switched off".to_owned()),
        S::Differing => ("fail", format!("differing: {counts}")),
        S::AppShowsNone => ("fail", format!("app shows none: {counts}")),
        S::NotEvaluated => (
            "ne",
            format!(
                "not evaluated: {}",
                l.reason.as_deref().unwrap_or("notEvaluated")
            ),
        ),
    };
    let detail = l
        .detail
        .as_deref()
        .map(|d| format!("<br><span class=\"small muted\">{}</span>", esc(d)))
        .unwrap_or_default();
    format!("<span class=\"o {class}\">{}</span>{detail}", esc(&text))
}

fn dashboards(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(
        h,
        "<h2>Dashboards</h2>\n<table><thead><tr><th>Dashboard</th><th>Zones</th>\
         <th>G4b fixture</th><th>G4b live</th><th>G4c fixture</th><th>G4c live</th>\
         <th>Unchecked zones</th><th>Header issues</th>\
         <th>Placeholders</th><th>Omissions</th></tr></thead><tbody>"
    );
    let checked =
        |d: &rfm_ir::gates::DashboardScore| d.g4b_fixture.is_some() || d.g4b_live.is_some();
    let by_mode = |map: Vec<(&String, String)>, checked: bool| {
        if map.is_empty() {
            // Say "none" where G4b ran and found none, so a blank cell means it did not run.
            return if checked {
                "none".to_owned()
            } else {
                String::new()
            };
        }
        map.into_iter()
            .map(|(mode, n)| format!("{} {n}", esc(mode)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    for d in &card.dashboards {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"n\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&d.dashboard),
            d.zones,
            badge(d.g4b_fixture),
            badge(d.g4b_live),
            badge(d.g4c_fixture),
            badge(d.g4c_live),
            by_mode(
                d.unchecked_zones
                    .iter()
                    .map(|(m, n)| (m, n.to_string()))
                    .collect(),
                checked(d)
            ),
            by_mode(
                d.header_issues
                    .iter()
                    .map(|(m, n)| (m, n.to_string()))
                    .collect(),
                checked(d)
            ),
            list(&d.placeholders),
            list(&d.omissions)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

/// A stated deviation of the data, shown only when there is one.
fn unheld_dates(h: &mut String, card: &RunScorecard) {
    if card.unheld_dates.is_empty() {
        return;
    }
    let _ = writeln!(
        h,
        "<h2>Dates the model cannot hold</h2>\n<p>A stated deviation of the data: these values \
         lie before 1899-12-30 or after 9999-12-31, which the semantic model cannot hold, and were \
         written as null with their rows kept. A worksheet that shows one fails G1 on it.</p>\n\
         <table><thead><tr><th>Table</th><th>Column</th><th>Values written as null</th></tr>\
         </thead><tbody>"
    );
    for u in &card.unheld_dates {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&u.table),
            esc(&u.column),
            u.count
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

/// What the run created in the workspace, deleted again and left there.
fn workspace_items(h: &mut String, card: &RunScorecard) {
    let items = &card.items;
    if items.created.is_empty() && items.deleted.is_empty() && items.left.is_empty() {
        return;
    }
    let _ = writeln!(
        h,
        "<h2>Workspace items</h2>\n<p>Created {}, deleted again {} (job notebooks), left {} (the \
         workbook's own items in the workspace at the end; a workspace holds at most 1,000 \
         items).</p>\n<table><thead><tr><th>Item</th><th>Created by this run</th><th>At the \
         end</th></tr></thead><tbody>",
        items.created.len(),
        items.deleted.len(),
        items.left.len()
    );
    let mut all: Vec<&String> = items.left.iter().chain(&items.deleted).collect();
    all.extend(
        items
            .created
            .iter()
            .filter(|c| !all.contains(c))
            .collect::<Vec<_>>(),
    );
    for item in all {
        let end = if items.left.contains(item) {
            items
                .reasons
                .get(item)
                .map_or_else(|| "left".to_owned(), |why| format!("left: {why}"))
        } else if items.deleted.contains(item) {
            "deleted".to_owned()
        } else {
            "not found".to_owned()
        };
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(item),
            if items.created.contains(item) {
                "yes"
            } else {
                "no"
            },
            esc(&end)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

fn speed(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(h, "<h2>Speed (G5)</h2>");
    let Some(speed) = &card.speed else {
        let _ = writeln!(h, "<p>Not measured.</p>");
        return;
    };
    let _ = writeln!(
        h,
        "<p>Request path: <b>{}</b>. Indicative outcome, as if these numbers were final: {}.</p>",
        esc(&speed.path),
        badge(speed.indicative)
    );
    if !speed.limits.is_empty() {
        let _ = writeln!(
            h,
            "<p>What these numbers do not show:</p>{}",
            list(&speed.limits)
        );
    }
    if !speed.throttled.is_empty() {
        let _ = writeln!(
            h,
            "<p>Left out for throttling (the series are judged on the runs that were not              throttled):</p>{}",
            list(&speed.throttled)
        );
    }
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Dashboard</th><th>Runs</th><th>Side</th><th>Load</th>\
         <th>Fastest</th><th>Median</th><th>90th percentile</th><th>Slowest</th></tr>\
         </thead><tbody>"
    );
    for d in &speed.dashboards {
        let rows = [
            ("app", "cold", &d.cold, d.cold_median_ms),
            ("app", "warm", &d.warm, d.warm_median_ms),
            ("Tableau", "cold", &d.tableau_cold, d.tableau_ms),
            ("Tableau", "warm", &d.tableau_warm, d.tableau_warm_ms),
        ];
        for (side, load, tail, median) in rows {
            let tail = tail.clone().unwrap_or(SpeedTail {
                min_ms: None,
                median_ms: median,
                p90_ms: None,
                max_ms: None,
            });
            if tail.median_ms.is_none() {
                continue;
            }
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td class=\"n\">{}</td><td>{side}</td><td>{load}</td>\
                 <td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
                 <td class=\"n\">{}</td></tr>",
                esc(&d.dashboard),
                d.runs,
                ms(tail.min_ms),
                ms(tail.median_ms),
                ms(tail.p90_ms),
                ms(tail.max_ms)
            );
        }
    }
    let _ = writeln!(h, "</tbody></table>");
    if let Some(idle) = &speed.idle {
        let _ = writeln!(
            h,
            "<p>First load after the connector was idle {:.0} s ({}): {}; slowest query {}; \
             within the warm ceiling: {}.{}</p>",
            idle.idle_seconds,
            esc(&idle.dashboard),
            ms(idle.load_ms),
            ms(idle.slowest_query_ms),
            idle.within_ceiling
                .map_or("not finished", |w| if w { "yes" } else { "no" }),
            idle.failure
                .as_deref()
                .map(|f| format!(" {}", esc(f)))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(
        h,
        "<p>Request floor (median of a trivial query): {}.</p>\n<table><thead><tr><th>Query</th>\
         <th>Median</th><th>Above the floor</th></tr></thead><tbody>",
        ms(speed.floor_ms)
    );
    for q in &speed.queries {
        let _ = writeln!(
            h,
            "<tr><td><code>{}</code></td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
            esc(&q.query),
            ms(q.median_ms),
            ms(q.above_floor_ms)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
    if !speed.separate.is_empty() {
        let _ = writeln!(
            h,
            "<p>Costs the measured load leaves out, each timed on its own:</p>\n<table><thead><tr>\
             <th>Cost</th><th>Median</th><th>When a load pays it</th></tr></thead><tbody>"
        );
        for s in &speed.separate {
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
                esc(&s.what),
                ms(s.median_ms),
                esc(&s.note)
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
    if speed.paths.len() > 1 {
        let _ = writeln!(
            h,
            "<p>Every request path measured, nearest to the deployed app last:</p>\n<table><thead>\
             <tr><th>Path</th><th>Dashboard</th><th>Cold median</th><th>Cold p90 / max</th>\
             <th>Warm median</th><th>Warm p90 / max</th><th>Floor</th><th>Outcome</th>\
             <th>Indicative</th><th>Report</th></tr></thead><tbody>"
        );
        let tail = |t: &Option<SpeedTail>| {
            t.as_ref()
                .map(|t| format!("{} / {}", ms(t.p90_ms), ms(t.max_ms)))
                .unwrap_or_default()
        };
        for p in &speed.paths {
            for d in &p.dashboards {
                let _ = writeln!(
                    h,
                    "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
                     <td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
                     <td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                    esc(&p.path),
                    esc(&d.dashboard),
                    ms(d.cold_median_ms),
                    tail(&d.cold),
                    ms(d.warm_median_ms),
                    tail(&d.warm),
                    ms(p.floor_ms),
                    badge(Some(p.outcome)),
                    badge(p.indicative),
                    esc(&p.report)
                );
            }
            if let Some(idle) = &p.idle {
                let _ = writeln!(
                    h,
                    "<tr><td>{}</td><td>{} (after {:.0} s idle)</td><td class=\"n\">{}</td>\
                     <td></td><td></td><td></td><td></td><td></td><td></td><td></td></tr>",
                    esc(&p.path),
                    esc(&idle.dashboard),
                    idle.idle_seconds,
                    ms(idle.load_ms)
                );
            }
        }
        let _ = writeln!(h, "</tbody></table>");
    }
}

fn deploy(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(h, "<h2>Deploy</h2>");
    let Some(deploy) = &card.deploy else {
        let _ = writeln!(h, "<p>Not requested.</p>");
        return;
    };
    let _ = writeln!(
        h,
        "<dl><dt>Outcome</dt><dd>{} {}</dd><dt>App item</dt><dd>{}</dd><dt>Items</dt><dd>{}</dd>\
         <dt>Time</dt><dd>{:.1} s</dd><dt>First connector call after the deploy</dt><dd>{}</dd>\
         <dt>Files the CLI wrote, restored</dt><dd>{}</dd>\
         <dt>Deployed connector path</dt><dd>{} {}</dd></dl>",
        badge(Some(deploy.outcome)),
        esc(deploy.reason.as_deref().unwrap_or("")),
        esc(&deploy.item),
        list(&deploy.items),
        deploy.seconds,
        ms(deploy.first_call_ms),
        if deploy.restored.is_empty() {
            "none".to_owned()
        } else {
            list(&deploy.restored)
        },
        badge(deploy.connector.outcome),
        esc(deploy.connector.reason.as_deref().unwrap_or(""))
    );
}

fn fleet(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(h, "<h2>Fleet</h2>");
    let Some(fleet) = &card.fleet else {
        let _ = writeln!(h, "<p>Not landed.</p>");
        return;
    };
    let checks: Vec<String> = fleet
        .checks
        .iter()
        .map(|(k, v)| format!("{} {}", esc(k), badge(Some(*v))))
        .collect();
    let _ = writeln!(
        h,
        "<dl><dt>Branch</dt><dd><code>{}</code></dd><dt>Commit</dt><dd><code>{}</code></dd>\
         <dt>App</dt><dd><code>{}</code></dd><dt>Catalog entry</dt><dd><code>{}</code></dd>\
         <dt>Fleet checks</dt><dd>{}</dd></dl>",
        esc(&fleet.branch),
        esc(fleet.commit.as_deref().unwrap_or("(not yet committed)")),
        esc(&fleet.app_dir),
        esc(&fleet.catalog),
        checks.join(" ")
    );
    if let Some(landed) = &fleet.landed {
        let changed = fleet
            .regeneration
            .as_ref()
            .map(|r| r.changed_by_hand.join(", "))
            .unwrap_or_default();
        let _ = writeln!(
            h,
            "<h3>Gates on the app as it lands, with hand edits</h3>\n<p>Changed by hand: {}</p>\n\
             <table><thead><tr><th>Gate</th><th>Tool's output</th><th>As it lands</th>\
             <th>Note</th></tr></thead><tbody>",
            esc(&changed)
        );
        for gate in &landed.gates {
            let output = card
                .gates
                .iter()
                .find(|g| g.gate == gate.gate && g.mode == gate.mode)
                .map_or_else(|| badge(None), gate_badge);
            let name = crate::score::gate_name(gate);
            let note = if landed.differ.contains(&name) {
                "changed by hand"
            } else if gate.gate == rfm_ir::gates::GateId::G6
                && gate.outcome == Some(GateOutcome::Fail)
            {
                "fails the run: the app as it lands must build (cannot be accepted)"
            } else {
                gate.reason.as_deref().unwrap_or("")
            };
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&name),
                output,
                gate_badge(gate),
                esc(note)
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
}

fn counts(
    h: &mut String,
    title: &str,
    values: &std::collections::BTreeMap<String, usize>,
    none: &str,
) {
    let _ = writeln!(h, "<h2>{}</h2>", esc(title));
    if values.is_empty() {
        let _ = writeln!(h, "<p>{}</p>", esc(none));
        return;
    }
    let _ = writeln!(h, "<table><tbody>");
    for (key, count) in values {
        let _ = writeln!(
            h,
            "<tr><td><code>{}</code></td><td class=\"n\">{count}</td></tr>",
            esc(key)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

fn steps(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(
        h,
        "<h2>Steps</h2>\n<table><thead><tr><th>Step</th><th>Status</th><th>Time</th>\
         <th>Detail</th></tr></thead><tbody>"
    );
    for s in &card.steps {
        let status = match s.status {
            StepStatus::Ran => "<span class=\"o pass\">ran</span>",
            StepStatus::Skipped => "<span class=\"o nr\">skipped, unchanged</span>",
            StepStatus::NotRun => "<span class=\"o ne\">not run</span>",
            StepStatus::Failed => "<span class=\"o fail\">failed</span>",
        };
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{status}</td><td class=\"n\">{:.1} s</td><td>{}</td></tr>",
            esc(&s.step),
            s.seconds,
            esc(s.detail.as_deref().unwrap_or(""))
        );
        for p in &s.pages {
            let mut detail = format!(
                "load {:.1} s, settle {:.1} s over {} reads, read {:.1} s",
                p.load_seconds, p.settle_seconds, p.reads, p.read_seconds
            );
            if !p.settled {
                detail.push_str("; not settled");
            }
            if p.attempts > 1 {
                let _ = write!(detail, "; {} attempts", p.attempts);
            }
            let _ = writeln!(
                h,
                "<tr class=\"muted\"><td>&nbsp;&nbsp;{}</td><td></td><td class=\"n\">{:.1} s</td>\
                 <td>{}</td></tr>",
                esc(&p.page),
                p.seconds,
                esc(&detail)
            );
        }
    }
    let _ = writeln!(h, "</tbody></table>");
}

fn artifacts(h: &mut String, card: &RunScorecard) {
    let _ = writeln!(
        h,
        "<h2>Artifacts</h2>\n<p class=\"muted\">Relative to the run's output directory.</p>\n\
         <table><tbody>"
    );
    for (name, path) in &card.artifacts {
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td><code>{}</code></td></tr>",
            esc(name),
            esc(path)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

fn gate_name(gate: &GateCard) -> String {
    match gate.mode {
        Some(mode) => format!("{} ({})", gate.gate.label(), mode.as_str()),
        None => gate.gate.label().to_owned(),
    }
}

fn badge(outcome: Option<GateOutcome>) -> String {
    match outcome {
        Some(GateOutcome::Pass) => "<span class=\"o pass\">pass</span>".to_owned(),
        Some(GateOutcome::Fail) => "<span class=\"o fail\">fail</span>".to_owned(),
        Some(GateOutcome::NotEvaluable) => "<span class=\"o ne\">not evaluable</span>".to_owned(),
        None => "<span class=\"o nr\">not run</span>".to_owned(),
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "<b>no</b>" }
}

fn ms(value: Option<f64>) -> String {
    value.map(|v| format!("{v:.0} ms")).unwrap_or_default()
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut out = String::from("<ul>");
    for item in items {
        let _ = write!(out, "<li>{}</li>", esc(item));
    }
    out.push_str("</ul>");
    out
}

/// Escapes text for HTML content and attribute values.
pub(crate) fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The CSP source expression of an inline style: `sha256-<base64 of the SHA-256>`.
pub(crate) mod base64_sha {
    use sha2::{Digest as _, Sha256};

    pub fn style_hash(style: &str) -> String {
        format!("sha256-{}", base64(&Sha256::digest(style.as_bytes())))
    }

    fn base64(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b = [
                chunk.first().copied().unwrap_or(0),
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    let index = (n >> (18 - 6 * i)) & 63;
                    out.push(char::from(ALPHABET[index as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn encodes_like_the_standard_alphabet() {
            assert_eq!(super::base64(b"Man"), "TWFu");
            assert_eq!(super::base64(b"Ma"), "TWE=");
            assert_eq!(super::base64(b"M"), "TQ==");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::gates::{GateId, RUN_SCORECARD_VERSION, StepScore, ToolIdentity, WorkbookIdentity};

    #[test]
    fn undecided_outline_page_points_to_the_reasons() {
        let mut card = card();
        card.result = RunResult::PassedNotFullyEvaluated;
        card.unevaluated = vec![crate::score::tests::undecided_outline()];
        let text = render(&card);
        let line = text
            .lines()
            .find(|line| line.contains("paintedOutlineUndecided"))
            .unwrap();
        assert!(
            line.contains("): the painted outline is undecided; see the reasons in G4a"),
            "{line}"
        );
        assert!(!text.contains("for want of an input"));
    }

    fn card() -> RunScorecard {
        RunScorecard {
            version: RUN_SCORECARD_VERSION,
            captured_at: None,
            tool: ToolIdentity {
                version: "0.1.0".into(),
                commit: "abc".into(),
            },
            packages: None,
            source: ScorecardSource::Tableau {
                workbook: Box::new(WorkbookIdentity {
                    file: "<demo>.twbx".into(),
                    sha256: "00".into(),
                    view_url: "https://example.test/views/demo?a=1&b=2".into(),
                    capture_sha256: None,
                    evidence_sha256: None,
                    capture: None,
                    evidence: None,
                    sample: None,
                }),
            },
            app: None,
            passed: false,
            result: RunResult::Failed,
            fixture_only: false,
            fixture_plan: None,
            unevaluated: vec![],
            failures: vec!["G4a (live) fails for <Sheet 1>".into()],
            failed_checks: vec![],
            accepted_deviations: None,
            tokens: 0,
            model_print: None,
            rules: std::collections::BTreeMap::new(),
            gates: vec![GateCard {
                gate: GateId::G5,
                mode: None,
                outcome: Some(GateOutcome::NotEvaluable),
                reason: Some("not the deployed path".into()),
                passing: None,
                accepted: None,
                report: Some("reports/g5.json".into()),
                coverage: None,
            }],
            dashboards: vec![],
            worksheets: vec![],
            unheld_dates: vec![],
            speed: None,
            deploy: None,
            fleet: None,
            items: Default::default(),
            steps: vec![StepScore {
                step: "data".into(),
                status: StepStatus::Skipped,
                seconds: 1.0,
                detail: None,
                pages: Vec::new(),
                carried: None,
            }],
            placeholders: std::collections::BTreeMap::new(),
            omissions: std::collections::BTreeMap::new(),
            migrated: None,
            diagnostics: std::collections::BTreeMap::new(),
            artifacts: std::collections::BTreeMap::new(),
        }
    }

    #[test]
    fn an_accepted_failure_shows_as_failed_accepted_never_as_a_pass() {
        use rfm_ir::gates::{
            Acceptance, AcceptedDeviations, DeviationEntry, FailedCheck, InvalidDeviation, Tally,
        };
        let mut card = card();
        card.result = RunResult::PassedWithAcceptedDeviations;
        card.failures.clear();
        card.gates[0].outcome = Some(GateOutcome::Fail);
        card.gates[0].accepted = Some(Tally { pass: 1, of: 1 });
        card.failed_checks = vec![FailedCheck {
            gate: GateId::G5,
            mode: None,
            subject: "<Board>".into(),
            check: "idleLoad".into(),
            message: "14,878 ms over the 5,000 ms ceiling".into(),
            accepted: Some(Acceptance {
                reason: "the platform's cold start".into(),
                accepted_by: "A. Person".into(),
            }),
        }];
        card.accepted_deviations = Some(AcceptedDeviations {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: "main".into(),
            commit: Some("abc".into()),
            entries: 3,
            matched: 1,
            stale: vec![DeviationEntry {
                gate: "g4b".into(),
                mode: Some("live".into()),
                subject: "Board/Zone".into(),
                check: "overlap".into(),
                cause: None,
                reason: "r".into(),
                accepted_by: "B".into(),
            }],
            unused: vec![DeviationEntry {
                gate: "g5".into(),
                mode: None,
                subject: "<Board>".into(),
                check: "warmCeiling".into(),
                cause: None,
                reason: "r".into(),
                accepted_by: "C".into(),
            }],
            invalid: vec![InvalidDeviation {
                entry: 3,
                message: "acceptedBy is empty".into(),
            }],
            error: None,
        });
        let page = render(&card);
        assert!(
            page.contains("Passed with accepted deviations: not a pass"),
            "{page}"
        );
        assert!(!page.contains("verdict pass"));
        assert!(page.contains("fail, accepted"));
        assert!(page.contains("the platform&#39;s cold start") && page.contains("A. Person"));
        assert!(page.contains("stale</span>") && page.contains("invalid</span> entry 3"));
        assert!(page.contains("unused</span> g5 &lt;Board&gt; <code>warmCeiling</code>"));
    }

    #[test]
    fn the_page_is_self_contained_escaped_and_pins_its_style() {
        let page = render(&card());
        assert!(page.contains("&lt;demo&gt;.twbx"));
        assert!(page.contains("a=1&amp;b=2"));
        assert!(page.contains("&lt;Sheet 1&gt;"));
        assert!(!page.contains("<script"));
        assert!(!page.contains("src=") && !page.contains("href="));
        assert!(page.contains(&format!("style-src '{}'", base64_sha::style_hash(STYLE))));
        assert!(page.contains("not the deployed path"));
        assert_eq!(page.matches("<style>").count(), 1);
    }

    #[test]
    fn the_page_says_which_charts_are_from_captured_rows_alone() {
        let chart = |name: &str, dax: bool, g4a: &str| {
            serde_json::json!({
                "worksheet": name, "planned": dax, "dax": dax, "component": name,
                "layer": "grammar", "g4aFixture": g4a,
                "tooltips": {"status": "switchedOff", "compared": 0, "agreeing": 0,
                             "differing": 0, "hovered": 1, "zones": [format!("Page/{name}")]},
            })
        };
        let mut card = card();
        assert!(!render(&card).contains("captured rows"));
        card.worksheets = serde_json::from_value(serde_json::json!([
            chart("Sales", true, "pass"),
            chart("Levels", false, "fail"),
        ]))
        .unwrap();
        let page = render(&card);
        for said in [
            "</tbody></table>\n<p>charts with a query: 1 (G4a on fixtures: pass 1)</p>\n\
             <p>charts from captured rows alone: 1 (G4a on fixtures: fail 1); failed checks in \
             their places: none; the finished app shows a notice in place of each</p>\n",
            "<td>Sales (grammar), with a query</td>",
            "<td>Levels (grammar), from captured rows alone</td>",
        ] {
            assert!(page.contains(said), "{said}\n{page}");
        }
    }

    #[test]
    fn the_speed_section_shows_tableau_both_ways_the_separate_costs_and_every_path() {
        use rfm_ir::gates::{G5IdleLoad, SpeedDashboard, SpeedPath, SpeedSeparate, SpeedSummary};
        let dashboard = |cold: f64| SpeedDashboard {
            dashboard: "<Board>".into(),
            runs: 10,
            cold_median_ms: Some(cold),
            warm_median_ms: Some(cold - 100.0),
            warm_max_ms: Some(cold),
            tableau_ms: Some(1579.0),
            tableau_warm_ms: Some(987.0),
            cold: None,
            warm: Some(SpeedTail {
                min_ms: Some(cold - 200.0),
                median_ms: Some(cold - 100.0),
                p90_ms: Some(cold + 1834.0),
                max_ms: Some(cold + 3965.0),
            }),
            tableau_cold: None,
            tableau_warm: Some(SpeedTail {
                min_ms: Some(800.0),
                median_ms: Some(987.0),
                p90_ms: Some(1001.0),
                max_ms: Some(1002.0),
            }),
        };
        let path = |name: &str, cold: f64| SpeedPath {
            path: name.into(),
            report: format!("reports/{name}.json"),
            outcome: GateOutcome::NotEvaluable,
            indicative: Some(GateOutcome::Fail),
            floor_ms: Some(400.0),
            dashboards: vec![dashboard(cold)],
            idle: None,
        };
        let mut card = card();
        card.speed = Some(SpeedSummary {
            path: "deployedBundle".into(),
            limits: vec![],
            indicative: Some(GateOutcome::Fail),
            dashboards: vec![dashboard(2345.0)],
            floor_ms: Some(400.0),
            queries: vec![],
            throttled: vec![],
            separate: vec![SpeedSeparate {
                what: "session exchange".into(),
                median_ms: Some(463.0),
                note: "once per <sign-in>".into(),
            }],
            idle: Some(G5IdleLoad {
                dashboard: "<Board>".into(),
                idle_seconds: 361.0,
                load_ms: Some(10432.0),
                slowest_query_ms: Some(9876.0),
                within_ceiling: Some(false),
                failure: None,
            }),
            paths: vec![
                path("validationEndpoint", 1479.0),
                path("deployedBundle", 2345.0),
            ],
        });
        let page = render(&card);
        assert!(page.contains("<td>Tableau</td><td>warm</td>") && page.contains("987 ms"));
        assert!(page.contains("1002 ms"), "Tableau's slowest warm load");
        assert!(
            page.contains("4179 ms / 6310 ms"),
            "the app's warm tail on every path"
        );
        assert!(page.contains("idle 361 s") && page.contains("10432 ms"));
        assert!(page.contains("within the warm ceiling: no"));
        assert!(page.contains("session exchange") && page.contains("once per &lt;sign-in&gt;"));
        assert!(page.contains("reports/validationEndpoint.json") && page.contains("1479 ms"));
    }

    #[test]
    fn a_gate_shows_how_much_of_it_was_checked_and_a_dashboard_its_unchecked_zones() {
        use rfm_ir::gates::{Coverage, DashboardScore};
        let mut card = card();
        card.gates[0].coverage = Some(Coverage {
            unchecked_zones: Some(2),
            not_evaluable: [("dataNotCaptured".to_owned(), 3)].into(),
            issues: [("headers".to_owned(), 1)].into(),
            ..Coverage::default()
        });
        card.gates.push(card.gates[0].clone());
        card.gates[1].coverage = Some(Coverage {
            scenarios: Some(rfm_ir::gates::Tally { pass: 2, of: 3 }),
            not_evaluable: [("atSavedState".to_owned(), 1)].into(),
            ..Coverage::default()
        });
        card.dashboards.push(DashboardScore {
            dashboard: "Board".into(),
            zones: 9,
            placeholders: vec![],
            omissions: vec![],
            g4b_fixture: Some(GateOutcome::Pass),
            g4b_live: Some(GateOutcome::Pass),
            g4c_fixture: None,
            g4c_live: None,
            unchecked_zones: [("live".to_owned(), 2)].into(),
            header_issues: [("fixture".to_owned(), 1)].into(),
        });
        card.dashboards.push(DashboardScore {
            dashboard: "Clean".into(),
            zones: 3,
            placeholders: vec![],
            omissions: vec![],
            g4b_fixture: Some(GateOutcome::Pass),
            g4b_live: None,
            g4c_fixture: None,
            g4c_live: None,
            unchecked_zones: std::collections::BTreeMap::new(),
            header_issues: std::collections::BTreeMap::new(),
        });
        let page = render(&card);
        assert!(
            page.contains("unchecked zones: 2; not checked: dataNotCaptured 3; issues: headers 1")
        );
        assert!(page.contains("scenarios passing: 2 of 3; not checked: atSavedState 1"));
        assert!(page.contains("<td>live 2</td><td>fixture 1</td>"));
        assert!(page.contains("<td>none</td><td>none</td>"));
    }
}
