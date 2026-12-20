//! Diagnostic codes of the planner: the single table of `PLN` codes and their meaning.
//!
//! A code, once published, keeps its meaning. Each blocker also carries a short construct label
//! (see [`rfm_ir::plan::Blocker::construct`]) so that a corpus run can be tallied by construct.
//! Numbering: `00xx` data sources and staging, `01xx` dimensions and grain, `02xx` calculations
//! and expressions, `03xx` filters, `04xx` table calculations, `05xx` the worksheet as a whole.

use rfm_ir::DiagnosticCode;

/// One entry of the code table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeInfo {
    /// The code.
    pub code: DiagnosticCode,
    /// What it means.
    pub meaning: &'static str,
}

/// The data source has no staged table to read from (no extract, or the extract's table was
/// not found among the staged tables).
pub const UNSTAGED_SOURCE: DiagnosticCode = DiagnosticCode::from_static("PLN0001");
/// A field has no staged column (no metadata record, or the column was not staged).
pub const UNSTAGED_COLUMN: DiagnosticCode = DiagnosticCode::from_static("PLN0002");
/// The worksheet reads columns of several physical tables; relationships are not planned yet.
pub const MULTIPLE_TABLES: DiagnosticCode = DiagnosticCode::from_static("PLN0003");
/// The worksheet uses several data sources (blending).
pub const MULTIPLE_DATASOURCES: DiagnosticCode = DiagnosticCode::from_static("PLN0004");
/// The worksheet uses no data source.
pub const NO_DATASOURCE: DiagnosticCode = DiagnosticCode::from_static("PLN0005");
/// A staged column has a type the planner does not map.
pub const UNSUPPORTED_COLUMN_TYPE: DiagnosticCode = DiagnosticCode::from_static("PLN0006");

/// A parameter is used (on a shelf, in a calculation or by a filter).
pub const PARAMETER: DiagnosticCode = DiagnosticCode::from_static("PLN0101");
/// `Measure Names` or `Measure Values` is used.
pub const MEASURE_NAMES_VALUES: DiagnosticCode = DiagnosticCode::from_static("PLN0102");
/// A group, bin, set, combined field or other generated grouping is used.
pub const GROUPING_FIELD: DiagnosticCode = DiagnosticCode::from_static("PLN0103");
/// A date part that depends on the start of the week (week, weekday) is used.
pub const WEEK_DATE_PART: DiagnosticCode = DiagnosticCode::from_static("PLN0104");
/// The panes of the worksheet have different grains.
pub const PANE_GRAINS: DiagnosticCode = DiagnosticCode::from_static("PLN0105");
/// The worksheet's grain is incomplete (an unresolved shelf or encoding reference).
pub const INCOMPLETE_GRAIN: DiagnosticCode = DiagnosticCode::from_static("PLN0106");
/// A generated field (latitude, longitude, geometry, forecast indicator, row count) is used.
pub const GENERATED_FIELD: DiagnosticCode = DiagnosticCode::from_static("PLN0107");
/// A column instance's derivation is not planned (unknown, set membership, or a date part on a
/// non-date).
pub const DERIVATION: DiagnosticCode = DiagnosticCode::from_static("PLN0108");
/// A dimension is an aggregate or a non-FIXED level-of-detail value.
pub const AGGREGATE_DIMENSION: DiagnosticCode = DiagnosticCode::from_static("PLN0109");
/// A reference does not resolve to a field.
pub const UNRESOLVED_FIELD: DiagnosticCode = DiagnosticCode::from_static("PLN0110");
/// A field shows its full range (missing values): Tableau adds rows the data does not have.
pub const DENSIFICATION: DiagnosticCode = DiagnosticCode::from_static("PLN0111");
/// The view shows grand totals or subtotals that the planner leaves out (`totals:<reason>`).
/// It never blocks the worksheet: the summary data lists the marks only, and each total the
/// planner can draw has a query of its own.
pub const TOTALS: DiagnosticCode = DiagnosticCode::from_static("PLN0112");
/// A parameter's domain or value is read from a field when the workbook opens, or its list has
/// no members: the plan writes what the saved document holds instead; or the saved value is
/// outside its domain (`rfm_ir::plan::Unread`).
pub const UNREAD_PARAMETER: DiagnosticCode = DiagnosticCode::from_static("PLN0113");

