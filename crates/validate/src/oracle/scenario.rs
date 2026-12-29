//! Scenario files and scenario list validation.

use std::collections::BTreeSet;

use rfm_ir::oracle::{DEFAULT_SCENARIO_ID, Scenario, Step};
use serde::{Deserialize, Serialize};

use super::OracleError;

/// A scenario file: `{ "scenarios": [ { "id": "...", "steps": [ ... ] } ] }`.
///
/// Steps use the [`rfm_ir::oracle::Step`] format, for example
/// `{ "op": "setParameter", "name": "Year", "value": 2022 }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioFile {
    /// The scenarios, in order.
    pub scenarios: Vec<Scenario>,
}

/// Parses a scenario file and checks the scenario list.
///
/// # Errors
///
/// Returns [`OracleError::Scenarios`] when the text is not a valid scenario file, an id is
/// invalid or repeated, or the default scenario has steps.
pub fn parse_scenarios(text: &str) -> Result<Vec<Scenario>, OracleError> {
    let file: ScenarioFile =
        serde_json::from_str(text).map_err(|error| OracleError::Scenarios(error.to_string()))?;
    normalize(&file.scenarios)?;
    Ok(file.scenarios)
}

/// The scenarios to capture: the default scenario first (added when absent), then the others in
/// order.
pub(crate) fn normalize(scenarios: &[Scenario]) -> Result<Vec<Scenario>, OracleError> {
    let mut seen = BTreeSet::new();
    for (index, scenario) in scenarios.iter().enumerate() {
        if !Scenario::is_valid_id(&scenario.id) {
            return Err(OracleError::Scenarios(format!(
                "scenario {index}: invalid id `{}` (use 1 to 64 ASCII letters, digits, `.`, `_` or `-`)",
                scenario.id
            )));
        }
        if !seen.insert(scenario.id.as_str()) {
            return Err(OracleError::Scenarios(format!(
                "scenario id `{}` is used twice",
                scenario.id
            )));
        }
        for (step_index, step) in scenario.steps.iter().enumerate() {
            if let Step::ApplyRelativeDateFilter { range, range_n, .. } = step {
                let problem = match (range.counts(), range_n) {
                    (true, None) => Some("needs `rangeN`"),
                    (true, Some(n)) if *n < 1 => Some("needs a `rangeN` of at least 1"),
                    (false, Some(_)) => Some("takes `rangeN` only with `lastN` or `nextN`"),
                    _ => None,
                };
                if let Some(problem) = problem {
                    return Err(OracleError::Scenarios(format!(
                        "scenario `{}`, step {step_index}: a relative-date filter of range \
                         `{range:?}` {problem}",
                        scenario.id
                    )));
                }
            }
        }
        if scenario.id == DEFAULT_SCENARIO_ID {
            if !scenario.steps.is_empty() {
                return Err(OracleError::Scenarios(format!(
                    "the `{DEFAULT_SCENARIO_ID}` scenario cannot have steps"
                )));
            }
            if index != 0 {
                return Err(OracleError::Scenarios(format!(
                    "the `{DEFAULT_SCENARIO_ID}` scenario must come first"
                )));
            }
        }
    }
    let mut out = Vec::with_capacity(scenarios.len() + 1);
    if scenarios
        .first()
        .is_none_or(|first| first.id != DEFAULT_SCENARIO_ID)
    {
        out.push(Scenario::default_state());
    }
    out.extend(scenarios.iter().cloned());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use rfm_ir::oracle::{DatePeriod, DateRange, NativeValue, SelectionMode, Step};

    use super::*;

    fn error(text: &str) -> String {
        match parse_scenarios(text) {
            Err(OracleError::Scenarios(message)) => message,
            other => panic!("expected a scenario error, got {other:?}"),
        }
    }

    #[test]
    fn parses_every_step_kind() {
        let scenarios = parse_scenarios(
            r#"{ "scenarios": [
                { "id": "pick-region", "steps": [
                    { "op": "activateSheet", "sheet": "Overview" },
                    { "op": "setParameter", "name": "Top N", "value": 5 },
                    { "op": "selectMarks", "worksheet": "Map", "field": "Region", "values": ["East"] },
                    { "op": "clearSelection", "worksheet": "Map" },
                    { "op": "applyCategoricalFilter", "worksheet": "Bars", "field": "Segment",
                      "values": ["A", "B"], "mode": "add", "exclude": true },
                    { "op": "clearFilter", "worksheet": "Bars", "field": "Segment" },
                    { "op": "applyRangeFilter", "worksheet": "Bars", "field": "Day",
                      "min": { "date": "2020-01-01" }, "nullOption": "nonNullValues" },
                    { "op": "applyRelativeDateFilter", "worksheet": "Bars", "field": "Day",
                      "period": "months", "range": "lastN", "rangeN": 3,
                      "anchorDate": { "date": "2020-06-30" } },
                    { "op": "pressButton", "button": 17, "zone": 21, "shown": true }
                ] },
                { "id": "empty" }
            ] }"#,
        )
        .unwrap();
        assert_eq!(scenarios.len(), 2);
        assert_eq!(scenarios[0].steps.len(), 9);
        assert!(matches!(
            &scenarios[0].steps[7],
            Step::ApplyRelativeDateFilter {
                period: DatePeriod::Months,
                range: DateRange::LastN,
                range_n: Some(3),
                anchor_date: Some(_),
                ..
            }
        ));
        assert!(matches!(
            &scenarios[0].steps[2],
            Step::SelectMarks { mode: SelectionMode::Replace, values, .. }
                if values == &[NativeValue::String("East".into())]
        ));
        let press = &scenarios[0].steps[8];
        assert_eq!(press.op(), "pressButton");
        assert_eq!(
            *press,
            Step::PressButton {
                button: 17,
                zone: 21,
                shown: true
            }
        );
        assert!(scenarios[1].steps.is_empty());
    }

    #[test]
    fn rejects_malformed_button_presses() {
        for (fields, wanted) in [
            (r#""button": 17, "zone": 21"#, "missing field `shown`"),
            (r#""zone": 21, "shown": false"#, "missing field `button`"),
            (r#""button": 17, "shown": true"#, "missing field `zone`"),
            (
                r#""button": 17, "zone": 21, "shown": true, "extra": 0"#,
                "unknown field `extra`",
            ),
            (
                r#""button": "17", "zone": 21, "shown": true"#,
                "invalid type",
            ),
        ] {
            let message = error(&format!(
                r#"{{ "scenarios": [{{ "id": "p", "steps": [{{ "op": "pressButton", {fields} }}] }}] }}"#
            ));
            assert!(message.contains(wanted), "{fields}: {message}");
        }
    }

    #[test]
    fn rejects_bad_files() {
        assert!(error("{").contains("EOF"));
        assert!(error(r#"{ "scenarios": [], "extra": 1 }"#).contains("extra"));
        assert!(
            error(r#"{ "scenarios": [{ "id": "x", "steps": [{ "op": "explode" }] }] }"#)
                .contains("explode")
        );
        assert!(
            error(r#"{ "scenarios": [{ "id": "x", "steps": [{ "op": "clearSelection", "worksheet": "W", "typo": 1 }] }] }"#)
                .contains("typo")
        );
        assert!(error(r#"{ "scenarios": [{ "id": "has space" }] }"#).contains("invalid id"));
        assert!(error(r#"{ "scenarios": [{ "id": "a" }, { "id": "a" }] }"#).contains("twice"));
        assert!(
            error(r#"{ "scenarios": [{ "id": "default", "steps": [{ "op": "clearSelection", "worksheet": "W" }] }] }"#)
                .contains("cannot have steps")
        );
        assert!(
            error(r#"{ "scenarios": [{ "id": "a" }, { "id": "default" }] }"#).contains("first")
        );
        let relative = |range: &str, n: &str| {
            error(&format!(
                r#"{{ "scenarios": [{{ "id": "r", "steps": [{{ "op": "applyRelativeDateFilter",
                    "worksheet": "W", "field": "D", "period": "days", "range": "{range}"{n} }}] }}] }}"#
            ))
        };
        assert!(relative("nextN", "").contains("needs `rangeN`"));
        assert!(relative("lastN", r#", "rangeN": 0"#).contains("at least 1"));
        assert!(relative("toDate", r#", "rangeN": 2"#).contains("only with"));
        assert!(relative("sometime", "").contains("sometime"));
    }

    #[test]
    fn the_default_scenario_comes_first_exactly_once() {
        let ids = |scenarios: &[Scenario]| -> Vec<String> {
            normalize(scenarios)
                .unwrap()
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(ids(&[]), ["default"]);
        let other = Scenario {
            id: "other".into(),
            steps: Vec::new(),
        };
        assert_eq!(ids(std::slice::from_ref(&other)), ["default", "other"]);
        assert_eq!(
            ids(&[Scenario::default_state(), other]),
            ["default", "other"]
        );
    }
}
