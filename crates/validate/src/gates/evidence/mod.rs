//! Comparisons of what the app renders against what Tableau rendered (the oracle's evidence
//! capture, [`rfm_ir::oracle::EvidenceCapture`]).
//!
//! Each function compares one kind of evidence. Both sides use the same evidence types: the
//! caller reads the app the way the harness read Tableau (the same structure, from the app's
//! DOM or its screenshot), so a comparison never depends on how either side was produced.
//! Every function returns an [`Outcome`]:
//!
//! - [`Outcome::Pass`]: the app shows what Tableau showed, within the stated tolerances;
//! - [`Outcome::Fail`]: it does not; every [`Difference`] says what, where, expected and actual;
//! - [`Outcome::NotEvaluable`]: there is nothing to compare (Tableau's evidence is absent, or
//!   says too little); never a pass.
//!
//! None of these is wired into a gate yet; `docs/spikes/oracle-evidence.md` states the
//! contracts. [`similarity`] is different: a score for reviewers, never a gate.

pub mod axes;
pub mod colour;
pub mod control;
pub mod legend;
pub mod map;
pub mod order;
pub mod similarity;
pub mod text;
pub mod tooltip;

use rfm_ir::gates::DifferenceDirection;
use serde::Serialize;

/// The result of one comparison.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", content = "detail", rename_all = "camelCase")]
pub enum Outcome {
    /// The app shows what Tableau showed.
    Pass,
    /// The app differs from Tableau; at least one difference.
    Fail(Vec<Difference>),
    /// There is nothing to compare.
    NotEvaluable(NotEvaluable),
}

impl Outcome {
    /// A pass when `differences` is empty, a failure otherwise.
    #[must_use]
    pub fn from_differences(differences: Vec<Difference>) -> Self {
        if differences.is_empty() {
            Self::Pass
        } else {
            Self::Fail(differences)
        }
    }

    /// Whether this is a pass.
    #[must_use]
    pub fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    /// The differences of a failure; empty otherwise.
    #[must_use]
    pub fn differences(&self) -> &[Difference] {
        match self {
            Self::Fail(differences) => differences,
            _ => &[],
        }
    }

    /// A not-evaluable outcome.
    #[must_use]
    pub fn not_evaluable(reason: NotEvaluableReason, message: impl Into<String>) -> Self {
        Self::NotEvaluable(NotEvaluable {
            reason,
            message: message.into(),
        })
    }
}

/// Why a comparison could not be made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotEvaluable {
    /// Machine-readable reason.
    pub reason: NotEvaluableReason,
    /// Human-readable detail.
    pub message: String,
}

/// Machine-readable reasons for [`NotEvaluable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NotEvaluableReason {
    /// Tableau's evidence for this item could not be read (it is absent with a reason).
    EvidenceMissing,
    /// Tableau's evidence holds nothing that can be compared (for example no tooltip appeared
    /// on any hovered mark, or the reader did not recognise the control).
    EvidenceInsufficient,
    /// The item was measured, but the tolerance that would judge it has not yet been approved
    /// from a measured distribution: the message states the measured values, and the item
    /// counts toward no outcome.
    Calibrating,
}

/// One way the app differs from Tableau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Difference {
    /// What differs.
    pub kind: DifferenceKind,
    /// Where, in words a reviewer can follow (for example `line 2, characters 5-11`).
    pub at: String,
    /// What Tableau shows.
    pub expected: String,
    /// What the app shows.
    pub actual: String,
    /// Which side has what differs.
    pub direction: DifferenceDirection,
}

impl Difference {
    pub(crate) fn new(
        kind: DifferenceKind,
        at: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            at: at.into(),
            expected: expected.into(),
            actual: actual.into(),
            direction: DifferenceDirection::Differs,
        }
    }

    /// The difference, on the side that has what the other lacks: when only Tableau has it,
    /// missing from the app; when only the app has it, not in Tableau; else as it was.
    #[must_use]
    pub(crate) const fn sides(mut self, tableau: bool, app: bool) -> Self {
        self.direction = match (tableau, app) {
            (true, false) => DifferenceDirection::MissingFromApp,
            (false, true) => DifferenceDirection::NotInTableau,
            _ => self.direction,
        };
        self
    }
}

