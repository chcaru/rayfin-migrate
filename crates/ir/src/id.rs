//! Stable identifiers of IR nodes.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

const KIND_SEPARATOR: char = ':';
const SEGMENT_SEPARATOR: char = '/';
const NODE_ID_PATTERN: &str = "^[a-z][a-z0-9-]*:(?:[^%]|%25|%2F)*$";

/// The kind prefix of a [`NodeId`], such as `ds` (data source), `col` (column), `ws`
/// (worksheet) or `zone` (dashboard zone).
///
/// A kind matches `[a-z][a-z0-9-]*`. Kinds are fixed vocabulary of the code, not input, so they
/// are declared as constants, which moves the validity check to compile time:
///
/// ```
/// use rfm_ir::NodeKind;
///
/// const WORKSHEET: NodeKind = NodeKind::new("ws");
/// assert_eq!(WORKSHEET.as_str(), "ws");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeKind(&'static str);

impl NodeKind {
    /// Creates a kind from a string literal.
    ///
    /// # Panics
    ///
    /// Panics if `kind` does not match `[a-z][a-z0-9-]*`. In a `const` item the panic is a
    /// compile error, which is how kinds are meant to be declared.
    #[must_use]
    pub const fn new(kind: &'static str) -> Self {
        assert!(
            is_valid_kind(kind),
            "a node kind must match [a-z][a-z0-9-]*"
        );
        Self(kind)
    }

    /// The kind as a string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

const fn is_valid_kind(kind: &str) -> bool {
    let bytes = kind.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        if !(b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return false;
        }
        i += 1;
    }
    true
}

/// A stable identifier of an IR node: a [`NodeKind`] and a path of one or more segments, written
/// `kind:segment/segment/...`.
///
/// Examples: `ds:Orders`, `col:Orders/Amount`, `ws:Monthly Trend`, `zone:Overview/14`.
///
/// Segments are arbitrary strings (usually names from the source file). In the written form,
/// `%` is escaped as `%25` and `/` as `%2F`, and nothing else is escaped, so every
/// (kind, segments) pair has exactly one written form and vice versa. Identifiers are therefore
/// safe to compare, sort and use as map keys by their string value, and they serialize as plain
/// strings. Ordering is the byte order of the written form.
///
/// ```
/// use rfm_ir::{NodeId, NodeKind};
///
/// const DATASOURCE: NodeKind = NodeKind::new("ds");
/// const COLUMN: NodeKind = NodeKind::new("col");
///
/// let ds = NodeId::root(DATASOURCE, "Orders");
/// let col = ds.child(COLUMN, "Cost/Unit");
/// assert_eq!(col.as_str(), "col:Orders/Cost%2FUnit");
/// assert_eq!(col.segments().collect::<Vec<_>>(), ["Orders", "Cost/Unit"]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct NodeId(String);

impl NodeId {
    /// Creates an identifier with a single path segment.
    #[must_use]
    pub fn root(kind: NodeKind, segment: &str) -> Self {
        let mut id = String::with_capacity(kind.0.len() + 1 + segment.len());
        id.push_str(kind.0);
        id.push(KIND_SEPARATOR);
        escape_into(segment, &mut id);
        Self(id)
    }

    /// Creates an identifier from a kind and a non-empty sequence of path segments.
    ///
    /// # Errors
    ///
    /// Returns [`NodeIdError::NoSegments`] if `segments` is empty.
    pub fn new<I, S>(kind: NodeKind, segments: I) -> Result<Self, NodeIdError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut id = String::from(kind.0);
        id.push(KIND_SEPARATOR);
        let mut count = 0_usize;
        for segment in segments {
            if count > 0 {
                id.push(SEGMENT_SEPARATOR);
            }
            escape_into(segment.as_ref(), &mut id);
            count += 1;
        }
        if count == 0 {
            return Err(NodeIdError::NoSegments);
        }
        Ok(Self(id))
    }

    /// Creates an identifier of `kind` whose path is this identifier's path plus `segment`.
    ///
    /// The kind of `self` is not part of the result: the child of `ds:A` with kind `col` and
    /// segment `B` is `col:A/B`.
    #[must_use]
    pub fn child(&self, kind: NodeKind, segment: &str) -> Self {
        let path = self.path();
        let mut id = String::with_capacity(kind.0.len() + path.len() + segment.len() + 2);
        id.push_str(kind.0);
        id.push(KIND_SEPARATOR);
        id.push_str(path);
        id.push(SEGMENT_SEPARATOR);
        escape_into(segment, &mut id);
        Self(id)
    }

    /// Parses the written form of an identifier.
    ///
    /// # Errors
    ///
    /// Returns an error if the kind prefix is missing or invalid, or if a `%` is not part of
    /// one of the two escapes `%25` and `%2F`.
    pub fn parse(id: &str) -> Result<Self, NodeIdError> {
        validate(id)?;
        Ok(Self(id.to_owned()))
    }

    /// The written form, `kind:segment/segment/...`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The kind prefix.
    #[must_use]
    pub fn kind(&self) -> &str {
        self.split().0
    }

    /// The path in its written (escaped) form: everything after `kind:`.
    #[must_use]
    pub fn path(&self) -> &str {
        self.split().1
    }

    /// The path segments, unescaped.
    pub fn segments(&self) -> impl Iterator<Item = Cow<'_, str>> {
        self.path().split(SEGMENT_SEPARATOR).map(unescape)
    }

    fn split(&self) -> (&str, &str) {
        // Every constructor guarantees the separator, so the fallback is never taken.
        self.0
            .split_once(KIND_SEPARATOR)
            .unwrap_or((self.0.as_str(), ""))
    }
}

