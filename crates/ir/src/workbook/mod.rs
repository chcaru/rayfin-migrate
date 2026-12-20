//! Source workbook IR: a Tableau workbook in Tableau's own terms.
//!
//! This is what `rfm-tableau` extracts from the workbook XML and what every later stage reads.
//! It is typed where the meaning is known and generic where it is not (see below), and it never
//! resolves semantics: formulas stay text, filters are not assigned to query stages, and
//! references are typed but not followed.
//!
//! # Nodes, identifiers and locations
//!
//! Every entity carries a stable [`NodeId`](crate::NodeId) and the
//! [`SourceLocation`](crate::SourceLocation) of the XML element it came from. The node kinds are
//! listed in [`kind`]. Small value objects that only make sense inside their parent (a list
//! member, a text run, a join clause, a style format) carry neither; their parent's location
//! covers them.
//!
//! # Names and references
//!
//! Names are kept exactly as Tableau writes them. Field names keep their square brackets
//! (`[Sales]`, `[sum:Sales:qk]`), so they compare equal to the `name` attributes in the XML;
//! data source, sheet and dashboard names are plain. A place where the XML refers to something
//! else holds a typed reference ([`FieldRef`] for fields, column instances and parameters,
//! [`SheetRef`] for worksheets, dashboards and stories, plain names for data sources) that the
//! extractor checks; a reference that does not resolve is reported as a diagnostic, never
//! dropped.
//!
//! # Open vocabularies
//!
//! Attribute values from an open-ended vocabulary are enums with an explicit `Unknown(String)`
//! variant that keeps the value verbatim, so later stages can match exhaustively and a value
//! is never mapped to a default silently. Known values serialize as camelCase strings and
//! unknown ones as `{"unknown": "<verbatim>"}`.
//!
//! # What is generic
//!
//! - Style rules ([`style::StyleRule`]): element, attribute, value and scope, not a typed model
//!   of every formatting attribute.
//! - Connection metadata records ([`datasource::MetadataRecord`]): their leaf children as a map.
//! - Annotation anchor points, story point deltas and the data graph ([`GenericElement`]).
//! - Tableau UI hints on group filters (`user:` attributes) as a map.
//! - Tableau literals (parameter values, filter members, bin values) are verbatim strings such
//!   as `"Furniture"` (with the quotes), `#2024-01-01#` or `%null%`.

mod enums;

pub mod action;
pub mod coverage {
    //! Coverage of the source XML by the extractor.
    //!
    //! Every element of the workbook XML is counted exactly once, as one of:
    //!
    //! - **consumed**: represented in the IR, typed or generically (a
    //!   [`GenericElement`](super::GenericElement), a style rule, a metadata record and so on count
    //!   as consumed);
    //! - **ignored**: inside a subtree on the extractor's ignore list, which gives a reason for
    //!   each entry (window state, thumbnails, server locations and the like);
    //! - **unhandled**: seen but not modelled. Each unhandled path is also a `TWB0101`
    //!   diagnostic. An unhandled element's descendants are counted as unhandled under the path of
    //!   the unhandled element (the subtree root).
    //!
    //! Attributes are tracked on consumed elements only: each is consumed (read into the IR),
    //! ignored (on the attribute ignore list, for example credentials and timestamps) or
    //! unhandled (a `TWB0102` diagnostic). Attributes of ignored and unhandled elements are not
    //! counted. Namespace declarations (`xmlns`, `xmlns:user`) are not attributes here.
    //!
    //! Consumed is further split: an element or attribute kept only generically (inside a
    //! [`GenericElement`](super::GenericElement), or as an attribute map such as a forecast's
    //! settings or a group filter's `user:` hints) counts as consumed and also as `generic`, so
    //! `consumed - generic` is what the IR models with types. Style rules and formats are typed
    //! as rules (element, attribute, value, scope) and do not count as generic.
    //!
    //! Paths are element-name paths from the root, such as
    //! `workbook/worksheets/worksheet/table/panes/pane/mark`, with immediate repetitions of a
    //! recursive element collapsed to one (`zones/zone/zone/zone` is written `zones/zone`) and
    //! Tableau's feature-flag prefixes (`_.fcp.<Flag>.true...`) removed. Lists are sorted by path.
    //!
    //! The types themselves are [`crate::coverage`]'s: this module is the path they were first
    //! published under, kept so that nothing that names it changes.

