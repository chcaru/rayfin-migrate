//! Diagnostic codes of the resolver: the single table of `RES` codes and their meaning.
//!
//! A code, once published, keeps its meaning. Numbering: `00xx` calculations (syntax,
//! functions, references), `01xx` classification (cycles, levels), `02xx` column instances and
//! field references outside formulas, `03xx` filters, `04xx` sheets and actions.

use rfm_ir::DiagnosticCode;

/// One entry of the code table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInfo {
    /// The code.
    pub code: DiagnosticCode,
    /// What it means.
    pub meaning: &'static str,
}

/// A calculation's formula is empty or has syntax errors.
pub const CALC_SYNTAX: DiagnosticCode = DiagnosticCode::from_static("RES0001");
/// A calculation calls a function that is unknown or takes another number of arguments.
pub const UNKNOWN_FUNCTION: DiagnosticCode = DiagnosticCode::from_static("RES0002");
/// A reference in a calculation does not resolve.
pub const UNRESOLVED_REFERENCE: DiagnosticCode = DiagnosticCode::from_static("RES0003");
/// A reference in a calculation resolves only through a field's caption.
pub const CAPTION_REFERENCE: DiagnosticCode = DiagnosticCode::from_static("RES0004");
/// Calculations depend on each other in a cycle.
pub const DEPENDENCY_CYCLE: DiagnosticCode = DiagnosticCode::from_static("RES0101");
/// An expression mixes aggregate and non-aggregate operands.
pub const MIXED_LEVELS: DiagnosticCode = DiagnosticCode::from_static("RES0102");
/// An aggregate function's argument is already an aggregate or a table calculation.
pub const NESTED_AGGREGATE: DiagnosticCode = DiagnosticCode::from_static("RES0103");
/// A table-calculation function's argument is not aggregate.
pub const TABLE_CALC_ARGUMENT: DiagnosticCode = DiagnosticCode::from_static("RES0104");
/// A calculation depends on a calculation that is unresolved.
pub const UNRESOLVED_DEPENDENCY: DiagnosticCode = DiagnosticCode::from_static("RES0105");
/// A field reference outside a formula (shelf, encoding, filter, sort, text, action, group)
/// does not resolve.
pub const UNRESOLVED_FIELD: DiagnosticCode = DiagnosticCode::from_static("RES0201");
/// A column instance's derivation is outside the known vocabulary.
pub const UNKNOWN_DERIVATION: DiagnosticCode = DiagnosticCode::from_static("RES0202");
/// A column instance's base column does not resolve to a field.
pub const UNRESOLVED_INSTANCE_BASE: DiagnosticCode = DiagnosticCode::from_static("RES0203");
/// A filter's order-of-operations stage cannot be decided.
pub const FILTER_STAGE_UNDECIDED: DiagnosticCode = DiagnosticCode::from_static("RES0301");
/// A filter's selection is not one the resolver interprets.
pub const FILTER_SELECTION_UNINTERPRETED: DiagnosticCode = DiagnosticCode::from_static("RES0302");
/// A filter marked as set by an action names no action of the workbook.
pub const FILTER_ACTION_UNRESOLVED: DiagnosticCode = DiagnosticCode::from_static("RES0303");
/// A sheet reference (zone, story point, action) does not resolve.
pub const UNRESOLVED_SHEET: DiagnosticCode = DiagnosticCode::from_static("RES0401");

/// Every code, sorted.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: CALC_SYNTAX,
        meaning: "a calculation's formula is empty or has syntax errors",
    },
    CodeInfo {
        code: UNKNOWN_FUNCTION,
        meaning: "a calculation calls an unknown function or passes the wrong number of arguments",
    },
    CodeInfo {
        code: UNRESOLVED_REFERENCE,
        meaning: "a reference in a calculation does not resolve",
    },
    CodeInfo {
        code: CAPTION_REFERENCE,
        meaning: "a reference in a calculation resolves only through a field's caption",
    },
    CodeInfo {
        code: DEPENDENCY_CYCLE,
        meaning: "calculations depend on each other in a cycle",
    },
    CodeInfo {
        code: MIXED_LEVELS,
        meaning: "an expression mixes aggregate and non-aggregate operands",
    },
    CodeInfo {
        code: NESTED_AGGREGATE,
        meaning: "an aggregate function's argument is already aggregated",
    },
    CodeInfo {
        code: TABLE_CALC_ARGUMENT,
        meaning: "a table-calculation function's argument is not aggregate",
    },
    CodeInfo {
        code: UNRESOLVED_DEPENDENCY,
        meaning: "a calculation depends on an unresolved calculation",
    },
    CodeInfo {
        code: UNRESOLVED_FIELD,
        meaning: "a field reference outside a formula does not resolve",
    },
    CodeInfo {
        code: UNKNOWN_DERIVATION,
        meaning: "a column instance's derivation is outside the known vocabulary",
    },
    CodeInfo {
        code: UNRESOLVED_INSTANCE_BASE,
        meaning: "a column instance's base column does not resolve",
    },
    CodeInfo {
        code: FILTER_STAGE_UNDECIDED,
        meaning: "a filter's order-of-operations stage cannot be decided",
    },
    CodeInfo {
        code: FILTER_SELECTION_UNINTERPRETED,
        meaning: "a filter's selection is not one the resolver interprets",
    },
    CodeInfo {
        code: FILTER_ACTION_UNRESOLVED,
        meaning: "a filter set by an action names no action of the workbook",
    },
    CodeInfo {
        code: UNRESOLVED_SHEET,
        meaning: "a sheet reference does not resolve",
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
        assert!(CODES.iter().all(|info| info.code.prefix() == "RES"));
    }
}
