//! Windows anchored at one end of the partition (a running sum, `RUNNING_AVG`,
//! `WINDOW_SUM(x, FIRST(), 0)`, `WINDOW_MAX(x, 0, LAST())`), in blocks.
//!
//! The direct form, `SUMX(WINDOW(1, ABS, 0, REL, ...), ...)`, materializes a different window for
//! every row, so its cost grows with the square of the partition's rows: measured on Fabric, a
//! running sum over 5,000 result rows costs 0.6 s over the request floor, over 20,000 rows 9 s,
//! and over 100,000 rows it did not finish within a 120 s limit. Windows of a fixed size (a
//! moving sum, an offset), whole-partition windows, ranks and `ROWNUMBER` stay flat to 20,000
//! rows.
//!
//! In blocks, rows are numbered in the window's order within their partition and cut into blocks
//! of [`BLOCK`] rows. A row's value combines two parts, each cheap:
//!
//! - the aggregate of the earlier blocks of its partition: block aggregates are grouped once,
//!   paired with the earlier blocks of the same partition by a join (rows: the sum over
//!   partitions of the square of their blocks), and combined;
//! - a window of fixed shape back to the start of its own block: `WINDOW(-k, REL, 0, REL)`,
//!   where `k` is the row's position in its block.
//!
//! The aggregates are those that combine across blocks: sum, count, average (sum over count),
//! minimum and maximum. A window anchored at the last row combines the later blocks and a window
//! forward to the end of its block. Rows are numbered in the direct form's order, so both forms
//! see the same rows in the same order. The form applies only when the order and partition
//! columns cover the grain: then no two rows tie, and the numbering is the window's. Other
//! one-sided windows (an offset end, a median, a deviation) keep the direct form, and
//! [`quadratic`] gives the rows per partition at which each is measured within budget: the
//! planner blocks a worksheet whose partitions can hold more (`tableCalcQuadraticWindow`).

use std::collections::BTreeMap;

use rfm_ir::plan::{
    ColumnRef, FrameBound, QueryPlan, TableCalcFunction, TableCalcPlan, WindowFrame,
};

use super::{DaxError, column_ref};

/// Rows per block. The cost is about rows × `BLOCK` / 2 for the windows within blocks plus
/// (rows / `BLOCK`)² for pairing blocks; measured at 100,000 rows, blocks of 64, 128, 256 and
/// 512 cost 0.97, 1.07, 1.49 and 2.40 s over the floor.
pub(super) const BLOCK: usize = 128;

/// Which end of the partition the window is anchored at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    First,
    Last,
}

/// The aggregate over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aggregate {
    Sum,
    Count,
    Avg,
    Min,
    Max,
}

impl Aggregate {
    /// Per block: the helper column suffix and the iterator that computes it.
    fn parts(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Sum => &[("s", "SUMX")],
            Self::Count => &[("c", "COUNTX")],
            Self::Avg => &[("s", "SUMX"), ("c", "COUNTX")],
            Self::Min => &[("s", "MINX")],
            Self::Max => &[("s", "MAXX")],
        }
    }

    /// The iterator that combines block parts computed by `part`: counts and sums add up.
    fn combine(part: &str) -> &'static str {
        match part {
            "MINX" => "MINX",
            "MAXX" => "MAXX",
            _ => "SUMX",
        }
    }
}

/// Whether `calc` is a window anchored at one end of its partition whose aggregate combines
/// across blocks. A custom sort orders the rows by a measure's value, which the blocks'
/// numbering does not follow: it keeps the direct form.
fn one_sided(calc: &TableCalcPlan) -> Option<(Anchor, Aggregate)> {
    use TableCalcFunction as F;
    if calc.order_by.is_empty() || calc.sort.is_some() {
        return None;
    }
    let aggregate = match calc.function {
        F::RunningSum => return Some((Anchor::First, Aggregate::Sum)),
        F::WindowSum => Aggregate::Sum,
        F::WindowCount => Aggregate::Count,
        F::WindowAvg => Aggregate::Avg,
        F::WindowMin => Aggregate::Min,
        F::WindowMax => Aggregate::Max,
        _ => return None,
    };
    match calc.frame.as_ref()? {
        WindowFrame {
            start: FrameBound::First,
            end: FrameBound::Current { offset: 0 },
        } => Some((Anchor::First, aggregate)),
        WindowFrame {
            start: FrameBound::Current { offset: 0 },
            end: FrameBound::Last,
        } => Some((Anchor::Last, aggregate)),
        _ => None,
    }
}

