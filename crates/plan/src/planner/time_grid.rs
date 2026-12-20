//! Time stamps finer than the model keeps (`timeOffGrid`).
//!
//! A Hyper extract keeps a time stamp in microseconds, and so does its staged Delta copy. The
//! model's date-time type keeps the time of day in steps of 1/300 s, rounding to the nearest
//! step ("Data types in Power BI Desktop", Microsoft Learn: Date/Time), so a value is held
//! exactly only when its microseconds since the epoch are a multiple of 10,000 (three steps).
//! Observed: a value one millisecond before a minute reads as the next minute's first instant,
//! so it is counted in the next minute, and a filter bound Tableau shows as `.386` matches a
//! value it does not.
//!
//! The statistics program counts, per staged time stamp, the values off that grid
//! (`offGridCount`). When the count is 0 the column is held exactly and nothing here applies.
//! When it is not, a worksheet is refused when its query reads, from the model, a column
//! carrying those values:
//!
//! - a copy of the staged time stamp;
//! - a derived date-time computed from it that is not a truncation (`DATETRUNC` and the week
//!   and fiscal truncations, all to a second or coarser, which Spark computes exactly from the
//!   microseconds before the model rounds anything);
//!
//! and reads it anywhere a rounded value could differ: grouped, aggregated, compared, filtered,
//! or listed by a control. A filter that keeps every value and no viewer changes is not a read:
//! the engines apply nothing for it. A derived value of another type (a date part, a
//! difference, a date) is computed in Spark from the microseconds and is exact.
//!
//! Two reads of a copy have an exact form instead: a filter of fixed members or bounds, and a
//! distinct count of the value. Both move to a hidden whole-number column of the stamp's
//! microseconds since the epoch ([`ColumnDefinition::Microseconds`], derived by Spark's
//! `unix_micros`), the filter's literals converted at plan time; distinct microseconds are
//! distinct time stamps. A worksheet whose every read of the copy is of these kinds plans on
//! that column. Grouping by the value or showing it is still refused: the model would show a
//! value within 1/600 s before a second as that second.
//!
//! Where the rule would apply and the statistics do not count the column, the worksheet is
//! blocked as `statistics:missing`, naming the command; planning without a Lakehouse applies
//! neither, as for `caseVariants` (`collation.rs`).
use std::collections::BTreeSet;

use rfm_ir::plan::{
    Branch, ColumnDefinition, ColumnRef, ExprNode, FilterPredicate, Literal, QueryPlan,
    ScalarFunction, ScalarType, TypedExpr,
};
use rfm_ir::semantic::AggregateFunction;

use super::worksheet::Sheet;
use crate::blockers as b;
use crate::names::BoundColumn;

/// A model column carrying staged time stamps, and those it carries.
struct Carrier {
    /// The model column.
    name: String,
    /// The staged time stamp it copies, when it is a copy.
    copies: Option<String>,
    /// (field, off-grid count) of each staged time stamp whose values it carries.
    stamps: Vec<(String, Option<u64>)>,
}

