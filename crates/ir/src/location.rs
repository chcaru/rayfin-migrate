//! Positions in source files.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

/// One component: any characters but `/`, `:` and `\`, at least one, and not `.` or `..`.
const DOCUMENT_PATH_PATTERN: &str = r"^(?:[^/:\\.][^/:\\]*|\.[^/:\\.][^/:\\]*|\.\.[^/:\\]+)(?:/(?:[^/:\\.][^/:\\]*|\.[^/:\\.][^/:\\]*|\.\.[^/:\\]+))*$";

/// A half-open byte range `[start, end)` in a source document.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    /// Offset of the first byte.
    pub start: u64,
    /// Offset one past the last byte.
    pub end: u64,
}

impl Span {
    /// Creates a span from its bounds.
    #[must_use]
    pub const fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }

    /// The number of bytes covered.
    #[must_use]
    pub const fn len(self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    /// Whether the span covers no bytes.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }
}

/// The name of one document of a source that has many: the part's path within the source.
///
/// The path is relative and its components are separated by `/`. It is refused when it is
/// empty, when a component is empty (so it neither starts nor ends with `/`, and holds no
/// `//`), when a component is `.` or `..`, and when it holds a `:` or a `\` anywhere. A path
/// that passes cannot be absolute, cannot name a drive or a host, and cannot climb out of the
/// source, on any platform. The rule is checked when a path is made and when one is read from
/// JSON, so a location never carries one that fails it.
///
/// Beyond that the path is an opaque name: every other character passes as it is, nothing
/// parses it further, and it serializes as a plain string.
///
/// ```
/// use rfm_ir::DocumentPath;
///
/// let part = DocumentPath::new("objects/table[Order Details].xml")?;
/// assert_eq!(part.as_str(), "objects/table[Order Details].xml");
/// assert!(DocumentPath::new("/etc/hosts").is_err());
/// assert!(DocumentPath::new("objects/../../outside.xml").is_err());
/// assert!(DocumentPath::new(r"C:\reports\orders.xml").is_err());
/// # Ok::<(), rfm_ir::DocumentPathError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DocumentPath(String);

impl DocumentPath {
    /// Checks `path` against the rule and keeps it.
    ///
    /// # Errors
    ///
    /// Returns what the path breaks: see [`DocumentPathError`].
    pub fn new(path: impl Into<String>) -> Result<Self, DocumentPathError> {
        let path = path.into();
        validate(&path)?;
        Ok(Self(path))
    }

    /// The path as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The first rule `path` breaks, if it breaks one.
fn validate(path: &str) -> Result<(), DocumentPathError> {
    if path.is_empty() {
        return Err(DocumentPathError::Empty);
    }
    if path.contains('\\') {
        return Err(DocumentPathError::Backslash);
    }
    if path.contains(':') {
        return Err(DocumentPathError::Colon);
    }
    if path.starts_with('/') {
        return Err(DocumentPathError::Absolute);
    }
    for component in path.split('/') {
        if component.is_empty() {
            return Err(DocumentPathError::EmptyComponent);
        }
        if matches!(component, "." | "..") {
            return Err(DocumentPathError::DotComponent);
        }
    }
    Ok(())
}

impl fmt::Display for DocumentPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for DocumentPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for DocumentPath {
    type Err = DocumentPathError;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        Self::new(path)
    }
}

impl TryFrom<String> for DocumentPath {
    type Error = DocumentPathError;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        Self::new(path)
    }
}

impl From<DocumentPath> for String {
    fn from(path: DocumentPath) -> Self {
        path.0
    }
}

impl JsonSchema for DocumentPath {
    fn schema_name() -> Cow<'static, str> {
        "DocumentPath".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "The name of one document of a source that has many: the part's path \
                within the source. Relative, with `/` between its components; no component is \
                empty, `.` or `..` (so it neither starts nor ends with `/`), and it holds no `:` \
                and no `\\`. Otherwise an opaque name.",
            "pattern": DOCUMENT_PATH_PATTERN,
        })
    }
}

