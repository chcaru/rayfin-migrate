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
}
