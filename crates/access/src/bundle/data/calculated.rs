use super::super::{Cell, Table};
use super::{SqlType, literals::quoted_text, sql::identifier};

pub(super) struct Calculation {
    size: u32,
    terms: Vec<Term>,
}

enum Term {
    Input(usize),
    Text(Vec<u16>),
}

impl Calculation {
    pub(super) fn plan(table: &Table, column: usize) -> Option<Self> {
        let field = &table.fields[column];
        let mut input = field.expression.as_deref()?;
        let SqlType::ShortText(size @ 1..=255) = SqlType::for_field(field)? else {
            return None;
        };
        if !field.in_row
            || field.required
            || field.allow_zero_length
            || field.complex.is_some()
            || table
                .indexes
                .iter()
                .any(|index| index.fields.iter().any(|f| f.name == field.name))
        {
            return None;
        }
        let mut terms = Vec::new();
        let mut max_units = 0;
        loop {
            if terms.len() == 16 {
                return None;
            }
            input = input.trim_ascii_start();
            if let Some(reference) = input.strip_prefix('[') {
                let (name, rest) = reference.split_once(']')?;
                let index = table.fields.iter().position(|f| f.name == name)?;
                let source = &table.fields[index];
                let SqlType::ShortText(units @ 1..=255) = SqlType::for_field(source)? else {
                    return None;
                };
                if source.expression.is_some() || source.complex.is_some() || !source.in_row {
                    return None;
                }
                max_units += units as usize;
                terms.push(Term::Input(index));
                input = rest;
            } else {
                // A quoted term cannot contain another token, even if it looks like one.
                let (literal, rest) = input.strip_prefix('"')?.split_once('"')?;
                max_units += literal.encode_utf16().count();
                if max_units > size as usize {
                    return None;
                }
                terms.push(Term::Text(literal.encode_utf16().collect()));
                input = rest;
            }
            if max_units > size as usize {
                return None;
            }
            input = input.trim_ascii_start();
            if input.is_empty() {
                return Some(Self { size, terms });
            }
            input = input.strip_prefix('&')?;
        }
    }

    pub(super) fn sql(&self, table: &Table) -> String {
        let expression = self
            .terms
            .iter()
            .map(|term| match term {
                Term::Input(index) => {
                    let name = identifier(&table.fields[*index].name);
                    if self.terms.len() == 1 {
                        name
                    } else {
                        format!("COALESCE({name}, N'')")
                    }
                }
                Term::Text(text) => quoted_text(text),
            })
            .collect::<Vec<_>>()
            .join(" + ");
        // DATALENGTH distinguishes empty text from significant spaces.
        format!(
            "CONVERT(nvarchar({}), CASE WHEN DATALENGTH({expression}) = 0 THEN NULL ELSE {expression} END)",
            self.size
        )
    }

    pub(super) fn evaluate(&self, row: &[Cell]) -> Option<Cell> {
        let mut result = Vec::new();
        for term in &self.terms {
            let text = match term {
                Term::Input(index) => match row.get(*index)? {
                    Cell::Null => continue,
                    Cell::Text(text) => text,
                    Cell::Binary(_) => return None,
                },
                Term::Text(text) => text,
            };
            if result.len() + text.len() > self.size as usize {
                return None;
            }
            result.extend_from_slice(text);
        }
        Some(if result.is_empty() {
            Cell::Null
        } else {
            Cell::Text(result)
        })
    }
}
