//! DAX queries from query plans.
//!
//! One query per worksheet, in the approved forms of the performance document:
//!
//! ```text
//! DEFINE
//!     MEASURE 'T'[m] = ...                  -- measures and in-query level-of-detail values
//!     VAR __filter1 = TREATAS({...}, 'T'[c]) -- one per filter, by stage
//!     VAR __result =
//!         SUMMARIZECOLUMNS(group-by columns, filters, "@rows", COUNTROWS('T'), "@m1", [m], ...)
//!     -- with measure filters, the grouped result is __grouped and
//!     -- VAR __result = FILTER(__grouped, NOT ISBLANK([@m1]) && [@m1] >= ...)
//!     -- an area chart padded along its axis (`padding`): the grouped result is __unpadded and
//!     -- VAR __result = NATURALLEFTOUTERJOIN(CROSSJOIN(axis values, other groups), __unpadded)
//!     VAR __calc = ADDCOLUMNS(__result, "@t1", SUMX(WINDOW(...), [@m1]))  -- table calcs
//!     -- a window anchored at one end of its partition (a running sum) is computed in blocks
//!     -- over __w1rows, __w1blocks, __w1before and __w1 (see `running`)
//!     VAR __kept = FILTER(__calc, [@t1] IN {...})  -- table-calculation filters (stage 8)
//! EVALUATE
//!     SELECTCOLUMNS(__kept, "name", 'T'[c], "measure", [@m1], ...)
//! ORDER BY [name]
//! ```
//!
//! `@rows` keeps the groups whose measures are all blank (Tableau's row existence); the final
//! `SELECTCOLUMNS` drops it and keeps only the columns the worksheet binds.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    BinaryOperator, ColumnRef, DayOfWeek, ExistenceRule, ExprNode, FilterPredicate, FilterShape,
    FrameBound, GuardKind, InputTest, InputValue, Literal, LodRealization, LodValue, ManualRank,
    MeasureValuesMember, QueryFilter, QueryPlan, QueryTemplate, RankForm, ResultColumn,
    ResultSource, RuntimeGuard, ScalarFunction, ScalarType, SlotForm, TableCalcFunction,
    TableCalcPlan, TemplateSegment, TypedExpr, UnaryOperator, ValueSpan,
};
use rfm_ir::semantic::{AggregateFunction, DatePart};

use crate::literal;
use crate::planner::Deviation;
use crate::template::{MeasureNamesState, State, measure_names_state};

pub(crate) mod running;

/// Why a query plan could not be written as DAX.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DaxError {
    /// A node that has no place in a measure (a staged column, a window, a bare column or
    /// level-of-detail value outside an aggregate, a call with the wrong number of arguments).
    #[error("{name}: {node} cannot appear in a measure")]
    Misplaced {
        /// The measure or value.
        name: String,
        /// The node's kind.
        node: &'static str,
    },
    /// A function, aggregation or part without a verified DAX form.
    #[error("{name}: {key} has no verified DAX form")]
    Unsupported {
        /// The measure or value.
        name: String,
        /// What is unsupported.
        key: String,
    },
    /// A reference to a level-of-detail value, measure or filter the plan does not define.
    #[error("{name}: {reference} is not defined in the plan")]
    Undefined {
        /// The measure, value or table calculation.
        name: String,
        /// The missing reference.
        reference: String,
    },
    /// A literal that is not well formed.
    #[error("{name}: literal {value} is not well formed")]
    Literal {
        /// The measure or filter.
        name: String,
        /// The literal.
        value: String,
    },
    /// A query template that cannot be written or rendered.
    #[error("query template: {reason}")]
    Template {
        /// Why.
        reason: String,
    },
}

impl DaxError {
    /// The function table key the query has no form for, when that is the reason.
    #[must_use]
    pub fn unsupported_key(&self) -> Option<&str> {
        match self {
            Self::Unsupported { key, .. } => Some(key),
            _ => None,
        }
    }
}

/// The DAX query of a worksheet plan: its template ([`query_template`]) with each slot written
/// as the value the plan holds.
///
/// # Errors
///
/// [`DaxError`] when the plan holds a node without a verified DAX form or refers to something
/// it does not define.
pub fn query(plan: &QueryPlan) -> Result<String, DaxError> {
    query_with(plan, None)
}

/// [`query`] under a deliberate deviation. The planner writes almost every deviation into the
/// plan; the emitter realizes only those of its own rules
/// ([`Deviation::BooleanGrainCodeSwapped`]) and ignores the rest.
///
/// # Errors
///
/// As [`query`].
pub fn query_with(plan: &QueryPlan, deviation: Option<Deviation>) -> Result<String, DaxError> {
    let (template, values) = query_template_with(plan, deviation)?;
    render(&template, &values)
}

/// The query template of a worksheet plan, and the value of each slot's input in the plan.
///
/// The query is written once, by the same code as [`query`]: where it writes a parameter's
/// value (an [`ExprNode::Parameter`], a [`ResultSource::Parameter`], the member of a
/// [`QueryFilter`] with a [`QueryFilter::parameter`]) it writes a slot, named by the
/// parameter's field id. Where it writes a filter a filter input sets ([`QueryFilter::input`],
/// [`rfm_ir::plan::MeasureFilter::input`]) it writes the input's slot, in the form of the
/// input's shape, within an optional group written when the input's state does not keep every
/// row. Every other literal is text.
///
/// # Errors
///
/// As [`query`]; and [`DaxError::Template`] when an input has two values in the plan.
pub fn query_template(plan: &QueryPlan) -> Result<(QueryTemplate, State), DaxError> {
    query_template_with(plan, None)
}

/// [`query_template`] under a deliberate deviation, as [`query_with`].
///
/// # Errors
///
/// As [`query_template`].
pub fn query_template_with(
    plan: &QueryPlan,
    deviation: Option<Deviation>,
) -> Result<(QueryTemplate, State), DaxError> {
    let marked = marked(plan, deviation)?;
    let bad = |reason: &str| DaxError::Template {
        reason: reason.to_owned(),
    };
    let mut values = filter_values(plan)?;
    let mut outer: Vec<TemplateSegment> = Vec::new();
    let mut group: Option<(Vec<InputTest>, Vec<TemplateSegment>)> = None;
    let mut rest = marked.as_str();
    while let Some(at) = rest.find([SLOT_OPEN, GROUP_OPEN, GROUP_CLOSE]) {
        let (text, after) = rest.split_at(at);
        let current = group.as_mut().map_or(&mut outer, |(_, s)| s);
        push_text(current, text);
        let mark = after.chars().next().ok_or_else(|| bad("a mark is cut"))?;
        let after = &after[mark.len_utf8()..];
        match mark {
            SLOT_OPEN => {
                let close = after
                    .find(SLOT_CLOSE)
                    .ok_or_else(|| bad("a slot is not closed"))?;
                let (inner, after) = after.split_at(close);
                rest = &after[SLOT_CLOSE.len_utf8()..];
                let (input, encoded) = inner
                    .split_once(SLOT_VALUE)
                    .ok_or_else(|| bad("a slot has no value"))?;
                let form = if let Some(form) = encoded.strip_prefix(FILTER_SLOT) {
                    if !values.get(input).is_some_and(|v| v.predicate().is_some()) {
                        return Err(bad(&format!("the filter input {input} has no state")));
                    }
                    decode_form(form).ok_or_else(|| bad("a slot's form is not well formed"))?
                } else {
                    let value =
                        decode(encoded).ok_or_else(|| bad("a slot's value is not well formed"))?;
                    if let Some(previous) =
                        values.insert(input.to_owned(), InputValue::Value(value.clone()))
                        && previous != InputValue::Value(value)
                    {
                        return Err(bad(&format!(
                            "the input {input} has two values in the plan"
                        )));
                    }
                    SlotForm::Literal
                };
                current.push(TemplateSegment::Slot {
                    input: input.to_owned(),
                    form,
                });
            }
            GROUP_OPEN => {
                if group.is_some() {
                    return Err(bad("an optional group within another"));
                }
                let test = after
                    .find(GROUP_TEST)
                    .ok_or_else(|| bad("an optional group has no test"))?;
                let (header, after) = after.split_at(test);
                rest = &after[GROUP_TEST.len_utf8()..];
                let (input, outcome) = header
                    .split_once(SLOT_VALUE)
                    .ok_or_else(|| bad("an optional group's test is not well formed"))?;
                let outcome = match outcome {
                    "1" => true,
                    "0" => false,
                    _ => return Err(bad("an optional group's test is not well formed")),
                };
                group = Some((
                    vec![InputTest::KeepsAll {
                        input: input.to_owned(),
                        outcome,
                    }],
                    Vec::new(),
                ));
            }
            _ => {
                rest = after;
                let (when, segments) = group
                    .take()
                    .ok_or_else(|| bad("an optional group is closed but not open"))?;
                if !segments.is_empty() {
                    outer.push(TemplateSegment::Optional { when, segments });
                }
            }
        }
    }
    if group.is_some() {
        return Err(bad("an optional group is not closed"));
    }
    push_text(&mut outer, rest);
    if outer.iter().any(holds_mark) {
        return Err(bad("the query text holds a slot mark"));
    }
    Ok((QueryTemplate { segments: outer }, values))
}

/// Whether a segment's text holds a mark.
fn holds_mark(segment: &TemplateSegment) -> bool {
    match segment {
        TemplateSegment::Text { text } => text.contains(MARKS),
        TemplateSegment::Slot { .. } => false,
        TemplateSegment::Optional { segments, .. } => segments.iter().any(holds_mark),
    }
}

/// The state of each filter input a plan's filters read: the predicate the plan holds for it,
/// normalised.
fn filter_values(plan: &QueryPlan) -> Result<State, DaxError> {
    let uses = plan
        .filters
        .iter()
        .filter_map(|f| f.input.as_ref().map(|i| (i, &f.predicate)))
        .chain(
            plan.measure_filters
                .iter()
                .filter_map(|f| f.input.as_ref().map(|i| (i, &f.predicate))),
        );
    let mut out = State::new();
    let mut insert = |id: &str, predicate: FilterPredicate| {
        let value = InputValue::Filter(predicate);
        if let Some(previous) = out.insert(id.to_owned(), value.clone())
            && previous != value
        {
            return Err(DaxError::Template {
                reason: format!("the filter input {id} has two states in the plan"),
            });
        }
        Ok(())
    };
    for (input, predicate) in uses {
        let normal = normalised(predicate).map_err(|reason| DaxError::Template {
            reason: format!("{}: {reason}", input.id),
        })?;
        insert(&input.id, normal)?;
    }
    if let Some((input, predicate)) = plan.measure_names.as_ref().and_then(|f| f.wiring.input()) {
        insert(&input.id, predicate.clone())?;
    }
    Ok(out)
}

/// A template with each slot written as its input's value in `state`, and each optional group
/// written when every one of its tests holds in `state` ([`crate::template::holds`]) and
/// left out otherwise. A filter input's state is normalised ([`normalised`]) before it is
/// tested or written.
///
/// # Errors
///
/// [`DaxError::Template`] when `state` has no value for a slot's input, a value of the wrong
/// kind for the slot's form, or a filter state that does not normalise or that the form does
/// not write; [`DaxError::Literal`] when a value is not well formed.
pub fn render(template: &QueryTemplate, state: &State) -> Result<String, DaxError> {
    let mut normal = state.clone();
    for (input, value) in &mut normal {
        if let InputValue::Filter(p) = value {
            *p = normalised(p).map_err(|reason| DaxError::Template {
                reason: format!("{input}: {reason}"),
            })?;
        }
    }
    let mut out = String::new();
    render_into(&template.segments, &normal, &mut out)?;
    Ok(out)
}

fn render_into(
    segments: &[TemplateSegment],
    state: &State,
    out: &mut String,
) -> Result<(), DaxError> {
    for segment in segments {
        match segment {
            TemplateSegment::Text { text } => out.push_str(text),
            TemplateSegment::Slot { input, form } => {
                let value = state.get(input).ok_or_else(|| DaxError::Template {
                    reason: format!("the state has no value for {input}"),
                })?;
                out.push_str(&slot_text(input, form, value)?);
            }
            TemplateSegment::Optional { when, segments } => {
                if when.iter().all(|t| crate::template::holds(t, state)) {
                    render_into(segments, state, out)?;
                }
            }
        }
    }
    Ok(())
}

/// What a slot of `form` writes for `value`, the value of `input` (a filter's state already
/// normalised).
pub(crate) fn slot_text(
    input: &str,
    form: &SlotForm,
    value: &InputValue,
) -> Result<String, DaxError> {
    let wrong = || DaxError::Template {
        reason: format!("the state's value for {input} is not of its slot's kind"),
    };
    match form {
        SlotForm::Literal => literal(value.literal().ok_or_else(wrong)?, input),
        form => form_text(form, value.predicate().ok_or_else(wrong)?, input),
    }
}

/// A filter input's state, normalised as every renderer normalises it before testing or
/// writing it: a list's values and a selection's tuples sorted by [`Literal`]'s order (reals by
/// their decimal text, dates by their ISO text, strings by their UTF-8 bytes, null first) and
/// each once; `in []` is `empty`, `notIn []` is `all`, and a range with neither bound that
/// keeps null is `all`.
///
/// # Errors
///
/// A real not in its canonical text, a range whose minimum exceeds its maximum, and `top`
/// (never a filter input's state).
pub fn normalised(predicate: &FilterPredicate) -> Result<FilterPredicate, String> {
    let canonical = |v: &Literal| match v {
        Literal::Real { value } => {
            if crate::literal::canonical_real(value).as_deref() == Some(value.as_str()) {
                Ok(())
            } else {
                Err(format!("the real {value} is not in its canonical text"))
            }
        }
        _ => Ok(()),
    };
    let list = |values: &[Literal]| -> Result<Vec<Literal>, String> {
        values.iter().try_for_each(canonical)?;
        let mut values = values.to_vec();
        values.sort();
        values.dedup();
        Ok(values)
    };
    Ok(match predicate {
        FilterPredicate::All | FilterPredicate::Empty => predicate.clone(),
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
            let include = matches!(predicate, FilterPredicate::In { .. });
            let values = list(values)?;
            ranges
                .iter()
                .flat_map(|s| [&s.min, &s.max])
                .try_for_each(canonical)?;
            match member_predicate(include, values, ranges.clone()) {
                Some(p) => p,
                None => FilterPredicate::All,
            }
        }
        FilterPredicate::Range {
            min,
            max,
            keep_null,
        } => {
            min.iter().chain(max).try_for_each(canonical)?;
            if let (Some(lo), Some(hi)) = (min, max)
                && exceeds(lo, hi)?
            {
                return Err("a range whose minimum exceeds its maximum".to_owned());
            }
            if min.is_none() && max.is_none() && *keep_null {
                FilterPredicate::All
            } else {
                predicate.clone()
            }
        }
        FilterPredicate::Tuples {
            with,
            rows,
            exclude,
        } => {
            rows.iter().flatten().try_for_each(canonical)?;
            let mut rows = rows.clone();
            rows.sort();
            rows.dedup();
            if rows.is_empty() {
                if *exclude {
                    FilterPredicate::All
                } else {
                    FilterPredicate::Empty
                }
            } else {
                FilterPredicate::Tuples {
                    with: with.clone(),
                    rows,
                    exclude: *exclude,
                }
            }
        }
        FilterPredicate::Top { .. } => return Err("a filter input's state is never top".to_owned()),
    })
}

/// What a member list keeps (`include`) or removes, in its one canonical form: the values
/// sorted and distinct; the runs sorted, and, unless they are text, merged where they overlap,
/// with the values they hold removed (text is left as written: the order of text is each
/// engine's collation, which the plan does not model). Keeping nothing is `Empty`, removing
/// nothing keeps every row (`None`), and keeping one run and no value is a `Range`.
#[must_use]
pub fn member_predicate(
    include: bool,
    mut values: Vec<Literal>,
    mut spans: Vec<ValueSpan>,
) -> Option<FilterPredicate> {
    canonical_spans(&mut values, &mut spans);
    Some(match (include, values.is_empty() && spans.is_empty()) {
        (true, true) => FilterPredicate::Empty,
        (false, true) => return None,
        (true, false) => match (values.is_empty(), spans.as_slice()) {
            (true, [one]) => FilterPredicate::Range {
                min: Some(one.min.clone()),
                max: Some(one.max.clone()),
                keep_null: false,
            },
            _ => FilterPredicate::In {
                values,
                ranges: spans,
            },
        },
        (false, false) => FilterPredicate::NotIn {
            values,
            ranges: spans,
        },
    })
}

/// [`member_predicate`]'s canonical values and runs.
fn canonical_spans(values: &mut Vec<Literal>, spans: &mut Vec<ValueSpan>) {
    values.sort();
    values.dedup();
    let text = spans.iter().any(|s| {
        matches!(s.min, Literal::String { .. }) || matches!(s.max, Literal::String { .. })
    });
    if text {
        spans.sort();
        spans.dedup();
        return;
    }
    let after = |a: &Literal, b: &Literal| exceeds(a, b).unwrap_or(false);
    spans.sort_by(|a, b| {
        let order = |x: &Literal, y: &Literal| {
            if after(x, y) {
                std::cmp::Ordering::Greater
            } else if after(y, x) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        };
        order(&a.min, &b.min).then_with(|| order(&a.max, &b.max))
    });
    let mut merged: Vec<ValueSpan> = Vec::new();
    for span in spans.drain(..) {
        match merged.last_mut() {
            Some(last) if !after(&span.min, &last.max) => {
                if after(&span.max, &last.max) {
                    last.max = span.max;
                }
            }
            _ => merged.push(span),
        }
    }
    *spans = merged;
    let comparable =
        |v: &Literal, s: &ValueSpan| exceeds(&s.min, v).is_ok() && exceeds(v, &s.max).is_ok();
    values.retain(|v| {
        !spans
            .iter()
            .any(|s| comparable(v, s) && !after(&s.min, v) && !after(v, &s.max))
    });
}

/// Whether a range's bound `lo` exceeds `hi`: numbers by value, dates and date-times by their
/// ISO text, strings by their UTF-8 bytes.
///
/// # Errors
///
/// Bounds of different types.
pub fn exceeds(lo: &Literal, hi: &Literal) -> Result<bool, String> {
    let number = |v: &Literal| match v {
        #[expect(clippy::cast_precision_loss, reason = "a bound's order only")]
        Literal::Integer { value } => Some(*value as f64),
        Literal::Real { value } => crate::literal::real(value),
        _ => None,
    };
    Ok(match (lo, hi) {
        (Literal::String { value: a }, Literal::String { value: b })
        | (Literal::Date { value: a }, Literal::Date { value: b })
        | (Literal::DateTime { value: a }, Literal::DateTime { value: b }) => a > b,
        (Literal::Boolean { value: a }, Literal::Boolean { value: b }) => a > b,
        _ => match (number(lo), number(hi)) {
            (Some(a), Some(b)) => a > b,
            _ => return Err("a range's bounds are not of one type".to_owned()),
        },
    })
}

/// Whether a normalised filter state keeps every row.
#[must_use]
pub fn keeps_all(predicate: &FilterPredicate) -> bool {
    *predicate == FilterPredicate::All
}

/// Whether a predicate compares text by order: a run of text members, or a range with a text
/// bound (rule 8 of `docs/spikes/filters.md`), which a query compares by a rank column.
#[must_use]
pub fn has_text_runs(predicate: &FilterPredicate) -> bool {
    let text = |v: &Literal| matches!(v, Literal::String { .. });
    match predicate {
        FilterPredicate::In { ranges, .. } | FilterPredicate::NotIn { ranges, .. } => {
            ranges.iter().any(|span| text(&span.min) || text(&span.max))
        }
        FilterPredicate::Range { min, max, .. } => {
            min.as_ref().is_some_and(text) || max.as_ref().is_some_and(text)
        }
        _ => false,
    }
}

/// Whether a filter state holds a null member: in a list or in a tuple.
#[must_use]
pub fn has_null(predicate: &FilterPredicate) -> bool {
    match predicate {
        FilterPredicate::In { values, .. } | FilterPredicate::NotIn { values, .. } => {
            values.contains(&Literal::Null)
        }
        FilterPredicate::Tuples { rows, .. } => rows.iter().flatten().any(|v| *v == Literal::Null),
        _ => false,
    }
}

/// Whether a filter input of `shape` takes `predicate` (normalised) as its state.
#[must_use]
pub fn shape_takes(shape: FilterShape, predicate: &FilterPredicate) -> bool {
    match (shape, predicate) {
        (_, FilterPredicate::All | FilterPredicate::Empty) => true,
        (FilterShape::Members, FilterPredicate::In { .. } | FilterPredicate::NotIn { .. })
        | (FilterShape::Tuples, FilterPredicate::Tuples { .. })
        | (FilterShape::Range | FilterShape::MeasureRange, FilterPredicate::Range { .. }) => true,
        (
            FilterShape::Range | FilterShape::MeasureRange,
            FilterPredicate::In { values, ranges },
        ) => *values == [Literal::Null] && ranges.is_empty(),
        _ => false,
    }
}

/// The shape a slot form writes.
#[must_use]
pub const fn form_shape(form: &SlotForm) -> Option<FilterShape> {
    match form {
        SlotForm::Literal => None,
        SlotForm::Members { .. } | SlotForm::MemberCondition { .. } => Some(FilterShape::Members),
        SlotForm::Tuples { .. } => Some(FilterShape::Tuples),
        SlotForm::Range { .. } | SlotForm::RankEnds { .. } => Some(FilterShape::Range),
        SlotForm::MeasureRange { .. } => Some(FilterShape::MeasureRange),
    }
}

/// The text a filter slot of `form` writes for a normalised state that does not keep every
/// row: the same text the emitter writes for the filter with that predicate.
///
/// # Errors
///
/// [`DaxError::Template`] for a state the form does not write: all for a filter table, an
/// empty Measure Names selection, or a state of another shape. [`DaxError::Literal`] for a
/// value with no DAX literal.
pub fn form_text(
    form: &SlotForm,
    predicate: &FilterPredicate,
    name: &str,
) -> Result<String, DaxError> {
    let refuse = |why: &str| DaxError::Template {
        reason: format!("{name}: {why}"),
    };
    let shape = form_shape(form).ok_or_else(|| refuse("a literal slot writes no filter"))?;
    if keeps_all(predicate) && !matches!(form, SlotForm::MemberCondition { .. }) {
        return Err(refuse("a filter slot writes no state that keeps every row"));
    }
    if !shape_takes(shape, predicate) {
        return Err(refuse("the state is not one of the slot's shape"));
    }
    match form {
        SlotForm::MemberCondition { column, members } => {
            match measure_names_state(predicate, members) {
                MeasureNamesState::All => Ok("TRUE()".to_owned()),
                MeasureNamesState::In(ids) => {
                    let values: Vec<String> = ids.iter().map(|id| string(id)).collect();
                    Ok(format!("{column} IN {{{}}}", values.join(", ")))
                }
                MeasureNamesState::Empty => Err(refuse(
                    "a Measure Names condition cannot write an empty selection",
                )),
            }
        }
        SlotForm::Range {
            column,
            rank: Some(rank),
        } if has_text_runs(predicate) => ranked_table_text(column, rank, predicate, name),
        SlotForm::Members { column } | SlotForm::Range { column, .. } => {
            table_text(column, predicate, name, One::Value)
        }
        SlotForm::MeasureRange { column } => condition(column, predicate, name, One::Value),
        SlotForm::RankEnds { column, rank } => run_ends_condition(column, rank, predicate, name),
        SlotForm::Tuples { columns } => match predicate {
            FilterPredicate::Empty => {
                let first = columns
                    .first()
                    .ok_or_else(|| refuse("tuples over no column"))?;
                Ok(format!("FILTER(ALL({first}), FALSE())"))
            }
            // An input's state names no column (`with` is empty): the form carries them, and
            // each tuple's width is checked against the form's.
            FilterPredicate::Tuples {
                with,
                rows,
                exclude: false,
            } if with.is_empty() || with.len() + 1 == columns.len() => {
                tuples_text(columns, rows, name)
            }
            _ => Err(refuse("tuples of another width than the slot's columns")),
        },
        SlotForm::Literal => Err(refuse("a literal slot writes no filter")),
    }
}

/// The marks of a slot in the text [`marked`] writes, and of an optional group (open, the
/// test's input and outcome after [`SLOT_VALUE`], [`GROUP_TEST`], the body, close):
/// private-use characters, refused anywhere else in a query.
const SLOT_OPEN: char = '\u{E000}';
const SLOT_VALUE: char = '\u{E001}';
const SLOT_CLOSE: char = '\u{E002}';
const GROUP_OPEN: char = '\u{E003}';
const GROUP_TEST: char = '\u{E004}';
const GROUP_CLOSE: char = '\u{E005}';
/// Between the columns of a tuples form in a slot's mark.
const COLUMN_BREAK: char = '\u{E006}';
const MARKS: [char; 7] = [
    SLOT_OPEN,
    SLOT_VALUE,
    SLOT_CLOSE,
    GROUP_OPEN,
    GROUP_TEST,
    GROUP_CLOSE,
    COLUMN_BREAK,
];
/// The first character of a filter slot's mark after [`SLOT_VALUE`]: a filter slot carries its
/// form, and its value is the plan's ([`filter_values`]).
const FILTER_SLOT: char = 'f';

/// A filter input's slot in `form`.
fn filter_slot(input: &str, form: &SlotForm) -> Result<String, DaxError> {
    let (tag, columns): (char, Vec<&String>) = match form {
        SlotForm::Members { column } => ('m', vec![column]),
        SlotForm::MemberCondition { column, members } => {
            ('n', std::iter::once(column).chain(members).collect())
        }
        SlotForm::Range { column, rank: None } => ('r', vec![column]),
        SlotForm::Range {
            column,
            rank: Some(rank),
        } => ('r', vec![column, &rank.column, &rank.table]),
        SlotForm::MeasureRange { column } => ('q', vec![column]),
        SlotForm::RankEnds { column, rank } => ('e', vec![column, &rank.column, &rank.table]),
        SlotForm::Tuples { columns } => ('u', columns.iter().collect()),
        SlotForm::Literal => {
            return Err(DaxError::Template {
                reason: format!("{input}: a filter slot in the literal form"),
            });
        }
    };
    if input.contains(MARKS) || columns.iter().any(|c| c.contains(MARKS)) {
        return Err(DaxError::Template {
            reason: format!("{input}: a filter input or its column holds a slot mark"),
        });
    }
    let columns: Vec<&str> = columns.iter().map(|c| c.as_str()).collect();
    Ok(format!(
        "{SLOT_OPEN}{input}{SLOT_VALUE}{FILTER_SLOT}{tag}{}{SLOT_CLOSE}",
        columns.join(&COLUMN_BREAK.to_string())
    ))
}

/// The form [`filter_slot`] wrote.
fn decode_form(text: &str) -> Option<SlotForm> {
    let mut chars = text.chars();
    let tag = chars.next()?;
    let rest = chars.as_str().to_owned();
    Some(match tag {
        'm' => SlotForm::Members { column: rest },
        'n' => {
            let mut parts = rest.split(COLUMN_BREAK).map(str::to_owned);
            SlotForm::MemberCondition {
                column: parts.next()?,
                members: parts.collect(),
            }
        }
        'r' => {
            let mut parts = rest.split(COLUMN_BREAK).map(str::to_owned);
            let column = parts.next()?;
            let rank = match (parts.next(), parts.next(), parts.next()) {
                (None, _, _) => None,
                (Some(column), Some(table), None) => Some(RankForm { column, table }),
                _ => return None,
            };
            SlotForm::Range { column, rank }
        }
        'q' => SlotForm::MeasureRange { column: rest },
        'e' => {
            let mut parts = rest.split(COLUMN_BREAK).map(str::to_owned);
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some(column), Some(rank), Some(table), None) => SlotForm::RankEnds {
                    column,
                    rank: RankForm {
                        column: rank,
                        table,
                    },
                },
                _ => return None,
            }
        }
        'u' => SlotForm::Tuples {
            columns: rest.split(COLUMN_BREAK).map(str::to_owned).collect(),
        },
        _ => return None,
    })
}

/// `body` written only in the states where the filter input `input` keeps every row
/// (`outcome` true) or does not.
fn group(input: &str, outcome: bool, body: &str) -> Result<String, DaxError> {
    if input.contains(MARKS) {
        return Err(DaxError::Template {
            reason: format!("{input}: a filter input holds a slot mark"),
        });
    }
    let flag = if outcome { '1' } else { '0' };
    Ok(format!(
        "{GROUP_OPEN}{input}{SLOT_VALUE}{flag}{GROUP_TEST}{body}{GROUP_CLOSE}"
    ))
}

/// One item of a list the query joins with a separator: written always, or only where the
/// filter input it names does not keep every row.
#[derive(Clone)]
struct Item {
    text: String,
    input: Option<String>,
}

impl Item {
    fn always(text: String) -> Self {
        Self { text, input: None }
    }
}

/// `items` joined by `sep`, an optional item's separator inside its group: after it when no
/// item is always written before it, before it otherwise. Every state then writes the items it
/// keeps joined by `sep`, with no separator left alone.
///
/// # Errors
///
/// When an optional item has no item always written beside it (rule of
/// [`TemplateSegment::Optional`]).
fn join(items: &[Item], sep: &str) -> Result<String, DaxError> {
    let Some(first) = items.iter().position(|i| i.input.is_none()) else {
        if items.is_empty() {
            return Ok(String::new());
        }
        return Err(DaxError::Template {
            reason: "an optional item sits beside no text that is always written".to_owned(),
        });
    };
    let mut out = String::new();
    for (k, item) in items.iter().enumerate() {
        match (&item.input, k.cmp(&first)) {
            (Some(input), std::cmp::Ordering::Less) => {
                out.push_str(&group(input, false, &format!("{}{sep}", item.text))?);
            }
            (Some(input), _) => out.push_str(&group(input, false, &format!("{sep}{}", item.text))?),
            (None, std::cmp::Ordering::Equal) => out.push_str(&item.text),
            (None, _) => {
                out.push_str(sep);
                out.push_str(&item.text);
            }
        }
    }
    Ok(out)
}

fn push_text(segments: &mut Vec<TemplateSegment>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(TemplateSegment::Text { text: last }) = segments.last_mut() {
        last.push_str(text);
    } else {
        segments.push(TemplateSegment::Text {
            text: text.to_owned(),
        });
    }
}

/// A parameter's value where a query writes it: the slot of the parameter, carrying the value
/// (checked to be a well formed literal) for [`query`].
fn slot(parameter: &NodeId, value: &Literal, name: &str) -> Result<String, DaxError> {
    literal(value, name)?;
    let encoded = encode(value);
    if parameter.as_str().contains(MARKS) || encoded.contains(MARKS) {
        return Err(DaxError::Template {
            reason: format!("{name}: a parameter or its value holds a slot mark"),
        });
    }
    Ok(format!(
        "{SLOT_OPEN}{}{SLOT_VALUE}{encoded}{SLOT_CLOSE}",
        parameter.as_str()
    ))
}

