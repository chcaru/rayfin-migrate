//! Conformance in the app gates: the generated app's own query modules, and its fused query and
//! request modules, as they are on disk, run through the library's renderer in every state of the
//! workbook's `conformance.json` and compared with the plan's for that state (see
//! [`rfm_ir::gates::ModuleConformanceReport`]).
//!
//! The modules are TypeScript, so the check runs in Node: the assembler's `conformance` command
//! imports each `queries/<name>.ts` with the app's installed library, renders it in each state and
//! compares; a query that reads no input is checked by its `.dax` text. This module runs that
//! command and reads its summary.

use std::path::PathBuf;

use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, GateOutcome, ModuleConformance, ModuleConformanceReport,
};
use serde::Deserialize;

use super::toolchain::{NodeToolchain, run_captured};

/// What the check needs.
#[derive(Debug, Clone)]
pub struct ModulesOptions {
    /// Node.
    pub toolchain: NodeToolchain,
    /// The assembler's command line script (`rfm-assembler`).
    pub assembler: PathBuf,
    /// The app's assembly input (`app-input.json`): which sheet reads which query, and what the
    /// assembler writes for it, to tell a module changed by hand.
    pub input: PathBuf,
    /// The generated app's root, inside an installed workspace (the modules import the library).
    pub app: PathBuf,
    /// The workbook's `conformance.json`, as `migrate data` writes it next to `plan.json`.
    pub cases: PathBuf,
}

/// The assembler's summary.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    states: usize,
    agree: usize,
    not_run: usize,
    /// States left out of every module (past the planner's bounds: not in `conformance.json`).
    #[serde(default)]
    left_out: usize,
    modules: Vec<ModuleConformance>,
}

/// Runs the check.
#[must_use]
pub fn run(options: &ModulesOptions) -> ModuleConformanceReport {
    if !options.cases.is_file() {
        return not_evaluable(
            AppNotEvaluableReason::NoReference,
            format!("no conformance states at {}", options.cases.display()),
        );
    }
    let mut command = options.toolchain.script(&options.assembler);
    command
        .arg("conformance")
        .arg(&options.input)
        .arg("--app")
        .arg(&options.app)
        .arg("--cases")
        .arg(&options.cases);
    let output = match run_captured(command) {
        Ok(output) => output,
        Err(error) => {
            return not_evaluable(
                AppNotEvaluableReason::NoRender,
                format!("cannot run the assembler's conformance check: {error}"),
            );
        }
    };
    // Exit 1 is a difference, reported in the summary; 2 is a usage or input error.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return not_evaluable(
            AppNotEvaluableReason::NoRender,
            format!(
                "the assembler's conformance check failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        );
    }
    match serde_json::from_slice::<Summary>(&output.stdout) {
        Ok(summary) => report(summary),
        Err(error) => not_evaluable(
            AppNotEvaluableReason::NoRender,
            format!("cannot read the assembler's conformance summary: {error}"),
        ),
    }
}

fn report(summary: Summary) -> ModuleConformanceReport {
    ModuleConformanceReport {
        outcome: ModuleConformanceReport::outcome_of(
            summary.states,
            summary.agree,
            &summary.modules,
        ),
        states: summary.states,
        agree: summary.agree,
        not_run: summary.not_run,
        left_out: summary.left_out,
        not_evaluable: None,
        modules: summary.modules,
    }
}

fn not_evaluable(reason: AppNotEvaluableReason, message: String) -> ModuleConformanceReport {
    ModuleConformanceReport {
        outcome: GateOutcome::NotEvaluable,
        states: 0,
        agree: 0,
        not_run: 0,
        left_out: 0,
        not_evaluable: Some(AppNotEvaluable { reason, message }),
        modules: Vec::new(),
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
    fn a_difference_in_a_module_changed_by_hand_fails_and_says_so() {
        let r = report(summary(
            r#"{"states":3,"agree":2,"notRun":1,"modules":[
              {"query":"q","worksheet":"ws:Q","file":"packages/frontend/src/queries/q.ts","changedByHand":true,"states":3,"agree":2,
               "differences":[{"label":"p=2","state":{"p":{"kind":"integer","value":2}},
                 "expected":{"kind":"query","text":"EVALUATE 2"},"got":{"kind":"unserved","check":"module:other","constructs":["x"]}}]},
              {"query":"h","worksheet":"ws:H","file":"packages/frontend/src/queries/h.ts","changedByHand":false,"states":1,"agree":0,"notRun":"the app has no sheet for the worksheet and issues no query for it"}]}"#,
        ));
        assert_eq!(r.outcome, GateOutcome::Fail);
        let failures: Vec<_> = r.failures().collect();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].0, "q");
        assert!(
            failures[0].1.contains("changed by hand"),
            "{}",
            failures[0].1
        );
    }

    #[test]
    fn every_state_agreeing_passes_and_nothing_checked_is_not_evaluable() {
        let pass = report(summary(
            r#"{"states":1,"agree":1,"notRun":0,"modules":[{"query":"q","worksheet":"ws:Q","file":"f","changedByHand":false,"states":1,"agree":1}]}"#,
        ));
        assert_eq!(pass.outcome, GateOutcome::Pass);
        assert_eq!(pass.left_out, 0);
        let left_out = report(summary(
            r#"{"states":1,"agree":1,"notRun":0,"leftOut":4,"modules":[{"query":"q","worksheet":"ws:Q","file":"f","changedByHand":false,"states":1,"agree":1,
              "leftOut":{"states":4,"reason":"the filter size limit is checked once per input, on an earlier worksheet"}}]}"#,
        ));
        assert_eq!(left_out.outcome, GateOutcome::Pass);
        assert_eq!(left_out.left_out, 4);
        assert_eq!(
            left_out.modules[0].left_out.as_ref().map(|l| l.states),
            Some(4)
        );
        let none = report(summary(r#"{"states":0,"agree":0,"notRun":2,"modules":[]}"#));
        assert_eq!(none.outcome, GateOutcome::NotEvaluable);
    }
}
