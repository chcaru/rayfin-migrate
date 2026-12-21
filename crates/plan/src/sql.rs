//! Spark SQL for the derive step: one `SELECT` per model table over its staged table.
//!
//! Every form used here is a row of the function table ([`crate::functions::MAPPINGS`]); the
//! planner has already refused any expression with a key that has no Spark form, so an
//! unmapped node here is reported as an error rather than emitted.

mod grouped_lookup;

use std::fmt::Write as _;

use rfm_ir::plan::{
    BinaryOperator, ColumnDefinition, DayOfWeek, ExprNode, FilterPredicate, Literal, ModelColumn,
    ModelTable, PhysicalDesign, RowFilter, ScalarFunction, ScalarType, TypedExpr, UnaryOperator,
};
use rfm_ir::semantic::{AggregateFunction, DatePart};

use crate::Deviation;
use crate::literal::{canonical_real, date, date_time};

/// The derive statement of one model table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeriveTable {
    /// The model table.
    pub table: String,
    /// The staged Delta table read.
    pub source_table: String,
    /// Other staged Delta tables read (for relationships, lookups or seeds), sorted.
    pub reads: Vec<String>,
    /// The Delta table written.
    pub delta_table: String,
    /// The `SELECT` statement.
    pub sql: String,
    /// When the statement keeps only some rows (row filters, semi joins), a statement counting
    /// the rows it keeps, so the derive step can check that it wrote exactly those.
    pub kept_sql: Option<String>,
    /// Counts the joined rows before any filters or windows. A lookup must keep the staged
    /// source's row count.
    pub lookup_rows_sql: Option<String>,
    /// When the table has date or date-time columns, a statement counting, per column (named by
    /// its Delta name), the values outside [`MODEL_DATES`] that the statement writes as null.
    pub unheld_sql: Option<String>,
    /// When the table has geocoded columns (a map's generated coordinates), a statement counting
    /// per column, over the rows the statement keeps, the distinct members (a place and its
    /// parent) and how many of them the gazetteer resolves to one place, to several (ambiguous)
    /// or to none (unknown), and of those resolved to one place how many a GeoNames city places
    /// (CC BY 4.0, which decides a map's credit; 0 for a column of another level): one row,
    /// columns named `<Delta name>:<count>` ([`GEOCODE_COUNTS`]).
    pub geocode_sql: Option<String>,
}

/// The counts [`DeriveTable::geocode_sql`] gives per geocoded column, in order.
pub const GEOCODE_COUNTS: [&str; 5] = ["members", "resolved", "ambiguous", "unknown", "geonames"];

/// The prefix under which a geocoded column's lookup sees the gazetteer's columns. The lookup is
/// a subquery correlated with the staged row: a gazetteer column that kept its own name would
/// capture any staged column of that name referenced in the lookup (a workbook's `country`
/// column read as the gazetteer's own `country`, so that nothing matched), so every column of
/// the gazetteer is renamed into this reserved prefix before the lookup reads it.
const GAZETTEER_SCOPE: &str = "__rfm_g_";

/// The first and last day the semantic model holds. The engine refuses a date outside them
/// (`Dates must be between 1899-12-30 and 9999-12-31`), so the derive step writes such a value
/// as null and counts it (`docs/spikes/functions.md`, "Dates the engine refuses"); the row is
/// kept.
pub const MODEL_DATES: (&str, &str) = ("1899-12-30", "9999-12-31");

/// Why a design could not be written as Spark SQL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SqlError {
    /// A node that has no place in a derived column (an aggregate outside a window, a model
    /// column or a level-of-detail placeholder), or a call with the wrong number of arguments.
    #[error("column {column}: {node} cannot appear in a derived column")]
    Misplaced {
        /// The model column.
        column: String,
        /// The node's kind.
        node: &'static str,
    },
    /// A function or aggregation without a verified Spark SQL form.
    #[error("column {column}: {key} has no verified Spark SQL form")]
    Unsupported {
        /// The model column.
        column: String,
        /// The function table key.
        key: String,
    },
    /// A literal that is not well formed.
    #[error("column {column}: literal {value} is not well formed")]
    Literal {
        /// The model column.
        column: String,
        /// The literal.
        value: String,
    },
}

impl SqlError {
    /// The function table key the statement has no form for, when that is the reason.
    #[must_use]
    pub fn unsupported_key(&self) -> Option<&str> {
        match self {
            Self::Unsupported { key, .. } => Some(key),
            _ => None,
        }
    }
}

/// The derive statements of every table of `design`, in table order.
///
/// # Errors
///
/// [`SqlError`] when a derived column holds a node without a Spark SQL form.
pub fn derive_sql(design: &PhysicalDesign) -> Result<Vec<DeriveTable>, SqlError> {
    derive_sql_with(design, None)
}

/// [`derive_sql`] under the planner's deliberate violation.
///
/// # Errors
///
/// [`SqlError`] when a derived column holds a node without a Spark SQL form.
pub fn derive_sql_with(
    design: &PhysicalDesign,
    deviation: Option<Deviation>,
) -> Result<Vec<DeriveTable>, SqlError> {
    let per_row = deviation == Some(Deviation::NestedFixedPerRow);
    let mut out = Vec::new();
    for table in &design.tables {
        let nested = nested_windows(table, per_row);
        let mut sql = String::from("SELECT\n");
        let mut dates = Vec::new();
        let count = table.columns.len();
        for (i, column) in table.columns.iter().enumerate() {
            let value = column_value(column, &nested)?;
            let separator = if i + 1 == count { "" } else { "," };
            let held = if matches!(column.value_type, ScalarType::Date | ScalarType::DateTime) {
                dates.push((column, value.clone()));
                held_date(&value, column.value_type)
            } else {
                value
            };
            let _ = writeln!(
                sql,
                "    {held} AS {}{separator}",
                ident(&column.delta_name)
            );
        }
        let mut conditions = Vec::new();
        for filter in &table.row_filters {
            conditions.push(row_filter(table, filter)?);
        }
        for join in &table.semi_joins {
            conditions.push(format!(
                "{} IN (SELECT m.{} FROM {} AS m)",
                ident(&join.column),
                ident(&join.key),
                ident(&join.table)
            ));
        }
        let filter = if conditions.is_empty() {
            String::new()
        } else {
            format!("\nWHERE {}", conditions.join("\n    AND "))
        };
        let lookup = lookup_source(table, per_row)?;
        let source = lookup.as_ref().map_or_else(
            || format!("FROM {}", ident(&table.source_table)),
            |lookup| lookup.source.clone(),
        );
        let from = if nested.values.is_empty() {
            format!("{source}{filter}")
        } else {
            nested_layer(&source, &nested, &filter)?
        };
        sql.push_str(&from);
        let kept_sql = (!conditions.is_empty())
            .then(|| format!("SELECT COUNT(*) AS `rows`\n{source}{filter}"));
        let unheld_sql = (!dates.is_empty()).then(|| unheld(&dates, &from));
        let geocode_sql = geocoded(table, &nested, &from)?;
        out.push(DeriveTable {
            table: table.name.clone(),
            source_table: table.source_table.clone(),
            reads: {
                let mut reads: Vec<String> =
                    table.semi_joins.iter().map(|j| j.table.clone()).collect();
                for lookup in &table.lookups {
                    reads.push(lookup.table.clone());
                    if let Some(grouped) = &lookup.grouped {
                        reads.push(grouped.table.clone());
                    }
                }
                reads.extend(table.columns.iter().filter_map(|c| match &c.definition {
                    ColumnDefinition::Key { table: other, .. }
                    | ColumnDefinition::ComputedKey { table: other, .. }
                        if *other != table.source_table =>
                    {
                        Some(other.clone())
                    }
                    ColumnDefinition::Geocode { table: other, .. } => Some(other.clone()),
                    _ => None,
                }));
                reads.sort();
                reads.dedup();
                reads
            },
            delta_table: table.delta_table.clone(),
            sql,
            kept_sql,
            lookup_rows_sql: lookup.map(|l| l.count),
            unheld_sql,
            geocode_sql,
        });
    }
    Ok(out)
}

struct LookupSource {
    source: String,
    count: String,
}

/// Exposes just the lookup values and a match flag under reserved names, so the main SELECT,
/// its filters and its windows still read the staged row without ambiguous column names.
fn lookup_source(table: &ModelTable, per_row: bool) -> Result<Option<LookupSource>, SqlError> {
    if table.lookups.is_empty() {
        return Ok(None);
    }
    let mut projected = String::from("m.*");
    let mut joined = format!("FROM {} AS m", ident(&table.source_table));
    for lookup in &table.lookups {
        if lookup.keys.is_empty() {
            return Err(SqlError::Misplaced {
                column: lookup.name.clone(),
                node: "a lookup with no key",
            });
        }
        let alias = ident(&lookup.name);
        let order = lookup
            .keys
            .iter()
            .map(|pair| ident(&pair.key))
            .collect::<Vec<_>>()
            .join(", ");
        let mut select = Vec::new();
        let mut pairs = Vec::new();
        for (i, pair) in lookup.keys.iter().enumerate() {
            let key = ident(&pair.key);
            let name = ident(&format!("{}_key_{i}", lookup.name));
            let value = if lookup.shift_keys {
                let first = if lookup.keys.len() == 1 {
                    format!("MIN({key}) OVER ()")
                } else {
                    format!("FIRST_VALUE({key}) OVER (ORDER BY {order})")
                };
                format!("COALESCE(LEAD({key}) OVER (ORDER BY {order}), {first})")
            } else {
                key
            };
            select.push(format!("{value} AS {name}"));
            pairs.push(format!("{} = {alias}.{name}", row_sql(&pair.column)?));
        }
        for column in &lookup.columns {
            let name = ident(&lookup.value_name(column));
            select.push(format!("{} AS {name}", ident(column)));
            let _ = write!(projected, ",\n        {alias}.{name}");
        }
        let nested = nested_values(lookup.fixed.values(), per_row);
        for (column, expr) in &lookup.fixed {
            let name = ident(&lookup.fixed_name(column));
            let value = Emitter {
                column,
                nested: &nested,
                in_window: false,
            }
            .expr(expr)?;
            select.push(format!("{value} AS {name}"));
            let _ = write!(projected, ",\n        {alias}.{name}");
        }
        let first = ident(&format!("{}_key_0", lookup.name));
        let matched = ident(&lookup.match_name());
        let _ = write!(
            projected,
            ",\n        ({alias}.{first} IS NOT NULL) AS {matched}"
        );
        let source = grouped_lookup::grouped_source(lookup, &mut select, &mut projected, per_row)?;
        let source = if nested.values.is_empty() {
            source
        } else {
            nested_layer(&source, &nested, "")?
        };
        let _ = write!(
            joined,
            "\nLEFT JOIN (SELECT {} {source}) AS {alias} ON {}",
            select.join(", "),
            pairs.join(" AND ")
        );
    }
    Ok(Some(LookupSource {
        source: format!(
            "FROM (\n    SELECT {projected}\n    {}\n) AS `__rfm_lookups`",
            joined.replace('\n', "\n    ")
        ),
        count: format!("SELECT COUNT(*) AS `rows`\n{joined}"),
    }))
}

