//! Scenarios: the dashboard states the oracle captures, as lists of steps.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{NativeValue, Point};

/// The id of the scenario that applies no step: the view as it opens.
pub const DEFAULT_SCENARIO_ID: &str = "default";

/// The start of the refusal of a selection step whose capture reports no mark selected on its
/// worksheet (followed by the worksheet's name): a capture taken before steps' effects were
/// recorded, or one whose step neither held a mark nor changed a parameter. Retaking the capture
/// can settle it, so the run asks for that by this text.
pub const NO_MARK_SELECTED: &str = "the capture reports no mark selected on";

/// One fully specified dashboard state: the view as it opens, reset to its original state, then
/// the steps applied in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scenario {
    /// Identifier, unique within a capture: ASCII letters, digits, `.`, `_` and `-`, 1 to 64
    /// characters (see [`Scenario::is_valid_id`]).
    pub id: String,
    /// The steps, applied in order after the reset. Empty for the default scenario.
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl Scenario {
    /// The default scenario: no steps.
    #[must_use]
    pub fn default_state() -> Self {
        Self {
            id: DEFAULT_SCENARIO_ID.to_owned(),
            steps: Vec::new(),
        }
    }

    /// Whether `id` is a valid scenario id: 1 to 64 ASCII letters, digits, `.`, `_` or `-`.
    #[must_use]
    pub fn is_valid_id(id: &str) -> bool {
        (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    }
}

/// One interaction, applied through Tableau's Embedding API.
///
/// Worksheets are looked up by name on the sheet that is active when the step runs (for a story,
/// the sheet of the active story point). Field names are Tableau's field captions as they appear
/// in summary data columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Step {
    /// Make a published sheet the active sheet.
    ActivateSheet {
        /// Name of the published sheet.
        sheet: String,
    },
    /// Change a parameter's value. Verified afterwards: the parameter must report the new value.
    SetParameter {
        /// Parameter name.
        name: String,
        /// The new value, native (for example `2022`) or as a string Tableau accepts.
        value: NativeValue,
    },
    /// Select the marks whose `field` has one of `values`. Tableau matches each value against
    /// the text it shows for the field's members (an alias, a month name), not their native
    /// values. Verified afterwards: at least one mark must be selected (or a parameter action
    /// must have taken the selection), and every value must match a selected mark.
    SelectMarks {
        /// Worksheet on the active sheet.
        worksheet: String,
        /// Field caption.
        field: String,
        /// Values to match.
        values: Vec<NativeValue>,
        /// How the selection combines with the current one.
        #[serde(default)]
        mode: SelectionMode,
    },
    /// Select one mark by clicking it in the page, as a viewer does, instead of through the
    /// Embedding API (whose selection calls cannot select a mark by a null value). The click
    /// replaces the current selection. Verified afterwards: Tableau must report a selection of
    /// one mark on `worksheet` (one on each marks layer, for a chart with several axes), which
    /// for [`ClickTarget::Values`] holds those values.
    SelectByClick {
        /// Worksheet on the active sheet.
        worksheet: String,
        /// The mark to click.
        mark: ClickTarget,
    },
    /// Clear the selection on a worksheet.
    ClearSelection {
        /// Worksheet on the active sheet.
        worksheet: String,
    },
    /// Apply a categorical filter.
    ApplyCategoricalFilter {
        /// Worksheet on the active sheet.
        worksheet: String,
        /// Field caption.
        field: String,
        /// Values to keep (or to exclude, with `exclude`).
        values: Vec<NativeValue>,
        /// How the values combine with the current filter.
        #[serde(default)]
        mode: FilterUpdateMode,
        /// Exclude the values instead of keeping them.
        #[serde(default)]
        exclude: bool,
    },
    /// Clear a filter on a field.
    ClearFilter {
        /// Worksheet on the active sheet.
        worksheet: String,
        /// Field caption.
        field: String,
    },
    /// Apply a range filter to a quantitative or date field.
    ApplyRangeFilter {
        /// Worksheet on the active sheet.
        worksheet: String,
        /// Field caption.
        field: String,
        /// Lower bound, inclusive.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<NativeValue>,
        /// Upper bound, inclusive.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<NativeValue>,
        /// Which null values to keep.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        null_option: Option<RangeNullOption>,
    },
    /// Apply a relative-date filter to a date field, as a viewer's relative-date control does
    /// (`Last 3 months`, `Year to date`). Verified afterwards: the worksheet must report a
    /// relative-date filter on `field` with this period and range (and `rangeN`).
    ApplyRelativeDateFilter {
        /// Worksheet on the active sheet.
        worksheet: String,
        /// Field caption.
        field: String,
        /// The unit of the range.
        period: DatePeriod,
        /// Which periods the filter keeps, counted from the anchor.
        range: DateRange,
        /// How many periods, for [`DateRange::LastN`] and [`DateRange::NextN`] only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_n: Option<i32>,
        /// The date the range is counted from; Tableau's default (today) when absent. A date
        /// inside the data pins the filtered rows independently of when the capture is taken.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_date: Option<NativeValue>,
    },
    /// Press a button that shows or hides a zone of the dashboard on screen: one click on the
    /// middle of the button's zone, as a viewer makes it (the Embedding API has no call for it,
    /// and does not say which zone a button shows or hides, so the step names both). Verified on
    /// the page, before and after: `zone` must first be the other way, and then as `shown` says. The
    /// Embedding API must list the zone; its flag does not decide: it can stay as it was when the
    /// sheet was opened.
    /// For captures only: a replay of the app refuses the step.
    PressButton {
        /// The button's zone: its object id on the dashboard.
        button: i64,
        /// The zone the press shows or hides: its object id on the dashboard.
        zone: i64,
        /// Whether the press shows the zone (`true`) or hides it.
        shown: bool,
    },
}

