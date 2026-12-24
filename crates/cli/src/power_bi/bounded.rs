//! Service I/O for certified comparison requests, deliberately not wired to dispatch.
//!
//! Before activation, a complete window and independent no-reduction claim must not
//! turn an unrenderable count plan's `NotRun` into a match.
//! Alongside the offline inputs, the live rule print needs this bridge, `bracket.rs`,
//! `bracket/authority.rs`, `report/readiness.rs`, the Power BI definition/role matchers,
//! `comparison/count.rs`, `dax_token.rs`, `produce/dax.rs`, and Fabric's attestation,
//! HTTP, token, quota and Arrow readiness code. Leave the offline print unchanged.

use std::time::Instant;

use rfm_fabric::{
    arrow::{ArrowTable, BoundedTable},
    dax::{DaxType, DaxValue},
    dax_requests::{BoundedFailure, ExecuteDaxQueriesTransport},
};
use rfm_powerbi::comparison::{
    CountPlanError, NativeType,
    join::{AppRequest, Atom, Band, CountPlan, QueryFailure, ResultColumn, ResultRow, TypedResult},
};

pub(super) fn app(
    transport: &ExecuteDaxQueriesTransport,
    deadline: Instant,
    request: AppRequest<'_>,
) -> Result<TypedResult, QueryFailure> {
    let [] = request.arguments();
    let result = project(
        transport
            .bounded_table(request.dax(), deadline)
            .map_err(classify)?,
    )?;
    if Instant::now() >= deadline {
        return Err(QueryFailure::Incomplete);
    }
    Ok(result)
}

pub(super) fn classify(error: BoundedFailure) -> QueryFailure {
    match error {
        BoundedFailure::NotRun => QueryFailure::NotRun,
        BoundedFailure::Refused => QueryFailure::Refused,
        _ => QueryFailure::Incomplete,
    }
}

pub(super) fn count(
    transport: &ExecuteDaxQueriesTransport,
    deadline: Instant,
    plan: CountPlan<'_>,
) -> (Result<TypedResult, QueryFailure>, Option<CountPlanError>) {
    let dax = match plan.render_count() {
        Ok(Some(dax)) => dax,
        Ok(None) => return (Err(QueryFailure::NotRun), None),
        Err(reason) => return (Err(QueryFailure::NotRun), Some(reason)),
    };
    let result = transport
        .bounded_table(&dax, deadline)
        .map_err(classify)
        .and_then(|answer| {
            // Framing is already proved. An incompatible complete projection is a shape error,
            // including cell kinds that the app projection cannot express.
            let typed = project(answer).unwrap_or(TypedResult {
                columns: vec![],
                rows: vec![],
            });
            if Instant::now() >= deadline {
                return Err(QueryFailure::Incomplete);
            }
            Ok(typed)
        });
    (result, None)
}

pub(super) fn project(answer: BoundedTable) -> Result<TypedResult, QueryFailure> {
    let BoundedTable {
        table: ArrowTable { fields, rows, .. },
        date32_columns,
    } = answer;
    let columns = fields
        .into_iter()
        .zip(&date32_columns)
        .map(|(field, date)| ResultColumn {
            name: field.name,
            ty: match field.data_type {
                DaxType::Boolean => NativeType::Bool,
                DaxType::String => NativeType::Text,
                DaxType::Int64 => NativeType::I64,
                DaxType::Decimal => NativeType::Decimal4,
                DaxType::Double => NativeType::F64,
                DaxType::DateTime if *date => NativeType::Date,
                DaxType::DateTime => NativeType::DateTime,
                _ => NativeType::Unread,
            },
        })
        .collect();
    let rows = rows
        .into_iter()
        .map(|row| {
            let cells = row
                .into_iter()
                .zip(&date32_columns)
                .map(|(cell, date)| {
                    Ok(match cell {
                        DaxValue::Blank => Atom::Blank,
                        DaxValue::Boolean(v) => Atom::Boolean(v),
                        DaxValue::Int64(v) => Atom::Integer(v),
                        DaxValue::Double(v) if v.is_finite() => Atom::Real(v),
                        DaxValue::String(v) => Atom::Text(v),
                        DaxValue::Decimal(v) => decimal(&v).ok_or(QueryFailure::Incomplete)?,
                        DaxValue::DateTime(v) if *date => Atom::Date(
                            v.strip_suffix("T00:00:00")
                                .ok_or(QueryFailure::Incomplete)?
                                .into(),
                        ),
                        DaxValue::DateTime(v) => Atom::DateTime(v),
                        _ => return Err(QueryFailure::Incomplete),
                    })
                })
                .collect::<Result<_, _>>()?;
            // Both static queries return only detail rows, not total bands.
            Ok(ResultRow {
                band: Band::Detail,
                cells,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(TypedResult { columns, rows })
}

fn decimal(value: &str) -> Option<Atom> {
    let (whole, fraction) = value.split_once('.')?;
    let fraction = fraction.trim_end_matches('0');
    let (negative, whole) = whole
        .strip_prefix('-')
        .map_or((false, whole), |s| (true, s));
    let scale = u8::try_from(fraction.len()).ok()?;
    let coefficient = whole
        .bytes()
        .chain(fraction.bytes())
        .try_fold(0i128, |n, digit| {
            let digit = i128::from(digit.checked_sub(b'0').filter(|d| *d <= 9)?);
            n.checked_mul(10)?
                .checked_add(if negative { -digit } else { digit })
        })?;
    Some(Atom::Decimal { coefficient, scale })
}
