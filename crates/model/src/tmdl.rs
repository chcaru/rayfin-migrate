//! The deterministic TMDL writer.

use std::fmt::Write as _;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::Error;
use crate::spec::{Cardinality, ColumnSpec, ModelSpec, TableSpec};

/// The compatibility level written to `database.tmdl`. Direct Lake on OneLake needs 1604 or
/// higher.
pub const COMPATIBILITY_LEVEL: u32 = 1604;

/// The name of the shared expression every partition reads through.
pub const EXPRESSION_NAME: &str = "DirectLake";

const PBISM: &str = concat!(
    "{\n",
    "  \"$schema\": \"https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json\",\n",
    "  \"version\": \"5.0\",\n",
    "  \"settings\": {}\n",
    "}\n",
);

/// One file of a TMDL definition: a definition part path (with `/` separators) and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionFile {
    /// The part path, for example `definition/tables/Orders.tmdl`.
    pub path: String,
    /// The UTF-8 content, with LF line endings.
    pub content: String,
}

/// Quotes an object name for TMDL: names made only of ASCII letters, digits and `_` (not
/// starting with a digit) are written as they are; every other name is enclosed in single
/// quotes, with each single quote doubled.
#[must_use]
pub fn quote_name(name: &str) -> String {
    let mut chars = name.chars();
    let plain = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        name.to_owned()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

/// Quotes a text property value for TMDL: always enclosed in double quotes, with each double
/// quote doubled, so that no value is ever read as anything but text.
#[must_use]
pub fn quote_text(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// Formats the first 16 bytes of the SHA-256 of `parts` (joined with NUL) as a UUID with
/// version 8 (custom) and the RFC 4122 variant.
fn derived_uuid(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"rfm-model");
    for part in parts {
        hasher.update([0u8]);
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The lineage tag of an object: a UUID derived from the object kind and its names, so that
/// it is stable across runs and across updates of the same model. `names` is the table name
/// for a table, the table and column names for a column, and the expression name for the
/// shared expression.
#[must_use]
pub fn lineage_tag(kind: &str, names: &[&str]) -> String {
    let mut parts = vec!["lineage", kind];
    parts.extend_from_slice(names);
    derived_uuid(&parts)
}

/// The name of a relationship: a UUID derived from its two endpoints (the form Power BI uses
/// for relationship names).
#[must_use]
pub fn relationship_name(
    from_table: &str,
    from_column: &str,
    to_table: &str,
    to_column: &str,
) -> String {
    derived_uuid(&["relationship", from_table, from_column, to_table, to_column])
}

/// The file name (without directory) of a table's TMDL document. Names made only of ASCII
/// letters, digits, space, `_`, `-` and `.` are kept; any other character becomes `_` and an
/// 8-hex-digit hash of the full name is appended, so distinct names never share a file.
#[must_use]
pub fn table_file_name(name: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.');
    let kept = name.chars().all(safe) && !name.starts_with('.') && !name.ends_with('.');
    if kept {
        return format!("{name}.tmdl");
    }
    let stem: String = name
        .chars()
        .map(|c| if safe(c) { c } else { '_' })
        .collect();
    let digest = Sha256::digest(name.as_bytes());
    let hash: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{hash}.tmdl", stem.trim_matches('.'))
}

/// The declared name of the column `name` of `table` (names compare case-insensitively).
fn declared<'a>(table: &'a TableSpec, name: &'a str) -> &'a str {
    table
        .columns
        .iter()
        .find(|c| c.name.to_lowercase() == name.to_lowercase())
        .map_or(name, |c| c.name.as_str())
}

fn find_table<'a>(spec: &'a ModelSpec, name: &str) -> Option<&'a TableSpec> {
    spec.tables
        .iter()
        .find(|t| t.name.to_lowercase() == name.to_lowercase())
}

/// Validates `spec` and renders its TMDL definition parts, in a fixed order:
/// `definition.pbism`, `definition/database.tmdl`, `definition/model.tmdl`,
/// `definition/expressions.tmdl`, `definition/relationships.tmdl` (when there is a
/// relationship), then one `definition/tables/<file>.tmdl` per table in spec order.
///
/// # Errors
///
/// [`Error::Invalid`] when the spec does not validate.
pub fn write_tmdl(spec: &ModelSpec) -> Result<Vec<DefinitionFile>, Error> {
    spec.validate()?;
    let mut files = vec![
        file("definition.pbism", PBISM.to_owned()),
        file(
            "definition/database.tmdl",
            format!("database\n\tcompatibilityLevel: {COMPATIBILITY_LEVEL}\n\n"),
        ),
        file("definition/model.tmdl", model_tmdl(spec)),
        file("definition/expressions.tmdl", expressions_tmdl(spec)),
    ];
    if !spec.relationships.is_empty() {
        files.push(file(
            "definition/relationships.tmdl",
            relationships_tmdl(spec),
        ));
    }
    for table in &spec.tables {
        files.push(file(
            &format!("definition/tables/{}", table_file_name(&table.name)),
            table_tmdl(table),
        ));
    }
    Ok(files)
}

fn file(path: &str, content: String) -> DefinitionFile {
    DefinitionFile {
        path: path.to_owned(),
        content,
    }
}

fn model_tmdl(spec: &ModelSpec) -> String {
    let mut out = String::new();
    out.push_str("model Model\n");
    let _ = writeln!(out, "\tculture: {}", quote_text(&spec.culture));
    if let Some(collation) = &spec.collation {
        let _ = writeln!(out, "\tcollation: {}", quote_text(collation));
    }
    out.push_str("\tdefaultPowerBIDataSourceVersion: powerBI_V3\n");
    let _ = writeln!(out, "\tsourceQueryCulture: {}", quote_text(&spec.culture));
    out.push('\n');
    for table in &spec.tables {
        let _ = writeln!(out, "ref table {}", quote_name(&table.name));
    }
    out.push('\n');
    out
}

fn expressions_tmdl(spec: &ModelSpec) -> String {
    let url = format!(
        "https://onelake.dfs.fabric.microsoft.com/{}/{}",
        spec.source.workspace_id, spec.source.lakehouse_id
    );
    let mut out = String::new();
    let _ = writeln!(out, "expression {} =", quote_name(EXPRESSION_NAME));
    out.push_str("\t\tlet\n");
    let _ = writeln!(
        out,
        "\t\t    Source = AzureStorage.DataLake(\"{url}\", [HierarchicalNavigation=true])"
    );
    out.push_str("\t\tin\n\t\t    Source\n");
    let _ = writeln!(
        out,
        "\tlineageTag: {}",
        lineage_tag("expression", &[EXPRESSION_NAME])
    );
    out.push('\n');
    out
}

fn relationships_tmdl(spec: &ModelSpec) -> String {
    let mut out = String::new();
    for rel in &spec.relationships {
        // Validation guarantees both tables exist; fall back to the spec's spelling anyway.
        let from_table = find_table(spec, &rel.from_table);
        let to_table = find_table(spec, &rel.to_table);
        let from_t = from_table.map_or(rel.from_table.as_str(), |t| t.name.as_str());
        let to_t = to_table.map_or(rel.to_table.as_str(), |t| t.name.as_str());
        let from_c = from_table.map_or(rel.from_column.as_str(), |t| declared(t, &rel.from_column));
        let to_c = to_table.map_or(rel.to_column.as_str(), |t| declared(t, &rel.to_column));
        let _ = writeln!(
            out,
            "relationship {}",
            relationship_name(from_t, from_c, to_t, to_c)
        );
        match rel.cardinality {
            Cardinality::ManyToOne => {}
            Cardinality::OneToOne => out.push_str("\tfromCardinality: one\n"),
            Cardinality::ManyToMany => out.push_str("\ttoCardinality: many\n"),
        }
        out.push_str("\tcrossFilteringBehavior: oneDirection\n");
        let _ = writeln!(
            out,
            "\tfromColumn: {}.{}",
            quote_name(from_t),
            quote_name(from_c)
        );
        let _ = writeln!(out, "\ttoColumn: {}.{}", quote_name(to_t), quote_name(to_c));
        out.push('\n');
    }
    out
}

fn table_tmdl(table: &TableSpec) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "table {}", quote_name(&table.name));
    let _ = writeln!(
        out,
        "\tlineageTag: {}",
        lineage_tag("table", &[&table.name])
    );
    out.push('\n');
    for column in &table.columns {
        column_tmdl(&mut out, table, column);
    }
    let _ = writeln!(out, "\tpartition {} = entity", quote_name(&table.name));
    out.push_str("\t\tmode: directLake\n");
    out.push_str("\t\tsource\n");
    let _ = writeln!(out, "\t\t\tentityName: {}", quote_text(&table.entity_name));
    if let Some(schema) = &table.schema_name {
        let _ = writeln!(out, "\t\t\tschemaName: {}", quote_text(schema));
    }
    let _ = writeln!(
        out,
        "\t\t\texpressionSource: {}",
        quote_name(EXPRESSION_NAME)
    );
    out.push('\n');
    out
}

