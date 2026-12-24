use std::borrow::Cow;

use sha2::{Digest, Sha256};

use super::oracle::lower_hex;
use super::v1::{MAX_CELL_BYTES, MAX_ROW_BYTES};
use super::{Sha256Digest, ValueType};
use crate::number::parse_integer;

/// One canonical cell, with text represented by its original UTF-16 code units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// A null, distinct from an empty string.
    Null,
    /// Binary data. Empty attachment contents are distinct from null.
    Binary(Vec<u8>),
    /// Canonical text, possibly containing unpaired surrogates.
    Text(Vec<u16>),
}

/// A row in the table or result's column order.
pub type Row = Vec<Cell>;

const BOM: &[u8] = b"\xef\xbb\xbf";

pub(super) fn starts_with_mark(bytes: &[u8]) -> bool {
    bytes.starts_with(BOM)
}

pub(super) struct ColumnType {
    kind: ValueType,
    scale: u32,
}

impl ColumnType {
    pub(super) const fn new(kind: ValueType, scale: Option<u32>) -> Option<Self> {
        match (kind, scale) {
            (ValueType::Decimal, Some(scale)) => Some(Self { kind, scale }),
            (ValueType::Decimal, None) | (_, Some(_)) => None,
            (_, None) => Some(Self { kind, scale: 0 }),
        }
    }

    fn parse_cell(&self, field: &str) -> Option<Cell> {
        if field == r"\N" {
            return (self.kind != ValueType::YesNo).then_some(Cell::Null);
        }
        if self.kind.is_binary() {
            return binary(field).map(Cell::Binary);
        }
        let units = text_units(field)?;
        if !matches!(self.kind, ValueType::Text | ValueType::LongText) {
            let value = if field.contains('\\') {
                let mut ascii = String::with_capacity(units.len());
                for &unit in &units {
                    ascii.push(char::from_u32(u32::from(unit)).filter(char::is_ascii)?);
                }
                Cow::Owned(ascii)
            } else {
                Cow::Borrowed(field)
            };
            if !self.valid_text(&value) {
                return None;
            }
        }
        Some(Cell::Text(units))
    }

    pub(super) fn valid_text(&self, value: &str) -> bool {
        match self.kind {
            ValueType::YesNo => matches!(value, "0" | "1"),
            ValueType::Byte => digits(value) && parse_integer::<u8>(value).is_some(),
            ValueType::Integer => integer(value) && parse_integer::<i16>(value).is_some(),
            ValueType::LongInteger => integer(value) && parse_integer::<i32>(value).is_some(),
            ValueType::LargeNumber => integer(value) && parse_integer::<i64>(value).is_some(),
            ValueType::Currency => fixed_scale(value, 4),
            ValueType::Decimal => fixed_scale(value, self.scale),
            ValueType::Single => upper_hex(value, 8),
            ValueType::Double => upper_hex(value, 16),
            ValueType::DateTime => date_time(value),
            ValueType::Guid => guid(value),
            ValueType::Text | ValueType::LongText => true,
            ValueType::Binary | ValueType::OleObject | ValueType::VarBinary => false,
        }
    }
}

#[derive(Debug)]
pub(super) enum RowError {
    Limit,
    Structure,
    Cell(usize),
}

pub(super) fn parse_row(
    bytes: &[u8],
    columns: &[ColumnType],
    row: &mut Row,
) -> Result<(), RowError> {
    if bytes.len() > MAX_ROW_BYTES {
        return Err(RowError::Limit);
    }
    let bytes = bytes.strip_suffix(b"\n").ok_or(RowError::Structure)?;
    let mut fields = bytes.split(|&byte| byte == b'\t');
    row.clear();
    if columns.is_empty() {
        if !bytes.is_empty() {
            return Err(RowError::Structure);
        }
    } else {
        for (index, column) in columns.iter().enumerate() {
            let field = fields.next().ok_or(RowError::Structure)?;
            if field.len() > MAX_CELL_BYTES {
                return Err(RowError::Limit);
            }
            let field = std::str::from_utf8(field).map_err(|_| RowError::Cell(index + 1))?;
            row.push(column.parse_cell(field).ok_or(RowError::Cell(index + 1))?);
        }
        if fields.next().is_some() {
            return Err(RowError::Structure);
        }
    }

    Ok(())
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.as_bytes().iter().all(u8::is_ascii_digit)
}

fn integer(value: &str) -> bool {
    digits(value.strip_prefix('-').unwrap_or(value))
}

fn fixed_scale(value: &str, scale: u32) -> bool {
    if scale == 0 {
        return integer(value);
    }
    value.split_once('.').is_some_and(|(whole, fraction)| {
        integer(whole) && fraction.len() as u64 == u64::from(scale) && digits(fraction)
    })
}

fn upper_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
}

fn guid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                lower_hex(byte).is_some()
            }
        })
}

