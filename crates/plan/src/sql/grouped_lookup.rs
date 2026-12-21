use std::fmt::Write as _;

use rfm_ir::plan::Lookup;

use super::{Emitter, SqlError, ident, nested_layer, nested_values, row_sql};

/// The bridge's raw rows with the weight and per-key values of the other many side.
pub(super) fn grouped_source(
    lookup: &Lookup,
    select: &mut Vec<String>,
    projected: &mut String,
    per_row: bool,
) -> Result<String, SqlError> {
    let Some(grouped) = &lookup.grouped else {
        return Ok(format!("FROM {}", ident(&lookup.table)));
    };
    if grouped.keys.is_empty() || grouped.count.is_empty() {
        return Err(SqlError::Misplaced {
            column: lookup.name.clone(),
            node: "a grouped lookup with no key or count",
        });
    }

    let alias = ident(&lookup.name);
    let mut group_by = Vec::new();
    let mut on = Vec::new();
    let mut b_rows = Vec::new();
    for (i, key) in grouped.keys.iter().enumerate() {
        let name = ident(&format!("__rfm_group_key_{i}"));
        b_rows.push(format!("{} AS {name}", row_sql(&key.value)?));
        on.push(format!("u.{} = b.{name}", ident(&key.bridge)));
        group_by.push(name);
    }
    let count = ident(&grouped.count);
    let mut u_rows = format!("u.*, b.{count}");
    let mut b_groups = group_by.clone();
    b_groups.push(format!("COUNT(*) AS {count}"));
    select.push(count.clone());
    let _ = write!(projected, ",\n        {alias}.{count}");
    let nested = nested_values(grouped.values.values(), per_row);
    for (column, expr) in &grouped.values {
        let name = ident(column);
        let value = Emitter {
            column,
            nested: &nested,
            in_window: false,
        }
        .expr(expr)?;
        b_rows.push(format!("{value} AS {name}"));
        // The FIXED expression is constant per key, so all rows supply the same raw value.
        let output = ident(&lookup.grouped_value_name(column));
        b_groups.push(format!("MAX({name}) AS {output}"));
        let _ = write!(u_rows, ", b.{output}");
        let _ = write!(projected, ",\n        {alias}.{output}");
        select.push(output);
    }
    let b_source = format!("FROM {}", ident(&grouped.table));
    let b_source = if nested.values.is_empty() {
        b_source
    } else {
        nested_layer(&b_source, &nested, "")?
    };
    Ok(format!(
        "FROM (SELECT {u_rows} FROM {} AS u\n\
         LEFT JOIN (SELECT {} FROM (SELECT {} {b_source}) AS `__rfm_group_rows` \
         GROUP BY {}) AS b ON {}) AS `__rfm_group_bridge`",
        ident(&lookup.table),
        b_groups.join(", "),
        b_rows.join(", "),
        group_by.join(", "),
        on.join(" AND "),
    ))
}
