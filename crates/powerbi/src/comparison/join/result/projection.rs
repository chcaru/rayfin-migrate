use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::gates::{Cell, G1Class, ReportVisualReason as Reason};

use crate::{
    comparison::{
        Column, ColumnRole, NativeRow, NativeTable, NativeType, Projection, RowRole,
        capture::MAX_ROWS, decimal4_units, projection_id,
    },
    produce::ColumnBinding,
};

/// One result column with its independently decoded native type, even in an empty result.
pub struct ResultColumn {
    /// Exact result alias, as emitted.
    pub name: String,
    /// Declared native type (`Decimal4` accepts only losslessly rescalable decimals).
    pub ty: NativeType,
}

/// One typed cell; `Blank` is explicit and still requires a readable column type.
pub enum Atom {
    /// Typed BLANK.
    Blank,
    /// Boolean.
    Boolean(bool),
    /// Text, including the empty string.
    Text(String),
    /// Exact signed integer.
    Integer(i64),
    /// Fixed-point number with signed coefficient and decimal scale.
    Decimal {
        /// Signed unscaled value.
        coefficient: i128,
        /// Number of decimal places.
        scale: u8,
    },
    /// Binary64; nonfinite values are held.
    Real(f64),
    /// Calendar date (`YYYY-MM-DD`).
    Date(String),
    /// Wall-clock `YYYY-MM-DDTHH:MM:SS` with zero or three fractional digits and no zone.
    DateTime(String),
}

/// Row semantics established by the emitting query, never from cell values or position.
pub enum Band {
    /// A detail row.
    Detail,
    /// A subtotal and its retained grouping aliases.
    Subtotal(BTreeSet<String>),
    /// A grand total.
    GrandTotal,
    /// The transport cannot certify this row's role.
    Uncertified,
}

/// One result row in wire column order.
pub struct ResultRow {
    /// Independently established role.
    pub band: Band,
    /// Exactly one atom per column, including named technical columns.
    pub cells: Vec<Atom>,
}

/// A full decoded result. Truncation or engine errors must not be conveyed as rows.
pub struct TypedResult {
    /// Exact named native schema, required even for zero rows.
    pub columns: Vec<ResultColumn>,
    /// Rows, in order returned.
    pub rows: Vec<ResultRow>,
}

/// A validated, bound native projection.
pub struct ProjectedTable(pub(super) NativeTable);

impl ProjectedTable {
    /// Decoded native columns, with semantic projection identities.
    pub fn columns(&self) -> &[Column] {
        &self.0.columns
    }
    /// Decoded native rows, in result order.
    pub fn rows(&self) -> &[NativeRow] {
        &self.0.rows
    }
}

pub(super) const SCHEMA: Reason = Reason::Mismatch(G1Class::ColumnMapping);

pub(super) fn semantic(binding: &ColumnBinding) -> Result<Option<(String, ColumnRole)>, Reason> {
    let (projection, role) = match (binding.role, binding.aggregate) {
        ("group", None) => (Projection::Group, ColumnRole::Key),
        ("measure", None) => (Projection::Measure, ColumnRole::Measure),
        (
            "aggregate",
            Some(fun @ ("SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNTA" | "DISTINCTCOUNT")),
        ) => (Projection::Aggregate(fun), ColumnRole::Measure),
        ("sort", None) => return Ok(None),
        _ => return Err(Reason::UnknownShape),
    };
    Ok(Some((
        projection_id(&binding.table, &binding.field, projection),
        role,
    )))
}

fn native(atom: Atom, ty: NativeType) -> Option<Cell> {
    Some(match (atom, ty) {
        (Atom::Blank, _) if ty != NativeType::Unread => Cell::Null,
        (Atom::Boolean(value), NativeType::Bool) => Cell::Boolean(value),
        (Atom::Integer(value), NativeType::I64) => Cell::Integer(value),
        (Atom::Decimal { coefficient, scale }, NativeType::Decimal4) => {
            Cell::Integer(decimal4_units(coefficient, scale)?)
        }
        (Atom::Real(value), NativeType::F64) if value.is_finite() => Cell::Real(value),
        (Atom::Text(value), NativeType::Text) => Cell::Text(value),
        (Atom::Date(date), NativeType::Date) => Cell::Date { date },
        (Atom::DateTime(date_time), NativeType::DateTime)
            if crate::comparison::capture::wall_clock(&date_time).is_some() =>
        {
            Cell::DateTime { date_time }
        }
        _ => return None,
    })
}