/// Whether the order and partition columns of `calc` cover `grain`, so that no two rows tie.
fn covers(calc: &TableCalcPlan, grain: &[ColumnRef]) -> bool {
    grain
        .iter()
        .all(|c| calc.order_by.contains(c) || calc.partition_by.contains(c))
}

/// A table calculation whose direct form grows with the square of its partition's rows, and the
/// rows per partition at which that form is measured within budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Quadratic {
    /// The most rows per partition the form is measured within budget at.
    pub(crate) limit: u64,
    /// What the window computes, for a message.
    pub(crate) what: &'static str,
}

/// The cost class of `calc` in `plan` when the emitter writes it as a direct window from one end
/// of its partition to (an offset of) the current row; `None` when it writes a form whose cost
/// does not grow with the square of the rows (the blocked form, a whole-partition or moving
/// window, an offset, a rank, a row number).
///
/// The limits are the measured rows within about 1 s over the request floor, on Fabric over a
/// grouped result of a 1M-row table (`docs/spikes/scale.md`): a sum, count, average, minimum or
/// maximum costs 0.64 s over the floor at 5,000 rows and 9.4 s at 20,000; a median 0.85 s at
/// 2,000 and 8.0 s at 5,000 (a memory error at 20,000); a deviation or variance, which filters
/// the window before computing, 1.3 s at 2,000 and 11.6 s at 5,000.
pub(crate) fn quadratic(plan: &QueryPlan, calc: &TableCalcPlan) -> Option<Quadratic> {
    use TableCalcFunction as F;
    if calc.order_by.is_empty() {
        return None;
    }
    let frame = match calc.function {
        F::RunningSum => WindowFrame {
            start: FrameBound::First,
            end: FrameBound::Current { offset: 0 },
        },
        F::WindowSum
        | F::WindowCount
        | F::WindowAvg
        | F::WindowMin
        | F::WindowMax
        | F::WindowMedian
        | F::WindowStdev
        | F::WindowStdevp
        | F::WindowVar
        | F::WindowVarp => calc.frame.clone()?,
        _ => return None,
    };
    let growing = matches!(
        (frame.start, frame.end),
        (FrameBound::First, FrameBound::Current { .. })
            | (FrameBound::Current { .. }, FrameBound::Last)
    );
    if !growing
        || (!super::differing_grains(plan)
            && one_sided(calc).is_some()
            && covers(calc, &plan.group_by))
    {
        return None;
    }
    Some(match calc.function {
        F::WindowMedian => Quadratic {
            limit: 2_000,
            what: "a median",
        },
        F::WindowStdev | F::WindowStdevp | F::WindowVar | F::WindowVarp => Quadratic {
            limit: 1_000,
            what: "a deviation or variance",
        },
        _ => Quadratic {
            limit: 5_000,
            what: "an aggregate",
        },
    })
}

/// The blocked form of one table calculation: the variables to define before its layer, the
/// variable that is the layer's input from then on, and the calculation's value for a row of
/// that input.
pub(super) struct Blocked {
    pub(super) vars: Vec<String>,
    pub(super) input: String,
    pub(super) value: String,
}