    pub use crate::coverage::*;
}
pub mod dashboard;
pub mod datasource;
pub mod kind;
pub mod parameter;
pub mod reference;
pub mod style;
pub mod text;
pub mod window;
pub mod worksheet;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{NodeId, SourceLocation};

pub use action::Action;
pub use coverage::Coverage;
pub use dashboard::{Dashboard, Story};
pub use datasource::DataSource;
pub use enums::*;
pub use parameter::Parameter;
pub use reference::{FieldRef, SheetRef, VirtualField};
pub use style::WorkbookStyle;
pub use text::FormattedText;
pub use window::Window;
pub use worksheet::Worksheet;

/// A Tableau workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Workbook {
    /// Node id, always `wb:workbook`.
    pub id: NodeId,
    /// The root `<workbook>` element.
    pub location: SourceLocation,
    /// Document format version (`version`), for example `18.1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Build of Tableau that last saved the workbook (`source-build`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_build: Option<String>,
    /// Document format version the workbook was first saved in (`original-version`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_version: Option<String>,
    /// Platform that last saved the workbook (`source-platform`), for example `win`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_platform: Option<String>,
    /// Workbook locale (`locale`), for example `en_US`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Identity of the source file.
    pub source: SourceIdentity,
    /// Data sources in document order, including the `Parameters` pseudo data source (whose
    /// columns are moved to [`Workbook::parameters`]).
    pub datasources: Vec<DataSource>,
    /// Parameters, in document order.
    pub parameters: Vec<Parameter>,
    /// Worksheets, in document order.
    pub worksheets: Vec<Worksheet>,
    /// Dashboards (`<dashboard>` elements other than storyboards), in document order.
    pub dashboards: Vec<Dashboard>,
    /// Stories (`<dashboard type='storyboard'>`), in document order.
    pub stories: Vec<Story>,
    /// Actions, in document order.
    pub actions: Vec<Action>,
    /// Windows (tabs), in document order: hidden sheets, window ids and the cards around
    /// each worksheet.
    pub windows: Vec<Window>,
    /// Data sources that actions use (`actions/datasources`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_datasources: Vec<datasource::DataSourceUse>,
    /// Fields that actions use (`actions/datasource-dependencies`), for example the
    /// calculations behind a set action.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_dependencies: Vec<datasource::Dependency>,
    /// Workbook-level styles, palettes and preferences.
    pub style: WorkbookStyle,
    /// Custom shape palettes referenced by the workbook (`external/shapes/shape@name`).
    pub custom_shapes: Vec<String>,
    /// What the reader found in the pixels of the custom shapes that draw nothing or could
    /// not be decoded, by name. A shape named in `custom_shapes` with no fact here was decoded
    /// and has at least one visible pixel: an absent fact means "visible", never "unknown".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shape_facts: Vec<ShapeFact>,
    /// Map sources (`mapsources/mapsource@name`).
    pub map_sources: Vec<String>,
    /// The data graph (`<datagraph>`), which drives dynamic zone visibility; kept generically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datagraph: Option<GenericElement>,
    /// Packaged files other than the workbook itself, sorted by name. Empty for a `.twb`.
    pub assets: Vec<PackagedAsset>,
}

/// Identifies the file a workbook was extracted from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceIdentity {
    /// File name, without any directory.
    pub file_name: String,
    /// Whether the file is a packaged workbook (`.twbx`).
    pub packaged: bool,
    /// Size in bytes of the workbook XML as stored.
    pub twb_bytes: u64,
    /// Lowercase hexadecimal SHA-256 of the file as read (the archive, for a `.twbx`).
    pub sha256: String,
    /// The content digest (`rfm_tableau::content_sha256`): independent of archive metadata, so
    /// two downloads of the same workbook have the same digest. Absent when the extractor was
    /// not given it (it needs the original file, which the extractor does not read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
}

