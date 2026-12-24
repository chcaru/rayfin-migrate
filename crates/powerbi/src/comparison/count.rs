use std::fmt::{self, Write};

use rfm_ir::gates::Cell;
use serde_json::Value;

use super::{
    Capture, Filter, NativeType, Projection,
    capture::native_cell,
    join::{CountPlan, ResultColumn},
    projection_id,
};
use crate::dax_token::{escaped, qualified};

/// A certified comparison plan is outside the exact DAX subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CountPlanError {
    /// Do not issue a request or assume that the capture is complete.
    #[error("planNotRepresentable")]
    NotRepresentable,
}

use CountPlanError::NotRepresentable;

impl From<fmt::Error> for CountPlanError {
    fn from(_: fmt::Error) -> Self {
        NotRepresentable
    }
}

impl CountPlan<'_> {
    /// Check the pilot's date types by semantic projection before sending an independent count.
    pub fn pilot_dates_match(&self, capture: &Capture, columns: &[ResultColumn]) -> bool {
        let Some(visual) = capture
            .pages()
            .iter()
            .find(|p| p.id() == self.page())
            .and_then(|p| p.visuals().iter().find(|v| v.id() == self.visual()))
        else {
            return false;
        };
        use NativeType::{Date, DateTime};
        self.groups().chain(self.measures()).all(|b| {
            let Some(result) = columns.iter().find(|c| c.name == b.result_column) else {
                return false;
            };
            let projection = match (b.role, b.aggregate) {
                ("group", None) => Projection::Group,
                ("measure", None) => Projection::Measure,
                ("aggregate", Some(function)) => Projection::Aggregate(function),
                _ => return false,
            };
            let id = projection_id(&b.table, &b.field, projection);
            !visual.record.columns.iter().any(|v| {
                v.id == id && matches!((v.ty, result.ty), (Date, DateTime) | (DateTime, Date))
            })
        })
    }

    /// Render a count only for the invented pilot's evidenced predicate kinds.
    ///
    /// # Errors
    /// A filter does not contain only typed text members, or the plan cannot be rendered exactly.
    pub fn render_pilot_count(&self) -> Result<Option<String>, CountPlanError> {
        if self.groups().next().is_none() {
            return Ok(None);
        }
        if self.groups().any(|g| !pilot_group(&g.field))
            || self.filters().iter().any(|f| !pilot_filter(f))
        {
            return Err(NotRepresentable);
        }
        self.render_count()
    }

    /// Render the independent detail-group count, or `None` for a scalar visual.
    ///
    /// # Errors
    /// The plan has a field, measure or filter that cannot be represented exactly.
    pub fn render_count(&self) -> Result<Option<String>, CountPlanError> {
        if self.groups().next().is_none() {
            return Ok(None);
        }
        let groups = self.groups().map(|g| (&*g.table, &*g.field));
        let measures = self.measures().map(|m| (&*m.table, &*m.field, m.aggregate));
        render(self.page(), self.visual(), groups, measures, self.filters()).map(Some)
    }
}

fn pilot_group(field: &str) -> bool {
    !field.starts_with('@') && !field.eq_ignore_ascii_case("GroupCount")
}

fn pilot_filter(filter: &Filter) -> bool {
    filter.ty == "text" && filter.values.iter().all(Value::is_string)
}

type Field<'a> = (&'a str, &'a str);
type Scoped<'a> = ((String, String), NativeType, Vec<&'a Filter>);

