use super::{Error, FindingDetail, Oracle, ReadFailureObject};
use crate::names::MAX_NAME_SCALARS;

pub(super) const MAX_TABLES: usize = 32_768;
pub(super) const MAX_QUERIES: usize = 32_768;
pub(super) const MAX_COLUMNS: usize = 255;
pub(super) const MAX_ROWS: u64 = 1_000_000;
pub(super) const MAX_STATEMENT_BYTES: usize = 1024 * 1024;
pub(super) const MAX_CELL_BYTES: usize = 1024 * 1024;
pub(super) const MAX_ROW_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_ORACLE_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const MAX_BUNDLE_BYTES: u64 = 512 * 1024 * 1024;

fn maximum(actual: usize, max: usize, subject: &'static str) -> Result<(), Error> {
    if actual > max {
        return Err(Error::OracleLimit(subject));
    }
    Ok(())
}

fn name(text: &str) -> Result<(), Error> {
    maximum(
        text.chars().take(MAX_NAME_SCALARS + 1).count(),
        MAX_NAME_SCALARS,
        "name length",
    )
}

fn statement(text: &str) -> Result<(), Error> {
    maximum(text.len(), MAX_STATEMENT_BYTES, "statement length")
}

pub(super) fn check(oracle: &Oracle) -> Result<(), Error> {
    maximum(
        oracle.tables.len().saturating_add(oracle.links.len()),
        MAX_TABLES,
        "table count",
    )?;
    maximum(oracle.queries.len(), MAX_QUERIES, "query count")?;
    for table in &oracle.tables {
        name(&table.name)?;
        if let Some(text) = &table.validation_rule {
            statement(text)?;
        }
        maximum(table.fields.len(), MAX_COLUMNS, "column count")?;
        for field in &table.fields {
            name(&field.name)?;
            for text in [
                &field.expression,
                &field.default_value,
                &field.validation_rule,
            ]
            .into_iter()
            .flatten()
            {
                statement(text)?;
            }
        }
        for index in &table.indexes {
            name(&index.name)?;
            for field in &index.fields {
                name(&field.name)?;
            }
        }
    }
    for link in &oracle.links {
        name(&link.name)?;
    }
    for relationship in &oracle.relationships {
        name(&relationship.name)?;
        name(&relationship.table)?;
        name(&relationship.foreign_table)?;
        for field in &relationship.fields {
            name(&field.name)?;
            name(&field.foreign_name)?;
        }
    }
    for query in &oracle.queries {
        name(&query.name)?;
        statement(&query.sql)?;
        for parameter in query.parameters.iter().flatten() {
            name(&parameter.name)?;
        }
        if let Some(result) = &query.result {
            maximum(result.columns.len(), MAX_COLUMNS, "column count")?;
            for column in &result.columns {
                name(&column.name)?;
            }
        }
    }
    for document in [
        &oracle.forms,
        &oracle.reports,
        &oracle.macros,
        &oracle.modules,
    ]
    .into_iter()
    .flatten()
    {
        name(document)?;
    }
    for finding in &oracle.findings {
        match &finding.detail {
            FindingDetail::NotFinite { field, .. }
            | FindingDetail::FinerThanMillisecond { field, .. }
            | FindingDetail::NoCanonicalForm { field, .. }
            | FindingDetail::ComplexField { field, .. }
            | FindingDetail::UnknownType { field, .. }
            | FindingDetail::Link { name: field, .. }
            | FindingDetail::ReadFailed {
                object: ReadFailureObject::Description { name: field, .. },
                ..
            } => name(field)?,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::number::parse_integer;

    #[test]
    fn names_count_scalars_but_statements_count_utf8_bytes() {
        let mut longest_name = "界".repeat(MAX_NAME_SCALARS);
        assert!(name(&longest_name).is_ok());
        longest_name.push('a');
        assert!(matches!(
            name(&longest_name),
            Err(Error::OracleLimit("name length"))
        ));

        let mut longest_statement = "é".repeat(MAX_STATEMENT_BYTES / 2);
        assert!(statement(&longest_statement).is_ok());
        longest_statement.push('a');
        assert!(matches!(
            statement(&longest_statement),
            Err(Error::OracleLimit("statement length"))
        ));
    }

    #[test]
    fn version_1_limits_match_the_writer_and_format() {
        let writer = include_str!("../../export/export.ps1");
        let format = include_str!("../../export/README.md");
        for (script, label, limit, unit) in [
            (
                "MaxTables",
                "Tables including links or saved queries",
                MAX_TABLES as u64,
                1,
            ),
            (
                "MaxQueries",
                "Tables including links or saved queries",
                MAX_QUERIES as u64,
                1,
            ),
            (
                "MaxColumns",
                "Columns per table or query result",
                MAX_COLUMNS as u64,
                1,
            ),
            ("MaxNameScalars", "Name", MAX_NAME_SCALARS as u64, 1),
            ("MaxRows", "Rows per table or query result", MAX_ROWS, 1),
            (
                "MaxStatementBytes",
                "Statement or expression",
                MAX_STATEMENT_BYTES as u64,
                1 << 20,
            ),
            (
                "MaxCellBytes",
                "Encoded cell",
                MAX_CELL_BYTES as u64,
                1 << 20,
            ),
            ("MaxRowBytes", "Encoded row", MAX_ROW_BYTES as u64, 1 << 20),
            ("MaxOracleBytes", "Manifest", MAX_ORACLE_BYTES, 1 << 20),
            ("MaxBundleBytes", "Bundle", MAX_BUNDLE_BYTES, 1 << 20),
        ] {
            let declaration = format!("$script:{script} = {limit}");
            assert!(writer.lines().any(|line| line == declaration), "{script}");
            let prefix = format!("| {label} | ");
            let cell = format
                .lines()
                .find_map(|line| line.strip_prefix(&prefix))
                .unwrap();
            let digits = cell.split_whitespace().next().unwrap().replace(',', "");
            assert_eq!(
                parse_integer::<u64>(&digits).unwrap() * unit,
                limit,
                "{label}"
            );
        }
    }

    #[test]
    fn terminal_export_limits_are_a_closed_list() {
        let expected = [
            "MaxDatabaseBytes",
            "MaxTimeLimitSeconds",
            "MaxTables",
            "MaxQueries",
            "MaxColumns",
            "MaxIndexes",
            "MaxRelationships",
            "MaxDocuments",
            "MaxConnectionBytes",
            "MaxParameters",
            "MaxChildOutputBytes",
        ];
        let writer = include_str!("../../export/export.ps1");
        let documented = include_str!("../../export/README.md");
        let reportable = writer
            .lines()
            .skip_while(|line| *line != "$script:ExportLimits = [ordered]@{")
            .skip(1)
            .take_while(|line| *line != "}")
            .map(|line| line.trim().split_once(" = ").unwrap().0);
        let documented_limits = documented.lines().filter_map(|line| {
            let (name, _) = line.strip_prefix("| `")?.split_once("` | ")?;
            name.starts_with("Max").then_some(name)
        });
        assert!(reportable.eq(expected));
        assert!(documented_limits.eq(expected));
    }

    #[cfg(windows)]
    fn assert_offline_exporter_test(test: &str) -> std::process::Output {
        let system = std::env::var_os("SystemRoot").expect("Windows system root");
        let shell =
            std::path::Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let output = std::process::Command::new(shell)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
            .arg(test)
            .output()
            .expect("launch the offline Windows exporter test");
        assert!(
            output.status.success(),
            "offline exporter test failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    #[cfg(windows)]
    #[test]
    fn exporter_rewrites_only_the_selected_save_timestamp() {
        assert_offline_exporter_test(r"tests\exporter-stamp.ps1");
    }

    #[cfg(windows)]
    #[test]
    fn exporter_rewrites_only_unambiguous_generated_navigation_names() {
        assert_offline_exporter_test(r"tests\exporter-navigation.ps1");
    }

    #[cfg(windows)]
    #[test]
    fn exporter_captures_forms_fields_and_withholds_incomplete_bundles() {
        assert_offline_exporter_test(r"tests\exporter-forms-sources.ps1");
    }

    #[cfg(windows)]
    #[test]
    fn every_named_export_limit_passes_at_the_limit_and_refuses_one_more() {
        use super::super::rows::{Cell, hash_row};

        let output = assert_offline_exporter_test(r"tests\exporter-limits.ps1");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout
                .lines()
                .filter(|line| line.starts_with("Export limit passed: "))
                .count(),
            11,
            "not all named export limits ran:\n{stdout}"
        );
        let expected = "d34e6dd1089a0c083d87831f8f51ed1a61b38095a4b630af66b290cb42c2838c";
        let row: Vec<_> = [
            "1",
            "1",
            "invented.bin",
            "bin",
            "7",
            "2001-02-03T04:05:06.000",
            "https://example.invalid/invented",
        ]
        .into_iter()
        .map(|value| Cell::Text(value.encode_utf16().collect()))
        .chain([Cell::Binary(vec![13, 26, 255])])
        .collect();
        assert_eq!(hash_row(&row).to_string(), expected);
        assert_eq!(
            stdout
                .lines()
                .find_map(|line| line.strip_prefix("Attachment metadata row hash: ")),
            Some(expected)
        );
        assert!(
            stdout
                .lines()
                .any(|line| line
                    .starts_with("Attachments: six exact and six over-limit writer cases,")),
            "attachment read-error and deadline checks did not finish:\n{stdout}"
        );
    }
}