/// A fact about one custom shape's image, decided from its pixels and never from its name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShapeFact {
    /// The shape's name, as in `custom_shapes`.
    pub name: String,
    /// `Some(true)`: decoded, and no pixel has an alpha above zero, so the shape draws
    /// nothing. `None`: the image could not be decoded (no bytes, not a PNG, or a decode
    /// error). `Some(false)` is not listed: see [`Workbook::shape_facts`].
    pub blank: Option<bool>,
}

/// A file packaged alongside the workbook in a `.twbx`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PackagedAsset {
    /// Path inside the archive, with `/` separators.
    pub name: String,
    /// Uncompressed size in bytes, as declared by the archive.
    pub size: u64,
    /// What the file is, from its path (see [`AssetKind`]).
    pub kind: AssetKind,
}

/// The kind of a packaged file, decided from its path only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum AssetKind {
    /// A data extract (`.hyper` or `.tde`).
    Extract,
    /// A custom shape (a file under a `Shapes/` directory).
    Shape,
    /// An image (`.png`, `.jpg`, `.jpeg`, `.gif`, `.bmp`, `.svg`), for example a dashboard
    /// image object.
    Image,
    /// A cache file Tableau writes for faster loading (under `TwbxExternalCache/`).
    Cache,
    /// A packaged data file (`.csv`, `.txt`, `.xls`, `.xlsx`, `.json` and similar under
    /// `Data/`).
    Data,
    /// Anything else.
    Other,
}

impl AssetKind {
    /// Classifies a packaged file by its path inside the archive.
    #[must_use]
    pub fn classify(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        let extension = lower
            .rsplit_once('.')
            .map_or("", |(_, extension)| extension);
        if lower.starts_with("twbxexternalcache/") {
            Self::Cache
        } else if matches!(extension, "hyper" | "tde") {
            Self::Extract
        } else if lower.split('/').any(|segment| segment == "shapes") {
            Self::Shape
        } else if matches!(extension, "png" | "jpg" | "jpeg" | "gif" | "bmp" | "svg") {
            Self::Image
        } else if lower.starts_with("data/") {
            Self::Data
        } else {
            Self::Other
        }
    }
}

/// An XML element kept without interpretation: used where a construct is preserved but not
/// modelled (each use says so).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GenericElement {
    /// Element name (local name; feature-flag prefixes removed).
    pub tag: String,
    /// Attributes by qualified name (`user:` for the Tableau user namespace).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    /// Text content, if any non-whitespace text is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Child elements in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<GenericElement>,
}

/// A name and a value, kept in document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeyValue {
    /// The name or key.
    pub key: String,
    /// The value.
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_are_classified_by_path() {
        assert_eq!(
            AssetKind::classify("Data/Extracts/a.hyper"),
            AssetKind::Extract
        );
        assert_eq!(AssetKind::classify("Image/logo.PNG"), AssetKind::Image);
        assert_eq!(AssetKind::classify("Shapes/Mine/x.png"), AssetKind::Shape);
        assert_eq!(
            AssetKind::classify("TwbxExternalCache/TwbxResultsCacheV3/1/a.bin"),
            AssetKind::Cache
        );
        assert_eq!(AssetKind::classify("Data/source.csv"), AssetKind::Data);
        assert_eq!(AssetKind::classify("notes.json"), AssetKind::Other);
    }

    #[test]
    fn unknown_enum_values_are_kept_verbatim() {
        assert_eq!(MarkClass::from_xml("GanttBar"), MarkClass::GanttBar);
        let unknown = MarkClass::from_xml("Hexbin");
        assert_eq!(unknown, MarkClass::Unknown("Hexbin".to_owned()));
        assert_eq!(unknown.as_xml(), "Hexbin");
        assert_eq!(
            serde_json::to_value(&unknown).unwrap(),
            serde_json::json!({ "unknown": "Hexbin" })
        );
        assert_eq!(
            serde_json::to_value(MarkClass::GanttBar).unwrap(),
            serde_json::json!("ganttBar")
        );
    }

    #[test]
    fn month_year_is_a_known_xml_derivation() {
        assert_eq!(Derivation::from_xml("MY"), Derivation::My);
        assert_eq!(Derivation::My.as_xml(), "MY");
    }
}