impl Sheet<'_> {
    /// Moves the query's exact reads of copies of off-grid staged time stamps to their
    /// microseconds columns ([`exact_reads`]) and blocks the worksheet when it still reads, from
    /// the model, a column carrying a staged time stamp whose values the model's date-time type
    /// cannot hold, or where that is not known.
    pub(super) fn apply_time_grid(&mut self, query: &mut QueryPlan) {
        let carriers = self.carriers();
        if carriers.is_empty() {
            return;
        }
        let has_command = self.lowering.binding().statistics_command.is_some();
        let read = model_columns_read(query);
        let mut found = Vec::new();
        let mut unknown = Vec::new();
        for carrier in &carriers {
            let column = self.design.column_ref(&carrier.name);
            if read.as_ref().is_some_and(|r| !r.contains(&column)) {
                continue;
            }
            let mut off = Vec::new();
            for (field, count) in &carrier.stamps {
                match count {
                    Some(0) => {}
                    Some(n) => off.push((field, *n)),
                    None if has_command => unknown.push(field.clone()),
                    None => {}
                }
            }
            if off.is_empty() {
                continue;
            }
            if let Some(delta) = &carrier.copies
                && self.read_exactly(query, &column, delta)
            {
                continue;
            }
            for (field, n) in off {
                found.push(format!(
                    "the query reads `{}`, which carries the time stamp {field} holding {n} \
                     values finer than the model's date-time type keeps (it rounds to steps of \
                     1/300 s; Tableau keeps microseconds): a value near a boundary would fall in \
                     another group, compare otherwise or show another time; only a distinct \
                     count and a fixed filter are read on its microseconds",
                    carrier.name
                ));
            }
        }
        found.sort();
        found.dedup();
        for message in found {
            self.block(b::TIME_OFF_GRID.raise(), None, message);
        }
        unknown.sort();
        unknown.dedup();
        if let (false, Some(command)) = (
            unknown.is_empty(),
            &self.lowering.binding().statistics_command,
        ) {
            let message = format!(
                "whether {} hold values finer than the model's date-time type keeps is not \
                 known: the staged copy's statistics do not count them (run `{command}`)",
                unknown.join(", ")
            );
            self.block(b::STATISTICS.member("missing"), None, message);
        }
    }

    /// The design's columns that carry staged time stamps: copies, and derived date-times that
    /// are not truncations.
    fn carriers(&self) -> Vec<Carrier> {
        let binding = self.lowering.binding();
        let design = &self.design;
        let stamp = |delta: &str| -> Option<&BoundColumn> {
            binding.fields.values().find(|f| {
                f.relation == design.relation
                    && f.delta_name == delta
                    && f.value_type == Some(ScalarType::DateTime)
                    && !f.time_of_day
            })
        };
        let mut carriers = Vec::new();
        for column in &design.columns {
            let mut stamps: Vec<&BoundColumn> = Vec::new();
            let copies = match &column.definition {
                ColumnDefinition::Copy { column: delta } => {
                    stamps.extend(stamp(delta));
                    Some(delta.clone())
                }
                ColumnDefinition::Derived { expr }
                    if column.value_type == ScalarType::DateTime && !truncates(expr) =>
                {
                    crate::functions::visit(expr, &mut |e| {
                        if let ExprNode::Source { column: delta } = &e.node
                            && let Some(f) = stamp(delta)
                            && !stamps.iter().any(|s| s.delta_name == f.delta_name)
                        {
                            stamps.push(f);
                        }
                    });
                    None
                }
                _ => None,
            };
            if !stamps.is_empty() {
                carriers.push(Carrier {
                    name: column.name.clone(),
                    copies,
                    stamps: stamps
                        .iter()
                        .map(|f| (f.column.clone(), f.off_grid_count))
                        .collect(),
                });
            }
        }
        carriers
    }

    /// Whether the query's every read of `column`, a copy of the staged time stamp `delta`, is
    /// one [`exact_reads`] moves to the stamp's microseconds column; if so, the column is added
    /// to the design and the query reads it instead.
    fn read_exactly(&mut self, query: &mut QueryPlan, column: &ColumnRef, delta: &str) -> bool {
        let mut design = self.design.clone();
        let micros = design.microseconds_column(delta);
        let mut lifted = query.clone();
        if !exact_reads(&mut lifted, column, &micros)
            || model_columns_read(&lifted).is_none_or(|r| r.contains(column))
        {
            return false;
        }
        self.design = design;
        *query = lifted;
        true
    }
}