fn validate(id: &str) -> Result<(), NodeIdError> {
    let Some((kind, path)) = id.split_once(KIND_SEPARATOR) else {
        return Err(NodeIdError::MissingKind { id: id.to_owned() });
    };
    if !is_valid_kind(kind) {
        return Err(NodeIdError::InvalidKind { id: id.to_owned() });
    }
    let bytes = path.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%' && !matches!(bytes.get(i + 1..i + 3), Some(b"25" | b"2F")) {
            return Err(NodeIdError::InvalidEscape { id: id.to_owned() });
        }
    }
    Ok(())
}

fn escape_into(segment: &str, out: &mut String) {
    for c in segment.chars() {
        match c {
            '%' => out.push_str("%25"),
            '/' => out.push_str("%2F"),
            _ => out.push(c),
        }
    }
}

fn unescape(segment: &str) -> Cow<'_, str> {
    if !segment.contains('%') {
        return Cow::Borrowed(segment);
    }
    let mut out = String::with_capacity(segment.len());
    let mut rest = segment;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let escape = rest.get(i..i + 3).unwrap_or_default();
        out.push(if escape == "%2F" { '/' } else { '%' });
        rest = rest.get(i + 3..).unwrap_or_default();
    }
    out.push_str(rest);
    Cow::Owned(out)
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for NodeId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for NodeId {
    type Err = NodeIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<String> for NodeId {
    type Error = NodeIdError;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        validate(&id)?;
        Ok(Self(id))
    }
}

impl From<NodeId> for String {
    fn from(id: NodeId) -> Self {
        id.0
    }
}

impl JsonSchema for NodeId {
    fn schema_name() -> Cow<'static, str> {
        "NodeId".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Stable identifier of an IR node, written `kind:segment/segment/...`. \
                In segments, `%` is escaped as `%25` and `/` as `%2F`.",
            "pattern": NODE_ID_PATTERN,
        })
    }
}

/// Why a string is not a valid [`NodeId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NodeIdError {
    /// The string has no `:` separating the kind from the path.
    #[error("node id {id:?} has no `kind:` prefix")]
    MissingKind {
        /// The rejected string.
        id: String,
    },
    /// The kind does not match `[a-z][a-z0-9-]*`.
    #[error("node id {id:?} has an invalid kind; expected [a-z][a-z0-9-]*")]
    InvalidKind {
        /// The rejected string.
        id: String,
    },
    /// A `%` in the path is not part of `%25` or `%2F`.
    #[error("node id {id:?} contains a `%` that is not part of `%25` or `%2F`")]
    InvalidEscape {
        /// The rejected string.
        id: String,
    },
    /// An identifier was constructed from an empty list of segments.
    #[error("a node id needs at least one path segment")]
    NoSegments,
}

#[cfg(test)]
mod tests {
    use super::*;

    const DS: NodeKind = NodeKind::new("ds");
    const COL: NodeKind = NodeKind::new("col");
    const ZONE: NodeKind = NodeKind::new("zone");

    #[test]
    fn builds_the_documented_examples() {
        let ds = NodeId::root(DS, "Orders");
        assert_eq!(ds.as_str(), "ds:Orders");
        assert_eq!(ds.child(COL, "Amount").as_str(), "col:Orders/Amount");
        assert_eq!(
            NodeId::new(ZONE, ["Overview", "14"]).unwrap().as_str(),
            "zone:Overview/14"
        );
    }

    #[test]
    fn escapes_separators_and_round_trips() {
        let id = NodeId::new(COL, ["a/b", "100%", "x:y", "", "%2F"]).unwrap();
        assert_eq!(id.as_str(), "col:a%2Fb/100%25/x:y//%252F");
        assert_eq!(id.kind(), "col");
        assert_eq!(
            id.segments().collect::<Vec<_>>(),
            ["a/b", "100%", "x:y", "", "%2F"]
        );
        assert_eq!(NodeId::parse(id.as_str()).unwrap(), id);
    }

    #[test]
    fn rejects_empty_segment_list() {
        assert_eq!(
            NodeId::new(DS, std::iter::empty::<&str>()),
            Err(NodeIdError::NoSegments)
        );
    }

    #[test]
    fn rejects_malformed_strings() {
        for bad in [
            "no-kind", ":x", "Ds:x", "1ds:x", "d s:x", "ds:a%", "ds:a%2", "ds:a%2f", "ds:%41",
        ] {
            assert!(NodeId::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn serializes_as_a_plain_string_and_validates_on_read() {
        let id = NodeId::root(DS, "a/b");
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, r#""ds:a%2Fb""#);
        assert_eq!(serde_json::from_str::<NodeId>(&json).unwrap(), id);
        assert!(serde_json::from_str::<NodeId>(r#""ds:50%""#).is_err());
    }

    #[test]
    fn orders_by_written_form() {
        let mut ids = [
            NodeId::root(DS, "b"),
            NodeId::root(COL, "z"),
            NodeId::root(DS, "a"),
        ];
        ids.sort();
        let written: Vec<_> = ids.iter().map(NodeId::as_str).collect();
        assert_eq!(written, ["col:z", "ds:a", "ds:b"]);
    }
}
