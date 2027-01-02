//! Diagnostic codes of the visual planner: the single table of `VIS` codes and their meaning.
//!
//! A code, once published, keeps its meaning. Numbering: `00xx` worksheets, `01xx` the table
//! (shelves, axes, Measure Names and Values), `02xx` marks and channels, `03xx` member order,
//! `04xx` reference lines, `05xx` colour, shape and size, `06xx` analytics and annotations,
//! `07xx` text.

use rfm_ir::DiagnosticCode;

/// One entry of the code table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInfo {
    /// The code.
    pub code: DiagnosticCode,
    /// What it means.
    pub meaning: &'static str,
}

/// A worksheet nobody can see is not planned.
pub const HIDDEN_WORKSHEET: DiagnosticCode = DiagnosticCode::from_static("VIS0001");
/// A worksheet has no entry in the semantic model, so it cannot be planned.
pub const MISSING_SEMANTICS: DiagnosticCode = DiagnosticCode::from_static("VIS0002");
/// A field on a shelf or a channel does not resolve to a column instance and a field; it is
/// left out of the plan.
pub const UNRESOLVED_FIELD: DiagnosticCode = DiagnosticCode::from_static("VIS0101");
/// A shelf has text that does not parse; the shelf is left empty.
pub const UNPARSED_SHELF: DiagnosticCode = DiagnosticCode::from_static("VIS0102");
/// Measure Names or Measure Values is in the view but the measures it folds are not listed (no
/// Measure Names filter, or one that excludes rather than includes).
pub const MEASURE_FOLD_MEMBERS: DiagnosticCode = DiagnosticCode::from_static("VIS0103");
/// A marks card names an axis that is not on its shelf; it is treated as the card for all axes.
pub const UNMATCHED_AXIS: DiagnosticCode = DiagnosticCode::from_static("VIS0104");
/// An axis setting outside the known vocabulary (range type, scale or attribute) is ignored.
pub const UNKNOWN_AXIS_SETTING: DiagnosticCode = DiagnosticCode::from_static("VIS0105");
/// A dual-axis setting names an axis that is not on the shelf, or the first axis of a shelf.
pub const UNMATCHED_DUAL_AXIS: DiagnosticCode = DiagnosticCode::from_static("VIS0106");
/// The workbook leaves the mark type automatic and no report is available: the type is
/// inferred by rule.
pub const INFERRED_MARK: DiagnosticCode = DiagnosticCode::from_static("VIS0201");
/// The mark type is outside the known vocabulary.
pub const UNKNOWN_MARK: DiagnosticCode = DiagnosticCode::from_static("VIS0202");
/// The mark type is known but cannot be planned yet (density; polygons on latitude and
/// longitude, which Tableau draws on a map).
pub const UNSUPPORTED_MARK: DiagnosticCode = DiagnosticCode::from_static("VIS0203");
/// The view is a geographic map (filled or point), which cannot be planned yet.
pub const MAP: DiagnosticCode = DiagnosticCode::from_static("VIS0204");
/// A channel is outside the known vocabulary; its field is left out.
pub const UNKNOWN_CHANNEL: DiagnosticCode = DiagnosticCode::from_static("VIS0205");
/// The report names a mark type outside the known vocabulary; the rule is used instead.
pub const UNKNOWN_REPORTED_MARK: DiagnosticCode = DiagnosticCode::from_static("VIS0206");
/// The report has another number of marks cards than the workbook; the rule is used instead.
pub const REPORT_CARD_COUNT: DiagnosticCode = DiagnosticCode::from_static("VIS0207");
/// A sort by value without a field to sort by is planned as alphabetic.
pub const SORT_WITHOUT_FIELD: DiagnosticCode = DiagnosticCode::from_static("VIS0301");
/// A sort names a field that does not resolve or is not a discrete field of the view.
pub const UNMATCHED_SORT: DiagnosticCode = DiagnosticCode::from_static("VIS0302");
/// Measure Names in data source order, descending, is planned ascending.
pub const NAMES_NATURAL_DESCENDING: DiagnosticCode = DiagnosticCode::from_static("VIS0303");
/// A box plot, or a reference line, band or distribution whose formula, value or field cannot be
/// planned.
pub const UNSUPPORTED_REFERENCE_LINE: DiagnosticCode = DiagnosticCode::from_static("VIS0401");
/// A colour or shape mapping assigns one value to a combination of members; it is left out.
pub const MULTI_MEMBER_ASSIGNMENT: DiagnosticCode = DiagnosticCode::from_static("VIS0501");
/// A colour, shape or size encoding of a kind outside the known vocabulary is left out.
pub const UNKNOWN_ENCODING_STYLE: DiagnosticCode = DiagnosticCode::from_static("VIS0502");
/// Annotations are not planned.
pub const ANNOTATIONS: DiagnosticCode = DiagnosticCode::from_static("VIS0601");
/// A trend line is not planned.
pub const TREND_LINE: DiagnosticCode = DiagnosticCode::from_static("VIS0602");
/// Drop lines are not planned.
pub const DROP_LINES: DiagnosticCode = DiagnosticCode::from_static("VIS0603");
/// A forecast is not planned.
pub const FORECAST: DiagnosticCode = DiagnosticCode::from_static("VIS0604");
/// Grand totals and subtotals are not planned.
pub const TOTALS: DiagnosticCode = DiagnosticCode::from_static("VIS0605");
/// A field reference in a title, label or tooltip does not resolve; it is left out.
pub const UNRESOLVED_TEMPLATE_FIELD: DiagnosticCode = DiagnosticCode::from_static("VIS0701");