fn date_time(value: &str) -> bool {
    if value.len() != 23 {
        return false;
    }
    let Some(bytes) = value.as_bytes().first_chunk::<23>() else {
        return false;
    };
    if [
        bytes[4], bytes[7], bytes[10], bytes[13], bytes[16], bytes[19],
    ] != *b"--T::."
        || !bytes[20..].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let number = |bytes: &[u8]| {
        bytes.iter().try_fold(0_u32, |n, &b| {
            b.is_ascii_digit().then(|| n * 10 + u32::from(b - b'0'))
        })
    };
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        number(&bytes[..4]),
        number(&bytes[5..7]),
        number(&bytes[8..10]),
        number(&bytes[11..13]),
        number(&bytes[14..16]),
        number(&bytes[17..19]),
    ) else {
        return false;
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    year != 0 && (1..=days).contains(&day) && hour < 24 && minute < 60 && second < 60
}

fn binary(field: &str) -> Option<Vec<u8>> {
    if field.is_empty() || !field.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(field.len() / 2);
    for pair in field.as_bytes().chunks_exact(2) {
        bytes.push((lower_hex(pair[0])? << 4) | lower_hex(pair[1])?);
    }
    Some(bytes)
}

fn text_units(field: &str) -> Option<Vec<u16>> {
    let mut chars = field.chars();
    let mut units = Vec::with_capacity(field.len());
    while let Some(ch) = chars.next() {
        let code = match ch {
            '\\' => match chars.next()? {
                '\\' => 92,
                't' => 9,
                'n' => 10,
                'r' => 13,
                'u' => escaped_unit(&mut chars)?,
                _ => return None,
            },
            '\0'..='\u{1f}' | '\u{7f}' => return None,
            _ => {
                units.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
                continue;
            }
        };
        units.push(code);
    }
    Some(units)
}

fn escaped_unit(chars: &mut std::str::Chars<'_>) -> Option<u16> {
    (0..4).try_fold(0_u16, |n, _| {
        let digit = match chars.next()? {
            digit @ '0'..='9' => digit as u8 - b'0',
            digit @ 'A'..='F' => digit as u8 - b'A' + 10,
            _ => return None,
        };
        Some((n << 4) | u16::from(digit))
    })
}

pub(super) fn hash_row(row: &[Cell]) -> Sha256Digest {
    hash_cells(row)
}

pub(super) fn hash_cells<'a>(cells: impl IntoIterator<Item = &'a Cell>) -> Sha256Digest {
    let mut hash = Sha256::new();
    for cell in cells {
        match cell {
            Cell::Null => hash.update([0]),
            Cell::Binary(bytes) => {
                hash.update([1]);
                hash.update((bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
            Cell::Text(units) => {
                hash.update([2]);
                hash.update(((units.len() as u64) * 2).to_be_bytes());
                for &unit in units {
                    hash.update(unit.to_le_bytes());
                }
            }
        }
    }
    Sha256Digest::from_bytes(hash.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_projection_keeps_ordinals_null_empty_and_utf16_units() {
        let row = [
            Cell::Null,
            Cell::Text(vec![0xd800, 0x263a]),
            Cell::Text(vec![]),
        ];
        let expected = Sha256Digest::parse(
            b"bb09646ec614540e54c8dab413069af5ea9367f8933dc211d3df6062b0dbfe28",
        );
        assert_eq!(Some(hash_cells([&row[2], &row[0], &row[1]])), expected);
        assert_ne!(hash_row(&row), hash_cells([&row[2], &row[0], &row[1]]));
    }

    #[test]
    fn encoded_cell_and_row_sizes_are_independent_inclusive_limits() {
        let text = ColumnType {
            kind: ValueType::Text,
            scale: 0,
        };
        let mut decoded = Vec::with_capacity(4);
        let mut cell = vec![b'a'; MAX_CELL_BYTES + 1];
        cell[MAX_CELL_BYTES] = b'\n';
        assert!(parse_row(&cell, std::slice::from_ref(&text), &mut decoded).is_ok());
        cell[MAX_CELL_BYTES] = b'a';
        cell.push(b'\n');
        assert!(matches!(
            parse_row(&cell, std::slice::from_ref(&text), &mut decoded),
            Err(RowError::Limit)
        ));

        let mut row = vec![b'a'; MAX_ROW_BYTES];
        for column in 1..=3 {
            row[column * (MAX_CELL_BYTES + 1) - 1] = b'\t';
        }
        row[MAX_ROW_BYTES - 1] = b'\n';
        let columns = [
            text,
            ColumnType {
                kind: ValueType::Text,
                scale: 0,
            },
            ColumnType {
                kind: ValueType::Text,
                scale: 0,
            },
            ColumnType {
                kind: ValueType::Text,
                scale: 0,
            },
        ];
        assert!(parse_row(&row, &columns, &mut decoded).is_ok());
        row[MAX_ROW_BYTES - 1] = b'a';
        row.push(b'\n');
        assert!(matches!(
            parse_row(&row, &columns, &mut decoded),
            Err(RowError::Limit)
        ));
    }
}
