use crate::number::parse_integer;

use super::super::Cell;
use super::SqlType;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ValueError {
    NonFinite,
    OutsideColumn,
}

pub(in super::super) fn encode_literal(kind: SqlType, cell: &Cell) -> Result<String, ValueError> {
    match (kind, cell) {
        (_, Cell::Null) => Ok("NULL".to_owned()),
        (SqlType::Ole, Cell::Binary(bytes)) => {
            let mut out = "0x".to_owned();
            hex(&mut out, bytes.iter().copied());
            Ok(out)
        }
        (SqlType::ShortText(n), Cell::Text(text)) if text.len() > n as usize => {
            Err(ValueError::OutsideColumn)
        }
        (SqlType::ShortText(_) | SqlType::LongText, Cell::Text(text)) => Ok(quoted_text(text)),
        (kind, Cell::Text(text)) => {
            let value = String::from_utf16(text).map_err(|_| ValueError::OutsideColumn)?;
            match kind {
                SqlType::Real => {
                    let bits =
                        u32::from_str_radix(&value, 16).map_err(|_| ValueError::OutsideColumn)?;
                    float_literal(f64::from(f32::from_bits(bits)))
                }
                SqlType::Float => {
                    let bits =
                        u64::from_str_radix(&value, 16).map_err(|_| ValueError::OutsideColumn)?;
                    float_literal(f64::from_bits(bits))
                }
                SqlType::Decimal { precision, scale } => decimal(&value, precision, scale)
                    .then_some(value)
                    .ok_or(ValueError::OutsideColumn),
                SqlType::Date | SqlType::Guid => Ok(format!("'{value}'")),
                SqlType::ShortText(_) | SqlType::LongText | SqlType::Ole => {
                    Err(ValueError::OutsideColumn)
                }
                _ => Ok(value),
            }
        }
        _ => Err(ValueError::OutsideColumn),
    }
}

fn decimal(value: &str, precision: u32, scale: u32) -> bool {
    let value = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && fraction.bytes().all(|b| b.is_ascii_digit())
        && fraction.len() == scale as usize
        && whole.trim_start_matches('0').len() <= (precision - scale) as usize
}

pub(super) fn quoted_text(text: &[u16]) -> String {
    if text
        .iter()
        .all(|&unit| (32..=126).contains(&unit) && unit != u16::from(b'$'))
    {
        let mut out = String::from("N'");
        for &unit in text {
            let ch = char::from(unit as u8);
            out.push(ch);
            if ch == '\'' {
                out.push(ch);
            }
        }
        out.push('\'');
        return out;
    }
    let mut out = String::from("CONVERT(nvarchar(max), 0x");
    hex(&mut out, text.iter().flat_map(|unit| unit.to_le_bytes()));
    out.push(')');
    out
}

fn hex(out: &mut String, bytes: impl Iterator<Item = u8>) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 15)]));
    }
}

fn float_literal(value: f64) -> Result<String, ValueError> {
    if !value.is_finite() {
        return Err(ValueError::NonFinite);
    }
    if value == 0.0 && value.is_sign_negative() {
        return Ok("-0E0".to_owned());
    }
    if value.is_subnormal() {
        let significand = value.to_bits() & ((1 << 52) - 1);
        let numerator = (significand as f64 * f64::MIN_POSITIVE).copysign(value);
        return Ok(format!("({} / 4503599627370496E0)", scientific(numerator)));
    }
    Ok(scientific(value))
}

fn scientific(value: f64) -> String {
    let rust = format!("{value:.16E}");
    if let Some((coefficient, exponent)) = rust.split_once('E')
        && let Some(exponent) = parse_integer::<i16>(exponent)
    {
        return format!("{coefficient}E{exponent:+04}");
    }
    rust
}