/// Bind exactly the emitted result aliases, omitting only named technical sort columns.
///
/// Use this to validate a typed transport's column projection independently of any verdict.
///
/// # Errors
/// Wrong column mapping, unreadable native cells, uncertified bands or an incomplete shape.
/// Repeated semantic projections hold as ambiguous; over 20,000 rows hold as undecided.
pub fn project_result(
    binding: &[ColumnBinding],
    answer: TypedResult,
) -> Result<ProjectedTable, Reason> {
    map_columns(binding, &answer.columns)?.project(&answer.columns, answer.rows, true)
}

pub(super) struct ProjectionMap<'a> {
    pub(super) columns: Vec<Column>,
    kept: Vec<bool>,
    aliases: BTreeMap<&'a str, String>,
}

pub(super) fn map_columns<'a>(
    binding: &[ColumnBinding],
    answer: &'a [ResultColumn],
) -> Result<ProjectionMap<'a>, Reason> {
    let names: BTreeMap<_, _> = binding
        .iter()
        .map(|b| (b.result_column.as_str(), b))
        .collect();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut aliases = BTreeMap::new();
    let mut columns = vec![];
    let mut kept = vec![];
    if names.len() != binding.len() {
        return Err(Reason::AmbiguousResult);
    }
    if binding.len() != answer.len()
        || answer
            .iter()
            .any(|c| !names.contains_key(c.name.as_str()) || !seen.insert(c.name.as_str()))
    {
        return Err(SCHEMA);
    }
    let projections = answer
        .iter()
        .map(|column| semantic(names.get(column.name.as_str()).ok_or(SCHEMA)?))
        .collect::<Result<Vec<_>, _>>()?;
    for (column, project) in answer.iter().zip(projections) {
        kept.push(project.is_some());
        if let Some((id, role)) = project {
            if !ids.insert(id.clone()) {
                return Err(Reason::AmbiguousResult);
            }
            if role == ColumnRole::Key {
                aliases.insert(column.name.as_str(), id.clone());
            }
            columns.push(Column {
                id,
                role,
                ty: column.ty,
            });
        }
    }
    Ok(ProjectionMap {
        columns,
        kept,
        aliases,
    })
}

impl ProjectionMap<'_> {
    pub(super) fn project(
        self,
        native_columns: &[ResultColumn],
        rows: Vec<ResultRow>,
        allow_totals: bool,
    ) -> Result<ProjectedTable, Reason> {
        let Self {
            columns,
            kept,
            aliases,
        } = self;
        if columns.iter().any(|column| column.ty == NativeType::Unread) {
            return Err(Reason::UnsupportedType);
        }
        if !allow_totals && rows.iter().any(|row| !matches!(row.band, Band::Detail)) {
            return Err(Reason::UnknownShape);
        }
        if rows.len() > MAX_ROWS {
            return Err(Reason::CompletenessUndecided);
        }
        let rows = rows
            .into_iter()
            .map(|row| {
                if row.cells.len() != native_columns.len() {
                    return Err(Reason::UnknownShape);
                }
                let (role, level) = match row.band {
                    Band::Detail => (RowRole::Detail, BTreeSet::new()),
                    Band::GrandTotal => (RowRole::GrandTotal, BTreeSet::new()),
                    Band::Uncertified => return Err(Reason::UnknownShape),
                    Band::Subtotal(retained) => {
                        let keys = retained
                            .iter()
                            .map(|alias| aliases.get(alias.as_str()).cloned())
                            .collect::<Option<_>>()
                            .ok_or(Reason::UnknownShape)?;
                        (RowRole::Subtotal, keys)
                    }
                };
                let cells = row
                    .cells
                    .into_iter()
                    .zip(native_columns)
                    .zip(&kept)
                    .filter(|(_, read)| **read)
                    .map(|((atom, column), _)| {
                        native(atom, column.ty).ok_or(Reason::UnsupportedType)
                    })
                    .collect::<Result<_, _>>()?;
                Ok(NativeRow { role, level, cells })
            })
            .collect::<Result<_, _>>()?;
        NativeTable::new(columns, rows)
            .map(ProjectedTable)
            .map_err(|why| {
                // This boundary constructs the table; its malformed shape cannot blame the app.
                if why == Reason::Mismatch(G1Class::InvalidCandidate) {
                    Reason::UnknownShape
                } else {
                    why
                }
            })
    }
}
