//! Typed references between nodes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A reference to a field, column instance or parameter, as Tableau writes it:
/// `[datasource].[name]`, or `[name]` inside a data source.
///
/// The data source is unbracketed (it compares equal to `datasource@name`); the name keeps its
/// brackets and may itself be compound, such as `[table].[cnt:Rows:qk]` (it compares equal to
/// `column@name` or `column-instance@name`). Parameters are fields of the `Parameters` data
/// source.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct FieldRef {
    /// Data source name, absent for a reference local to a data source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datasource: Option<String>,
    /// Field name, with brackets.
    pub name: String,
}

impl FieldRef {
    /// A reference to `name` in `datasource`.
    #[must_use]
    pub fn new(datasource: Option<&str>, name: &str) -> Self {
        Self {
            datasource: datasource.map(str::to_owned),
            name: name.to_owned(),
        }
    }

    /// Parses `[a]`, `[a].[b]` or `[a].[b].[c]...`. With two or more parts the first is the
    /// data source. Returns `None` unless the whole text is a dot-separated list of bracketed
    /// identifiers (`]]` escapes a `]` inside brackets).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let parts = split_bracketed(text)?;
        match parts.as_slice() {
            [] => None,
            [only] => Some(Self {
                datasource: None,
                name: (*only).to_owned(),
            }),
            [first, ..] => Some(Self {
                datasource: Some(unbracket(first)),
                name: text.get(first.len() + 1..)?.to_owned(),
            }),
        }
    }

    /// Whether this refers to the `Parameters` pseudo data source.
    #[must_use]
    pub fn is_parameter(&self) -> bool {
        self.datasource.as_deref() == Some(PARAMETERS_DATASOURCE)
    }

    /// The reference as Tableau writes it.
    #[must_use]
    pub fn to_xml(&self) -> String {
        match &self.datasource {
            Some(datasource) => format!("{}.{}", bracket(datasource), self.name),
            None => self.name.clone(),
        }
    }
}

/// Name of the pseudo data source that holds the parameters.
pub const PARAMETERS_DATASOURCE: &str = "Parameters";

/// A field Tableau generates for a view, which no data source declares.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum VirtualField {
    /// `[:Measure Names]`: the names of the measures in [`VirtualField::MeasureValues`].
    MeasureNames,
    /// `[Multiple Values]`: the measures of a Measure Values shelf.
    MeasureValues,
    /// `[Latitude (generated)]`.
    Latitude,
    /// `[Longitude (generated)]`.
    Longitude,
    /// `[Geometry (generated)]`.
    Geometry,
    /// `[:Measure Values]` (written in some documents).
    MeasureValuesAlias,
}

impl VirtualField {
    /// Recognizes a generated field by its name (the part after the data source, with
    /// brackets).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "[:Measure Names]" => Some(Self::MeasureNames),
            "[Multiple Values]" => Some(Self::MeasureValues),
            "[:Measure Values]" => Some(Self::MeasureValuesAlias),
            "[Latitude (generated)]" => Some(Self::Latitude),
            "[Longitude (generated)]" => Some(Self::Longitude),
            "[Geometry (generated)]" => Some(Self::Geometry),
            _ => None,
        }
    }
}

/// A reference to a sheet by name: a worksheet, a dashboard or a story, as the context says.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SheetRef(pub String);

impl SheetRef {
    /// The sheet name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Splits `[a].[b]...` into its bracketed parts (brackets included). `None` when the text is
/// not exactly such a list.
#[must_use]
pub fn split_bracketed(text: &str) -> Option<Vec<&str>> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let mut i = 0;
    loop {
        if bytes.get(i) != Some(&b'[') {
            return None;
        }
        let start = i;
        i += 1;
        loop {
            match bytes.get(i) {
                None => return None,
                Some(b']') if bytes.get(i + 1) == Some(&b']') => i += 2,
                Some(b']') => {
                    i += 1;
                    break;
                }
                Some(_) => i += 1,
            }
        }
        parts.push(&text[start..i]);
        match bytes.get(i) {
            None => return Some(parts),
            Some(b'.') => i += 1,
            Some(_) => return None,
        }
    }
}

/// Removes the brackets of `[name]` and unescapes `]]`. Text without brackets is returned as is.
#[must_use]
pub fn unbracket(text: &str) -> String {
    text.strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .map_or_else(|| text.to_owned(), |inner| inner.replace("]]", "]"))
}

/// The text of a member literal as a filter or a manual sort writes it: a quoted string (`"`
/// doubled inside) in which Tableau escapes some characters of field names, such as a leading
/// `#`, with a backslash.
#[must_use]
pub fn unescape_member(member: &str) -> String {
    let quoted = member.trim_matches('"').replace("\"\"", "\"");
    let mut out = String::with_capacity(quoted.len());
    let mut chars = quoted.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// Brackets a name, escaping `]` as `]]`.
#[must_use]
pub fn bracket(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qualified_and_local_references() {
        assert_eq!(
            FieldRef::parse("[Orders].[sum:Sales:qk]"),
            Some(FieldRef::new(Some("Orders"), "[sum:Sales:qk]"))
        );
        assert_eq!(
            FieldRef::parse("[Sales]"),
            Some(FieldRef::new(None, "[Sales]"))
        );
        assert_eq!(
            FieldRef::parse("[ds].[__object__].[cnt:Rows:qk]"),
            Some(FieldRef::new(Some("ds"), "[__object__].[cnt:Rows:qk]"))
        );
        assert_eq!(
            FieldRef::parse("[a]]b].[c.d]"),
            Some(FieldRef::new(Some("a]b"), "[c.d]"))
        );
        assert!(
            FieldRef::parse("[Parameters].[P 1]")
                .unwrap()
                .is_parameter()
        );
    }

    #[test]
    fn rejects_malformed_references() {
        for bad in ["", "Sales", "[Sales", "[a].", "[a]x", "[a].b", "[a]]"] {
            assert_eq!(FieldRef::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn round_trips_to_xml() {
        let reference = FieldRef::new(Some("a]b"), "[x]");
        assert_eq!(reference.to_xml(), "[a]]b].[x]");
        assert_eq!(FieldRef::parse(&reference.to_xml()), Some(reference));
        assert_eq!(unbracket("plain"), "plain");
    }
}