/// A calculation is unresolved or invalid.
pub const UNRESOLVED_CALC: DiagnosticCode = DiagnosticCode::from_static("PLN0201");
/// A function has no verified mapping (for the engine that would run it).
pub const UNSUPPORTED_FUNCTION: DiagnosticCode = DiagnosticCode::from_static("PLN0202");
/// An operator or operand combination has no verified mapping.
pub const UNSUPPORTED_OPERATOR: DiagnosticCode = DiagnosticCode::from_static("PLN0203");
/// An aggregation has no verified mapping in this position.
pub const UNSUPPORTED_AGGREGATE: DiagnosticCode = DiagnosticCode::from_static("PLN0204");
/// A literal has no locale-independent reading.
pub const UNSUPPORTED_LITERAL: DiagnosticCode = DiagnosticCode::from_static("PLN0205");
/// Operand types do not agree, or a type cannot be inferred.
pub const TYPE_MISMATCH: DiagnosticCode = DiagnosticCode::from_static("PLN0206");
/// The result depends on the clock or the viewer.
pub const VOLATILE: DiagnosticCode = DiagnosticCode::from_static("PLN0207");
/// A level-of-detail expression sits inside a larger expression where its combined-grain
/// semantics are not planned (an INCLUDE or EXCLUDE inside a row-level expression, or any
/// level-of-detail expression inside an aggregate's argument expression).
pub const LOD_IN_EXPRESSION: DiagnosticCode = DiagnosticCode::from_static("PLN0208");
/// Level-of-detail expressions are nested.
pub const NESTED_LOD: DiagnosticCode = DiagnosticCode::from_static("PLN0209");
/// A level-of-detail expression's dimension is not a plain field reference.
pub const LOD_DIMENSION_EXPRESSION: DiagnosticCode = DiagnosticCode::from_static("PLN0210");
/// A FIXED expression would have to be computed in the query (a stage 1 or 2 filter or a
/// parameter can change it).
pub const DYNAMIC_FIXED: DiagnosticCode = DiagnosticCode::from_static("PLN0211");
/// An EXCLUDE expression excludes a field that the view uses only through a derivation (a date
/// part or truncation), or an INCLUDE expression includes such a field.
pub const LOD_DERIVED_DIMENSION: DiagnosticCode = DiagnosticCode::from_static("PLN0212");
/// A calculation uses a table-calculation function, or is a table calculation.
pub const TABLE_CALC_FIELD: DiagnosticCode = DiagnosticCode::from_static("PLN0213");
/// `IN` against a set or combined field.
pub const IN_SET: DiagnosticCode = DiagnosticCode::from_static("PLN0214");
/// A function the tool does not reproduce by design (identity, pass-through, scripts, spatial).
pub const RESIDUAL_FUNCTION: DiagnosticCode = DiagnosticCode::from_static("PLN0250");

/// A data source filter (stage 1).
pub const DATASOURCE_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0301");
/// A context filter (stage 2).
pub const CONTEXT_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0302");
/// A top-N or bottom-N filter.
pub const TOP_N_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0303");
/// A condition filter.
pub const CONDITION_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0304");
/// A measure filter (stage 6).
pub const MEASURE_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0305");
/// A table-calculation filter (stage 8).
pub const TABLE_CALC_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0306");
/// A quantitative range, member range or relative-date filter.
pub const RANGE_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0307");
/// A filter member cannot be read as a value of the column's type.
pub const FILTER_MEMBER: DiagnosticCode = DiagnosticCode::from_static("PLN0308");
/// A filter set by an action, or a selection tree the resolver does not interpret.
pub const OTHER_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0309");
/// A filter's stage could not be decided.
pub const UNDECIDED_FILTER: DiagnosticCode = DiagnosticCode::from_static("PLN0310");

/// A quick table calculation of a type or addressing that is not planned.
pub const QUICK_TABLE_CALC: DiagnosticCode = DiagnosticCode::from_static("PLN0401");
/// A table calculation whose addressing is changed by a sort.
pub const TABLE_CALC_SORT: DiagnosticCode = DiagnosticCode::from_static("PLN0402");

/// The worksheet shows a forecast.
pub const FORECAST: DiagnosticCode = DiagnosticCode::from_static("PLN0501");
/// The worksheet has neither dimensions nor measures to query.
pub const NOTHING_TO_QUERY: DiagnosticCode = DiagnosticCode::from_static("PLN0502");
/// A measure, level-of-detail value or query helper would share its name with another column
/// of the query, or with a name the emitters reserve.
pub const NAME_COLLISION: DiagnosticCode = DiagnosticCode::from_static("PLN0503");
/// A field instance on the view would be neither a column of the result nor named by a blocker.
pub const LOST_FIELD: DiagnosticCode = DiagnosticCode::from_static("PLN0504");
/// A query groups by more members than the capacity answers within budget (a warning), or than it
/// answers at all (a blocker).
pub const GROUPING_MEMBERS: DiagnosticCode = DiagnosticCode::from_static("PLN0505");
/// Aggregation is switched off for the worksheet: it shows one mark per row of the data.
pub const DISAGGREGATED_VIEW: DiagnosticCode = DiagnosticCode::from_static("PLN0506");
/// A header sorted by a field gets no value per member of its own: the app orders it by the
/// query's rows where their values do not give the order.
pub const ORDER_VALUE: DiagnosticCode = DiagnosticCode::from_static("PLN0507");
/// A worksheet was planned; informational, one per planned worksheet.
pub const PLANNED: DiagnosticCode = DiagnosticCode::from_static("PLN0901");
/// A worksheet was not planned; one warning per worksheet, summarizing its blockers.
pub const BLOCKED: DiagnosticCode = DiagnosticCode::from_static("PLN0902");

