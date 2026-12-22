//! Write DAX from the checked query only. Authored text enters as a quoted identifier or literal.

use std::fmt::{self, Write};

use crate::Limit;
use crate::budget::Budget;

use super::Shape;
use super::filters::{Literal, Test};
use super::grammar::{VALUE, group_alias, is_extra, sort_alias};
use super::query::{By, Field, Ready, Value};

pub(super) fn write(
    b: &Budget,
    shape: Shape,
    query: &Ready<'_>,
    prefix: &str,
) -> Result<String, Limit> {
    let mut dax = Writer {
        b,
        text: String::new(),
        refused: None,
    };
    if !query.filters.is_empty() || shape != Shape::Card {
        dax.push("DEFINE\n");
    }
    for (i, filter) in query.filters.iter().enumerate() {
        let column = Qualified(filter.column);
        dax.put(format_args!(
            "VAR {prefix}Filter{i} = FILTER(ALL({column}), "
        ));
        for (index, condition) in filter.conditions.iter().enumerate() {
            if index != 0 {
                dax.push(" && ");
            }
            predicate(&mut dax, column, &condition.test);
        }
        dax.push(")\n");
    }
    if shape == Shape::Card {
        dax.put(format_args!(
            "EVALUATE\nCALCULATETABLE(ROW(\"{VALUE}\", {})",
            ValueExpr(query.value)
        ));
        filter_parameters(&mut dax, query, prefix);
        dax.push(")");
    } else {
        let columns = grouped_columns(query);
        summarize(&mut dax, query, prefix, &columns);
        dax.put(format_args!("EVALUATE\nSELECTCOLUMNS({prefix}Groups"));
        for (index, group) in query.groups.iter().enumerate() {
            dax.put(format_args!(
                ", \"{}\", {}",
                group_alias(index),
                Qualified(group.field)
            ));
        }
        dax.put(format_args!(", \"{VALUE}\", [{prefix}Value0]"));
        for (index, order) in query.order.iter().enumerate() {
            if let By::Column(field) = order.by
                && is_extra(query, field)
            {
                dax.put(format_args!(
                    ", \"{}\", {}",
                    sort_alias(index),
                    Qualified(field)
                ));
            }
        }
        dax.push(")");
    }
    order_by(&mut dax, query);
    dax.push("\n");
    dax.refused.map_or(Ok(dax.text), Err)
}

fn summarize(dax: &mut Writer<'_>, query: &Ready<'_>, prefix: &str, columns: &[Field<'_>]) {
    dax.put(format_args!("VAR {prefix}Groups = SUMMARIZECOLUMNS("));
    for (index, field) in columns.iter().enumerate() {
        delimiter(dax, index);
        dax.put(format_args!("{}", Qualified(*field)));
    }
    filter_parameters(dax, query, prefix);
    dax.put(format_args!(
        ", \"{prefix}Value0\", {})\n",
        ValueExpr(query.value)
    ));
}

fn grouped_columns<'a>(query: &Ready<'a>) -> Vec<Field<'a>> {
    let mut columns = vec![];
    for group in &query.groups {
        for field in [Some(group.field), group.sort_by].into_iter().flatten() {
            if !columns.contains(&field) {
                columns.push(field);
            }
        }
    }
    columns
}

fn filter_parameters(dax: &mut Writer<'_>, query: &Ready<'_>, prefix: &str) {
    for index in 0..query.filters.len() {
        dax.put(format_args!(", {prefix}Filter{index}"));
    }
}

fn order_by(dax: &mut Writer<'_>, query: &Ready<'_>) {
    if query.order.is_empty() {
        return;
    }
    dax.push("\nORDER BY ");
    for (index, order) in query.order.iter().enumerate() {
        delimiter(dax, index);
        let alias = match order.by {
            By::Column(field) => query
                .groups
                .iter()
                .position(|g| g.field == field)
                .map_or_else(|| sort_alias(index), group_alias),
            By::Value => VALUE.to_owned(),
        };
        let direction = if order.descending { "DESC" } else { "ASC" };
        dax.put(format_args!("[{alias}] {direction}"));
    }
}

fn delimiter(dax: &mut Writer<'_>, index: usize) {
    if index != 0 {
        dax.push(", ");
    }
}

fn predicate(dax: &mut Writer<'_>, field: Qualified<'_>, test: &Test<'_>) {
    match test {
        Test::In(values) => {
            dax.put(format_args!("({field} IN {{ "));
            for (index, value) in values.iter().enumerate() {
                delimiter(dax, index);
                dax.put(format_args!("{}", Scalar(*value)));
            }
            dax.push(" })");
        }
        Test::Equal(value) => dax.put(format_args!("({field} == {})", Scalar(*value))),
        Test::Not(child) => {
            dax.push("NOT(");
            predicate(dax, field, child);
            dax.push(")");
        }
        Test::And([a, b]) | Test::Or([a, b]) => {
            dax.push("(");
            predicate(dax, field, a);
            dax.push(if matches!(test, Test::And(_)) {
                " && "
            } else {
                " || "
            });
            predicate(dax, field, b);
            dax.push(")");
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Qualified<'a>(pub(super) Field<'a>);

impl fmt::Display for Qualified<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}[", TableName(self.0.table))?;
        for (i, part) in self.0.name.split(']').enumerate() {
            if i != 0 {
                out.write_str("]]")?;
            }
            out.write_str(part)?;
        }
        out.write_str("]")
    }
}

pub(super) struct TableName<'a>(pub(super) &'a str);

impl fmt::Display for TableName<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        escaped(out, self.0, '\'')
    }
}

fn escaped(f: &mut fmt::Formatter<'_>, text: &str, quote: char) -> fmt::Result {
    f.write_char(quote)?;
    for (index, part) in text.split(quote).enumerate() {
        if index != 0 {
            f.write_char(quote)?;
            f.write_char(quote)?;
        }
        f.write_str(part)?;
    }
    f.write_char(quote)
}

struct ValueExpr<'a>(Value<'a>);

impl fmt::Display for ValueExpr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let field = Qualified(self.0.field);
        if let Some(aggregate) = self.0.aggregate {
            write!(f, "{}({field})", aggregate.dax())
        } else {
            write!(f, "{field}")
        }
    }
}

struct Scalar<'a>(Literal<'a>);

impl fmt::Display for Scalar<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Literal::Null => f.write_str("BLANK()"),
            Literal::Text(text) => escaped(f, text, '"'),
            Literal::Boolean(true) => f.write_str("TRUE()"),
            Literal::Boolean(false) => f.write_str("FALSE()"),
            Literal::Integer(n) => write!(f, "{n}"),
            Literal::Decimal(n) => f.write_str(n),
            Literal::DateTime(s) => write!(f, "dt\"{}T{}\"", &s[..10], &s[11..]),
        }
    }
}

struct Writer<'a> {
    b: &'a Budget,
    text: String,
    refused: Option<Limit>,
}

impl Writer<'_> {
    fn push(&mut self, text: &str) {
        let _ = self.write_str(text);
    }

    fn put(&mut self, args: fmt::Arguments<'_>) {
        let _ = self.write_fmt(args);
    }
}

impl Write for Writer<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.refused.is_some() {
            return Err(fmt::Error);
        }
        if let Err(limit) = self.b.reserve(text.len() as u64 * 2) {
            self.refused = Some(limit);
            return Err(fmt::Error);
        }
        self.text.push_str(text);
        Ok(())
    }
}
