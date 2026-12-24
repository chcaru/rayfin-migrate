use std::collections::BTreeMap;

use rfm_ir::gates::{Cell, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};

use crate::{
    comparison::{
        Candidate, Column, ColumnRole, NativeType, RowRole, SortKey, State, Visual,
        VisualComparison, WindowCheck,
        capture::{Status, WindowMode},
        compare_visual,
        values::{capture_hold, known_window, matching::Pair},
    },
    produce::{ColumnBinding, VisualBinding},
};

use super::{CountDisposition, CountPlan, QueryBoundary, QueryFailure, Reply, VisualResult};

mod projection;
use projection::SCHEMA;
pub use projection::{
    Atom, Band, ProjectedTable, ResultColumn, ResultRow, TypedResult, project_result,
};

fn scalar(answer: TypedResult) -> Option<usize> {
    let [
        ResultColumn {
            name,
            ty: NativeType::I64,
        },
    ] = answer.columns.as_slice()
    else {
        return None;
    };
    let [
        ResultRow {
            band: Band::Detail,
            cells,
        },
    ] = answer.rows.as_slice()
    else {
        return None;
    };
    let [Atom::Integer(count)] = cells.as_slice() else {
        return None;
    };
    (name == "[GroupCount]")
        .then(|| usize::try_from(*count).ok())
        .flatten()
}

fn engine(error: QueryFailure) -> Option<Reason> {
    match error {
        QueryFailure::Refused => Some(Reason::AppQueryRefused),
        QueryFailure::TimedOut => Some(Reason::QueryTimedOut),
        QueryFailure::MemoryLimit => Some(Reason::QueryMemoryLimit),
        QueryFailure::NotRun | QueryFailure::Incomplete => None,
    }
}

pub(super) fn measure_id(column: &ColumnBinding) -> Option<String> {
    let (id, role) = projection::semantic(column).ok()??;
    (role == ColumnRole::Measure).then_some(id)
}

impl VisualResult {
    pub(super) fn hold(id: &str, reason: Reason) -> Self {
        Self::from(id, VisualComparison::hold(reason))
    }

    pub(super) fn refused(id: &str, code: &str) -> Self {
        Self {
            refusal: Some(code.into()),
            ..Self::from(
                id,
                VisualComparison::new(Outcome::NotProduced, vec![Reason::Refused]),
            )
        }
    }

    fn from(id: &str, values: VisualComparison) -> Self {
        Self {
            id: id.into(),
            refusal: None,
            values,
            capture_detail_rows: None,
            candidate_detail_rows: None,
            full_count: None,
            count_disposition: None,
            window: WindowCheck::NotCompared,
        }
    }
}

/// Check the offline-only prefix without using its diagnostic as a value verdict.
/// `actual_order` attests identical precedence, directions, collation and null order.
/// The caller must supply a complete result and an independent count.
pub(crate) fn diagnose_window(
    visual: &Visual,
    table: &ProjectedTable,
    actual_order: &[SortKey],
    full_count: usize,
) -> WindowCheck {
    let detail = visual
        .record
        .rows
        .iter()
        .filter(|r| r.role == RowRole::Detail)
        .count();
    let mut rows = table.rows().iter().filter(|r| r.role == RowRole::Detail);
    let Some((left, right)) = detail
        .checked_sub(1)
        .and_then(|i| rows.nth(i).zip(rows.next()))
    else {
        return WindowCheck::NotCompared;
    };
    for key in actual_order {
        let Some((i, col)) = table
            .columns()
            .iter()
            .enumerate()
            .find(|(_, c)| c.id == key.column_id)
        else {
            return WindowCheck::NotCompared;
        };
        let a = &left.cells[i];
        let b = &right.cells[i];
        // A later tiebreaker cannot certify the cut if equally sorted real measures could
        // exchange order within the measure tolerance.
        if a == b
            && !matches!(a, Cell::Null)
            && col.role == ColumnRole::Measure
            && (col.ty == NativeType::F64
                || visual
                    .record
                    .columns
                    .iter()
                    .any(|c| c.id == col.id && c.ty == NativeType::F64))
        {
            return WindowCheck::NotCompared;
        }
        if a != b {
            break;
        }
    }
    visual.prefix_diagnostic(
        &Candidate::Complete {
            table: table.0.clone(),
            full_count: Some(full_count),
        },
        Some(actual_order),
    )
}

#[cfg(test)]
mod tests;

