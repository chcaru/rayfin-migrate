//! Diagnostics: what the pipeline reports about the constructs it reads and writes.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{NodeId, SourceLocation};

const CODE_PATTERN: &str = "^[A-Z]{3,4}[0-9]{4}$";

/// How serious a [`Diagnostic`] is.
///
/// Variants are ordered from most to least severe, so sorting puts errors first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// The output is wrong or could not be produced.
    Error,
    /// The output was produced but deserves attention.
    Warning,
    /// Informational; no action needed.
    Info,
}

/// How faithfully a source construct is migrated.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum SupportLevel {
    /// Migrated with identical behaviour.
    Exact,
    /// Migrated with a documented deviation.
    Approximate,
    /// Not migrated; needs a rule, a library component or a manual fix.
    Unsupported,
}

/// A stable diagnostic code: 3 or 4 uppercase ASCII letters followed by 4 digits, such as
/// `TWB0001`.
///
/// The letters name the area that reports the diagnostic and the digits number it within that
/// area. A code, once published, keeps its meaning forever, because diagnostics are aggregated
/// across runs and portfolios by code. Codes are declared as constants, which moves the validity
/// check to compile time:
///
/// ```
/// use rfm_ir::DiagnosticCode;
///
/// const UNKNOWN_ELEMENT: DiagnosticCode = DiagnosticCode::from_static("TWB0001");
/// assert_eq!(UNKNOWN_ELEMENT.prefix(), "TWB");
/// assert_eq!(UNKNOWN_ELEMENT.number(), 1);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DiagnosticCode(Cow<'static, str>);

impl DiagnosticCode {
    /// Creates a code from a string literal.
    ///
    /// # Panics
    ///
    /// Panics if `code` is not 3 or 4 uppercase ASCII letters followed by 4 digits. In a `const`
    /// item the panic is a compile error, which is how codes are meant to be declared.
    #[must_use]
    pub const fn from_static(code: &'static str) -> Self {
        assert!(
            is_valid_code(code),
            "a diagnostic code is 3-4 uppercase letters followed by 4 digits"
        );
        Self(Cow::Borrowed(code))
    }

    /// Validates and creates a code from a runtime string.
    ///
    /// # Errors
    ///
    /// Returns [`DiagnosticCodeError`] if `code` does not have the required shape.
    pub fn new(code: impl Into<String>) -> Result<Self, DiagnosticCodeError> {
        let code = code.into();
        if is_valid_code(&code) {
            Ok(Self(Cow::Owned(code)))
        } else {
            Err(DiagnosticCodeError { code })
        }
    }

    /// The code as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The letters that name the reporting area, such as `TWB`.
    #[must_use]
    pub fn prefix(&self) -> &str {
        self.split().0
    }

    /// The number within the area.
    #[must_use]
    pub fn number(&self) -> u16 {
        self.split()
            .1
            .bytes()
            .fold(0, |n, digit| n * 10 + u16::from(digit - b'0'))
    }

    fn split(&self) -> (&str, &str) {
        // Validated codes are ASCII and end in exactly four digits.
        self.0.split_at(self.0.len() - 4)
    }
}

const fn is_valid_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    let letters = bytes.len().wrapping_sub(4);
    if letters != 3 && letters != 4 {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() {
        let ok = if i < letters {
            bytes[i].is_ascii_uppercase()
        } else {
            bytes[i].is_ascii_digit()
        };
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

impl fmt::Display for DiagnosticCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for DiagnosticCode {
    type Err = DiagnosticCodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for DiagnosticCode {
    type Error = DiagnosticCodeError;

    fn try_from(code: String) -> Result<Self, Self::Error> {
        Self::new(code)
    }
}

impl From<DiagnosticCode> for String {
    fn from(code: DiagnosticCode) -> Self {
        code.0.into_owned()
    }
}

impl JsonSchema for DiagnosticCode {
    fn schema_name() -> Cow<'static, str> {
        "DiagnosticCode".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Stable diagnostic code: 3-4 uppercase letters naming the reporting \
                area, followed by 4 digits.",
            "pattern": CODE_PATTERN,
        })
    }
}

/// A string that is not a valid [`DiagnosticCode`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid diagnostic code {code:?}: expected 3-4 uppercase letters followed by 4 digits")]
pub struct DiagnosticCodeError {
    /// The rejected string.
    pub code: String,
}

/// A finding about a construct of the input or the output.
///
/// The pipeline never drops a construct silently: anything it cannot handle exactly is reported
/// as a diagnostic, with the [`SupportLevel`] it achieved.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    /// Stable code identifying the kind of finding.
    pub code: DiagnosticCode,
    /// How serious the finding is.
    pub severity: Severity,
    /// How faithfully the construct is migrated, when the finding is about support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<SupportLevel>,
    /// The IR node the finding is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    /// Where in the source document the construct is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<SourceLocation>,
    /// Human-readable explanation.
    pub message: String,
}