/// Moves the reads of the date-time copy `column` whose result the microseconds column `micros`
/// gives exactly: a filter of fixed members or bounds that no viewer changes, compared on the
/// microseconds of its literals; and the argument of a distinct count that selects the value
/// (the column, or a conditional whose branches give it or null), counted on its microseconds,
/// which are distinct exactly when the time stamps are. `false` when a filter on the column is
/// of another kind; reads of other kinds are left for the caller to find.
fn exact_reads(query: &mut QueryPlan, column: &ColumnRef, micros: &ColumnRef) -> bool {
    for f in query.filters.iter_mut().filter(|f| f.column == *column) {
        if f.interactive || f.parameter.is_some() || f.computed.is_some() || f.input.is_some() {
            return false;
        }
        let converted = match &mut f.predicate {
            FilterPredicate::All => continue,
            FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
                ranges.is_empty() && values.iter_mut().all(to_microseconds)
            }
            FilterPredicate::Range { min, max, .. } => {
                min.iter_mut().chain(max.iter_mut()).all(to_microseconds)
            }
            _ => false,
        };
        if !converted {
            return false;
        }
        f.column = micros.clone();
    }
    for m in &mut query.measures {
        let expr = std::mem::replace(&mut m.expr, null());
        m.expr = super::table_calcs::map_expr(expr, &mut |e| match e.node {
            ExprNode::Aggregate {
                function: AggregateFunction::CountD,
                arg,
                percentile,
            } => {
                let arg = selected(&arg, column, micros).map_or(arg, Box::new);
                TypedExpr {
                    node: ExprNode::Aggregate {
                        function: AggregateFunction::CountD,
                        arg,
                        percentile,
                    },
                    ..e
                }
            }
            _ => e,
        });
    }
    true
}

/// `e` with `column`'s value replaced by `micros`'s, when `e` only selects that value: the
/// column itself, null, or a conditional whose conditions do not read the column and whose
/// branches each select it.
fn selected(e: &TypedExpr, column: &ColumnRef, micros: &ColumnRef) -> Option<TypedExpr> {
    let node = match &e.node {
        ExprNode::Column { column: c } if c == column => ExprNode::Column {
            column: micros.clone(),
        },
        ExprNode::Literal {
            value: Literal::Null,
        } => e.node.clone(),
        ExprNode::If {
            branches,
            otherwise,
        } => {
            let mut out = Vec::new();
            for branch in branches {
                let mut reads = false;
                crate::functions::visit(&branch.when, &mut |n| {
                    reads |= matches!(&n.node, ExprNode::Column { column: c } if c == column);
                });
                if reads {
                    return None;
                }
                out.push(Branch {
                    when: branch.when.clone(),
                    then: selected(&branch.then, column, micros)?,
                });
            }
            let otherwise = match otherwise {
                Some(o) => Some(Box::new(selected(o, column, micros)?)),
                None => None,
            };
            ExprNode::If {
                branches: out,
                otherwise,
            }
        }
        _ => return None,
    };
    Some(TypedExpr {
        value_type: ScalarType::Integer,
        nullable: e.nullable,
        node,
    })
}

/// Replaces a date-time (or date, at midnight) literal by its microseconds since
/// 1970-01-01 00:00:00; `false` when it is neither.
fn to_microseconds(value: &mut Literal) -> bool {
    let micros = match value {
        Literal::Null => return true,
        Literal::DateTime { value } => {
            crate::literal::date_time(value).map(|(d, t)| microseconds(d, (t.0, t.1, t.2, 0)))
        }
        Literal::Date { value } => {
            crate::literal::date(value).map(|d| microseconds(d, (0, 0, 0, 0)))
        }
        _ => None,
    };
    match micros {
        Some(micros) => {
            *value = Literal::Integer { value: micros };
            true
        }
        None => false,
    }
}

/// Microseconds since 1970-01-01 00:00:00 of a date and a time (hours, minutes, seconds,
/// microseconds), as Spark's `unix_micros` gives them for a staged time stamp: staging stores
/// the wall-clock value as a UTC instant, and the derive step's session is in UTC.
fn microseconds((y, m, d): (u32, u32, u32), (h, mi, s, us): (u32, u32, u32, u32)) -> i64 {
    let days = crate::literal::days_from_civil(i64::from(y), m, d);
    let seconds = days * 86_400 + i64::from(h) * 3_600 + i64::from(mi) * 60 + i64::from(s);
    seconds * 1_000_000 + i64::from(us)
}