/// A literal as a slot carries it: a letter for the kind, then the value's text.
fn encode(value: &Literal) -> String {
    match value {
        Literal::Null => "n".to_owned(),
        Literal::Boolean { value } => format!("b{value}"),
        Literal::Integer { value } => format!("i{value}"),
        Literal::Real { value } => format!("r{value}"),
        Literal::String { value } => format!("s{value}"),
        Literal::Date { value } => format!("d{value}"),
        Literal::DateTime { value } => format!("t{value}"),
    }
}

/// The literal [`encode`] wrote.
fn decode(text: &str) -> Option<Literal> {
    let mut chars = text.chars();
    let kind = chars.next()?;
    let value = chars.as_str().to_owned();
    Some(match kind {
        'n' if value.is_empty() => Literal::Null,
        'b' => Literal::Boolean {
            value: value.parse().ok()?,
        },
        'i' => Literal::Integer {
            value: value.parse().ok()?,
        },
        'r' => Literal::Real { value },
        's' => Literal::String { value },
        'd' => Literal::Date { value },
        't' => Literal::DateTime { value },
        _ => return None,
    })
}

/// A filter's variable: written always, or only where its filter input does not keep every
/// row.
fn write_var(define: &mut String, var: &str, item: &Item) -> Result<(), DaxError> {
    let line = format!("    VAR {var} =\n        {}\n", item.text);
    match &item.input {
        None => define.push_str(&line),
        Some(input) => define.push_str(&group(input, false, &line)?),
    }
    Ok(())
}

/// The query with each parameter's value written as a slot ([`slot`]).
fn marked(plan: &QueryPlan, deviation: Option<Deviation>) -> Result<String, DaxError> {
    let swapped = deviation == Some(Deviation::BooleanGrainCodeSwapped);
    let table = table_ref(&plan.table);
    let mut define = String::new();

    let filters: BTreeMap<&NodeId, &QueryFilter> =
        plan.filters.iter().map(|f| (&f.filter, f)).collect();
    let share = !holds_shared_marks(plan);
    for lod in &plan.lods {
        if let LodRealization::Query {
            body,
            remove,
            remove_where_filtered,
            reapply,
        } = &lod.realization
        {
            let mut e = Emitter::new(plan, &lod.name);
            let plain = remove.is_empty() && remove_where_filtered.is_empty() && reapply.is_empty();
            // CALCULATE needs a scalar expression: a boolean that can be null crosses it as
            // its code and is turned back into a boolean outside.
            let boolean = !plain && body.value_type == ScalarType::Boolean && body.nullable;
            // The body is shared inside CALCULATE, so its variables see the filters it sets.
            let body = e.shared(share, |e| {
                if plain {
                    e.value(body)
                } else if boolean {
                    e.code(body)
                } else {
                    e.expr(body)
                }
            })?;
            let value = if plain {
                body
            } else {
                let mut args = vec![Item::always(body)];
                if !remove.is_empty() {
                    let columns: Vec<String> = remove.iter().map(column_ref).collect();
                    args.push(Item::always(format!(
                        "REMOVEFILTERS({})",
                        columns.join(", ")
                    )));
                }
                for id in remove_where_filtered {
                    let filter = filters.get(id).ok_or_else(|| DaxError::Undefined {
                        name: lod.name.clone(),
                        reference: id.to_string(),
                    })?;
                    let input = filter.input.as_ref().ok_or_else(|| DaxError::Template {
                        reason: format!(
                            "{}: the column of {id} is removed where its input filters, but no \
                             input sets it",
                            lod.name
                        ),
                    })?;
                    args.push(Item {
                        text: format!("REMOVEFILTERS({})", column_ref(&filter.column)),
                        input: Some(input.id.clone()),
                    });
                }
                for id in reapply {
                    let filter = filters.get(id).ok_or_else(|| DaxError::Undefined {
                        name: lod.name.clone(),
                        reference: id.to_string(),
                    })?;
                    if let Some(mut item) = filter_item(plan, filter)? {
                        // A filter on several columns would replace the cell's filter on a
                        // column that stays: it is intersected with it instead.
                        let removed = |c: &&ColumnRef| {
                            remove.contains(c)
                                || remove_where_filtered
                                    .iter()
                                    .filter_map(|id| filters.get(id))
                                    .any(|f| f.column == **c)
                        };
                        if !filtered_model_columns(filter, &plan.computed_filters)
                            .iter()
                            .all(removed)
                        {
                            item.text = format!("KEEPFILTERS({})", item.text);
                        }
                        args.push(item);
                    }
                }
                let calculate = format!(
                    "CALCULATE(\n            {}\n        )",
                    join(&args, ",\n            ")?
                );
                if boolean {
                    e.boolean_of_code(&calculate)
                } else {
                    calculate
                }
            };
            let _ = writeln!(
                define,
                "    MEASURE {table}[{}] =\n        {value}",
                escape_name(&lod.name)
            );
        }
    }
    for measure in &plan.measures {
        let mut e = Emitter::new(plan, &measure.name);
        if let Some(key) =
            crate::functions::result_restriction(&measure.expr, crate::functions::Engine::Dax)
        {
            return Err(e.unsupported(key));
        }
        let value = e.shared(share, |e| e.value(&measure.expr))?;
        let _ = writeln!(
            define,
            "    MEASURE {table}[{}] =\n        {value}",
            escape_name(&measure.name)
        );
    }

    // Filter variables are numbered so that no state renumbers them: first those the saved
    // state's query writes (a filter no input sets that removes rows, a filter input whose
    // saved state does not keep every row), then the top-N filters, then the filter inputs
    // whose saved state keeps every row. Each input's variable is written where its state does
    // not keep every row. The inputs' variables are defined before the top-N filters', which
    // can rank under them.
    let mut filter_vars: Vec<Item> = Vec::new();
    let mut vars: BTreeMap<&NodeId, Item> = BTreeMap::new();
    let mut later: Vec<(&QueryFilter, Item)> = Vec::new();
    for filter in &plan.filters {
        if matches!(filter.predicate, FilterPredicate::Top { .. }) {
            continue;
        }
        if let Some(item) = filter_item(plan, filter)? {
            if filter.input.as_ref().is_some_and(|i| i.saved_keeps_all) {
                later.push((filter, item));
                continue;
            }
            let var = format!("__filter{}", filter_vars.len() + 1);
            write_var(&mut define, &var, &item)?;
            let named = Item {
                text: var,
                input: item.input,
            };
            vars.insert(&filter.filter, named.clone());
            filter_vars.push(named);
        }
    }
    let tops = plan
        .filters
        .iter()
        .filter(|f| matches!(f.predicate, FilterPredicate::Top { .. }))
        .count();
    let mut late_vars = Vec::new();
    for (k, (filter, item)) in later.into_iter().enumerate() {
        let var = format!("__filter{}", filter_vars.len() + tops + k + 1);
        write_var(&mut define, &var, &item)?;
        let named = Item {
            text: var,
            input: item.input,
        };
        vars.insert(&filter.filter, named.clone());
        late_vars.push(named);
    }
    // Top-N filters rank under the filters they name, so they follow every other filter.
    let mut ranked = Vec::new();
    for filter in &plan.filters {
        if let Some(table) = top_table(plan, filter, &vars)? {
            let var = format!("__filter{}", filter_vars.len() + ranked.len() + 1);
            let _ = writeln!(define, "    VAR {var} =\n        {table}");
            ranked.push(Item::always(var));
        }
    }
    filter_vars.extend(ranked);
    filter_vars.extend(late_vars);
    // Each run of text compared by rank has its guard, defined once outside any row: every end
    // is a member (rule 8). In a control's state with no run of text, or one that keeps every
    // row, it holds.
    let mut run_ends: Vec<String> = Vec::new();
    for filter in &plan.filters {
        let Some(order) = &filter.order else {
            continue;
        };
        let name = filter.filter.as_ref();
        let rank = rank_form(&filter.column, order, name)?;
        let column = column_ref(&filter.column);
        let text = match &filter.input {
            Some(input) => {
                let slot = filter_slot(&input.id, &SlotForm::RankEnds { column, rank })?;
                format!(
                    "{}{}",
                    group(&input.id, false, &slot)?,
                    group(&input.id, true, "TRUE()")?
                )
            }
            None => run_ends_condition(&column, &rank, &filter.predicate, name)?,
        };
        let var = format!("__runEnds{}", run_ends.len() + 1);
        let _ = writeln!(define, "    VAR {var} =\n        {text}");
        run_ends.push(var);
    }

    // Helper column names: "@" and the measure's position, so they never meet a model name.
    let mut helper: BTreeMap<&str, String> = BTreeMap::new();
    for (i, m) in plan.measures.iter().enumerate() {
        helper.insert(m.name.as_str(), format!("@m{}", i + 1));
    }
    let computed = computed_dimensions(plan, &mut define)?;
    let mut args: Vec<Item> = plan
        .group_by
        .iter()
        .filter(|c| !computed.contains_key(c))
        .map(|c| Item::always(column_ref(c)))
        .collect();
    args.extend(filter_vars.iter().cloned());
    if let Some(keys) = computed_keys(plan, &computed) {
        args.push(Item::always(keys));
    }
    if plan.row_existence.rule == ExistenceRule::Rows {
        args.push(Item::always(format!(
            "{}, COUNTROWS({table})",
            string(&plan.row_existence.column)
        )));
    }
    for m in &plan.measures {
        // A measure only a top-N filter ranks by is evaluated there, not per group.
        if ranking_only(plan, m) {
            continue;
        }
        let h = helper.get(m.name.as_str()).cloned().unwrap_or_default();
        args.push(Item::always(format!(
            "{}, [{}]",
            string(&h),
            escape_name(&m.name)
        )));
    }
    // Measure filters (stage 6) keep the groups whose measures pass, before table calculations.
    let mut kept = Vec::new();
    for filter in &plan.measure_filters {
        if filter.predicate == FilterPredicate::All && filter.input.is_none() {
            continue;
        }
        let h = helper
            .get(filter.measure.as_str())
            .ok_or_else(|| DaxError::Undefined {
                name: filter.filter.to_string(),
                reference: filter.measure.clone(),
            })?;
        let subject = format!("[{h}]");
        if let Some(input) = &filter.input {
            // A filter input's condition, or `TRUE()` where its state keeps every group.
            let slot = filter_slot(&input.id, &SlotForm::MeasureRange { column: subject })?;
            kept.push(format!(
                "({}{})",
                group(&input.id, false, &slot)?,
                group(&input.id, true, "TRUE()")?
            ));
            continue;
        }
        let c = condition(
            &subject,
            &filter.predicate,
            filter.filter.as_ref(),
            One::Value,
        )?;
        kept.push(format!("({c})"));
    }
    // A measure that reads no row (a folded constant, rule M1) is never blank, so it would
    // keep a group with no rows, and with no group-by column one row over an empty table;
    // Tableau groups rows, so a group exists only where `@rows` counts some. Likewise a group-by
    // column of a related table (rule R2): it lists every member of that table, not only those
    // with rows, so a measure that is never blank (a count written as 0) would keep them. So
    // does a computed dimension: its values come from every combination of the columns it
    // reads, before any filter, and each is summarized with no group-by column of its own.
    let rows_guard = plan.row_existence.rule == ExistenceRule::Rows
        && (plan
            .measures
            .iter()
            .any(|m| crate::expr::reads_no_row(&m.expr))
            || plan.group_by.iter().any(|c| c.table != plan.table)
            || !computed.is_empty());
    // Copies are one grain listed once per layer: grouped once, selected once per copy.
    let copies = layer_copies(plan);
    let multi = differing_grains(plan);
    let shared = shared_layers(plan);
    check_computed_by(plan, multi)?;
    if multi && !plan.table_calcs.is_empty() {
        // A union of grains renames its grouping columns, which no addressing reads: only
        // layers at one grouping compute table calculations (`shared_layers`).
        return Err(DaxError::Unsupported {
            name: "table calculation".to_owned(),
            key: "a table calculation over panes at different grains".to_owned(),
        });
    }
    if !kept.is_empty() && multi {
        // Which grain a measure filter applies to is not established: never guess a form.
        return Err(DaxError::Unsupported {
            name: "measure filter".to_owned(),
            key: "a measure filter over panes at different grains".to_owned(),
        });
    }
    if multi
        && plan
            .table_calc_filters
            .iter()
            .any(|f| f.predicate != FilterPredicate::All)
    {
        return Err(DaxError::Unsupported {
            name: "table-calculation filter".to_owned(),
            key: "a table-calculation filter over panes at different grains".to_owned(),
        });
    }
    // Within one grain the guard is one more condition on the grouped result; across grains
    // each grain is guarded where it is grouped, because the union has no single grouping.
    if rows_guard && !multi {
        kept.insert(0, format!("NOT ISBLANK([{}])", plan.row_existence.column));
    }
    // The runs' guard is checked first on the grouped result, before the measure filters: a
    // superset of rows can fail a measure filter where Tableau's rows pass it. Across grains,
    // where no measure or table-calculation filter is planned, it is one of the result's
    // guards.
    let run_guard = (!run_ends.is_empty()).then(|| run_ends.join(" && "));
    if let Some(condition) = &run_guard
        && !multi
    {
        kept.insert(
            0,
            format!(
                "IF({condition}, TRUE(), ERROR({}))",
                string(TEXT_RUN_REFUSAL)
            ),
        );
    }
    let padded = !plan.padded_along.is_empty();
    if padded {
        let filtered = plan
            .measure_filters
            .iter()
            .any(|f| f.predicate != FilterPredicate::All || f.input.is_some());
        if multi || filtered || !computed.is_empty() || !plan.table_calcs.is_empty() {
            // Padding is established for one grain grouped by model columns, with nothing
            // computed over the padded rows: never guess where the null marks go otherwise.
            return Err(DaxError::Unsupported {
                name: "area padding".to_owned(),
                key: "padding with panes at different grains, a measure filter, a computed \
                      dimension or a table calculation"
                    .to_owned(),
            });
        }
    }
    let grouped = match (kept.is_empty(), padded) {
        (true, false) => "__result",
        (true, true) => "__unpadded",
        (false, _) => "__grouped",
    };
    if multi && plan.computed_dimensions.iter().any(|d| !d.reads.is_empty()) {
        // A computed dimension is grouped through the combinations of the columns it reads,
        // which a union of grains does not carry: never guess a form. One that reads no column
        // is one value under the state, the same in every grain ([`grains`]).
        return Err(DaxError::Unsupported {
            name: "computed dimension".to_owned(),
            key: "a computed dimension over panes at different grains".to_owned(),
        });
    }
    let coded = if multi {
        Coded::of(plan)
    } else {
        Coded {
            columns: Vec::new(),
            measures: Vec::new(),
        }
    };
    if !coded.is_empty()
        && (!plan.table_calcs.is_empty()
            || plan
                .result
                .iter()
                .any(|c| matches!(c.source, ResultSource::MeasureValues { .. })))
    {
        // Table calculations and Measure Values read the union, where the value is its code,
        // and Measure Values unions the decoded value again: neither form is established.
        return Err(DaxError::Unsupported {
            name: "union of grains".to_owned(),
            key: "a true-or-false value across grains with table calculations or Measure Values"
                .to_owned(),
        });
    }
    if !multi {
        let summarized = format!(
            "SUMMARIZECOLUMNS(\n            {}\n        )",
            join(&args, ",\n            ")?
        );
        let summarized = if computed.is_empty() {
            summarized
        } else {
            computed_grouping(plan, &computed, &summarized)
        };
        let _ = writeln!(define, "    VAR {grouped} =\n        {summarized}");
    } else {
        grains(
            plan,
            &table,
            &filter_vars,
            &helper,
            &computed,
            rows_guard,
            &mut define,
        )?;
    }
    if !kept.is_empty() {
        let _ = writeln!(
            define,
            "    VAR {} =\n        FILTER(\n            __grouped,\n            {}\n        )",
            if padded { "__unpadded" } else { "__result" },
            kept.join("\n                && ")
        );
    }
    if padded {
        padding(plan, &mut define)?;
    }

    let calc_input = if plan.manual_ranks.is_empty() {
        "__result"
    } else {
        let ranks = plan
            .manual_ranks
            .iter()
            .map(|rank| manual_rank(rank, plan))
            .collect::<Result<Vec<_>, _>>()?;
        let _ = writeln!(
            define,
            "    VAR __ranked =\n        ADDCOLUMNS(\n            __result,\n            {}\n        )",
            ranks.join(",\n            ")
        );
        "__ranked"
    };
    let mut source = calc_input.to_owned();
    let mut calc_helper: BTreeMap<&str, String> = BTreeMap::new();
    let mut cells: BTreeMap<String, String> = helper
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    if !plan.table_calcs.is_empty() {
        // Each table calculation is added in the first layer after every cell it reads, and
        // runs over the layer before its own: a window function reads only columns that
        // already exist.
        let mut layer_of: BTreeMap<&str, usize> = BTreeMap::new();
        let mut layers: Vec<Vec<String>> = Vec::new();
        // Per layer: variables defined before it (a window in blocks), and the table it adds
        // columns to when that is not the layer before it.
        let mut preludes: Vec<Vec<String>> = Vec::new();
        let mut inputs: Vec<Option<String>> = Vec::new();
        for (i, calc) in plan.table_calcs.iter().enumerate() {
            let mut layer = 0;
            for read in table_calc_reads(calc) {
                if let Some(l) = layer_of.get(read.as_str()) {
                    layer = layer.max(l + 1);
                } else if !helper.contains_key(read.as_str()) {
                    return Err(DaxError::Undefined {
                        name: calc.name.clone(),
                        reference: read,
                    });
                }
            }
            let relation = if layer == 0 {
                calc_input.to_owned()
            } else {
                calc_layer(layer - 1)
            };
            let h = format!("@t{}", i + 1);
            if layers.len() <= layer {
                layers.resize_with(layer + 1, Vec::new);
                preludes.resize_with(layer + 1, Vec::new);
                inputs.resize_with(layer + 1, || None);
            }
            let input = inputs[layer].clone().unwrap_or_else(|| relation.clone());
            let in_blocks = if multi {
                None
            } else {
                running::blocked(calc, i + 1, &plan.group_by, &relation, &input, &cells)?
            };
            let value = match in_blocks {
                Some(b) => {
                    preludes[layer].extend(b.vars);
                    inputs[layer] = Some(b.input);
                    b.value
                }
                None => table_calc_value(plan, calc, &relation, &cells)?,
            };
            layers[layer].push(format!("{}, {value}", string(&h)));
            layer_of.insert(calc.name.as_str(), layer);
            cells.insert(calc.name.clone(), h.clone());
            calc_helper.insert(calc.name.as_str(), h);
        }
        for (k, columns) in layers.iter().enumerate() {
            for var in &preludes[k] {
                let _ = writeln!(define, "{var}");
            }
            let input = inputs[k].clone().unwrap_or_else(|| {
                if k == 0 {
                    calc_input.to_owned()
                } else {
                    calc_layer(k - 1)
                }
            });
            let _ = writeln!(
                define,
                "    VAR {} =\n        ADDCOLUMNS(\n            {input},\n            {}\n        )",
                calc_layer(k),
                columns.join(",\n            ")
            );
        }
        source = calc_layer(layers.len().saturating_sub(1));
    }
    // Table-calculation filters (stage 8) keep the rows whose calculations pass, after every
    // calculation: the rows that stay keep the values computed over all rows.
    let mut passed = Vec::new();
    for filter in &plan.table_calc_filters {
        if filter.predicate == FilterPredicate::All {
            continue;
        }
        if let Some(column) = &filter.column {
            let c = condition(
                &column_ref(column),
                &filter.predicate,
                filter.filter.as_ref(),
                One::Value,
            )?;
            passed.push(format!("({c})"));
            continue;
        }
        let h = calc_helper
            .get(filter.calc.as_str())
            .or_else(|| helper.get(filter.calc.as_str()))
            .ok_or_else(|| DaxError::Undefined {
                name: filter.filter.to_string(),
                reference: filter.calc.clone(),
            })?;
        let subject = format!("[{h}]");
        // A boolean expression's null is not its value's blank (DAX has no blank boolean): it
        // is read from the operands, as in a condition.
        let unknown = match plan
            .table_calcs
            .iter()
            .find(|c| c.name == filter.calc)
            .and_then(|c| c.expr.as_ref())
        {
            Some(expr) if expr.value_type == ScalarType::Boolean => {
                let mut e = Emitter::new(plan, &filter.calc);
                e.cells = Some(&cells);
                e.unknown(expr)?
            }
            _ => None,
        };
        let c = match unknown {
            Some(u) => boolean_condition(&subject, &u, &filter.predicate, filter.filter.as_ref())?,
            None => condition(
                &subject,
                &filter.predicate,
                filter.filter.as_ref(),
                One::Value,
            )?,
        };
        passed.push(format!("({c})"));
    }
    if !passed.is_empty() {
        let _ = writeln!(
            define,
            "    VAR __kept =\n        FILTER(\n            {source},\n            {}\n        )",
            passed.join("\n                && ")
        );
        source = "__kept".to_owned();
    }
    // Guards: conditions under which the query's rows are exact, checked before any row is
    // returned. The query raises an error rather than return rows that could differ.
    let mut guards: Vec<(String, &str)> = Vec::new();
    if let Some(condition) = run_guard
        && multi
    {
        guards.push((condition, TEXT_RUN_REFUSAL));
    }
    if !plan.full_ranges.is_empty() {
        if multi {
            return Err(DaxError::Unsupported {
                name: "full range".to_owned(),
                key: "missing values shown over panes at different grains".to_owned(),
            });
        }
        full_range_guard(plan, &computed, &mut define)?;
        guards.push(("__complete".to_owned(), FULL_RANGE_REFUSAL));
    }
    if !plan.dense_along.is_empty() {
        if multi || padded {
            return Err(DaxError::Unsupported {
                name: "area padding".to_owned(),
                key: "a check that padding adds no row over panes at different grains or a \
                      padded result"
                    .to_owned(),
            });
        }
        dense_guard(plan, &computed, &mut define)?;
        guards.push(("__dense".to_owned(), AREA_PADDING_REFUSAL));
    }
    for calc in &plan.table_calcs {
        let Some(sort) = &calc.sort else {
            continue;
        };
        if multi {
            return Err(DaxError::Unsupported {
                name: calc.name.clone(),
                key: "a custom sort within partitions or over panes at different grains".to_owned(),
            });
        }
        let h = helper
            .get(sort.measure.as_str())
            .ok_or_else(|| DaxError::Undefined {
                name: calc.name.clone(),
                reference: sort.measure.clone(),
            })?;
        if !calc.partition_by.is_empty() {
            guards.push((
                partition_sort_condition(calc, h, sort.ties.is_some(), calc_input),
                sort_refusal(sort),
            ));
            continue;
        }
        let var = format!("__sortable{}", guards.len() + 1);
        let _ = writeln!(
            define,
            "    VAR {var} =\n        COUNTROWS(FILTER(__result, NOT ISBLANK([{h}]))) = COUNTROWS(__result)\n            && COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v\", [{h}]))) = COUNTROWS(__result)"
        );
        let blank_free = format!("__sortableBlankFree{}", guards.len() + 1);
        // A function of the rows before the current one (its position, or a running sum) has
        // one value at a row whose sort value is unique, however the other ties are broken:
        // such a row is refused only when it ties. Ties among rows that are not returned (a
        // Top N's tail) then do not refuse the query.
        let positional = order_only_to_here(calc);
        if positional || sort.ties.is_some() {
            let _ = writeln!(
                define,
                "    VAR {blank_free} =\n        COUNTROWS(FILTER(__result, NOT ISBLANK([{h}]))) = COUNTROWS(__result)"
            );
        }
        let unique_here = format!(
            "{blank_free} && (VAR __v = [{h}] RETURN COUNTROWS(FILTER(__result, [{h}] = __v)) = 1)"
        );
        // Ties in the addressing's order, where Tableau's is established: the order is then
        // exact once no value is null and no tied mark has a null member of the addressing,
        // whose place among the others is not established.
        let ordered = sort.ties.map(|_| {
            let mut ordered = blank_free.clone();
            for column in &calc.order_by {
                let _ = write!(
                    ordered,
                    " && ISEMPTY(FILTER(__result, ISBLANK({}) && (VAR __v = [{h}] RETURN COUNTROWS(FILTER(__result, [{h}] = __v)) > 1)))",
                    column_ref(column)
                );
            }
            ordered
        });
        let condition = match (positional, ordered) {
            (true, Some(ordered)) => {
                format!("IF({var}, TRUE(), ({unique_here}) || ({ordered}))")
            }
            (true, None) => format!("IF({var}, TRUE(), {unique_here})"),
            (false, Some(ordered)) => ordered,
            (false, None) => var,
        };
        guards.push((condition, sort_refusal(sort)));
    }
    let mut ranks: Vec<&ColumnRef> = Vec::new();
    for rank in text_null_ranks(plan) {
        if !ranks.contains(&rank) {
            ranks.push(rank);
        }
    }
    for rank in ranks {
        if multi {
            return Err(DaxError::Unsupported {
                name: column_ref(rank),
                key: "a text order by rank over panes at different grains".to_owned(),
            });
        }
        guards.push((
            format!(
                "ISEMPTY(FILTER({calc_input}, ISBLANK({})))",
                column_ref(rank)
            ),
            rank_refusal(rank),
        ));
    }
    for calc in plan.table_calcs.iter().filter(|c| !c.aliased.is_empty()) {
        if multi {
            return Err(DaxError::Unsupported {
                name: calc.name.clone(),
                key: "a check of an alias order over panes at different grains".to_owned(),
            });
        }
        guards.push((alias_order_guard(calc), ALIAS_ORDER_REFUSAL));
    }
    for calc in completed_domains(plan) {
        if multi {
            return Err(DaxError::Unsupported {
                name: calc.name.clone(),
                key: "a check of a completed domain over panes at different grains".to_owned(),
            });
        }
        let var = format!("__completed{}", guards.len() + 1);
        completed_domain_guard(plan, calc, &computed, calc_input, &var, &mut define)?;
        guards.push((var, DOMAIN_COMPLETION_REFUSAL));
    }
    for (k, flag) in plan.undecided_extremes.iter().enumerate() {
        let var = format!("__decided{}", k + 1);
        let _ = writeln!(
            define,
            "    VAR {var} =\n        ISEMPTY(FILTER(ALL({c}), {c}))",
            c = column_ref(flag)
        );
        guards.push((var, TEXT_EXTREME_REFUSAL));
    }
    if !guards.is_empty() {
        let mut check = "TRUE()".to_owned();
        for (condition, message) in guards.iter().rev() {
            check = format!("IF({condition}, {check}, ERROR({}))", string(message));
        }
        let _ = writeln!(
            define,
            "    VAR __guarded =\n        FILTER(\n            {source},\n            {check}\n        )"
        );
        source = "__guarded".to_owned();
    }

    // The grains whose rows leave a column null: a grain that groups by the column for another
    // field, or whose panes do not draw the parameter the column shows.
    let blank_where_absent = |column: &str, slot: String| -> String {
        let absent: Vec<String> = plan
            .grains
            .iter()
            .enumerate()
            .filter(|(_, g)| g.absent.iter().any(|a| a == column))
            .map(|(k, _)| (k + 1).to_string())
            .collect();
        match absent.as_slice() {
            [] => slot,
            [one] => format!("IF([@grain] = {one}, BLANK(), {slot})"),
            _ => format!("IF([@grain] IN {{{}}}, BLANK(), {slot})", absent.join(", ")),
        }
    };
    let read = |column: &str, source: &ResultSource| -> Result<String, DaxError> {
        let (helpers, name) = match source {
            ResultSource::GroupBy { column: c } if !multi => {
                return Ok(match computed.get(c) {
                    Some(h) => format!("[{h}]"),
                    None => column_ref(c),
                });
            }
            ResultSource::GroupBy { column: c } => {
                let k = plan.group_by.iter().position(|g| g == c).ok_or_else(|| {
                    DaxError::Undefined {
                        name: column.to_owned(),
                        reference: column_ref(c),
                    }
                })?;
                // On the integer code of a true-or-false column: a blank in a true-or-false
                // `IF` reads back as false.
                let slot = blank_where_absent(column, format!("[@g{}]", k + 1));
                return Ok(if coded.columns.contains(&c) {
                    boolean_of("__k", &slot, swapped)
                } else {
                    slot
                });
            }
            ResultSource::Measure { name } => (&helper, name),
            ResultSource::TableCalc { name } => (&calc_helper, name),
            ResultSource::Grain if multi => return Ok("[@grain]".to_owned()),
            // Layers of Measure Names: each grain's rows hold its name.
            ResultSource::MeasureNames if multi && layered(plan) => {
                let names: Vec<&str> = plan
                    .grains
                    .iter()
                    .filter_map(|g| g.measure_names.as_deref())
                    .collect();
                return Ok(switch("[@grain]", &names));
            }
            // Layers some of which Measure Names names: an unnamed layer's rows hold none.
            ResultSource::MeasureNames if multi && measure_layers(plan) => {
                let cases: Vec<String> = plan
                    .grains
                    .iter()
                    .enumerate()
                    .filter_map(|(k, g)| {
                        g.measure_names
                            .as_deref()
                            .map(|n| format!("{}, {}", k + 1, string(n)))
                    })
                    .collect();
                return Ok(if cases.is_empty() {
                    typed_blank(ScalarType::String, column)?
                } else {
                    format!("SWITCH([@grain], {})", cases.join(", "))
                });
            }
            ResultSource::MeasureNames
            | ResultSource::MeasureValues { .. }
            | ResultSource::Grain => {
                return Err(DaxError::Misplaced {
                    name: column.to_owned(),
                    node: "Measure Names, Measure Values or the grain",
                });
            }
            ResultSource::Parameter {
                parameter, value, ..
            } => {
                let slot = slot(parameter, value, column)?;
                return Ok(if multi {
                    blank_where_absent(column, slot)
                } else {
                    slot
                });
            }
        };
        let h = helpers
            .get(name.as_str())
            .ok_or_else(|| DaxError::Undefined {
                name: column.to_owned(),
                reference: name.clone(),
            })?;
        if matches!(source, ResultSource::Measure { .. }) && coded.measures.contains(&name.as_str())
        {
            return Ok(boolean_of("__k", &format!("[{h}]"), swapped));
        }
        Ok(format!("[{h}]"))
    };
    let members = measure_values_members(plan)?;
    let mut order = Vec::new();
    for column in &plan.result {
        if column.source == ResultSource::Grain {
            order.push(format!("[{}]", escape_name(&column.name)));
        }
    }
    for column in &plan.result {
        if matches!(
            column.source,
            ResultSource::GroupBy { .. } | ResultSource::MeasureNames
        ) {
            order.push(format!("[{}]", escape_name(&column.name)));
        }
    }
    // Without Measure Values or copies there is one selection; with them, one per copy and
    // member, unioned. Across grains, a member's rows are those of the grains that draw it.
    let copy_numbers: Vec<Option<usize>> = if copies {
        (1..=plan.grains.len()).map(Some).collect()
    } else {
        vec![None]
    };
    // In a view of layers, the members are the rows of the layer that draws Measure Values,
    // on which a measure is empty unless that layer draws it.
    let values_grain = plan
        .grains
        .iter()
        .position(|g| g.measure_values)
        .map(|k| k + 1);
    // The layer of Measure Values holds, beside the members, the measures it draws: those it
    // computes that are not listed as absent from it.
    let values_shows = |column: &ResultColumn| -> bool {
        let name = match &column.source {
            ResultSource::Measure { name } | ResultSource::TableCalc { name } => name,
            _ => return false,
        };
        values_grain.is_some_and(|v| {
            let g = &plan.grains[v - 1];
            g.measures.contains(name) && !g.absent.contains(&column.name)
        })
    };
    let mut selections = Vec::new();
    // Layers that share their table calculations: one selection per layer from the one
    // grouping, each holding its name and what it shows; the layer of Measure Values, one per
    // member.
    if shared {
        for (k, grain) in plan.grains.iter().enumerate() {
            let shows = |name: &str| grain.measures.iter().any(|m| m == name);
            let layer_members: Vec<Option<&MeasureValuesMember>> =
                match (grain.measure_values, members) {
                    (true, Some(m)) => m.iter().map(Some).collect(),
                    _ => vec![None],
                };
            for member in layer_members {
                let mut select = Vec::new();
                for column in &plan.result {
                    let value = match (&column.source, member) {
                        (ResultSource::Grain, _) => (k + 1).to_string(),
                        (ResultSource::MeasureNames, Some(m)) => string(&m.name),
                        (ResultSource::MeasureValues { .. }, Some(m)) => {
                            read(&column.name, &m.source)?
                        }
                        (ResultSource::MeasureValues { .. }, None) => {
                            typed_blank(column.value_type, &column.name)?
                        }
                        (ResultSource::MeasureNames, None) => match &grain.measure_names {
                            Some(name) => string(name),
                            None => typed_blank(ScalarType::String, &column.name)?,
                        },
                        (ResultSource::Measure { name } | ResultSource::TableCalc { name }, _)
                            if !shows(name) =>
                        {
                            typed_blank(column.value_type, &column.name)?
                        }
                        _ if grain.absent.contains(&column.name) => {
                            typed_blank(column.value_type, &column.name)?
                        }
                        (other, _) => read(&column.name, other)?,
                    };
                    select.push(format!("{}, {value}", string(&column.name)));
                }
                selections.push((source.clone(), select));
            }
        }
    }
    let copy_numbers = if shared { Vec::new() } else { copy_numbers };
    for copy in copy_numbers {
        for member in members.map_or(vec![None], |m| m.iter().map(Some).collect()) {
            let mut select = Vec::new();
            for column in &plan.result {
                let value = match (&column.source, member, copy) {
                    (ResultSource::Grain, _, Some(k)) => k.to_string(),
                    (ResultSource::MeasureNames, Some(m), _) => string(&m.name),
                    (ResultSource::MeasureValues { .. }, Some(m), _) => {
                        read(&column.name, &m.source)?
                    }
                    (ResultSource::Measure { .. } | ResultSource::TableCalc { .. }, Some(_), _)
                        if values_grain.is_some() && !values_shows(column) =>
                    {
                        typed_blank(column.value_type, &column.name)?
                    }
                    (other, _, _) => read(&column.name, other)?,
                };
                select.push(format!("{}, {value}", string(&column.name)));
            }
            let from = match (member, values_grain) {
                (Some(_), Some(v)) => format!("FILTER({source}, [@grain] = {v})"),
                (Some(m), None) if multi => member_rows(plan, m, &source)?,
                _ => source.clone(),
            };
            selections.push((from, select));
        }
    }
    // Across grains, the rows of a grain that draws no member hold no Measure Names; in a view
    // of layers, the other layers' rows hold no Measure Values and their own Measure Names.
    if let (Some(members), true) = (members, multi) {
        let bare = match values_grain {
            Some(v) => (1..=plan.grains.len())
                .filter(|k| *k != v)
                .map(|k| k.to_string())
                .collect(),
            None => bare_grains(plan, members),
        };
        if !bare.is_empty() {
            let mut select = Vec::new();
            for column in &plan.result {
                let value = match &column.source {
                    ResultSource::MeasureNames if values_grain.is_some() => {
                        read(&column.name, &column.source)?
                    }
                    ResultSource::MeasureNames | ResultSource::MeasureValues { .. } => {
                        typed_blank(column.value_type, &column.name)?
                    }
                    other => read(&column.name, other)?,
                };
                select.push(format!("{}, {value}", string(&column.name)));
            }
            selections.push((
                format!("FILTER({source}, [@grain] IN {{{}}})", bare.join(", ")),
                select,
            ));
        }
    }
    let mut out = String::from("DEFINE\n");
    out.push_str(&define);
    let wired = plan
        .measure_names
        .as_ref()
        .and_then(|filter| filter.wiring.input().map(|(input, _)| (filter, input)));
    if wired.is_some() && members.is_none() {
        return Err(DaxError::Template {
            reason: "a Measure Names input has no unpivoted result".to_owned(),
        });
    }
    if members.is_none() && !copies && !shared {
        let select: Vec<String> = selections.into_iter().flat_map(|(_, s)| s).collect();
        let _ = write!(
            out,
            "EVALUATE\n    SELECTCOLUMNS(\n        {source},\n        {}\n    )\n",
            select.join(",\n        ")
        );
    } else {
        let indent = if selections.len() == 1 { "" } else { "    " };
        let parts: Vec<String> = selections
            .iter()
            .map(|(from, select)| measure_names_arm(from, select, indent))
            .collect();
        // A union of one is its argument: Fabric refuses `UNION` with a single table.
        let union = match parts.as_slice() {
            [part] => part.clone(),
            _ => format!("UNION(\n        {}\n    )", parts.join(",\n        ")),
        };
        if let Some((filter, input)) = wired
            && deviation != Some(Deviation::MeasureNamesUnfiltered)
        {
            let form = SlotForm::MemberCondition {
                column: filter.column.clone(),
                members: filter.member_ids(),
            };
            let slot = filter_slot(&input.id, &form)?;
            let selected = group(&input.id, false, &slot)?;
            let all = group(&input.id, true, "TRUE()")?;
            let union = union.replace('\n', "\n    ");
            let _ = write!(
                out,
                "EVALUATE\n    FILTER(\n        {union},\n        {selected}{all}\n    )\n"
            );
        } else {
            let _ = write!(out, "EVALUATE\n    {union}\n");
        }
    }
    if !order.is_empty() {
        let _ = writeln!(out, "ORDER BY {}", order.join(", "));
    }
    Ok(out)
}