impl Diagnostic {
    /// Creates a diagnostic with no support level, node or location.
    #[must_use]
    pub fn new(code: DiagnosticCode, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code,
            severity,
            support: None,
            node: None,
            location: None,
            message: message.into(),
        }
    }

    /// Creates an [`Severity::Error`] diagnostic.
    #[must_use]
    pub fn error(code: DiagnosticCode, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    /// Creates a [`Severity::Warning`] diagnostic.
    #[must_use]
    pub fn warning(code: DiagnosticCode, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, message)
    }

    /// Creates a [`Severity::Info`] diagnostic.
    #[must_use]
    pub fn info(code: DiagnosticCode, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Info, message)
    }

    /// Sets the support level.
    #[must_use]
    pub fn with_support(mut self, support: SupportLevel) -> Self {
        self.support = Some(support);
        self
    }

    /// Sets the node the diagnostic is about.
    #[must_use]
    pub fn with_node(mut self, node: NodeId) -> Self {
        self.node = Some(node);
        self
    }

    /// Sets the source location.
    #[must_use]
    pub fn with_location(mut self, location: SourceLocation) -> Self {
        self.location = Some(location);
        self
    }
}

/// The canonical output order: by severity (errors first), code, location, node, support and
/// finally message. Every field takes part, so the order is total and agrees with `Eq`.
impl Ord for Diagnostic {
    fn cmp(&self, other: &Self) -> Ordering {
        self.severity
            .cmp(&other.severity)
            .then_with(|| self.code.cmp(&other.code))
            .then_with(|| self.location.cmp(&other.location))
            .then_with(|| self.node.cmp(&other.node))
            .then_with(|| self.support.cmp(&other.support))
            .then_with(|| self.message.cmp(&other.message))
    }
}

impl PartialOrd for Diagnostic {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Number of diagnostics per [`Severity`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SeverityCounts {
    /// Number of errors.
    pub error: usize,
    /// Number of warnings.
    pub warning: usize,
    /// Number of informational diagnostics.
    pub info: usize,
}

impl SeverityCounts {
    /// Total number of diagnostics.
    #[must_use]
    pub const fn total(&self) -> usize {
        self.error + self.warning + self.info
    }
}

/// A collection of diagnostics, always kept in the canonical order of [`Diagnostic`]'s `Ord`.
///
/// Because the order does not depend on the order in which diagnostics were reported, iteration,
/// equality and serialization are deterministic even when diagnostics are collected from
/// several stages. Serializes as a JSON array; deserializing re-sorts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct Diagnostics(Vec<Diagnostic>);

impl Diagnostics {
    /// Creates an empty collection.
    #[must_use]
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Adds a diagnostic in its canonical position.
    pub fn push(&mut self, diagnostic: Diagnostic) {
        let index = self.0.partition_point(|existing| existing <= &diagnostic);
        self.0.insert(index, diagnostic);
    }

    /// Number of diagnostics.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the collection is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterates in canonical order.
    pub fn iter(&self) -> std::slice::Iter<'_, Diagnostic> {
        self.0.iter()
    }

    /// The diagnostics in canonical order.
    #[must_use]
    pub fn as_slice(&self) -> &[Diagnostic] {
        &self.0
    }

    /// Number of diagnostics with the given severity.
    #[must_use]
    pub fn count(&self, severity: Severity) -> usize {
        self.0.iter().filter(|d| d.severity == severity).count()
    }

    /// Number of diagnostics per severity.
    #[must_use]
    pub fn counts(&self) -> SeverityCounts {
        let mut counts = SeverityCounts::default();
        for diagnostic in &self.0 {
            match diagnostic.severity {
                Severity::Error => counts.error += 1,
                Severity::Warning => counts.warning += 1,
                Severity::Info => counts.info += 1,
            }
        }
        counts
    }

    /// Whether any diagnostic is an error.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        // Errors sort first, so only the first element needs checking.
        self.0
            .first()
            .is_some_and(|d| d.severity == Severity::Error)
    }

    /// The diagnostics in canonical order.
    #[must_use]
    pub fn into_vec(self) -> Vec<Diagnostic> {
        self.0
    }
}

impl Extend<Diagnostic> for Diagnostics {
    fn extend<I: IntoIterator<Item = Diagnostic>>(&mut self, iter: I) {
        self.0.extend(iter);
        self.0.sort();
    }
}

impl FromIterator<Diagnostic> for Diagnostics {
    fn from_iter<I: IntoIterator<Item = Diagnostic>>(iter: I) -> Self {
        let mut diagnostics: Vec<_> = iter.into_iter().collect();
        diagnostics.sort();
        Self(diagnostics)
    }
}

impl From<Vec<Diagnostic>> for Diagnostics {
    fn from(diagnostics: Vec<Diagnostic>) -> Self {
        diagnostics.into_iter().collect()
    }
}