/// The kinds of [`Difference`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DifferenceKind {
    /// Shown on one side, hidden on the other.
    Visibility,
    /// The text differs (after whitespace normalisation).
    Text,
    /// A run's font size differs by more than the tolerance.
    FontSize,
    /// A run's weight differs (compared by hundreds: 400 against 700).
    FontWeight,
    /// A run is italic on one side only.
    Italic,
    /// A run is underlined on one side only.
    Underline,
    /// A run's colour differs by more than the tolerance.
    TextColour,
    /// A run's font family differs (only when families are compared).
    FontFamily,
    /// A line's alignment differs.
    Alignment,
    /// The legend kind differs (categorical against quantitative).
    LegendKind,
    /// A legend entry is missing or extra.
    LegendEntries,
    /// The legend has the same entries in another order.
    LegendOrder,
    /// A swatch colour differs by more than the tolerance.
    SwatchColour,
    /// A ramp's end label differs.
    RampLabel,
    /// A ramp's end colour differs by more than the tolerance.
    RampEnd,
    /// A ramp's interior colour differs by more than the (looser) tolerance.
    RampInterior,
    /// The control's mode differs (dropdown, list, slider, type-in).
    ControlMode,
    /// Single against multiple selection.
    ControlMultiple,
    /// The control's members differ in content or order.
    ControlMembers,
    /// The value the closed control displays differs.
    ControlValue,
    /// The control's title differs.
    ControlTitle,
    /// A filter against a parameter.
    ControlKind,
    /// A slider's readouts (the value it is on, or a range's bounds) differ.
    ControlReadouts,
    /// One side offers a search box and the other does not.
    ControlSearch,
    /// A Tableau tooltip has no counterpart among the app's tooltips.
    Tooltip,
    /// A tooltip's command buttons differ.
    TooltipActions,
    /// A colour Tableau paints prominently in its marks is absent from the app, or the reverse.
    MarkColour,
    /// A guide colour (gridline, zero line, divider, reference line or band, mark label) is
    /// absent from the app, or the reverse.
    GuideColour,
    /// Marks of one colour are thicker or thinner (a bar's width, a point's size).
    MarkThickness,
    /// A line is wider or narrower.
    LineWidth,
    /// Point markers are drawn on a line on one side only.
    Markers,
    /// Text drawn in the panes (text marks, or the labels of a view with no rows or columns)
    /// has strokes of another weight: a bold font against a regular one.
    TextWeight,
    /// Header labels on one side differ in content or order.
    Header,
    /// A discrete header level lists its members, under one parent, in another order than
    /// Tableau displays them (every member, those scrolled out of view included).
    MemberOrder,
    /// Field labels on one side differ.
    FieldLabel,
    /// An axis title differs.
    AxisTitle,
    /// Tick labels are formatted differently (`250K` against `250,000`). Not produced by the
    /// per-axis comparison, which reports [`Self::AxisTicks`]; kept for older readers.
    AxisTickFormat,
    /// An axis covers another range. Not produced by the per-axis comparison, which reports
    /// [`Self::AxisTicks`]; kept for older readers.
    AxisRange,
    /// An axis's tick labels differ from Tableau's, in content or order.
    AxisTicks,
    /// A side has another number of axes (an axis drawn once for several panes is one).
    AxisCount,
    /// An axis whose ticks differ is also of another length than Tableau's (reported beside the
    /// [`Self::AxisTicks`] difference, at the same place): the tick difference may follow from
    /// the length.
    AxisLength,
    /// One side draws a map and the other does not. (The scale itself, ground metres per
    /// pixel, is measured but not judged while its tolerance is calibrating.)
    MapScale,
    /// A map layer draws another number of marks than Tableau's, or is drawn on one side only.
    MapMarkCount,
    /// A line of text wraps onto another number of rows.
    Wrap,
}

/// Tolerances shared by the comparisons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerances {
    /// Largest accepted font size difference in CSS pixels.
    pub font_size_px: f64,
    /// Largest accepted colour difference for text, swatches and ramp ends (CIE76 ΔE).
    pub colour_delta_e: f64,
    /// Largest accepted colour difference inside a ramp, where interpolation spaces differ.
    pub ramp_interior_delta_e: f64,
    /// Largest accepted difference between a mark or guide colour cluster and its counterpart
    /// (CIE76 ΔE). Each cluster is named by its most frequent exact colour, which is the colour
    /// painted, so the same colour matches within a unit or two; see [`colour`].
    pub mark_colour_delta_e: f64,
    /// Whether to compare font families (off by default: the app may bundle other fonts).
    pub font_family: bool,
}