/// The statement counting the members of each geocoded column of `table` ([`DeriveTable::
/// geocode_sql`]) over the rows `from` keeps. Columns with the same lookup (a place's geometry,
/// latitude and longitude) share one subquery.
fn geocoded(
    table: &ModelTable,
    nested: &NestedWindows,
    from: &str,
) -> Result<Option<String>, SqlError> {
    let mut lookups: Vec<GeocodeLookup> = Vec::new();
    let mut columns: Vec<(&ModelColumn, usize)> = Vec::new();
    for column in &table.columns {
        let Some(lookup) = geocode_lookup(column, nested)? else {
            continue;
        };
        let i = match lookups.iter().position(|l| *l == lookup) {
            Some(i) => i,
            None => {
                lookups.push(lookup);
                lookups.len() - 1
            }
        };
        columns.push((column, i + 1));
    }
    if columns.is_empty() {
        return Ok(None);
    }
    let mut inner = String::from("    SELECT\n");
    for (i, lookup) in lookups.iter().enumerate() {
        let n = i + 1;
        let separator = if n == lookups.len() { "" } else { "," };
        let geonames = if lookup.city {
            format!(
                "coalesce((SELECT COUNT(DISTINCT g.`{GAZETTEER_SCOPE}area`) {} AND g.`{GAZETTEER_SCOPE}area` RLIKE '{}'), 0)",
                lookup.from_where,
                rfm_geo::gazetteer::GEONAMES_CITY_AREA
            )
        } else {
            "0".to_owned()
        };
        let _ = writeln!(
            inner,
            "        {} AS `__rfm_place_{n}`,\n        \
             coalesce((SELECT COUNT(DISTINCT g.`{GAZETTEER_SCOPE}area`) {}), 0) AS `__rfm_areas_{n}`,\n        \
             {geonames} AS `__rfm_geonames_{n}`{separator}",
            lookup.identity, lookup.from_where
        );
    }
    let mut outer = String::from("SELECT\n");
    let count = columns.len();
    for (k, (column, n)) in columns.iter().enumerate() {
        let place = format!("`__rfm_place_{n}`");
        let areas = format!("`__rfm_areas_{n}`");
        let geonames = format!("`__rfm_geonames_{n}`");
        let values = [
            format!("COUNT(DISTINCT {place})"),
            format!("COUNT(DISTINCT CASE WHEN {areas} = 1 THEN {place} END)"),
            format!("COUNT(DISTINCT CASE WHEN {areas} > 1 THEN {place} END)"),
            format!("COUNT(DISTINCT CASE WHEN {areas} = 0 THEN {place} END)"),
            format!("COUNT(DISTINCT CASE WHEN {areas} = 1 AND {geonames} = 1 THEN {place} END)"),
        ];
        for (j, (value, name)) in values.iter().zip(GEOCODE_COUNTS).enumerate() {
            let last = k + 1 == count && j + 1 == GEOCODE_COUNTS.len();
            let separator = if last { "" } else { "," };
            let _ = writeln!(
                outer,
                "    {value} AS {}{separator}",
                ident(&format!("{}:{name}", column.delta_name))
            );
        }
    }
    let _ = write!(
        outer,
        "FROM (\n{inner}    {}\n) AS `__rfm_geocoded`",
        from.replace('\n', "\n    ")
    );
    Ok(Some(outer))
}

/// How a geocoded column finds its place: the gazetteer's rows that match the staged row, and
/// the member they are matched for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GeocodeLookup {
    /// `FROM <the gazetteer, its columns renamed> AS g WHERE <the match>`.
    from_where: String,
    /// The member on the staged row, null when it has none: its key, and its parent's when the
    /// lookup has one.
    identity: String,
    /// Whether it looks up a city, which GeoNames may place.
    city: bool,
}

/// The lookup of a geocoded column; `None` for any other column.
fn geocode_lookup(
    column: &ModelColumn,
    nested: &NestedWindows,
) -> Result<Option<GeocodeLookup>, SqlError> {
    let ColumnDefinition::Geocode {
        table,
        level,
        member,
        parent,
        country,
        matches,
        ..
    } = &column.definition
    else {
        return Ok(None);
    };
    let e = Emitter {
        column: &column.name,
        nested,
        in_window: false,
    };
    let key = |x: &TypedExpr| -> Result<String, SqlError> {
        Ok(format!("lower(trim(CAST({} AS STRING)))", e.expr(x)?))
    };
    let quote = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    let g = |name: &str| format!("g.`{GAZETTEER_SCOPE}{name}`");
    let mut member_key = key(member)?;
    // A member matched by hand is looked up as the place it was matched to.
    if !matches.is_empty() {
        let mut case = format!("CASE {member_key}");
        for (from, to) in matches {
            let _ = write!(case, " WHEN {} THEN {}", quote(from), quote(to));
        }
        let _ = write!(case, " ELSE {member_key} END");
        member_key = case;
    }
    let mut condition = format!(
        "{} = '{level}' AND {} = {member_key}",
        g("level"),
        g("key"),
        level = level.replace('\'', "''")
    );
    let mut identity = member_key.clone();
    if let Some(parent) = parent {
        let parent_key = key(parent)?;
        let _ = write!(condition, " AND {} = {parent_key}", g("parent_key"));
        identity = format!(
            "CASE WHEN {member_key} IS NOT NULL THEN concat({member_key}, '|', coalesce({parent_key}, '')) END"
        );
    } else if let Some(country) = country {
        let _ = write!(condition, " AND {} = {}", g("country"), quote(country));
    }
    let renamed: Vec<String> = rfm_geo::gazetteer::STAGED_SCHEMA
        .split(',')
        .filter_map(|c| c.split_whitespace().next())
        .map(|c| format!("{} AS `{GAZETTEER_SCOPE}{c}`", ident(c)))
        .collect();
    let mut places = format!("SELECT {} FROM {}", renamed.join(", "), ident(table));
    // A US city with its state also matches the second tier, whose rows are keyed by the state's
    // id: each is read once per spelling of its state, as a first-tier row is staged.
    if level.as_str() == "city" && parent.is_some() {
        let second: Vec<String> = rfm_geo::gazetteer::STAGED_SCHEMA
            .split(',')
            .filter_map(|c| c.split_whitespace().next())
            .map(|c| {
                let value = match c {
                    "level" => "'city'".to_owned(),
                    "parent_key" => "s.`key`".to_owned(),
                    other => format!("c.{}", ident(other)),
                };
                format!("{value} AS `{GAZETTEER_SCOPE}{c}`")
            })
            .collect();
        let _ = write!(
            places,
            " UNION ALL SELECT {} FROM {t} AS c JOIN (SELECT DISTINCT `area`, `key` FROM {t} \
             WHERE `level` = 'state') AS s ON s.`area` = c.`parent_key` WHERE c.`level` = '{}'",
            second.join(", "),
            rfm_geo::gazetteer::CITY_IN_STATE,
            t = ident(table),
        );
    }
    Ok(Some(GeocodeLookup {
        from_where: format!("FROM ({places}) AS g WHERE {condition}"),
        identity,
        city: level.as_str() == "city",
    }))
}

/// The value a date or date-time column writes: itself when the model holds its day
/// ([`MODEL_DATES`]), else null.
fn held_date(value: &str, t: ScalarType) -> String {
    let (first, last) = MODEL_DATES;
    let day = if t == ScalarType::Date {
        value.to_owned()
    } else {
        format!("CAST({value} AS DATE)")
    };
    format!("CASE WHEN {day} BETWEEN DATE'{first}' AND DATE'{last}' THEN {value} END")
}

/// The statement counting, per date or date-time column, the values [`held_date`] writes as
/// null: over the same rows, the values as computed before that.
fn unheld(dates: &[(&ModelColumn, String)], from: &str) -> String {
    let (first, last) = MODEL_DATES;
    let mut inner = String::from("    SELECT\n");
    let mut outer = String::from("SELECT\n");
    for (i, (column, value)) in dates.iter().enumerate() {
        let separator = if i + 1 == dates.len() { "" } else { "," };
        let name = ident(&column.delta_name);
        let _ = writeln!(inner, "        {value} AS {name}{separator}");
        let day = if column.value_type == ScalarType::Date {
            name.clone()
        } else {
            format!("CAST({name} AS DATE)")
        };
        let _ = writeln!(
            outer,
            "    COUNT_IF(NOT ({day} BETWEEN DATE'{first}' AND DATE'{last}')) AS {name}{separator}"
        );
    }
    let _ = write!(
        outer,
        "FROM (\n{inner}    {}\n) AS `__rfm_unheld`",
        from.replace('\n', "\n    ")
    );
    outer
}