/// One result selection of a Measure Values union.
fn measure_names_arm(from: &str, select: &[String], indent: &str) -> String {
    format!(
        "SELECTCOLUMNS(\n        {indent}{from},\n        {indent}{}\n    {indent})",
        select.join(&format!(",\n        {indent}"))
    )
}

/// The error a guarded query raises when a full range would add rows (see `full_range_guard`).
const FULL_RANGE_REFUSAL: &str = "the view shows missing values, and its full range adds rows \
                                  that this query does not reproduce";

/// The error a guarded query raises when a custom sort's measure ties or is null, so the order
/// would be Tableau's tie-breaking, which is not established.
const SORT_REFUSAL: &str = "a table calculation is sorted by a measure whose values tie or are \
                            null, and the order of those marks is not established";

/// The error of a sort whose ties are ordered ([`rfm_ir::plan::AddressingSort::ties`]): a null
/// value, or a null member of the addressing's text among tied marks.
const SORT_NULL_REFUSAL: &str = "a table calculation is sorted by a measure with a null value, \
                                 or marks with the same value include a null member, and the \
                                 order of those marks is not established";

/// The error `STR` of a real raises when the real does not hold a whole number below 10^15,
/// which only a state the plan does not serve, or a column whose values have changed since its
/// statistics were counted, can give it (`STR (whole real)`). Spark's form raises the same text;
/// it holds no quote.
pub(crate) const WHOLE_STR_REFUSAL: &str = "STR of a real that is not a whole number";

const TEXT_NULL_REFUSAL: &str = "a table calculation runs along text with a null member, and \
                                 the position Tableau gives it is not established";

fn order_only_to_here(calc: &TableCalcPlan) -> bool {
    matches!(
        calc.function,
        TableCalcFunction::Index
            | TableCalcFunction::First
            | TableCalcFunction::Last
            | TableCalcFunction::Size
            | TableCalcFunction::RunningSum
    )
}

fn partition_sort_condition(
    calc: &TableCalcPlan,
    h: &str,
    ties_ordered: bool,
    input: &str,
) -> String {
    let mut vars = String::new();
    let mut matches = Vec::new();
    for (i, c) in calc.partition_by.iter().enumerate() {
        let column = column_ref(c);
        let _ = write!(vars, "VAR __p{i} = {column} ");
        matches.push(format!("{column} == __p{i}"));
    }
    let _ = write!(
        vars,
        "VAR __part = FILTER({input}, {}) \
         VAR __v = [{h}] \
         RETURN ISEMPTY(FILTER(__part, ISBLANK([{h}]))) && ",
        matches.join(" && ")
    );
    let unique_here = format!("COUNTROWS(FILTER(__part, [{h}] == __v)) = 1");
    let positional = order_only_to_here(calc);
    if ties_ordered {
        let ordered = calc
            .order_by
            .iter()
            .map(|column| {
                format!(
                    "ISEMPTY(FILTER(__part, ISBLANK({}) && (VAR __tie = [{h}] RETURN \
                     COUNTROWS(FILTER(__part, [{h}] == __tie)) > 1)))",
                    column_ref(column)
                )
            })
            .collect::<Vec<_>>()
            .join(" && ");
        if positional {
            let _ = write!(vars, "(({unique_here}) || ({ordered}))");
        } else {
            vars.push_str(&ordered);
        }
    } else if positional {
        vars.push_str(&unique_here);
    } else {
        let _ = write!(
            vars,
            "COUNTROWS(DISTINCT(SELECTCOLUMNS(__part, \"@v\", [{h}]))) = COUNTROWS(__part)"
        );
    }
    format!("({vars})")
}

const MANUAL_RANK_REFUSAL: &str = "a table calculation runs along a member outside its manual \
                                    sort list, and the position Tableau gives it is not established";

fn rank_refusal(rank: &ColumnRef) -> &'static str {
    if rank.table.is_empty() {
        MANUAL_RANK_REFUSAL
    } else {
        TEXT_NULL_REFUSAL
    }
}

fn manual_rank(rank: &ManualRank, plan: &QueryPlan) -> Result<String, DaxError> {
    if !plan.group_by.contains(&rank.column)
        || plan
            .computed_dimensions
            .iter()
            .any(|d| d.column == rank.column)
    {
        return Err(DaxError::Misplaced {
            name: rank.name.clone(),
            node: "a manual rank of a column the query does not group by",
        });
    }
    let column = column_ref(&rank.column);
    let mut cases = Vec::new();
    let mut null = "BLANK()".to_owned();
    for (i, member) in rank.members.iter().enumerate() {
        if *member == Literal::Null {
            if null == "BLANK()" {
                null = (i + 1).to_string();
            }
        } else {
            cases.push(format!("{}, {}", literal(member, &rank.name)?, i + 1));
        }
    }
    let value = if cases.is_empty() {
        format!("IF(ISBLANK({column}), {null}, BLANK())")
    } else {
        format!(
            "IF(ISBLANK({column}), {null}, SWITCH({column}, {}, BLANK()))",
            cases.join(", ")
        )
    };
    Ok(format!("{}, {value}", string(&rank.name)))
}

/// The error a query raises when a FIXED `MIN` or `MAX` of text it reads has a partition of
/// more than one value ([`rfm_ir::plan::QueryPlan::undecided_extremes`]).
const TEXT_EXTREME_REFUSAL: &str = "a FIXED MIN or MAX of text has a partition of more than one \
                                    value, and which of them Tableau's collation puts first is \
                                    not established";

/// The error a query raises when Tableau would pad a line or area chart the query does not pad,
/// with a row the result lacks ([`rfm_ir::plan::QueryPlan::dense_along`]).
const AREA_PADDING_REFUSAL: &str = "a line or area chart's series lack a value of the axis or \
                                    header that Tableau pads with a null mark, where the padding \
                                    is not planned";

/// The error a query raises when two marks of different members show the same text, which a
/// rank of the alias text cannot order ([`rfm_ir::plan::TableCalcPlan::aliased`]).
const ALIAS_ORDER_REFUSAL: &str = "a table calculation runs along members shown by aliases, \
                                   and two of its marks show the same text, whose order \
                                   Tableau gives them is not established";

/// The error a query raises when Tableau would complete the domain of a table calculation that
/// depends on positions with rows the result lacks ([`rfm_ir::plan::TableCalcPlan::completed`]).
const DOMAIN_COMPLETION_REFUSAL: &str = "a table calculation that depends on positions runs \
                                         over a domain Tableau completes, and the result lacks \
                                         a combination of its members, which Tableau adds as \
                                         a mark with no data";

/// The calculations whose completed domain the query checks, one per distinct domain.
fn completed_domains(plan: &QueryPlan) -> Vec<&TableCalcPlan> {
    let mut out: Vec<&TableCalcPlan> = Vec::new();
    for calc in plan.table_calcs.iter().filter(|c| !c.completed.is_empty()) {
        if !out.iter().any(|o| o.completed == calc.completed) {
            out.push(calc);
        }
    }
    out
}

/// Defines `var`: whether completing the domain of `calc` adds no row to `input`
/// ([`GuardKind::DomainCompletion`]). It holds when the combinations of the completed columns'
/// values in the result are as many as the product of each column's values, so every
/// combination already has its row, whichever of them Tableau crosses.
fn completed_domain_guard(
    plan: &QueryPlan,
    calc: &TableCalcPlan,
    computed: &BTreeMap<&ColumnRef, String>,
    input: &str,
    var: &str,
    define: &mut String,
) -> Result<(), DaxError> {
    if let Some(c) = calc.completed.iter().find(|c| !plan.group_by.contains(c)) {
        return Err(DaxError::Undefined {
            name: calc.name.clone(),
            reference: column_ref(c),
        });
    }
    let column = |c: &ColumnRef| match computed.get(c) {
        Some(h) => format!("[{h}]"),
        None => column_ref(c),
    };
    let selected: Vec<String> = calc
        .completed
        .iter()
        .enumerate()
        .map(|(k, c)| format!("\"@v{}\", {}", k + 1, column(c)))
        .collect();
    let each: Vec<String> = calc
        .completed
        .iter()
        .map(|c| {
            format!(
                "COUNTROWS(DISTINCT(SELECTCOLUMNS({input}, \"@v\", {})))",
                column(c)
            )
        })
        .collect();
    let _ = writeln!(
        define,
        "    VAR {var} =\n        COUNTROWS(DISTINCT(SELECTCOLUMNS({input}, {}))) = {}",
        selected.join(", "),
        each.join("\n            * ")
    );
    Ok(())
}

/// The condition that the alias ranks of `calc` order its marks ([`GuardKind::AliasOrder`]):
/// no two marks of different members of an aliased column share its alias rank.
fn alias_order_guard(calc: &TableCalcPlan) -> String {
    calc.aliased
        .iter()
        .map(|aliased| {
            let (c, r) = (column_ref(&aliased.column), column_ref(&aliased.rank));
            format!(
                "COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@r\", {r}, \"@v\", {c}))) = \
                 COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@r\", {r})))"
            )
        })
        .collect::<Vec<_>>()
        .join(" && ")
}
/// The error a sort's guard raises.
fn sort_refusal(sort: &rfm_ir::plan::AddressingSort) -> &'static str {
    if sort.ties.is_some() {
        SORT_NULL_REFUSAL
    } else {
        SORT_REFUSAL
    }
}

/// The rank columns whose null member refuses the query: those of every calculation without a
/// custom sort. A sort's guard refuses its ties, or, where it orders them, a null member among
/// them, and the place of a null member elsewhere follows the sort's value.
fn text_null_ranks(plan: &QueryPlan) -> impl Iterator<Item = &ColumnRef> {
    plan.table_calcs
        .iter()
        .filter(|c| c.sort.is_none())
        .flat_map(|c| &c.ranks)
}

/// The guards a query's text carries, in the order the query checks them: the guard of the
/// runs of text compared by rank, then the full-range guard when the view shows missing values,
/// then the padding guard of an area chart the query does not pad,
/// then one per table calculation with a custom sort, then one per rank column a calculation
/// orders by, then one per calculation along members shown by aliases, then one per completed
/// domain of a calculation that depends on positions, then one per flag of a
/// FIXED `MIN` or `MAX` of text the query reads. Each guard's message is the text of the error
/// the query raises.
#[must_use]
pub fn runtime_guards(plan: &QueryPlan) -> Vec<RuntimeGuard> {
    let mut guards = Vec::new();
    let runs: Vec<String> = plan
        .filters
        .iter()
        .filter(|f| f.order.is_some())
        .map(|f| format!("{}[{}]", f.column.table, f.column.column))
        .collect();
    if !runs.is_empty() {
        guards.push(RuntimeGuard {
            kind: GuardKind::TextRunEnd,
            subject: runs.join(", "),
            message: TEXT_RUN_REFUSAL.to_owned(),
        });
    }
    if !plan.full_ranges.is_empty() {
        guards.push(RuntimeGuard {
            kind: GuardKind::FullRange,
            subject: plan
                .full_ranges
                .iter()
                .map(|r| format!("{}[{}]", r.column.table, r.column.column))
                .collect::<Vec<_>>()
                .join(", "),
            message: FULL_RANGE_REFUSAL.to_owned(),
        });
    }
    if !plan.dense_along.is_empty() {
        guards.push(RuntimeGuard {
            kind: GuardKind::AreaPadding,
            subject: plan
                .dense_along
                .iter()
                .map(|c| format!("{}[{}]", c.table, c.column))
                .collect::<Vec<_>>()
                .join(", "),
            message: AREA_PADDING_REFUSAL.to_owned(),
        });
    }
    for calc in &plan.table_calcs {
        let Some(sort) = &calc.sort else {
            continue;
        };
        guards.push(RuntimeGuard {
            kind: GuardKind::CalcSortTies,
            subject: calc.name.clone(),
            message: sort_refusal(sort).to_owned(),
        });
    }
    let mut ranks: Vec<&ColumnRef> = Vec::new();
    for rank in text_null_ranks(plan) {
        if !ranks.contains(&rank) {
            ranks.push(rank);
        }
    }
    for rank in ranks {
        guards.push(RuntimeGuard {
            kind: GuardKind::TextRankNull,
            subject: column_ref(rank),
            message: rank_refusal(rank).to_owned(),
        });
    }
    for calc in plan.table_calcs.iter().filter(|c| !c.aliased.is_empty()) {
        guards.push(RuntimeGuard {
            kind: GuardKind::AliasOrder,
            subject: calc.name.clone(),
            message: ALIAS_ORDER_REFUSAL.to_owned(),
        });
    }
    for calc in completed_domains(plan) {
        guards.push(RuntimeGuard {
            kind: GuardKind::DomainCompletion,
            subject: calc.name.clone(),
            message: DOMAIN_COMPLETION_REFUSAL.to_owned(),
        });
    }
    for flag in &plan.undecided_extremes {
        guards.push(RuntimeGuard {
            kind: GuardKind::TextExtremeUndecided,
            subject: column_ref(flag),
            message: TEXT_EXTREME_REFUSAL.to_owned(),
        });
    }
    guards
}
/// Defines `__complete`: whether showing missing values adds no row to `__result`. It holds
/// when every member of each guarded range is present and the rows are every combination of
/// the grouping columns' values, so no member is missing in any part of the view, however
/// Tableau bounds and crosses the range. The query refuses otherwise rather than guess.
fn full_range_guard(
    plan: &QueryPlan,
    computed: &BTreeMap<&ColumnRef, String>,
    define: &mut String,
) -> Result<(), DaxError> {
    let column = |c: &ColumnRef| match computed.get(c) {
        Some(h) => format!("[{h}]"),
        None => column_ref(c),
    };
    let values = |c: &ColumnRef| {
        format!(
            "COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, \"@v\", {})))",
            column(c)
        )
    };
    let mut checks = Vec::new();
    let cross: Vec<String> = plan.group_by.iter().map(values).collect();
    if !cross.is_empty() {
        checks.push(format!(
            "COUNTROWS(__result) = {}",
            cross.join("\n                * ")
        ));
    }
    for range in &plan.full_ranges {
        if !plan.group_by.contains(&range.column) {
            return Err(DaxError::Undefined {
                name: "full range".to_owned(),
                reference: column_ref(&range.column),
            });
        }
        checks.push(format!(
            "COUNTROWS(FILTER(DISTINCT(SELECTCOLUMNS(__result, \"@v\", {})), [@v] >= {} && [@v] <= {})) = {}",
            column(&range.column),
            range.first,
            range.last,
            range.last - range.first + 1
        ));
    }
    let _ = writeln!(
        define,
        "    VAR __complete =\n        {}",
        checks.join("\n            && ")
    );
    Ok(())
}

/// Defines `__dense`: whether padding `__result` along `QueryPlan::dense_along` would add no
/// row. It holds when the rows are as many as the distinct values of the axis times the
/// distinct combinations of the other grouping columns' values, since the result has one row
/// per group: then every pairing has its row.
fn dense_guard(
    plan: &QueryPlan,
    computed: &BTreeMap<&ColumnRef, String>,
    define: &mut String,
) -> Result<(), DaxError> {
    if let Some(c) = plan.dense_along.iter().find(|c| !plan.group_by.contains(c)) {
        return Err(DaxError::Undefined {
            name: "area padding".to_owned(),
            reference: column_ref(c),
        });
    }
    let distinct = |columns: Vec<&ColumnRef>| {
        let selected: Vec<String> = columns
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let column = match computed.get(c) {
                    Some(h) => format!("[{h}]"),
                    None => column_ref(c),
                };
                format!("\"@v{}\", {column}", k + 1)
            })
            .collect();
        format!(
            "COUNTROWS(DISTINCT(SELECTCOLUMNS(__result, {})))",
            selected.join(", ")
        )
    };
    let along: Vec<&ColumnRef> = plan.dense_along.iter().collect();
    let others: Vec<&ColumnRef> = plan
        .group_by
        .iter()
        .filter(|c| !plan.dense_along.contains(c))
        .collect();
    if others.is_empty() {
        return Err(DaxError::Misplaced {
            name: "area padding".to_owned(),
            node: "padding along every grouping column",
        });
    }
    let _ = writeln!(
        define,
        "    VAR __dense =\n        COUNTROWS(__result) = {}\n            * {}",
        distinct(along),
        distinct(others)
    );
    Ok(())
}

/// Defines `__result` as `__unpadded` padded along `QueryPlan::padded_along`: every value the
/// padded columns hold in it, crossed with every combination of the other grouping columns'
/// values in it, joined to its row where it has one and with null measures where it does not.
/// The columns are bare references, so the join matches them by lineage, a blank as a value.
fn padding(plan: &QueryPlan, define: &mut String) -> Result<(), DaxError> {
    if let Some(c) = plan
        .padded_along
        .iter()
        .find(|c| !plan.group_by.contains(c))
    {
        return Err(DaxError::Undefined {
            name: "area padding".to_owned(),
            reference: column_ref(c),
        });
    }
    let along: Vec<String> = plan.padded_along.iter().map(column_ref).collect();
    let others: Vec<String> = plan
        .group_by
        .iter()
        .filter(|c| !plan.padded_along.contains(c))
        .map(column_ref)
        .collect();
    if others.is_empty() {
        return Err(DaxError::Misplaced {
            name: "area padding".to_owned(),
            node: "padding along every grouping column",
        });
    }
    let _ = writeln!(
        define,
        "    VAR __result =\n        NATURALLEFTOUTERJOIN(\n            CROSSJOIN(\n                DISTINCT(SELECTCOLUMNS(__unpadded, {})),\n                DISTINCT(SELECTCOLUMNS(__unpadded, {}))\n            ),\n            __unpadded\n        )",
        along.join(", "),
        others.join(", ")
    );
    Ok(())
}

/// Defines `__result` as the union of one grouped table per grain of the plan: each grain is
/// grouped by its own columns, and the columns and measures it does not have are blank. The
/// group-by columns are named `@g` and their position, because a union keeps no lineage. A
/// computed dimension that reads no column (`computed`, rule P7) is one value under the state:
/// a grain that groups by it is grouped once per row of `__combos`, which every grain reads, as
/// within one grain.
fn grains(
    plan: &QueryPlan,
    table: &str,
    filter_vars: &[Item],
    helper: &BTreeMap<&str, String>,
    computed: &BTreeMap<&ColumnRef, String>,
    rows_guard: bool,
    define: &mut String,
) -> Result<(), DaxError> {
    let coded = Coded::of(plan);
    // The measures that only compute another on some grain: no column of the union.
    let computing: BTreeSet<&str> = plan
        .grains
        .iter()
        .flat_map(|g| g.computed_by.values().map(String::as_str))
        .collect();
    let mut parts = Vec::new();
    for (k, grain) in plan.grains.iter().enumerate() {
        let var = format!("__grain{}", k + 1);
        let mut args: Vec<Item> = grain
            .group_by
            .iter()
            .filter(|c| !computed.contains_key(c))
            .map(|c| Item::always(column_ref(c)))
            .collect();
        args.extend(filter_vars.iter().cloned());
        let mut values = 0;
        if plan.row_existence.rule == ExistenceRule::Rows {
            args.push(Item::always(format!(
                "{}, COUNTROWS({table})",
                string(&plan.row_existence.column)
            )));
            values += 1;
        }
        for m in &plan.measures {
            if grain.measures.contains(&m.name) {
                let h = helper.get(m.name.as_str()).cloned().unwrap_or_default();
                // On this grain the result measure's value is another measure's, under its name.
                let by = grain.computed_by.get(&m.name).unwrap_or(&m.name);
                args.push(Item::always(format!(
                    "{}, [{}]",
                    string(&h),
                    escape_name(by)
                )));
                values += 1;
            }
        }
        if values == 0 {
            return Err(DaxError::Misplaced {
                name: var,
                node: "a grain with nothing to compute",
            });
        }
        let summarized = format!(
            "SUMMARIZECOLUMNS(\n            {}\n        )",
            join(&args, ",\n            ")?
        );
        let grouped = if rows_guard {
            // A measure that reads no row would keep a group that has none (rule M1).
            format!(
                "FILTER(\n            {},\n            NOT ISBLANK([{}])\n        )",
                summarized.replace('\n', "\n    "),
                plan.row_existence.column
            )
        } else {
            summarized
        };
        let grouped = if grain.group_by.iter().any(|c| computed.contains_key(c)) {
            computed_grouping(plan, computed, &grouped)
        } else {
            grouped
        };
        let _ = writeln!(define, "    VAR {var} =\n        {grouped}");
        let mut select = vec![format!("\"@grain\", {}", k + 1)];
        for (i, column) in plan.group_by.iter().enumerate() {
            let own = match computed.get(column) {
                Some(h) => format!("[{h}]"),
                None => column_ref(column),
            };
            let value = if coded.columns.contains(&column) {
                if grain.group_by.contains(column) {
                    boolean_code("__k", &own, true)
                } else {
                    "CONVERT(BLANK(), INTEGER)".to_owned()
                }
            } else if grain.group_by.contains(column) {
                own
            } else {
                let value_type = plan
                    .result
                    .iter()
                    .find(
                        |c| matches!(&c.source, ResultSource::GroupBy { column: g } if g == column),
                    )
                    .map(|c| c.value_type)
                    .ok_or_else(|| DaxError::Unsupported {
                        name: column_ref(column),
                        key: "a blank of a grouping column that is not in the result".to_owned(),
                    })?;
                typed_blank(value_type, &column_ref(column))?
            };
            select.push(format!("\"@g{}\", {value}", i + 1));
        }
        if plan.row_existence.rule == ExistenceRule::Rows {
            let rows = string(&plan.row_existence.column);
            select.push(format!(
                "{rows}, [{}]",
                escape_name(&plan.row_existence.column)
            ));
        }
        for m in &plan.measures {
            if computing.contains(m.name.as_str()) {
                continue;
            }
            let h = helper.get(m.name.as_str()).cloned().unwrap_or_default();
            let value = if coded.measures.contains(&m.name.as_str()) {
                if grain.measures.contains(&m.name) {
                    boolean_code("__k", &format!("[{h}]"), m.expr.nullable)
                } else {
                    "CONVERT(BLANK(), INTEGER)".to_owned()
                }
            } else if grain.measures.contains(&m.name) {
                format!("[{h}]")
            } else {
                typed_blank(m.expr.value_type, &m.name)?
            };
            select.push(format!("{}, {value}", string(&h)));
        }
        parts.push((var, select));
    }
    let union = match parts.as_slice() {
        [(var, select)] => format!(
            "SELECTCOLUMNS(\n            {var},\n            {}\n        )",
            select.join(",\n            ")
        ),
        _ => {
            let parts: Vec<String> = parts
                .iter()
                .map(|(var, select)| {
                    format!(
                        "SELECTCOLUMNS(\n                {var},\n                {}\n            )",
                        select.join(",\n                ")
                    )
                })
                .collect();
            format!(
                "UNION(\n            {}\n        )",
                parts.join(",\n            ")
            )
        }
    };
    let _ = writeln!(define, "    VAR __result =\n        {union}");
    Ok(())
}

/// The blank that pads a column of a union in a branch that does not have it: a blank of the
/// column's type (`CONVERT(BLANK(), T)`), which keeps the column's type and comes back blank. DAX
/// has no blank true-or-false value (a converted blank is false), so none is written: a union of
/// grains carries a boolean as its code ([`Coded`]).
fn typed_blank(value_type: ScalarType, name: &str) -> Result<String, DaxError> {
    let dax = match value_type {
        ScalarType::Integer => "INTEGER",
        ScalarType::Real => "DOUBLE",
        ScalarType::String => "STRING",
        ScalarType::Date | ScalarType::DateTime => "DATETIME",
        ScalarType::Boolean => {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a blank true-or-false value in a union of grains".to_owned(),
            });
        }
    };
    Ok(format!("CONVERT(BLANK(), {dax})"))
}

/// The integer code of a boolean `value`: 1 for true, 0 for false, blank for null. DAX has no
/// blank boolean (a blank branch of a boolean `IF` is false) and its `MINX`, `MAXX`, `CALCULATE`
/// and `UNION` cannot carry one, so a boolean that can be null crosses each as this code. `var`
/// holds the value when it can be null.
fn boolean_code(var: &str, value: &str, nullable: bool) -> String {
    if nullable {
        format!("(VAR {var} = {value} RETURN IF(ISBLANK({var}), BLANK(), IF({var}, 1, 0)))")
    } else {
        format!("IF({value}, 1, 0)")
    }
}

/// The boolean of a [`boolean_code`]: true for 1, false for 0, and blank for a blank code, as a
/// table of one boolean column and at most one row, which converts to a scalar that is blank
/// when the table is empty. `swapped` reads 0 as true and 1 as false: only under
/// [`Deviation::BooleanGrainCodeSwapped`].
fn boolean_of(var: &str, code: &str, swapped: bool) -> String {
    let truth = if swapped { 0 } else { 1 };
    format!("(VAR {var} = {code} RETURN FILTER({{{var} = {truth}}}, NOT(ISBLANK({var}))))")
}