impl Step {
    /// The operation name, as in the `op` field.
    #[must_use]
    pub const fn op(&self) -> &'static str {
        match self {
            Self::ActivateSheet { .. } => "activateSheet",
            Self::SetParameter { .. } => "setParameter",
            Self::SelectMarks { .. } => "selectMarks",
            Self::SelectByClick { .. } => "selectByClick",
            Self::ClearSelection { .. } => "clearSelection",
            Self::ApplyCategoricalFilter { .. } => "applyCategoricalFilter",
            Self::ClearFilter { .. } => "clearFilter",
            Self::ApplyRangeFilter { .. } => "applyRangeFilter",
            Self::ApplyRelativeDateFilter { .. } => "applyRelativeDateFilter",
            Self::PressButton { .. } => "pressButton",
        }
    }
}

/// The unit of a relative-date filter's range (Tableau's `PeriodType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DatePeriod {
    /// Years.
    Years,
    /// Quarters.
    Quarters,
    /// Months.
    Months,
    /// Weeks.
    Weeks,
    /// Days.
    Days,
    /// Hours.
    Hours,
    /// Minutes.
    Minutes,
    /// Seconds.
    Seconds,
}

/// Which periods a relative-date filter keeps (Tableau's `DateRangeType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DateRange {
    /// The period before the anchor's.
    Last,
    /// The `rangeN` periods up to and including the anchor's.
    LastN,
    /// The period after the anchor's.
    Next,
    /// The `rangeN` periods from the anchor's on.
    NextN,
    /// The anchor's period.
    Current,
    /// The anchor's period up to the anchor.
    ToDate,
}

impl DateRange {
    /// Whether the range counts periods (`rangeN`).
    #[must_use]
    pub const fn counts(self) -> bool {
        matches!(self, Self::LastN | Self::NextN)
    }
}

/// Which mark a [`Step::SelectByClick`] clicks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ClickTarget {
    /// The mark whose fields hold these values (field caption to value; `null` is the mark of
    /// Tableau's null member). The harness clicks the marks it finds on the worksheet's canvas
    /// until Tableau reports this one selected. Fields the worksheet's marks do not carry fail
    /// the step.
    Values(BTreeMap<String, NativeValue>),
    /// A point in CSS pixels from the top-left corner of the worksheet's zone.
    Point(Point),
}

/// How a mark selection combines with the current selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SelectionMode {
    /// Replace the current selection.
    #[default]
    Replace,
    /// Add to the current selection.
    Add,
    /// Remove from the current selection.
    Remove,
}

/// How categorical filter values combine with the current filter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FilterUpdateMode {
    /// Replace the filter's values.
    #[default]
    Replace,
    /// Add the values.
    Add,
    /// Remove the values.
    Remove,
    /// Select every value (the given values are ignored).
    All,
}