/// Every code, sorted.
pub const CODES: &[CodeInfo] = &[
    info(UNSTAGED_SOURCE, "the data source has no staged table"),
    info(UNSTAGED_COLUMN, "a field has no staged column"),
    info(
        MULTIPLE_TABLES,
        "the worksheet reads several physical tables",
    ),
    info(
        MULTIPLE_DATASOURCES,
        "the worksheet uses several data sources",
    ),
    info(NO_DATASOURCE, "the worksheet uses no data source"),
    info(
        UNSUPPORTED_COLUMN_TYPE,
        "a staged column's type is not mapped",
    ),
    info(PARAMETER, "a parameter is used"),
    info(
        MEASURE_NAMES_VALUES,
        "Measure Names or Measure Values is used",
    ),
    info(
        GROUPING_FIELD,
        "a group, bin, set or combined field is used",
    ),
    info(WEEK_DATE_PART, "a week or weekday date part is used"),
    info(PANE_GRAINS, "the panes have different grains"),
    info(INCOMPLETE_GRAIN, "the grain is incomplete"),
    info(GENERATED_FIELD, "a generated field is used"),
    info(DERIVATION, "a column instance's derivation is not planned"),
    info(
        AGGREGATE_DIMENSION,
        "a dimension is an aggregate or a non-FIXED LOD value",
    ),
    info(UNRESOLVED_FIELD, "a reference does not resolve"),
    info(DENSIFICATION, "a field shows its full range"),
    info(TOTALS, "the view shows totals"),
    info(
        UNREAD_PARAMETER,
        "a parameter's domain or value is not in the saved document, or the value is outside the domain",
    ),
    info(UNRESOLVED_CALC, "a calculation is unresolved or invalid"),
    info(UNSUPPORTED_FUNCTION, "a function has no verified mapping"),
    info(UNSUPPORTED_OPERATOR, "an operator has no verified mapping"),
    info(
        UNSUPPORTED_AGGREGATE,
        "an aggregation has no verified mapping here",
    ),
    info(
        UNSUPPORTED_LITERAL,
        "a literal has no locale-independent reading",
    ),
    info(TYPE_MISMATCH, "operand types do not agree"),
    info(VOLATILE, "the result depends on the clock or the viewer"),
    info(
        LOD_IN_EXPRESSION,
        "an LOD expression sits inside a larger expression",
    ),
    info(NESTED_LOD, "LOD expressions are nested"),
    info(
        LOD_DIMENSION_EXPRESSION,
        "an LOD dimension is not a field reference",
    ),
    info(
        DYNAMIC_FIXED,
        "a FIXED expression must be computed in the query",
    ),
    info(
        LOD_DERIVED_DIMENSION,
        "an LOD names a field the view uses only derived",
    ),
    info(
        TABLE_CALC_FIELD,
        "a calculation is or uses a table calculation",
    ),
    info(IN_SET, "IN against a set or combined field"),
    info(
        RESIDUAL_FUNCTION,
        "a function the tool does not reproduce by design",
    ),
    info(DATASOURCE_FILTER, "a data source filter"),
    info(CONTEXT_FILTER, "a context filter"),
    info(TOP_N_FILTER, "a top-N filter"),
    info(CONDITION_FILTER, "a condition filter"),
    info(MEASURE_FILTER, "a measure filter"),
    info(TABLE_CALC_FILTER, "a table-calculation filter"),
    info(
        RANGE_FILTER,
        "a range, member range or relative-date filter",
    ),
    info(FILTER_MEMBER, "a filter member cannot be read"),
    info(OTHER_FILTER, "an action filter or uninterpreted selection"),
    info(UNDECIDED_FILTER, "a filter's stage is undecided"),
    info(QUICK_TABLE_CALC, "a quick table calculation is not planned"),
    info(
        TABLE_CALC_SORT,
        "a sort changes a table calculation's addressing",
    ),
    info(FORECAST, "the worksheet shows a forecast"),
    info(NOTHING_TO_QUERY, "the worksheet has nothing to query"),
    info(NAME_COLLISION, "two query columns would share a name"),
    info(LOST_FIELD, "a field on the view has no result column"),
    info(
        GROUPING_MEMBERS,
        "a query groups by more members than the capacity answers within budget",
    ),
    info(
        DISAGGREGATED_VIEW,
        "aggregation is switched off for the worksheet",
    ),
    info(
        ORDER_VALUE,
        "a header sorted by a field gets no value per member of its own",
    ),
    info(PLANNED, "a worksheet was planned"),
    info(BLOCKED, "a worksheet was not planned"),
];

const fn info(code: DiagnosticCode, meaning: &'static str) -> CodeInfo {
    CodeInfo { code, meaning }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_sorted_unique_and_prefixed() {
        for pair in CODES.windows(2) {
            if let [a, b] = pair {
                assert!(a.code < b.code, "{} before {}", a.code, b.code);
            }
        }
        for info in CODES {
            assert_eq!(info.code.prefix(), "PLN");
        }
    }
}