fn null() -> TypedExpr {
    TypedExpr {
        value_type: ScalarType::Integer,
        nullable: true,
        node: ExprNode::Literal {
            value: Literal::Null,
        },
    }
}
/// Whether a derived date-time is a truncation to a second or coarser, which Spark computes
/// from the microseconds: its values are on the model's grid whatever its argument holds.
fn truncates(expr: &TypedExpr) -> bool {
    matches!(
        &expr.node,
        ExprNode::Call {
            function: ScalarFunction::DateTrunc { .. }
                | ScalarFunction::WeekTrunc { .. }
                | ScalarFunction::FiscalDateTrunc { .. },
            ..
        }
    )
}

/// The model columns the query reads where their values matter: every column reference of the
/// plan but those of a filter that keeps every value and no viewer changes. It goes through the
/// plan's serialised form, so that it reaches every [`ColumnRef`] another rule adds; `None`
/// when the plan does not serialise, which the caller takes as reading every column.
fn model_columns_read(query: &QueryPlan) -> Option<BTreeSet<ColumnRef>> {
    let mut query = query.clone();
    query
        .filters
        .retain(|f| f.interactive || f.predicate != FilterPredicate::All);
    let value = serde_json::to_value(&query).ok()?;
    let mut read = BTreeSet::new();
    super::relationships::visit_refs(&value, &mut |c| {
        read.insert(c.clone());
    });
    Some(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One microsecond before a minute is one less than the minute's microseconds, and a literal
    /// converts to the minute's: a range ending at the minute keeps it, one starting there does
    /// not. 2024-03-01 is day 19,783 after 1970-01-01.
    #[test]
    fn microseconds_count_from_the_epoch_to_the_microsecond() {
        let minute = (19_783 * 86_400 + 60) * 1_000_000;
        assert_eq!(microseconds((2024, 3, 1), (0, 1, 0, 0)), minute);
        assert_eq!(microseconds((2024, 3, 1), (0, 0, 59, 999_999)), minute - 1);
        assert_eq!(microseconds((1970, 1, 1), (0, 0, 0, 0)), 0);
        assert_eq!(microseconds((1969, 12, 31), (23, 59, 59, 999_999)), -1);
        let mut value = Literal::DateTime {
            value: "2024-03-01T00:01:00".to_owned(),
        };
        assert!(to_microseconds(&mut value));
        assert_eq!(value, Literal::Integer { value: minute });
        let mut value = Literal::Date {
            value: "2024-03-01".to_owned(),
        };
        assert!(to_microseconds(&mut value));
        assert_eq!(
            value,
            Literal::Integer {
                value: minute - 60_000_000
            }
        );
        assert!(!to_microseconds(&mut Literal::Integer { value: 3 }));
    }

    /// A filter that keeps every value is read only when a viewer can change it: its control
    /// lists the model's values, and the viewer's choice compares them.
    #[test]
    fn a_filter_keeping_every_value_is_read_only_when_interactive() {
        let plan = |interactive: bool| -> QueryPlan {
            serde_json::from_value(serde_json::json!({
                "table": "T",
                "groupBy": [{"table": "T", "column": "Area"}],
                "filters": [{
                    "filter": "filter:S/1", "stage": "dimensionFilter",
                    "column": {"table": "T", "column": "Stamp"},
                    "predicate": {"kind": "all"}, "interactive": interactive
                }],
                "rowExistence": {"rule": "rows", "column": "__rows"},
                "result": []
            }))
            .unwrap()
        };
        let stamp = ColumnRef {
            table: "T".to_owned(),
            column: "Stamp".to_owned(),
        };
        let read = model_columns_read(&plan(false)).unwrap();
        assert!(!read.contains(&stamp), "{read:?}");
        assert_eq!(read.len(), 1);
        assert!(model_columns_read(&plan(true)).unwrap().contains(&stamp));
    }
}
