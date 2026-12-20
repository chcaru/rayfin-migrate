//! Relative date filters (`docs/spikes/functions.md`, "Relative date filters"): periods
//! `first..=last` of a unit counted from an anchor, today's date when the filter names none.
//!
//! With `P` the unit and `T` the anchor truncated to `P` (the data source's start of week for
//! a week, its fiscal year start for a quarter or a year), the filter keeps the dates from
//! `DATEADD(P, first, T)` to the day before `DATEADD(P, last + 1, T)`, both inclusive: "last 3
//! months" (`-2..=0`) keeps the whole current month. Without `include-future` the window ends
//! at the anchor itself ("year to date"). Null dates are kept with `include-null` only. The
//! filter compares the field's date (a date-time's day), whatever date part the filter's
//! column instance shows.
//!
//! A fixed anchor makes a range of two literals. Today's date is the clock (`clock:TODAY`, an
//! input that expires at midnight): each bound is then a filter of its own whose value is the
//! expression of the clock that computes it ([`QueryFilter::computed`]), or the clock's slot
//! when the bound is the anchor itself, so that a reading changes literals and not the form. A
//! window in hours or minutes would read `NOW()`, and blocks.

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ExprNode, FilterPredicate, Literal, QueryFilter, ScalarFunction, ScalarType, TypedExpr,
};
use rfm_ir::semantic::{DatePart, FilterInfo, FilterKind, FilterScope, Stage};

use super::options::Deviation;
use super::worksheet::Sheet;
use crate::blockers as b;
use crate::expr::{date_node, eval_const, field_label, typed};
use crate::literal::date;

/// The window of a relative date filter, read from the workbook.
struct Window {
    part: DatePart,
    first: i64,
    last: i64,
    /// The anchor's date; `None` for today.
    anchor: Option<String>,
    /// Whether the window ends at the anchor rather than at the end of its last period.
    to_date: bool,
    keep_null: bool,
}

