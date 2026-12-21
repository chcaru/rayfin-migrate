use rfm_bounded::budget::{Budget, Spent};
use rfm_ir::data_app::{AggregateFunction, BinaryOp, FormExpr, FormFunction, Literal};

use crate::number::parse_integer;
use crate::working::{Box, Vec};

const MAX_DEPTH: u8 = 32;
const MAX_TOKENS: u16 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token<'a> {
    Name(&'a str),
    Reference(&'a str),
    Text(&'a str, char),
    Number(&'a str),
    Date(&'a str),
    Open,
    Close,
    Comma,
    Op(BinaryOp),
    End,
}

struct Parser<'a, 'b, F> {
    budget: &'b Budget,
    rest: &'a str,
    token: Token<'a>,
    remaining: u16,
    reference: F,
}

pub(super) fn parse(
    budget: &Budget,
    source: &str,
    reference: impl Fn(&str) -> Option<FormExpr>,
) -> Option<FormExpr> {
    budget.work(source.len()).ok()?;
    parse_body(budget, source.trim().strip_prefix('=')?.trim(), reference)
}

fn parse_body(
    budget: &Budget,
    rest: &str,
    reference: impl Fn(&str) -> Option<FormExpr>,
) -> Option<FormExpr> {
    let mut parser = Parser {
        budget,
        rest,
        token: Token::End,
        remaining: MAX_TOKENS,
        reference,
    };
    parser.bump()?;
    let value = parser.expr(0, 0)?;
    (parser.token == Token::End).then_some(value)
}

impl<'a, F: Fn(&str) -> Option<FormExpr>> Parser<'a, '_, F> {
    fn bump(&mut self) -> Option<Token<'a>> {
        self.budget.step(1).ok()?;
        self.remaining = self.remaining.checked_sub(1)?;
        let rest = self.rest.trim_start();
        let (token, bytes) = token(rest)?;
        self.rest = &rest[bytes..];
        Some(std::mem::replace(&mut self.token, token))
    }

    fn expr(&mut self, min: u8, depth: u8) -> Option<FormExpr> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let mut left = self.atom(depth + 1)?;
        while let Token::Op(op) = self.token {
            let rank = match op {
                BinaryOp::Concat => 2,
                BinaryOp::Add | BinaryOp::Subtract => 3,
                BinaryOp::Multiply | BinaryOp::Divide => 4,
                _ => 1,
            };
            if rank < min {
                break;
            }
            self.bump()?;
            let right = self.expr(rank + 1, depth + 1)?;
            self.budget.output_records::<FormExpr>(2).ok()?;
            left = FormExpr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Some(left)
    }

    fn atom(&mut self, depth: u8) -> Option<FormExpr> {
        let value = match self.bump()? {
            Token::Open => {
                let inner = self.expr(0, depth)?;
                return (self.bump()? == Token::Close).then_some(inner);
            }
            Token::Name(name) => {
                if self.token == Token::Open {
                    self.bump()?;
                    return self.call(name, depth);
                }
                if name.eq_ignore_ascii_case("Null") {
                    Literal::Null
                } else if ["True", "Yes", "On"]
                    .iter()
                    .any(|word| name.eq_ignore_ascii_case(word))
                {
                    Literal::Boolean { value: true }
                } else if ["False", "No", "Off"]
                    .iter()
                    .any(|word| name.eq_ignore_ascii_case(word))
                {
                    Literal::Boolean { value: false }
                } else {
                    return (self.reference)(name);
                }
            }
            Token::Reference(name) => return (self.reference)(name),
            Token::Text(text, quote) => {
                self.budget.charge_text(text.len()).ok()?;
                Literal::Text {
                    value: if quote == '"' {
                        text.replace("\"\"", "\"")
                    } else {
                        text.replace("''", "'")
                    },
                }
            }
            Token::Date(date) => {
                self.budget.charge_text(19).ok()?;
                date_time(date)?
            }
            Token::Number(number) => decimal(self.budget, number, false)?,
            Token::Op(op @ (BinaryOp::Subtract | BinaryOp::Add)) => {
                let Token::Number(number) = self.bump()? else {
                    return None;
                };
                decimal(self.budget, number, op == BinaryOp::Subtract)?
            }
            _ => return None,
        };
        Some(FormExpr::Literal { value })
    }

    fn call(&mut self, name: &str, depth: u8) -> Option<FormExpr> {
        if name.len() > 5 {
            return None;
        }
        let name = name.to_ascii_lowercase();
        let value = match name.as_str() {
            "sum" | "count" => {
                let function = if name == "sum" {
                    AggregateFunction::Sum
                } else {
                    AggregateFunction::Count
                };
                let arg = if name == "count" && self.token == Token::Op(BinaryOp::Multiply) {
                    self.bump()?;
                    None
                } else {
                    self.budget.output_records::<FormExpr>(1).ok()?;
                    Some(Box::new(self.expr(0, depth)?))
                };
                FormExpr::Aggregate { function, arg }
            }
            "iif" | "nz" => {
                let function = if name == "iif" {
                    FormFunction::Iif
                } else {
                    FormFunction::Nz
                };
                let mut args = Vec::new();
                loop {
                    self.budget.output_records::<FormExpr>(1).ok()?;
                    args.push(self.expr(0, depth)?);
                    if self.token != Token::Comma {
                        break;
                    }
                    if args.len() == 3 {
                        return None;
                    }
                    self.bump()?;
                }
                match (function, args.len()) {
                    (FormFunction::Iif, 3) | (FormFunction::Nz, 1 | 2) => (),
                    _ => return None,
                }
                FormExpr::Call { function, args }
            }
            _ => return None,
        };
        (self.bump()? == Token::Close).then_some(value)
    }
}

fn token(text: &str) -> Option<(Token<'_>, usize)> {
    let Some(first) = text.chars().next() else {
        return Some((Token::End, 0));
    };
    let mut bytes = 1;
    let token = match first {
        '(' => Token::Open,
        ')' => Token::Close,
        ',' => Token::Comma,
        '=' => Token::Op(BinaryOp::Equal),
        '&' => Token::Op(BinaryOp::Concat),
        '+' => Token::Op(BinaryOp::Add),
        '-' => Token::Op(BinaryOp::Subtract),
        '*' => Token::Op(BinaryOp::Multiply),
        '/' => Token::Op(BinaryOp::Divide),
        '<' | '>' => match (first, text.as_bytes().get(1)) {
            ('<', Some(b'>')) => {
                bytes = 2;
                Token::Op(BinaryOp::NotEqual)
            }
            ('<', Some(b'=')) => {
                bytes = 2;
                Token::Op(BinaryOp::LessOrEqual)
            }
            ('>', Some(b'=')) => {
                bytes = 2;
                Token::Op(BinaryOp::GreaterOrEqual)
            }
            ('<', _) => Token::Op(BinaryOp::Less),
            _ => Token::Op(BinaryOp::Greater),
        },
        '[' | '#' => {
            let end = text[1..].find(if first == '[' { ']' } else { '#' })? + 1;
            bytes = end + 1;
            let name = &text[1..end];
            if name.is_empty() {
                return None;
            }
            if first == '[' {
                Token::Reference(name)
            } else {
                Token::Date(name)
            }
        }
        '\'' | '"' => {
            let mut start = 1;
            let end = loop {
                let end = start + text[start..].find(first)?;
                if text[end + 1..].starts_with(first) {
                    start = end + 2;
                } else {
                    break end;
                }
            };
            bytes = end + 1;
            Token::Text(&text[1..end], first)
        }
        '0'..='9' | '.' => {
            bytes = text
                .bytes()
                .take_while(|c| c.is_ascii_digit() || *c == b'.')
                .count();
            if text
                .as_bytes()
                .get(bytes)
                .is_some_and(|c| matches!(c, b'e' | b'E'))
            {
                bytes += 1;
                if text
                    .as_bytes()
                    .get(bytes)
                    .is_some_and(|c| matches!(c, b'+' | b'-'))
                {
                    bytes += 1;
                }
                bytes += text[bytes..].bytes().take_while(u8::is_ascii_digit).count();
            }
            Token::Number(&text[..bytes])
        }
        _ if first.is_alphabetic() || first == '_' => {
            bytes = text
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(text.len());
            Token::Name(&text[..bytes])
        }
        _ => return None,
    };
    Some((token, bytes))
}

pub(super) fn literal(budget: &Budget, text: &str) -> Option<Literal> {
    budget.work(text.len()).ok()?;
    let text = text.trim();
    match parse_body(
        budget,
        text.strip_prefix('=').unwrap_or(text).trim(),
        |_| None,
    )? {
        FormExpr::Literal { value } => Some(value),
        _ => None,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "checked scale for forms literals"
)]
fn decimal(budget: &Budget, text: &str, negative: bool) -> Option<Literal> {
    let (mantissa, exponent) = if let Some((m, e)) = text.split_once(['e', 'E']) {
        (m, parse_integer::<i32>(e)?)
    } else {
        (text, 0)
    };
    let (head, tail) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if head.is_empty() && tail.is_empty() || !tail.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let fraction = i32::try_from(tail.len()).ok()?.checked_sub(exponent)?;
    let scale = usize::try_from(fraction.max(0)).ok()?;
    let padding = usize::try_from(fraction.saturating_neg().max(0)).ok()?;
    budget
        .charge_text(head.len().saturating_add(tail.len()))
        .ok()?;
    let joined = format!("{head}{tail}");
    let significant = joined.trim_start_matches('0');
    if scale > 38 || !significant.is_empty() && significant.len().saturating_add(padding) > 38 {
        return None;
    }
    budget.charge_text(41).ok()?;
    let digits = if significant.is_empty() {
        "0".into()
    } else {
        format!("{significant}{}", "0".repeat(padding))
    };
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let sign = if negative && !significant.is_empty() {
        "-"
    } else {
        ""
    };
    let decimal = if scale == 0 {
        format!("{sign}{digits}")
    } else {
        let (integer, fraction) = digits.split_at(digits.len() - scale);
        format!("{sign}{integer}.{fraction}")
    };
    Some(Literal::Number {
        decimal,
        scale: u32::try_from(scale).ok()?,
    })
}

fn date_time(text: &str) -> Option<Literal> {
    let (date, time) = text.split_once([' ', 'T']).unwrap_or((text, "00:00:00"));
    let mut parts = date.split(['/', '-']);
    let (first, middle, last) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (year, month, day) = if first.len() == 4 {
        (first, middle, last)
    } else if last.len() == 4 {
        (last, first, middle)
    } else {
        return None;
    };
    let (year, month, day) = (
        parse_integer::<u16>(year)?,
        parse_integer::<u8>(month)?,
        parse_integer::<u8>(day)?,
    );
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    let mut parts = time.split(':');
    let hour = parse_integer::<u8>(parts.next()?)?;
    let minute = parse_integer::<u8>(parts.next()?)?;
    let second = parse_integer::<u8>(parts.next().unwrap_or("0"))?;
    if year == 0
        || !(1..=days).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
        || parts.next().is_some()
    {
        return None;
    }
    Some(Literal::DateTime {
        value: format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"),
    })
}

pub(super) fn charge_clone(budget: &Budget, expr: &FormExpr) -> Result<(), Spent> {
    budget.output_records::<FormExpr>(1)?;
    match expr {
        FormExpr::Literal {
            value:
                Literal::Text { value }
                | Literal::DateTime { value }
                | Literal::Number { decimal: value, .. },
        }
        | FormExpr::Field { name: value }
        | FormExpr::Control { name: value } => budget.charge_text(value.len())?,
        FormExpr::Binary { left, right, .. } => {
            charge_clone(budget, left)?;
            charge_clone(budget, right)?;
        }
        FormExpr::Call { args, .. } => {
            for arg in args {
                charge_clone(budget, arg)?;
            }
        }
        FormExpr::Aggregate { arg: Some(arg), .. } => charge_clone(budget, arg)?,
        _ => {}
    }
    Ok(())
}

pub(super) fn contains_aggregate(expr: &FormExpr) -> bool {
    match expr {
        FormExpr::Aggregate { .. } => true,
        FormExpr::Binary { left, right, .. } => {
            contains_aggregate(left) || contains_aggregate(right)
        }
        FormExpr::Call { args, .. } => args.iter().any(contains_aggregate),
        _ => false,
    }
}

pub(super) fn exact_arithmetic(expr: &FormExpr, exact: &impl Fn(&FormExpr) -> bool) -> bool {
    fn contains_exact(expr: &FormExpr, exact: &impl Fn(&FormExpr) -> bool) -> bool {
        exact(expr)
            || match expr {
                FormExpr::Binary { left, right, .. } => {
                    contains_exact(left, exact) || contains_exact(right, exact)
                }
                FormExpr::Call { args, .. } => args.iter().any(|arg| contains_exact(arg, exact)),
                _ => false,
            }
    }
    match expr {
        FormExpr::Binary { op, left, right } => {
            (matches!(
                op,
                BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply | BinaryOp::Divide
            ) && (contains_exact(left, exact) || contains_exact(right, exact)))
                || exact_arithmetic(left, exact)
                || exact_arithmetic(right, exact)
        }
        FormExpr::Call { args, .. } => args.iter().any(|arg| exact_arithmetic(arg, exact)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str, reference: impl Fn(&str) -> Option<FormExpr>) -> Option<FormExpr> {
        super::parse(&Budget::new(u64::MAX, u64::MAX), source, reference)
    }

    #[test]
    fn bare_boolean_words_are_literals_but_bracketed_words_are_references() {
        let field = |name: &str| Some(FormExpr::Field { name: name.into() });
        for (name, value) in [
            ("True", true),
            ("False", false),
            ("Yes", true),
            ("No", false),
            ("ON", true),
            ("off", false),
        ] {
            assert_eq!(
                parse(&format!("=[{name}]"), field),
                field(name),
                "bracketed {name}"
            );
            assert_eq!(
                parse(&format!("={name}"), field),
                Some(FormExpr::Literal {
                    value: Literal::Boolean { value }
                }),
                "bare {name}"
            );
        }
    }

    #[test]
    fn parses_audit_text_and_does_not_admit_an_unrecognized_function() {
        let field = |name: &str| Some(FormExpr::Field { name: name.into() });
        let expr = parse(
            "=IIf([Approved],\"Yes: \",\"No: \") & Nz([Date],\"\")",
            field,
        );
        assert!(matches!(
            expr,
            Some(FormExpr::Binary {
                op: BinaryOp::Concat,
                ..
            })
        ));
        assert!(parse("=Lookup([Date])", field).is_none());
        assert!(parse("=Nz([Date],Null,0)", field).is_none());
        assert!(parse("=Nz([Date],Null) junk", field).is_none());
    }

    #[test]
    fn distinguishes_arithmetic_from_a_connector_aggregate() {
        let field = |name: &str| Some(FormExpr::Field { name: name.into() });
        let exact = |expr: &FormExpr| matches!(expr, FormExpr::Field { name } if name == "Price");
        assert!(exact_arithmetic(
            &parse("=[Price]*[Units]", field).unwrap(),
            &exact
        ));
        assert!(!exact_arithmetic(
            &parse("=Sum([Price]*[Units])", field).unwrap(),
            &exact
        ));
        assert_eq!(
            literal(&Budget::new(u64::MAX, u64::MAX), "-000.025e1"),
            Some(Literal::Number {
                decimal: "-0.25".into(),
                scale: 2
            })
        );
    }
}
