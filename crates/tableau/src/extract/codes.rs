//! Diagnostic codes of the extractor: the single table of `TWB` codes and their meaning.
//!
//! A code, once published, keeps its meaning. Numbering: `00xx` document-level failures,
//! `01xx` coverage (constructs not modelled), `02xx` invalid values, `03xx` embedded syntax
//! (shelves, links), `04xx` references that do not resolve.

use rfm_ir::DiagnosticCode;

/// One entry of the code table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInfo {
    /// The code.
    pub code: DiagnosticCode,
    /// What it means.
    pub meaning: &'static str,
}

/// The document is not well-formed XML.
pub const MALFORMED_XML: DiagnosticCode = DiagnosticCode::from_static("TWB0001");
/// The root element is not `<workbook>`.
pub const NOT_A_WORKBOOK: DiagnosticCode = DiagnosticCode::from_static("TWB0002");
/// The document exceeds a size limit (number of XML nodes).
pub const LIMIT_EXCEEDED: DiagnosticCode = DiagnosticCode::from_static("TWB0003");
/// Elements nest deeper than the recursion limit; the deeper part is not extracted.
pub const TOO_DEEP: DiagnosticCode = DiagnosticCode::from_static("TWB0004");
/// An element is not modelled by the extractor.
pub const UNHANDLED_ELEMENT: DiagnosticCode = DiagnosticCode::from_static("TWB0101");
/// An attribute of a consumed element is not modelled by the extractor.
pub const UNHANDLED_ATTRIBUTE: DiagnosticCode = DiagnosticCode::from_static("TWB0102");
/// Converting a construct to its IR form loses information.
pub const INFORMATION_LOST: DiagnosticCode = DiagnosticCode::from_static("TWB0103");
/// Two nodes would get the same id; the later one gets a `~n` suffix.
pub const DUPLICATE_ID: DiagnosticCode = DiagnosticCode::from_static("TWB0104");
/// A required attribute is missing; the element is skipped.
pub const MISSING_ATTRIBUTE: DiagnosticCode = DiagnosticCode::from_static("TWB0201");
/// An attribute value is not of the expected form (number, boolean).
pub const INVALID_VALUE: DiagnosticCode = DiagnosticCode::from_static("TWB0202");
/// An attribute value is outside the known vocabulary; it is kept as `Unknown`.
pub const UNKNOWN_VALUE: DiagnosticCode = DiagnosticCode::from_static("TWB0203");
/// A shelf expression does not parse.
pub const SHELF_SYNTAX: DiagnosticCode = DiagnosticCode::from_static("TWB0301");
/// A field reference is not of the form `[a]` or `[a].[b]`.
pub const FIELD_SYNTAX: DiagnosticCode = DiagnosticCode::from_static("TWB0302");
/// An action link expression does not parse into field mappings.
pub const LINK_SYNTAX: DiagnosticCode = DiagnosticCode::from_static("TWB0303");
/// A field or column instance reference does not resolve to a declaration.
pub const UNRESOLVED_FIELD: DiagnosticCode = DiagnosticCode::from_static("TWB0401");
/// A sheet, dashboard or story reference does not resolve.
pub const UNRESOLVED_SHEET: DiagnosticCode = DiagnosticCode::from_static("TWB0402");
/// A parameter reference does not resolve.
pub const UNRESOLVED_PARAMETER: DiagnosticCode = DiagnosticCode::from_static("TWB0403");
/// A data source reference does not resolve.
pub const UNRESOLVED_DATASOURCE: DiagnosticCode = DiagnosticCode::from_static("TWB0404");
/// A set or group reference does not resolve.
pub const UNRESOLVED_GROUP: DiagnosticCode = DiagnosticCode::from_static("TWB0405");
/// A packaged file reference (image) does not resolve.
pub const UNRESOLVED_ASSET: DiagnosticCode = DiagnosticCode::from_static("TWB0406");
/// A window id (navigation button) does not resolve to a sheet.
pub const UNRESOLVED_WINDOW: DiagnosticCode = DiagnosticCode::from_static("TWB0407");

/// Every code, in numeric order.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: MALFORMED_XML,
        meaning: "the document is not well-formed XML",
    },
    CodeInfo {
        code: NOT_A_WORKBOOK,
        meaning: "the root element is not <workbook>",
    },
    CodeInfo {
        code: LIMIT_EXCEEDED,
        meaning: "the document exceeds the XML node limit",
    },
    CodeInfo {
        code: TOO_DEEP,
        meaning: "elements nest deeper than the recursion limit; the deeper part is skipped",
    },
    CodeInfo {
        code: UNHANDLED_ELEMENT,
        meaning: "an element is not modelled by the extractor",
    },
    CodeInfo {
        code: UNHANDLED_ATTRIBUTE,
        meaning: "an attribute of a consumed element is not modelled by the extractor",
    },
    CodeInfo {
        code: INFORMATION_LOST,
        meaning: "converting a construct to its IR form loses information",
    },
    CodeInfo {
        code: DUPLICATE_ID,
        meaning: "two nodes would have the same id; the later one gets a ~n suffix",
    },
    CodeInfo {
        code: MISSING_ATTRIBUTE,
        meaning: "a required attribute is missing; the element is skipped",
    },
    CodeInfo {
        code: INVALID_VALUE,
        meaning: "an attribute value is not of the expected form",
    },
    CodeInfo {
        code: UNKNOWN_VALUE,
        meaning: "an attribute value is outside the known vocabulary and is kept as Unknown",
    },
    CodeInfo {
        code: SHELF_SYNTAX,
        meaning: "a shelf expression does not parse",
    },
    CodeInfo {
        code: FIELD_SYNTAX,
        meaning: "a field reference is not of the form [a] or [a].[b]",
    },
    CodeInfo {
        code: LINK_SYNTAX,
        meaning: "an action link expression does not parse into field mappings",
    },
    CodeInfo {
        code: UNRESOLVED_FIELD,
        meaning: "a field or column instance reference does not resolve to a declaration",
    },
    CodeInfo {
        code: UNRESOLVED_SHEET,
        meaning: "a sheet, dashboard or story reference does not resolve",
    },
    CodeInfo {
        code: UNRESOLVED_PARAMETER,
        meaning: "a parameter reference does not resolve",
    },
    CodeInfo {
        code: UNRESOLVED_DATASOURCE,
        meaning: "a data source reference does not resolve",
    },
    CodeInfo {
        code: UNRESOLVED_GROUP,
        meaning: "a set or group reference does not resolve",
    },
    CodeInfo {
        code: UNRESOLVED_ASSET,
        meaning: "a packaged file reference does not resolve",
    },
    CodeInfo {
        code: UNRESOLVED_WINDOW,
        meaning: "a navigation button's window id does not resolve to a sheet",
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
        assert!(CODES.iter().all(|info| info.code.prefix() == "TWB"));
    }
}