pub(super) fn decide<'a>(
    binding: &VisualBinding,
    observed: impl FnOnce() -> Result<(&'a Visual, &'a State), Reason>,
    app: Reply,
    no_reduction: bool,
    boundary: &mut impl QueryBoundary,
) -> VisualResult {
    let id = binding.visual.as_str();
    if let Some(reason) = app.revision.hold() {
        return VisualResult::hold(id, reason);
    }
    if let Some(reason) = app.result.as_ref().err().copied().and_then(engine) {
        return VisualResult::from(id, compare_visual(None, Candidate::Failed(reason)));
    }
    let (visual, state) = match observed() {
        Err(reason) => return VisualResult::hold(id, reason),
        Ok(bound) => bound,
    };
    if let Some(reason) = capture_hold(visual) {
        return VisualResult::hold(id, reason);
    }
    let reference_read = visual
        .record
        .columns
        .iter()
        .all(|c| c.ty != NativeType::Unread);
    let projected = match app.result {
        Err(QueryFailure::NotRun) => Err(Reason::QueryNotRun),
        Err(_) => Err(Reason::CompletenessUndecided),
        Ok(answer) => {
            projection::map_columns(&binding.columns, &answer.columns).and_then(|mapped| {
                schema(visual, &mapped.columns, answer.rows.is_empty())?;
                // Static ROW or SUMMARIZECOLUMNS cannot emit a total band.
                mapped.project(&answer.columns, answer.rows, false)
            })
        }
    };
    let candidate_rows = projected.as_ref().ok().map(|t| t.rows().len());
    let candidate_detail_rows = projected.as_ref().ok().map(|t| {
        t.rows()
            .iter()
            .filter(|row| row.role == RowRole::Detail)
            .count()
    });
    let windowed = known_window(visual);
    let mut result = match projected {
        Err(SCHEMA) => VisualResult::from(
            id,
            VisualComparison::new(Outcome::ProducedValuesFailed, vec![SCHEMA]),
        ),
        _ if windowed
            && (!reference_read
                || projected.is_err()
                || boundary
                    .engine_order(&binding.page, id)
                    .is_none_or(<[_]>::is_empty)) =>
        {
            VisualResult::hold(id, Reason::Windowed)
        }
        _ if !reference_read => VisualResult::hold(id, Reason::UnsupportedType),
        Err(reason) => VisualResult::hold(id, reason),
        Ok(projected) => {
            let count = boundary.count(count_plan(binding, state));
            if let Some(reason) = count.revision.hold() {
                VisualResult {
                    count_disposition: Some(CountDisposition::Unverified(count.revision)),
                    ..VisualResult::hold(id, reason)
                }
            } else {
                let (full_count, disposition) = match count.result {
                    Ok(answer) => scalar(answer)
                        .map_or((None, CountDisposition::InvalidShape), |n| {
                            (Some(n), CountDisposition::Read)
                        }),
                    Err(failure) => (None, CountDisposition::QueryFailed(failure)),
                };
                let mut result = if windowed {
                    let mut held = VisualResult::hold(id, Reason::Windowed);
                    if let (Some(n), Some(order)) =
                        (full_count, boundary.engine_order(&binding.page, id))
                    {
                        held.window = diagnose_window(visual, &projected, order, n);
                    }
                    held
                } else {
                    finish(id, visual, projected, full_count, no_reduction)
                };
                result.full_count = full_count;
                result.count_disposition = Some(disposition);
                result
            }
        }
    };
    result.values.candidate_rows = candidate_rows;
    result.candidate_detail_rows = candidate_detail_rows;
    if windowed || reference_read {
        result.values.reference_rows = Some(visual.record.rows.len());
        result.capture_detail_rows = Some(
            visual
                .record
                .rows
                .iter()
                .filter(|row| row.role == RowRole::Detail)
                .count(),
        );
    }
    result
}

fn count_plan<'a>(binding: &'a VisualBinding, state: &State) -> CountPlan<'a> {
    let filters = state
        .filters
        .value
        .iter()
        .filter(|f| f.scope != "visual" || f.owner_id == binding.visual.as_str())
        .cloned()
        .collect();
    CountPlan { binding, filters }
}

fn schema(visual: &Visual, columns: &[Column], app_empty: bool) -> Result<(), Reason> {
    let reference = &visual.record.columns;
    if visual.record.status == Status::NoData && reference.is_empty() {
        return Ok(());
    }
    let projected: BTreeMap<_, _> = columns.iter().map(|c| (c.id.as_str(), c)).collect();
    if reference.len() != projected.len()
        || reference.iter().any(|r| {
            projected
                .get(r.id.as_str())
                .is_none_or(|c| c.role != r.role)
        })
    {
        return Err(SCHEMA);
    }
    // Let the value rules decide completeness and emptiness without pairing unused types.
    if app_empty && visual.record.rows.is_empty() {
        return Ok(());
    }
    for r in reference {
        let c = projected.get(r.id.as_str()).ok_or(SCHEMA)?;
        if r.ty != NativeType::Unread
            && c.ty != NativeType::Unread
            && Pair::new(r.ty, c.ty, r.role == ColumnRole::Key).is_none()
        {
            return Err(SCHEMA);
        }
    }
    Ok(())
}

fn finish(
    id: &str,
    visual: &Visual,
    projected: ProjectedTable,
    full_count: Option<usize>,
    no_reduction: bool,
) -> VisualResult {
    let complete_claim = visual
        .record
        .window
        .as_ref()
        .is_some_and(|w| w.mode == WindowMode::Complete);
    let candidate = if full_count.is_none() && !(complete_claim && no_reduction) {
        Candidate::Held(Reason::CompletenessUndecided)
    } else {
        Candidate::Complete {
            table: projected.0,
            full_count,
        }
    };
    VisualResult::from(id, compare_visual(Some(visual), candidate))
}
