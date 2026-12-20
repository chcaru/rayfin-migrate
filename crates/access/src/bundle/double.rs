use serde::Serialize;

use super::{Cell, Table, ValueType};

/// Counts of exported local table values not preserved by a round trip through a double.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InexactInDouble {
    /// Currency values changed.
    pub currency: u64,
    /// Decimal values changed.
    pub decimal: u64,
    /// Large Number values changed.
    pub large_number: u64,
    /// Double values changed (always zero).
    pub double: u64,
    /// Single values changed (always zero).
    pub single: u64,
}

impl InexactInDouble {
    pub(super) fn observe(&mut self, table: &Table, cells: &[Cell]) {
        for (field, cell) in table.fields.iter().filter(|field| field.in_row).zip(cells) {
            let (Some(kind), Cell::Text(units)) = (field.value_type, cell) else {
                continue;
            };
            let counter = match kind {
                ValueType::Currency => &mut self.currency,
                ValueType::Decimal => &mut self.decimal,
                ValueType::LargeNumber => &mut self.large_number,
                _ => continue,
            };
            *counter += u64::from(!survives(units));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Decimal {
    negative: bool,
    coefficient: u64,
    exponent: i32,
}

// A finite binary64 needs at most 17 significant decimal digits to round-trip.
const COEFFICIENT_LIMIT: u64 = 100_000_000_000_000_000;

fn normalize(units: impl Iterator<Item = u16>) -> Option<Decimal> {
    let mut units = units.peekable();
    let negative = units.next_if_eq(&u16::from(b'-')).is_some();
    let mut coefficient = 0_u64;
    let mut exponent = 0_i32;
    let mut zeros = 0_u16;
    let mut fractional = false;
    for unit in units {
        if unit == u16::from(b'.') && !fractional {
            fractional = true;
            continue;
        }
        let digit = unit
            .checked_sub(u16::from(b'0'))
            .filter(|&digit| digit <= 9)?;
        exponent = exponent.checked_sub(i32::from(fractional))?;
        if digit == 0 {
            zeros = zeros.checked_add(u16::from(coefficient != 0))?;
        } else {
            coefficient = coefficient
                .checked_mul(10_u64.checked_pow(u32::from(zeros) + 1)?)?
                .checked_add(u64::from(digit))
                .filter(|&value| value < COEFFICIENT_LIMIT)?;
            zeros = 0;
        }
    }
    Some(Decimal {
        negative: negative && coefficient != 0,
        coefficient,
        exponent: if coefficient == 0 {
            0
        } else {
            exponent.checked_add(i32::from(zeros))?
        },
    })
}

fn survives(units: &[u16]) -> bool {
    let Some(original) = normalize(units.iter().copied()) else {
        return false;
    };
    if original.coefficient == 0 {
        return true;
    }
    let sign = if original.negative { "-" } else { "" };
    #[expect(
        clippy::disallowed_methods,
        reason = "bounded decimal-to-double conversion"
    )]
    let Ok(double) = format!("{sign}{}e{}", original.coefficient, original.exponent).parse::<f64>()
    else {
        return false;
    };
    if !double.is_finite() || double == 0.0 {
        return false;
    }
    let shortest = format!("{double:e}");
    let Some((coefficient, exponent)) = shortest.split_once('e') else {
        return false;
    };
    let Some(mut round_trip) = normalize(coefficient.bytes().map(u16::from)) else {
        return false;
    };
    let Some(exponent) = crate::number::parse_integer::<i32>(exponent) else {
        return false;
    };
    round_trip.exponent += exponent;
    round_trip == original
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactness_uses_the_shortest_decimal_not_binary_equality() {
        for text in [
            "123456789012345",
            "1234567890123456",
            "9007199254740992",
            "0.0001",
            "00012.5000",
            "-0.0000000000",
            "1.000000000000000000000000000",
        ] {
            assert!(survives(&text.encode_utf16().collect::<Vec<_>>()), "{text}");
        }
        for text in [
            "9007199254740993",
            "922337203685477.5807",
            "-922337203685477.5808",
            "0.1234567890123456789012345678",
        ] {
            assert!(
                !survives(&text.encode_utf16().collect::<Vec<_>>()),
                "{text}"
            );
        }
    }
}