/// The blocked form of `calc`, the `n`th table calculation, when it is a one-sided window whose
/// order and partition columns cover `grain` (see the module doc); `None` otherwise.
/// `relation` holds the grouped result and every cell the calculation reads; `input` is the
/// table the calculation's layer adds columns to, which holds every column of `relation`.
pub(super) fn blocked(
    calc: &TableCalcPlan,
    n: usize,
    grain: &[ColumnRef],
    relation: &str,
    input: &str,
    cells: &BTreeMap<String, String>,
) -> Result<Option<Blocked>, DaxError> {
    let Some((anchor, aggregate)) = one_sided(calc) else {
        return Ok(None);
    };
    if !covers(calc, grain) {
        return Ok(None);
    }
    let v = cells
        .get(&calc.measure)
        .map(|h| format!("[{h}]"))
        .ok_or_else(|| DaxError::Undefined {
            name: calc.name.clone(),
            reference: calc.measure.clone(),
        })?;
    let order: Vec<String> = calc
        .order_by
        .iter()
        .map(|c| format!("{}, ASC", column_ref(c)))
        .collect();
    let order = order.join(", ");
    let partition_columns: Vec<String> = calc.partition_by.iter().map(column_ref).collect();
    let partition = if partition_columns.is_empty() {
        String::new()
    } else {
        format!(", PARTITIONBY({})", partition_columns.join(", "))
    };
    let keys: String = partition_columns.iter().map(|c| format!("{c}, ")).collect();

    let w = format!("__w{n}");
    let index = format!("@w{n}i");
    let block = format!("@w{n}b");
    let parts = aggregate.parts();
    let mut vars = Vec::new();
    vars.push(format!(
        "    VAR {w}rows =\n        ADDCOLUMNS(\n            ADDCOLUMNS(\n                {input},\n                \"{index}\", ROWNUMBER({relation}, ORDERBY({order}){partition})\n            ),\n            \"{block}\", QUOTIENT([{index}] - 1, {BLOCK})\n        )"
    ));
    let per_block: Vec<String> = parts
        .iter()
        .map(|(s, x)| format!("\"@w{n}{s}\", {x}(CURRENTGROUP(), {v})"))
        .collect();
    vars.push(format!(
        "    VAR {w}blocks =\n        GROUPBY({w}rows, {keys}[{block}], {})",
        per_block.join(", ")
    ));
    // Every block paired with the earlier (or later) blocks of its partition. The join matches the
    // partition columns by name and lineage, which `SELECTCOLUMNS` keeps for a bare reference.
    let copies: Vec<String> = parts
        .iter()
        .map(|(s, _)| format!("\"@w{n}{s}2\", [@w{n}{s}]"))
        .collect();
    let copy = format!(
        "SELECTCOLUMNS({w}blocks, {keys}\"{block}2\", [{block}], {})",
        copies.join(", ")
    );
    let pairs = if partition_columns.is_empty() {
        format!("CROSSJOIN({w}blocks, {copy})")
    } else {
        format!("NATURALINNERJOIN({w}blocks, {copy})")
    };
    let before: Vec<String> = parts
        .iter()
        .map(|(s, x)| {
            format!(
                "\"@w{n}p{s}\", {}(CURRENTGROUP(), [@w{n}{s}2])",
                Aggregate::combine(x)
            )
        })
        .collect();
    let other = match anchor {
        Anchor::First => "<",
        Anchor::Last => ">",
    };
    vars.push(format!(
        "    VAR {w}before =\n        GROUPBY(\n            FILTER({pairs}, [{block}2] {other} [{block}]),\n            {keys}[{block}],\n            {}\n        )",
        before.join(",\n            ")
    ));
    vars.push(format!(
        "    VAR {w} = NATURALLEFTOUTERJOIN({w}rows, {w}before)"
    ));

    // Back to the start of the row's block, or forward to its end; the last block of a
    // partition can be short, and `WINDOW` stops a relative end at the partition's last row.
    let frame = match anchor {
        Anchor::First => format!("-MOD([{index}] - 1, {BLOCK}), REL, 0, REL"),
        Anchor::Last => format!("0, REL, {} - MOD([{index}] - 1, {BLOCK}), REL", BLOCK - 1),
    };
    let window = format!("WINDOW({frame}, {relation}, ORDERBY({order}){partition})");
    let ps = format!("[@w{n}ps]");
    let pc = format!("[@w{n}pc]");
    // In DAX a blank plus a blank is blank and a blank plus a number is the number, so a sum
    // over no value stays blank, as in the direct form.
    let value = match aggregate {
        Aggregate::Sum => format!("{ps} + SUMX({window}, {v})"),
        Aggregate::Count => format!("COALESCE({pc} + COUNTX({window}, {v}), 0)"),
        Aggregate::Avg => {
            format!("DIVIDE({ps} + SUMX({window}, {v}), {pc} + COUNTX({window}, {v}))")
        }
        Aggregate::Min | Aggregate::Max => {
            let (x, f) = if aggregate == Aggregate::Min {
                ("MINX", "MIN")
            } else {
                ("MAXX", "MAX")
            };
            format!(
                "(VAR __a = {ps} VAR __b = {x}({window}, {v}) RETURN IF(ISBLANK(__a), __b, IF(ISBLANK(__b), __a, {f}(__a, __b))))"
            )
        }
    };
    Ok(Some(Blocked {
        vars,
        input: w,
        value,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::{NodeId, NodeKind};

    fn calc(function: TableCalcFunction, frame: Option<(FrameBound, FrameBound)>) -> TableCalcPlan {
        TableCalcPlan {
            name: "t".to_owned(),
            instance: NodeId::root(NodeKind::new("ws"), "Sheet"),
            function,
            measure: "m".to_owned(),
            order_by: vec![ColumnRef {
                table: "T".to_owned(),
                column: "c".to_owned(),
            }],
            ranks: Vec::new(),
            aliased: Vec::new(),
            partition_by: Vec::new(),
            frame: frame.map(|(start, end)| WindowFrame { start, end }),
            offset: None,
            descending: false,
            sort: None,
            expr: None,
            completed: Vec::new(),
        }
    }

    #[test]
    fn only_one_sided_windows_of_combinable_aggregates_are_blocked() {
        use FrameBound::{Current, First, Last};
        use TableCalcFunction as F;
        let here = Current { offset: 0 };
        assert_eq!(
            one_sided(&calc(F::RunningSum, None)),
            Some((Anchor::First, Aggregate::Sum))
        );
        assert_eq!(
            one_sided(&calc(F::WindowMax, Some((here, Last)))),
            Some((Anchor::Last, Aggregate::Max))
        );
        assert_eq!(
            one_sided(&calc(F::WindowAvg, Some((First, here)))),
            Some((Anchor::First, Aggregate::Avg))
        );
        // The whole partition, a fixed frame, an offset end and a median keep the direct form.
        assert_eq!(one_sided(&calc(F::WindowSum, None)), None);
        assert_eq!(one_sided(&calc(F::WindowSum, Some((First, Last)))), None);
        assert_eq!(
            one_sided(&calc(F::WindowSum, Some((Current { offset: -2 }, here)))),
            None
        );
        assert_eq!(
            one_sided(&calc(F::WindowSum, Some((First, Current { offset: -1 })))),
            None
        );
        assert_eq!(one_sided(&calc(F::WindowMedian, Some((First, here)))), None);
        let mut unordered = calc(F::RunningSum, None);
        unordered.order_by.clear();
        assert_eq!(one_sided(&unordered), None);
        // A custom sort orders by a measure's value, which the blocks do not number by.
        let mut sorted = calc(F::RunningSum, None);
        sorted.sort = Some(rfm_ir::plan::AddressingSort {
            measure: "m".to_owned(),
            descending: true,
            ties: None,
        });
        assert_eq!(one_sided(&sorted), None);
    }

    #[test]
    fn a_grain_column_outside_order_and_partition_keeps_the_direct_form() {
        let running = calc(TableCalcFunction::RunningSum, None);
        let cells = BTreeMap::from([("m".to_owned(), "@m1".to_owned())]);
        let column = |c: &str| ColumnRef {
            table: "T".to_owned(),
            column: c.to_owned(),
        };
        let covered = blocked(&running, 1, &[column("c")], "__result", "__result", &cells);
        assert!(covered.unwrap().is_some());
        // Rows that tie on the order could be numbered in another order than the window's.
        let ties = blocked(
            &running,
            1,
            &[column("c"), column("d")],
            "__result",
            "__result",
            &cells,
        );
        assert!(ties.unwrap().is_none());
    }
}