/// Which null values a range filter keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RangeNullOption {
    /// Only null values.
    NullValues,
    /// Only non-null values.
    NonNullValues,
    /// Null and non-null values.
    AllValues,
}

impl super::ScenarioCapture {
    /// The parameters the selection step `step` changed when a parameter action took its
    /// selection and Tableau holds no mark: the step's record (`stepEffects`) says it left no
    /// mark selected and names the parameters it changed, and the state after the steps reports
    /// no mark held on its worksheet (and no failure reading it). `None` for any other step, and
    /// for a capture taken before steps' effects were recorded. Such a step is known by its
    /// effect: each parameter at the value the capture reports, no selection.
    #[must_use]
    pub fn taken_by_parameters(&self, step: usize) -> Option<&[String]> {
        let worksheet = match self.steps.get(step)? {
            Step::SelectMarks { worksheet, .. } | Step::SelectByClick { worksheet, .. } => {
                worksheet
            }
            _ => return None,
        };
        let effect = self
            .step_effects
            .iter()
            .find(|e| usize::try_from(e.step).ok() == Some(step))?;
        if effect.selected_marks != 0 || effect.parameters_changed.is_empty() {
            return None;
        }
        let held = self
            .state
            .selections
            .iter()
            .filter(|s| s.worksheet == *worksheet)
            .any(|s| s.failure.is_some() || s.tables.iter().any(|t| !t.rows.is_empty()));
        (!held).then_some(effect.parameters_changed.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steps_use_an_op_tag_and_camel_case_fields() {
        let step = Step::ApplyRangeFilter {
            worksheet: "Sheet A".into(),
            field: "Amount".into(),
            min: Some(NativeValue::Number(1.into())),
            max: None,
            null_option: Some(RangeNullOption::NonNullValues),
        };
        let json = serde_json::to_value(&step).unwrap();
        assert_eq!(
            json,
            json!({ "op": "applyRangeFilter", "worksheet": "Sheet A", "field": "Amount",
                    "min": 1, "nullOption": "nonNullValues" })
        );
        assert_eq!(serde_json::from_value::<Step>(json).unwrap(), step);
        assert_eq!(step.op(), "applyRangeFilter");
    }

    #[test]
    fn step_defaults_apply_and_unknown_fields_are_rejected() {
        let step: Step = serde_json::from_value(
            json!({ "op": "selectMarks", "worksheet": "W", "field": "F", "values": ["x"] }),
        )
        .unwrap();
        assert!(matches!(
            step,
            Step::SelectMarks {
                mode: SelectionMode::Replace,
                ..
            }
        ));
        assert!(
            serde_json::from_value::<Step>(
                json!({ "op": "clearSelection", "worksheet": "W", "extra": 1 })
            )
            .is_err()
        );
        assert!(serde_json::from_value::<Step>(json!({ "op": "explode" })).is_err());
    }

    #[test]
    fn a_click_names_its_mark_by_values_or_by_point() {
        let json = json!({ "op": "selectByClick", "worksheet": "W",
                           "mark": { "values": { "Region": null, "Year": 2024 } } });
        let step: Step = serde_json::from_value(json.clone()).unwrap();
        let Step::SelectByClick {
            mark: ClickTarget::Values(values),
            ..
        } = &step
        else {
            panic!("{step:?}");
        };
        assert_eq!(values["Region"], NativeValue::Null);
        assert_eq!(serde_json::to_value(&step).unwrap(), json);
        let point: Step = serde_json::from_value(
            json!({ "op": "selectByClick", "worksheet": "W", "mark": { "point": { "x": 4, "y": 5.5 } } }),
        )
        .unwrap();
        assert_eq!(
            point,
            Step::SelectByClick {
                worksheet: "W".into(),
                mark: ClickTarget::Point(Point { x: 4.0, y: 5.5 }),
            }
        );
        assert!(
            serde_json::from_value::<Step>(
                json!({ "op": "selectByClick", "worksheet": "W", "mark": { "index": 3 } })
            )
            .is_err()
        );
    }

    #[test]
    fn scenario_ids_are_validated() {
        for good in ["default", "a", "year-2022", "p_1.v2"] {
            assert!(Scenario::is_valid_id(good), "{good}");
        }
        for bad in ["", "has space", "slash/", "é", &"x".repeat(65)] {
            assert!(!Scenario::is_valid_id(bad), "{bad}");
        }
    }
}
