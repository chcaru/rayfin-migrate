//! The comparison plan: the mapping resolved against both tables, with every problem listed.

use std::collections::BTreeMap;

use rfm_ir::gates::{
    BooleanEncoding, CandidateTable, ColumnMapping, ColumnReport, ColumnRole, ColumnRule,
    IgnoredCandidate, IgnoredColumn, Issue, IssueKind, Side, SideCounts, Tolerance, ValueType,
};
use rfm_ir::oracle::Column;

use super::G1Options;
use super::normalize::ColumnRead;

/// One compared column.
#[derive(Debug, Clone)]
pub(super) struct Spec {
    /// Index of the oracle column (and of its [`ColumnReport`]).
    pub oracle_index: usize,
    pub candidate_index: usize,
    /// The oracle column's identifier.
    pub id: String,
    /// How oracle cells are read.
    pub oracle_read: ColumnRead,
    /// How candidate cells are read.
    pub candidate_read: ColumnRead,
    /// The tolerance, for real columns.
    pub tolerance: Option<Tolerance>,
}

/// The resolved mapping.
#[derive(Debug, Clone, Default)]
pub(super) struct Plan {
    pub columns: Vec<ColumnReport>,
    pub ignored: Vec<IgnoredColumn>,
    pub issues: Vec<Issue>,
    /// The compared columns, in oracle order.
    pub specs: Vec<Spec>,
}

/// The identifier of an oracle column: its field identifier, or its name.
pub(super) fn oracle_id(column: &Column) -> &str {
    column.field_id.as_deref().unwrap_or(&column.field_name)
}

/// The derivation of an oracle column's field identifier (`md` in `[ds].[md:Date:ok]`).
fn derivation(column: &Column) -> Option<&str> {
    let field = column.field_id.as_deref()?.rsplit("].[").next()?;
    let field = field.strip_prefix('[').unwrap_or(field);
    let (derivation, _) = field.split_once(':')?;
    Some(derivation)
}

/// Whether a mapping's identifier names this oracle column but for its discrete key code: the
/// last part of a column instance's identifier, `nk` (nominal) or `ok` (ordinal). The workbook
/// declares it per column instance and an author can change it; Tableau's data reports it from
/// the type alone (`nk` for a boolean, a string or a spatial value, `ok` for any other discrete
/// value), so a plan that takes it from the workbook can name the same column with the other
/// code. Only that pair, and only where the capture's code is the one its type gives: `qk`
/// (continuous) against a discrete code is another column instance.
fn same_but_key_code(id: &str, column: &Column) -> bool {
    fn split(id: &str) -> Option<(&str, &str)> {
        let stem = id.strip_suffix(']')?;
        let (stem, code) = stem.rsplit_once(':')?;
        matches!(code, "nk" | "ok").then_some((stem, code))
    }
    let Some(oracle_id) = column.field_id.as_deref() else {
        return false;
    };
    let (Some((stem, code)), Some((oracle_stem, oracle_code))) = (split(id), split(oracle_id))
    else {
        return false;
    };
    let typed = if matches!(column.data_type.as_str(), "bool" | "string" | "spatial") {
        "nk"
    } else {
        "ok"
    };
    stem == oracle_stem && code != oracle_code && oracle_code == typed
}

