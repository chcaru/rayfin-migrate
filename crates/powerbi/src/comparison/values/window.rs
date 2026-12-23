use super::{
    Candidate, ColumnRole, NativeTable, NativeType, Outcome, Reason, RowRole, SortKey, Visual,
    WindowMode, judge_tables, matching,
};
use crate::comparison::Direction;

/// A first-N diagnostic, separate from the value verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCheck {
    /// Detail prefix and all total bands matched.
    Matched,
    /// The certified prefix or its totals differ.
    Mismatched,
    /// There is no comparable first-N prefix.
    NotCompared,
    /// There is no verdict on the prefix for the given reason.
    NotComparedFor(Reason),
}

impl Visual {
    /// Check only a certified zero-offset prefix. Supplying the candidate's actual order attests
    /// engine null handling and collation as well as key precedence and direction.
    #[must_use]
    pub fn prefix_diagnostic(
        &self,
        candidate: &Candidate,
        engine_order: Option<&[SortKey]>,
    ) -> WindowCheck {
        let (Some(window), Candidate::Complete { table, full_count }, Some(order)) =
            (&self.record.window, candidate, engine_order)
        else {
            return WindowCheck::NotCompared;
        };
        if !self.state_certified
            || window.mode != WindowMode::Prefix
            || window.offset != Some(0)
            || order.is_empty()
            || window.sort.as_deref() != Some(order)
            || full_count.is_some_and(|count| count != table.detail_groups())
        {
            return WindowCheck::NotCompared;
        }
        let Ok(reference) = NativeTable::from_capture(self) else {
            return WindowCheck::NotCompared;
        };
        let count = reference
            .rows
            .iter()
            .filter(|r| r.role == RowRole::Detail)
            .count();
        let all: Vec<_> = table
            .rows
            .iter()
            .filter(|r| r.role == RowRole::Detail)
            .collect();
        if count == 0
            || count >= all.len()
            || window
                .total_detail_rows
                .is_some_and(|expected| expected != all.len())
            || reference.bands() != table.bands()
        {
            return WindowCheck::NotCompared;
        }
        let Some(sort) = order
            .iter()
            .map(|key| {
                table
                    .columns
                    .iter()
                    .position(|c| c.id == key.column_id)
                    .map(|i| (i, key.direction))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return WindowCheck::NotCompared;
        };
        let atoms = |row: usize, i: usize| matching::atom(&all[row].cells[i], table.columns[i].ty);
        let bad_order = (1..all.len()).any(|right| {
            for &(i, direction) in &sort {
                let (Some(a), Some(b)) = (atoms(right - 1, i), atoms(right, i)) else {
                    return true;
                };
                if a == b {
                    continue;
                }
                // Null handling and text collation depend on the caller's engine.
                if a == matching::Atom::Null
                    || b == matching::Atom::Null
                    || table.columns[i].ty == NativeType::Text
                {
                    return false;
                }
                return match direction {
                    Direction::Asc => a > b,
                    Direction::Desc => a < b,
                };
            }
            false
        });
        let cut_is_unique = sort
            .iter()
            .find_map(|&(i, _)| {
                let (Some(a), Some(b)) = (atoms(count - 1, i), atoms(count, i)) else {
                    return Some(false);
                };
                let column = &table.columns[i];
                let Some(reference_column) = reference.columns.iter().find(|c| c.id == column.id)
                else {
                    return Some(false);
                };
                (a != b).then(|| {
                    !matching::sort_tied(
                        a,
                        b,
                        reference_column.ty,
                        column.ty,
                        column.role == ColumnRole::Key,
                    )
                })
            })
            .unwrap_or(false);
        if bad_order || !cut_is_unique {
            return WindowCheck::NotCompared;
        }
        let prefix = NativeTable {
            columns: table.columns.clone(),
            rows: all
                .into_iter()
                .take(count)
                .cloned()
                .chain(
                    table
                        .rows
                        .iter()
                        .filter(|r| r.role != RowRole::Detail)
                        .cloned(),
                )
                .collect(),
        };
        let verdict = judge_tables(&reference, &prefix);
        if verdict.reasons.contains(&Reason::MatchingUndecided) {
            return WindowCheck::NotComparedFor(Reason::MatchingUndecided);
        }
        match verdict.outcome {
            Outcome::ProducedValuesMatched => WindowCheck::Matched,
            Outcome::ProducedValuesFailed => WindowCheck::Mismatched,
            _ => WindowCheck::NotCompared,
        }
    }
}