/// A FIXED value read by an outer window. Spark does not nest windows, so the inner value is
/// computed in a layer below the `SELECT`. Under L6/L6w it has a rank marking a row of each
/// distinct combination of the outer and inner dimensions; the outer aggregates those rows only.
///
/// In the row reading (L10 or the deliberate violation), the layer holds the individual windows
/// without ranks, and the outer window aggregates its argument over all rows.
struct Nested {
    inner: TypedExpr,
    combined: Option<Vec<TypedExpr>>,
    value: String,
    rank: String,
}

struct NestedWindows {
    values: Vec<Nested>,
    per_row: bool,
}

impl NestedWindows {
    const EMPTY: Self = Self {
        values: Vec::new(),
        per_row: false,
    };
}

/// The nested windows of a table's derived columns, in column order.
fn nested_windows(table: &ModelTable, per_row: bool) -> NestedWindows {
    let values = table
        .columns
        .iter()
        .filter_map(|column| match &column.definition {
            ColumnDefinition::Derived { expr } => Some(expr),
            _ => None,
        });
    nested_values(values, per_row)
}

fn nested_values<'a>(
    values: impl IntoIterator<Item = &'a TypedExpr>,
    per_row: bool,
) -> NestedWindows {
    let mut out: Vec<Nested> = Vec::new();
    for expr in values {
        let mut add = |inner: &TypedExpr, combined: Option<Vec<TypedExpr>>| {
            if !out
                .iter()
                .any(|n| n.inner == *inner && n.combined == combined)
            {
                let i = out.len() + 1;
                out.push(Nested {
                    inner: inner.clone(),
                    combined,
                    value: format!("__rfm_nested_{i}"),
                    rank: format!("__rfm_nested_{i}_rank"),
                });
            }
        };
        crate::functions::visit(expr, &mut |e| {
            let ExprNode::Window { arg, .. } = &e.node else {
                return;
            };
            if let Some((inner, combined)) = nested_window(e, per_row) {
                add(inner, Some(combined));
            } else {
                crate::functions::visit(arg, &mut |a| {
                    if matches!(a.node, ExprNode::Window { .. }) {
                        add(a, None);
                    }
                });
            }
        });
    }
    NestedWindows {
        values: out,
        per_row,
    }
}

/// The inner value and its rank partition (the outer partition, then the dimensions it lacks).
fn nested_window(e: &TypedExpr, per_row: bool) -> Option<(&TypedExpr, Vec<TypedExpr>)> {
    if per_row {
        return None;
    }
    let ExprNode::Window {
        function,
        arg,
        partition_by,
        ..
    } = &e.node
    else {
        return None;
    };
    let inner_partition = per_combination(*function, arg)?;
    let mut combined = partition_by.clone();
    for p in inner_partition {
        if !combined.contains(&p) {
            combined.push(p);
        }
    }
    Some((arg, combined))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NestingRefusal {
    NotNested,
    ThreeLevels,
    NoDimension,
    Parameter,
    Lookup,
}

/// The largest FIXED partition of an eligible L6/L6w argument.
pub(crate) fn per_combination(
    function: AggregateFunction,
    arg: &TypedExpr,
) -> Option<Vec<TypedExpr>> {
    combination_partition(function, arg).ok().flatten()
}

pub(crate) fn nesting_refusal(
    function: AggregateFunction,
    arg: &TypedExpr,
) -> Option<NestingRefusal> {
    combination_partition(function, arg).err()
}

/// Whether multiplying a value by the number of rows holding it can change the aggregate.
pub(crate) const fn row_count_sensitive(function: AggregateFunction) -> bool {
    matches!(
        function,
        AggregateFunction::Sum
            | AggregateFunction::Avg
            | AggregateFunction::Count
            | AggregateFunction::Median
            | AggregateFunction::Stdev
            | AggregateFunction::StdevP
            | AggregateFunction::Var
            | AggregateFunction::VarP
    )
}

fn combination_partition(
    function: AggregateFunction,
    arg: &TypedExpr,
) -> Result<Option<Vec<TypedExpr>>, NestingRefusal> {
    let mut value = FixedValue::default();
    if !value.inspect(arg) || value.windows.is_empty() {
        return Ok(None);
    }
    if !value.parameter && value.windows.iter().any(|(arg, _)| has_window(arg)) {
        return Err(NestingRefusal::ThreeLevels);
    }
    // L6 keeps the single-window form for every outer aggregate, even for an extreme.
    if !matches!(arg.node, ExprNode::Window { .. }) && !row_count_sensitive(function) {
        return Ok(None);
    }
    if value.parameter {
        return Err(NestingRefusal::Parameter);
    }
    let subset = |a: &[TypedExpr], b: &[TypedExpr]| a.iter().all(|term| b.contains(term));
    let mut largest = value.windows[0].1;
    for (i, &(_, partition)) in value.windows.iter().enumerate() {
        if value.windows[..i]
            .iter()
            .any(|&(_, other)| !subset(partition, other) && !subset(other, partition))
        {
            return Err(NestingRefusal::NotNested);
        }
        if !subset(partition, largest) {
            largest = partition;
        }
    }
    if value.windows.iter().any(|(arg, _)| reads_lookup_alias(arg)) {
        return if row_count_sensitive(function) {
            Err(NestingRefusal::Lookup)
        } else {
            Ok(None)
        };
    }
    Ok(Some(largest.to_vec()))
}

fn reads_lookup_alias(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        found |= matches!(&e.node, ExprNode::Source { column }
            if column.starts_with(crate::names::LOOKUP_ALIAS_PREFIX));
    });
    found
}

#[derive(Default)]
struct FixedValue<'a> {
    windows: Vec<(&'a TypedExpr, &'a [TypedExpr])>,
    parameter: bool,
}

impl<'a> FixedValue<'a> {
    /// Walks the scalar tree, stopping at a window so its staged operands are not row reads
    /// of the outer expression.
    fn inspect(&mut self, e: &'a TypedExpr) -> bool {
        match &e.node {
            ExprNode::Window {
                arg, partition_by, ..
            } => {
                self.windows.push((arg, partition_by));
                true
            }
            ExprNode::Literal { .. } => true,
            ExprNode::Parameter { .. } => {
                self.parameter = true;
                true
            }
            ExprNode::Unary { operand, .. } => self.inspect(operand),
            ExprNode::Binary { left, right, .. } => self.inspect(left) && self.inspect(right),
            ExprNode::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .all(|b| self.inspect(&b.when) && self.inspect(&b.then))
                    && otherwise.as_deref().is_none_or(|e| self.inspect(e))
            }
            ExprNode::Call { args, .. } => args.iter().all(|e| self.inspect(e)),
            _ => false,
        }
    }
}

/// `FROM` the layer computing the nested windows' inner values and ranks over the staged
/// rows that `filter` keeps.
fn nested_layer(source: &str, nested: &NestedWindows, filter: &str) -> Result<String, SqlError> {
    let mut sql = String::from("FROM (\n    SELECT\n        *");
    for n in &nested.values {
        let e = Emitter {
            column: &n.value,
            nested: &NestedWindows::EMPTY,
            in_window: false,
        };
        let value = e.expr(&n.inner)?;
        let _ = write!(sql, ",\n        {value} AS {}", ident(&n.value));
        let Some(combined) = &n.combined else {
            continue;
        };
        let mut partition = Vec::new();
        for p in combined {
            partition.push(e.expr(p)?);
        }
        let Some(first) = partition.first() else {
            return Err(e.misplaced("a nested window over no dimensions"));
        };
        let _ = write!(
            sql,
            ",\n        row_number() OVER (PARTITION BY {} ORDER BY {first}) AS {}",
            partition.join(", "),
            ident(&n.rank)
        );
    }
    let _ = write!(
        sql,
        "\n    {}{}\n) AS `__rfm_layer`",
        source.replace('\n', "\n    "),
        filter.replace('\n', "\n    ")
    );
    Ok(sql)
}