pub(super) fn build(
    oracle: &[Column],
    candidate: &CandidateTable,
    mapping: &ColumnMapping,
    options: &G1Options,
) -> Plan {
    let mut plan = Plan {
        columns: oracle.iter().map(column_report).collect(),
        ..Plan::default()
    };
    check_candidate(candidate, options, &mut plan.issues);
    let default_tolerance = mapping.default_tolerance();
    if !default_tolerance.is_valid() {
        plan.issues.push(issue(
            IssueKind::InvalidTolerance,
            None,
            format!(
                "the mapping's tolerances must be finite, absolute >= 0 and 0 <= relative < 1 (absolute {}, relative {})",
                default_tolerance.absolute, default_tolerance.relative
            ),
        ));
    }

    let mut rule_of: Vec<Option<usize>> = vec![None; oracle.len()];
    let mut candidate_use: BTreeMap<usize, String> = BTreeMap::new();
    let mut absent: Vec<IgnoredCandidate> = Vec::new();
    for (rule_index, rule) in mapping.columns.iter().enumerate() {
        if let Some(reason) = &rule.when_absent
            && named(oracle, &rule.oracle).is_empty()
        {
            if let Some(name) = &rule.candidate {
                absent.push(IgnoredCandidate {
                    column: name.clone(),
                    reason: format!(
                        "Tableau's summary data has no column `{}`: {reason}",
                        rule.oracle
                    ),
                });
            }
            continue;
        }
        let Some(oracle_index) = resolve_oracle(oracle, rule, &mut plan.issues) else {
            continue;
        };
        if rule_of[oracle_index].is_some() {
            plan.issues.push(issue(
                IssueKind::DuplicateRule,
                Some(&rule.oracle),
                "more than one rule names this oracle column".to_owned(),
            ));
            continue;
        }
        rule_of[oracle_index] = Some(rule_index);
        match (&rule.candidate, &rule.ignore) {
            (Some(_), Some(_)) | (None, None) => plan.issues.push(issue(
                IssueKind::InvalidRule,
                Some(&rule.oracle),
                "a rule sets exactly one of `candidate` and `ignore`".to_owned(),
            )),
            (None, Some(reason)) => {
                plan.columns[oracle_index].ignored = Some(reason.clone());
            }
            (Some(name), None) => {
                plan.columns[oracle_index].candidate = Some(name.clone());
                let Some(candidate_index) = candidate.column_index(name) else {
                    plan.issues.push(issue(
                        IssueKind::UnknownCandidateColumn,
                        Some(name),
                        format!(
                            "the rule for oracle column `{}` names a candidate column that does not exist",
                            rule.oracle
                        ),
                    ));
                    continue;
                };
                if let Some(previous) = candidate_use.insert(candidate_index, rule.oracle.clone()) {
                    plan.issues.push(issue(
                        IssueKind::DuplicateRule,
                        Some(name),
                        format!(
                            "oracle columns `{previous}` and `{}` both map to this candidate column",
                            rule.oracle
                        ),
                    ));
                    continue;
                }
                let report = &mut plan.columns[oracle_index];
                report.candidate_type = candidate.columns[candidate_index].value_type;
                if let Some(spec) = spec(
                    &oracle[oracle_index],
                    oracle_index,
                    candidate_index,
                    candidate,
                    rule,
                    default_tolerance,
                    report,
                    &mut plan.issues,
                ) {
                    plan.specs.push(spec);
                }
            }
        }
        check_ignored_options(rule, &mut plan.issues);
    }
    for (index, column) in oracle.iter().enumerate() {
        if rule_of[index].is_none() {
            plan.issues.push(issue(
                IssueKind::UnmappedOracleColumn,
                Some(oracle_id(column)),
                "the oracle column has no rule; map it or ignore it with a reason".to_owned(),
            ));
        }
    }
    let mut ignored_candidates: BTreeMap<usize, &str> = BTreeMap::new();
    for ignored in mapping.ignore_candidate.iter().chain(&absent) {
        match candidate.column_index(&ignored.column) {
            None => plan.issues.push(issue(
                IssueKind::UnknownCandidateColumn,
                Some(&ignored.column),
                "`ignoreCandidate` names a candidate column that does not exist".to_owned(),
            )),
            Some(index) if candidate_use.contains_key(&index) => plan.issues.push(issue(
                IssueKind::DuplicateRule,
                Some(&ignored.column),
                "the candidate column is both mapped and ignored".to_owned(),
            )),
            Some(index) => {
                if ignored_candidates.insert(index, &ignored.reason).is_some() {
                    plan.issues.push(issue(
                        IssueKind::DuplicateRule,
                        Some(&ignored.column),
                        "the candidate column is ignored twice".to_owned(),
                    ));
                }
            }
        }
    }
    for (index, column) in candidate.columns.iter().enumerate() {
        if !candidate_use.contains_key(&index) && !ignored_candidates.contains_key(&index) {
            plan.issues.push(issue(
                IssueKind::UnmappedCandidateColumn,
                Some(&column.name),
                "the candidate column is neither mapped nor ignored".to_owned(),
            ));
        }
    }

    for report in &plan.columns {
        if let Some(reason) = &report.ignored {
            plan.ignored.push(IgnoredColumn {
                side: Side::Oracle,
                column: report.oracle.clone(),
                reason: reason.clone(),
            });
        }
    }
    for (index, reason) in ignored_candidates {
        plan.ignored.push(IgnoredColumn {
            side: Side::Candidate,
            column: candidate.columns[index].name.clone(),
            reason: reason.to_owned(),
        });
    }
    plan.specs.sort_by_key(|spec| spec.oracle_index);
    plan
}

