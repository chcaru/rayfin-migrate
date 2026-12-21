//! Source-neutral observations for checking a rendered page against its source.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::data_app::RegionalSettings;

/// Version of the reference's wire shape.
pub const REFERENCE_VERSION: u32 = 1;

/// A source's captured pages and the conditions under which they were read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    /// [`REFERENCE_VERSION`].
    pub version: u32,
    /// The source's name in the source list.
    pub source: String,
    /// The application and version that produced the readings.
    pub captured_with: String,
    /// Regional settings, when the source recorded them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub regional: Option<RegionalSettings>,
    /// Observed pages.
    pub pages: Vec<PageReference>,
    /// All declared scenarios were attempted.
    pub complete: bool,
}

/// The scenarios recorded for one page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PageReference {
    /// Page name.
    pub page: String,
    /// Recorded visits and movements.
    pub scenarios: Vec<Scenario>,
}

/// A sequence of steps and the observations after them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Scenario {
    /// Scenario identifier.
    pub id: String,
    /// Steps in execution order.
    pub steps: Vec<Step>,
    /// Page-level properties under the source's own names.
    pub state: BTreeMap<String, String>,
    /// Measured window, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<RefRect>,
    /// Observed items.
    pub items: Vec<ItemReference>,
    /// Table state, empty for read-only scenarios.
    pub tables: Vec<TableState>,
}

/// A step that reads a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Step {
    /// Open a page on a record.
    Open {
        /// Page name.
        page: String,
        /// Exact key terms; empty opens without a key restriction.
        at: Vec<KeyTerm>,
    },
    /// Move to a record by position.
    GoTo {
        /// Page name.
        page: String,
        /// Record position.
        position: u32,
    },
}

/// One field of a key used to open a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeyTerm {
    /// Field name.
    pub field: String,
    /// Exact field value.
    pub value: ExactValue,
}

/// Independently observed content and layout of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemReference {
    /// Item name.
    pub item: String,
    /// Record position for an item in a repeated detail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<u32>,
    /// Observed rectangle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<RefRect>,
    /// Shown text, when readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Underlying value, when readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<ExactValue>,
    /// Rows in the source's observed order, when readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Vec<ExactValue>>>,
    /// Visibility and interaction state, when read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<ItemState>,
    /// Source-specific properties under their own names.
    pub properties: BTreeMap<String, String>,
    /// Reason an item cannot be judged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_judged: Option<String>,
    /// Numeric error while reading the item from Access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_error: Option<i32>,
}

/// An item's visible and interactive state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemState {
    /// Whether the item is shown.
    pub visible: bool,
    /// Whether the item is enabled.
    pub enabled: bool,
    /// Whether the item is locked.
    pub locked: bool,
}

/// Source values without loss of decimal precision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExactValue {
    /// A null value, distinct from an unread item.
    Null,
    /// A boolean.
    Boolean {
        /// Observed boolean value.
        value: bool,
    },
    /// A string.
    Text {
        /// Observed string.
        value: String,
    },
    /// A decimal, including whole numbers.
    Number {
        /// Decimal representation.
        decimal: String,
        /// Fractional digit count.
        scale: u32,
    },
    /// A local date and time.
    DateTime {
        /// ISO 8601 without a zone.
        value: String,
    },
}

/// A measured rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RefRect {
    /// Unit of all coordinates and dimensions.
    pub unit: RectUnit,
    /// Left edge.
    pub left: i64,
    /// Top edge.
    pub top: i64,
    /// Width.
    pub width: i64,
    /// Height.
    pub height: i64,
}

/// Rectangle units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RectUnit {
    /// Twips.
    Twips,
    /// Pixels.
    Px,
}

/// A table's recorded row count and hashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TableState {
    /// Table name.
    pub table: String,
    /// Number of rows.
    pub count: u64,
    /// The row hashes.
    pub row_hashes: Vec<String>,
}