/// Every code, sorted.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: HIDDEN_WORKSHEET,
        meaning: "a worksheet nobody can see is not planned",
    },
    CodeInfo {
        code: MISSING_SEMANTICS,
        meaning: "a worksheet has no entry in the semantic model",
    },
    CodeInfo {
        code: UNRESOLVED_FIELD,
        meaning: "a field on a shelf or channel does not resolve and is left out",
    },
    CodeInfo {
        code: UNPARSED_SHELF,
        meaning: "a shelf does not parse and is left empty",
    },
    CodeInfo {
        code: MEASURE_FOLD_MEMBERS,
        meaning: "the measures Measure Names and Values fold are not listed",
    },
    CodeInfo {
        code: UNMATCHED_AXIS,
        meaning: "a marks card names an axis that is not on its shelf",
    },
    CodeInfo {
        code: UNKNOWN_AXIS_SETTING,
        meaning: "an axis setting outside the known vocabulary is ignored",
    },
    CodeInfo {
        code: UNMATCHED_DUAL_AXIS,
        meaning: "a dual-axis setting names no foldable axis",
    },
    CodeInfo {
        code: INFERRED_MARK,
        meaning: "an automatic mark type is inferred by rule",
    },
    CodeInfo {
        code: UNKNOWN_MARK,
        meaning: "a mark type is outside the known vocabulary",
    },
    CodeInfo {
        code: UNSUPPORTED_MARK,
        meaning: "a mark type cannot be planned yet",
    },
    CodeInfo {
        code: MAP,
        meaning: "a geographic map cannot be planned yet",
    },
    CodeInfo {
        code: UNKNOWN_CHANNEL,
        meaning: "a channel outside the known vocabulary is left out",
    },
    CodeInfo {
        code: UNKNOWN_REPORTED_MARK,
        meaning: "the report names an unknown mark type; the rule is used",
    },
    CodeInfo {
        code: REPORT_CARD_COUNT,
        meaning: "the report has another number of marks cards; the rule is used",
    },
    CodeInfo {
        code: SORT_WITHOUT_FIELD,
        meaning: "a sort by value without a field is planned as alphabetic",
    },
    CodeInfo {
        code: UNMATCHED_SORT,
        meaning: "a sort names no discrete field of the view",
    },
    CodeInfo {
        code: NAMES_NATURAL_DESCENDING,
        meaning: "Measure Names in data source order, descending, is planned ascending",
    },
    CodeInfo {
        code: UNSUPPORTED_REFERENCE_LINE,
        meaning: "a reference line cannot be planned",
    },
    CodeInfo {
        code: MULTI_MEMBER_ASSIGNMENT,
        meaning: "an assignment to a combination of members is left out",
    },
    CodeInfo {
        code: UNKNOWN_ENCODING_STYLE,
        meaning: "a colour, shape or size encoding of unknown kind is left out",
    },
    CodeInfo {
        code: ANNOTATIONS,
        meaning: "annotations are not planned",
    },
    CodeInfo {
        code: TREND_LINE,
        meaning: "a trend line is not planned",
    },
    CodeInfo {
        code: DROP_LINES,
        meaning: "drop lines are not planned",
    },
    CodeInfo {
        code: FORECAST,
        meaning: "a forecast is not planned",
    },
    CodeInfo {
        code: TOTALS,
        meaning: "grand totals and subtotals are not planned",
    },
    CodeInfo {
        code: UNRESOLVED_TEMPLATE_FIELD,
        meaning: "a field reference in text does not resolve and is left out, in a label or tooltip with its line",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_sorted_unique_and_prefixed() {
        for pair in CODES.windows(2) {
            assert!(pair[0].code < pair[1].code, "{:?}", pair[1].code);
        }
        for info in CODES {
            assert_eq!(info.code.prefix(), "VIS");
            assert!(!info.meaning.is_empty());
        }
    }
}
