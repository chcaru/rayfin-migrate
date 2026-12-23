use rfm_ir::gates::{Cell, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};
use rfm_validate::{
    gates::g1::G1Options,
    reference::{ReferenceColumn, ReferenceOutcome, ReferenceTable, ReferenceType},
};

use super::{
    ColumnRole, NativeTable, NativeType, RowRole, VisualComparison, matching::exact_decimal,
};

fn mixed_decimal(a: NativeType, b: NativeType) -> bool {
    matches!(
        (a, b),
        (NativeType::Decimal4, NativeType::F64) | (NativeType::F64, NativeType::Decimal4)
    )
}

fn exact_key(cell: &Cell) -> Cell {
    let binary = |v: f64| format!("r:{:016x}", if v == 0.0 { 0 } else { v.to_bits() });
    match cell {
        Cell::Real(v) => Cell::Text(binary(*v)),
        Cell::Integer(v) => Cell::Text(exact_decimal(*v).map_or_else(|| format!("d:{v}"), binary)),
        other => other.clone(),
    }
}

fn table(source: &NativeTable, other: &NativeTable) -> Option<ReferenceTable> {
    let is_exact_real_key = |column: &super::Column| {
        column.role == ColumnRole::Key
            && other.columns.iter().any(|c| {
                c.id == column.id
                    && (mixed_decimal(column.ty, c.ty)
                        || (column.ty == NativeType::F64 && c.ty == NativeType::F64))
            })
    };
    let exact_keys: Vec<_> = source.columns.iter().map(is_exact_real_key).collect();
    let mut columns: Vec<_> = source
        .columns
        .iter()
        .zip(&exact_keys)
        .map(|(column, &exact)| {
            let value_type = if exact {
                ReferenceType::Text
            } else {
                match column.ty {
                    NativeType::Bool => ReferenceType::Bool,
                    NativeType::Text => ReferenceType::Text,
                    NativeType::I64 => ReferenceType::I64,
                    NativeType::Decimal4 => ReferenceType::Decimal4,
                    NativeType::F64 => ReferenceType::F64,
                    NativeType::Date => ReferenceType::Date,
                    NativeType::DateTime => ReferenceType::DateTime,
                    NativeType::Unread => return None,
                }
            };
            Some(ReferenceColumn {
                id: format!("column:{}", column.id),
                value_type,
                measure: column.role == ColumnRole::Measure,
            })
        })
        .collect::<Option<_>>()?;
    columns.push(ReferenceColumn {
        id: "band".to_owned(),
        value_type: ReferenceType::Text,
        measure: false,
    });
    let rows = source
        .rows
        .iter()
        .map(|row| {
            let mut cells: Vec<_> = row
                .cells
                .iter()
                .zip(&exact_keys)
                .map(
                    |(cell, &exact)| {
                        if exact { exact_key(cell) } else { cell.clone() }
                    },
                )
                .collect();
            let band = match row.role {
                RowRole::Detail => "detail".to_owned(),
                RowRole::GrandTotal => "grandTotal".to_owned(),
                RowRole::Subtotal => format!("subtotal:{}", serde_json::json!(row.level)),
            };
            cells.push(Cell::Text(band));
            cells
        })
        .collect();
    Some(ReferenceTable { columns, rows })
}

pub(super) fn judge(
    a: &NativeTable,
    b: &NativeTable,
    options: &G1Options,
) -> Option<VisualComparison> {
    // A decimal/real measure sends the whole table to native pairing: rounding before G1
    // can change the verdict, and keys, bands and other measures must stay with their rows.
    if a.columns.iter().any(|l| {
        l.role == ColumnRole::Measure
            && b.columns
                .iter()
                .any(|r| r.id == l.id && r.role == ColumnRole::Measure && mixed_decimal(l.ty, r.ty))
    }) {
        return None;
    }
    let (Some(a), Some(b)) = (table(a, b), table(b, a)) else {
        return Some(VisualComparison::hold(Reason::UnsupportedType));
    };
    let (outcome, report) = a.compare("savedOpen", "visual", &b, options);
    let verdict = match outcome {
        ReferenceOutcome::Matched { .. } => Outcome::ProducedValuesMatched,
        ReferenceOutcome::Failed => Outcome::ProducedValuesFailed,
        ReferenceOutcome::MatchingUndecided
        | ReferenceOutcome::Empty
        | ReferenceOutcome::NoCellCompared
        | ReferenceOutcome::NotEvaluable => Outcome::ProducedNotCompared,
    };
    let mut reasons = outcome.visual_reasons(&report);
    if verdict == Outcome::ProducedNotCompared && reasons.is_empty() {
        reasons.push(Reason::InvalidReference);
    }
    Some(VisualComparison {
        trivial: matches!(outcome, ReferenceOutcome::Matched { trivial: true }),
        ..VisualComparison::new(verdict, reasons)
    })
}