fn column_tmdl(out: &mut String, table: &TableSpec, column: &ColumnSpec) {
    let _ = writeln!(out, "\tcolumn {}", quote_name(&column.name));
    let _ = writeln!(out, "\t\tdataType: {}", column.data_type.tmdl());
    if let Some(format) = &column.format_string {
        let _ = writeln!(out, "\t\tformatString: {}", quote_text(format));
    }
    if column.is_hidden {
        out.push_str("\t\tisHidden\n");
    }
    if let Some(folder) = &column.display_folder {
        let _ = writeln!(out, "\t\tdisplayFolder: {}", quote_text(folder));
    }
    if let Some(category) = &column.data_category {
        let _ = writeln!(out, "\t\tdataCategory: {}", quote_text(category));
    }
    let _ = writeln!(
        out,
        "\t\tlineageTag: {}",
        lineage_tag("column", &[&table.name, &column.name])
    );
    out.push_str("\t\tsummarizeBy: none\n");
    let _ = writeln!(
        out,
        "\t\tsourceColumn: {}",
        quote_text(&column.source_column)
    );
    if let Some(sort_by) = &column.sort_by_column {
        let _ = writeln!(
            out,
            "\t\tsortByColumn: {}",
            quote_name(declared(table, sort_by))
        );
    }
    out.push('\n');
}