fn render<'a>(
    page: &str,
    visual: &str,
    groups: impl Iterator<Item = Field<'a>>,
    measures: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
    filters: &[Filter],
) -> Result<String, CountPlanError> {
    let mut scoped: Vec<Scoped<'_>> = vec![];
    for filter in filters {
        let (field, ty) = checked_filter(page, visual, filter)?;
        if let Some((_, previous, predicates)) = scoped.iter_mut().find(|(f, ..)| *f == field) {
            if *previous != ty {
                return Err(NotRepresentable);
            }
            predicates.push(filter);
        } else {
            scoped.push((field, ty, vec![filter]));
        }
    }
    let mut dax = String::from(
        "EVALUATE ROW(\"GroupCount\", CONVERT(COALESCE(COUNTROWS(FILTER(SUMMARIZECOLUMNS(",
    );
    let mut distinct = vec![];
    for (table, field) in groups {
        if !distinct.contains(&(table, field)) {
            if field.starts_with('@') {
                return Err(NotRepresentable);
            }
            if !distinct.is_empty() {
                dax.push_str(", ");
            }
            dax.push_str(&field_token(table, field)?);
            distinct.push((table, field));
        }
    }
    for ((table, field), ty, predicates) in scoped {
        let field = field_token(&table, &field)?;
        write!(dax, ",\nFILTER(ALL({field}), ")?;
        for (i, filter) in predicates.into_iter().enumerate() {
            if i > 0 {
                dax.push_str(" && ");
            }
            write!(dax, "({field} IN {{ ")?;
            for (k, value) in filter.values.iter().enumerate() {
                if k > 0 {
                    dax.push_str(", ");
                }
                literal(&mut dax, ty, value)?;
            }
            dax.push_str(" })");
        }
        dax.push(')');
    }
    let mut keep = String::new();
    for (i, (table, field, aggregate)) in measures.enumerate() {
        let field = field_token(table, field)?;
        write!(dax, ", \"@rfmCount{i}\", ")?;
        match aggregate {
            None => dax.push_str(&field),
            Some(f @ ("SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNTA" | "DISTINCTCOUNT")) => {
                write!(dax, "{f}({field})")?;
            }
            _ => return Err(NotRepresentable),
        }
        if i > 0 {
            keep.push_str(" || ");
        }
        write!(keep, "NOT ISBLANK([@rfmCount{i}])")?;
    }
    if keep.is_empty() {
        return Err(NotRepresentable);
    }
    writeln!(dax, "),\n{keep})), 0), INTEGER))")?;
    Ok(dax)
}

fn checked_filter(
    page: &str,
    visual: &str,
    filter: &Filter,
) -> Result<((String, String), NativeType), CountPlanError> {
    let owner = match filter.scope.as_str() {
        "report" => !filter.owner_id.is_empty(),
        "page" => filter.owner_id == page,
        "visual" => filter.owner_id == visual,
        _ => false,
    };
    if !owner
        || filter.op != "in"
        || filter.values.is_empty()
        || (filter.values.iter().any(Value::is_null) && !filter.values.iter().all(Value::is_null))
    {
        return Err(NotRepresentable);
    }
    let (kind, table, field, function): (String, String, String, Option<String>) =
        serde_json::from_str(&filter.field_id).map_err(|_| NotRepresentable)?;
    if kind != "group"
        || function.is_some()
        || projection_id(&table, &field, Projection::Group) != filter.field_id
    {
        return Err(NotRepresentable);
    }
    let ty =
        serde_json::from_value(Value::String(filter.ty.clone())).map_err(|_| NotRepresentable)?;
    if matches!(ty, NativeType::Unread | NativeType::Date) {
        return Err(NotRepresentable);
    }
    Ok(((table, field), ty))
}

fn encodable(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

fn field_token(table: &str, field: &str) -> Result<String, CountPlanError> {
    if table.trim().is_empty() || field.trim().is_empty() || !encodable(table) || !encodable(field)
    {
        return Err(NotRepresentable);
    }
    let mut token = String::new();
    qualified(&mut token, table, field)?;
    Ok(token)
}

fn literal(out: &mut String, ty: NativeType, value: &Value) -> Result<(), CountPlanError> {
    match (ty, native_cell(ty, value).ok_or(NotRepresentable)?) {
        (_, Cell::Null) => out.push_str("BLANK()"),
        (_, Cell::Text(text)) if encodable(&text) => escaped(out, &text, '"')?,
        (_, Cell::Boolean(b)) => out.push_str(if b { "TRUE()" } else { "FALSE()" }),
        (NativeType::I64, Cell::Integer(i64::MIN)) => out.push_str("(-9223372036854775807 - 1)"),
        (NativeType::I64, Cell::Integer(n)) => write!(out, "{n}")?,
        (NativeType::F64, Cell::Real(n)) if n == 0.0 || n.is_normal() => write!(out, "{n:e}")?,
        (NativeType::Decimal4, Cell::Integer(n)) => {
            // Both addends are currency; only the four-digit fraction passes through a real.
            let sign = if n < 0 { "-" } else { "" };
            write!(
                out,
                "(CURRENCY({}) + CURRENCY({sign}0.{:04}))",
                n / 10_000,
                n.unsigned_abs() % 10_000
            )?;
        }
        (_, Cell::DateTime { date_time })
            if date_time.len() == 19 && date_time.as_str() >= "1900-03-01T00:00:00" =>
        {
            write!(out, "dt\"{date_time}\"")?;
        }
        _ => return Err(NotRepresentable),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
