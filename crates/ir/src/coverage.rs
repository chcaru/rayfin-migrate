//! Coverage accounting: what a reader did with every element and attribute of the XML it read.
//!
//! "Nothing is dropped silently" is shown by counting. Every element is counted exactly once,
//! as one of:
//!
//! - **consumed**: represented in the reader's typed form, typed or generically;
//! - **ignored**: inside a subtree on the reader's ignore list, which gives a reason for each
//!   entry;
//! - **unhandled**: seen but not modelled. Each unhandled path is also a diagnostic.
//!
//! Attributes are counted on consumed elements only, in the same three ways. An element or
//! attribute kept only generically counts as consumed and also as `generic`, so
//! `consumed - generic` is what the typed form models with types. Lists are sorted by path.
//!
//! These types describe XML, and any source whose input is XML fills them: a source that is one
//! document, or one that is a package with XML parts, which says which part a path is in at the
//! front of the path. What the three states mean for one format (which paths its reader ignores
//! and why, which codes report what is unhandled, how a path is written) is that source's to
//! say. For a Tableau workbook it is said in [`crate::workbook::coverage`], the path these types
//! were first published under and still have.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Coverage of one document, or of the XML parts of one source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// Element totals.
    pub elements: Counts,
    /// Attribute totals, on consumed elements.
    pub attributes: Counts,
    /// Ignored subtrees, per ignore rule.
    pub ignored: Vec<IgnoredPath>,
    /// Subtrees kept only generically, per path of the subtree root.
    pub generic_elements: Vec<GenericPath>,
    /// Unhandled elements, per path of the unhandled subtree root.
    pub unhandled_elements: Vec<UnhandledElement>,
    /// Unhandled attributes on consumed elements, per element path and attribute.
    pub unhandled_attributes: Vec<UnhandledAttribute>,
    /// Ignored attributes on consumed elements, per element path and attribute.
    pub ignored_attributes: Vec<IgnoredAttribute>,
}

/// Counts of consumed, ignored and unhandled items.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// All items.
    pub total: u64,
    /// Represented in the IR (typed or generically).
    pub consumed: u64,
    /// Of `consumed`, kept only generically (see the module documentation).
    pub generic: u64,
    /// Skipped on purpose.
    pub ignored: u64,
    /// Not modelled.
    pub unhandled: u64,
}

impl Counts {
    /// `part` as a percentage of the total, 100 when there is nothing.
    #[must_use]
    #[allow(clippy::cast_precision_loss, reason = "counts are far below 2^52")]
    pub fn percent(&self, part: u64) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            part as f64 * 100.0 / self.total as f64
        }
    }
}

/// An ignore rule and what it skipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredPath {
    /// The rule: a full path, or `*/<a>[/<b>...]` for a path suffix anywhere.
    pub rule: String,
    /// Why it is ignored.
    pub reason: String,
    /// Subtree roots that matched.
    pub occurrences: u64,
    /// Elements in those subtrees.
    pub elements: u64,
}

/// A path whose elements are kept only generically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenericPath {
    /// Path of the generic subtree root.
    pub path: String,
    /// Number of subtree roots with this path.
    pub occurrences: u64,
    /// Elements in those subtrees, the roots included.
    pub elements: u64,
}

/// An unhandled element path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnhandledElement {
    /// Path of the unhandled element.
    pub path: String,
    /// Number of unhandled elements with this path.
    pub occurrences: u64,
    /// Elements in their subtrees, themselves included.
    pub elements: u64,
}

/// An unhandled attribute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnhandledAttribute {
    /// Path of the element.
    pub path: String,
    /// Attribute name, with a `user:` prefix for the Tableau user namespace.
    pub attribute: String,
    /// Occurrences.
    pub occurrences: u64,
}

/// An ignored attribute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredAttribute {
    /// Path of the element.
    pub path: String,
    /// Attribute name.
    pub attribute: String,
    /// Why it is ignored.
    pub reason: String,
    /// Occurrences.
    pub occurrences: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook;

    #[test]
    fn the_path_under_the_workbook_module_names_the_same_types() {
        // The Tableau reader, and anything written before these types had a home of their own,
        // names them by that path: a value built by one path is a value of the other.
        let counts = workbook::coverage::Counts {
            total: 4,
            consumed: 3,
            generic: 1,
            ignored: 1,
            unhandled: 0,
        };
        let by_the_old_path = workbook::coverage::Coverage {
            elements: counts,
            ignored: vec![workbook::coverage::IgnoredPath {
                rule: "*/thumbnail".to_owned(),
                reason: "a picture of the sheet".to_owned(),
                occurrences: 1,
                elements: 1,
            }],
            generic_elements: vec![workbook::coverage::GenericPath {
                path: "a/b".to_owned(),
                occurrences: 1,
                elements: 1,
            }],
            unhandled_elements: Vec::<workbook::coverage::UnhandledElement>::new(),
            unhandled_attributes: Vec::<workbook::coverage::UnhandledAttribute>::new(),
            ignored_attributes: Vec::<workbook::coverage::IgnoredAttribute>::new(),
            ..workbook::Coverage::default()
        };
        let by_this_path: Coverage = by_the_old_path.clone();
        assert_eq!(by_this_path, by_the_old_path);
        let consumed: Counts = by_this_path.elements;
        assert!((consumed.percent(consumed.consumed) - 75.0).abs() < f64::EPSILON);
    }

    #[test]
    fn a_coverage_serializes_with_the_names_it_has_always_had() {
        let json = serde_json::to_value(Coverage::default()).unwrap();
        let zero = serde_json::json!({
            "total": 0, "consumed": 0, "generic": 0, "ignored": 0, "unhandled": 0,
        });
        assert_eq!(
            json,
            serde_json::json!({
                "elements": zero,
                "attributes": zero,
                "ignored": [],
                "genericElements": [],
                "unhandledElements": [],
                "unhandledAttributes": [],
                "ignoredAttributes": [],
            })
        );
    }
}