fn column_report(column: &Column) -> ColumnReport {
    ColumnReport {
        oracle: oracle_id(column).to_owned(),
        oracle_name: column.field_name.clone(),
        oracle_type: column.data_type.clone(),
        candidate: None,
        candidate_type: None,
        compare_as: None,
        forced: false,
        role: None,
        tolerance: None,
        blank_as_zero: false,
        boolean_encoding: None,
        ignored: None,
        nonconforming: SideCounts::default(),
        blanks_as_zero: SideCounts::default(),
        spread: None,
    }
}

fn issue(kind: IssueKind, column: Option<&str>, message: String) -> Issue {
    Issue {
        kind,
        column: column.map(str::to_owned),
        message,
    }
}

fn check_candidate(candidate: &CandidateTable, options: &G1Options, issues: &mut Vec<Issue>) {
    let mut seen = BTreeMap::new();
    for column in &candidate.columns {
        if seen.insert(column.name.as_str(), ()).is_some() {
            issues.push(issue(
                IssueKind::DuplicateCandidateColumn,
                Some(&column.name),
                "two candidate columns have this name".to_owned(),
            ));
        }
    }
    let width = candidate.columns.len();
    let ragged: Vec<usize> = candidate
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.len() != width)
        .map(|(index, _)| index)
        .collect();
    if let Some(first) = ragged.first() {
        issues.push(issue(
            IssueKind::RaggedRow,
            None,
            format!(
                "{} candidate row(s) do not have {width} cell(s); the first is row {first}",
                ragged.len()
            ),
        ));
    }
    if candidate.rows.len() > options.max_candidate_rows {
        issues.push(issue(
            IssueKind::TooManyRows,
            None,
            format!(
                "the candidate has {} rows; the gate accepts at most {}",
                candidate.rows.len(),
                options.max_candidate_rows
            ),
        ));
    }
}

/// The oracle columns a mapping's identifier names: by field identifier, else by name, else by
/// field identifier but for its discrete key code.
pub(super) fn named(oracle: &[Column], id: &str) -> Vec<usize> {
    let mut found: Vec<usize> = (0..oracle.len())
        .filter(|&index| oracle[index].field_id.as_deref() == Some(id))
        .collect();
    if found.is_empty() {
        found = (0..oracle.len())
            .filter(|&index| oracle[index].field_name == id)
            .collect();
    }
    if found.is_empty() {
        found = (0..oracle.len())
            .filter(|&index| same_but_key_code(id, &oracle[index]))
            .collect();
    }
    found
}