impl IntoIterator for Diagnostics {
    type Item = Diagnostic;
    type IntoIter = std::vec::IntoIter<Diagnostic>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Diagnostics {
    type Item = &'a Diagnostic;
    type IntoIter = std::slice::Iter<'a, Diagnostic>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'de> Deserialize<'de> for Diagnostics {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<Diagnostic>::deserialize(deserializer).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeKind, Span};

    const TWB1: DiagnosticCode = DiagnosticCode::from_static("TWB0001");
    const TWB2: DiagnosticCode = DiagnosticCode::from_static("TWB0002");
    const CALC: DiagnosticCode = DiagnosticCode::from_static("CALC0042");

    #[test]
    fn diagnostic_code_shape_is_validated() {
        for good in ["TWB0001", "CALC9999", "DAX0000"] {
            assert_eq!(DiagnosticCode::new(good).unwrap().as_str(), good);
        }
        for bad in [
            "",
            "TW0001",
            "TWBXY0001",
            "twb0001",
            "TWB001",
            "TWB00001",
            "TWB000A",
            "TÉB0001",
            "0001TWB",
            " TWB0001",
        ] {
            assert_eq!(
                DiagnosticCode::new(bad),
                Err(DiagnosticCodeError {
                    code: bad.to_owned()
                }),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn diagnostic_code_parts() {
        assert_eq!(CALC.prefix(), "CALC");
        assert_eq!(CALC.number(), 42);
        assert_eq!(TWB2.to_string(), "TWB0002");
    }

    #[test]
    fn diagnostic_code_serializes_as_string_and_validates_on_read() {
        assert_eq!(serde_json::to_string(&TWB1).unwrap(), r#""TWB0001""#);
        assert_eq!(
            serde_json::from_str::<DiagnosticCode>(r#""TWB0001""#).unwrap(),
            TWB1
        );
        assert!(serde_json::from_str::<DiagnosticCode>(r#""twb0001""#).is_err());
    }

    #[test]
    fn diagnostic_json_omits_absent_fields() {
        let minimal = Diagnostic::warning(TWB1, "unknown element");
        assert_eq!(
            serde_json::to_value(&minimal).unwrap(),
            serde_json::json!({ "code": "TWB0001", "severity": "warning", "message": "unknown element" })
        );

        let full = minimal
            .with_support(SupportLevel::Unsupported)
            .with_node(NodeId::root(NodeKind::new("ws"), "Sheet 1"))
            .with_location(SourceLocation {
                document: None,
                span: Span::new(1, 2),
                line: 1,
                column: 2,
                path: "/workbook".to_owned(),
            });
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(json["support"], "unsupported");
        assert_eq!(json["node"], "ws:Sheet 1");
        assert_eq!(serde_json::from_value::<Diagnostic>(json).unwrap(), full);
    }

    #[test]
    fn collector_orders_canonically_regardless_of_insertion_order() {
        let info = Diagnostic::info(TWB1, "c");
        let warning = Diagnostic::warning(TWB1, "b");
        let error_late = Diagnostic::error(TWB2, "a");
        let error_early = Diagnostic::error(TWB1, "z");

        let mut pushed = Diagnostics::new();
        for d in [&info, &error_late, &warning, &error_early] {
            pushed.push(d.clone());
        }
        let mut extended = Diagnostics::new();
        extended.extend([warning.clone(), info.clone()]);
        extended.extend([error_early.clone(), error_late.clone()]);

        assert_eq!(pushed, extended);
        assert_eq!(pushed.into_vec(), [error_early, error_late, warning, info]);
    }

    #[test]
    fn collector_counts_by_severity() {
        let mut diagnostics = Diagnostics::new();
        assert!(!diagnostics.has_errors());
        diagnostics.push(Diagnostic::warning(TWB1, "w"));
        diagnostics.push(Diagnostic::info(TWB1, "i1"));
        diagnostics.push(Diagnostic::info(TWB1, "i2"));
        assert!(!diagnostics.has_errors());
        diagnostics.push(Diagnostic::error(TWB2, "e"));
        assert!(diagnostics.has_errors());
        assert_eq!(diagnostics.count(Severity::Info), 2);
        assert_eq!(
            diagnostics.counts(),
            SeverityCounts {
                error: 1,
                warning: 1,
                info: 2
            }
        );
        assert_eq!(diagnostics.counts().total(), diagnostics.len());
    }

    #[test]
    fn collector_deserializes_into_canonical_order() {
        let json = serde_json::json!([
            { "code": "TWB0001", "severity": "info", "message": "later" },
            { "code": "TWB0001", "severity": "error", "message": "first" },
        ]);
        let diagnostics: Diagnostics = serde_json::from_value(json).unwrap();
        let messages: Vec<_> = diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(messages, ["first", "later"]);
    }
}
