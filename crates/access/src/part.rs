//! The parts of a template package and what each holds, decided from its name alone.
//!
//! The parts that describe objects have names such as `template/database/objects/tableShelf.xsd`
//! for a table schema. The name pattern identifies the kind, not the name Access shows. The
//! patterns below were read from packages Access 16.0 saved from synthetic databases. A part
//! whose name fits none of them is [`PartKind::Unrecognised`]: it is listed, never dropped.

use rfm_ir::DocumentPath;
use serde::Serialize;

pub use crate::model::Part;

/// The folder that holds one part per object.
const OBJECTS: &str = "template/database/objects/";
pub(crate) const NAVIGATION_PANE_PATH: &str = "template/database/navpane.xml";

/// What a part of a template package holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum PartKind {
    /// The schema of a table: its fields, their types and its indexes.
    Table,
    /// The rows of a table.
    TableRows,
    /// A table linked from another file or a server: the link, without a schema or rows.
    LinkedTable,
    /// The data macros of a table.
    DataMacro,
    /// A saved query.
    Query,
    /// A form.
    Form,
    /// A report.
    Report,
    /// A macro.
    Macro,
    /// A module of code.
    Module,
    /// Properties of one object, kept beside the object's own part.
    ObjectProperties,
    /// The relationships between tables.
    Relationships,
    /// The navigation pane: the groups objects are listed in.
    NavigationPane,
    /// The properties of the database.
    DatabaseProperties,
    /// The libraries the code refers to.
    CodeReferences,
    /// The template's own description (`template/template.xml`).
    Template,
    /// An image, a theme or another resource.
    Resource,
    /// The archive's own bookkeeping: content types, relationships between parts, document
    /// properties.
    Packaging,
    /// A part whose name fits no kind above.
    Unrecognised,
}

impl PartKind {
    pub(crate) const fn is_block_text(self) -> bool {
        matches!(self, Self::Query | Self::Form | Self::Report | Self::Macro)
    }
}

impl Part {
    /// Classifies a part by its validated archive path.
    #[must_use]
    pub fn new(name: DocumentPath, size: u64) -> Self {
        let kind = classify(name.as_str());
        Self { name, size, kind }
    }
}

fn classify(name: &str) -> PartKind {
    if let Some(rest) = name.strip_prefix(OBJECTS) {
        return classify_object_part(rest);
    }
    match name {
        "template/template.xml" => PartKind::Template,
        "template/database/relationships.xml" => PartKind::Relationships,
        NAVIGATION_PANE_PATH => PartKind::NavigationPane,
        "template/database/databaseProperties.xml" => PartKind::DatabaseProperties,
        "template/database/vbaReferences.xml" => PartKind::CodeReferences,
        "[Content_Types].xml" => PartKind::Packaging,
        _ if is_packaging(name) => PartKind::Packaging,
        _ if is_resource(name) => PartKind::Resource,
        _ => PartKind::Unrecognised,
    }
}

/// A part under the objects folder; `rest` is its path below that folder.
fn classify_object_part(rest: &str) -> PartKind {
    if rest.starts_with("_rels/") {
        return PartKind::Packaging;
    }
    if rest.starts_with("properties/") {
        return PartKind::ObjectProperties;
    }
    if let Some(file) = rest.strip_prefix("sampleData/") {
        return if matches_part_name(file, "table", ".xml") {
            PartKind::TableRows
        } else {
            PartKind::Unrecognised
        };
    } else if let Some(file) = rest.strip_prefix("dataMacros/") {
        return if matches_part_name(file, "datamacros", ".axl") {
            PartKind::DataMacro
        } else {
            PartKind::Unrecognised
        };
    }
    // No kind's prefix is the start of another's, so the first that fits is the only one.
    [
        (PartKind::Table, "table", ".xsd"),
        (PartKind::LinkedTable, "link", ".axl"),
        (PartKind::Query, "query", ".txt"),
        (PartKind::Form, "form", ".txt"),
        (PartKind::Report, "report", ".txt"),
        (PartKind::Macro, "macro", ".txt"),
        (PartKind::Module, "module", ".txt"),
    ]
    .into_iter()
    .find_map(|(kind, prefix, suffix)| matches_part_name(rest, prefix, suffix).then_some(kind))
    .unwrap_or(PartKind::Unrecognised)
}