fn resolve_oracle(oracle: &[Column], rule: &ColumnRule, issues: &mut Vec<Issue>) -> Option<usize> {
    let found = named(oracle, &rule.oracle);
    match found.as_slice() {
        [index] => Some(*index),
        [] => {
            issues.push(issue(
                IssueKind::UnknownOracleColumn,
                Some(&rule.oracle),
                "no oracle column has this field identifier or name".to_owned(),
            ));
            None
        }
        _ => {
            issues.push(issue(
                IssueKind::AmbiguousOracleColumn,
                Some(&rule.oracle),
                format!(
                    "{} oracle columns have this field identifier or name",
                    found.len()
                ),
            ));
            None
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "one call site that resolves one rule"
)]
fn spec(
    column: &Column,
    oracle_index: usize,
    candidate_index: usize,
    candidate: &CandidateTable,
    rule: &ColumnRule,
    default_tolerance: Tolerance,
    report: &mut ColumnReport,
    issues: &mut Vec<Issue>,
) -> Option<Spec> {
    let id = oracle_id(column).to_owned();
    let declared = candidate.columns[candidate_index].value_type;
    // Tableau reports an exact date used as a discrete key (`md`) as an integer `yyyymmdd`;
    // against a candidate that declares a date, it is read as that day.
    let integer_dates = rule.compare_as.is_none()
        && ValueType::from_tableau(&column.data_type) == Some(ValueType::Integer)
        && derivation(column) == Some("md")
        && matches!(declared, Some(ValueType::Date | ValueType::DateTime));
    let Some(kind) = rule
        .compare_as
        .or_else(|| integer_dates.then_some(ValueType::Date))
        .or_else(|| ValueType::from_tableau(&column.data_type))
    else {
        issues.push(issue(
            IssueKind::UnsupportedType,
            Some(&id),
            format!(
                "Tableau type `{}` cannot be compared; set `compareAs` or ignore the column",
                column.data_type
            ),
        ));
        return None;
    };
    report.compare_as = Some(kind);
    report.forced = rule.compare_as.is_some();
    report.role = Some(if kind == ValueType::Real {
        ColumnRole::Measure
    } else {
        ColumnRole::Key
    });
    report.blank_as_zero = rule.blank_as_zero;
    report.boolean_encoding = rule.boolean_encoding;
    let mut ok = true;

    let tolerance = if kind == ValueType::Real {
        let tolerance = Tolerance {
            absolute: rule
                .absolute_tolerance
                .unwrap_or(default_tolerance.absolute),
            relative: rule
                .relative_tolerance
                .unwrap_or(default_tolerance.relative),
        };
        report.tolerance = Some(tolerance);
        if !tolerance.is_valid() {
            ok = false;
            issues.push(issue(
                IssueKind::InvalidTolerance,
                Some(&id),
                format!(
                    "tolerances must be finite, absolute >= 0 and 0 <= relative < 1 (absolute {}, relative {})",
                    tolerance.absolute, tolerance.relative
                ),
            ));
        }
        Some(tolerance)
    } else {
        if rule.absolute_tolerance.is_some() || rule.relative_tolerance.is_some() {
            ok = false;
            issues.push(invalid_option(&id, "a tolerance", kind));
        }
        None
    };
    if rule.blank_as_zero && !matches!(kind, ValueType::Integer | ValueType::Real) {
        ok = false;
        issues.push(invalid_option(&id, "`blankAsZero`", kind));
    }
    if rule.boolean_encoding.is_some() && kind != ValueType::Boolean {
        ok = false;
        issues.push(invalid_option(&id, "`booleanEncoding`", kind));
    }
    if let Some(declared) = declared
        && !compatible(kind, declared, rule.boolean_encoding)
    {
        ok = false;
        issues.push(issue(
            IssueKind::TypeConflict,
            Some(&id),
            format!(
                "the candidate column `{}` is declared `{declared}`, which cannot hold `{kind}` values",
                candidate.columns[candidate_index].name
            ),
        ));
    }
    let oracle_read = ColumnRead {
        kind,
        blank_as_zero: rule.blank_as_zero,
        boolean_encoding: rule.boolean_encoding,
        parse_text_dates: false,
        integer_dates,
    };
    let candidate_read = ColumnRead {
        parse_text_dates: matches!(declared, Some(ValueType::Date | ValueType::DateTime)),
        integer_dates: false,
        ..oracle_read
    };
    ok.then_some(Spec {
        oracle_index,
        candidate_index,
        id,
        oracle_read,
        candidate_read,
        tolerance,
    })
}

fn invalid_option(id: &str, option: &str, kind: ValueType) -> Issue {
    issue(
        IssueKind::InvalidOption,
        Some(id),
        format!("{option} does not apply to a column compared as `{kind}`"),
    )
}

/// Whether a candidate column declared as `declared` can hold values compared as `kind`.
fn compatible(kind: ValueType, declared: ValueType, encoding: Option<BooleanEncoding>) -> bool {
    use ValueType::{Boolean, Date, DateTime, Integer, Real, Text};
    match (kind, declared) {
        (a, b) if a == b => true,
        (Integer | Real, Integer | Real) | (Date | DateTime, Date | DateTime) => true,
        (Boolean, Integer | Real) => encoding == Some(BooleanEncoding::ZeroOne),
        (Boolean, Text) => encoding == Some(BooleanEncoding::Text),
        _ => false,
    }
}

/// Options on an ignored rule are a mistake: they would silently do nothing.
fn check_ignored_options(rule: &ColumnRule, issues: &mut Vec<Issue>) {
    if rule.ignore.is_some()
        && rule.candidate.is_none()
        && (rule.compare_as.is_some()
            || rule.absolute_tolerance.is_some()
            || rule.relative_tolerance.is_some()
            || rule.blank_as_zero
            || rule.boolean_encoding.is_some())
    {
        issues.push(issue(
            IssueKind::InvalidOption,
            Some(&rule.oracle),
            "an ignored column takes no comparison options".to_owned(),
        ));
    }
}
