//! Diagnostic codes reported by the lexer and the parser.
//!
//! All codes use the prefix `CALC`. The locations of these diagnostics are relative to the
//! formula text (their `path` is empty). [`CODES`] lists every code with its severity and
//! meaning; a code, once published, keeps its meaning.

use rfm_ir::{DiagnosticCode, Severity};

/// A character that cannot start any token, such as `$` or a lone `!`.
pub const UNEXPECTED_CHARACTER: DiagnosticCode = DiagnosticCode::from_static("CALC0001");
/// A string literal without its closing quote.
pub const UNTERMINATED_STRING: DiagnosticCode = DiagnosticCode::from_static("CALC0002");
/// A bracketed name without its closing `]`.
pub const UNTERMINATED_FIELD: DiagnosticCode = DiagnosticCode::from_static("CALC0003");
/// A date literal without its closing `#` on the same line.
pub const UNTERMINATED_DATE: DiagnosticCode = DiagnosticCode::from_static("CALC0004");
/// A `/*` comment without its closing `*/`.
pub const UNTERMINATED_COMMENT: DiagnosticCode = DiagnosticCode::from_static("CALC0005");
/// An expression was expected but something else was found.
pub const EXPECTED_EXPRESSION: DiagnosticCode = DiagnosticCode::from_static("CALC0010");
/// A specific token (a keyword or punctuation) was expected but something else was found.
pub const EXPECTED_TOKEN: DiagnosticCode = DiagnosticCode::from_static("CALC0011");
/// The formula continues after a complete expression.
pub const TRAILING_INPUT: DiagnosticCode = DiagnosticCode::from_static("CALC0012");
/// The formula contains no expression (only whitespace and comments).
pub const EMPTY_FORMULA: DiagnosticCode = DiagnosticCode::from_static("CALC0013");
/// A unary `+`, which the language does not have.
pub const UNARY_PLUS: DiagnosticCode = DiagnosticCode::from_static("CALC0014");
/// An `IN` list with no values, `IN ()`.
pub const EMPTY_IN_LIST: DiagnosticCode = DiagnosticCode::from_static("CALC0015");
/// A `CASE` with no `WHEN` arm.
pub const CASE_WITHOUT_WHEN: DiagnosticCode = DiagnosticCode::from_static("CALC0016");
/// The formula nests deeper than [`crate::MAX_DEPTH`]; the rest of the formula is not parsed.
pub const TOO_DEEP: DiagnosticCode = DiagnosticCode::from_static("CALC0020");
/// The formula is longer than [`crate::MAX_INPUT_BYTES`]; it is not parsed.
pub const TOO_LARGE: DiagnosticCode = DiagnosticCode::from_static("CALC0021");
/// A call to a function that is not in the function table. The call is kept as written.
pub const UNKNOWN_FUNCTION: DiagnosticCode = DiagnosticCode::from_static("CALC0030");
/// A call to a known function with a number of arguments that no overload accepts.
pub const WRONG_ARGUMENT_COUNT: DiagnosticCode = DiagnosticCode::from_static("CALC0031");
/// A date literal whose text has no locale-independent reading, such as `#3/4/2024#`; it is
/// kept as written, without a value.
pub const DATE_NOT_INTERPRETED: DiagnosticCode = DiagnosticCode::from_static("CALC0040");
/// A date literal in a recognized form that does not name a real date or time, such as
/// `#2023-02-30#`.
pub const INVALID_DATE: DiagnosticCode = DiagnosticCode::from_static("CALC0041");

/// Every code, with its severity and meaning, in code order.
pub const CODES: &[(DiagnosticCode, Severity, &str)] = &[
    (
        UNEXPECTED_CHARACTER,
        Severity::Error,
        "unexpected character",
    ),
    (
        UNTERMINATED_STRING,
        Severity::Error,
        "unterminated string literal",
    ),
    (
        UNTERMINATED_FIELD,
        Severity::Error,
        "unterminated bracketed name",
    ),
    (
        UNTERMINATED_DATE,
        Severity::Error,
        "unterminated date literal",
    ),
    (
        UNTERMINATED_COMMENT,
        Severity::Error,
        "unterminated block comment",
    ),
    (
        EXPECTED_EXPRESSION,
        Severity::Error,
        "expected an expression",
    ),
    (
        EXPECTED_TOKEN,
        Severity::Error,
        "expected a keyword or punctuation",
    ),
    (
        TRAILING_INPUT,
        Severity::Error,
        "input after the end of the expression",
    ),
    (
        EMPTY_FORMULA,
        Severity::Error,
        "the formula has no expression",
    ),
    (
        UNARY_PLUS,
        Severity::Error,
        "unary `+` is not part of the language",
    ),
    (EMPTY_IN_LIST, Severity::Error, "`IN ()` with no values"),
    (
        CASE_WITHOUT_WHEN,
        Severity::Error,
        "`CASE` with no `WHEN` arm",
    ),
    (TOO_DEEP, Severity::Error, "the formula nests too deeply"),
    (TOO_LARGE, Severity::Error, "the formula is too large"),
    (
        UNKNOWN_FUNCTION,
        Severity::Warning,
        "function not in the function table",
    ),
    (
        WRONG_ARGUMENT_COUNT,
        Severity::Warning,
        "wrong number of arguments",
    ),
    (
        DATE_NOT_INTERPRETED,
        Severity::Info,
        "date literal kept without a value",
    ),
    (
        INVALID_DATE,
        Severity::Warning,
        "date literal that is not a real date",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_sorted_and_prefixed() {
        assert!(CODES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(CODES.iter().all(|(code, _, _)| code.prefix() == "CALC"));
    }
}
