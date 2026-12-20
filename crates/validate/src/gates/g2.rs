//! Gate G2 (formats): the library's formatter, given each field's format as the generated app
//! carries it, reproduces the string Tableau wrote for every cell of the capture's summary data
//! (see [`rfm_ir::gates::G2Report`]).
//!
//! The formatter is the library's TypeScript, and what is checked is the app's own query modules
//! with the library the app installs, so the check runs in Node: the assembler's `formats`
//! command imports each `queries/<name>.ts`, formats every captured cell with the field's format
//! and compares it with Tableau's string; given Tableau's rendered view, it checks the values of
//! the marks the view hovered against the view's text for them as well. This module runs that
//! command and reads its summary.

use std::path::PathBuf;

use rfm_ir::gates::{AppNotEvaluable, AppNotEvaluableReason, G2Report, G2Worksheet, GateOutcome};
use serde::Deserialize;

use super::toolchain::{NodeToolchain, run_captured};

/// What the check needs.
#[derive(Debug, Clone)]
pub struct G2Options {
    /// Node.
    pub toolchain: NodeToolchain,
    /// The assembler's command line script (`rfm-assembler`).
    pub assembler: PathBuf,
    /// The app's assembly input (`app-input.json`): which sheet reads which query, each field's
    /// formats, and what the assembler writes, to tell a module changed by hand.
    pub input: PathBuf,
    /// The generated app's root, inside an installed workspace (the modules import the library).
    pub app: PathBuf,
    /// The oracle capture: Tableau's summary data, each cell's value with its formatted string.
    pub capture: PathBuf,
    /// Tableau's rendered view (`oracle evidence`), when there is one: the text it shows for the
    /// values of the marks it hovered.
    pub evidence: Option<PathBuf>,
}

/// The assembler's summary.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    cells: usize,
    agree: usize,
    not_evaluable: usize,
    #[serde(default)]
    mark_values: usize,
    #[serde(default)]
    mark_agree: usize,
    #[serde(default)]
    mark_not_evaluable: usize,
    #[serde(default)]
    marks_not_evaluable: Option<String>,
    worksheets: Vec<G2Worksheet>,
}

/// Runs the check.
#[must_use]
pub fn run(options: &G2Options) -> G2Report {
    if !options.capture.is_file() {
        return not_evaluable(
            AppNotEvaluableReason::NoReference,
            format!("no capture at {}", options.capture.display()),
        );
    }
    let mut command = options.toolchain.script(&options.assembler);
    command
        .arg("formats")
        .arg(&options.input)
        .arg("--app")
        .arg(&options.app)
        .arg("--capture")
        .arg(&options.capture);
    if let Some(evidence) = options.evidence.as_ref().filter(|p| p.is_file()) {
        command.arg("--evidence").arg(evidence);
    }
    let output = match run_captured(command) {
        Ok(output) => output,
        Err(error) => {
            return not_evaluable(
                AppNotEvaluableReason::NoRender,
                format!("cannot run the assembler's format check: {error}"),
            );
        }
    };
    // Exit 1 is a difference, reported in the summary; 2 is a usage or input error.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return not_evaluable(
            AppNotEvaluableReason::NoRender,
            format!(
                "the assembler's format check failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        );
    }
    match serde_json::from_slice::<Summary>(&output.stdout) {
        Ok(summary) => report(summary),
        Err(error) => not_evaluable(
            AppNotEvaluableReason::NoRender,
            format!("cannot read the assembler's format summary: {error}"),
        ),
    }
}

fn report(summary: Summary) -> G2Report {
    G2Report {
        outcome: G2Report::outcome_of(summary.cells, summary.agree, &summary.worksheets),
        cells: summary.cells,
        agree: summary.agree,
        not_evaluable_cells: summary.not_evaluable,
        mark_values: summary.mark_values,
        mark_agree: summary.mark_agree,
        mark_not_evaluable: summary.mark_not_evaluable,
        marks_not_evaluable: summary.marks_not_evaluable,
        not_evaluable: None,
        worksheets: summary.worksheets,
    }
}