/// The value of a model column on the staged row, cast to the type the model declares, so
/// that a staged decimal or an engine's widening of an aggregate never changes the model's
/// type.
fn column_value(column: &ModelColumn, nested: &NestedWindows) -> Result<String, SqlError> {
    let value = match &column.definition {
        ColumnDefinition::Copy { column: source } => ident(source),
        // Whole microseconds since the epoch, exactly as the staged time stamp holds them.
        ColumnDefinition::Microseconds { column: source } => {
            format!("unix_micros({})", ident(source))
        }
        ColumnDefinition::Derived { expr } => Emitter {
            column: &column.name,
            nested,
            in_window: false,
        }
        .expr(expr)?,
        ColumnDefinition::Key { column, table, key } => format!(
            "(SELECT MAX(k.`__rfm_n`) FROM (SELECT {key} AS `__rfm_v`, \
             dense_rank() OVER (ORDER BY {key}) AS `__rfm_n` FROM {table} \
             WHERE {key} IS NOT NULL GROUP BY {key}) AS k WHERE k.`__rfm_v` = {column})",
            key = ident(key),
            table = ident(table),
            column = ident(column),
        ),
        // Each value is compared with its part of a numbered combination; the parts are the
        // outer row's, so the subquery's own columns are aliased away from every staged name.
        ColumnDefinition::ComputedKey { parts, table, keys } => {
            if parts.is_empty() || parts.len() != keys.len() {
                return Err(SqlError::Misplaced {
                    column: column.name.clone(),
                    node: "a computed key whose parts and keys do not pair",
                });
            }
            let e = Emitter {
                column: &column.name,
                nested,
                in_window: false,
            };
            let keys: Vec<String> = keys.iter().map(|k| ident(k)).collect();
            let mut values = Vec::new();
            let mut matches = Vec::new();
            for (i, (part, key)) in parts.iter().zip(&keys).enumerate() {
                let alias = ident(&format!("__rfm_v{}", i + 1));
                values.push(format!("{key} AS {alias}"));
                matches.push(format!("k.{alias} = {}", e.expr(part)?));
            }
            let not_null: Vec<String> = keys.iter().map(|k| format!("{k} IS NOT NULL")).collect();
            format!(
                "(SELECT MAX(k.`__rfm_n`) FROM (SELECT {}, dense_rank() OVER (ORDER BY {}) AS \
                 `__rfm_n` FROM {} WHERE {} GROUP BY {}) AS k WHERE {})",
                values.join(", "),
                keys.join(", "),
                ident(table),
                not_null.join(" AND "),
                keys.join(", "),
                matches.join(" AND "),
            )
        }
        // Values grouped and compared under the collation, so values it counts as one share a
        // rank (the model merges case variants into one member). A member with an alias is
        // ranked by its alias text, matched under the same collation.
        ColumnDefinition::Rank {
            column,
            table,
            collation,
            aliases,
        } => {
            if collation.is_empty()
                || !collation
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(SqlError::Misplaced {
                    column: column.clone(),
                    node: "a rank by a collation that is not a Spark collation name",
                });
            }
            let shown = |name: &str| {
                if aliases.is_empty() {
                    return ident(name);
                }
                let mut case = String::from("CASE");
                for (member, alias) in aliases {
                    let _ = write!(
                        case,
                        " WHEN {} COLLATE {collation} = {} THEN {}",
                        ident(name),
                        spark_string(member),
                        spark_string(alias)
                    );
                }
                let _ = write!(case, " ELSE {} END", ident(name));
                format!("({case})")
            };
            format!(
                "(SELECT MAX(k.`__rfm_n`) FROM (SELECT `__rfm_v`, \
                 dense_rank() OVER (ORDER BY `__rfm_v`) AS `__rfm_n` FROM \
                 (SELECT DISTINCT {column} COLLATE {collation} AS `__rfm_v` FROM {table} \
                 WHERE {plain} IS NOT NULL) AS d) AS k \
                 WHERE k.`__rfm_v` = {value} COLLATE {collation})",
                column = shown(column),
                plain = ident(column),
                table = ident(table),
                value = shown(column),
            )
        }
        ColumnDefinition::Geocode { value, .. } => {
            let lookup = geocode_lookup(column, nested)?.ok_or_else(|| SqlError::Misplaced {
                column: column.name.clone(),
                node: "a geocoded column without a lookup",
            })?;
            format!(
                "(SELECT CASE WHEN COUNT(DISTINCT g.`{GAZETTEER_SCOPE}area`) = 1 \
                 THEN MAX(g.{}) END {})",
                ident(&format!("{GAZETTEER_SCOPE}{value}")),
                lookup.from_where,
            )
        }
    };
    let target = spark_type(column.value_type);
    Ok(if is_cast_to(&value, target) {
        value
    } else {
        format!("CAST({value} AS {target})")
    })
}

/// The condition of a data source filter on the staged row, over the column's value as the
/// `SELECT` computes it. `WHERE` runs before the window aggregates of the `SELECT`, so the
/// filter applies before any FIXED value, as stage 1 does. SQL drops a row whose condition is
/// null, so null is tested explicitly where Tableau keeps it.
fn row_filter(table: &ModelTable, filter: &RowFilter) -> Result<String, SqlError> {
    let unknown = || SqlError::Misplaced {
        column: filter.column.clone(),
        node: "a row filter on a column the table does not have",
    };
    let column = table
        .columns
        .iter()
        .find(|c| c.name == filter.column)
        .ok_or_else(unknown)?;
    let e = Emitter {
        column: &column.name,
        nested: &NestedWindows::EMPTY,
        in_window: false,
    };
    if let ColumnDefinition::Derived { expr } = &column.definition
        && has_window(expr)
    {
        return Err(e.misplaced("a window aggregate in a row filter"));
    }
    let x = column_value(column, &NestedWindows::EMPTY)?;
    let t = column.value_type;
    let list = |values: &[&Literal]| -> Result<String, SqlError> {
        let mut out = Vec::new();
        for v in values {
            out.push(e.literal(v, t)?);
        }
        Ok(out.join(", "))
    };
    Ok(match &filter.predicate {
        FilterPredicate::All => "TRUE".to_owned(),
        FilterPredicate::Empty => "FALSE".to_owned(),
        FilterPredicate::Top { .. } => return Err(e.misplaced("a top-N filter in a row filter")),
        FilterPredicate::Tuples { .. } => {
            return Err(e.misplaced("a tuple filter in a row filter"));
        }
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
            let keep = matches!(filter.predicate, FilterPredicate::In { .. });
            let null = values.contains(&Literal::Null);
            let rest: Vec<&Literal> = values.iter().filter(|v| **v != Literal::Null).collect();
            // The non-null values a row may hold: the list, then each run (never null).
            let mut parts = Vec::new();
            if !rest.is_empty() {
                parts.push(format!("{x} IN ({})", list(&rest)?));
            }
            for span in ranges {
                parts.push(format!(
                    "({x} >= {} AND {x} <= {})",
                    e.literal(&span.min, t)?,
                    e.literal(&span.max, t)?
                ));
            }
            let rest = match parts.len() {
                0 => None,
                1 => parts.pop(),
                _ => Some(format!("({})", parts.join(" OR "))),
            };
            match (keep, null, rest) {
                (true, true, None) => format!("{x} IS NULL"),
                (true, true, Some(r)) => format!("({x} IS NULL OR {r})"),
                (true, false, Some(r)) => r,
                (false, true, None) => format!("{x} IS NOT NULL"),
                (false, true, Some(r)) => format!("({x} IS NOT NULL AND NOT {r})"),
                (false, false, Some(r)) => format!("({x} IS NULL OR NOT {r})"),
                (true, false, None) => "FALSE".to_owned(),
                (false, false, None) => "TRUE".to_owned(),
            }
        }
        FilterPredicate::Range {
            min,
            max,
            keep_null,
        } => {
            let mut bounds = Vec::new();
            if let Some(min) = min {
                bounds.push(format!("{x} >= {}", e.literal(min, t)?));
            }
            if let Some(max) = max {
                bounds.push(format!("{x} <= {}", e.literal(max, t)?));
            }
            match (bounds.is_empty(), *keep_null) {
                (true, true) => "TRUE".to_owned(),
                (true, false) => format!("{x} IS NOT NULL"),
                (false, true) => format!("({x} IS NULL OR ({}))", bounds.join(" AND ")),
                (false, false) => format!("({x} IS NOT NULL AND {})", bounds.join(" AND ")),
            }
        }
    })
}

/// Whether `e` holds a window aggregate.
pub(crate) fn has_window(e: &TypedExpr) -> bool {
    match &e.node {
        ExprNode::Window { .. } => true,
        ExprNode::Unary { operand, .. } => has_window(operand),
        ExprNode::Binary { left, right, .. } => has_window(left) || has_window(right),
        ExprNode::If {
            branches,
            otherwise,
        } => {
            branches
                .iter()
                .any(|b| has_window(&b.when) || has_window(&b.then))
                || otherwise.as_deref().is_some_and(has_window)
        }
        ExprNode::Call { args, .. } => args.iter().any(has_window),
        _ => false,
    }
}