impl Default for Tolerances {
    fn default() -> Self {
        Self {
            font_size_px: 0.5,
            colour_delta_e: 3.0,
            ramp_interior_delta_e: 10.0,
            mark_colour_delta_e: 5.0,
            font_family: false,
        }
    }
}

/// A colour in sRGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Parses `#rgb` or `#rrggbb` (case-insensitive).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix('#')?;
        let digit = |index: usize| u8::from_str_radix(hex.get(index..=index)?, 16).ok();
        let pair = |index: usize| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
        match hex.len() {
            3 => Some(Self(digit(0)? * 17, digit(1)? * 17, digit(2)? * 17)),
            6 => Some(Self(pair(0)?, pair(2)?, pair(4)?)),
            _ => None,
        }
    }

    /// `#rrggbb`.
    #[must_use]
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// CIE L*a*b* (D65).
    #[must_use]
    pub fn lab(self) -> [f64; 3] {
        let linear = |channel: u8| {
            let c = f64::from(channel) / 255.0;
            if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (linear(self.0), linear(self.1), linear(self.2));
        let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
        let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
        let z = (0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83;
        let f = |t: f64| {
            if t > 216.0 / 24389.0 {
                t.cbrt()
            } else {
                (24389.0 / 27.0 * t + 16.0) / 116.0
            }
        };
        let (fx, fy, fz) = (f(x), f(y), f(z));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    /// CIE76 colour difference (Euclidean distance in L*a*b*). About 2.3 is just noticeable.
    #[must_use]
    pub fn delta_e(self, other: Self) -> f64 {
        let (a, b) = (self.lab(), other.lab());
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }
}

/// Whether two colour strings are within `delta_e`; unparsable colours must be equal as text.
pub(crate) fn colours_match(expected: &str, actual: &str, delta_e: f64) -> bool {
    match (Rgb::parse(expected), Rgb::parse(actual)) {
        (Some(a), Some(b)) => a.delta_e(b) <= delta_e,
        _ => expected.trim().eq_ignore_ascii_case(actual.trim()),
    }
}

/// Collapses whitespace (including no-break spaces and tabs) to single spaces and trims.
pub(crate) fn normalize_space(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == '\u{a0}')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_and_compare() {
        assert_eq!(Rgb::parse("#AbC"), Some(Rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(Rgb::parse("#1697a6"), Some(Rgb(0x16, 0x97, 0xa6)));
        assert_eq!(Rgb::parse("1697a6"), None);
        assert_eq!(Rgb::parse("#12345"), None);
        assert!(Rgb(0, 0, 0).delta_e(Rgb(255, 255, 255)) > 99.0);
        assert!(Rgb(100, 100, 100).delta_e(Rgb(101, 100, 100)) < 1.0);
        assert!(colours_match("#333333", "#343434", 3.0));
        assert!(!colours_match("#333333", "#666666", 3.0));
        assert!(colours_match("red", "RED", 3.0));
    }

    #[test]
    fn whitespace_is_normalized() {
        assert_eq!(normalize_space("  a\u{a0}\u{a0}b\t c  "), "a b c");
        assert_eq!(normalize_space(" \u{a0} "), "");
    }

    #[test]
    fn outcomes_serialize_with_a_status() {
        let fail = Outcome::from_differences(vec![Difference::new(
            DifferenceKind::Text,
            "line 1",
            "A",
            "B",
        )]);
        let json = serde_json::to_value(&fail).unwrap();
        assert_eq!(json["status"], "fail");
        assert_eq!(json["detail"][0]["kind"], "text");
        assert_eq!(json["detail"][0]["direction"], "differs");
        assert!(Outcome::from_differences(Vec::new()).is_pass());
        let missing = Outcome::not_evaluable(NotEvaluableReason::EvidenceMissing, "no read");
        assert_eq!(
            serde_json::to_value(&missing).unwrap()["detail"]["reason"],
            "evidenceMissing"
        );
    }
}