/// Validates `spec`, renders it with [`write_tmdl`] and writes the files under `dir`.
///
/// `dir` is created when missing. When it already exists and is not empty, it must hold a
/// `definition.pbism` (an earlier output); `definition.pbism` and the `definition` folder are
/// then removed before writing so that no stale table file survives. Nothing else in `dir` is
/// touched. Returns the files written.
///
/// # Errors
///
/// [`Error::Invalid`] for an invalid spec, [`Error::UnexpectedOutputDirectory`] when `dir`
/// holds something else, [`Error::Io`] when the file system fails.
pub fn write_tmdl_dir(spec: &ModelSpec, dir: &Path) -> Result<Vec<DefinitionFile>, Error> {
    let files = write_tmdl(spec)?;
    let io = |operation: &'static str, path: &Path| {
        let path = path.display().to_string();
        move |source| Error::Io {
            operation,
            path,
            source,
        }
    };
    if dir.exists() {
        let mut entries = std::fs::read_dir(dir).map_err(io("cannot read", dir))?;
        let empty = entries.next().is_none();
        let pbism = dir.join("definition.pbism");
        if !empty && !pbism.is_file() {
            return Err(Error::UnexpectedOutputDirectory {
                path: dir.display().to_string(),
            });
        }
        let definition = dir.join("definition");
        if definition.exists() {
            std::fs::remove_dir_all(&definition).map_err(io("cannot remove", &definition))?;
        }
        if pbism.exists() {
            std::fs::remove_file(&pbism).map_err(io("cannot remove", &pbism))?;
        }
    }
    for f in &files {
        let path = f
            .path
            .split('/')
            .fold(dir.to_path_buf(), |path, part| path.join(part));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io("cannot create", parent))?;
        }
        std::fs::write(&path, f.content.as_bytes()).map_err(io("cannot write", &path))?;
    }
    Ok(files)
}