/// Whether sql is one CAST(… AS target), whose opening parenthesis closes at the end.
fn is_cast_to(sql: &str, target: &str) -> bool {
    let Some(inner) = sql.strip_prefix("CAST(") else {
        return false;
    };
    if !sql.ends_with(&format!(" AS {target})")) {
        return false;
    }
    let mut depth = 1_usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (Some('\''), '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '`' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    return i + 1 == inner.len();
                }
            }
            (None, _) => {}
        }
    }
    false
}

/// A back-quoted Spark identifier.
#[must_use]
pub fn ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// A Spark string literal.
fn spark_string(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The Spark SQL type of a scalar type.
#[must_use]
pub const fn spark_type(t: ScalarType) -> &'static str {
    match t {
        ScalarType::Boolean => "BOOLEAN",
        ScalarType::Integer => "BIGINT",
        ScalarType::Real => "DOUBLE",
        ScalarType::String => "STRING",
        ScalarType::Date => "DATE",
        ScalarType::DateTime => "TIMESTAMP",
    }
}

/// A row-level value as a Spark SQL expression over its table's staged columns, as the derive
/// step computes it (the part of a [`ColumnDefinition::ComputedKey`], for one).
///
/// # Errors
///
/// When the value is not a row-level value of staged columns and literals.
pub fn row_sql(value: &TypedExpr) -> Result<String, SqlError> {
    Emitter {
        column: "a row-level value",
        nested: &NestedWindows::EMPTY,
        in_window: false,
    }
    .expr(value)
}

struct Emitter<'a> {
    column: &'a str,
    nested: &'a NestedWindows,
    /// Emitting a window's argument, where a window is the value its layer computed.
    in_window: bool,
}

impl Emitter<'_> {
    fn misplaced(&self, node: &'static str) -> SqlError {
        SqlError::Misplaced {
            column: self.column.to_owned(),
            node,
        }
    }

    fn unsupported(&self, key: &str) -> SqlError {
        SqlError::Unsupported {
            column: self.column.to_owned(),
            key: key.to_owned(),
        }
    }

    fn expr(&self, e: &TypedExpr) -> Result<String, SqlError> {
        Ok(match &e.node {
            ExprNode::Source { column } => ident(column),
            ExprNode::Column { .. } => return Err(self.misplaced("a model column")),
            ExprNode::Lod { .. } => return Err(self.misplaced("a level-of-detail value")),
            ExprNode::Cell { .. } => return Err(self.misplaced("a table-calculation cell")),
            ExprNode::Aggregate { .. } => return Err(self.misplaced("an aggregate")),
            ExprNode::Literal { value } | ExprNode::Parameter { value, .. } => {
                self.literal(value, e.value_type)?
            }
            ExprNode::Unary { op, operand } => {
                let operand = self.expr(operand)?;
                match op {
                    UnaryOperator::Neg => format!("(- {operand})"),
                    UnaryOperator::Not => format!("(NOT {operand})"),
                }
            }
            ExprNode::Binary { op, left, right } => {
                let l = self.expr(left)?;
                let r = self.expr(right)?;
                match op {
                    BinaryOperator::Div => format!("try_divide({l}, {r})"),
                    other => format!("({l} {} {r})", binary_operator(*other)),
                }
            }
            ExprNode::If {
                branches,
                otherwise,
            } => {
                let mut s = String::from("CASE");
                for b in branches {
                    let when = self.expr(&b.when)?;
                    let then = self.expr(&b.then)?;
                    let _ = write!(s, " WHEN {when} THEN {then}");
                }
                if let Some(o) = otherwise {
                    let o = self.expr(o)?;
                    let _ = write!(s, " ELSE {o}");
                }
                s.push_str(" END");
                s
            }
            ExprNode::Call { function, args } => self.call(*function, args, e.value_type)?,
            ExprNode::Window { .. } if self.in_window => {
                let n = self
                    .nested
                    .values
                    .iter()
                    .find(|n| n.inner == *e && n.combined.is_none())
                    .ok_or_else(|| self.misplaced("a window inside a window's expression"))?;
                ident(&n.value)
            }
            ExprNode::Window {
                function,
                arg,
                partition_by,
                percentile,
            } => {
                // A window the layer already computes is read from the layer, never computed
                // again: two computations of one floating-point sum need not be equal, and an
                // expression comparing them (a nested maximum against its own member) must
                // compare one value with itself, as Tableau's single subquery does.
                if let Some(n) = self.nested.values.iter().find(|n| n.inner == *e) {
                    return Ok(ident(&n.value));
                }
                let f = match (function, percentile) {
                    (AggregateFunction::Sum, None) => "sum",
                    (AggregateFunction::Avg, None) => "avg",
                    (AggregateFunction::Min, None) => "min",
                    (AggregateFunction::Max, None) => "max",
                    (AggregateFunction::Count, None) => "count",
                    // Spark has no distinct window aggregate: the size of the set of values.
                    (AggregateFunction::CountD, None) => "collect_set",
                    // Exact, with linear interpolation between ranks; `percentile_approx` is not.
                    (AggregateFunction::Median, _) => "percentile",
                    (other, _) => {
                        return Err(self.unsupported(crate::functions::window_key(*other)));
                    }
                };
                let mut partition = Vec::new();
                for p in partition_by {
                    partition.push(self.expr(p)?);
                }
                let arg = if let Some((inner, combined)) = nested_window(e, self.nested.per_row) {
                    let n = self
                        .nested
                        .values
                        .iter()
                        .find(|n| n.inner == *inner && n.combined.as_ref() == Some(&combined))
                        .ok_or_else(|| self.misplaced("a nested window outside its layer"))?;
                    format!(
                        "CASE WHEN {} = 1 THEN {} END",
                        ident(&n.rank),
                        ident(&n.value)
                    )
                } else {
                    if row_count_sensitive(*function)
                        && nesting_refusal(*function, arg) == Some(NestingRefusal::Lookup)
                    {
                        return Err(
                            self.misplaced("a row-count-sensitive nested window reading a lookup")
                        );
                    }
                    Emitter {
                        column: self.column,
                        nested: self.nested,
                        in_window: true,
                    }
                    .expr(arg)?
                };
                let arg = match (function, percentile) {
                    (_, Some(p)) => format!("{arg}, {p}"),
                    (AggregateFunction::Median, None) => format!("{arg}, 0.5"),
                    _ => arg,
                };
                let window = if partition.is_empty() {
                    format!("{f}({arg}) OVER ()")
                } else {
                    format!("{f}({arg}) OVER (PARTITION BY {})", partition.join(", "))
                };
                if *function == AggregateFunction::CountD {
                    format!("CAST(size({window}) AS BIGINT)")
                } else {
                    window
                }
            }
        })
    }

    fn call(
        &self,
        function: ScalarFunction,
        args: &[TypedExpr],
        value_type: ScalarType,
    ) -> Result<String, SqlError> {
        let mut a = Vec::new();
        for arg in args {
            a.push(self.expr(arg)?);
        }
        Ok(match (function, a.as_slice()) {
            (ScalarFunction::Abs, [x]) => format!("abs({x})"),
            (ScalarFunction::IsNull, [x]) => format!("({x} IS NULL)"),
            (ScalarFunction::IfNull, [x, y]) => format!("coalesce({x}, {y})"),
            (ScalarFunction::DatePart { part: DatePart::My }, [x]) => {
                format!("(year({x}) * 100 + month({x}))")
            }
            (ScalarFunction::DatePart { part }, [x]) => {
                let f = match part {
                    DatePart::Year => "year",
                    DatePart::Quarter => "quarter",
                    DatePart::Month => "month",
                    DatePart::Day => "dayofmonth",
                    DatePart::Hour => "hour",
                    DatePart::Minute => "minute",
                    DatePart::Second => "second",
                    DatePart::Week | DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                        return Err(self.unsupported("DATEPART"));
                    }
                };
                format!("{f}({x})")
            }
            (ScalarFunction::DateTrunc { part }, [x]) => {
                let unit = match part {
                    DatePart::Year => "YEAR",
                    DatePart::Quarter => "QUARTER",
                    DatePart::Month => "MONTH",
                    DatePart::Day => "DAY",
                    DatePart::Hour => "HOUR",
                    DatePart::Minute => "MINUTE",
                    DatePart::Second => "SECOND",
                    DatePart::Week | DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                        return Err(self.unsupported("DATETRUNC"));
                    }
                };
                if value_type == ScalarType::Date {
                    format!("CAST(date_trunc('{unit}', {x}) AS DATE)")
                } else {
                    format!("date_trunc('{unit}', {x})")
                }
            }
            (ScalarFunction::DaysBetween, [x, y]) => format!("CAST(datediff({x}, {y}) AS DOUBLE)"),
            (ScalarFunction::Week { start }, [x]) => format!(
                "((dayofyear({x}) + 6 + pmod(dayofweek(trunc({x}, 'YEAR')) - {}, 7)) div 7)",
                start.number()
            ),
            (ScalarFunction::Weekday { start }, [x]) => {
                format!("(pmod(dayofweek({x}) - {}, 7) + 1)", start.number())
            }
            (ScalarFunction::WeekTrunc { start }, [x]) => {
                let monday = week_start(x, start);
                if value_type == ScalarType::Date {
                    monday
                } else {
                    format!("CAST({monday} AS TIMESTAMP)")
                }
            }
            (ScalarFunction::IsoWeek, [x]) => format!("weekofyear({x})"),
            (
                ScalarFunction::FiscalDatePart { .. }
                | ScalarFunction::FiscalDateTrunc { .. }
                | ScalarFunction::FiscalWeek { .. },
                [x],
            ) => crate::fiscal::spark(function, x, value_type)
                .ok_or_else(|| self.unsupported("a fiscal date part"))?,
            (ScalarFunction::IsoWeekday, [x]) => format!("(pmod(dayofweek({x}) - 2, 7) + 1)"),
            (ScalarFunction::IsoYear, [x]) => {
                format!("year(date_add({}, 3))", week_start(x, DayOfWeek::Monday))
            }
            // Not `least`: Spark's skips a null argument.
            (ScalarFunction::IsoQuarter, [x]) => {
                format!(
                    "CASE WHEN weekofyear({x}) >= 40 THEN 4 ELSE (weekofyear({x}) - 1) div 13 + 1 END"
                )
            }
            (ScalarFunction::MakeDate, [y, m, d]) => {
                let date = format!(
                    "CASE WHEN {y} BETWEEN 1 AND 9999 AND abs({m}) <= 120000 \
                     AND abs({d}) <= 3660000 THEN date_add(add_months(make_date(CAST({y} AS INT), \
                     1, 1), CAST({m} - 1 AS INT)), CAST({d} - 1 AS INT)) END"
                );
                format!(
                    "CASE WHEN {date} BETWEEN DATE'0001-01-01' AND DATE'9999-12-31' THEN {date} END"
                )
            }
            (ScalarFunction::MakeTime, [h, m, s]) => format!(
                "CASE WHEN abs({h}) <= 1000000 AND abs({m}) <= 1000000 AND abs({s}) <= 1000000 \
                 THEN timestampadd(SECOND, {h} * 3600 + {m} * 60 + {s}, \
                 TIMESTAMP'1899-01-01 00:00:00') END"
            ),
            (ScalarFunction::DateParse { locale }, [_, s]) => {
                let reader = match args.first().map(|p| &p.node) {
                    Some(ExprNode::Literal {
                        value: Literal::String { value },
                    }) => crate::dateparse::reader(value).ok(),
                    _ => None,
                };
                reader
                    .ok_or_else(|| self.unsupported("DATEPARSE (pattern)"))?
                    .spark(s, locale)
            }
            (ScalarFunction::MonthName, [x]) => {
                format!("element_at(array({}), month({x}))", names(&MONTHS))
            }
            (ScalarFunction::WeekdayName, [x]) => {
                format!("element_at(array({}), dayofweek({x}))", names(&WEEKDAYS))
            }
            (ScalarFunction::DateDiff { part, start }, [x, y]) => {
                self.date_diff(part, start, x, y)?
            }
            (ScalarFunction::DateAdd { part }, [n, d]) => self.date_add(part, n, d, args)?,
            (ScalarFunction::Round, [x]) => format!("round({x})"),
            (ScalarFunction::Round, [x, digits]) => format!("round({x}, {digits})"),
            (ScalarFunction::Ceiling, [x]) => format!("ceil({x})"),
            (ScalarFunction::Floor, [x]) => format!("floor({x})"),
            (ScalarFunction::Sign, [x]) => format!("CAST(signum({x}) AS BIGINT)"),
            (ScalarFunction::Sqrt, [x]) => {
                format!("CASE WHEN {x} < 0 THEN NULL ELSE sqrt({x}) END")
            }
            (ScalarFunction::Square, [x]) => format!("power({x}, 2)"),
            (ScalarFunction::Exp, [x]) => {
                format!("CASE WHEN {x} > {EXP_LIMIT} THEN NULL ELSE exp({x}) END")
            }
            (ScalarFunction::Ln, [x]) => format!("CASE WHEN {x} > 0 THEN ln({x}) END"),
            (ScalarFunction::Log, [x]) => format!("CASE WHEN {x} > 0 THEN log10({x}) END"),
            (ScalarFunction::Log, [x, b]) => {
                format!("CASE WHEN {x} > 0 AND {b} > 0 AND {b} <> 1 THEN log({b}, {x}) END")
            }
            (ScalarFunction::Power, [x, y]) => format!(
                "CASE WHEN ({x} < 0 AND {y} <> floor({y})) OR ({x} = 0 AND {y} < 0) THEN NULL \
                 ELSE power({x}, {y}) END"
            ),
            (ScalarFunction::Mod, [x, y]) => format!("({x} % NULLIF({y}, 0))"),
            (ScalarFunction::IntDiv, [x, y]) => format!("({x} div NULLIF({y}, 0))"),
            (ScalarFunction::Pi, []) => "pi()".to_owned(),
            (ScalarFunction::Radians, [x]) => format!("radians({x})"),
            (ScalarFunction::Degrees, [x]) => format!("degrees({x})"),
            (ScalarFunction::Sin, [x]) => format!("sin({x})"),
            (ScalarFunction::Cos, [x]) => format!("cos({x})"),
            (ScalarFunction::Tan, [x]) => format!("tan({x})"),
            (ScalarFunction::Cot, [x]) => format!("CASE WHEN {x} = 0 THEN NULL ELSE cot({x}) END"),
            (ScalarFunction::Asin, [x]) => format!("CASE WHEN abs({x}) <= 1 THEN asin({x}) END"),
            (ScalarFunction::Acos, [x]) => format!("CASE WHEN abs({x}) <= 1 THEN acos({x}) END"),
            (ScalarFunction::Atan, [x]) => format!("atan({x})"),
            (ScalarFunction::Atan2, [y, x]) => format!("atan2({y}, {x})"),
            (ScalarFunction::Least | ScalarFunction::Greatest, [x, y]) => {
                let f = if function == ScalarFunction::Least {
                    "least"
                } else {
                    "greatest"
                };
                // Spark's least and greatest skip nulls; Tableau's MIN(a, b) is null.
                if args.iter().any(|a| a.nullable) {
                    format!("CASE WHEN {x} IS NULL OR {y} IS NULL THEN NULL ELSE {f}({x}, {y}) END")
                } else {
                    format!("{f}({x}, {y})")
                }
            }
            (ScalarFunction::Len, [s]) => format!("char_length({s})"),
            (ScalarFunction::Left, [s, n]) => format!("left({s}, {n})"),
            (ScalarFunction::Right, [s, n]) => format!("right({s}, {n})"),
            (ScalarFunction::Mid, [s, start]) => {
                format!("CASE WHEN {start} < 1 THEN NULL ELSE substring({s}, {start}) END")
            }
            (ScalarFunction::Mid, [s, start, n]) => {
                format!("CASE WHEN {start} < 1 THEN NULL ELSE substring({s}, {start}, {n}) END")
            }
            (ScalarFunction::Upper, [s]) => format!("upper({s})"),
            (ScalarFunction::Lower, [s]) => format!("lower({s})"),
            (ScalarFunction::Trim, [s]) => format!("trim({s})"),
            (ScalarFunction::LTrim, [s]) => format!("ltrim({s})"),
            (ScalarFunction::RTrim, [s]) => format!("rtrim({s})"),
            (ScalarFunction::Contains, [s, sub]) => format!("(instr({s}, {sub}) > 0)"),
            (ScalarFunction::StartsWith, [s, p]) => {
                format!("(left(ltrim({s}), char_length({p})) = {p})")
            }
            (ScalarFunction::EndsWith, [s, p]) => {
                format!("(right(rtrim({s}), char_length({p})) = {p})")
            }
            (ScalarFunction::Find, [s, sub]) => format!("locate({sub}, {s})"),
            (ScalarFunction::Find, [s, sub, start]) => format!("locate({sub}, {s}, {start})"),
            (ScalarFunction::Replace, [s, from, to]) => format!("replace({s}, {from}, {to})"),
            (ScalarFunction::Concat, [x, y]) => format!("concat({x}, {y})"),
            (ScalarFunction::Split, [s, d, n]) => format!("split_part({s}, {d}, {n})"),
            (ScalarFunction::Space, [n]) => format!("repeat(' ', {n})"),
            (ScalarFunction::Ascii, [s]) => {
                format!("CASE WHEN {s} = '' THEN NULL ELSE ascii({s}) END")
            }
            (ScalarFunction::Char, _) => return Err(self.unsupported("CHAR")),
            (ScalarFunction::RegexpMatch, [s, p]) => format!("({s} RLIKE {})", unicode(p)),
            (ScalarFunction::RegexpExtract, [s, p]) => {
                let p = unicode(p);
                format!("CASE WHEN {s} RLIKE {p} THEN regexp_extract({s}, {p}, 1) END")
            }
            (ScalarFunction::RegexpReplace, [s, p, r]) => {
                format!("regexp_replace({s}, {}, {r})", unicode(p))
            }
            (ScalarFunction::RegexpExtractNth, [s, p, n]) => {
                let p = unicode(p);
                format!(
                    "CASE WHEN {s} RLIKE {p} THEN regexp_extract({s}, {p}, CAST({n} AS INT)) END"
                )
            }
            // A word ends after each character that is neither a letter nor a digit.
            (ScalarFunction::Proper, [s]) => format!(
                "array_join(transform(split(lower({s}), '(?<=[^\\\\p{{L}}\\\\p{{N}}])(?![\\\\uDC00-\\\\uDFFF])', \
                 -1), \
                 rfm_w -> concat(upper(substr(rfm_w, 1, 1)), substr(rfm_w, 2))), '')"
            ),
            // Each search starts one character after the previous occurrence; 0 once one fails.
            // The first arm: Spark's `locate` returns 0, not null, for a null start.
            (ScalarFunction::FindNth, [s, sub, n]) => format!(
                "aggregate(sequence(1, CAST({n} AS INT)), 0, (rfm_acc, rfm_i) -> CASE WHEN \
                 rfm_acc IS NULL THEN NULL WHEN rfm_i > 1 AND rfm_acc = 0 THEN 0 ELSE \
                 locate({sub}, {s}, rfm_acc + 1) END)"
            ),
            // A real whole by construction (`STR (whole real)`): written as the integer it
            // holds, refused loudly should it not hold one.
            (ScalarFunction::Str, [x])
                if args
                    .first()
                    .is_some_and(|a| a.value_type == ScalarType::Real) =>
            {
                format!(
                    "CASE WHEN {x} IS NULL THEN NULL WHEN {x} = floor({x}) AND abs({x}) < 1e15 \
                     THEN CAST(CAST({x} AS BIGINT) AS STRING) ELSE raise_error('{}') END",
                    crate::dax::WHOLE_STR_REFUSAL
                )
            }
            // A real of at most `places` decimal places (`STR (real of few places)`): its
            // decimal at that scale, which is its shortest, less the trailing zeros and a bare
            // point (the scale is at least 1, so a point is always there to stop at); refused
            // loudly should a value be off the scale the statistics showed.
            (ScalarFunction::StrPlaces { places }, [x]) => {
                let Some(bound) = 15_u8
                    .checked_sub(places)
                    .filter(|_| (1..=4).contains(&places))
                else {
                    return Err(self.misplaced("STR of a real of other than 1 to 4 places"));
                };
                format!(
                    "CASE WHEN {x} IS NULL THEN NULL WHEN NOT isnan({x}) AND abs({x}) < 1e{bound} \
                     AND try_cast(try_cast({x} AS DECIMAL(38, {places})) AS DOUBLE) = {x} THEN \
                     regexp_replace(CAST(try_cast({x} AS DECIMAL(38, {places})) AS STRING), \
                     '[.]?0+$', '') ELSE raise_error('{}') END",
                    PLACES_STR_REFUSAL
                )
            }
            (ScalarFunction::Str, [x]) => format!("CAST({x} AS STRING)"),
            // A real rounded to `digits` places: a decimal of that scale keeps its trailing
            // zeros and has no exponent.
            (ScalarFunction::Str, [x, _]) => {
                let Some(digits) = args.get(1).and_then(crate::functions::str_digits) else {
                    return Err(self.misplaced("STR of a real with digits that are not 0 or 1"));
                };
                format!("CAST(try_cast({x} AS DECIMAL(38, {digits})) AS STRING)")
            }
            (ScalarFunction::ToInteger, [x])
                if args
                    .first()
                    .is_some_and(|s| s.value_type == ScalarType::String) =>
            {
                // A plain decimal numeral, truncated toward zero (a cast of a double to BIGINT);
                // anything else is null.
                format!(
                    "CASE WHEN {x} RLIKE '^ *[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+) *$' AND \
                     abs(try_cast(trim({x}) AS DOUBLE)) < 9.2233720368547758E18 THEN \
                     CAST(try_cast(trim({x}) AS DOUBLE) AS BIGINT) END"
                )
            }
            (ScalarFunction::ToInteger, [x]) => format!("CAST({x} AS BIGINT)"),
            (ScalarFunction::ToReal, [x])
                if args
                    .first()
                    .is_some_and(|s| s.value_type == ScalarType::String) =>
            {
                // A plain decimal numeral; anything else is null.
                format!(
                    "CASE WHEN {x} RLIKE '^ *[+-]?([0-9]+[.]?[0-9]*|[.][0-9]+) *$' THEN \
                     try_cast(trim({x}) AS DOUBLE) END"
                )
            }
            (ScalarFunction::ToReal, [x]) => format!("CAST({x} AS DOUBLE)"),
            (ScalarFunction::ToDate, [x]) => format!("CAST({x} AS DATE)"),
            (ScalarFunction::ToDateTime, [x]) => format!("CAST({x} AS TIMESTAMP)"),
            (ScalarFunction::InMembers, [x, members @ ..])
                if !members.is_empty() && args[1..].iter().all(|m| {
                    m.value_type == args[0].value_type
                        && matches!(&m.node, ExprNode::Literal { value } if *value != Literal::Null)
                }) =>
            {
                format!("({x} IN ({}))", members.join(", "))
            }
            _ => return Err(self.misplaced("a call with the wrong number of arguments")),
        })
    }

    /// The number of `part` boundaries from `x` to `y` (Tableau's `DATEDIFF`).
    fn date_diff(
        &self,
        part: DatePart,
        start: DayOfWeek,
        x: &str,
        y: &str,
    ) -> Result<String, SqlError> {
        let days = format!("datediff(CAST({y} AS DATE), CAST({x} AS DATE))");
        let hours = format!("({days} * 24 + (hour({y}) - hour({x})))");
        let minutes = format!("({hours} * 60 + (minute({y}) - minute({x})))");
        Ok(match part {
            DatePart::Year => format!("(year({y}) - year({x}))"),
            DatePart::Quarter => {
                format!("((year({y}) * 4 + quarter({y})) - (year({x}) * 4 + quarter({x})))")
            }
            DatePart::Month => {
                format!("((year({y}) * 12 + month({y})) - (year({x}) * 12 + month({x})))")
            }
            DatePart::Week => format!(
                "(datediff({}, {}) div 7)",
                week_start(y, start),
                week_start(x, start)
            ),
            DatePart::Day => days,
            DatePart::Hour => hours,
            DatePart::Minute => minutes,
            DatePart::Second => format!("({minutes} * 60 + (second({y}) - second({x})))"),
            DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                return Err(self.unsupported("DATEDIFF (part)"));
            }
        })
    }

    /// `n` parts added to `d`, keeping its type (Tableau's `DATEADD`).
    fn date_add(
        &self,
        part: DatePart,
        n: &str,
        d: &str,
        args: &[TypedExpr],
    ) -> Result<String, SqlError> {
        let date_time = args
            .get(1)
            .is_some_and(|a| a.value_type == ScalarType::DateTime);
        if date_time {
            let unit = match part {
                DatePart::Year => "YEAR",
                DatePart::Quarter => "QUARTER",
                DatePart::Month => "MONTH",
                DatePart::Week => "WEEK",
                DatePart::Day => "DAY",
                DatePart::Hour => "HOUR",
                DatePart::Minute => "MINUTE",
                DatePart::Second => "SECOND",
                DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                    return Err(self.unsupported("DATEADD (part)"));
                }
            };
            return Ok(format!("timestampadd({unit}, {n}, {d})"));
        }
        Ok(match part {
            DatePart::Year => format!("add_months({d}, CAST({n} * 12 AS INT))"),
            DatePart::Quarter => format!("add_months({d}, CAST({n} * 3 AS INT))"),
            DatePart::Month => format!("add_months({d}, CAST({n} AS INT))"),
            DatePart::Week => format!("date_add({d}, CAST({n} * 7 AS INT))"),
            DatePart::Day => format!("date_add({d}, CAST({n} AS INT))"),
            DatePart::Hour | DatePart::Minute | DatePart::Second => {
                return Err(self.unsupported("DATEADD (time)"));
            }
            DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                return Err(self.unsupported("DATEADD (part)"));
            }
        })
    }

    fn literal(&self, value: &Literal, t: ScalarType) -> Result<String, SqlError> {
        let bad = || SqlError::Literal {
            column: self.column.to_owned(),
            value: format!("{value:?}"),
        };
        Ok(match value {
            Literal::Null => format!("CAST(NULL AS {})", spark_type(t)),
            Literal::Boolean { value } => if *value { "TRUE" } else { "FALSE" }.to_owned(),
            // The smallest integer has no positive counterpart to negate.
            Literal::Integer { value: i64::MIN } => format!("({}L - 1L)", i64::MIN + 1),
            Literal::Integer { value } => format!("{value}L"),
            Literal::Real { value } => {
                format!("CAST({} AS DOUBLE)", canonical_real(value).ok_or_else(bad)?)
            }
            Literal::String { value } => spark_string(value),
            Literal::Date { value } => {
                let (y, m, d) = date(value).ok_or_else(bad)?;
                format!("DATE'{y:04}-{m:02}-{d:02}'")
            }
            Literal::DateTime { value } => {
                let ((y, m, d), (h, mi, s)) = date_time(value).ok_or_else(bad)?;
                format!("TIMESTAMP'{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}'")
            }
        })
    }
}

/// A pattern for Java's regular expressions with the flag that makes `\w`, `\d`, `\s`, `\b`,
/// the POSIX classes and `(?i)` Unicode-aware, as ICU's (Tableau's) are. The planner passes
/// only literal patterns, so the flag goes inside the quotes.
fn unicode(pattern: &str) -> String {
    match pattern.strip_prefix('\'') {
        Some(rest) => format!("'(?U){rest}"),
        None => format!("concat('(?U)', {pattern})"),
    }
}
/// The largest argument of `EXP` with a finite double result.
pub(crate) const EXP_LIMIT: &str = "709.782712893384";

/// The error `STR` of a real of few decimal places raises for a value off the scale the staged
/// copy's statistics showed, which only values changed since they were counted can give it
/// (`STR (real of few places)`). It holds no quote.
pub(crate) const PLACES_STR_REFUSAL: &str =
    "STR of a real with more decimal places than its statistics counted";

/// The month names `DATENAME` returns (English).
pub(crate) const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The weekday names `DATENAME` returns (English), Sunday first.
pub(crate) const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

fn names(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| format!("'{n}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The date of the latest `start` day on or before `x`.
pub(crate) fn week_start(x: &str, start: DayOfWeek) -> String {
    format!(
        "date_sub(CAST({x} AS DATE), pmod(dayofweek({x}) - {}, 7))",
        start.number()
    )
}

const fn binary_operator(op: BinaryOperator) -> &'static str {
    match op {
        BinaryOperator::Add => "+",
        BinaryOperator::Sub => "-",
        BinaryOperator::Mul => "*",
        BinaryOperator::Div => "/",
        BinaryOperator::Eq => "=",
        BinaryOperator::Ne => "<>",
        BinaryOperator::Lt => "<",
        BinaryOperator::Le => "<=",
        BinaryOperator::Gt => ">",
        BinaryOperator::Ge => ">=",
        BinaryOperator::And => "AND",
        BinaryOperator::Or => "OR",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_node_is_emitted_exactly_when_the_function_table_has_a_spark_form() {
        use crate::functions::{Engine, samples, unsupported};
        let source = |t: ScalarType| TypedExpr {
            value_type: t,
            nullable: true,
            node: ExprNode::Source {
                column: "c".to_owned(),
            },
        };
        let e = Emitter {
            column: "c",
            nested: &NestedWindows::EMPTY,
            in_window: false,
        };
        for sample in samples(&source, &source) {
            if matches!(sample.node, ExprNode::Aggregate { .. }) {
                continue;
            }
            let missing = unsupported(&sample, Engine::Spark);
            let emitted = e.expr(&sample);
            assert_eq!(
                emitted.is_ok(),
                missing.is_empty(),
                "{:?}: {emitted:?}, table: {missing:?}",
                sample.node
            );
        }
    }

    #[test]
    fn a_geocode_without_its_parent_looks_up_in_the_default_country_and_follows_hand_matches() {
        let source = TypedExpr {
            value_type: ScalarType::String,
            nullable: true,
            node: ExprNode::Source {
                column: "city".to_owned(),
            },
        };
        let column = |parent: Option<TypedExpr>| ModelColumn {
            name: "lat".to_owned(),
            finishing: false,
            delta_name: "lat".to_owned(),
            value_type: ScalarType::Real,
            definition: ColumnDefinition::Geocode {
                table: "rfm_gazetteer".to_owned(),
                level: "city".to_owned(),
                value: "latitude".to_owned(),
                member: source.clone(),
                parent,
                country: Some("356".to_owned()),
                matches: std::collections::BTreeMap::from([(
                    "bombay".to_owned(),
                    "mumbai".to_owned(),
                )]),
            },
            represents: Vec::new(),
        };
        let sql = column_value(&column(None), &NestedWindows::EMPTY).expect("emits");
        assert!(sql.contains("AND g.`__rfm_g_country` = '356'"), "{sql}");
        assert!(!sql.contains("UNION ALL"), "{sql}");
        assert!(
            sql.contains("g.`__rfm_g_key` = CASE lower(trim(CAST(`city` AS STRING))) WHEN 'bombay' THEN 'mumbai' ELSE lower(trim(CAST(`city` AS STRING))) END"),
            "{sql}"
        );
        // The parent decides when the view holds it.
        let sql =
            column_value(&column(Some(source.clone())), &NestedWindows::EMPTY).expect("emits");
        assert!(!sql.contains("g.`__rfm_g_country`"), "{sql}");
        assert!(sql.contains("g.`__rfm_g_parent_key` = "), "{sql}");
        // With its state, a city also matches the second tier, read once per spelling of the
        // state its rows name by id.
        assert!(
            sql.contains(
                " UNION ALL SELECT 'city' AS `__rfm_g_level`, s.`key` AS `__rfm_g_parent_key`, \
                 c.`key` AS `__rfm_g_key`, c.`area` AS `__rfm_g_area`"
            ),
            "{sql}"
        );
        assert!(
            sql.contains(
                "FROM `rfm_gazetteer` AS c JOIN (SELECT DISTINCT `area`, `key` FROM \
                 `rfm_gazetteer` WHERE `level` = 'state') AS s ON s.`area` = c.`parent_key` \
                 WHERE c.`level` = 'cityInState') AS g WHERE "
            ),
            "{sql}"
        );
    }

    fn geocoded_column(member: &str, delta: &str, value: &str) -> ModelColumn {
        ModelColumn {
            name: delta.to_owned(),
            finishing: false,
            delta_name: delta.to_owned(),
            value_type: if value == "area" {
                ScalarType::String
            } else {
                ScalarType::Real
            },
            definition: ColumnDefinition::Geocode {
                table: rfm_geo::gazetteer::TABLE.to_owned(),
                level: "country".to_owned(),
                value: value.to_owned(),
                member: TypedExpr {
                    value_type: ScalarType::String,
                    nullable: true,
                    node: ExprNode::Source {
                        column: member.to_owned(),
                    },
                },
                parent: None,
                country: None,
                matches: std::collections::BTreeMap::new(),
            },
            represents: Vec::new(),
        }
    }

    /// The names a geocoded column's lookup sees in its own scope: those of `g`, which an
    /// unqualified name in the lookup resolves to before the staged row's.
    fn lookup_scope(sql: &str) -> Vec<String> {
        let projection = sql
            .split("FROM (SELECT ")
            .nth(1)
            .and_then(|s| s.split(") AS g").next())
            .unwrap_or_else(|| {
                panic!("the lookup reads the gazetteer through a projection: {sql}")
            });
        projection
            .split(", ")
            .map(|c| {
                c.rsplit(" AS ")
                    .next()
                    .unwrap_or(c)
                    .trim_matches('`')
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn a_staged_column_named_like_a_gazetteer_column_is_read_from_the_staged_row() {
        // The lookup is correlated with the staged row; were the gazetteer's own `country`
        // visible in it, a workbook's `country` column would be read as the gazetteer's, match
        // nothing and write every coordinate as null.
        let gazetteer: Vec<&str> = rfm_geo::gazetteer::STAGED_SCHEMA
            .split(',')
            .filter_map(|c| c.split_whitespace().next())
            .collect();
        assert!(gazetteer.contains(&"country"));
        for name in &gazetteer {
            let sql = column_value(
                &geocoded_column(name, "lat", "latitude"),
                &NestedWindows::EMPTY,
            )
            .expect("emits");
            let scope = lookup_scope(&sql);
            assert_eq!(scope.len(), gazetteer.len(), "{sql}");
            assert!(
                scope.iter().all(|s| !gazetteer.contains(&s.as_str())),
                "the lookup sees a gazetteer column under its own name: {sql}"
            );
            assert!(
                sql.contains(&format!("= lower(trim(CAST(`{name}` AS STRING)))")),
                "{sql}"
            );
            assert!(sql.contains("MAX(g.`__rfm_g_latitude`)"), "{sql}");
        }
    }

    #[test]
    fn geocoded_columns_are_counted_by_member_with_one_lookup_per_place() {
        let copy = ModelColumn {
            name: "country".to_owned(),
            finishing: false,
            delta_name: "country".to_owned(),
            value_type: ScalarType::String,
            definition: ColumnDefinition::Copy {
                column: "country".to_owned(),
            },
            represents: Vec::new(),
        };
        let table = |columns: Vec<ModelColumn>| PhysicalDesign {
            datasource: "d".to_owned(),
            tables: vec![ModelTable {
                name: "T".to_owned(),
                source_table: "t_extract".to_owned(),
                delta_table: "t_model".to_owned(),
                columns,
                row_filters: Vec::new(),
                semi_joins: Vec::new(),
                lookups: Vec::new(),
            }],
            relationships: Vec::new(),
        };
        let plain = derive_sql(&table(vec![copy.clone()])).expect("emits");
        assert_eq!(plain[0].geocode_sql, None);
        let tables = derive_sql(&table(vec![
            copy,
            geocoded_column("country", "geometry", "area"),
            geocoded_column("country", "lat", "latitude"),
            geocoded_column("country", "lon", "longitude"),
        ]))
        .expect("emits");
        let sql = tables[0].geocode_sql.as_deref().expect("counted");
        assert!(sql.contains("`__rfm_place_1`"), "{sql}");
        assert!(
            !sql.contains("`__rfm_place_2`"),
            "one lookup for one place: {sql}"
        );
        for column in ["geometry", "lat", "lon"] {
            for count in GEOCODE_COUNTS {
                assert!(sql.contains(&format!("AS `{column}:{count}`")), "{sql}");
            }
        }
        assert!(
            sql.contains("COUNT(DISTINCT CASE WHEN `__rfm_areas_1` = 0 THEN `__rfm_place_1` END) AS `lat:unknown`"),
            "{sql}"
        );
        assert!(
            sql.ends_with("FROM `t_extract`\n) AS `__rfm_geocoded`"),
            "{sql}"
        );
        assert_eq!(lookup_scope(sql).len(), 7, "{sql}");
        assert!(
            sql.contains("0 AS `__rfm_geonames_1`"),
            "a country is never GeoNames': {sql}"
        );

        // A city's members placed by a GeoNames city are counted by the area id the one place
        // they resolve to has.
        let mut city = geocoded_column("city", "lat", "latitude");
        if let ColumnDefinition::Geocode { level, .. } = &mut city.definition {
            "city".clone_into(level);
        }
        let tables = derive_sql(&table(vec![city])).expect("emits");
        let sql = tables[0].geocode_sql.as_deref().expect("counted");
        assert!(
            sql.contains("AND g.`__rfm_g_area` RLIKE '^[0-9]+$'), 0) AS `__rfm_geonames_1`"),
            "{sql}"
        );
        assert!(
            sql.contains(
                "COUNT(DISTINCT CASE WHEN `__rfm_areas_1` = 1 AND `__rfm_geonames_1` = 1 THEN `__rfm_place_1` END) AS `lat:geonames`"
            ),
            "{sql}"
        );
    }

    #[test]
    fn literals_are_escaped_and_checked() {
        let e = Emitter {
            column: "c",
            nested: &NestedWindows::EMPTY,
            in_window: false,
        };
        let text = Literal::String {
            value: "it's \\".to_owned(),
        };
        assert_eq!(
            e.literal(&text, ScalarType::String),
            Ok("'it\\'s \\\\'".to_owned())
        );
        assert_eq!(
            e.literal(&Literal::Null, ScalarType::Date),
            Ok("CAST(NULL AS DATE)".to_owned())
        );
        let bad = Literal::Date {
            value: "2021-01-0'".to_owned(),
        };
        assert!(e.literal(&bad, ScalarType::Date).is_err());
        let stamp = Literal::DateTime {
            value: "2021-01-02T03:04:05".to_owned(),
        };
        assert_eq!(
            e.literal(&stamp, ScalarType::DateTime),
            Ok("TIMESTAMP'2021-01-02 03:04:05'".to_owned())
        );
    }

    #[test]
    fn numbers_and_dates_are_exact_or_refused() {
        let e = Emitter {
            column: "c",
            nested: &NestedWindows::EMPTY,
            in_window: false,
        };
        let real = |v: &str| {
            e.literal(
                &Literal::Real {
                    value: v.to_owned(),
                },
                ScalarType::Real,
            )
        };
        assert_eq!(real("1.50"), Ok("CAST(1.5 AS DOUBLE)".to_owned()));
        assert_eq!(real("-1e-7"), Ok("CAST(-1e-7 AS DOUBLE)".to_owned()));
        for bad in ["NaN", "inf", "1e999", "1,5", "1.5D", "1) OR (1"] {
            assert!(real(bad).is_err(), "{bad}");
        }
        assert_eq!(
            e.literal(&Literal::Integer { value: i64::MIN }, ScalarType::Integer),
            Ok("(-9223372036854775807L - 1L)".to_owned())
        );
        for bad in ["2021-02-30", "2021-1-01", "0000-01-01"] {
            let d = Literal::Date {
                value: bad.to_owned(),
            };
            assert!(e.literal(&d, ScalarType::Date).is_err(), "{bad}");
        }
        for bad in [
            "2021-01-01T10:00",
            "2021-01-01T25:00:00",
            "2021-01-01T1:00:00'",
        ] {
            let d = Literal::DateTime {
                value: bad.to_owned(),
            };
            assert!(e.literal(&d, ScalarType::DateTime).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_whole_cast_to_the_target_is_kept_as_is() {
        assert!(is_cast_to("CAST(`a` AS DATE)", "DATE"));
        assert!(is_cast_to("CAST(concat('\\')', `b)`) AS DATE)", "DATE"));
        assert!(!is_cast_to("CAST(`a` AS DATE)", "TIMESTAMP"));
        assert!(!is_cast_to("CAST(`a` AS DATE) + CAST(`b` AS DATE)", "DATE"));
    }
    #[test]
    fn a_date_the_model_cannot_hold_is_written_as_null_and_counted() {
        assert_eq!(
            held_date("`d`", ScalarType::Date),
            "CASE WHEN `d` BETWEEN DATE'1899-12-30' AND DATE'9999-12-31' THEN `d` END"
        );
        assert_eq!(
            held_date("`t`", ScalarType::DateTime),
            "CASE WHEN CAST(`t` AS DATE) BETWEEN DATE'1899-12-30' AND DATE'9999-12-31' \
             THEN `t` END"
        );
        let column = |name: &str, value_type| ModelColumn {
            name: name.to_owned(),
            finishing: false,
            delta_name: name.to_owned(),
            value_type,
            definition: ColumnDefinition::Copy {
                column: name.to_owned(),
            },
            represents: Vec::new(),
        };
        let (d, t) = (
            column("d", ScalarType::Date),
            column("t", ScalarType::DateTime),
        );
        let dates = [(&d, "`d`".to_owned()), (&t, "`t`".to_owned())];
        assert_eq!(
            unheld(&dates, "FROM `x`\nWHERE `n` > 0"),
            "SELECT\n    COUNT_IF(NOT (`d` BETWEEN DATE'1899-12-30' AND DATE'9999-12-31')) AS `d`,\n    \
             COUNT_IF(NOT (CAST(`t` AS DATE) BETWEEN DATE'1899-12-30' AND DATE'9999-12-31')) AS `t`\n\
             FROM (\n    SELECT\n        `d` AS `d`,\n        `t` AS `t`\n    FROM `x`\n    WHERE `n` > 0\n\
             ) AS `__rfm_unheld`"
        );
    }

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(ident("a`b"), "`a``b`");
    }
}
