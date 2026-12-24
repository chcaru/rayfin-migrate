use std::io::{self, Write};

use super::{SqlType, plan::TablePlan};

pub(super) const PROJECT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Project DefaultTargets="Build">
  <Sdk Name="Microsoft.Build.Sql" Version="2.1" />
  <PropertyGroup>
    <Name>database</Name>
    <DSP>Microsoft.Data.Tools.Schema.Sql.SqlDbFabricDatabaseSchemaProvider</DSP>
    <ModelCollation>1033, CI</ModelCollation>
  </PropertyGroup>
  <ItemGroup>
    <PostDeploy Include="Script.PostDeployment.sql" />
  </ItemGroup>
</Project>
"#;

pub(super) fn identifier(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

pub(in super::super) fn definition(out: &mut impl Write, plan: &TablePlan<'_>) -> io::Result<()> {
    writeln!(out, "CREATE TABLE [dbo].{} (", identifier(&plan.table.name))?;
    let columns = plan
        .table
        .fields
        .iter()
        .enumerate()
        .filter(|(_, field)| field.in_row);
    let last = columns.clone().next_back().map(|(i, _)| i);
    for (i, field) in columns {
        let kind = plan.kinds[i].ok_or(io::ErrorKind::InvalidData)?;
        let null = if plan.not_null[i] { "NOT NULL" } else { "NULL" };
        let comma = if Some(i) == last && plan.key.is_empty() {
            ""
        } else {
            ","
        };
        let column = identifier(&field.name);
        if let Some(calc) = &plan.calculations[i] {
            writeln!(out, "    {column} AS ({}){comma}", calc.sql(plan.table))?;
        } else {
            writeln!(out, "    {column} {kind} {null}{comma}")?;
        }
    }
    if !plan.key.is_empty() {
        let names = plan
            .key
            .iter()
            .map(|&(i, descending)| {
                let order = if descending { "DESC" } else { "ASC" };
                format!("{} {order}", identifier(&plan.table.fields[i].name))
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            out,
            "    CONSTRAINT {} PRIMARY KEY ({names})",
            identifier(&plan.constraint)
        )?;
    }
    writeln!(out, ");")
}

pub(in super::super) fn hash_term(kind: SqlType, column: &str) -> String {
    let c = identifier(column);
    if kind == SqlType::Ole {
        return format!(
            "CASE WHEN {c} IS NULL THEN 0x00 ELSE 0x01 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH({c}))) + {c} END"
        );
    }
    let text = match kind {
        SqlType::ShortText(_) | SqlType::LongText => c.clone(),
        SqlType::Bit => format!("CONVERT(nvarchar(1), {c})"),
        SqlType::Real => format!("CONVERT(nvarchar(8), CONVERT(binary(4), {c}), 2)"),
        SqlType::Float => format!("CONVERT(nvarchar(16), CONVERT(binary(8), {c}), 2)"),
        SqlType::Decimal { .. } => format!("CONVERT(nvarchar(41), {c})"),
        SqlType::Date => format!(
            "CONVERT(nvarchar(19), {c}, 126) + N'.' + RIGHT(N'000' + CONVERT(nvarchar(3), DATEPART(millisecond, {c})), 3)"
        ),
        SqlType::Guid => format!("LOWER(CONVERT(nvarchar(36), {c}))"),
        _ => format!("CONVERT(nvarchar(20), {c})"),
    };
    format!(
        "CASE WHEN {c} IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH({text}))) + CONVERT(varbinary(max), {text}) END"
    )
}

pub(super) fn view(out: &mut impl Write, plan: &TablePlan<'_>) -> io::Result<()> {
    let columns = plan
        .kinds
        .iter()
        .zip(&plan.table.fields)
        .filter(|(_, field)| field.in_row)
        .map(|(kind, field)| (kind.ok_or(io::ErrorKind::InvalidData), field.name.as_str()));
    hash_view(out, plan.table.id, "dbo", &plan.table.name, columns)
}

pub(super) fn hash_view<'a>(
    out: &mut impl Write,
    id: impl std::fmt::Display,
    schema: &str,
    name: &str,
    columns: impl IntoIterator<Item = (Result<SqlType, io::ErrorKind>, &'a str)>,
) -> io::Result<()> {
    writeln!(out, "CREATE VIEW [rfm_check].[{id}] AS")?;
    writeln!(out, "SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]")?;
    writeln!(
        out,
        "FROM (\n    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',"
    )?;
    write!(out, "        CONVERT(varbinary(max), 0x)")?;
    for (kind, field) in columns {
        let term = hash_term(kind?, field);
        write!(out, "\n        + {term}")?;
    }
    writeln!(
        out,
        "), 2)) AS [h]\n    FROM [{schema}].{}\n) AS [x];",
        identifier(name)
    )
}

pub(in super::super) fn insert_prefix(plan: &TablePlan<'_>) -> String {
    let names = plan
        .table
        .fields
        .iter()
        .zip(&plan.calculations)
        .filter(|(field, calc)| field.in_row && calc.is_none())
        .map(|(f, _)| identifier(&f.name))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "    INSERT INTO [dbo].{} ({names}) VALUES (",
        identifier(&plan.table.name)
    )
}