fn not_evaluable(reason: AppNotEvaluableReason, message: String) -> G2Report {
    G2Report {
        outcome: GateOutcome::NotEvaluable,
        cells: 0,
        agree: 0,
        not_evaluable_cells: 0,
        mark_values: 0,
        mark_agree: 0,
        mark_not_evaluable: 0,
        marks_not_evaluable: None,
        not_evaluable: Some(AppNotEvaluable { reason, message }),
        worksheets: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Summary, report};
    use rfm_ir::gates::GateOutcome;

    fn summary(json: &str) -> Summary {
        serde_json::from_str(json).expect("summary")
    }

    #[test]
    fn a_cell_written_otherwise_fails_and_names_the_field() {
        let r = report(summary(
            r##"{"cells":3,"agree":2,"notEvaluable":4,"worksheets":[
              {"worksheet":"Sheet 1","query":"q","fields":[
                {"field":"SUM(Amount)","tableauId":"[ds].[sum:Amount:qk]","key":"amount","format":"c\"$\"#,##0,.0K","source":"module","changedByHand":true,
                 "cells":3,"agree":2,"differences":[{"value":715800,"expected":"$715.8K","got":"$0.7M"}]},
                {"field":"Region","tableauId":"[ds].[none:Region:nk]","key":"region","source":"automatic","cells":0,"agree":0,
                 "notEvaluable":"automatic"}]},
              {"worksheet":"Hidden","fields":[],"failure":"the app has no sheet for the worksheet"}]}"##,
        ));
        assert_eq!(r.outcome, GateOutcome::Fail);
        assert_eq!(r.not_evaluable_cells, 4);
        let failures: Vec<_> = r.failures().collect();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].0, "Sheet 1");
        assert!(
            failures[0].1.contains("`$0.7M` for Tableau's `$715.8K`"),
            "{}",
            failures[0].1
        );
        assert!(
            failures[0].1.contains("changed by hand"),
            "{}",
            failures[0].1
        );
    }

    #[test]
    fn every_cell_agreeing_passes_and_nothing_checked_is_not_evaluable() {
        let pass = report(summary(
            r#"{"cells":2,"agree":2,"notEvaluable":0,"worksheets":[{"worksheet":"S","query":"q","fields":[
              {"field":"F","tableauId":"[ds].[sum:F:qk]","source":"library","cells":2,"agree":2}]}]}"#,
        ));
        assert_eq!(pass.outcome, GateOutcome::Pass);
        let none = report(summary(
            r#"{"cells":0,"agree":0,"notEvaluable":5,"worksheets":[]}"#,
        ));
        assert_eq!(none.outcome, GateOutcome::NotEvaluable);
        let unreadable = report(summary(
            r#"{"cells":0,"agree":0,"notEvaluable":0,"worksheets":[{"worksheet":"S","query":"q","fields":[],"failure":"cannot load"}]}"#,
        ));
        assert_eq!(unreadable.outcome, GateOutcome::Fail);
    }

    #[test]
    fn a_hovered_value_written_otherwise_fails_and_alone_makes_the_gate_evaluable() {
        let r = report(summary(
            r#"{"cells":0,"agree":0,"notEvaluable":2,"markValues":2,"markAgree":1,"markNotEvaluable":1,"worksheets":[
              {"worksheet":"S","query":"q","fields":[],"marks":[
                {"field":"AGG(Diff)","key":"diff","source":"module","values":1,"agree":0,
                 "differences":[{"value":-38412.05,"expected":"-38K","got":"38,412-,K"}],"notEvaluableValues":0},
                {"field":"SUM(Amount)","key":"amount","source":"automatic","values":1,"agree":1,"notEvaluableValues":1,
                 "notEvaluable":"raw"}]}]}"#,
        ));
        assert_eq!(r.outcome, GateOutcome::Fail);
        assert_eq!(
            (r.mark_values, r.mark_agree, r.mark_not_evaluable),
            (2, 1, 1)
        );
        let failures: Vec<_> = r.failures().collect();
        assert_eq!(failures.len(), 1);
        assert!(
            failures[0].1.contains("`38,412-,K` for Tableau's `-38K`"),
            "{}",
            failures[0].1
        );
        assert!(!r.worksheets[0].passes());
        let agreeing = report(summary(
            r#"{"cells":0,"agree":0,"notEvaluable":0,"markValues":1,"markAgree":1,"worksheets":[
              {"worksheet":"S","query":"q","fields":[],"marks":[
                {"field":"F","source":"automatic","values":1,"agree":1}]}]}"#,
        ));
        assert_eq!(agreeing.outcome, GateOutcome::Pass);
    }
}