fn matches_part_name(file: &str, prefix: &str, suffix: &str) -> bool {
    file.strip_prefix(prefix)
        .and_then(|stem| stem.strip_suffix(suffix))
        .is_some_and(|stem| !stem.is_empty() && !stem.contains('/'))
}

fn is_packaging(name: &str) -> bool {
    name.starts_with("_rels/") || name.contains("/_rels/") || name.starts_with("docProps/")
}

fn is_resource(name: &str) -> bool {
    [
        "template/database/resources/",
        "template/icon",
        "template/preview",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_parts_are_classified_by_prefix_and_extension() {
        let cases = [
            ("tableShelf.xsd", PartKind::Table),
            ("sampleData/tableShelf.xml", PartKind::TableRows),
            ("linkDepot.axl", PartKind::LinkedTable),
            ("dataMacros/datamacrosShelf.axl", PartKind::DataMacro),
            ("queryItemsPerShelf.txt", PartKind::Query),
            ("formItemDetail.txt", PartKind::Form),
            ("reportItemsByShelf.txt", PartKind::Report),
            ("macroShowSaved.txt", PartKind::Macro),
            ("moduleHelpers.txt", PartKind::Module),
        ];
        for (file, kind) in cases {
            let name = format!("{OBJECTS}{file}");
            assert_eq!(classify(&name), kind, "{name}");
        }
    }

    #[test]
    fn a_part_stem_may_start_like_another_kind() {
        assert_eq!(
            classify("template/database/objects/tablequeryLog.xsd"),
            PartKind::Table
        );
        assert_eq!(
            classify("template/database/objects/formatted.txt"),
            PartKind::Form
        );
    }

    #[test]
    fn database_parts_and_packaging_are_classified() {
        let cases = [
            ("template/template.xml", PartKind::Template),
            (
                "template/database/relationships.xml",
                PartKind::Relationships,
            ),
            ("template/database/navpane.xml", PartKind::NavigationPane),
            (
                "template/database/databaseProperties.xml",
                PartKind::DatabaseProperties,
            ),
            (
                "template/database/vbaReferences.xml",
                PartKind::CodeReferences,
            ),
            ("template/database/resources/Res1.thmx", PartKind::Resource),
            (
                "template/database/resources/_rels/Res1.thmx.rels",
                PartKind::Packaging,
            ),
            ("template/icon/icon.png", PartKind::Resource),
            ("template/preview/preview.png", PartKind::Resource),
            ("[Content_Types].xml", PartKind::Packaging),
            ("_rels/.rels", PartKind::Packaging),
            ("template/_rels/template.xml.rels", PartKind::Packaging),
            ("docProps/core.xml", PartKind::Packaging),
            (
                "template/database/objects/_rels/tableShelf.xsd.rels",
                PartKind::Packaging,
            ),
            (
                "template/database/objects/properties/formItemDetail_Metadata.xml",
                PartKind::ObjectProperties,
            ),
        ];
        for (name, kind) in cases {
            assert_eq!(classify(name), kind, "{name}");
        }
    }

    #[test]
    fn a_name_that_fits_no_kind_is_unrecognised() {
        for name in [
            "template/database/objects/table.xsd",
            "template/database/objects/tableShelf.txt",
            "template/database/objects/sampleData/queryShelf.xml",
            "template/database/objects/other/tableShelf.xsd",
            "template/database/objects/widgetShelf.txt",
            "template/database/unknown.xml",
            "Book.twb",
        ] {
            assert_eq!(classify(name), PartKind::Unrecognised, "{name}");
        }
    }
}