impl Sheet<'_> {
    /// The query filters of a relative date filter: one range for a fixed anchor, a range per
    /// bound for today; empty when it blocks or keeps nothing to apply. `None` for any other
    /// filter.
    pub(super) fn relative_date_filter(&mut self, filter: &FilterInfo) -> Option<Vec<QueryFilter>> {
        let FilterKind::RelativeDate { .. } = filter.kind else {
            return None;
        };
        Some(self.relative_date(filter).unwrap_or_default())
    }

    fn relative_date(&mut self, filter: &FilterInfo) -> Option<Vec<QueryFilter>> {
        let node = Some(&filter.id);
        let window = self.window(filter)?;
        let stage = match (&filter.scope, filter.stage) {
            (FilterScope::Extract { .. }, _) => return None,
            (FilterScope::DataSource { .. }, _) => {
                self.block(
                    b::RELATIVE_DATE_FILTER.member("dataSource"),
                    node,
                    "a relative date filter of a data source: the derive step cannot read the \
                     clock (D5), and a fixed anchor is not planned there either",
                );
                return None;
            }
            (
                FilterScope::Worksheet { .. },
                Some(s @ (Stage::DimensionFilter | Stage::ContextFilter)),
            ) => s,
            (FilterScope::Worksheet { .. }, stage) => {
                self.block(
                    b::RELATIVE_DATE_FILTER.member("stage"),
                    node,
                    format!("a relative date filter at stage {stage:?}"),
                );
                return None;
            }
        };
        if !filter.drivers.actions.is_empty() {
            self.block(
                b::RELATIVE_DATE_FILTER.member("action"),
                node,
                "a relative date filter set by an action",
            );
            return None;
        }
        if stage == Stage::ContextFilter
            && self.options.deviation == Some(Deviation::ContextFilterIgnored)
        {
            return None;
        }
        let model = self.model;
        let Some(field) = filter
            .field
            .instance
            .as_ref()
            .and_then(|id| model.instance(id))
            .and_then(|instance| instance.field.as_ref())
            .and_then(|id| model.field(id))
        else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                "the filtered field has no column instance",
            );
            return None;
        };
        let dates = self.lowering.dates_of(field);
        // A week is truncated to the start of week only, which the weekday's rule checks; a
        // quarter or a year to the fiscal year.
        let checked = if window.part == DatePart::Week {
            DatePart::Weekday
        } else {
            window.part
        };
        if let Some(member) = dates.blocks(checked) {
            self.block(
                b::DATE_PART.member(member),
                node,
                "the data source's date settings decide the relative date filter's periods",
            );
            return None;
        }
        let row = self.lowering.field_row(field)?;
        let (row, label) = match row.value_type {
            ScalarType::Date => (row, field_label(field)),
            ScalarType::DateTime => (
                date_node(false, DatePart::Day, dates, row)?,
                format!("{} (Date)", field_label(field)),
            ),
            other => {
                self.block(
                    b::RELATIVE_DATE_FILTER.member("type"),
                    node,
                    format!("a relative date filter on a {other:?} value"),
                );
                return None;
            }
        };
        let anchor = match &window.anchor {
            Some(day) => date_literal(day.clone()),
            None => self.lowering.clock("TODAY", node)?.expr,
        };
        let start = if window.part == DatePart::Day {
            anchor.clone()
        } else {
            date_node(false, window.part, dates, anchor.clone())?
        };
        let lower = add(window.part, window.first, start.clone());
        let upper = if window.to_date {
            anchor
        } else if window.part == DatePart::Day {
            add(DatePart::Day, window.last, start)
        } else {
            add(DatePart::Day, -1, add(window.part, window.last + 1, start))
        };
        let as_column = |e: &TypedExpr| -> Option<Literal> {
            match (eval_const(e)?, row.value_type) {
                (Literal::Date { value }, ScalarType::DateTime) => Some(Literal::DateTime {
                    value: format!("{value}T00:00:00"),
                }),
                (v @ Literal::Date { .. }, _) => Some(v),
                _ => None,
            }
        };
        let (Some(min), Some(max)) = (as_column(&lower), as_column(&upper)) else {
            self.block(
                b::RELATIVE_DATE_FILTER.member("bounds"),
                node,
                "a bound of the relative date filter falls outside years 1 to 9999",
            );
            return None;
        };
        let column = self.column(&row, &label, &[&field.id]);
        let part = |predicate, parameter, computed| QueryFilter {
            filter: filter.id.clone(),
            stage,
            column: column.clone(),
            predicate,
            interactive: filter.drivers.control,
            origin: super::filters::origin(self.model, filter),
            parameter,
            computed,
            // A relative date window is not a filter input yet: its control would be an input
            // of its own kind (a period, a first and last offset, an anchor).
            input: None,
            order: None,
        };
        let range = |min, max| FilterPredicate::Range {
            min,
            max,
            keep_null: window.keep_null,
        };
        if window.anchor.is_some() {
            return Some(vec![part(range(Some(min), Some(max)), None, None)]);
        }
        if stage == Stage::ContextFilter {
            // The query's context filters are one variable each, which a top-N filter or a
            // FIXED value names; two bounds would be two.
            self.block(
                b::RELATIVE_DATE_FILTER.member("contextClock"),
                node,
                "a context filter relative to today: its two bounds read the clock",
            );
            return None;
        }
        // A bound that is the clock itself is its slot, as a parameter's bound is, when the
        // column holds dates; against a date-time column the date is an expression of it.
        let dates_column = row.value_type == ScalarType::Date;
        let bound = |e: TypedExpr| -> (Option<NodeId>, Option<TypedExpr>) {
            match e.node {
                ExprNode::Parameter { parameter, .. } if dates_column => (Some(parameter), None),
                _ => (None, Some(e)),
            }
        };
        let (lower_parameter, lower_computed) = bound(lower);
        let (upper_parameter, upper_computed) = bound(upper);
        Some(vec![
            part(range(Some(min), None), lower_parameter, lower_computed),
            part(range(None, Some(max)), upper_parameter, upper_computed),
        ])
    }

    /// The window the workbook writes, or a blocker naming what is not planned.
    fn window(&mut self, filter: &FilterInfo) -> Option<Window> {
        let node = Some(&filter.id);
        let FilterKind::RelativeDate {
            period,
            first,
            last,
            anchor,
            include_future,
            include_null,
        } = &filter.kind
        else {
            return None;
        };
        let part = match period.as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("year") => DatePart::Year,
            Some("quarter") => DatePart::Quarter,
            Some("month") => DatePart::Month,
            Some("week") => DatePart::Week,
            Some("day") => DatePart::Day,
            other => {
                self.block(
                    b::RELATIVE_DATE_FILTER.member("period"),
                    node,
                    format!(
                        "a relative date filter in periods of {}: a window in hours or \
                         minutes reads NOW(), which is not planned",
                        other.unwrap_or("(none)")
                    ),
                );
                return None;
            }
        };
        let to_date = include_future == &Some(false);
        let window = match (first, last) {
            (Some(f), Some(l)) if f <= l && !(to_date && *l > 0) => Some((*f, *l)),
            _ => None,
        };
        // Dates after the anchor are in the window only when its last period is the anchor's.
        let to_date = to_date && *last == Some(0);
        let read = match anchor {
            None => Some(None),
            Some(a) => anchor_date(a).map(Some),
        };
        let (Some((first, last)), Some(anchor)) = (window, read) else {
            self.block(
                b::RELATIVE_DATE_FILTER.member("window"),
                node,
                format!(
                    "a relative date window {first:?}..={last:?} anchored at {anchor:?} that \
                     is not read: periods missing or out of order, an end at the anchor after \
                     a later period, or an anchor that is not a date"
                ),
            );
            return None;
        };
        Some(Window {
            part,
            first,
            last,
            anchor,
            to_date,
            keep_null: include_null == &Some(true),
        })
    }
}

/// The date of an anchor as the workbook writes it (`#2024-03-15#`, `2024-03-15`, either
/// with a time of day), as `YYYY-MM-DD`; `None` when it is not a date.
fn anchor_date(written: &str) -> Option<String> {
    let inner = written.trim().trim_matches('#').trim();
    let day = inner.split(['T', ' ']).next()?;
    date(day)?;
    Some(day.to_owned())
}

fn date_literal(value: String) -> TypedExpr {
    typed(
        ScalarType::Date,
        false,
        ExprNode::Literal {
            value: Literal::Date { value },
        },
    )
}

/// `DATEADD(part, n, e)` of a date; `e` itself when `n` is zero.
fn add(part: DatePart, n: i64, e: TypedExpr) -> TypedExpr {
    if n == 0 {
        return e;
    }
    let amount = typed(
        ScalarType::Integer,
        false,
        ExprNode::Literal {
            value: Literal::Integer { value: n },
        },
    );
    typed(
        ScalarType::Date,
        false,
        ExprNode::Call {
            function: ScalarFunction::DateAdd { part },
            args: vec![amount, e],
        },
    )
}
