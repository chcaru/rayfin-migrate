//! Diagnostic codes of the layout planner: the single table of `LAY` codes and their meaning.
//!
//! A code, once published, keeps its meaning. Numbering: `00xx` what is recorded but not
//! planned, `01xx` sizes and geometry, `02xx` zone kinds and content.

use rfm_ir::DiagnosticCode;

/// One entry of the code table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInfo {
    /// The code.
    pub code: DiagnosticCode,
    /// What it means.
    pub meaning: &'static str,
}

/// A dashboard has a device layout (phone, tablet); it is recorded, not planned.
pub const DEVICE_LAYOUT_NOT_PLANNED: DiagnosticCode = DiagnosticCode::from_static("LAY0001");
/// A story is recorded, not planned.
pub const STORY_NOT_PLANNED: DiagnosticCode = DiagnosticCode::from_static("LAY0002");
/// A card around a worksheet tab (summary, set membership) is recorded, not planned.
pub const TAB_CARD_NOT_PLANNED: DiagnosticCode = DiagnosticCode::from_static("LAY0003");
/// A dashboard is not fixed-size: it is planned at a target size, by rule.
pub const SOLVED_AT_TARGET: DiagnosticCode = DiagnosticCode::from_static("LAY0101");
/// A dashboard is not fixed-size and no target size was given: planned at the default size.
pub const DEFAULT_SIZE: DiagnosticCode = DiagnosticCode::from_static("LAY0102");
/// A zone has no stored coordinates: it is given its container's content box.
pub const MISSING_GEOMETRY: DiagnosticCode = DiagnosticCode::from_static("LAY0103");
/// Fixed-size children need more room than their container has: they are shrunk in proportion.
pub const FIXED_OVERFLOW: DiagnosticCode = DiagnosticCode::from_static("LAY0104");
/// Floating zones keep their stored position and size scaled to the target size: an estimate.
pub const FLOATING_SCALED: DiagnosticCode = DiagnosticCode::from_static("LAY0105");
/// Controls or legends in a layout container are sized as authored; Tableau sizes them to their
/// content, which depends on fonts and data.
pub const CONTENT_SIZED: DiagnosticCode = DiagnosticCode::from_static("LAY0106");
/// A container's children leave part of it empty: they keep their authored share, stacked
/// from its start.
pub const PARTIAL_FILL: DiagnosticCode = DiagnosticCode::from_static("LAY0107");
/// Worksheet titles are shown: their height is estimated from the title font size.
pub const TITLE_ESTIMATED: DiagnosticCode = DiagnosticCode::from_static("LAY0108");
/// A zone's stored rectangle extends beyond the dashboard: it is clipped to the dashboard.
pub const CLIPPED: DiagnosticCode = DiagnosticCode::from_static("LAY0109");
/// A worksheet tab's legends and controls are stacked at estimated heights: Tableau sizes them
/// to their content, which depends on fonts and on how many members each shows.
pub const TAB_CARDS_ESTIMATED: DiagnosticCode = DiagnosticCode::from_static("LAY0110");
/// A legend or control is docked to the top or bottom edge of a worksheet tab: it is drawn in
/// the right column.
pub const TAB_CARD_MOVED: DiagnosticCode = DiagnosticCode::from_static("LAY0111");
/// A zone type is outside the known vocabulary: kept verbatim, positioned, not interpreted.
pub const UNKNOWN_KIND: DiagnosticCode = DiagnosticCode::from_static("LAY0201");
/// A worksheet zone names a worksheet that is missing or that a viewer cannot see.
pub const UNRESOLVED_WORKSHEET: DiagnosticCode = DiagnosticCode::from_static("LAY0202");
/// A control or legend names a field or parameter that does not resolve.
pub const UNRESOLVED_FIELD: DiagnosticCode = DiagnosticCode::from_static("LAY0203");
/// An image zone names a file the workbook does not contain.
pub const MISSING_IMAGE: DiagnosticCode = DiagnosticCode::from_static("LAY0204");
/// A button's target sheet or toggled zone does not resolve.
pub const UNRESOLVED_BUTTON: DiagnosticCode = DiagnosticCode::from_static("LAY0205");

/// Every code, sorted.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: DEVICE_LAYOUT_NOT_PLANNED,
        meaning: "a device layout (phone, tablet) is recorded, not planned",
    },
    CodeInfo {
        code: STORY_NOT_PLANNED,
        meaning: "a story is recorded, not planned",
    },
    CodeInfo {
        code: TAB_CARD_NOT_PLANNED,
        meaning: "a worksheet tab's summary or set card is recorded, not planned",
    },
    CodeInfo {
        code: SOLVED_AT_TARGET,
        meaning: "a dashboard that is not fixed-size is planned at a target size by rule",
    },
    CodeInfo {
        code: DEFAULT_SIZE,
        meaning: "a dashboard that is not fixed-size has no target size: default size used",
    },
    CodeInfo {
        code: MISSING_GEOMETRY,
        meaning: "a zone has no stored coordinates: given its container's content box",
    },
    CodeInfo {
        code: FIXED_OVERFLOW,
        meaning: "fixed-size children overflow their container: shrunk in proportion",
    },
    CodeInfo {
        code: FLOATING_SCALED,
        meaning: "floating zones are scaled to the target size: an estimate",
    },
    CodeInfo {
        code: CONTENT_SIZED,
        meaning: "controls or legends in containers are sized as authored, not to their content",
    },
    CodeInfo {
        code: PARTIAL_FILL,
        meaning: "a container is partly empty: children keep their authored share",
    },
    CodeInfo {
        code: TITLE_ESTIMATED,
        meaning: "worksheet title heights are estimated from the font size",
    },
    CodeInfo {
        code: CLIPPED,
        meaning: "a zone extends beyond the dashboard: clipped to it",
    },
    CodeInfo {
        code: TAB_CARDS_ESTIMATED,
        meaning: "a worksheet tab's legends and controls are stacked at estimated heights",
    },
    CodeInfo {
        code: TAB_CARD_MOVED,
        meaning: "a card docked to a worksheet tab's top or bottom edge is drawn on the right",
    },
    CodeInfo {
        code: UNKNOWN_KIND,
        meaning: "a zone type is outside the known vocabulary",
    },
    CodeInfo {
        code: UNRESOLVED_WORKSHEET,
        meaning: "a worksheet zone's worksheet is missing or not visible",
    },
    CodeInfo {
        code: UNRESOLVED_FIELD,
        meaning: "a control's or legend's field or parameter does not resolve",
    },
    CodeInfo {
        code: MISSING_IMAGE,
        meaning: "an image zone's file is not in the workbook",
    },
    CodeInfo {
        code: UNRESOLVED_BUTTON,
        meaning: "a button's target or toggled zone does not resolve",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_sorted_and_prefixed() {
        for pair in CODES.windows(2) {
            assert!(pair[0].code.as_str() < pair[1].code.as_str());
        }
        assert!(CODES.iter().all(|info| info.code.prefix() == "LAY"));
    }
}