/// The boolean grouping columns and measures of a union of grains that some grain does not
/// have. Their rows in that grain are null, and DAX has no blank boolean to fill them with (a
/// converted blank is false), so the union carries each as its [`boolean_code`], padded with an
/// integer blank, and the final projection turns it back with [`boolean_of`]. A boolean every
/// grain has stays as it is.
struct Coded<'p> {
    columns: Vec<&'p ColumnRef>,
    measures: Vec<&'p str>,
}

impl<'p> Coded<'p> {
    fn of(plan: &'p QueryPlan) -> Self {
        let lacking = |has: &dyn Fn(&rfm_ir::plan::GrainSet) -> bool| {
            plan.grains.len() > 1 && plan.grains.iter().any(|g| !has(g))
        };
        let absent_somewhere = |column: &ColumnRef| {
            plan.result.iter().any(|c| {
                matches!(&c.source, ResultSource::GroupBy { column: other } if other == column)
                    && plan.grains.iter().any(|g| g.absent.contains(&c.name))
            })
        };
        let columns = plan
            .result
            .iter()
            .filter_map(|c| match &c.source {
                ResultSource::GroupBy { column }
                    if c.value_type == ScalarType::Boolean
                        && (lacking(&|g| g.group_by.contains(column))
                            || absent_somewhere(column)) =>
                {
                    Some(column)
                }
                _ => None,
            })
            .collect();
        let measures = plan
            .measures
            .iter()
            .filter(|m| {
                m.expr.value_type == ScalarType::Boolean
                    && lacking(&|g| g.measures.contains(&m.name))
            })
            .map(|m| m.name.as_str())
            .collect();
        Self { columns, measures }
    }

    fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.measures.is_empty()
    }
}

/// The rows of `source` that hold a Measure Values member, in a query across grains: those of
/// the grains that draw the member's measure (all of `source` when every grain draws it).
fn member_rows(
    plan: &QueryPlan,
    member: &MeasureValuesMember,
    source: &str,
) -> Result<String, DaxError> {
    let ResultSource::Measure { name } = &member.source else {
        return Err(DaxError::Misplaced {
            name: member.name.clone(),
            node: "a table calculation in Measure Values across grains",
        });
    };
    let drawn: Vec<String> = plan
        .grains
        .iter()
        .enumerate()
        .filter(|(_, g)| g.measures.contains(name))
        .map(|(k, _)| (k + 1).to_string())
        .collect();
    if drawn.is_empty() {
        return Err(DaxError::Misplaced {
            name: member.name.clone(),
            node: "a Measure Values member drawn at no grain",
        });
    }
    if drawn.len() == plan.grains.len() {
        return Ok(source.to_owned());
    }
    Ok(format!(
        "FILTER({source}, [@grain] IN {{{}}})",
        drawn.join(", ")
    ))
}

/// The grains, by 1-based position, that draw none of the Measure Values members.
fn bare_grains(plan: &QueryPlan, members: &[MeasureValuesMember]) -> Vec<String> {
    plan.grains
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            !members.iter().any(|m| {
                matches!(&m.source, ResultSource::Measure { name } if g.measures.contains(name))
            })
        })
        .map(|(k, _)| (k + 1).to_string())
        .collect()
}

/// Whether the plan's grains are the layers of a view that shows Measure Names without Measure
/// Values: every grain is named.
fn layered(plan: &QueryPlan) -> bool {
    !plan.grains.is_empty() && plan.grains.iter().all(|g| g.measure_names.is_some())
}
/// Whether the plan's grains are the layers of a view at one grain that Measure Names names,
/// or one of which draws Measure Values: some grain is named or the Measure Values layer.
fn measure_layers(plan: &QueryPlan) -> bool {
    plan.grains
        .iter()
        .any(|g| g.measure_names.is_some() || g.measure_values)
}

/// The members of the plan's Measure Values column, when it has one; a plan with Measure Values
/// has exactly one Measure Names column and at least one member, and a plan without has none
/// (or one, named by the grains, when they are layers of Measure Names).
fn measure_values_members(plan: &QueryPlan) -> Result<Option<&[MeasureValuesMember]>, DaxError> {
    let mut values = plan.result.iter().filter_map(|c| match &c.source {
        ResultSource::MeasureValues { members } => Some((c, members)),
        _ => None,
    });
    let names = plan
        .result
        .iter()
        .filter(|c| c.source == ResultSource::MeasureNames)
        .count();
    let first = values.next();
    let misplaced = |name: &str, node| DaxError::Misplaced {
        name: name.to_owned(),
        node,
    };
    match first {
        None if names == 0 => Ok(None),
        None if names == 1 && measure_layers(plan) => Ok(None),
        None => Err(misplaced(
            "Measure Names",
            "Measure Names without Measure Values or layers",
        )),
        Some((c, _)) if values.next().is_some() || names != 1 => Err(misplaced(
            &c.name,
            "Measure Values without exactly one Measure Names",
        )),
        Some((c, members)) if members.is_empty() => {
            Err(misplaced(&c.name, "Measure Values without members"))
        }
        Some((_, members)) => Ok(Some(members)),
    }
}

/// The name under which the service returns a result column of [`query`]: the planned name in
/// brackets, as the `executeQueries` endpoint reports a `SELECTCOLUMNS` column.
#[must_use]
pub fn result_name(column: &ResultColumn) -> String {
    format!("[{}]", column.name)
}

/// The computed dimensions' helper columns by column (`@d` and the position), after writing
/// `__combos` to `define`: the distinct combinations of the model columns they read, with the
/// value of each computed dimension (rule P7 of `docs/spikes/parameters.md`).
fn computed_dimensions<'p>(
    plan: &'p QueryPlan,
    define: &mut String,
) -> Result<BTreeMap<&'p ColumnRef, String>, DaxError> {
    let mut out = BTreeMap::new();
    let Some(first) = plan.computed_dimensions.first() else {
        return Ok(out);
    };
    if !plan.lods.is_empty() || !plan.table_calcs.is_empty() {
        return Err(DaxError::Unsupported {
            name: first.column.column.clone(),
            key: "computedDimension".to_owned(),
        });
    }
    let mut reads: Vec<String> = Vec::new();
    let mut values = Vec::new();
    for (i, d) in plan.computed_dimensions.iter().enumerate() {
        for r in &d.reads {
            let r = column_ref(r);
            if !reads.contains(&r) {
                reads.push(r);
            }
        }
        let h = format!("@d{}", i + 1);
        let mut e = Emitter::new(plan, &d.column.column);
        e.row = Some(BTreeMap::new());
        let value = e.expr(&d.expr)?;
        values.push(format!("{}, {value}", string(&h)));
        out.insert(&d.column, h);
    }
    let combos = if reads.is_empty() {
        format!(
            "ROW(\n            {}\n        )",
            values.join(",\n            ")
        )
    } else {
        format!(
            "ADDCOLUMNS(\n            SUMMARIZE({}, {}),\n            {}\n        )",
            table_ref(&plan.table),
            reads.join(", "),
            values.join(",\n            ")
        )
    };
    let _ = writeln!(define, "    VAR __combos =\n        {combos}");
    Ok(out)
}

/// The filter that keeps, for one value of the computed dimensions, the rows whose read columns
/// give that value: a `TREATAS` of the matching combinations, a filter argument of the
/// `SUMMARIZECOLUMNS`, so that it intersects with the worksheet's filters on the same columns.
fn computed_keys(plan: &QueryPlan, computed: &BTreeMap<&ColumnRef, String>) -> Option<String> {
    let mut reads: Vec<String> = Vec::new();
    for d in &plan.computed_dimensions {
        for r in &d.reads {
            let r = column_ref(r);
            if !reads.contains(&r) {
                reads.push(r);
            }
        }
    }
    if reads.is_empty() {
        return None;
    }
    let tests: Vec<String> = (1..=computed.len())
        .map(|i| format!("[@d{i}] == __v{i}"))
        .collect();
    let keys: Vec<String> = reads
        .iter()
        .enumerate()
        .map(|(i, r)| format!("\"@k{}\", {r}", i + 1))
        .collect();
    Some(format!(
        "TREATAS(\n                SELECTCOLUMNS(\n                    FILTER(__combos, {}),\n                    {}\n                ),\n                {}\n            )",
        tests.join(" && "),
        keys.join(",\n                    "),
        reads.join(", ")
    ))
}

/// `summarized` once per distinct value of the computed dimensions, with those values as its
/// first columns. `==` keeps a blank value apart from zero and from the empty string. The values
/// are bound as `__vN` only when [`computed_keys`] reads them, i.e. when a computed dimension
/// reads a column.
fn computed_grouping(
    plan: &QueryPlan,
    computed: &BTreeMap<&ColumnRef, String>,
    summarized: &str,
) -> String {
    let columns: Vec<String> = (1..=computed.len())
        .map(|i| format!("\"@d{i}\", [@d{i}]"))
        .collect();
    let keyed = plan.computed_dimensions.iter().any(|d| !d.reads.is_empty());
    if !keyed {
        return format!(
            "GENERATE(\n            DISTINCT(SELECTCOLUMNS(__combos, {})),\n            {}\n        )",
            columns.join(", "),
            summarized.replace('\n', "\n    ")
        );
    }
    let body = summarized.replace('\n', "\n        ");
    let vars: Vec<String> = (1..=computed.len())
        .map(|i| format!("VAR __v{i} = [@d{i}]"))
        .collect();
    format!(
        "GENERATE(\n            DISTINCT(SELECTCOLUMNS(__combos, {})),\n            {}\n            RETURN\n                {body}\n        )",
        columns.join(", "),
        vars.join("\n            "),
    )
}

/// Whether the plan's grains are one grain listed once per layer (layer copies, Measure Values).
/// Grains that compute a measure differently are not copies, whatever they group by.
fn layer_copies(plan: &QueryPlan) -> bool {
    plan.grains.len() > 1
        && !measure_layers(plan)
        && plan.grains.windows(2).all(|w| {
            w[0].group_by == w[1].group_by
                && w[0].measures == w[1].measures
                && w[0].computed_by == w[1].computed_by
        })
}

/// Whether an expression counts: a `COUNT` or `COUNTD` anywhere in it.
fn counts(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        found |= matches!(
            e.node,
            ExprNode::Aggregate {
                function: AggregateFunction::Count | AggregateFunction::CountD,
                ..
            }
        );
    });
    found
}

/// Checks each grain's [`rfm_ir::plan::GrainSet::computed_by`]: a key is one of the grain's
/// measures and numeric; its value is a measure of the plan of the key's type and nullability,
/// appended after every measure that is not a value, in no grain's measures and read by no
/// result column, filter or table calculation; and the grains are a union (`multi`), where each
/// is grouped on its own. A count, as key or value, is refused. Anything else is refused, never
/// repaired.
fn check_computed_by(plan: &QueryPlan, multi: bool) -> Result<(), DaxError> {
    let values: BTreeSet<&str> = plan
        .grains
        .iter()
        .flat_map(|g| g.computed_by.values().map(String::as_str))
        .collect();
    if values.is_empty() {
        return Ok(());
    }
    let misplaced = |name: &str, node| DaxError::Misplaced {
        name: name.to_owned(),
        node,
    };
    if !multi {
        let name = values.first().copied().unwrap_or_default();
        return Err(misplaced(
            name,
            "a measure computed by another outside a union of grains",
        ));
    }
    let measure = |name: &str| plan.measures.iter().position(|m| m.name == name);
    for grain in &plan.grains {
        for (key, value) in &grain.computed_by {
            if !grain.measures.contains(key) {
                return Err(misplaced(
                    key,
                    "a measure computed on a grain that lacks it",
                ));
            }
            let (Some(k), Some(v)) = (measure(key), measure(value)) else {
                return Err(misplaced(value, "a measure computed by one the plan lacks"));
            };
            let (key_expr, value_expr) = (&plan.measures[k].expr, &plan.measures[v].expr);
            if !matches!(key_expr.value_type, ScalarType::Integer | ScalarType::Real) {
                return Err(misplaced(
                    key,
                    "a measure computed by another that is not numeric",
                ));
            }
            // A count's empty-grain fill is part of its own expression; whether the computing
            // measure keeps it on every grain is not shown, so a count is refused.
            for (name, expr) in [(key, key_expr), (value, value_expr)] {
                if counts(expr) {
                    return Err(misplaced(name, "a count computed by another measure"));
                }
            }
            if value_expr.value_type != key_expr.value_type
                || value_expr.nullable != key_expr.nullable
            {
                return Err(misplaced(
                    value,
                    "a measure computed by one of another type or nullability",
                ));
            }
        }
    }
    let reads = |name: &str| {
        plan.result.iter().any(|c| match &c.source {
            ResultSource::Measure { name: n } => n == name,
            ResultSource::MeasureValues { members } => members
                .iter()
                .any(|m| matches!(&m.source, ResultSource::Measure { name: n } if n == name)),
            _ => false,
        }) || plan.measure_filters.iter().any(|f| f.measure == name)
            || plan
                .table_calcs
                .iter()
                .any(|c| table_calc_reads(c).iter().any(|r| r == name))
    };
    let first_value = plan
        .measures
        .iter()
        .position(|m| values.contains(m.name.as_str()))
        .unwrap_or(plan.measures.len());
    for (i, m) in plan.measures.iter().enumerate() {
        let is_value = values.contains(m.name.as_str());
        if !is_value && i > first_value {
            return Err(misplaced(
                &m.name,
                "a measure after one that only computes another (helper numbering)",
            ));
        }
    }
    for value in values {
        if plan
            .grains
            .iter()
            .any(|g| g.measures.iter().any(|m| m == value))
        {
            return Err(misplaced(
                value,
                "a measure that computes another and is a grain's own",
            ));
        }
        if reads(value) {
            return Err(misplaced(
                value,
                "a measure that computes another and is read",
            ));
        }
    }
    Ok(())
}

/// Whether the plan's result is a union of panes at different grains.
pub(crate) fn differing_grains(plan: &QueryPlan) -> bool {
    !plan.grains.is_empty() && !layer_copies(plan) && !shared_layers(plan)
}

/// Whether the plan's grains are layers of Measure Names at one grouping with table
/// calculations: grouped once, every table calculation computed once over that grouping, and
/// selected once per layer, each layer's rows holding its own name and the measures and table
/// calculations it shows (the others blank).
fn shared_layers(plan: &QueryPlan) -> bool {
    plan.grains.len() > 1
        && !plan.table_calcs.is_empty()
        && plan
            .grains
            .iter()
            .any(|g| g.measure_names.is_some() || g.measure_values)
        && plan
            .grains
            .iter()
            .all(|g| g.computed_by.is_empty() && g.group_by == plan.group_by)
}

/// The variable holding the grouped result with the table calculations of layer `k` added.
fn calc_layer(k: usize) -> String {
    if k == 0 {
        "__calc".to_owned()
    } else {
        format!("__calc{}", k + 1)
    }
}

/// The cells (measures and table calculations, by name) a table calculation reads.
fn table_calc_reads(calc: &TableCalcPlan) -> Vec<String> {
    let mut out = Vec::new();
    if !calc.measure.is_empty() {
        out.push(calc.measure.clone());
    }
    if let Some(sort) = &calc.sort {
        out.push(sort.measure.clone());
    }
    if let Some(expr) = &calc.expr {
        crate::functions::visit(expr, &mut |e| {
            if let ExprNode::Cell { name } = &e.node {
                out.push(name.clone());
            }
        });
    }
    out
}

/// One end of a window, as `WINDOW` reads it.
fn bound(b: FrameBound) -> String {
    match b {
        FrameBound::First => "1, ABS".to_owned(),
        FrameBound::Last => "-1, ABS".to_owned(),
        FrameBound::Current { offset } => format!("{offset}, REL"),
    }
}

/// The value of one table calculation for the current row of `relation`, which holds the
/// grouped result and every cell the calculation reads.
///
/// An empty addressing order means that each partition is a single row (the partition is the
/// whole grain), so every function has its one-row value.
#[allow(clippy::too_many_lines, reason = "one arm per function")]
fn table_calc_value(
    plan: &QueryPlan,
    calc: &TableCalcPlan,
    relation: &str,
    cells: &BTreeMap<String, String>,
) -> Result<String, DaxError> {
    use TableCalcFunction as F;
    let cell = || -> Result<String, DaxError> {
        cells
            .get(&calc.measure)
            .map(|h| format!("[{h}]"))
            .ok_or_else(|| DaxError::Undefined {
                name: calc.name.clone(),
                reference: calc.measure.clone(),
            })
    };
    if calc.function == F::Expression {
        let expr = calc.expr.as_ref().ok_or_else(|| DaxError::Undefined {
            name: calc.name.clone(),
            reference: "expr".to_owned(),
        })?;
        let mut e = Emitter::new(plan, &calc.name);
        e.cells = Some(cells);
        // Held as one value: a comparison whose operand is blank (the first mark of a lookup)
        // is null in Tableau, and a plain DAX comparison would read the blank as zero.
        return e.value(expr);
    }
    let rank_direction = |descending: bool| if descending { "DESC" } else { "ASC" };
    if calc.order_by.is_empty() {
        let v = if matches!(calc.function, F::Index | F::Size | F::First | F::Last) {
            String::new()
        } else {
            cell()?
        };
        return Ok(match calc.function {
            F::RunningSum
            | F::WindowSum
            | F::WindowAvg
            | F::WindowMin
            | F::WindowMax
            | F::WindowMedian => v,
            F::WindowCount => format!("IF(ISBLANK({v}), 0, 1)"),
            F::WindowStdev | F::WindowVar => "BLANK()".to_owned(),
            F::WindowStdevp | F::WindowVarp => format!("IF(ISBLANK({v}), BLANK(), 0)"),
            F::Index | F::Size => "1".to_owned(),
            F::First | F::Last => "0".to_owned(),
            F::Lookup if calc.offset.unwrap_or(0) == 0 => v,
            F::Lookup => "BLANK()".to_owned(),
            F::Rank | F::RankDense | F::RankModified | F::RankUnique => {
                format!("IF(ISBLANK({v}), BLANK(), 1)")
            }
            F::Expression => String::new(),
        });
    }
    let mut order: Vec<String> = Vec::new();
    if let Some(sort) = &calc.sort {
        let h = cells
            .get(&sort.measure)
            .ok_or_else(|| DaxError::Undefined {
                name: calc.name.clone(),
                reference: sort.measure.clone(),
            })?;
        order.push(format!("[{h}], {}", rank_direction(sort.descending)));
    }
    // Under a sort that orders its ties, the addressing's order breaks them in that direction.
    let tie_direction = rank_direction(
        calc.sort
            .as_ref()
            .and_then(|s| s.ties)
            .is_some_and(|t| t == rfm_ir::plan::TieOrder::Descending),
    );
    order.extend(
        calc.order_by
            .iter()
            .map(|c| format!("{}, {tie_direction}", column_ref(c))),
    );
    let order = order.join(", ");
    let partition = if calc.partition_by.is_empty() {
        String::new()
    } else {
        let p: Vec<String> = calc.partition_by.iter().map(column_ref).collect();
        format!(", PARTITIONBY({})", p.join(", "))
    };
    let window = |start: FrameBound, end: FrameBound| {
        format!(
            "WINDOW({}, {}, {relation}, ORDERBY({order}){partition})",
            bound(start),
            bound(end)
        )
    };
    let whole = window(FrameBound::First, FrameBound::Last);
    let framed = calc
        .frame
        .as_ref()
        .map_or_else(|| whole.clone(), |f| window(f.start, f.end));
    let row_number = format!("ROWNUMBER({relation}, ORDERBY({order}){partition})");
    let spread = |x: &str, s: &str, minimum: usize| -> Result<String, DaxError> {
        let v = cell()?;
        Ok(format!(
            "(VAR __w = FILTER({framed}, NOT ISBLANK({v})) RETURN IF(COUNTROWS(__w) < {minimum}, BLANK(), {x}.{s}(__w, {v})))"
        ))
    };
    let rank = |ties: &str, descending: bool| -> Result<String, DaxError> {
        let v = cell()?;
        Ok(format!(
            "IF(ISBLANK({v}), BLANK(), RANK({ties}, {relation}, ORDERBY({v}, {}), LAST{partition}))",
            rank_direction(descending)
        ))
    };
    Ok(match calc.function {
        F::RunningSum => {
            let v = cell()?;
            let window = window(FrameBound::First, FrameBound::Current { offset: 0 });
            format!("SUMX(\n                {window},\n                {v}\n            )")
        }
        F::WindowSum => format!("SUMX({framed}, {})", cell()?),
        F::WindowAvg => format!("AVERAGEX({framed}, {})", cell()?),
        F::WindowMin => format!("MINX({framed}, {})", cell()?),
        F::WindowMax => format!("MAXX({framed}, {})", cell()?),
        // MEDIANX, unlike the other iterators, counts a blank as zero (verified on Fabric).
        F::WindowMedian => {
            let v = cell()?;
            format!("MEDIANX(FILTER({framed}, NOT ISBLANK({v})), {v})")
        }
        F::WindowCount => format!("COALESCE(COUNTX({framed}, {}), 0)", cell()?),
        F::WindowStdev => spread("STDEVX", "S", 2)?,
        F::WindowStdevp => spread("STDEVX", "P", 1)?,
        F::WindowVar => spread("VARX", "S", 2)?,
        F::WindowVarp => spread("VARX", "P", 1)?,
        F::Index => row_number,
        F::Size => format!("COUNTROWS({whole})"),
        F::First => format!("(1 - {row_number})"),
        F::Last => format!("(COUNTROWS({whole}) - {row_number})"),
        F::Lookup => match calc.offset.unwrap_or(0) {
            0 => cell()?,
            n => format!(
                "MAXX(OFFSET({n}, {relation}, ORDERBY({order}){partition}), {})",
                cell()?
            ),
        },
        F::Rank => rank("SKIP", calc.descending)?,
        F::RankDense => rank("DENSE", calc.descending)?,
        F::RankModified => {
            // The number of non-null values ranked at or before this one: the count of the
            // partition's values, plus one, less the competition rank in the other direction.
            let v = cell()?;
            let other = rank("SKIP", !calc.descending)?;
            format!("IF(ISBLANK({v}), BLANK(), COUNTX({whole}, {v}) + 1 - {other})")
        }
        F::RankUnique => {
            let v = cell()?;
            format!(
                "IF(ISBLANK({v}), BLANK(), ROWNUMBER({relation}, ORDERBY({v}, {}, {order}), LAST{partition}))",
                rank_direction(calc.descending)
            )
        }
        F::Expression => String::new(),
    })
}

/// A quoted DAX table name.
#[must_use]
pub fn table_ref(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

/// A DAX column reference, qualified unless the column is query-local.
#[must_use]
pub fn column_ref(column: &ColumnRef) -> String {
    if column.table.is_empty() {
        return format!("[{}]", escape_name(&column.column));
    }
    format!(
        "{}[{}]",
        table_ref(&column.table),
        escape_name(&column.column)
    )
}

/// A column or measure name for use inside `[...]`.
#[must_use]
pub fn escape_name(name: &str) -> String {
    name.replace(']', "]]")
}

/// A DAX string literal.
#[must_use]
pub fn string(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// The functions [`aggregate_calls`] counts: the aggregations and the context transitions, each
/// of which the engine evaluates as a storage-engine query or a formula-engine loop.
const AGGREGATE_FUNCTIONS: &[&str] = &[
    "AVERAGE",
    "AVERAGEX",
    "CALCULATE",
    "CALCULATETABLE",
    "COUNT",
    "COUNTA",
    "COUNTROWS",
    "COUNTX",
    "DISTINCTCOUNT",
    "DISTINCTCOUNTNOBLANK",
    "MAX",
    "MAXX",
    "MIN",
    "MINX",
    "SUM",
    "SUMX",
];

/// How many aggregate calls a DAX text makes: each of [`AGGREGATE_FUNCTIONS`] named as a whole
/// word (case-insensitive) and followed by `(`, outside string literals (`"..."`), names
/// in brackets (`[...]`) and quoted table names (`'...'`). A measure of a query's shape for a
/// person reading a refusal; the engine's memory refusal is decided by the shape, not this count
/// (`docs/performance.md`).
#[must_use]
pub fn aggregate_calls(text: &str) -> usize {
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'.';
    let closing = |open: u8| match open {
        b'"' => b'"',
        b'[' => b']',
        _ => b'\'',
    };
    let mut count = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b'"' | b'[' | b'\'') {
            let close = closing(b);
            i += 1;
            while i < bytes.len() {
                if bytes[i] == close {
                    // A doubled closing character is an escaped one, inside the literal.
                    if bytes.get(i + 1) == Some(&close) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if word(b) && (i == 0 || !word(bytes[i - 1])) {
            let start = i;
            while i < bytes.len() && word(bytes[i]) {
                i += 1;
            }
            let name = &text[start..i];
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if bytes.get(i) == Some(&b'(')
                && AGGREGATE_FUNCTIONS
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(name))
            {
                count += 1;
            }
            continue;
        }
        i += 1;
    }
    count
}

/// Whether a model column named `name` would clash with a column the query adds for itself:
/// the row count (`@rows`), a measure (`@m1`, `@m2`, ...), a table calculation (`@t1`, ...), a
/// helper of a window in blocks (`@w1i`, `@w1ps`, ...), or, in a query with grains, a grouping
/// column (`@g1`, ...) or the grain (`@grain`).
/// DAX compares names case-insensitively.
#[must_use]
pub fn is_reserved_column(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let numbered = |prefix: &str| {
        lower
            .strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let helper = lower
        .strip_prefix("@w")
        .is_some_and(|n| n.bytes().next().is_some_and(|b| b.is_ascii_digit()));
    lower == "@rows"
        || lower == "@grain"
        || numbered("@m")
        || numbered("@t")
        || numbered("@g")
        || helper
}

/// Whether a model table named `name` could clash with a variable of the query (`__result`,
/// `__filter1`, ...): DAX refuses a variable with the name of a table.
#[must_use]
pub fn is_reserved_table(name: &str) -> bool {
    name.starts_with("__")
}

/// The filter argument of a query filter: `TREATAS` for a list of values without null, a
/// predicate over the column's values otherwise; nothing for [`FilterPredicate::All`]. A top-N
/// filter has none here ([`top_table`]).
fn filter_table(plan: &QueryPlan, filter: &QueryFilter) -> Result<Option<String>, DaxError> {
    if let Some(c) = plan
        .computed_filters
        .iter()
        .find(|c| c.column == filter.column)
    {
        return computed_filter_table(plan, filter, c).map(Some);
    }
    let column = column_ref(&filter.column);
    let name = filter.filter.as_ref();
    let computed = match &filter.computed {
        Some(e) => Some(Emitter::new(plan, name).expr(e)?),
        None => None,
    };
    let parameter = match (&computed, &filter.parameter) {
        (Some(text), _) => One::Written(text),
        (None, Some(p)) => One::Slot(p),
        (None, None) => One::Value,
    };
    if let Some(order) = &filter.order {
        if !has_text_runs(&filter.predicate) || !matches!(parameter, One::Value) {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a rank column on a filter that holds no saved run of text".to_owned(),
            });
        }
        let rank = rank_form(&filter.column, order, name)?;
        return ranked_table_text(&column, &rank, &filter.predicate, name).map(Some);
    }
    Ok(match &filter.predicate {
        FilterPredicate::All => None,
        FilterPredicate::Tuples {
            with,
            rows,
            exclude,
        } => {
            // A selection's tuples are values a viewer chose by marks: no parameter sets them,
            // and none is computed from the clock.
            if !matches!(parameter, One::Value) {
                return Err(DaxError::Unsupported {
                    name: name.to_owned(),
                    key: "a tuple filter set by a parameter or the clock".to_owned(),
                });
            }
            let mut columns = vec![column];
            columns.extend(with.iter().map(column_ref));
            if rows.iter().any(|row| row.len() != columns.len()) {
                return Err(DaxError::Unsupported {
                    name: name.to_owned(),
                    key: "a tuple with a null or of the wrong width".to_owned(),
                });
            }
            if *exclude {
                Some(excluded_tuples_text(&columns, rows, name)?)
            } else {
                Some(tuples_text(&columns, rows, name)?)
            }
        }
        predicate => Some(table_text(&column, predicate, name, parameter)?),
    })
}

/// The filter table of a computed filter condition (rule P9 of `docs/spikes/parameters.md`):
/// the combinations of the model columns it reads where the condition is true, by `FILTER`
/// over their distinct combinations (the approved form of a predicate over several columns).
/// A null condition keeps nothing. A computed value under any other predicate is tested as a
/// model column is ([`condition`]), on the value computed once per combination.
fn computed_filter_table(
    plan: &QueryPlan,
    filter: &QueryFilter,
    computed: &rfm_ir::plan::ComputedFilter,
) -> Result<String, DaxError> {
    let name = filter.filter.as_ref();
    let unsupported = |key: &str| DaxError::Unsupported {
        name: name.to_owned(),
        key: key.to_owned(),
    };
    let keeps_true = computed.expr.value_type == ScalarType::Boolean
        && matches!(
            &filter.predicate,
            FilterPredicate::In { values, ranges } if values == &[Literal::Boolean { value: true }] && ranges.is_empty()
        );
    if filter.input.is_some() || filter.computed.is_some() || filter.parameter.is_some() {
        return Err(unsupported(
            "a computed filter value under a control, a parameter or the clock",
        ));
    }
    if computed.reads.is_empty() {
        return Err(unsupported(
            "a computed filter condition that reads no column",
        ));
    }
    if computed
        .reads
        .iter()
        .any(|r| r.table != computed.reads[0].table)
    {
        return Err(unsupported(
            "a computed filter condition over columns of several tables",
        ));
    }
    let mut e = Emitter::new(plan, name);
    e.row = Some(BTreeMap::new());
    let condition = if keeps_true {
        e.condition(&computed.expr)?
    } else {
        let value = e.expr(&computed.expr)?;
        // A boolean's null is read from its operands, as in a table calculation's filter.
        let unknown = if computed.expr.value_type == ScalarType::Boolean {
            e.unknown(&computed.expr)?
        } else {
            None
        };
        let test = match unknown {
            Some(u) => boolean_condition("__value", &u, &filter.predicate, name)?,
            None => condition("__value", &filter.predicate, name, One::Value)?,
        };
        format!("VAR __value = {value} RETURN {test}")
    };

    let columns: Vec<String> = computed.reads.iter().map(column_ref).collect();
    Ok(format!("FILTER(ALL({}), {condition})", columns.join(", ")))
}

/// The filter table of a predicate on one column: `TREATAS` for a list of values without
/// null, a predicate over the column's values otherwise ([`SlotForm::Members`],
/// [`SlotForm::Range`]).
fn table_text(
    column: &str,
    predicate: &FilterPredicate,
    name: &str,
    parameter: One<'_>,
) -> Result<String, DaxError> {
    Ok(match predicate {
        FilterPredicate::Top { .. } => {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a top-N filter outside the query's filters".to_owned(),
            });
        }
        FilterPredicate::In { values, ranges }
            if ranges.is_empty() && !values.contains(&Literal::Null) =>
        {
            format!(
                "TREATAS({}, {column})",
                value_list(values, name, parameter)?
            )
        }
        predicate => format!(
            "FILTER(ALL({column}), {})",
            condition(column, predicate, name, parameter)?
        ),
    })
}