/// Why a string is not a valid [`DocumentPath`]: the first rule it breaks.
///
/// The error says which rule and never repeats the string. A part's name can hold a name its
/// author gave, and the reader that was refused already has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DocumentPathError {
    /// The path is empty.
    #[error("a document path is empty")]
    Empty,
    /// The path holds a `\`: components are separated by `/` only.
    #[error("a document path holds a `\\`; its components are separated by `/`")]
    Backslash,
    /// The path holds a `:`, as a drive, a scheme or a stream name would.
    #[error("a document path holds a `:`")]
    Colon,
    /// The path starts with `/`.
    #[error("a document path starts with `/`; it is relative to its source")]
    Absolute,
    /// A component is empty: the path ends with `/` or holds `//`.
    #[error("a document path has an empty component")]
    EmptyComponent,
    /// A component is `.` or `..`.
    #[error("a document path has a `.` or `..` component")]
    DotComponent,
}

/// Where an IR node came from in its source: which document, and where in it.
///
/// A source that is one document leaves [`document`](Self::document) unset; the document is
/// then the one the source's reader returns. For a workbook it is the workbook XML as returned
/// by `rfm-tableau`, so for a packaged workbook the offsets refer to the `.twb` inside the
/// archive, not to the archive itself. A source that is a package or a folder of many parts
/// sets `document` on every location.
///
/// Offsets, lines and columns refer to the document's text as its reader decodes it: UTF-8,
/// without a byte-order mark, whatever the encoding of the file.
///
/// The location says where a construct is. What the construct is (an object, or a table and its
/// field) is the [`NodeId`](crate::NodeId) beside it, the diagnostic's
/// [`node`](crate::Diagnostic::node), never a part of the location.
///
/// Locations order by their fields in the order below, so the diagnostics of a source of many
/// documents sort by document, then by position in it.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SourceLocation {
    /// The document, for a source of many: the part's path within the source, relative, with
    /// `/` separators. Absent for a source that is one document.
    ///
    /// It is an opaque name: nothing parses it. It is never a path on the machine that read the
    /// source. [`DocumentPath`] refuses one that is absolute or climbs out of the source, so a
    /// source's reader refuses such a part before it reports anything located in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<DocumentPath>,
    /// Byte range of the construct in the document. Empty, at the start, for the document as a
    /// whole.
    pub span: Span,
    /// 1-based line of `span.start`.
    pub line: u32,
    /// 1-based column of `span.start`, counted in Unicode scalar values.
    pub column: u32,
    /// Path of the construct in the document's own structure: the format's names for its
    /// elements or blocks, with 1-based positions among same-named siblings, for example
    /// `/workbook/worksheets/worksheet[3]`. Empty for the document as a whole, and where the
    /// document has no such structure.
    ///
    /// It holds the format's vocabulary only. A name that the author of the file gave (an
    /// object, a control, a field) belongs in the node's identifier, not here.
    pub path: String,
}

impl SourceLocation {
    /// The location of a document as a whole, for a finding about a part and not about a
    /// construct in it (a part of no known kind, a part that cannot be read): an empty span at
    /// its start, line 1, column 1 and an empty path.
    ///
    /// ```
    /// use rfm_ir::{DocumentPath, SourceLocation};
    ///
    /// let part = DocumentPath::new("parts/orders.xml")?;
    /// let location = SourceLocation::whole_document(part.clone());
    /// assert_eq!(location.document, Some(part));
    /// assert!(location.span.is_empty() && location.path.is_empty());
    /// # Ok::<(), rfm_ir::DocumentPathError>(())
    /// ```
    #[must_use]
    pub fn whole_document(document: DocumentPath) -> Self {
        Self {
            document: Some(document),
            span: Span::new(0, 0),
            line: 1,
            column: 1,
            path: String::new(),
        }
    }

