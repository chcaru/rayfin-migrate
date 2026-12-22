use crate::number::parse_integer;

use super::super::{Cell, ValueType, rows::ColumnType};
use super::SqlType;

pub(in super::super) fn decode_literal(kind: SqlType, input: &mut &str) -> Option<Cell> {
    let canonical = match kind {
        _ if consume(input, "NULL") => return Some(Cell::Null),
        SqlType::ShortText(_) | SqlType::LongText => return Some(Cell::Text(text(input)?)),
        SqlType::Ole => return Some(Cell::Binary(hex(input)?)),
        SqlType::Date | SqlType::Guid => {
            let value = take_quoted(input)?;
            let value_type = if kind == SqlType::Date {
                ValueType::DateTime
            } else {
                ValueType::Guid
            };
            if !ColumnType::new(value_type, None)?.valid_text(value) {
                return None;
            }
            value.to_owned()
        }
        SqlType::Float => format!("{:016X}", float(input)?.to_bits()),
        SqlType::Real => {
            let value = normal_float(token(input))? as f32;
            if !value.is_finite() {
                return None;
            }
            format!("{:08X}", value.to_bits())
        }
        SqlType::Bit => {
            let value = token(input);
            if !matches!(value, "0" | "1") {
                return None;
            }
            value.to_owned()
        }
        SqlType::TinyInt => parse_integer::<u8>(token(input))?.to_string(),
        SqlType::SmallInt => parse_integer::<i16>(token(input))?.to_string(),
        SqlType::Int | SqlType::Identity => parse_integer::<i32>(token(input))?.to_string(),
        SqlType::BigInt => parse_integer::<i64>(token(input))?.to_string(),
        SqlType::Decimal { precision, scale } => fixed(token(input), precision, scale)?,
    };
    Some(Cell::Text(canonical.encode_utf16().collect()))
}

pub(super) fn consume(input: &mut &str, expected: &str) -> bool {
    if let Some(rest) = input.strip_prefix(expected) {
        *input = rest;
        true
    } else {
        false
    }
}

fn token<'a>(input: &mut &'a str) -> &'a str {
    let end = input.find([',', ')', ' ']).unwrap_or(input.len());
    let (value, rest) = input.split_at(end);
    *input = rest;
    value
}

fn take_quoted<'a>(input: &mut &'a str) -> Option<&'a str> {
    let (value, rest) = input.strip_prefix('\'')?.split_once('\'')?;
    *input = rest;
    Some(value)
}

fn text(input: &mut &str) -> Option<Vec<u16>> {
    if consume(input, "CONVERT(nvarchar(max), ") {
        let bytes = hex(input)?;
        if !consume(input, ")") || !bytes.len().is_multiple_of(2) {
            return None;
        }
        return Some(
            bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect(),
        );
    }
    if !consume(input, "N'") {
        return None;
    }
    let mut units = Vec::new();
    loop {
        let (part, rest) = input.split_once('\'')?;
        if !part.bytes().all(|b| matches!(b, b' '..=b'~') && b != b'$') {
            return None;
        }
        units.extend(part.bytes().map(u16::from));
        *input = rest;
        if !consume(input, "'") {
            return Some(units);
        }
        units.push(u16::from(b'\''));
    }
}

fn hex(input: &mut &str) -> Option<Vec<u8>> {
    if !consume(input, "0x") {
        return None;
    }
    let value = token(input);
    if !value.len().is_multiple_of(2) {
        return None;
    }
    fn digit(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|p| Some(16 * digit(p[0])? + digit(p[1])?))
        .collect()
}

fn float(input: &mut &str) -> Option<f64> {
    if consume(input, "(") {
        let numerator = normal_float(token(input))?;
        if !numerator.is_normal() || !consume(input, " / 4503599627370496E0)") {
            return None;
        }
        let result = numerator / 4_503_599_627_370_496.0;
        return result.is_subnormal().then_some(result);
    }
    normal_float(token(input))
}

#[allow(
    clippy::disallowed_methods,
    reason = "a bounded SQL literal parsed as a primitive float"
)]
fn normal_float(value: &str) -> Option<f64> {
    if value == "-0E0" {
        return Some(-0.0);
    }
    let (coefficient, exponent) = value.split_once('E')?;
    let coefficient = coefficient.strip_prefix('-').unwrap_or(coefficient);
    let (integer, fraction) = coefficient.split_once('.')?;
    if integer.len() != 1
        || fraction.len() != 16
        || !integer
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || exponent.len() != 4
        || !exponent.starts_with(['+', '-'])
        || !exponent[1..].bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let result = value.parse::<f64>().ok()?;
    (result.is_normal() || result == 0.0).then_some(result)
}

fn fixed(value: &str, precision: u32, scale: u32) -> Option<String> {
    if !ColumnType::new(ValueType::Decimal, Some(scale))?.valid_text(value) {
        return None;
    }
    let (negative, unsigned) = value
        .strip_prefix('-')
        .map_or((false, value), |s| (true, s));
    let (whole, tail) = unsigned
        .split_once('.')
        .map_or((unsigned, ""), |(a, b)| (a, b));
    let whole = whole.trim_start_matches('0');
    if whole.len() > (precision - scale) as usize {
        return None;
    }
    let sign = if negative && (!whole.is_empty() || tail.bytes().any(|b| b != b'0')) {
        "-"
    } else {
        ""
    };
    let whole = if whole.is_empty() { "0" } else { whole };
    Some(if scale == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{tail}")
    })
}