/// The error a query with a run of text raises when one of the run's ends is no member of the
/// column, so it has no rank: where Tableau places such an end is not established. Raised by
/// the run's guard ([`run_ends_condition`]) on the grouped result, the approved guard form.
const TEXT_RUN_REFUSAL: &str = "an end of a run of text is not a member of the column, and \
                                where it falls in the column's collation is not established";

/// The rank form of a text `column` ordered by `order`: both columns of one table.
fn rank_form(column: &ColumnRef, order: &ColumnRef, name: &str) -> Result<RankForm, DaxError> {
    if order.table != column.table {
        return Err(DaxError::Unsupported {
            name: name.to_owned(),
            key: "a rank column of another table than the text it ranks".to_owned(),
        });
    }
    Ok(RankForm {
        column: column_ref(order),
        table: table_ref(&column.table),
    })
}

/// The filter table of a predicate with runs of text ([`QueryFilter::order`]): the column's
/// values whose rank in the declared collation lies in a run. Each end's rank is read once
/// (`__runEnd1`, ...) with every other filter removed, the staged rank column is filtered to
/// the runs directly, and the column's values are those of the rows it keeps, with every other
/// filter removed, so the form keeps the same values wherever a measure re-applies it: one
/// column's table, `VAR … RETURN CALCULATETABLE(VALUES(column), REMOVEFILTERS(table),
/// FILTER(ALL(rank), …))`. A null value has a null rank. An end that is no member has no rank:
/// the table then keeps a superset (a bound of a kept run holds, a removed run removes
/// nothing), and the run's guard on the grouped result ([`run_ends_condition`]) refuses any row
/// the superset leaves. Listed members compare as members (`IN`), over the column's pairs of
/// value and rank.
fn ranked_table_text(
    subject: &str,
    rank: &RankForm,
    predicate: &FilterPredicate,
    name: &str,
) -> Result<String, DaxError> {
    let rank_col = &rank.column;
    let table = &rank.table;
    let ends = std::cell::RefCell::new(Vec::<String>::new());
    let end = |v: &Literal| -> Result<String, DaxError> {
        let mut ends = ends.borrow_mut();
        ends.push(format!(
            "CALCULATE(MIN({rank_col}), REMOVEFILTERS({table}), {subject} == {})",
            literal(v, name)?
        ));
        Ok(format!("__runEnd{}", ends.len()))
    };
    // A bound with no rank holds in a run the filter keeps and fails in one it removes, so
    // the table is never smaller than Tableau's.
    let between =
        |min: Option<&Literal>, max: Option<&Literal>, kept: bool| -> Result<String, DaxError> {
            let bound = |op: &str, var: String| {
                if kept {
                    format!("(ISBLANK({var}) || {rank_col} {op} {var})")
                } else {
                    format!("NOT ISBLANK({var}) && {rank_col} {op} {var}")
                }
            };
            let mut bounds = Vec::new();
            if let Some(min) = min {
                bounds.push(bound(">=", end(min)?));
            }
            if let Some(max) = max {
                bounds.push(bound("<=", end(max)?));
            }
            Ok(bounds.join(" && "))
        };
    let mut over = format!("ALL({rank_col})");
    let condition = match predicate {
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
            let kept = matches!(predicate, FilterPredicate::In { .. });
            let mut parts = Vec::new();
            if !values.is_empty() {
                over = format!("ALL({subject}, {rank_col})");
                parts.push(format!(
                    "({subject} IN {})",
                    value_list(values, name, One::Value)?
                ));
            }
            for span in ranges {
                parts.push(format!(
                    "(NOT ISBLANK({rank_col}) && {})",
                    between(Some(&span.min), Some(&span.max), kept)?
                ));
            }
            let any = parts.join(" || ");
            if kept { any } else { format!("NOT({any})") }
        }
        FilterPredicate::Range {
            min,
            max,
            keep_null,
        } => {
            let bounds = between(min.as_ref(), max.as_ref(), true)?;
            if *keep_null {
                format!("ISBLANK({rank_col}) || ({bounds})")
            } else {
                format!("NOT ISBLANK({rank_col}) && {bounds}")
            }
        }
        _ => {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a rank column on a filter that holds no saved run of text".to_owned(),
            });
        }
    };
    let ends = ends.into_inner();
    if ends.is_empty() {
        return Err(DaxError::Unsupported {
            name: name.to_owned(),
            key: "a rank column on a filter that holds no saved run of text".to_owned(),
        });
    }
    let vars: Vec<String> = ends
        .iter()
        .enumerate()
        .map(|(i, of)| format!("VAR __runEnd{} = {of}", i + 1))
        .collect();
    Ok(format!(
        "{} RETURN CALCULATETABLE(VALUES({subject}), REMOVEFILTERS({table}), FILTER({over}, \
         {condition}))",
        vars.join(" ")
    ))
}

/// The guard of a predicate's runs of text ([`QueryFilter::order`]): every end of a run has a
/// rank, `NOT ISBLANK(CALCULATE(MIN(rank), REMOVEFILTERS(table), column == end))` for each
/// distinct end, joined by `&&`; `TRUE()` when the predicate holds no run of text (a control's
/// state, [`SlotForm::RankEnds`]). The query defines it once, outside any row, and checks it
/// on the grouped result before any measure or table-calculation filter, which could empty the
/// superset [`ranked_table_text`] keeps where Tableau's rows are not empty.
fn run_ends_condition(
    subject: &str,
    rank: &RankForm,
    predicate: &FilterPredicate,
    name: &str,
) -> Result<String, DaxError> {
    if !has_text_runs(predicate) {
        return Ok("TRUE()".to_owned());
    }
    let mut ends: Vec<&Literal> = Vec::new();
    match predicate {
        FilterPredicate::In { ranges, .. } | FilterPredicate::NotIn { ranges, .. } => {
            for span in ranges {
                ends.push(&span.min);
                ends.push(&span.max);
            }
        }
        FilterPredicate::Range { min, max, .. } => ends.extend(min.iter().chain(max)),
        _ => {}
    }
    let mut tests: Vec<String> = Vec::new();
    for v in ends {
        let test = format!(
            "NOT ISBLANK(CALCULATE(MIN({}), REMOVEFILTERS({}), {subject} == {}))",
            rank.column,
            rank.table,
            literal(v, name)?
        );
        if !tests.contains(&test) {
            tests.push(test);
        }
    }
    Ok(tests.join(" && "))
}

/// `TREATAS` of tuples over `columns` ([`SlotForm::Tuples`]); a tuple with a null has no form.
fn tuples_text(columns: &[String], rows: &[Vec<Literal>], name: &str) -> Result<String, DaxError> {
    let mut tuples = Vec::new();
    for row in rows {
        if row.len() != columns.len() || row.contains(&Literal::Null) {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a tuple with a null or of the wrong width".to_owned(),
            });
        }
        let mut values = Vec::new();
        for v in row {
            values.push(literal(v, name)?);
        }
        tuples.push(format!("({})", values.join(", ")));
    }
    Ok(format!(
        "TREATAS({{{}}}, {})",
        tuples.join(", "),
        columns.join(", ")
    ))
}

/// The combinations of `columns` that form none of `rows` (an excluded selection of marks):
/// `FILTER` over the columns' combinations, the approved form of a predicate over several
/// columns. A tuple with a null has no form: `IN` compares strictly, and what Tableau keeps
/// for a mark with a null is not established.
fn excluded_tuples_text(
    columns: &[String],
    rows: &[Vec<Literal>],
    name: &str,
) -> Result<String, DaxError> {
    let mut tuples = Vec::new();
    for row in rows {
        if row.len() != columns.len() || row.contains(&Literal::Null) {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a tuple with a null or of the wrong width".to_owned(),
            });
        }
        let mut values = Vec::new();
        for v in row {
            values.push(literal(v, name)?);
        }
        tuples.push(format!("({})", values.join(", ")));
    }
    let joined = columns.join(", ");
    Ok(format!(
        "FILTER(ALL({joined}), NOT(({joined}) IN {{{}}}))",
        tuples.join(", ")
    ))
}

/// Every column `filter` filters: its own and, for tuples, the columns after it (the input's,
/// when an input that sets it names them).
pub(crate) fn filtered_columns(filter: &QueryFilter) -> Vec<&ColumnRef> {
    let mut columns = vec![&filter.column];
    match (&filter.input, &filter.predicate) {
        (Some(input), _) if !input.with.is_empty() => {
            columns.extend(input.with.iter().map(|c| &c.column));
        }
        (_, FilterPredicate::Tuples { with, .. }) => columns.extend(with),
        _ => {}
    }
    columns
}

/// The model columns `filter` filters: those of [`filtered_columns`] or, for a computed filter
/// condition (rule P9), whose column is a name no model column has, the columns it reads.
pub(crate) fn filtered_model_columns<'a>(
    filter: &'a QueryFilter,
    computed: &'a [rfm_ir::plan::ComputedFilter],
) -> Vec<&'a ColumnRef> {
    match computed.iter().find(|c| c.column == filter.column) {
        Some(c) => c.reads.iter().collect(),
        None => filtered_columns(filter),
    }
}

/// The slot form that writes a filter input's state on `filter`, by the input's shape; a range
/// with a rank column ([`QueryFilter::order`]) compares text by it.
fn input_form(filter: &QueryFilter, shape: FilterShape) -> Result<SlotForm, DaxError> {
    let column = column_ref(&filter.column);
    Ok(match shape {
        FilterShape::Members => SlotForm::Members { column },
        FilterShape::Range | FilterShape::MeasureRange => SlotForm::Range {
            column,
            rank: match &filter.order {
                Some(order) => Some(rank_form(&filter.column, order, filter.filter.as_ref())?),
                None => None,
            },
        },
        FilterShape::Tuples => SlotForm::Tuples {
            columns: filtered_columns(filter)
                .into_iter()
                .map(column_ref)
                .collect(),
        },
    })
}

/// A filter's table in the query: the slot of the filter input that sets it, or its table
/// for the plan's predicate ([`filter_table`]), with the input that makes it optional.
fn filter_item(plan: &QueryPlan, filter: &QueryFilter) -> Result<Option<Item>, DaxError> {
    if let Some(input) = &filter.input {
        let form = input_form(filter, input.shape)?;
        return Ok(Some(Item {
            text: filter_slot(&input.id, &form)?,
            input: Some(input.id.clone()),
        }));
    }
    Ok(filter_table(plan, filter)?.map(Item::always))
}

/// The filter argument of a top-N filter (`docs/spikes/filters.md`, rule 7): the column's values
/// that rank first by the measure, evaluated per value under the filters the ranking names
/// only, as `TOPN` over a `SUMMARIZECOLUMNS` defined at the query's top level, where no other
/// filter applies. `@rows` keeps the values whose measure is blank; the column breaks ties.
/// Nothing for any other filter.
fn top_table(
    plan: &QueryPlan,
    filter: &QueryFilter,
    vars: &BTreeMap<&NodeId, Item>,
) -> Result<Option<String>, DaxError> {
    let FilterPredicate::Top {
        count,
        count_parameter,
        by,
        within,
    } = &filter.predicate
    else {
        return Ok(None);
    };
    let name = filter.filter.as_ref();
    // N set by a parameter is that parameter's slot, holding N as a whole number.
    let count = match count_parameter {
        Some(p) => {
            let value = i64::try_from(*count).map_err(|_| DaxError::Literal {
                name: name.to_owned(),
                value: count.to_string(),
            })?;
            slot(p, &Literal::Integer { value }, name)?
        }
        None => count.to_string(),
    };
    let undefined = |reference: String| DaxError::Undefined {
        name: name.to_owned(),
        reference,
    };
    let measure = plan
        .measures
        .iter()
        .find(|m| &m.instance == by)
        .ok_or_else(|| undefined(by.to_string()))?;
    let column = column_ref(&filter.column);
    let mut args = vec![Item::always(column.clone())];
    for id in within {
        // A filter that keeps every row has no variable and changes nothing.
        let Some(var) = vars.get(id) else {
            if plan
                .filters
                .iter()
                .any(|f| &f.filter == id && f.predicate == FilterPredicate::All)
            {
                continue;
            }
            return Err(undefined(id.to_string()));
        };
        args.push(var.clone());
    }
    args.push(Item::always(format!(
        "{}, COUNTROWS({})",
        string(&plan.row_existence.column),
        table_ref(&plan.table)
    )));
    args.push(Item::always(format!(
        "\"@by\", [{}]",
        escape_name(&measure.name)
    )));
    Ok(Some(format!(
        "TREATAS(\n            SELECTCOLUMNS(\n                TOPN(\n                    {count},\n                    \
         SUMMARIZECOLUMNS(\n                        {}\n                    ),\n                    \
         [@by], DESC,\n                    {column}, ASC\n                ),\n                \
         \"@key\", {column}\n            ),\n            {column}\n        )",
        join(&args, ",\n                        ")?
    )))
}

/// Whether a measure is planned only for a top-N filter to rank by: no result column, measure
/// filter or table calculation reads it.
fn ranking_only(plan: &QueryPlan, measure: &rfm_ir::plan::Measure) -> bool {
    let name = measure.name.as_str();
    let ranks = plan.filters.iter().any(
        |f| matches!(&f.predicate, FilterPredicate::Top { by, .. } if *by == measure.instance),
    );
    ranks
        && !plan
            .result
            .iter()
            .any(|r| matches!(&r.source, ResultSource::Measure { name: n } if n == name))
        && !plan.measure_filters.iter().any(|f| f.measure == name)
        && !plan.table_calcs.iter().any(|c| c.measure == name)
}

/// How a filter writes its one member or the one bound of a range.
#[derive(Debug, Clone, Copy)]
enum One<'a> {
    /// As its value.
    Value,
    /// As the parameter's slot: the value is exactly the parameter's.
    Slot(&'a NodeId),
    /// As this expression of the clock ([`QueryFilter::computed`]), whose value it is.
    Written(&'a str),
}

impl One<'_> {
    /// `value` as this writes it.
    fn write(self, value: &Literal, name: &str) -> Result<String, DaxError> {
        match self {
            Self::Value => literal(value, name),
            Self::Slot(p) => slot(p, value, name),
            Self::Written(text) => Ok(text.to_owned()),
        }
    }
}

/// `{v1, v2, ...}`; the one value as `one` writes it.
fn value_list(values: &[Literal], name: &str, one: One<'_>) -> Result<String, DaxError> {
    if let [v] = values {
        return Ok(format!("{{{}}}", one.write(v, name)?));
    }
    let mut list = Vec::new();
    for v in values {
        list.push(literal(v, name)?);
    }
    Ok(format!("{{{}}}", list.join(", ")))
}

/// [`condition`] for a boolean `subject` whose null is the condition `unknown`: a member true
/// or false matches only a known value, a null member only the unknown one.
fn boolean_condition(
    subject: &str,
    unknown: &str,
    predicate: &FilterPredicate,
    name: &str,
) -> Result<String, DaxError> {
    let matches = |values: &[Literal]| -> Result<String, DaxError> {
        let mut parts = Vec::new();
        for v in values {
            parts.push(match v {
                Literal::Boolean { value: true } => format!("(NOT({unknown}) && {subject})"),
                Literal::Boolean { value: false } => {
                    format!("(NOT({unknown}) && NOT({subject}))")
                }
                Literal::Null => format!("({unknown})"),
                other => {
                    return Err(DaxError::Literal {
                        name: name.to_owned(),
                        value: format!("{other:?}"),
                    });
                }
            });
        }
        Ok(if parts.is_empty() {
            "FALSE()".to_owned()
        } else {
            parts.join(" || ")
        })
    };
    Ok(match predicate {
        FilterPredicate::In { values, ranges } if ranges.is_empty() => matches(values)?,
        FilterPredicate::NotIn { values, ranges } if ranges.is_empty() => {
            format!("NOT({})", matches(values)?)
        }
        FilterPredicate::Range { .. }
        | FilterPredicate::In { .. }
        | FilterPredicate::NotIn { .. } => {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a range over a boolean".to_owned(),
            });
        }
        other => condition(subject, other, name, One::Value)?,
    })
}

/// The condition `subject` (a column or a measure's helper column) must meet to pass
/// `predicate`. `IN` compares strictly, so blank matches only a blank member; the comparisons of
/// a range would read blank as zero or the empty string, so blank is tested first.
fn condition(
    subject: &str,
    predicate: &FilterPredicate,
    name: &str,
    parameter: One<'_>,
) -> Result<String, DaxError> {
    Ok(match predicate {
        FilterPredicate::All => "TRUE()".to_owned(),
        FilterPredicate::Empty => "FALSE()".to_owned(),
        FilterPredicate::Top { .. } => {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a top-N filter as a condition".to_owned(),
            });
        }
        FilterPredicate::Tuples { .. } => {
            return Err(DaxError::Unsupported {
                name: name.to_owned(),
                key: "a tuple filter as a condition".to_owned(),
            });
        }
        FilterPredicate::In { values, ranges } if ranges.is_empty() => {
            format!("{subject} IN {}", value_list(values, name, parameter)?)
        }
        FilterPredicate::NotIn { values, ranges } if ranges.is_empty() => {
            format!("NOT {subject} IN {}", value_list(values, name, parameter)?)
        }
        FilterPredicate::In { values, ranges } | FilterPredicate::NotIn { values, ranges } => {
            // Runs of members are values the workbook saved: no parameter or clock writes them.
            if !matches!(parameter, One::Value) {
                return Err(DaxError::Unsupported {
                    name: name.to_owned(),
                    key: "a member filter with ranges set by a parameter or the clock".to_owned(),
                });
            }
            let mut parts = Vec::new();
            if !values.is_empty() {
                parts.push(format!(
                    "({subject} IN {})",
                    value_list(values, name, parameter)?
                ));
            }
            for span in ranges {
                parts.push(format!(
                    "(NOT ISBLANK({subject}) && {subject} >= {} && {subject} <= {})",
                    literal(&span.min, name)?,
                    literal(&span.max, name)?
                ));
            }
            let any = parts.join(" || ");
            if matches!(predicate, FilterPredicate::In { .. }) {
                any
            } else {
                format!("NOT({any})")
            }
        }
        FilterPredicate::Range {
            min,
            max,
            keep_null,
        } => {
            // The one bound of a range is written as `parameter` says; two bounds as values.
            let bound = |v: &Literal| {
                if min.is_some() == max.is_some() {
                    literal(v, name)
                } else {
                    parameter.write(v, name)
                }
            };
            let mut bounds = Vec::new();
            if let Some(min) = min {
                bounds.push(format!("{subject} >= {}", bound(min)?));
            }
            if let Some(max) = max {
                bounds.push(format!("{subject} <= {}", bound(max)?));
            }
            match (bounds.is_empty(), *keep_null) {
                (true, true) => "TRUE()".to_owned(),
                (true, false) => format!("NOT ISBLANK({subject})"),
                (false, true) => format!("ISBLANK({subject}) || ({})", bounds.join(" && ")),
                (false, false) => format!("NOT ISBLANK({subject}) && {}", bounds.join(" && ")),
            }
        }
    })
}

fn literal(value: &Literal, name: &str) -> Result<String, DaxError> {
    let bad = || DaxError::Literal {
        name: name.to_owned(),
        value: format!("{value:?}"),
    };
    Ok(match value {
        Literal::Null => "BLANK()".to_owned(),
        Literal::Boolean { value } => if *value { "TRUE()" } else { "FALSE()" }.to_owned(),
        // Negative numbers are parenthesised so that no operator before them forms `--`,
        // which DAX reads as the start of a comment.
        Literal::Integer { value: i64::MIN } => format!("({} - 1)", i64::MIN + 1),
        Literal::Integer { value } if *value < 0 => format!("({value})"),
        Literal::Integer { value } => value.to_string(),
        Literal::Real { value } => {
            let v = literal::real(value).ok_or_else(bad)?;
            let text = literal::plain_decimal(v);
            if text.starts_with('-') {
                format!("({text})")
            } else {
                text
            }
        }
        Literal::String { value } => string(value),
        Literal::Date { value } => {
            let (y, m, d) = dax_date(value).ok_or_else(bad)?;
            format!("DATE({y}, {m}, {d})")
        }
        Literal::DateTime { value } => {
            let (date, time) = value.split_once('T').ok_or_else(bad)?;
            let (y, m, d) = dax_date(date).ok_or_else(bad)?;
            let (h, mi, s) = literal::time(time).ok_or_else(bad)?;
            format!("DATE({y}, {m}, {d}) + TIME({h}, {mi}, {s})")
        }
    })
}

/// A date that DAX's `DATE` function reads as written: it adds 1900 to a year below 1900.
fn dax_date(value: &str) -> Option<(u32, u32, u32)> {
    literal::date(value).filter(|(y, _, _)| *y >= 1900)
}

/// The latest `start` day on or before `v`, at midnight.
pub(crate) fn week_start(v: &str, start: DayOfWeek) -> String {
    format!(
        "(DATE(YEAR({v}), MONTH({v}), DAY({v})) - MOD(WEEKDAY({v}, 1) - {}, 7))",
        start.number()
    )
}

/// The name of each value 1, 2, … of `index`.
fn switch(index: &str, names: &[&str]) -> String {
    let cases: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("{}, {}", i + 1, string(n)))
        .collect();
    format!("SWITCH({index}, {})", cases.join(", "))
}

/// The number of `part` boundaries from `a` to `b` (Tableau's `DATEDIFF`).
fn date_diff(part: DatePart, start: DayOfWeek, a: &str, b: &str) -> String {
    let days = format!("(INT({b}) - INT({a}))");
    let hours = format!("({days} * 24 + (HOUR({b}) - HOUR({a})))");
    let minutes = format!("({hours} * 60 + (MINUTE({b}) - MINUTE({a})))");
    match part {
        DatePart::Year => format!("(YEAR({b}) - YEAR({a}))"),
        DatePart::Quarter => {
            format!("((YEAR({b}) * 4 + QUARTER({b})) - (YEAR({a}) * 4 + QUARTER({a})))")
        }
        DatePart::Month => {
            format!("((YEAR({b}) * 12 + MONTH({b})) - (YEAR({a}) * 12 + MONTH({a})))")
        }
        DatePart::Week => format!(
            "QUOTIENT({} - {}, 7)",
            week_start(b, start),
            week_start(a, start)
        ),
        DatePart::Hour => hours,
        DatePart::Minute => minutes,
        DatePart::Second => format!("({minutes} * 60 + (SECOND({b}) - SECOND({a})))"),
        DatePart::Day | DatePart::Weekday | DatePart::My | DatePart::Mdy => days,
    }
}

/// A text seen as characters. DAX indexes and counts text in UTF-16 units, where a character
/// outside the Basic Multilingual Plane is two; Spark counts characters, as Tableau does
/// (assumed). The forms that count or index characters bind the one-based unit offsets at which
/// the characters of the text start (`starts`) and their number (`n`), and keep DAX's own
/// function when every character is one unit. The names are the query variables to bind.
struct Chars {
    starts: String,
    n: String,
    r: String,
    k1: String,
    k2: String,
}

impl Chars {
    /// `simple` when every character of `s` is one unit, `exact` otherwise.
    fn choose(&self, s: &str, simple: String, exact: &str) -> String {
        let (st, n) = (&self.starts, &self.n);
        // A unit starts a character unless the unit before it starts a pair, which `UNICODE`
        // of the two reads as one code point above the plane.
        format!(
            "(VAR {st} = FILTER(GENERATESERIES(1, LEN({s})), [Value] = 1 || \
             UNICODE(MID({s}, MAX([Value] - 1, 1), 2)) <= 65535) \
             VAR {n} = COUNTROWS({st}) + 0 RETURN IF({n} = LEN({s}), {simple}, {exact}))"
        )
    }

    /// The number of units of the first `k` characters of `s`, `k` clamped to `0..=n`; `var`
    /// names it.
    fn units(&self, s: &str, k: &str, var: &str) -> String {
        let (st, n) = (&self.starts, &self.n);
        format!(
            "(VAR {var} = MIN(MAX({k}, 0), {n}) RETURN {var} + COUNTROWS(FILTER(\
             TOPN({var}, {st}, [Value], ASC), UNICODE(MID({s}, [Value], 2)) > 65535)))"
        )
    }

    /// The character position of the unit position `found` (0 when not found).
    fn position(&self, found: &str) -> String {
        let (st, r) = (&self.starts, &self.r);
        format!(
            "(VAR {r} = {found} RETURN IF({r} = 0, 0, COUNTROWS(FILTER({st}, [Value] <= {r}))))"
        )
    }
}

struct Emitter<'a> {
    plan: &'a QueryPlan,
    name: &'a str,
    vars: usize,
    /// Inside a filter over the values of model columns (the condition of a conditional
    /// aggregate, or a `FILTER` over one column's values): model columns are the row's
    /// values, and a level-of-detail value is the variable holding it.
    row: Option<BTreeMap<String, String>>,
    /// The helper column of each cell a table calculation's expression may read.
    cells: Option<&'a BTreeMap<String, String>>,
    /// While a measure's body is written ([`Self::shared`]): each subexpression written so
    /// far, which a later equal one reads instead of being written again.
    share: Option<Vec<SharedEntry>>,
}

/// A subexpression written once in a measure's body: its value ([`Emitter::expr`]) or its null
/// condition ([`Emitter::unknown`]), and its text, `None` when it cannot be null.
struct SharedEntry {
    unknown: bool,
    node: TypedExpr,
    text: Option<String>,
}

/// Where a shared subexpression is read, in the text of the expressions that read it, until
/// [`bind_shared`] writes it as a variable or in place. Private-use characters, apart from the
/// template's marks ([`SLOT_OPEN`] and the others).
const SHARED_OPEN: char = '\u{E010}';
const SHARED_CLOSE: char = '\u{E011}';

/// The prefix of a shared subexpression's variable, apart from every other variable a query
/// names: a running window's statement variables (`__w1` and the like), which a measure moved
/// into a request beside them must not name, and the one-letter prefixes of [`Emitter::var`] and
/// the text helpers' binders (`__e20`), which a variable inside the body would shadow.
const SHARED_VAR: &str = "__sv";

/// Whether a text of the plan (a name, a literal, a parameter's value) holds a character that
/// marks a shared subexpression, which sharing would then misread.
fn holds_shared_marks(plan: &QueryPlan) -> bool {
    serde_json::to_string(plan).map_or(true, |s| s.contains([SHARED_OPEN, SHARED_CLOSE]))
}

fn shared_marker(index: usize) -> String {
    format!("{SHARED_OPEN}{index}{SHARED_CLOSE}")
}

/// The index of each shared subexpression `text` reads, in order.
fn shared_reads(text: &str) -> Vec<usize> {
    let mut reads = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(SHARED_OPEN) {
        rest = &rest[at + SHARED_OPEN.len_utf8()..];
        if let Some(end) = rest.find(SHARED_CLOSE) {
            if let Ok(index) = rest[..end].parse() {
                reads.push(index);
            }
            rest = &rest[end + SHARED_CLOSE.len_utf8()..];
        }
    }
    reads
}

/// `text` with each shared subexpression it reads written as its variable when `bound` names
/// one, else in place (it is then read exactly once in the whole body).
fn expand_shared(text: &str, entries: &[SharedEntry], bound: &[Option<usize>]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(SHARED_OPEN) {
        out.push_str(&rest[..at]);
        rest = &rest[at + SHARED_OPEN.len_utf8()..];
        let Some(end) = rest.find(SHARED_CLOSE) else {
            out.push(SHARED_OPEN);
            continue;
        };
        match rest[..end].parse::<usize>() {
            Ok(i) => match bound.get(i).copied().flatten() {
                Some(name) => {
                    let _ = write!(out, "{SHARED_VAR}{name}");
                }
                None => {
                    let inner = entries
                        .get(i)
                        .and_then(|e| e.text.as_deref())
                        .unwrap_or_default();
                    out.push_str(&expand_shared(inner, entries, bound));
                }
            },
            Err(_) => {
                out.push(SHARED_OPEN);
                out.push_str(&rest[..end]);
                out.push(SHARED_CLOSE);
            }
        }
        rest = &rest[end + SHARED_CLOSE.len_utf8()..];
    }
    out.push_str(rest);
    out
}

/// Whether a shared subexpression's text is no more than another's value or a number, in
/// parentheses or not: a variable for it would add text and save none.
fn trivially_shared(text: &str) -> bool {
    let mut core = text.trim();
    while let Some(inner) = core.strip_prefix('(').and_then(|c| c.strip_suffix(')')) {
        core = inner.trim();
    }
    let alias = shared_reads(core).len() == 1
        && core.starts_with(SHARED_OPEN)
        && core.ends_with(SHARED_CLOSE);
    let number = !core.is_empty()
        && core
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'));
    alias || number
}

/// The DAX functions a shared subexpression may call: none raises an error for arguments of
/// the types the planner gives them. The engine evaluates a body's variables at its head, not
/// where they are read (measured on the service, `crates/pipeline/tests/shared_variables.rs`),
/// so a variable holding what raises for the rows a branch excludes raises where the text
/// written in full would not; such a subexpression is written where it is read
/// ([`cannot_raise`]). Arithmetic does not raise either: an integer wraps, a division by zero is
/// infinite or not a number. An iterator's or a filter's own expression is part of the text, so
/// it is judged with it.
const CANNOT_RAISE: &[&str] = &[
    "ABS",
    "ALL",
    "AND",
    "AVERAGE",
    "AVERAGEX",
    "BLANK",
    "CALCULATE",
    "CALCULATETABLE",
    "COALESCE",
    "COUNT",
    "COUNTA",
    "COUNTROWS",
    "DISTINCTCOUNT",
    "DISTINCTCOUNTNOBLANK",
    "DIVIDE",
    "EXACT",
    "FALSE",
    "FILTER",
    "IF",
    "ISBLANK",
    "KEEPFILTERS",
    "LEN",
    "LOWER",
    "MAX",
    "MAXX",
    "MIN",
    "MINX",
    "NOT",
    "OR",
    "REMOVEFILTERS",
    "SUM",
    "SUMMARIZE",
    "SUMX",
    "SWITCH",
    "TREATAS",
    "TRUE",
    "UPPER",
    "VALUES",
];

