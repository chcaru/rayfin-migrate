//! Styles and formatting. Generic: a style rule is kept as its element and a list of format
//! settings and encodings, not as a typed model of every formatting attribute.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{FormattedText, KeyValue};

/// Workbook-level styles, palettes and preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookStyle {
    /// Workbook style rules (`workbook/style/style-rule`), in document order. Default fonts
    /// and colors live here (for example `format attr='font-family'`).
    pub rules: Vec<StyleRule>,
    /// Style theme (`style-theme`), for example `clean`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<StyleTheme>,
    /// Custom color palettes (`preferences/color-palette`), in document order.
    pub color_palettes: Vec<ColorPalette>,
    /// Preferences (`preferences/preference`), in document order.
    pub preferences: Vec<KeyValue>,
}

/// The style theme of a workbook (`<style-theme>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StyleTheme {
    /// Theme name (`name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `value`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// A style rule (`<style-rule element='...'>`): formatting of one element of a view, sheet,
/// zone or data source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StyleRule {
    /// The styled element (`element`), for example `cell`, `header`, `axis`, `title`, `mark`.
    pub element: String,
    /// Format settings (`<format>`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<Format>,
    /// Encodings (`<encoding>`): axis, color and shape settings, in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub encodings: Vec<StyleEncoding>,
}

/// One format setting (`<format>`), also used for zone styles (`zone-style/format`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Format {
    /// Attribute (`attr`), for example `font-family`, `color`, `border-style`.
    pub attr: String,
    /// Value (`value`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Field the setting applies to (`field`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Scope (`scope`), for example `rows` or `cols`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// `class`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// `data-class`, for example `total` or `subtotal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_class: Option<String>,
    /// `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_id: Option<String>,
    /// Formatted text value (for example a custom axis title).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<FormattedText>,
}

/// An encoding in a style rule (`<encoding>`). Generic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StyleEncoding {
    /// All attributes (`attr`, `field`, `type`, `palette`, axis range settings and so on),
    /// by name.
    pub attributes: BTreeMap<String, String>,
    /// Value-to-visual maps (`map`, `map-pri`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub maps: Vec<EncodingMap>,
    /// A custom palette (`color-palette`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<ColorPalette>,
}

/// A map from field values to a visual value (`<map to='...'>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EncodingMap {
    /// The visual value (`to`), for example a color.
    pub to: String,
    /// Whether this is a priority map (`map-pri`).
    pub priority: bool,
    /// Field values (`bucket`), Tableau literals in document order. A `multibucket` (a tuple
    /// of values) is one entry per bucket inside it, listed in
    /// [`EncodingMap::multi_buckets`] instead.
    pub buckets: Vec<String>,
    /// Tuples of values (`multibucket`), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multi_buckets: Vec<Vec<String>>,
}

/// A color palette (`<color-palette>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ColorPalette {
    /// Name (`name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Type (`type`): `regular`, `ordered-sequential` or `ordered-diverging`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette_type: Option<String>,
    /// `custom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<bool>,
    /// Colors in order, for example `#4e79a7`.
    pub colors: Vec<String>,
}