    /// This location, in the given document of a source of many.
    #[must_use]
    pub fn with_document(mut self, document: DocumentPath) -> Self {
        self.document = Some(document);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_one_document() -> SourceLocation {
        SourceLocation {
            document: None,
            span: Span::new(10, 42),
            line: 3,
            column: 5,
            path: "/workbook/worksheets/worksheet[3]".to_owned(),
        }
    }

    #[test]
    fn a_location_in_a_source_of_one_document_serializes_as_it_always_has() {
        let location = in_one_document();
        let json = serde_json::to_value(&location).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "span": { "start": 10, "end": 42 },
                "line": 3,
                "column": 5,
                "path": "/workbook/worksheets/worksheet[3]",
            })
        );
        // The text too, byte for byte: no key is added and none moves.
        assert_eq!(
            serde_json::to_string(&location).unwrap(),
            r#"{"span":{"start":10,"end":42},"line":3,"column":5,"path":"/workbook/worksheets/worksheet[3]"}"#
        );
        assert_eq!(
            serde_json::from_value::<SourceLocation>(json).unwrap(),
            location
        );
    }

    fn part(path: &str) -> DocumentPath {
        DocumentPath::new(path).unwrap()
    }

    #[test]
    fn a_location_in_a_source_of_many_documents_names_its_document() {
        // A part's name is opaque: brackets, an escaped space and a quote pass through.
        let document = "template/database/objects/table[Order_x0020_Details]'.xml";
        let location = in_one_document().with_document(part(document));
        let json = serde_json::to_value(&location).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "document": document,
                "span": { "start": 10, "end": 42 },
                "line": 3,
                "column": 5,
                "path": "/workbook/worksheets/worksheet[3]",
            })
        );
        assert!(
            serde_json::to_string(&location)
                .unwrap()
                .starts_with(r#"{"document":"template/"#)
        );
        assert_eq!(
            serde_json::from_value::<SourceLocation>(json).unwrap(),
            location
        );
    }

    #[test]
    fn a_whole_document_is_an_empty_span_at_its_start() {
        let location = SourceLocation::whole_document(part("forms/Orders.txt"));
        assert_eq!(
            serde_json::to_value(&location).unwrap(),
            serde_json::json!({
                "document": "forms/Orders.txt",
                "span": { "start": 0, "end": 0 },
                "line": 1,
                "column": 1,
                "path": "",
            })
        );
        assert_eq!(
            location,
            SourceLocation {
                document: None,
                span: Span::new(0, 0),
                line: 1,
                column: 1,
                path: String::new(),
            }
            .with_document(part("forms/Orders.txt"))
        );
    }

    #[test]
    fn a_document_path_that_names_a_part_is_kept_as_written() {
        for path in [
            "a",
            "parts/orders.xml",
            "template/database/objects/table[Order_x0020_Details]'.xml",
            "Sales.Report/pages/one page/visual.json",
            "données/été 😀.xml",
            // A dot is refused only as a whole component.
            ".hidden",
            "..a",
            "...",
            "a./.b/c..",
            " ",
            "a b/ c",
            "a\tb",
            "%2e%2e/a",
        ] {
            let document = DocumentPath::new(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
            assert_eq!(document.as_str(), path);
            assert_eq!(document.to_string(), path);
            assert_eq!(path.parse::<DocumentPath>().unwrap(), document);
            assert_eq!(DocumentPath::try_from(path.to_owned()).unwrap(), document);
            assert_eq!(String::from(document.clone()), path);
            // As JSON it is the string, and it reads back.
            let json = serde_json::to_value(&document).unwrap();
            assert_eq!(json, serde_json::Value::from(path));
            assert_eq!(
                serde_json::from_value::<DocumentPath>(json).unwrap(),
                document
            );
        }
    }

    #[test]
    fn a_document_path_that_breaks_the_rule_is_refused_with_the_rule_it_breaks() {
        let empty = DocumentPathError::Empty;
        let backslash = DocumentPathError::Backslash;
        let colon = DocumentPathError::Colon;
        let absolute = DocumentPathError::Absolute;
        let empty_component = DocumentPathError::EmptyComponent;
        let dot_component = DocumentPathError::DotComponent;
        let cases: [(&str, DocumentPathError); 31] = [
            ("", empty),
            // Absolute, on any platform.
            ("/", absolute),
            ("/etc/hosts", absolute),
            ("//server/share/a.xml", absolute),
            (r"C:\reports\orders.xml", backslash),
            (r"\\server\share\a.xml", backslash),
            (r"\orders.xml", backslash),
            ("C:/reports/orders.xml", colon),
            ("c:orders.xml", colon),
            ("file:///etc/hosts", colon),
            ("https://example.com/a.xml", colon),
            // A stream or a device, and a colon anywhere else.
            ("orders.xml:stream", colon),
            ("a/b:c/d", colon),
            ("NUL:", colon),
            // Another separator, anywhere.
            (r"parts\orders.xml", backslash),
            (r"parts/orders\..\..\outside.xml", backslash),
            (r"a\", backslash),
            // An empty component.
            ("parts/", empty_component),
            ("parts//orders.xml", empty_component),
            ("a/b/", empty_component),
            // Staying in place and climbing out.
            (".", dot_component),
            ("..", dot_component),
            ("./orders.xml", dot_component),
            ("../orders.xml", dot_component),
            ("parts/./orders.xml", dot_component),
            ("parts/../orders.xml", dot_component),
            ("parts/..", dot_component),
            ("parts/.", dot_component),
            ("a/../../outside.xml", dot_component),
            // The first rule broken is the one named.
            (r"/a\b:c", backslash),
            ("/a:b/../", colon),
        ];
        for (path, expected) in cases {
            assert_eq!(DocumentPath::new(path), Err(expected), "{path:?}");
            assert_eq!(path.parse::<DocumentPath>(), Err(expected), "{path:?}");
            assert_eq!(
                DocumentPath::try_from(path.to_owned()),
                Err(expected),
                "{path:?}"
            );
            // Read from JSON, alone and in a location, it is refused with the same words.
            let alone = serde_json::from_value::<DocumentPath>(serde_json::Value::from(path));
            assert_eq!(
                alone.unwrap_err().to_string(),
                expected.to_string(),
                "{path:?}"
            );
            let located = serde_json::from_value::<SourceLocation>(serde_json::json!({
                "document": path,
                "span": { "start": 0, "end": 0 }, "line": 1, "column": 1, "path": "",
            }));
            assert_eq!(
                located.unwrap_err().to_string(),
                expected.to_string(),
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_refusal_names_the_rule_and_never_repeats_the_path() {
        let said = |path: &str| DocumentPath::new(path).unwrap_err().to_string();
        assert_eq!(said(""), "a document path is empty");
        assert_eq!(
            said(r"C\Ada Lovelace"),
            r"a document path holds a `\`; its components are separated by `/`"
        );
        assert_eq!(said("Ada Lovelace:b"), "a document path holds a `:`");
        assert_eq!(
            said("/Ada Lovelace"),
            "a document path starts with `/`; it is relative to its source"
        );
        assert_eq!(
            said("Ada Lovelace//b"),
            "a document path has an empty component"
        );
        assert_eq!(
            said("Ada Lovelace/../b"),
            "a document path has a `.` or `..` component"
        );
        // Not in the form a failed `unwrap` or a log prints either.
        let debug = format!("{:?}", DocumentPath::new("Ada Lovelace/../b").unwrap_err());
        assert_eq!(debug, "DotComponent");
    }

    #[test]
    fn a_document_that_is_not_a_string_is_refused() {
        for document in [
            serde_json::json!(7),
            serde_json::json!(["a"]),
            serde_json::json!({}),
        ] {
            let located = serde_json::from_value::<SourceLocation>(serde_json::json!({
                "document": document,
                "span": { "start": 0, "end": 0 }, "line": 1, "column": 1, "path": "",
            }));
            assert!(located.is_err(), "{document}");
        }
    }

    #[test]
    fn a_document_that_is_null_or_absent_reads_as_none() {
        let absent = serde_json::json!({
            "span": { "start": 1, "end": 2 }, "line": 1, "column": 2, "path": "/a",
        });
        let mut null = absent.clone();
        null["document"] = serde_json::Value::Null;
        for json in [absent, null] {
            let location: SourceLocation = serde_json::from_value(json).unwrap();
            assert_eq!(location.document, None);
        }
    }

    #[test]
    fn locations_order_by_document_then_by_position() {
        let at = |document: Option<&str>, start: u64| SourceLocation {
            document: document.map(part),
            span: Span::new(start, start + 1),
            line: 1,
            column: 1,
            path: String::new(),
        };
        // Within one document, and with no document at all, the order is by position, as it
        // was before a location could name its document.
        assert!(at(None, 1) < at(None, 2));
        assert!(at(Some("a"), 1) < at(Some("a"), 2));
        // Across documents, the document decides before the position.
        assert!(at(Some("a"), 9) < at(Some("b"), 1));
        assert!(at(None, 9) < at(Some("a"), 1));
        let mut sorted = vec![
            at(Some("b"), 1),
            at(Some("a"), 2),
            at(None, 5),
            at(Some("a"), 1),
        ];
        sorted.sort();
        assert_eq!(
            sorted,
            [
                at(None, 5),
                at(Some("a"), 1),
                at(Some("a"), 2),
                at(Some("b"), 1)
            ]
        );
    }

    #[test]
    fn span_length_saturates() {
        assert_eq!(Span::new(3, 7).len(), 4);
        assert!(Span::new(7, 3).is_empty());
    }
}