/// Whether the DAX `text` calls only functions that cannot raise ([`CANNOT_RAISE`]), or `DATE`
/// of a year, month and day written as numbers in range. Quoted names, bracketed names and
/// strings are skipped; what `text` reads of other shared subexpressions is judged on its own.
fn cannot_raise(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let close = match c {
            '\'' => Some('\''),
            '"' => Some('"'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(close) = close {
            // A doubled closing character is one character of the name or string.
            i += 1;
            while i < chars.len() {
                if chars[i] == close {
                    if chars.get(i + 1) == Some(&close) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '_' | '.'))
            {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            let mut next = i;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            if chars.get(next) == Some(&'(') {
                let upper = name.to_ascii_uppercase();
                let keyword = matches!(upper.as_str(), "VAR" | "RETURN" | "IN");
                let allowed = keyword
                    || CANNOT_RAISE.contains(&upper.as_str())
                    || (upper == "DATE" && literal_date(&chars[next + 1..]));
                if !allowed {
                    return false;
                }
            }
            continue;
        }
        i += 1;
    }
    true
}

/// Whether `rest`, the text after `DATE(`, starts with a year, a month and a day written as
/// whole numbers DAX's `DATE` takes without error, and the closing parenthesis.
fn literal_date(rest: &[char]) -> bool {
    let text: String = rest.iter().take(32).collect();
    let Some((args, _)) = text.split_once(')') else {
        return false;
    };
    let parts: Vec<Option<u32>> = args.split(',').map(|p| p.trim().parse().ok()).collect();
    matches!(
        parts.as_slice(),
        [Some(y), Some(m), Some(d)] if (1900..=9999).contains(y) && (1..=12).contains(m) && (1..=31).contains(d)
    )
}

/// The body `root` with every subexpression it reads more than once bound to a variable at its
/// head, evaluated once in the body's own filter context (which is where each read evaluated
/// it), and every other written in place. Only a subexpression that cannot raise an error is
/// bound ([`cannot_raise`]): the engine evaluates a variable even where no branch reads it.
fn bind_shared(root: &str, entries: &[SharedEntry]) -> String {
    // A subexpression reads only those written before it, so each one's own judgement is
    // complete before any that reads it.
    let mut safe = vec![false; entries.len()];
    for (j, entry) in entries.iter().enumerate() {
        let text = entry.text.as_deref().unwrap_or_default();
        safe[j] = cannot_raise(text)
            && shared_reads(text)
                .iter()
                .all(|&i| safe.get(i).copied().unwrap_or(false));
    }
    // A subexpression reads only those written before it, so counting from the last counts
    // every read of each before its own; one written in place reads its own at every place.
    let mut reads = vec![0_usize; entries.len()];
    for i in shared_reads(root) {
        reads[i] += 1;
    }
    let mut binds = vec![false; entries.len()];
    for j in (0..entries.len()).rev() {
        let n = reads[j];
        if n == 0 {
            continue;
        }
        let text = entries[j].text.as_deref().unwrap_or_default();
        binds[j] = n > 1 && safe[j] && !trivially_shared(text);
        let times = if binds[j] { 1 } else { n };
        for i in shared_reads(text) {
            reads[i] += times;
        }
    }
    let mut bound: Vec<Option<usize>> = vec![None; entries.len()];
    let mut named = 0;
    for (i, &b) in binds.iter().enumerate() {
        if b {
            named += 1;
            bound[i] = Some(named);
        }
    }
    let mut head = String::new();
    for (entry, name) in entries.iter().zip(&bound) {
        if let Some(name) = name {
            let text = expand_shared(entry.text.as_deref().unwrap_or_default(), entries, &bound);
            let _ = write!(head, "VAR {SHARED_VAR}{name} = {text} ");
        }
    }
    let body = expand_shared(root, entries, &bound);
    if head.is_empty() {
        body
    } else {
        format!("({head}RETURN {body})")
    }
}

impl<'a> Emitter<'a> {
    const fn new(plan: &'a QueryPlan, name: &'a str) -> Self {
        Self {
            plan,
            name,
            vars: 0,
            row: None,
            cells: None,
            share: None,
        }
    }

    /// A measure's body, `emit`, with each subexpression it reads more than once written once,
    /// in a variable at the head of the body ([`bind_shared`]). Without this a condition,
    /// written with its null condition, and a calculation the body reads in several places
    /// double the text at each level of nesting. Only what is evaluated in the body's own
    /// filter context is shared: nothing inside a filter over a column's values or a table
    /// calculation's cells, and nothing that may raise an error (`ERROR`, or a function not in
    /// [`CANNOT_RAISE`]), which a branch may guard and the engine evaluates as a variable even
    /// where no branch reads it. Not used, `allowed` false, where the plan's own text holds the
    /// marks ([`holds_shared_marks`]).
    fn shared(
        &mut self,
        allowed: bool,
        emit: impl Fn(&mut Self) -> Result<String, DaxError>,
    ) -> Result<String, DaxError> {
        if !allowed {
            return emit(self);
        }
        self.share = Some(Vec::new());
        let root = emit(self);
        let entries = self.share.take().unwrap_or_default();
        Ok(bind_shared(&root?, &entries))
    }

    /// Whether `e` is written once while a body is shared ([`Self::shared`]).
    fn shareable(&self, e: &TypedExpr) -> bool {
        if self.share.is_none() || self.row.is_some() || self.cells.is_some() {
            return false;
        }
        if !matches!(
            e.node,
            ExprNode::Unary { .. }
                | ExprNode::Binary { .. }
                | ExprNode::If { .. }
                | ExprNode::Call { .. }
                | ExprNode::Aggregate { .. }
        ) {
            return false;
        }
        // An aggregate of a boolean is held as a table of one value ([`Self::value`]); it is
        // left in place, and so is whatever reads it.
        let mut table = false;
        crate::functions::visit(e, &mut |x| {
            table |=
                x.value_type == ScalarType::Boolean && matches!(x.node, ExprNode::Aggregate { .. });
        });
        !table
    }

    fn find_shared(&self, unknown: bool, e: &TypedExpr) -> Option<(usize, bool)> {
        self.share.as_ref().and_then(|entries| {
            entries
                .iter()
                .position(|s| s.unknown == unknown && s.node == *e)
                .map(|i| (i, entries[i].text.is_some()))
        })
    }

    /// Records `text` as the shared form of `e` and returns its marker; `text` itself when it
    /// raises an error, which is never shared.
    fn record_shared(&mut self, unknown: bool, e: &TypedExpr, text: String) -> String {
        if text.contains("ERROR(") {
            return text;
        }
        let Some(entries) = self.share.as_mut() else {
            return text;
        };
        entries.push(SharedEntry {
            unknown,
            node: e.clone(),
            text: Some(text),
        });
        shared_marker(entries.len() - 1)
    }

    fn expr(&mut self, e: &TypedExpr) -> Result<String, DaxError> {
        if !self.shareable(e) {
            return self.expr_text(e);
        }
        if let Some((i, _)) = self.find_shared(false, e) {
            return Ok(shared_marker(i));
        }
        let text = self.expr_text(e)?;
        Ok(self.record_shared(false, e, text))
    }

    /// A DAX condition that holds when Tableau's value of `e` is null, or `None` when it
    /// cannot be ([`Self::unknown_text`]), written once while a body is shared.
    fn unknown(&mut self, e: &TypedExpr) -> Result<Option<String>, DaxError> {
        if !self.shareable(e) {
            return self.unknown_text(e);
        }
        if let Some((i, known)) = self.find_shared(true, e) {
            return Ok(known.then(|| shared_marker(i)));
        }
        Ok(match self.unknown_text(e)? {
            Some(text) => Some(self.record_shared(true, e, text)),
            None => {
                if let Some(entries) = self.share.as_mut() {
                    entries.push(SharedEntry {
                        unknown: true,
                        node: e.clone(),
                        text: None,
                    });
                }
                None
            }
        })
    }

    fn misplaced(&self, node: &'static str) -> DaxError {
        DaxError::Misplaced {
            name: self.name.to_owned(),
            node,
        }
    }

    fn unsupported(&self, key: impl Into<String>) -> DaxError {
        DaxError::Unsupported {
            name: self.name.to_owned(),
            key: key.into(),
        }
    }

    fn var(&mut self, prefix: &str) -> String {
        self.vars += 1;
        format!("__{prefix}{}", self.vars)
    }

    /// `when` as an `IF` condition: Tableau takes the branch only when it is true, not null.
    fn condition(&mut self, when: &TypedExpr) -> Result<String, DaxError> {
        let v = self.expr(when)?;
        Ok(match self.boolean_unknown(when)? {
            Some(u) => format!("(NOT({u}) && {v})"),
            None => v,
        })
    }

    /// A DAX condition that holds when Tableau's value of `e` is null, or `None` when it
    /// cannot be. DAX has no blank boolean (`IF(c, BLANK(), FALSE())` is FALSE, and so is
    /// `ISBLANK` of it), so a boolean's null is computed from its operands, with SQL's
    /// three-valued logic for `AND` and `OR`; any other value is blank exactly when it is null.
    fn unknown_text(&mut self, e: &TypedExpr) -> Result<Option<String>, DaxError> {
        if !e.nullable {
            return Ok(None);
        }
        if e.value_type != ScalarType::Boolean {
            return Ok(Some(format!("ISBLANK({})", self.expr(e)?)));
        }
        Ok(match &e.node {
            ExprNode::Literal { value } => {
                matches!(value, Literal::Null).then(|| "TRUE()".to_owned())
            }
            ExprNode::Unary { operand, .. } => self.unknown(operand)?,
            ExprNode::Binary { op, left, right }
                if matches!(op, BinaryOperator::And | BinaryOperator::Or) =>
            {
                let ua = self.unknown(left)?;
                let ub = self.unknown(right)?;
                if ua.is_none() && ub.is_none() {
                    return Ok(None);
                }
                // The value that decides the result alone: FALSE for AND, TRUE for OR.
                let and = *op == BinaryOperator::And;
                let decides = |me: &mut Self, side: &TypedExpr, u: &Option<String>| {
                    let v = me.expr(side)?;
                    let v = if and { format!("NOT({v})") } else { v };
                    Ok::<_, DaxError>(match u {
                        Some(u) => format!("(NOT({u}) && {v})"),
                        None => v,
                    })
                };
                let da = decides(self, left, &ua)?;
                let db = decides(self, right, &ub)?;
                let either: Vec<&str> = [&ua, &ub]
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .collect();
                Some(format!("(({}) && NOT({da} || {db}))", either.join(" || ")))
            }
            ExprNode::Binary { left, right, .. } => {
                let parts: Vec<String> = [self.unknown(left)?, self.unknown(right)?]
                    .into_iter()
                    .flatten()
                    .collect();
                (!parts.is_empty()).then(|| format!("({})", parts.join(" || ")))
            }
            ExprNode::Call { function, args } => match (function, args.as_slice()) {
                (ScalarFunction::IsNull, _) => None,
                (ScalarFunction::IfNull, [x, y]) => match (self.unknown(x)?, self.unknown(y)?) {
                    (Some(a), Some(b)) => Some(format!("({a} && {b})")),
                    _ => None,
                },
                _ => {
                    let mut parts = Vec::new();
                    for a in args {
                        parts.extend(self.unknown(a)?);
                    }
                    (!parts.is_empty()).then(|| format!("({})", parts.join(" || ")))
                }
            },
            ExprNode::If {
                branches,
                otherwise,
            } => {
                let mut parts = Vec::new();
                for b in branches {
                    parts.push(self.condition(&b.when)?);
                    parts.push(
                        self.unknown(&b.then)?
                            .unwrap_or_else(|| "FALSE()".to_owned()),
                    );
                }
                parts.push(match otherwise {
                    Some(o) => self.unknown(o)?.unwrap_or_else(|| "FALSE()".to_owned()),
                    None => "TRUE()".to_owned(),
                });
                Some(if branches.len() == 1 {
                    format!("IF({})", parts.join(", "))
                } else {
                    format!("SWITCH(TRUE(), {})", parts.join(", "))
                })
            }
            _ => Some(format!("ISBLANK({})", self.expr(e)?)),
        })
    }

    /// [`Self::unknown`] for a boolean; `None` for any other type.
    fn boolean_unknown(&mut self, e: &TypedExpr) -> Result<Option<String>, DaxError> {
        if e.value_type == ScalarType::Boolean {
            self.unknown(e)
        } else {
            Ok(None)
        }
    }

    /// `e` held as one value (a measure's). DAX computes no blank boolean, but a table of one
    /// boolean column and at most one row converts to a scalar that is blank when the table is
    /// empty: so a boolean that can be null is `{value}`, kept only when its null condition is
    /// false. An aggregate of a boolean is already held this way.
    fn value(&mut self, e: &TypedExpr) -> Result<String, DaxError> {
        let v = self.expr(e)?;
        if e.value_type != ScalarType::Boolean || matches!(e.node, ExprNode::Aggregate { .. }) {
            return Ok(v);
        }
        Ok(match self.unknown(e)? {
            None => v,
            Some(u) => {
                let b = self.var("b");
                let n = self.var("u");
                format!("(VAR {b} = {v} VAR {n} = {u} RETURN FILTER({{{b}}}, NOT({n})))")
            }
        })
    }

    /// A boolean as an integer that DAX can order and carry through `CALCULATE`: 1 for true,
    /// 0 for false, blank for null.
    fn code(&mut self, e: &TypedExpr) -> Result<String, DaxError> {
        let v = self.expr(e)?;
        if matches!(e.node, ExprNode::Aggregate { .. }) {
            return Ok(self.code_of(&v, e.nullable));
        }
        Ok(match self.unknown(e)? {
            None => format!("IF({v}, 1, 0)"),
            Some(u) => format!("IF({u}, BLANK(), IF({v}, 1, 0))"),
        })
    }

    /// The code of a boolean `value` that is blank when null ([`boolean_code`]).
    fn code_of(&mut self, value: &str, nullable: bool) -> String {
        let b = if nullable {
            self.var("b")
        } else {
            String::new()
        };
        boolean_code(&b, value, nullable)
    }

    /// The boolean of a [`Self::code`], held as [`Self::value`] holds it ([`boolean_of`]).
    fn boolean_of_code(&mut self, code: &str) -> String {
        let c = self.var("c");
        boolean_of(&c, code, false)
    }

    /// MIN, MAX or ATTR of the boolean `value` over `rows`. DAX's MIN, MAX, MINX and MAXX
    /// refuse booleans, so the boolean is ranked by its code (false before true; blanks are
    /// ignored) and the result turned back into a boolean.
    fn boolean_extreme(
        &mut self,
        function: AggregateFunction,
        rows: &str,
        value: &str,
        nullable: bool,
    ) -> Result<String, DaxError> {
        let code = self.code_of(value, nullable);
        self.extreme_of_code(function, rows, &code)
    }

    /// [`Self::boolean_extreme`] of a boolean already held as its [`Self::code`] per row.
    fn extreme_of_code(
        &mut self,
        function: AggregateFunction,
        rows: &str,
        code: &str,
    ) -> Result<String, DaxError> {
        Ok(match function {
            AggregateFunction::Min => self.boolean_of_code(&format!("MINX({rows}, {code})")),
            AggregateFunction::Max => self.boolean_of_code(&format!("MAXX({rows}, {code})")),
            AggregateFunction::Attribute => {
                let lo = self.var("lo");
                let hi = self.var("hi");
                format!(
                    "(VAR {lo} = MINX({rows}, {code}) VAR {hi} = MAXX({rows}, {code}) \
                     RETURN FILTER({{{hi} = 1}}, NOT(ISBLANK({hi})) && {lo} = {hi}))"
                )
            }
            AggregateFunction::Count => format!("COALESCE(COUNTX({rows}, {code}), 0)"),
            other => {
                return Err(self.unsupported(format!(
                    "{} (boolean)",
                    crate::functions::aggregate_key(other)
                )));
            }
        })
    }

    /// The value of `e`; [`Self::expr`] writes it once while a body is shared.
    fn expr_text(&mut self, e: &TypedExpr) -> Result<String, DaxError> {
        Ok(match &e.node {
            ExprNode::Source { .. } => return Err(self.misplaced("a staged column")),
            ExprNode::Window { .. } => return Err(self.misplaced("a window aggregate")),
            ExprNode::Column { column } if self.row.is_some() => column_ref(column),
            ExprNode::Column { .. } => return Err(self.misplaced("a column outside an aggregate")),
            ExprNode::Lod { name } if self.row.is_some() => self
                .row
                .as_ref()
                .and_then(|vars| vars.get(name))
                .cloned()
                .ok_or_else(|| DaxError::Undefined {
                    name: self.name.to_owned(),
                    reference: name.clone(),
                })?,
            ExprNode::Lod { .. } => {
                return Err(self.misplaced("a level-of-detail value outside an aggregate"));
            }
            ExprNode::Cell { name } => {
                let h = self
                    .cells
                    .ok_or_else(|| self.misplaced("a cell outside a table calculation"))?
                    .get(name)
                    .ok_or_else(|| DaxError::Undefined {
                        name: self.name.to_owned(),
                        reference: name.clone(),
                    })?;
                format!("[{h}]")
            }
            ExprNode::Literal { value } => literal(value, self.name)?,
            ExprNode::Parameter { parameter, value } => slot(parameter, value, self.name)?,
            ExprNode::Unary { op, operand } => {
                let x = self.expr(operand)?;
                let apply = |v: &str| match op {
                    UnaryOperator::Neg => format!("-{v}"),
                    UnaryOperator::Not => format!("NOT({v})"),
                };
                // A boolean's null is carried by `unknown`, not by its value (see there).
                if *op == UnaryOperator::Not {
                    format!("({})", apply(&x))
                } else if operand.nullable {
                    let v = self.var("v");
                    format!(
                        "(VAR {v} = {x} RETURN IF(ISBLANK({v}), BLANK(), {}))",
                        apply(&v)
                    )
                } else {
                    format!("({})", apply(&x))
                }
            }
            ExprNode::Binary { op, left, right } => self.binary(*op, left, right)?,
            ExprNode::If {
                branches,
                otherwise,
            } => {
                let mut parts = Vec::new();
                for b in branches {
                    parts.push(self.condition(&b.when)?);
                    parts.push(self.expr(&b.then)?);
                }
                if let Some(o) = otherwise {
                    parts.push(self.expr(o)?);
                }
                if branches.len() == 1 {
                    format!("IF({})", parts.join(", "))
                } else {
                    format!("SWITCH(TRUE(), {})", parts.join(", "))
                }
            }
            ExprNode::Call { function, args } => self.call(*function, args, e.value_type)?,
            ExprNode::Aggregate {
                function,
                arg,
                percentile: None,
            } => self.aggregate(*function, arg)?,
            ExprNode::Aggregate {
                arg,
                percentile: Some(p),
                ..
            } => match &arg.node {
                ExprNode::Column { column } => {
                    let c = column_ref(column);
                    format!("IF(COUNT({c}) = 0, BLANK(), PERCENTILE.INC({c}, {p}))")
                }
                ExprNode::Lod { .. } => {
                    return Err(self.unsupported("AGG PERCENTILE (level of detail)"));
                }
                _ => return Err(self.unsupported("AGG PERCENTILE (condition)")),
            },
        })
    }

    fn binary(
        &mut self,
        op: BinaryOperator,
        left: &TypedExpr,
        right: &TypedExpr,
    ) -> Result<String, DaxError> {
        let l = self.expr(left)?;
        let r = self.expr(right)?;
        let nullable = left.nullable || right.nullable;
        if op == BinaryOperator::Div {
            return Ok(format!("DIVIDE({l}, {r})"));
        }
        if matches!(op, BinaryOperator::And | BinaryOperator::Or) {
            // Three-valued logic is carried by `unknown`: whenever the result is known, it is
            // the two-valued result of the operands' values, whatever an unknown one holds.
            let symbol = if op == BinaryOperator::And {
                "&&"
            } else {
                "||"
            };
            return Ok(format!("({l} {symbol} {r})"));
        }
        let symbol = match op {
            BinaryOperator::Add => "+",
            BinaryOperator::Sub => "-",
            BinaryOperator::Mul => "*",
            BinaryOperator::Eq => "=",
            BinaryOperator::Ne => "<>",
            BinaryOperator::Lt => "<",
            BinaryOperator::Le => "<=",
            BinaryOperator::Gt => ">",
            BinaryOperator::Ge => ">=",
            BinaryOperator::Div | BinaryOperator::And | BinaryOperator::Or => "",
        };
        // DAX's = ignores case; Tableau's text equality does not.
        if matches!(op, BinaryOperator::Eq | BinaryOperator::Ne)
            && left.value_type == ScalarType::String
        {
            let exact = |a: &str, b: &str| {
                if op == BinaryOperator::Eq {
                    format!("EXACT({a}, {b})")
                } else {
                    format!("NOT(EXACT({a}, {b}))")
                }
            };
            return Ok(exact(&l, &r));
        }
        // A comparison's null is carried by `unknown`, so only arithmetic needs the guard
        // (DAX reads BLANK() as zero there).
        if !nullable
            || !matches!(
                op,
                BinaryOperator::Add | BinaryOperator::Sub | BinaryOperator::Mul
            )
        {
            return Ok(format!("({l} {symbol} {r})"));
        }
        let a = self.var("l");
        let b = self.var("r");
        Ok(format!(
            "(VAR {a} = {l} VAR {b} = {r} RETURN IF(ISBLANK({a}) || ISBLANK({b}), BLANK(), {a} {symbol} {b}))"
        ))
    }

    fn call(
        &mut self,
        function: ScalarFunction,
        args: &[TypedExpr],
        value_type: ScalarType,
    ) -> Result<String, DaxError> {
        let mut a = Vec::new();
        for arg in args {
            a.push(self.expr(arg)?);
        }
        let guard = |me: &mut Self, x: &str, f: &dyn Fn(&str) -> String| {
            let v = me.var("d");
            format!(
                "(VAR {v} = {x} RETURN IF(ISBLANK({v}), BLANK(), {}))",
                f(&v)
            )
        };
        Ok(match (function, a.as_slice()) {
            (ScalarFunction::Abs, [x]) => guard(self, x, &|v| format!("ABS({v})")),
            (ScalarFunction::IsNull, [x]) => match self.boolean_unknown(&args[0])? {
                Some(u) => u,
                None if args[0].value_type == ScalarType::Boolean => "FALSE()".to_owned(),
                None => format!("ISBLANK({x})"),
            },
            (ScalarFunction::IfNull, [x, y]) => match self.boolean_unknown(&args[0])? {
                Some(u) => format!("IF({u}, {y}, {x})"),
                None => format!("COALESCE({x}, {y})"),
            },
            (ScalarFunction::DatePart { part: DatePart::My }, [x]) => {
                guard(self, x, &|v| format!("(YEAR({v}) * 100 + MONTH({v}))"))
            }
            (ScalarFunction::DatePart { part }, [x]) => {
                let f = match part {
                    DatePart::Year => "YEAR",
                    DatePart::Quarter => "QUARTER",
                    DatePart::Month => "MONTH",
                    DatePart::Day => "DAY",
                    DatePart::Hour => "HOUR",
                    DatePart::Minute => "MINUTE",
                    DatePart::Second => "SECOND",
                    other => return Err(self.unsupported(format!("DATEPART {other:?}"))),
                };
                guard(self, x, &|v| format!("{f}({v})"))
            }
            (ScalarFunction::DateTrunc { part }, [x]) => {
                let form: fn(&str) -> String = match part {
                    DatePart::Year => |v| format!("DATE(YEAR({v}), 1, 1)"),
                    DatePart::Quarter => {
                        |v| format!("DATE(YEAR({v}), (QUARTER({v}) - 1) * 3 + 1, 1)")
                    }
                    DatePart::Month => |v| format!("DATE(YEAR({v}), MONTH({v}), 1)"),
                    DatePart::Day => |v| format!("DATE(YEAR({v}), MONTH({v}), DAY({v}))"),
                    other => return Err(self.unsupported(format!("DATETRUNC {other:?}"))),
                };
                let _ = value_type;
                guard(self, x, &form)
            }
            (ScalarFunction::DaysBetween, [_, _]) => self.guarded(args, &a, |v| {
                format!("CONVERT(INT({}) - INT({}), DOUBLE)", v[0], v[1])
            }),
            (ScalarFunction::Week { start }, [_]) => {
                let code = match start {
                    DayOfWeek::Sunday => 1,
                    DayOfWeek::Monday => 2,
                    DayOfWeek::Tuesday => 12,
                    DayOfWeek::Wednesday => 13,
                    DayOfWeek::Thursday => 14,
                    DayOfWeek::Friday => 15,
                    DayOfWeek::Saturday => 16,
                };
                self.guarded(args, &a, |v| format!("WEEKNUM({}, {code})", v[0]))
            }
            (ScalarFunction::Weekday { start }, [_]) => self.guarded(args, &a, |v| {
                format!("(MOD(WEEKDAY({}, 1) - {}, 7) + 1)", v[0], start.number())
            }),
            (ScalarFunction::WeekTrunc { start }, [_]) => {
                self.guarded(args, &a, |v| week_start(&v[0], start))
            }
            (ScalarFunction::IsoWeek, [_]) => {
                self.guarded(args, &a, |v| format!("WEEKNUM({}, 21)", v[0]))
            }
            (
                ScalarFunction::FiscalDatePart { .. }
                | ScalarFunction::FiscalDateTrunc { .. }
                | ScalarFunction::FiscalWeek { .. },
                [_],
            ) => match crate::fiscal::dax(function, "_") {
                Some(_) => self.guarded(args, &a, |v| {
                    crate::fiscal::dax(function, &v[0]).unwrap_or_default()
                }),
                None => return Err(self.unsupported("a fiscal date part")),
            },
            (ScalarFunction::IsoWeekday, [_]) => {
                self.guarded(args, &a, |v| format!("WEEKDAY({}, 2)", v[0]))
            }
            (ScalarFunction::IsoYear, [_]) => self.guarded(args, &a, |v| {
                format!("YEAR({0} - WEEKDAY({0}, 3) + 3)", v[0])
            }),
            (ScalarFunction::IsoQuarter, [_]) => self.guarded(args, &a, |v| {
                format!("MIN(INT((WEEKNUM({}, 21) - 1) / 13) + 1, 4)", v[0])
            }),
            // DAX's dates begin in 1900, so an earlier result is blank (Tableau's is a date).
            (ScalarFunction::MakeDate, [_, _, _]) => {
                let r = self.var("r");
                self.guarded(args, &a, |v| {
                    let (y, m, d) = (&v[0], &v[1], &v[2]);
                    format!(
                        "IF(ABS({m}) <= 120000 && ABS({d}) <= 3660000 && {y} >= 1900 \
                         && {y} <= 9999 && ({y} - 1900) * 12 + {m} >= 1 \
                         && ({y} - 1900) * 12 + {m} <= 97200, VAR {r} = \
                         EDATE(DATE(1900, 1, 1), ({y} - 1900) * 12 + {m} - 1) + {d} - 1 \
                         RETURN IF({r} >= DATE(1900, 1, 1) && {r} <= DATE(9999, 12, 31), {r}))"
                    )
                })
            }
            (ScalarFunction::MakeTime, _) => return Err(self.unsupported("MAKETIME")),
            (ScalarFunction::DateParse { locale }, [_, s]) => {
                let reader = match args.first().map(|p| &p.node) {
                    Some(ExprNode::Literal {
                        value: Literal::String { value },
                    }) => crate::dateparse::reader(value).ok(),
                    _ => None,
                };
                let reader = reader.ok_or_else(|| self.unsupported("DATEPARSE (pattern)"))?;
                // Blank text has length 0, so no field reads a digit from it: blank.
                let t = self.var("s");
                let body = reader.dax(&t, locale, |p| self.var(p));
                format!("(VAR {t} = {s} RETURN {body})")
            }
            (ScalarFunction::MonthName, [_]) => self.guarded(args, &a, |v| {
                switch(&format!("MONTH({})", v[0]), &crate::sql::MONTHS)
            }),
            (ScalarFunction::WeekdayName, [_]) => self.guarded(args, &a, |v| {
                switch(&format!("WEEKDAY({}, 1)", v[0]), &crate::sql::WEEKDAYS)
            }),
            (ScalarFunction::DateDiff { part, start }, [_, _]) => {
                let form = match part {
                    DatePart::Year
                    | DatePart::Quarter
                    | DatePart::Month
                    | DatePart::Week
                    | DatePart::Day
                    | DatePart::Hour
                    | DatePart::Minute
                    | DatePart::Second => part,
                    DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                        return Err(self.unsupported("DATEDIFF (part)"));
                    }
                };
                self.guarded(args, &a, |v| date_diff(form, start, &v[0], &v[1]))
            }
            (ScalarFunction::DateAdd { part }, [_, _]) => {
                if args
                    .get(1)
                    .is_some_and(|d| d.value_type == ScalarType::DateTime)
                {
                    return Err(self.unsupported("DATEADD (date-time)"));
                }
                let form: fn(&str, &str) -> String = match part {
                    DatePart::Year => |n, d| format!("EDATE({d}, 12 * {n})"),
                    DatePart::Quarter => |n, d| format!("EDATE({d}, 3 * {n})"),
                    DatePart::Month => |n, d| format!("EDATE({d}, {n})"),
                    DatePart::Week => |n, d| format!("({d} + 7 * {n})"),
                    DatePart::Day => |n, d| format!("({d} + {n})"),
                    DatePart::Hour | DatePart::Minute | DatePart::Second => {
                        return Err(self.unsupported("DATEADD (time)"));
                    }
                    DatePart::Weekday | DatePart::My | DatePart::Mdy => {
                        return Err(self.unsupported("DATEADD (part)"));
                    }
                };
                self.guarded(args, &a, |v| form(&v[0], &v[1]))
            }
            (ScalarFunction::Round, [_]) => {
                self.guarded(args, &a, |v| format!("ROUND({}, 0)", v[0]))
            }
            (ScalarFunction::Round, [_, _]) => {
                self.guarded(args, &a, |v| format!("ROUND({}, {})", v[0], v[1]))
            }
            (ScalarFunction::Ceiling, [_]) => {
                self.guarded(args, &a, |v| format!("-INT(-{})", v[0]))
            }
            (ScalarFunction::Floor, [_]) => self.guarded(args, &a, |v| format!("INT({})", v[0])),
            (ScalarFunction::Sign, [_]) => self.guarded(args, &a, |v| format!("SIGN({})", v[0])),
            (ScalarFunction::Sqrt, [_]) => self.guarded(args, &a, |v| {
                format!("IF({0} < 0, BLANK(), SQRT({0}))", v[0])
            }),
            (ScalarFunction::Square, [_]) => {
                self.guarded(args, &a, |v| format!("POWER({}, 2)", v[0]))
            }
            (ScalarFunction::Exp, [_]) => self.guarded(args, &a, |v| {
                format!(
                    "IF({0} > {1}, BLANK(), EXP({0}))",
                    v[0],
                    crate::sql::EXP_LIMIT
                )
            }),
            (ScalarFunction::Ln, [_]) => self.guarded(args, &a, |v| {
                format!("IF({0} <= 0, BLANK(), LN({0}))", v[0])
            }),
            (ScalarFunction::Log, [_]) => self.guarded(args, &a, |v| {
                format!("IF({0} <= 0, BLANK(), LOG10({0}))", v[0])
            }),
            (ScalarFunction::Log, [_, _]) => self.guarded(args, &a, |v| {
                format!(
                    "IF({0} <= 0 || {1} <= 0 || {1} = 1, BLANK(), LOG({0}, {1}))",
                    v[0], v[1]
                )
            }),
            (ScalarFunction::Power, [_, _]) => self.guarded(args, &a, |v| {
                format!(
                    "IF(({0} < 0 && {1} <> INT({1})) || ({0} = 0 && {1} < 0), BLANK(), \
                     POWER({0}, {1}))",
                    v[0], v[1]
                )
            }),
            // QUOTIENT truncates toward zero, so the remainder takes the dividend's sign, as
            // Tableau's % does. MOD is avoided: it takes the divisor's sign.
            (ScalarFunction::Mod, [_, _]) => self.guarded(args, &a, |v| {
                format!(
                    "IF({1} = 0, BLANK(), {0} - {1} * QUOTIENT({0}, {1}))",
                    v[0], v[1]
                )
            }),
            (ScalarFunction::IntDiv, [_, _]) => self.guarded(args, &a, |v| {
                format!("IF({1} = 0, BLANK(), QUOTIENT({0}, {1}))", v[0], v[1])
            }),
            (ScalarFunction::Pi, []) => "PI()".to_owned(),
            (ScalarFunction::Radians, [_]) => {
                self.guarded(args, &a, |v| format!("RADIANS({})", v[0]))
            }
            (ScalarFunction::Degrees, [_]) => {
                self.guarded(args, &a, |v| format!("DEGREES({})", v[0]))
            }
            (ScalarFunction::Sin, [_]) => self.guarded(args, &a, |v| format!("SIN({})", v[0])),
            (ScalarFunction::Cos, [_]) => self.guarded(args, &a, |v| format!("COS({})", v[0])),
            (ScalarFunction::Tan, [_]) => self.guarded(args, &a, |v| format!("TAN({})", v[0])),
            (ScalarFunction::Cot, [_]) => self.guarded(args, &a, |v| {
                format!("IF({0} = 0, BLANK(), COT({0}))", v[0])
            }),
            (ScalarFunction::Asin, [_]) => self.guarded(args, &a, |v| {
                format!("IF(ABS({0}) > 1, BLANK(), ASIN({0}))", v[0])
            }),
            (ScalarFunction::Acos, [_]) => self.guarded(args, &a, |v| {
                format!("IF(ABS({0}) > 1, BLANK(), ACOS({0}))", v[0])
            }),
            (ScalarFunction::Atan, [_]) => self.guarded(args, &a, |v| format!("ATAN({})", v[0])),
            (ScalarFunction::Atan2, [_, _]) => self.guarded(args, &a, |v| {
                format!(
                    "IF({x} > 0, ATAN({y} / {x}), IF({x} < 0, IF({y} >= 0, ATAN({y} / {x}) + PI(), \
                     ATAN({y} / {x}) - PI()), IF({y} > 0, PI() / 2, IF({y} < 0, -PI() / 2, 0))))",
                    y = v[0],
                    x = v[1]
                )
            }),
            (ScalarFunction::Least, [_, _]) => {
                self.guarded(args, &a, |v| format!("IF({0} < {1}, {0}, {1})", v[0], v[1]))
            }
            (ScalarFunction::Greatest, [_, _]) => {
                self.guarded(args, &a, |v| format!("IF({0} > {1}, {0}, {1})", v[0], v[1]))
            }
            // DAX counts text in UTF-16 units, Spark in characters: these forms count
            // characters (see `Chars`).
            (ScalarFunction::Len, [_]) => {
                let c = self.chars();
                self.guarded(args, &a, |v| {
                    c.choose(&v[0], format!("LEN({})", v[0]), &c.n)
                })
            }
            (ScalarFunction::Left, [_, _]) => {
                let c = self.chars();
                self.guarded(args, &a, |v| {
                    let (s, k) = (&v[0], &v[1]);
                    let exact = format!("LEFT({s}, {})", c.units(s, k, &c.k1));
                    c.choose(s, format!("LEFT({s}, MAX({k}, 0))"), &exact)
                })
            }
            (ScalarFunction::Right, [_, _]) => {
                let c = self.chars();
                self.guarded(args, &a, |v| {
                    let (s, k) = (&v[0], &v[1]);
                    let kept = c.units(s, &format!("{} - MAX({k}, 0)", c.n), &c.k1);
                    let exact = format!("RIGHT({s}, LEN({s}) - {kept})");
                    c.choose(s, format!("RIGHT({s}, MAX({k}, 0))"), &exact)
                })
            }
            (ScalarFunction::Mid, [_, _]) => {
                let c = self.chars();
                self.guarded(args, &a, |v| {
                    let (s, k) = (&v[0], &v[1]);
                    let start = c.units(s, &format!("{k} - 1"), &c.k1);
                    let exact = format!("MID({s}, {start} + 1, LEN({s}))");
                    let body = c.choose(s, format!("MID({s}, {k}, LEN({s}))"), &exact);
                    format!("IF({k} < 1, BLANK(), {body})")
                })
            }
            (ScalarFunction::Mid, [_, _, _]) => {
                let c = self.chars();
                let (from, to) = (self.var("from"), self.var("to"));
                self.guarded(args, &a, |v| {
                    let (s, k, m) = (&v[0], &v[1], &v[2]);
                    let exact = format!(
                        "(VAR {from} = {} VAR {to} = {} RETURN MID({s}, {from} + 1, {to} - {from}))",
                        c.units(s, &format!("{k} - 1"), &c.k1),
                        c.units(s, &format!("{k} - 1 + MAX({m}, 0)"), &c.k2),
                    );
                    let body = c.choose(s, format!("MID({s}, {k}, MAX({m}, 0))"), &exact);
                    format!("IF({k} < 1, BLANK(), {body})")
                })
            }
            // DAX maps case one character to one (ß stays ß); Spark and Tableau (assumed) map
            // fully (ß becomes SS): measured in the cross-engine check.
            (ScalarFunction::Upper, _) => return Err(self.unsupported("UPPER")),
            (ScalarFunction::Lower, _) => return Err(self.unsupported("LOWER")),
            (ScalarFunction::Trim, _) => return Err(self.unsupported("TRIM")),
            (ScalarFunction::LTrim, _) => return Err(self.unsupported("LTRIM")),
            (ScalarFunction::RTrim, _) => return Err(self.unsupported("RTRIM")),
            (ScalarFunction::Contains, [_, _]) => self.guarded(args, &a, |v| {
                format!("CONTAINSSTRINGEXACT({}, {})", v[0], v[1])
            }),
            (ScalarFunction::StartsWith, _) => return Err(self.unsupported("STARTSWITH")),
            (ScalarFunction::EndsWith, _) => return Err(self.unsupported("ENDSWITH")),
            (ScalarFunction::Find, [_, _]) => {
                let c = self.chars();
                self.guarded(args, &a, |v| {
                    let (s, sub) = (&v[0], &v[1]);
                    let found = format!("FIND({sub}, {s}, 1, 0)");
                    c.choose(s, found.clone(), &c.position(&found))
                })
            }
            (ScalarFunction::Find, [_, _, _]) => {
                let c = self.chars();
                self.guarded(args, &a, |v| {
                    let (s, sub, start) = (&v[0], &v[1], &v[2]);
                    let from = c.units(s, &format!("{start} - 1"), &c.k1);
                    let exact = c.position(&format!(
                        "FIND({sub}, {s}, IF({start} < 1, {start}, {from} + 1), 0)"
                    ));
                    let body = c.choose(s, format!("FIND({sub}, {s}, {start}, 0)"), &exact);
                    // DAX's FIND of an empty sub is 0 once start passes the text; Spark's is 1.
                    format!("IF(LEN({sub}) = 0, 1, {body})")
                })
            }
            (ScalarFunction::Replace, [_, _, _]) => self.guarded(args, &a, |v| {
                format!("SUBSTITUTE({}, {}, {})", v[0], v[1], v[2])
            }),
            (ScalarFunction::Concat, [_, _]) => {
                self.guarded(args, &a, |v| format!("({} & {})", v[0], v[1]))
            }
            (ScalarFunction::Split, _) => return Err(self.unsupported("SPLIT")),
            (ScalarFunction::Space, [_]) => {
                self.guarded(args, &a, |v| format!("REPT(\" \", MAX({}, 0))", v[0]))
            }
            (ScalarFunction::Ascii, [_]) => self.guarded(args, &a, |v| {
                format!("IF(LEN({0}) = 0, BLANK(), UNICODE({0}))", v[0])
            }),
            (ScalarFunction::Char, [_]) => self.guarded(args, &a, |v| {
                format!("IF({0} < 1, BLANK(), UNICHAR({0}))", v[0])
            }),
            (ScalarFunction::RegexpMatch, _) => return Err(self.unsupported("REGEXP_MATCH")),
            (ScalarFunction::RegexpExtract, _) => return Err(self.unsupported("REGEXP_EXTRACT")),
            (ScalarFunction::RegexpReplace, _) => return Err(self.unsupported("REGEXP_REPLACE")),
            (ScalarFunction::RegexpExtractNth, _) => {
                return Err(self.unsupported("REGEXP_EXTRACT_NTH"));
            }
            (ScalarFunction::Proper, _) => return Err(self.unsupported("PROPER")),
            (ScalarFunction::FindNth, _) => return Err(self.unsupported("FINDNTH")),
            (ScalarFunction::Str, [_])
                if args
                    .first()
                    .is_some_and(|x| x.value_type == ScalarType::Real) =>
            {
                self.guarded(args, &a, |v| {
                    format!(
                        "IF({0} = TRUNC({0}) && ABS({0}) < 1E15, FORMAT({0}, \"0\", \"en-US\"), \
                         ERROR({1}))",
                        v[0],
                        string(WHOLE_STR_REFUSAL)
                    )
                })
            }
            (ScalarFunction::Str, [_])
                if args
                    .first()
                    .is_some_and(|x| x.value_type == ScalarType::Date) =>
            {
                self.guarded(args, &a, |v| {
                    format!("FORMAT({}, \"yyyy-MM-dd\", \"en-US\")", v[0])
                })
            }
            (ScalarFunction::StrPlaces { .. }, _) => {
                return Err(self.unsupported("STR (real of few places)"));
            }
            (ScalarFunction::Str, [_]) => {
                self.guarded(args, &a, |v| format!("FORMAT({}, \"0\")", v[0]))
            }
            // The culture is named so that the model's cannot change the decimal point.
            (ScalarFunction::Str, [_, _]) => {
                let pattern = match args.get(1).and_then(crate::functions::str_digits) {
                    Some(0) => "0",
                    Some(_) => "0.0",
                    None => {
                        return Err(self.misplaced("STR of a real with digits that are not 0 or 1"));
                    }
                };
                self.guarded(&args[..1], &a[..1], |v| {
                    format!("FORMAT({}, \"{pattern}\", \"en-US\")", v[0])
                })
            }
            (ScalarFunction::ToInteger, [_]) => {
                if args
                    .first()
                    .is_some_and(|x| x.value_type == ScalarType::String)
                {
                    return Err(self.unsupported("INT (text)"));
                }
                self.guarded(args, &a, |v| format!("TRUNC({})", v[0]))
            }
            (ScalarFunction::ToReal, [_]) => {
                if args
                    .first()
                    .is_some_and(|x| x.value_type == ScalarType::String)
                {
                    return Err(self.unsupported("FLOAT (text)"));
                }
                self.guarded(args, &a, |v| format!("CONVERT({}, DOUBLE)", v[0]))
            }
            (ScalarFunction::ToDate, [_]) => self.guarded(args, &a, |v| {
                format!("DATE(YEAR({0}), MONTH({0}), DAY({0}))", v[0])
            }),
            (ScalarFunction::ToDateTime, [x]) => x.clone(),
            (ScalarFunction::InMembers, _) => return Err(self.unsupported("IN MEMBERS")),
            _ => return Err(self.misplaced("a call with the wrong number of arguments")),
        })
    }

    /// `form` of the arguments, each bound to a variable, and BLANK() when one that can be
    /// blank is: DAX reads BLANK() as zero or empty text where Tableau's result is null.
    fn guarded(
        &mut self,
        args: &[TypedExpr],
        texts: &[String],
        form: impl FnOnce(&[String]) -> String,
    ) -> String {
        let mut vars = Vec::new();
        let mut binds = String::new();
        let mut blanks = Vec::new();
        for (arg, text) in args.iter().zip(texts) {
            let v = self.var("a");
            let _ = write!(binds, "VAR {v} = {text} ");
            if arg.nullable {
                blanks.push(format!("ISBLANK({v})"));
            }
            vars.push(v);
        }
        let body = form(&vars);
        if blanks.is_empty() {
            format!("({binds}RETURN {body})")
        } else {
            format!(
                "({binds}RETURN IF({}, BLANK(), {body}))",
                blanks.join(" || ")
            )
        }
    }

    fn chars(&mut self) -> Chars {
        Chars {
            starts: self.var("st"),
            n: self.var("n"),
            r: self.var("r"),
            k1: self.var("k"),
            k2: self.var("k"),
        }
    }

    fn aggregate(
        &mut self,
        function: AggregateFunction,
        arg: &TypedExpr,
    ) -> Result<String, DaxError> {
        match &arg.node {
            ExprNode::Column { column } => self.value_aggregate(function, column, arg),
            ExprNode::Lod { name } => {
                let plan = self.plan;
                let lod = plan.lods.iter().find(|l| &l.name == name).ok_or_else(|| {
                    DaxError::Undefined {
                        name: self.name.to_owned(),
                        reference: name.clone(),
                    }
                })?;
                self.lod_aggregate(function, lod, arg)
            }
            // A condition on parameters' values filters one column each (P6); one on values
            // the query computes filters the combinations of the columns it reads (L5).
            ExprNode::If {
                branches,
                otherwise,
            } if self.row.is_none() => match (
                crate::expr::query_time_parts(arg),
                branches.as_slice(),
                otherwise,
            ) {
                (Some((value, tests)), [branch], _) => {
                    self.conditioned_aggregate(function, value, &branch.then, &tests)
                }
                (None, [branch], None) => match &branch.then.node {
                    ExprNode::Column { column } => {
                        self.conditional_aggregate(function, &branch.when, column, &branch.then)
                    }
                    _ => Err(self.misplaced("an aggregate of an expression (not a model column)")),
                },
                _ => Err(self.misplaced("an aggregate of an expression (not a model column)")),
            },
            _ if self.row.is_none() => match crate::expr::extreme_over_one_column(function, arg) {
                Some(column) => self.extreme_over(function, column, arg),
                None => Err(self.misplaced("an aggregate of an expression (not a model column)")),
            },
            _ => Err(self.misplaced("an aggregate of an expression (not a model column)")),
        }
    }

    /// `MIN`, `MAX` or `ATTR` of `arg` over the distinct values of the one model column it
    /// reads ([`crate::expr::extreme_over_one_column`]), `arg` computed in the row context of
    /// each value. The argument is true or false and is ranked by its [`Self::code`], which is
    /// blank where Tableau's comparison is null (a null column value), so that value is ignored
    /// as Tableau's `MIN` and `MAX` ignore it.
    fn extreme_over(
        &mut self,
        function: AggregateFunction,
        column: &ColumnRef,
        arg: &TypedExpr,
    ) -> Result<String, DaxError> {
        let rows = format!("VALUES({})", column_ref(column));
        self.row = Some(BTreeMap::new());
        let code = self.code(arg);
        self.row = None;
        self.extreme_of_code(function, &rows, &code?)
    }

    /// An aggregate of `value` over the rows where every test holds (rule P6 of
    /// `docs/spikes/parameters.md`): each test filters one model column, by `TREATAS` of one
    /// value when it is an equality with a value that cannot be null and compares exactly, by
    /// `FILTER` of the exact comparison over the values `TREATAS` narrows to when it is an
    /// equality of text with such a value, else by `FILTER` over the column's distinct values
    /// (a condition over one column and parameters' values always so);
    /// `KEEPFILTERS` intersects it with the view's filters and grouping on that column.
    fn conditioned_aggregate(
        &mut self,
        function: AggregateFunction,
        value: &ColumnRef,
        typed: &TypedExpr,
        tests: &[crate::expr::QueryTimeTest<'_>],
    ) -> Result<String, DaxError> {
        use crate::expr::QueryTimeTest;
        let mut args = vec![self.value_aggregate(function, value, typed)?];
        for test in tests {
            let table = match *test {
                QueryTimeTest::Flag(column) => {
                    format!("TREATAS({{TRUE()}}, {})", column_ref(column))
                }
                QueryTimeTest::Over { column, test } => {
                    self.row = Some(BTreeMap::new());
                    let condition = self.condition(test);
                    self.row = None;
                    format!("FILTER(ALL({}), {})", column_ref(column), condition?)
                }
                QueryTimeTest::Compare {
                    column,
                    column_type,
                    test,
                    constant,
                } => {
                    let exact = matches!(
                        constant.value_type,
                        ScalarType::Integer
                            | ScalarType::Date
                            | ScalarType::DateTime
                            | ScalarType::Boolean
                    );
                    let equality = matches!(
                        test.node,
                        ExprNode::Binary {
                            op: BinaryOperator::Eq,
                            ..
                        }
                    );
                    if equality && exact && !constant.nullable && column_type == constant.value_type
                    {
                        format!(
                            "TREATAS({{{}}}, {})",
                            self.expr(constant)?,
                            column_ref(column)
                        )
                    } else {
                        self.row = Some(BTreeMap::new());
                        let condition = self.condition(test);
                        self.row = None;
                        let condition = condition?;
                        let c = column_ref(column);
                        if equality
                            && !constant.nullable
                            && constant.value_type == ScalarType::String
                            && column_type == ScalarType::String
                        {
                            // `TREATAS` narrows to the values equal but for case (an index
                            // lookup); the exact comparison runs on what is left, not on
                            // every distinct value of the column.
                            format!(
                                "FILTER(CALCULATETABLE(VALUES({c}), TREATAS({{{}}}, {c})), \
                                 {condition})",
                                self.expr(constant)?
                            )
                        } else {
                            format!("FILTER(ALL({c}), {condition})")
                        }
                    }
                }
            };
            args.push(format!("KEEPFILTERS({table})"));
        }
        Ok(format!("CALCULATE({})", args.join(", ")))
    }

    /// `AGG(IF c THEN x END)` where `c` compares the row's columns with values the query
    /// computes (rule L5 of `docs/spikes/data-model.md`): each value once, in a variable, and
    /// `AGG(x)` over the cell's rows whose columns satisfy `c`, by filtering the distinct
    /// combinations of those columns (an approved form; never the table). A row where `c` is
    /// null or false contributes nothing, as the null of `IF` without `ELSE` does in Tableau.
    fn conditional_aggregate(
        &mut self,
        function: AggregateFunction,
        when: &TypedExpr,
        column: &ColumnRef,
        value: &TypedExpr,
    ) -> Result<String, DaxError> {
        let mut lods: Vec<String> = Vec::new();
        let mut columns: Vec<String> = Vec::new();
        crate::functions::visit(when, &mut |e| match &e.node {
            ExprNode::Lod { name } if !lods.contains(name) => lods.push(name.clone()),
            ExprNode::Column { column } => {
                let c = column_ref(column);
                if !columns.contains(&c) {
                    columns.push(c);
                }
            }
            _ => {}
        });
        if columns.is_empty() {
            return Err(self.misplaced("a conditional aggregate whose condition reads no column"));
        }
        let mut binds = String::new();
        let mut vars = BTreeMap::new();
        for name in lods {
            let lod = self
                .plan
                .lods
                .iter()
                .find(|l| l.name == name)
                .ok_or_else(|| DaxError::Undefined {
                    name: self.name.to_owned(),
                    reference: name.clone(),
                })?;
            if !matches!(lod.realization, LodRealization::Query { .. }) || !lod.iterate.is_empty() {
                return Err(self.misplaced("a row-level value that is not one value of the query"));
            }
            let v = self.var("f");
            let _ = write!(binds, "VAR {v} = [{}] ", escape_name(&name));
            vars.insert(name, v);
        }
        let aggregate = self.value_aggregate(function, column, value)?;
        self.row = Some(vars);
        let condition = self.condition(when);
        self.row = None;
        let condition = condition?;
        let value = format!(
            "CALCULATE({aggregate}, KEEPFILTERS(FILTER(ALL({}), {condition})))",
            columns.join(", ")
        );
        Ok(if binds.is_empty() {
            value
        } else {
            format!("({binds}RETURN {value})")
        })
    }

    /// An aggregate of the model column `column`, whose values are `value`'s: DAX's MIN, MAX and
    /// the comparison of ATTR refuse booleans, so a boolean's are ranked by its code
    /// ([`Self::boolean_extreme`]) over the column's distinct values. The same form whether the
    /// aggregate is plain or filtered by a condition (P6, L5).
    fn value_aggregate(
        &mut self,
        function: AggregateFunction,
        column: &ColumnRef,
        value: &TypedExpr,
    ) -> Result<String, DaxError> {
        let c = column_ref(column);
        match function {
            AggregateFunction::Min | AggregateFunction::Max | AggregateFunction::Attribute
                if value.value_type == ScalarType::Boolean =>
            {
                self.boolean_extreme(function, &format!("VALUES({c})"), &c, value.nullable)
            }
            AggregateFunction::Min | AggregateFunction::Max
                if value.value_type == ScalarType::String =>
            {
                self.text_extreme(function, column)
            }
            other => self.column_aggregate(other, &c),
        }
    }

    /// `MIN` or `MAX` of the text column `column`, in Tableau's order: the extreme of its rank
    /// column ([`QueryPlan::text_ranks`]), which orders it by the workbook's collation, then the
    /// text at that rank. The model's own `MIN` of text compares by the model's collation,
    /// which is not Tableau's. Values the collation counts as one share a rank, and the model
    /// holds them as one member (the planner blocks a column with values that differ only in
    /// case where Tableau keeps them apart, `caseVariants`). A null has a null rank, which the
    /// extreme skips; no rank, no value.
    fn text_extreme(
        &mut self,
        function: AggregateFunction,
        column: &ColumnRef,
    ) -> Result<String, DaxError> {
        let Some(rank) = self
            .plan
            .text_ranks
            .iter()
            .find(|r| &r.column == column)
            .map(|r| column_ref(&r.rank))
        else {
            return Err(self.unsupported(crate::functions::text_extreme_key(function)));
        };
        let c = column_ref(column);
        let r = self.var("r");
        let extreme = if function == AggregateFunction::Min {
            "MIN"
        } else {
            "MAX"
        };
        Ok(format!(
            "(VAR {r} = {extreme}({rank}) RETURN IF(ISBLANK({r}), BLANK(), \
             CALCULATE(MIN({c}), {rank} = {r})))"
        ))
    }

    fn column_aggregate(
        &mut self,
        function: AggregateFunction,
        column: &str,
    ) -> Result<String, DaxError> {
        Ok(match function {
            AggregateFunction::Sum => format!("SUM({column})"),
            AggregateFunction::Avg => format!("AVERAGE({column})"),
            AggregateFunction::Min => format!("MIN({column})"),
            AggregateFunction::Max => format!("MAX({column})"),
            AggregateFunction::Count => format!("COALESCE(COUNTA({column}), 0)"),
            AggregateFunction::CountD => format!("COALESCE(DISTINCTCOUNTNOBLANK({column}), 0)"),
            AggregateFunction::Attribute => {
                format!("IF(MIN({column}) = MAX({column}), MIN({column}))")
            }
            AggregateFunction::Median => format!("MEDIAN({column})"),
            // Tableau's sample statistics are null below two values, the population ones
            // without values; DAX's raise an error or return zero there.
            AggregateFunction::Stdev => {
                format!("IF(COUNT({column}) < 2, BLANK(), STDEV.S({column}))")
            }
            AggregateFunction::StdevP => {
                format!("IF(COUNT({column}) = 0, BLANK(), STDEV.P({column}))")
            }
            AggregateFunction::Var => format!("IF(COUNT({column}) < 2, BLANK(), VAR.S({column}))"),
            AggregateFunction::VarP => {
                format!("IF(COUNT({column}) = 0, BLANK(), VAR.P({column}))")
            }
            other => return Err(self.unsupported(crate::functions::aggregate_key(other))),
        })
    }

    /// An aggregate, over the view cell, of a level-of-detail value: one value per distinct
    /// combination of the combined grain within the cell.
    fn lod_aggregate(
        &mut self,
        function: AggregateFunction,
        lod: &LodValue,
        arg: &TypedExpr,
    ) -> Result<String, DaxError> {
        let table = table_ref(&self.plan.table);
        if let Some(key) = crate::functions::statistic_of_lod(function) {
            return Err(self.unsupported(key));
        }
        // The value is constant over the cell only where the aggregate iterates nothing; else
        // the extreme of a text would need Tableau's order, which no rank gives this value.
        if arg.value_type == ScalarType::String
            && matches!(function, AggregateFunction::Min | AggregateFunction::Max)
            && !lod.iterate.is_empty()
        {
            return Err(self.unsupported(crate::functions::text_extreme_key(function)));
        }
        let boolean = arg.value_type == ScalarType::Boolean;
        match &lod.realization {
            LodRealization::Column { column } => {
                let c = column_ref(column);
                // The value is constant within a combination, so aggregates that ignore
                // multiplicity read the column directly.
                if lod.iterate.is_empty()
                    || matches!(
                        function,
                        AggregateFunction::Min
                            | AggregateFunction::Max
                            | AggregateFunction::CountD
                            | AggregateFunction::Attribute
                    )
                {
                    return match function {
                        AggregateFunction::Sum | AggregateFunction::Avg => {
                            if lod.iterate.is_empty() {
                                Ok(format!("MIN({c})"))
                            } else {
                                self.column_aggregate(function, &c)
                            }
                        }
                        AggregateFunction::Count if lod.iterate.is_empty() && boolean => {
                            Ok(format!("IF(ISBLANK(COUNTA({c})), 0, 1)"))
                        }
                        AggregateFunction::Count if lod.iterate.is_empty() => {
                            Ok(format!("IF(ISBLANK(MIN({c})), 0, 1)"))
                        }
                        AggregateFunction::Min
                        | AggregateFunction::Max
                        | AggregateFunction::Attribute
                            if boolean =>
                        {
                            self.boolean_extreme(
                                function,
                                &format!("VALUES({c})"),
                                &c,
                                arg.nullable,
                            )
                        }
                        other => self.column_aggregate(other, &c),
                    };
                }
                let mut keys: Vec<String> = lod.iterate.iter().map(column_ref).collect();
                keys.push(c.clone());
                let rows = format!("SUMMARIZE({table}, {})", keys.join(", "));
                self.iterate(function, &rows, &c, arg)
            }
            LodRealization::Query { .. } => {
                let value = format!("[{}]", escape_name(&lod.name));
                if lod.iterate.is_empty() {
                    return Ok(match function {
                        AggregateFunction::Sum
                        | AggregateFunction::Avg
                        | AggregateFunction::Min
                        | AggregateFunction::Max
                        | AggregateFunction::Attribute => value,
                        AggregateFunction::Count | AggregateFunction::CountD => {
                            format!("IF(ISBLANK({value}), 0, 1)")
                        }
                        other => {
                            return Err(self.unsupported(crate::functions::aggregate_key(other)));
                        }
                    });
                }
                let keys: Vec<String> = lod.iterate.iter().map(column_ref).collect();
                let rows = format!("SUMMARIZE({table}, {})", keys.join(", "));
                self.iterate(function, &rows, &value, arg)
            }
        }
    }

    fn iterate(
        &mut self,
        function: AggregateFunction,
        rows: &str,
        value: &str,
        arg: &TypedExpr,
    ) -> Result<String, DaxError> {
        if arg.value_type == ScalarType::Boolean
            && matches!(
                function,
                AggregateFunction::Min
                    | AggregateFunction::Max
                    | AggregateFunction::Attribute
                    | AggregateFunction::Count
            )
        {
            return self.boolean_extreme(function, rows, value, arg.nullable);
        }
        Ok(match function {
            AggregateFunction::Sum => format!("SUMX({rows}, {value})"),
            AggregateFunction::Avg => format!("AVERAGEX({rows}, {value})"),
            AggregateFunction::Min => format!("MINX({rows}, {value})"),
            AggregateFunction::Max => format!("MAXX({rows}, {value})"),
            AggregateFunction::Count => format!("COALESCE(COUNTX({rows}, {value}), 0)"),
            AggregateFunction::Attribute => {
                let t = self.var("t");
                format!(
                    "(VAR {t} = {rows} RETURN IF(MINX({t}, {value}) = MAXX({t}, {value}), MINX({t}, {value})))"
                )
            }
            other => {
                return Err(self.unsupported(format!(
                    "{} (level of detail)",
                    crate::functions::aggregate_key(other)
                )));
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_names_slot_carries_its_domain_and_writes_only_nonempty_conditions() {
        let members: Vec<String> = ["B", "A\"q", "C,d", "E", "D"].map(str::to_owned).into();
        let form = SlotForm::MemberCondition {
            column: "[Measure Names]".to_owned(),
            members: members.clone(),
        };
        let id = "control:filter:W/1";
        let slot = filter_slot(id, &form).unwrap();
        let (_, mark) = slot.split_once(SLOT_VALUE).unwrap();
        let mark = mark
            .strip_prefix(FILTER_SLOT)
            .unwrap()
            .strip_suffix(SLOT_CLOSE)
            .unwrap();
        assert_eq!(decode_form(mark), Some(form.clone()));

        let literals = |ids: &[&str]| {
            ids.iter()
                .map(|id| Literal::String {
                    value: (*id).into(),
                })
                .collect()
        };
        let all: Vec<_> = members.iter().map(String::as_str).collect();
        let mut superset = all.clone();
        superset.push("outside");
        let selected = vec!["B".to_owned(), "C,d".to_owned(), "D".to_owned()];
        let cases = [
            (FilterPredicate::All, MeasureNamesState::All, Some("TRUE()")),
            (
                FilterPredicate::not_members(vec![]),
                MeasureNamesState::All,
                Some("TRUE()"),
            ),
            (
                FilterPredicate::members(literals(&all)),
                MeasureNamesState::All,
                Some("TRUE()"),
            ),
            (
                FilterPredicate::members(literals(&["C,d", "A\"q", "outside"])),
                MeasureNamesState::In(vec!["A\"q".to_owned(), "C,d".to_owned()]),
                Some("[Measure Names] IN {\"A\"\"q\", \"C,d\"}"),
            ),
            (
                FilterPredicate::not_members(literals(&["E", "A\"q"])),
                MeasureNamesState::In(selected),
                Some("[Measure Names] IN {\"B\", \"C,d\", \"D\"}"),
            ),
            (FilterPredicate::Empty, MeasureNamesState::Empty, None),
            (
                FilterPredicate::members(vec![]),
                MeasureNamesState::Empty,
                None,
            ),
            (
                FilterPredicate::members(literals(&["outside"])),
                MeasureNamesState::Empty,
                None,
            ),
            (
                FilterPredicate::not_members(literals(&all)),
                MeasureNamesState::Empty,
                None,
            ),
            (
                FilterPredicate::not_members(literals(&superset)),
                MeasureNamesState::Empty,
                None,
            ),
        ];
        for (predicate, normal, text) in cases {
            assert_eq!(measure_names_state(&predicate, &members), normal);
            let slot = form_text(&form, &predicate, id);
            match text {
                Some(text) => assert_eq!(slot.unwrap(), text),
                None => assert!(matches!(slot, Err(DaxError::Template { .. })), "{slot:?}"),
            }
            let state: State = [(id.to_owned(), predicate.into())].into_iter().collect();
            for outcome in [false, true] {
                let test = InputTest::IsEmpty {
                    input: id.to_owned(),
                    members: members.clone(),
                    outcome,
                };
                assert_eq!(
                    crate::template::holds(&test, &state),
                    (normal == MeasureNamesState::Empty) == outcome,
                );
            }
        }
    }

    #[test]
    fn aggregate_calls_count_whole_words_outside_literals_and_names() {
        let text = "EVALUATE SUMMARIZECOLUMNS('T'[a], \"@m1\", CALCULATE(SUM('T'[x])), \
                    \"@m2\", sumx(VALUES('T'[b]), MAX ('T'[y])), \
                    \"@m3\", [COUNT(x)] + 'SUM(t'''[c] + LEN(\"MIN(\"\"x\") + T.SUM(1))";
        // CALCULATE, SUM, sumx and MAX; not the bracketed name, the quoted table name, the string,
        // SUMMARIZECOLUMNS or a dotted name.
        assert_eq!(aggregate_calls(text), 4);
        assert_eq!(aggregate_calls(""), 0);
        assert_eq!(aggregate_calls("\"SUM("), 0);
        assert_eq!(aggregate_calls("[COUNTROWS(]"), 0);
        assert_eq!(aggregate_calls("COUNTROWS(T)+DISTINCTCOUNT(T[a])"), 2);
    }

    #[test]
    fn literals() {
        assert_eq!(
            literal(
                &Literal::Date {
                    value: "2021-03-04".to_owned()
                },
                "f"
            ),
            Ok("DATE(2021, 3, 4)".to_owned())
        );
        assert_eq!(
            literal(
                &Literal::DateTime {
                    value: "2021-03-04T05:06:07".to_owned()
                },
                "f"
            ),
            Ok("DATE(2021, 3, 4) + TIME(5, 6, 7)".to_owned())
        );
        assert_eq!(
            literal(
                &Literal::String {
                    value: "a\"b".to_owned()
                },
                "f"
            ),
            Ok("\"a\"\"b\"".to_owned())
        );
        assert!(
            literal(
                &Literal::Date {
                    value: "2021-03".to_owned()
                },
                "f"
            )
            .is_err()
        );
    }

    #[test]
    fn every_node_is_emitted_exactly_when_the_function_table_has_a_dax_form() {
        use crate::functions::{Engine, samples, unsupported};
        let value = |t: ScalarType| TypedExpr {
            value_type: t,
            nullable: true,
            node: ExprNode::Literal {
                value: match t {
                    ScalarType::Boolean => Literal::Boolean { value: true },
                    ScalarType::Integer => Literal::Integer { value: 1 },
                    ScalarType::Real => Literal::Real {
                        value: "1.5".to_owned(),
                    },
                    ScalarType::String => Literal::String {
                        value: "a".to_owned(),
                    },
                    ScalarType::Date => Literal::Date {
                        value: "2021-03-04".to_owned(),
                    },
                    ScalarType::DateTime => Literal::DateTime {
                        value: "2021-03-04T05:06:07".to_owned(),
                    },
                },
            },
        };
        let column = |t: ScalarType| TypedExpr {
            value_type: t,
            nullable: true,
            node: ExprNode::Column {
                column: ColumnRef {
                    table: "t".to_owned(),
                    column: "c".to_owned(),
                },
            },
        };
        let plan = QueryPlan {
            table: "t".to_owned(),
            group_by: Vec::new(),
            computed_dimensions: Vec::new(),
            computed_filters: Vec::new(),
            filters: Vec::new(),
            measure_filters: Vec::new(),
            measure_names: None,
            lods: Vec::new(),
            measures: Vec::new(),
            table_calcs: Vec::new(),
            table_calc_filters: Vec::new(),
            full_ranges: Vec::new(),
            padded_along: Vec::new(),
            dense_along: Vec::new(),
            row_existence: rfm_ir::plan::RowExistence {
                rule: ExistenceRule::Rows,
                column: "@rows".to_owned(),
            },
            grains: Vec::new(),
            result: Vec::new(),
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        };
        let my = TypedExpr {
            value_type: ScalarType::Integer,
            nullable: true,
            node: ExprNode::Call {
                function: ScalarFunction::DatePart { part: DatePart::My },
                args: vec![column(ScalarType::DateTime)],
            },
        };
        let mut emitter = Emitter::new(&plan, "f");
        emitter.row = Some(BTreeMap::new());
        assert_eq!(
            emitter.expr(&my).unwrap(),
            "(VAR __d1 = 't'[c] RETURN IF(ISBLANK(__d1), BLANK(), (YEAR(__d1) * 100 + MONTH(__d1))))"
        );
        for sample in samples(&value, &column) {
            if matches!(sample.node, ExprNode::Window { .. }) {
                continue;
            }
            let missing = unsupported(&sample, Engine::Dax);
            let emitted = Emitter::new(&plan, "f").expr(&sample);
            assert_eq!(
                emitted.is_ok(),
                missing.is_empty(),
                "{:?}: {emitted:?}, table: {missing:?}",
                sample.node
            );
        }
    }

    #[test]
    fn numbers_are_exact_and_never_form_a_comment() {
        let lit = |l: Literal| literal(&l, "f");
        let real = |v: &str| {
            lit(Literal::Real {
                value: v.to_owned(),
            })
        };
        assert_eq!(lit(Literal::Integer { value: -5 }), Ok("(-5)".to_owned()));
        assert_eq!(
            lit(Literal::Integer { value: i64::MIN }),
            Ok("(-9223372036854775807 - 1)".to_owned())
        );
        assert_eq!(real("1e-7"), Ok("0.0000001".to_owned()));
        assert_eq!(real("-2.50"), Ok("(-2.5)".to_owned()));
        for bad in ["NaN", "inf", "1e999", "1,5", "0x1", " 1"] {
            assert!(real(bad).is_err(), "{bad}");
        }

        let plan = QueryPlan {
            table: "t".to_owned(),
            group_by: Vec::new(),
            computed_dimensions: Vec::new(),
            computed_filters: Vec::new(),
            filters: Vec::new(),
            measure_filters: Vec::new(),
            measure_names: None,
            lods: Vec::new(),
            measures: Vec::new(),
            table_calcs: Vec::new(),
            table_calc_filters: Vec::new(),
            full_ranges: Vec::new(),
            padded_along: Vec::new(),
            dense_along: Vec::new(),
            row_existence: rfm_ir::plan::RowExistence {
                rule: ExistenceRule::Rows,
                column: "@rows".to_owned(),
            },
            grains: Vec::new(),
            result: Vec::new(),
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        };
        let negated = TypedExpr {
            value_type: ScalarType::Integer,
            nullable: false,
            node: ExprNode::Unary {
                op: UnaryOperator::Neg,
                operand: Box::new(TypedExpr {
                    value_type: ScalarType::Integer,
                    nullable: false,
                    node: ExprNode::Literal {
                        value: Literal::Integer { value: -5 },
                    },
                }),
            },
        };
        let text = Emitter::new(&plan, "f").expr(&negated);
        assert_eq!(text, Ok("(-(-5))".to_owned()));
    }

    #[test]
    fn dates_are_calendar_dates_that_date_reads_as_written() {
        let date = |v: &str| {
            literal(
                &Literal::Date {
                    value: v.to_owned(),
                },
                "f",
            )
        };
        let stamp = |v: &str| {
            literal(
                &Literal::DateTime {
                    value: v.to_owned(),
                },
                "f",
            )
        };
        assert_eq!(date("1900-01-01"), Ok("DATE(1900, 1, 1)".to_owned()));
        // DATE(1899, 12, 31) is 3799-12-31 in DAX.
        for bad in [
            "1899-12-31",
            "0001-01-01",
            "2021-02-30",
            "2021-13-01",
            "+021-01-01",
        ] {
            assert!(date(bad).is_err(), "{bad}");
        }
        assert!(stamp("2021-01-01T24:00:00").is_err());
        assert!(stamp("2021-01-01T10:00:00.5").is_err());
        assert!(stamp("2021-01-01 10:00:00").is_err());
    }

    #[test]
    fn names_are_escaped() {
        let c = ColumnRef {
            table: "O'Brien".to_owned(),
            column: "a]b".to_owned(),
        };
        assert_eq!(column_ref(&c), "'O''Brien'[a]]b]");
    }

    /// Two grains: the first by `m` alone with a count, the second by `m` and the boolean `b`
    /// (or, with `b_everywhere`, both by `m` and `b`) with the count and a boolean measure.
    fn across_grains(nullable: bool, b_everywhere: bool) -> QueryPlan {
        let col = |c: &str| ColumnRef {
            table: "t".to_owned(),
            column: c.to_owned(),
        };
        let id = |s: &str| NodeId::root(rfm_ir::NodeKind::new("ci"), s);
        let result = |name: &str, value_type, source| ResultColumn {
            name: name.to_owned(),
            instance: id(name),
            oracle_field: format!("[d].[{name}]"),
            value_type,
            source,
        };
        let aggregate = |function, value_type, column: &str, nullable| TypedExpr {
            value_type,
            nullable,
            node: ExprNode::Aggregate {
                function,
                arg: Box::new(TypedExpr {
                    value_type,
                    nullable: true,
                    node: ExprNode::Column {
                        column: col(column),
                    },
                }),
                percentile: None,
            },
        };
        let first = if b_everywhere {
            vec![col("m"), col("b")]
        } else {
            vec![col("m")]
        };
        QueryPlan {
            table: "t".to_owned(),
            group_by: vec![col("m"), col("b")],
            computed_dimensions: Vec::new(),
            computed_filters: Vec::new(),
            filters: Vec::new(),
            measure_filters: Vec::new(),
            measure_names: None,
            lods: Vec::new(),
            measures: vec![
                rfm_ir::plan::Measure {
                    name: "n".to_owned(),
                    instance: id("n"),
                    expr: aggregate(AggregateFunction::Count, ScalarType::Integer, "m", false),
                },
                rfm_ir::plan::Measure {
                    name: "x".to_owned(),
                    instance: id("x"),
                    expr: aggregate(AggregateFunction::Max, ScalarType::Boolean, "b", nullable),
                },
            ],
            table_calcs: Vec::new(),
            table_calc_filters: Vec::new(),
            full_ranges: Vec::new(),
            padded_along: Vec::new(),
            dense_along: Vec::new(),
            row_existence: rfm_ir::plan::RowExistence {
                rule: ExistenceRule::Rows,
                column: "@rows".to_owned(),
            },
            grains: vec![
                rfm_ir::plan::GrainSet {
                    group_by: first,
                    measures: vec!["n".to_owned()],
                    panes: vec![0],
                    measure_names: None,
                    measure_values: false,
                    absent: Vec::new(),
                    computed_by: BTreeMap::new(),
                },
                rfm_ir::plan::GrainSet {
                    group_by: vec![col("m"), col("b")],
                    measures: vec!["n".to_owned(), "x".to_owned()],
                    panes: vec![1],
                    measure_names: None,
                    measure_values: false,
                    absent: Vec::new(),
                    computed_by: BTreeMap::new(),
                },
            ],
            result: vec![
                result("@grain", ScalarType::Integer, ResultSource::Grain),
                result(
                    "m",
                    ScalarType::Date,
                    ResultSource::GroupBy { column: col("m") },
                ),
                result(
                    "b",
                    ScalarType::Boolean,
                    ResultSource::GroupBy { column: col("b") },
                ),
                result(
                    "n",
                    ScalarType::Integer,
                    ResultSource::Measure {
                        name: "n".to_owned(),
                    },
                ),
                result(
                    "x",
                    ScalarType::Boolean,
                    ResultSource::Measure {
                        name: "x".to_owned(),
                    },
                ),
            ],
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        }
    }

    #[test]
    fn a_boolean_some_grain_lacks_crosses_the_union_as_its_code() {
        let code =
            |v: &str| format!("(VAR __k = {v} RETURN IF(ISBLANK(__k), BLANK(), IF(__k, 1, 0)))");
        let back = |v: &str, t: u8| {
            format!("(VAR __k = {v} RETURN FILTER({{__k = {t}}}, NOT(ISBLANK(__k))))")
        };
        let pad = "CONVERT(BLANK(), INTEGER)";
        for nullable in [true, false] {
            let q = query(&across_grains(nullable, false)).unwrap();
            // The grain with the column carries its code, the grain without an integer blank.
            assert!(q.contains(&format!("\"@g2\", {}", code("'t'[b]"))), "{q}");
            assert!(q.contains(&format!("\"@g2\", {pad}")), "{q}");
            // A column every grain has, and a measure that is not a boolean, stay as they are.
            assert!(q.contains("\"@g1\", 't'[m]"), "{q}");
            // A boolean measure is coded null-safe only when it can be null.
            let measure = if nullable {
                code("[@m2]")
            } else {
                "IF([@m2], 1, 0)".to_owned()
            };
            assert!(q.contains(&format!("\"@m2\", {measure}")), "{q}");
            assert!(q.contains(&format!("\"@m2\", {pad}")), "{q}");
            // The final projection turns both back, unknown staying blank.
            assert!(q.contains(&format!("\"b\", {}", back("[@g2]", 1))), "{q}");
            assert!(q.contains(&format!("\"x\", {}", back("[@m2]", 1))), "{q}");
            assert!(q.contains("ORDER BY [@grain], [m], [b]"), "{q}");
        }
        let swapped = query_with(
            &across_grains(true, false),
            Some(Deviation::BooleanGrainCodeSwapped),
        )
        .unwrap();
        assert!(
            swapped.contains(&format!("\"b\", {}", back("[@g2]", 0))),
            "{swapped}"
        );
        assert_eq!(
            swapped.replace("{__k = 0}", "{__k = 1}"),
            query(&across_grains(true, false)).unwrap()
        );
        // Measure Values would union the decoded value again, where the engine reads a blank
        // true-or-false value as false: refused.
        let mut unpivoted = across_grains(true, false);
        let x = unpivoted.result.pop().unwrap();
        unpivoted.result.push(ResultColumn {
            source: ResultSource::MeasureValues {
                members: vec![rfm_ir::plan::MeasureValuesMember {
                    name: x.oracle_field.clone(),
                    label: x.name.clone(),
                    instance: x.instance.clone(),
                    source: x.source.clone(),
                }],
            },
            ..x
        });
        let refused = query(&unpivoted).unwrap_err().to_string();
        assert!(refused.contains("across grains"), "{refused}");
    }

    #[test]
    fn a_boolean_every_grain_has_stays_plain() {
        let q = query(&across_grains(true, true)).unwrap();
        assert!(q.contains("\"@g2\", 't'[b]"), "{q}");
        assert!(q.contains("\"b\", [@g2]"), "{q}");
        // The measure only the second grain has is still coded.
        assert!(
            q.contains("\"x\", (VAR __k = [@m2] RETURN FILTER({__k = 1}"),
            "{q}"
        );
        // A view at one grain codes nothing.
        let mut one = across_grains(true, true);
        one.grains.clear();
        one.result.remove(0);
        let q = query(&one).unwrap();
        assert!(!q.contains("__k"), "{q}");
    }

    /// A map at two levels: the first grain by state, the second by state and city, each
    /// drawing the generated latitude `lat` (the city-level geocode's average); with `computed`,
    /// the state grain computes it as `lat state`, the state-level geocode's average.
    fn levels(computed: bool) -> QueryPlan {
        let col = |c: &str| ColumnRef {
            table: "t".to_owned(),
            column: c.to_owned(),
        };
        let id = |s: &str| NodeId::root(rfm_ir::NodeKind::new("ci"), s);
        let result = |name: &str, value_type, source| ResultColumn {
            name: name.to_owned(),
            instance: id(name),
            oracle_field: format!("[d].[{name}]"),
            value_type,
            source,
        };
        let average = |name: &str, column: &str| rfm_ir::plan::Measure {
            name: name.to_owned(),
            instance: id(name),
            expr: TypedExpr {
                value_type: ScalarType::Real,
                nullable: true,
                node: ExprNode::Aggregate {
                    function: AggregateFunction::Avg,
                    arg: Box::new(TypedExpr {
                        value_type: ScalarType::Real,
                        nullable: true,
                        node: ExprNode::Column {
                            column: col(column),
                        },
                    }),
                    percentile: None,
                },
            },
        };
        let grain = |group_by: Vec<ColumnRef>, panes: Vec<usize>, by: Option<&str>| {
            rfm_ir::plan::GrainSet {
                group_by,
                measures: vec!["lat".to_owned()],
                panes,
                measure_names: None,
                measure_values: false,
                absent: Vec::new(),
                computed_by: by
                    .map(|v| BTreeMap::from([("lat".to_owned(), v.to_owned())]))
                    .unwrap_or_default(),
            }
        };
        let mut measures = vec![average("lat", "lat city")];
        if computed {
            measures.push(average("lat state", "lat state"));
        }
        QueryPlan {
            table: "t".to_owned(),
            group_by: vec![col("state"), col("city")],
            computed_dimensions: Vec::new(),
            computed_filters: Vec::new(),
            filters: Vec::new(),
            measure_filters: Vec::new(),
            measure_names: None,
            lods: Vec::new(),
            measures,
            table_calcs: Vec::new(),
            table_calc_filters: Vec::new(),
            full_ranges: Vec::new(),
            padded_along: Vec::new(),
            dense_along: Vec::new(),
            row_existence: rfm_ir::plan::RowExistence {
                rule: ExistenceRule::Rows,
                column: "@rows".to_owned(),
            },
            grains: vec![
                grain(vec![col("state")], vec![1], computed.then_some("lat state")),
                grain(vec![col("state"), col("city")], vec![2], None),
            ],
            result: vec![
                result("@grain", ScalarType::Integer, ResultSource::Grain),
                result(
                    "state",
                    ScalarType::String,
                    ResultSource::GroupBy {
                        column: col("state"),
                    },
                ),
                result(
                    "city",
                    ScalarType::String,
                    ResultSource::GroupBy {
                        column: col("city"),
                    },
                ),
                result(
                    "lat",
                    ScalarType::Real,
                    ResultSource::Measure {
                        name: "lat".to_owned(),
                    },
                ),
            ],
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        }
    }

    #[test]
    fn a_grain_computes_a_measure_by_another_under_its_name() {
        let q = query(&levels(true)).unwrap();
        // The state grain evaluates the state-level measure under the result measure's helper;
        // the city grain the result measure itself.
        assert!(q.contains("\"@m1\", [lat state]"), "{q}");
        assert!(q.contains("\"@m1\", [lat]"), "{q}");
        assert_eq!(q.matches("\"@m1\", [lat state]").count(), 1, "{q}");
        // The computing measure is defined, but is no column of the union and no result.
        assert!(q.contains("MEASURE 't'[lat state] ="), "{q}");
        assert!(!q.contains("@m2"), "{q}");
        assert!(q.contains("\"lat\", [@m1]"), "{q}");
        // A place that did not geocode is a row with a null coordinate, as Tableau lists it:
        // nothing refuses the query.
        assert!(!q.contains("__guarded"), "{q}");
        assert!(runtime_guards(&levels(true)).is_empty());
        // Without it, the text is what it was: each grain evaluates the result measure.
        let plain = query(&levels(false)).unwrap();
        assert_eq!(plain.matches("\"@m1\", [lat]").count(), 2, "{plain}");
        let mut empty = levels(true);
        empty.grains[0].computed_by.clear();
        empty.measures.pop();
        assert_eq!(query(&empty).unwrap(), plain);
        assert!(!plain.contains("__guarded"), "{plain}");
    }

    #[test]
    fn a_measure_computed_by_another_is_checked_not_repaired() {
        let refused = |plan: &QueryPlan, node: &str| {
            let e = query(plan).unwrap_err().to_string();
            assert!(e.contains(node), "{e}");
        };
        // A key the grain does not compute.
        let mut p = levels(true);
        p.grains[0].measures.clear();
        p.grains[0].measures.push("lat state".to_owned());
        refused(&p, "computed on a grain that lacks it");
        // A value the plan does not have.
        let mut p = levels(true);
        p.measures.pop();
        refused(&p, "computed by one the plan lacks");
        // A value of another type, or nullability.
        let mut p = levels(true);
        p.measures[1].expr.nullable = false;
        refused(&p, "of another type or nullability");
        // A key that is not numeric: no boolean or text is computed so.
        let mut p = levels(true);
        for m in &mut p.measures {
            m.expr.value_type = ScalarType::String;
            if let ExprNode::Aggregate { function, arg, .. } = &mut m.expr.node {
                *function = AggregateFunction::Max;
                arg.value_type = ScalarType::String;
                if let ExprNode::Column { column } = &arg.node {
                    p.text_ranks.push(rfm_ir::plan::TextRank {
                        column: column.clone(),
                        rank: ColumnRef {
                            table: column.table.clone(),
                            column: "rank".to_owned(),
                        },
                    });
                }
            }
        }
        p.result[3].value_type = ScalarType::String;
        refused(&p, "not numeric");
        // A count, as key or value: its empty-grain fill lives in its own expression.
        for i in [0, 1] {
            let mut p = levels(true);
            if let ExprNode::Aggregate { function, .. } = &mut p.measures[i].expr.node {
                *function = AggregateFunction::Count;
            }
            refused(&p, "a count computed by another");
        }
        // A value that is a grain's own measure, or that a result reads.
        let mut p = levels(true);
        p.grains[1].measures.push("lat state".to_owned());
        refused(&p, "is a grain's own");
        let mut p = levels(true);
        let mut read = p.result[3].clone();
        read.name = "lat state".to_owned();
        read.source = ResultSource::Measure {
            name: "lat state".to_owned(),
        };
        p.result.push(read);
        refused(&p, "is read");
        // A value before a measure that is not one: helper numbering would move.
        let mut p = levels(true);
        p.measures.swap(0, 1);
        refused(&p, "helper numbering");
        // Copies of one grain: grouped once, nowhere to compute it.
        let mut p = levels(true);
        p.grains[1].group_by = p.grains[0].group_by.clone();
        p.grains[1].computed_by = p.grains[0].computed_by.clone();
        refused(&p, "outside a union of grains");
    }

    #[test]
    fn grains_that_compute_a_measure_differently_are_not_copies() {
        let mut p = levels(true);
        p.grains[1].group_by = p.grains[0].group_by.clone();
        // Same grouping and measures, but only the first computes `lat` by another measure.
        assert!(!layer_copies(&p));
        assert!(differing_grains(&p));
        let q = query(&p).unwrap();
        assert!(q.contains("\"@m1\", [lat state]"), "{q}");
        assert!(q.contains("\"@m1\", [lat]"), "{q}");
        p.grains[0].computed_by.clear();
        p.measures.pop();
        assert!(layer_copies(&p));
    }

    fn bare_plan() -> QueryPlan {
        QueryPlan {
            table: "t".to_owned(),
            group_by: Vec::new(),
            computed_dimensions: Vec::new(),
            computed_filters: Vec::new(),
            filters: Vec::new(),
            measure_filters: Vec::new(),
            measure_names: None,
            lods: Vec::new(),
            measures: Vec::new(),
            table_calcs: Vec::new(),
            table_calc_filters: Vec::new(),
            full_ranges: Vec::new(),
            padded_along: Vec::new(),
            dense_along: Vec::new(),
            row_existence: rfm_ir::plan::RowExistence {
                rule: ExistenceRule::Rows,
                column: "@rows".to_owned(),
            },
            grains: Vec::new(),
            result: Vec::new(),
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        }
    }

    /// `IF inner > 0 THEN inner ELSE inner - 1 END`, `depth` times over `MIN([x])`: each level
    /// reads the one below three times and its condition twice (value and null condition).
    fn nest(depth: usize) -> TypedExpr {
        let typed = |node: ExprNode| TypedExpr {
            value_type: ScalarType::Integer,
            nullable: true,
            node,
        };
        let mut e = typed(ExprNode::Aggregate {
            function: AggregateFunction::Min,
            arg: Box::new(typed(ExprNode::Column {
                column: ColumnRef {
                    table: "t".to_owned(),
                    column: "x".to_owned(),
                },
            })),
            percentile: None,
        });
        let literal = |value: i64| TypedExpr {
            value_type: ScalarType::Integer,
            nullable: false,
            node: ExprNode::Literal {
                value: Literal::Integer { value },
            },
        };
        for _ in 0..depth {
            let when = TypedExpr {
                value_type: ScalarType::Boolean,
                nullable: true,
                node: ExprNode::Binary {
                    op: BinaryOperator::Gt,
                    left: Box::new(e.clone()),
                    right: Box::new(literal(0)),
                },
            };
            let less = typed(ExprNode::Binary {
                op: BinaryOperator::Sub,
                left: Box::new(e.clone()),
                right: Box::new(literal(1)),
            });
            e = typed(ExprNode::If {
                branches: vec![rfm_ir::plan::Branch { when, then: e }],
                otherwise: Some(Box::new(less)),
            });
        }
        e
    }

    #[test]
    fn a_nested_body_is_written_in_text_linear_in_its_depth() {
        let plan = bare_plan();
        let shared = |d: usize| {
            Emitter::new(&plan, "f")
                .shared(true, |e| e.value(&nest(d)))
                .unwrap()
        };
        let inlined = |d: usize| Emitter::new(&plan, "f").value(&nest(d)).unwrap();
        let sizes: Vec<usize> = (1..=8).map(|d| shared(d).len()).collect();
        let step = sizes[2] - sizes[1];
        for d in 2..sizes.len() {
            let grew = sizes[d] - sizes[d - 1];
            // Each level adds the same text, but for the digits of its variables' numbers.
            assert!(grew <= step + 8, "depth {}: {sizes:?}", d + 1);
        }
        // Without sharing the same nest more than doubles at each level.
        for d in 2..=8 {
            let (before, after) = (inlined(d - 1).len(), inlined(d).len());
            assert!(after * 10 > before * 18, "depth {d}: {before} -> {after}");
        }
        assert!(sizes[7] * 100 < inlined(8).len(), "{sizes:?}");
        // What is read more than once is a variable, read where the text read it; what is read
        // once stays in place.
        assert_eq!(
            shared(1),
            "(VAR __sv1 = MIN('t'[x]) RETURN IF((NOT((ISBLANK(__sv1))) && (__sv1 > 0)), __sv1, \
             (VAR __l1 = __sv1 VAR __r2 = 1 RETURN \
             IF(ISBLANK(__l1) || ISBLANK(__r2), BLANK(), __l1 - __r2))))"
        );
        assert!(!shared(8).contains(SHARED_OPEN) && !shared(8).contains(SHARED_CLOSE));
        // A variable is never only another's value or a number: those are written in place,
        // and what they read is counted at each place.
        let minus = |e: TypedExpr| TypedExpr {
            value_type: e.value_type,
            nullable: e.nullable,
            node: ExprNode::Unary {
                op: rfm_ir::plan::UnaryOperator::Neg,
                operand: Box::new(e),
            },
        };
        let one = TypedExpr {
            value_type: ScalarType::Integer,
            nullable: false,
            node: ExprNode::Literal {
                value: Literal::Integer { value: 1 },
            },
        };
        let gap = |left: TypedExpr| TypedExpr {
            value_type: ScalarType::Integer,
            nullable: true,
            node: ExprNode::Binary {
                op: BinaryOperator::Sub,
                left: Box::new(left),
                right: Box::new(minus(one.clone())),
            },
        };
        let deep = gap(gap(nest(6)));
        let written = Emitter::new(&plan, "f")
            .shared(true, |e| e.value(&deep))
            .unwrap();
        for var in written.split("VAR __sv").skip(1) {
            let value = var.split_once(" = ").map_or("", |(_, v)| v);
            let value = value.split(" VAR ").next().unwrap_or_default();
            let value = value.split(" RETURN ").next().unwrap_or_default();
            let core = value.trim_matches(|c| c == '(' || c == ')');
            let alias = core
                .strip_prefix("__sv")
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
            assert!(!alias && core != "-1", "{value} in {written}");
        }
        assert!(written.matches("(-1)").count() == 2, "{written}");
    }

    #[test]
    fn what_raises_an_error_or_is_held_as_a_table_is_written_where_it_is_read() {
        let plan = bare_plan();
        let typed = |value_type: ScalarType, node: ExprNode| TypedExpr {
            value_type,
            nullable: true,
            node,
        };
        let x = |value_type: ScalarType| {
            typed(
                value_type,
                ExprNode::Aggregate {
                    function: AggregateFunction::Max,
                    arg: Box::new(typed(
                        value_type,
                        ExprNode::Column {
                            column: ColumnRef {
                                table: "t".to_owned(),
                                column: "x".to_owned(),
                            },
                        },
                    )),
                    percentile: None,
                },
            )
        };
        // STR of a real raises an error off the whole numbers: a branch may guard it.
        let text = typed(
            ScalarType::String,
            ExprNode::Call {
                function: ScalarFunction::Str,
                args: vec![x(ScalarType::Real)],
            },
        );
        let twice = typed(
            ScalarType::String,
            ExprNode::Call {
                function: ScalarFunction::Concat,
                args: vec![text.clone(), text],
            },
        );
        let written = Emitter::new(&plan, "f")
            .shared(true, |e| e.value(&twice))
            .unwrap();
        assert_eq!(written.matches("ERROR(").count(), 2, "{written}");
        assert!(
            written.starts_with("(VAR __sv1 = MAX('t'[x]) "),
            "{written}"
        );
        // SQRT of a negative number raises in DAX: its guard is part of its own text, but a
        // condition around it may be the only guard there is, and the engine evaluates a
        // variable even where no branch reads it, so it is written at each read. What it
        // reads that cannot raise is still a variable.
        let root = typed(
            ScalarType::Real,
            ExprNode::Call {
                function: ScalarFunction::Sqrt,
                args: vec![x(ScalarType::Real)],
            },
        );
        let sum = typed(
            ScalarType::Real,
            ExprNode::Binary {
                op: BinaryOperator::Add,
                left: Box::new(root.clone()),
                right: Box::new(root),
            },
        );
        let written = Emitter::new(&plan, "f")
            .shared(true, |e| e.value(&sum))
            .unwrap();
        assert_eq!(written.matches("SQRT(").count(), 2, "{written}");
        assert_eq!(written.matches("VAR __sv").count(), 1, "{written}");
        assert!(
            written.starts_with("(VAR __sv1 = MAX('t'[x]) "),
            "{written}"
        );
        assert!(cannot_raise(
            "CALCULATE(SUM('a b'[c]), KEEPFILTERS(TREATAS({DATE(2023, 11, 30)}, 'a b'[Date])))"
        ));
        assert!(cannot_raise(
            "(VAR __l1 = MIN('t'[x]) RETURN (IF(ISBLANK(__l1), BLANK(), -__l1)))"
        ));
        assert!(cannot_raise("MIN('DATE(1, 2'[x]) & \"MID(\""));
        assert!(!cannot_raise("DATE(MIN('t'[y]), 1, 1)"));
        assert!(!cannot_raise("DATE(10000, 1, 1)"));
        assert!(!cannot_raise(
            "IF(MIN('t'[n]) >= 1, mid (MIN('t'[s]), MIN('t'[n]), 2))"
        ));
        // MAX of a boolean is a table of one value.
        let flag = x(ScalarType::Boolean);
        let both = typed(
            ScalarType::Boolean,
            ExprNode::Binary {
                op: BinaryOperator::And,
                left: Box::new(flag.clone()),
                right: Box::new(flag.clone()),
            },
        );
        let shared = Emitter::new(&plan, "f")
            .shared(true, |e| e.expr(&both))
            .unwrap();
        let inlined = Emitter::new(&plan, "f").expr(&both).unwrap();
        assert_eq!(shared, inlined);
    }
}
