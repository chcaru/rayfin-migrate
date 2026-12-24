//! A reader for the Arrow IPC streams the `executeDaxQueries` endpoint answers with.
//!
//! The endpoint answers one Arrow IPC stream per `EVALUATE` statement, one after the other in
//! one body (`docs/spikes/fusion.md`, "Several statements in one request"). This reader splits
//! a body into its streams and decodes each into rows of [`DaxValue`], the values the JSON
//! endpoint's client produces, so that a result read either way is compared the same way.
//!
//! It reads the subset of Arrow that Power BI sends (`docs/spikes/model-and-dax.md`, "The
//! Arrow endpoint"), and refuses anything else with a typed error, never a guess:
//!
//! - integers of 8 to 64 bits, doubles (and singles), `Decimal128`, `Bool`, `Utf8` and
//!   `LargeUtf8`, `Date32`, `Date64`, `Timestamp` without a zone, and `Null`;
//! - any of them dictionary-encoded, with dictionary batches that replace or extend a
//!   dictionary;
//! - buffers uncompressed or compressed with LZ4 frames (Zstandard is refused); a buffer that
//!   is not a well formed frame makes the stream malformed.
//!
//! The Flatbuffers metadata is read by hand, every offset bounds-checked: the reader depends
//! on no Arrow or Flatbuffers crate (AGENTS.md: few dependencies). Its layout is the Arrow
//! columnar format's `Message.fbs` and `Schema.fbs`.

use std::collections::BTreeMap;
use std::time::Instant;

use crate::dax::{DaxType, DaxValue};
use crate::http::Clock;
use crate::lz4::{Lz4Error, decompress_frame};
pub use bounded::BoundedTable;
use bounded::Budget;

mod bounded;
pub(crate) use bounded::BODY;

/// Why an Arrow answer could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ArrowError {
    /// The bytes do not have the shape of an Arrow IPC stream.
    #[error("the Arrow stream is not well formed: {0}")]
    Malformed(String),
    /// The stream uses a part of Arrow this reader does not read.
    #[error("the Arrow stream uses {0}, which this reader does not read")]
    Unsupported(String),
}

impl From<Lz4Error> for ArrowError {
    fn from(error: Lz4Error) -> Self {
        Self::Malformed(error.to_string())
    }
}

/// One column of an Arrow stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrowField {
    /// The field's name as the service wrote it.
    pub name: String,
    /// The type its values are read as.
    pub data_type: DaxType,
}

/// One Arrow stream: a schema and its rows.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrowTable {
    /// The columns, in the stream's order.
    pub fields: Vec<ArrowField>,
    /// The rows, each with one value per field.
    pub rows: Vec<Vec<DaxValue>>,
    /// Whether the stream ended with its end-of-stream marker. A stream cut short (the body
    /// ends inside it, or the next stream's schema follows without the marker) has `false`.
    pub complete: bool,
}

impl ArrowTable {
    /// The index of the field with this name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }
}

/// Every stream of an answer, in order.
///
/// # Errors
///
/// [`ArrowError`] when the bytes are not a sequence of Arrow IPC streams in the subset above.
pub fn read_streams(bytes: &[u8]) -> Result<Vec<ArrowTable>, ArrowError> {
    decode(bytes, Budget::new(None), Stream::finish)
}

pub(crate) fn read_bounded(
    bytes: &[u8],
    clock: &dyn Clock,
    deadline: Instant,
) -> Result<Vec<BoundedTable>, ArrowError> {
    if bytes.len() > BODY {
        return Err(malformed("too many response bytes"));
    }
    decode(
        bytes,
        Budget::new(Some((clock, deadline))),
        |stream, complete| {
            let date32_columns = stream
                .fields
                .iter()
                .map(|f| matches!(f.kind, Kind::Date { millis: false }))
                .collect();
            BoundedTable {
                table: stream.finish(complete),
                date32_columns,
            }
        },
    )
}

fn decode<T>(
    bytes: &[u8],
    mut budget: Budget<'_>,
    finish: impl Fn(Stream, bool) -> T,
) -> Result<Vec<T>, ArrowError> {
    let mut reader = Reader { bytes, at: 0 };
    let mut tables = Vec::new();
    let mut current: Option<Stream> = None;
    while !reader.is_empty() {
        budget.tick()?;
        let Some((metadata, body)) = reader.message()? else {
            let stream = current
                .take()
                .ok_or_else(|| malformed("an end of stream before a schema"))?;
            tables.push(finish(stream, true));
            continue;
        };
        let message = Table::root(metadata)?;
        let header = message.u8(1, 0)?;
        let header_table = message
            .table(2)?
            .ok_or_else(|| malformed("a message without a header"))?;
        match header {
            SCHEMA => {
                if budget.strict() && (current.is_some() || !body.is_empty()) {
                    return Err(malformed("a schema with a body or before end of stream"));
                }
                if let Some(stream) = current.take() {
                    tables.push(finish(stream, false));
                }
                budget.stream(tables.len() + 1)?;
                current = Some(Stream::new(&header_table, &mut budget)?);
            }
            DICTIONARY_BATCH => {
                let stream = current
                    .as_mut()
                    .ok_or_else(|| malformed("a dictionary batch before a schema"))?;
                stream.dictionary(&header_table, body, &mut budget)?;
            }
            RECORD_BATCH => {
                let stream = current
                    .as_mut()
                    .ok_or_else(|| malformed("a record batch before a schema"))?;
                stream.batch(&header_table, body, &mut budget)?;
            }
            other => return Err(ArrowError::Unsupported(format!("message header {other}"))),
        }
    }
    if budget.strict() && (current.is_some() || tables.is_empty()) {
        return Err(malformed(
            "the response has no complete stream or is missing end of stream",
        ));
    }
    if let Some(stream) = current {
        tables.push(finish(stream, false));
    }
    budget.tick()?;
    Ok(tables)
}

const SCHEMA: u8 = 1;
const DICTIONARY_BATCH: u8 = 2;
const RECORD_BATCH: u8 = 3;

fn malformed(what: &str) -> ArrowError {
    ArrowError::Malformed(what.to_owned())
}

/// The messages of the body, framed as `[0xFFFFFFFF] <metadata length> <metadata> <body>`.
/// A message's metadata (a flatbuffer) and its body.
type Message<'a> = (&'a [u8], &'a [u8]);

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn is_empty(&self) -> bool {
        self.at >= self.bytes.len()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], ArrowError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| malformed("the body ends inside a message"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn i32(&mut self) -> Result<i32, ArrowError> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// The next message's metadata and body; `None` at an end-of-stream marker.
    fn message(&mut self) -> Result<Option<Message<'a>>, ArrowError> {
        let mut length = self.i32()?;
        if length == -1 {
            length = self.i32()?;
        }
        if length == 0 {
            return Ok(None);
        }
        let length =
            usize::try_from(length).map_err(|_| malformed("a negative metadata length"))?;
        let metadata = self.take(length)?;
        let body_length = Table::root(metadata)?.i64(3, 0)?;
        let body_length =
            usize::try_from(body_length).map_err(|_| malformed("a negative body length"))?;
        Ok(Some((metadata, self.take(body_length)?)))
    }
}

/// A Flatbuffers table: its position and its vtable's.
#[derive(Clone, Copy)]
struct Table<'a> {
    buf: &'a [u8],
    pos: usize,
    vtable: usize,
    vtable_len: usize,
}

fn read<const N: usize>(buf: &[u8], at: usize) -> Result<[u8; N], ArrowError> {
    at.checked_add(N)
        .and_then(|end| buf.get(at..end))
        .and_then(|s| <[u8; N]>::try_from(s).ok())
        .ok_or_else(|| malformed("an offset outside the metadata"))
}

fn uoffset(buf: &[u8], at: usize) -> Result<usize, ArrowError> {
    let offset = u32::from_le_bytes(read::<4>(buf, at)?);
    at.checked_add(offset as usize)
        .ok_or_else(|| malformed("an offset outside the metadata"))
}

impl<'a> Table<'a> {
    fn root(buf: &'a [u8]) -> Result<Self, ArrowError> {
        Self::at(buf, uoffset(buf, 0)?)
    }

    fn at(buf: &'a [u8], pos: usize) -> Result<Self, ArrowError> {
        let soffset = i64::from(i32::from_le_bytes(read::<4>(buf, pos)?));
        let vtable = i64::try_from(pos)
            .ok()
            .and_then(|p| usize::try_from(p - soffset).ok())
            .ok_or_else(|| malformed("a vtable outside the metadata"))?;
        let vtable_len = usize::from(u16::from_le_bytes(read::<2>(buf, vtable)?));
        Ok(Self {
            buf,
            pos,
            vtable,
            vtable_len,
        })
    }

    /// The position of field `i`'s value, when the table has it.
    fn field(&self, i: usize) -> Result<Option<usize>, ArrowError> {
        let entry = 4 + 2 * i;
        if entry + 2 > self.vtable_len {
            return Ok(None);
        }
        let offset = u16::from_le_bytes(read::<2>(self.buf, self.vtable + entry)?);
        Ok((offset != 0).then(|| self.pos + usize::from(offset)))
    }

    fn u8(&self, i: usize, default: u8) -> Result<u8, ArrowError> {
        match self.field(i)? {
            Some(at) => Ok(read::<1>(self.buf, at)?[0]),
            None => Ok(default),
        }
    }

    fn bool(&self, i: usize) -> Result<bool, ArrowError> {
        Ok(self.u8(i, 0)? != 0)
    }

    fn i16(&self, i: usize, default: i16) -> Result<i16, ArrowError> {
        match self.field(i)? {
            Some(at) => Ok(i16::from_le_bytes(read::<2>(self.buf, at)?)),
            None => Ok(default),
        }
    }

    fn i32(&self, i: usize, default: i32) -> Result<i32, ArrowError> {
        match self.field(i)? {
            Some(at) => Ok(i32::from_le_bytes(read::<4>(self.buf, at)?)),
            None => Ok(default),
        }
    }

    fn i64(&self, i: usize, default: i64) -> Result<i64, ArrowError> {
        match self.field(i)? {
            Some(at) => Ok(i64::from_le_bytes(read::<8>(self.buf, at)?)),
            None => Ok(default),
        }
    }

    fn table(&self, i: usize) -> Result<Option<Self>, ArrowError> {
        match self.field(i)? {
            Some(at) => Ok(Some(Self::at(self.buf, uoffset(self.buf, at)?)?)),
            None => Ok(None),
        }
    }

    fn string(&self, i: usize) -> Result<Option<&'a str>, ArrowError> {
        let Some((start, len)) = self.vector(i)? else {
            return Ok(None);
        };
        let bytes = start
            .checked_add(len)
            .and_then(|end| self.buf.get(start..end))
            .ok_or_else(|| malformed("a string outside the metadata"))?;
        std::str::from_utf8(bytes)
            .map(Some)
            .map_err(|_| malformed("a name that is not UTF-8"))
    }

    /// A vector's first element's position and its length.
    fn vector(&self, i: usize) -> Result<Option<(usize, usize)>, ArrowError> {
        let Some(at) = self.field(i)? else {
            return Ok(None);
        };
        let start = uoffset(self.buf, at)?;
        let len = u32::from_le_bytes(read::<4>(self.buf, start)?) as usize;
        Ok(Some((start + 4, len)))
    }

    fn tables(&self, i: usize) -> Result<Vec<Self>, ArrowError> {
        let Some((start, len)) = self.vector(i)? else {
            return Ok(Vec::new());
        };
        (0..len)
            .map(|j| Self::at(self.buf, uoffset(self.buf, start + 4 * j)?))
            .collect()
    }

    /// A vector of structs of two `i64`s (`FieldNode`, `Buffer`).
    fn pairs(&self, i: usize) -> Result<Vec<(i64, i64)>, ArrowError> {
        let Some((start, len)) = self.vector(i)? else {
            return Ok(Vec::new());
        };
        (0..len)
            .map(|j| {
                let at = start + 16 * j;
                Ok((
                    i64::from_le_bytes(read::<8>(self.buf, at)?),
                    i64::from_le_bytes(read::<8>(self.buf, at + 8)?),
                ))
            })
            .collect()
    }
}

/// The value type of a field (`Schema.fbs`, union `Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Null,
    Int { bytes: usize, signed: bool },
    Float { bytes: usize },
    Utf8 { large: bool },
    Bool,
    Decimal { scale: i32 },
    Date { millis: bool },
    Timestamp { per_second: i64 },
}

impl Kind {
    fn read(type_type: u8, table: Option<Table<'_>>) -> Result<Self, ArrowError> {
        let need = || table.ok_or_else(|| malformed("a type without its table"));
        Ok(match type_type {
            1 => Self::Null,
            2 => Self::int(&need()?)?,
            3 => match need()?.i16(0, 0)? {
                1 => Self::Float { bytes: 4 },
                2 => Self::Float { bytes: 8 },
                _ => return Err(ArrowError::Unsupported("half-precision floats".to_owned())),
            },
            5 => Self::Utf8 { large: false },
            20 => Self::Utf8 { large: true },
            6 => Self::Bool,
            7 => {
                let t = need()?;
                if t.i32(2, 128)? != 128 {
                    return Err(ArrowError::Unsupported(
                        "decimals of other than 128 bits".to_owned(),
                    ));
                }
                let scale = t.i32(1, 0)?;
                if scale < 0 {
                    return Err(ArrowError::Unsupported(
                        "decimals of a negative scale".to_owned(),
                    ));
                }
                Self::Decimal { scale }
            }
            8 => Self::Date {
                millis: need()?.i16(0, 1)? == 1,
            },
            10 => {
                let t = need()?;
                if t.string(1)?.is_some_and(|z| !z.is_empty()) {
                    return Err(ArrowError::Unsupported(
                        "timestamps with a time zone".to_owned(),
                    ));
                }
                Self::Timestamp {
                    per_second: match t.i16(0, 0)? {
                        0 => 1,
                        1 => 1_000,
                        2 => 1_000_000,
                        3 => 1_000_000_000,
                        _ => return Err(malformed("an unknown time unit")),
                    },
                }
            }
            other => return Err(ArrowError::Unsupported(format!("the type {other}"))),
        })
    }

    fn int(table: &Table<'_>) -> Result<Self, ArrowError> {
        let bits = table.i32(0, 0)?;
        let bytes = match bits {
            8 => 1,
            16 => 2,
            32 => 4,
            64 => 8,
            _ => return Err(malformed("an integer of an unknown width")),
        };
        Ok(Self::Int {
            bytes,
            signed: table.bool(1)?,
        })
    }

    fn dax_type(self) -> DaxType {
        match self {
            Self::Null => DaxType::Unknown,
            Self::Int { .. } => DaxType::Int64,
            Self::Float { .. } => DaxType::Double,
            Self::Utf8 { .. } => DaxType::String,
            Self::Bool => DaxType::Boolean,
            Self::Decimal { .. } => DaxType::Decimal,
            Self::Date { .. } | Self::Timestamp { .. } => DaxType::DateTime,
        }
    }
}

/// A field of a schema: its value type, and its dictionary when it is dictionary-encoded.
struct Field {
    name: String,
    kind: Kind,
    dictionary: Option<(i64, Kind)>,
}

impl Field {
    fn read(table: &Table<'_>, budget: &mut Budget<'_>) -> Result<Self, ArrowError> {
        let name = table.string(0)?.unwrap_or_default();
        budget.charge(name.len(), 2)?;
        let name = name.to_owned();
        let nested = if budget.strict() {
            table.vector(5)?.is_some_and(|(_, len)| len != 0)
        } else {
            !table.tables(5)?.is_empty()
        };
        if nested {
            return Err(ArrowError::Unsupported(format!("nested types ({name})")));
        }
        let tag = table.u8(2, 0)?;
        let ty = table.table(3)?;
        if budget.strict()
            && tag == 8
            && let Some(date) = ty
            && !matches!(date.i16(0, 1)?, 0 | 1)
        {
            return Err(malformed("an unknown date unit"));
        }
        let kind = Kind::read(tag, ty)?;
        if budget.strict() && matches!(kind, Kind::Decimal { scale } if scale > 38) {
            return Err(malformed("a decimal scale above Decimal128 precision"));
        }
        let dictionary = match table.table(4)? {
            Some(encoding) => {
                let index = encoding
                    .table(1)?
                    .ok_or_else(|| malformed("a dictionary without its index type"))?;
                Some((encoding.i64(0, 0)?, Kind::int(&index)?))
            }
            None => None,
        };
        Ok(Self {
            name,
            kind,
            dictionary,
        })
    }
}

/// A stream being read: its schema, its dictionaries and the rows so far.
struct Stream {
    fields: Vec<Field>,
    dictionaries: BTreeMap<i64, Vec<DaxValue>>,
    rows: Vec<Vec<DaxValue>>,
}

impl Stream {
    fn new(schema: &Table<'_>, budget: &mut Budget<'_>) -> Result<Self, ArrowError> {
        if budget.strict() {
            let n = schema.vector(1)?.map_or(0, |(_, n)| n);
            budget.columns(n)?;
            budget.charge(n, 256)?;
            if n == 0 || schema.i16(0, 0)? != 0 {
                return Err(malformed("an empty or non-little-endian schema"));
            }
        }
        let fields: Vec<Field> = schema
            .tables(1)?
            .iter()
            .map(|field| Field::read(field, budget))
            .collect::<Result<_, _>>()?;
        if budget.strict() {
            for (i, field) in fields.iter().enumerate() {
                if let Some((id, _)) = field.dictionary
                    && fields[..i].iter().any(|other| {
                        other.dictionary.is_some_and(|(other_id, _)| other_id == id)
                            && other.kind != field.kind
                    })
                {
                    return Err(malformed("a dictionary ID with incompatible value kinds"));
                }
            }
        }
        Ok(Self {
            fields,
            dictionaries: BTreeMap::new(),
            rows: Vec::new(),
        })
    }

    fn finish(self, complete: bool) -> ArrowTable {
        ArrowTable {
            fields: self
                .fields
                .into_iter()
                .map(|f| ArrowField {
                    name: f.name,
                    data_type: f.kind.dax_type(),
                })
                .collect(),
            rows: self.rows,
            complete,
        }
    }

    fn dictionary(
        &mut self,
        batch: &Table<'_>,
        body: &[u8],
        budget: &mut Budget<'_>,
    ) -> Result<(), ArrowError> {
        let id = batch.i64(0, 0)?;
        let kind = self
            .fields
            .iter()
            .find(|f| f.dictionary.is_some_and(|(i, _)| i == id))
            .map(|f| f.kind)
            .ok_or_else(|| malformed("a dictionary batch no field uses"))?;
        let data = batch
            .table(1)?
            .ok_or_else(|| malformed("a dictionary batch without data"))?;
        let bounded_delta = if budget.strict() {
            Some(batch.bool(2)?)
        } else {
            None
        };
        let prior = if bounded_delta == Some(true) {
            self.dictionaries
                .get(&id)
                .ok_or_else(|| malformed("a delta dictionary without a base"))?
                .len()
        } else {
            0
        };
        let reader = Batch::new(&data, body, 1, prior, budget)?;
        budget.charge(1, 128)?;
        let mut columns = reader.columns(&[(kind, None)], &self.dictionaries, budget)?;
        let values = columns.pop().unwrap_or_default();
        if match bounded_delta {
            Some(delta) => delta,
            None => batch.bool(2)?,
        } {
            self.dictionaries.entry(id).or_default().extend(values);
        } else {
            self.dictionaries.insert(id, values);
        }
        Ok(())
    }

    fn batch(
        &mut self,
        batch: &Table<'_>,
        body: &[u8],
        budget: &mut Budget<'_>,
    ) -> Result<(), ArrowError> {
        let bounded_reader = if budget.strict() {
            Some(Batch::new(
                batch,
                body,
                self.fields.len(),
                self.rows.len(),
                budget,
            )?)
        } else {
            None
        };
        budget.charge(self.fields.len(), 96)?;
        let layout: Vec<(Kind, Option<(i64, Kind)>)> =
            self.fields.iter().map(|f| (f.kind, f.dictionary)).collect();
        let reader = match bounded_reader {
            Some(reader) => reader,
            None => Batch::new(batch, body, 0, 0, budget)?,
        };
        let length = reader.length;
        let columns = reader.columns(&layout, &self.dictionaries, budget)?;
        for r in 0..length {
            budget.tick()?;
            let row = if budget.strict() {
                let mut row = Vec::with_capacity(columns.len());
                for column in &columns {
                    row.push(clone_cell(&column[r], budget)?);
                }
                row
            } else {
                columns.iter().map(|c| c[r].clone()).collect()
            };
            self.rows.push(row);
        }
        Ok(())
    }
}

/// A record batch: its length, nodes, buffers and body.
struct Batch<'a> {
    length: usize,
    nodes: Vec<(i64, i64)>,
    buffers: Vec<(i64, i64)>,
    compressed: bool,
    body: &'a [u8],
}

impl<'a> Batch<'a> {
    fn new(
        table: &Table<'_>,
        body: &'a [u8],
        cols: usize,
        prior: usize,
        budget: &mut Budget<'_>,
    ) -> Result<Self, ArrowError> {
        let length =
            usize::try_from(table.i64(0, 0)?).map_err(|_| malformed("a negative batch length"))?;
        if budget.strict() {
            budget.batch(
                length,
                prior
                    .checked_add(length)
                    .ok_or_else(|| malformed("row count overflow"))?,
                cols,
            )?;
            let nodes = table.vector(1)?.map_or(0, |(_, n)| n);
            let buffers = table.vector(2)?.map_or(0, |(_, n)| n);
            if nodes != cols || buffers > 3 * cols {
                return Err(malformed("batch metadata does not fit the flat schema"));
            }
            budget.charge(nodes + buffers, 16)?;
        }
        let compressed = match table.table(3)? {
            Some(compression) if budget.strict() && compression.u8(1, 0)? != 0 => {
                return Err(malformed("an unknown compression method"));
            }
            Some(compression) => match compression.u8(0, 0)? {
                0 => true,
                _ => return Err(ArrowError::Unsupported("Zstandard compression".to_owned())),
            },
            None => false,
        };
        let nodes = table.pairs(1)?;
        let buffers = table.pairs(2)?;
        if budget.strict() {
            let mut end = 0;
            for &(offset, len) in &buffers {
                if offset < 0 || len < 0 || (len > 0 && offset < end) {
                    return Err(malformed("overlapping or negative buffers"));
                }
                end = end.max(
                    offset
                        .checked_add(len)
                        .filter(|n| *n <= body.len() as i64)
                        .ok_or_else(|| malformed("a buffer outside its body"))?,
                );
            }
        }
        Ok(Self {
            length,
            nodes,
            buffers,
            compressed,
            body,
        })
    }

    /// One column of values per field of `layout` (a value type and, when dictionary-encoded,
    /// the dictionary's id and index type).
    fn columns(
        &self,
        layout: &[(Kind, Option<(i64, Kind)>)],
        dictionaries: &BTreeMap<i64, Vec<DaxValue>>,
        budget: &mut Budget<'_>,
    ) -> Result<Vec<Vec<DaxValue>>, ArrowError> {
        if layout.len() != self.nodes.len() {
            return Err(malformed("a batch whose nodes do not match the schema"));
        }
        let mut buffer = 0;
        let mut columns = Vec::with_capacity(layout.len());
        for (&(kind, dictionary), &(length, null_count)) in layout.iter().zip(&self.nodes) {
            let length =
                usize::try_from(length).map_err(|_| malformed("a negative node length"))?;
            if length != self.length {
                return Err(malformed("a column whose length is not the batch's"));
            }
            let column = match dictionary {
                Some((id, index)) => {
                    let values = dictionaries
                        .get(&id)
                        .ok_or_else(|| malformed("an index into a dictionary not yet sent"))?;
                    let indices = self.values(index, length, null_count, &mut buffer, budget)?;
                    indices
                        .into_iter()
                        .map(|i| match i {
                            DaxValue::Blank => Ok(DaxValue::Blank),
                            DaxValue::Int64(i) => usize::try_from(i)
                                .ok()
                                .and_then(|i| values.get(i))
                                .ok_or_else(|| malformed("an index outside its dictionary"))
                                .and_then(|value| clone_cell(value, budget)),
                            _ => Err(malformed("a dictionary index that is not an integer")),
                        })
                        .collect::<Result<_, _>>()?
                }
                None => self.values(kind, length, null_count, &mut buffer, budget)?,
            };
            columns.push(column);
        }
        if budget.strict() && buffer != self.buffers.len() {
            return Err(malformed("extra buffers after the last column"));
        }
        Ok(columns)
    }

    /// The values of one column, reading its buffers from `*buffer` on.
    fn values(
        &self,
        kind: Kind,
        length: usize,
        null_count: i64,
        buffer: &mut usize,
        budget: &mut Budget<'_>,
    ) -> Result<Vec<DaxValue>, ArrowError> {
        if budget.strict() && !(0..=length as i64).contains(&null_count) {
            return Err(malformed("invalid null count"));
        }
        if kind == Kind::Null {
            if budget.strict() && null_count != length as i64 {
                return Err(malformed("invalid null count for the Null type"));
            }
            return Ok(vec![DaxValue::Blank; length]);
        }
        let validity = self.buffer(buffer, budget)?;
        if budget.strict()
            && (null_count != 0 || !validity.is_empty())
            && (validity.len() < length.div_ceil(8)
                || (0..length)
                    .filter(|i| validity[i / 8] >> (i % 8) & 1 == 0)
                    .count() as i64
                    != null_count)
        {
            return Err(malformed("invalid validity buffer"));
        }
        let valid = |i: usize| {
            null_count == 0
                || validity.is_empty()
                || validity.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 == 1)
        };
        let data = self.buffer(buffer, budget)?;
        let fixed = |width: usize, i: usize| -> Result<&[u8], ArrowError> {
            data.get(i * width..(i + 1) * width)
                .ok_or_else(|| malformed("a value outside its buffer"))
        };
        let mut out = Vec::with_capacity(length);
        let strings = match kind {
            Kind::Utf8 { large } => Some((large, self.buffer(buffer, budget)?)),
            _ => None,
        };
        if budget.strict() {
            let minimum = match kind {
                Kind::Null => 0,
                Kind::Bool => length.div_ceil(8),
                Kind::Int { bytes, .. } | Kind::Float { bytes } => length * bytes,
                Kind::Utf8 { large } => (length + 1) * if large { 8 } else { 4 },
                Kind::Decimal { .. } => length * 16,
                Kind::Date { millis: false } => length * 4,
                Kind::Date { millis: true } | Kind::Timestamp { .. } => length * 8,
            };
            if data.len() < minimum && !(length == 0 && data.is_empty()) {
                return Err(malformed("a value buffer shorter than its column"));
            }
        }
        for i in 0..length {
            if i % 64 == 0 {
                budget.tick()?;
            }
            if !valid(i) {
                out.push(DaxValue::Blank);
                continue;
            }
            out.push(match kind {
                Kind::Null => DaxValue::Blank,
                Kind::Int { bytes, signed } => DaxValue::Int64(integer(fixed(bytes, i)?, signed)?),
                Kind::Float { bytes: 4 } => {
                    let b = fixed(4, i)?;
                    DaxValue::Double(f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])))
                }
                Kind::Float { .. } => DaxValue::Double(f64::from_le_bytes(array(fixed(8, i)?)?)),
                Kind::Bool => {
                    DaxValue::Boolean(data.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 == 1))
                }
                Kind::Decimal { scale } => {
                    budget.charge(1, 128)?;
                    DaxValue::Decimal(decimal_text(
                        i128::from_le_bytes(array(fixed(16, i)?)?),
                        scale,
                    ))
                }
                Kind::Date { millis: false } => {
                    let days = i64::from(i32::from_le_bytes(array(fixed(4, i)?)?));
                    time_cell(days * MILLIS_PER_DAY, budget)?
                }
                Kind::Date { millis: true } => {
                    let millis = i64::from_le_bytes(array(fixed(8, i)?)?);
                    time_cell(millis, budget)?
                }
                Kind::Timestamp { per_second } => {
                    let value = i64::from_le_bytes(array(fixed(8, i)?)?);
                    let millis = if per_second >= 1_000 {
                        if budget.strict() && value % (per_second / 1_000) != 0 {
                            return Err(malformed("a timestamp finer than milliseconds"));
                        }
                        value / (per_second / 1_000)
                    } else if budget.strict() {
                        value
                            .checked_mul(1_000)
                            .ok_or_else(|| malformed("a timestamp outside range"))?
                    } else {
                        value * 1_000
                    };
                    time_cell(millis, budget)?
                }
                Kind::Utf8 { .. } => {
                    let Some((large, text)) = &strings else {
                        return Err(malformed("a string column without its data"));
                    };
                    let (start, end) = if *large {
                        (
                            i64::from_le_bytes(array(fixed(8, i)?)?),
                            i64::from_le_bytes(array(fixed(8, i + 1)?)?),
                        )
                    } else {
                        (
                            i64::from(i32::from_le_bytes(array(fixed(4, i)?)?)),
                            i64::from(i32::from_le_bytes(array(fixed(4, i + 1)?)?)),
                        )
                    };
                    let bytes = usize::try_from(start)
                        .ok()
                        .zip(usize::try_from(end).ok())
                        .and_then(|(s, e)| text.get(s..e))
                        .ok_or_else(|| malformed("a string outside its buffer"))?;
                    budget.charge(bytes.len(), 1)?;
                    DaxValue::String(
                        std::str::from_utf8(bytes)
                            .map_err(|_| malformed("a string that is not UTF-8"))?
                            .to_owned(),
                    )
                }
            });
        }
        Ok(out)
    }

    /// The next buffer's bytes, decompressed.
    fn buffer(
        &self,
        next: &mut usize,
        budget: &mut Budget<'_>,
    ) -> Result<std::borrow::Cow<'a, [u8]>, ArrowError> {
        let &(offset, length) = self
            .buffers
            .get(*next)
            .ok_or_else(|| malformed("fewer buffers than the schema needs"))?;
        *next += 1;
        let raw = usize::try_from(offset)
            .ok()
            .zip(usize::try_from(length).ok())
            .and_then(|(o, l)| self.body.get(o..o.checked_add(l)?))
            .ok_or_else(|| malformed("a buffer outside the body"))?;
        if !self.compressed || raw.is_empty() {
            return Ok(std::borrow::Cow::Borrowed(raw));
        }
        let (prefix, frame) = raw
            .split_at_checked(8)
            .ok_or_else(|| malformed("a compressed buffer without its length"))?;
        let uncompressed = i64::from_le_bytes(array(prefix)?);
        if uncompressed == -1 {
            return Ok(std::borrow::Cow::Borrowed(frame));
        }
        let uncompressed = usize::try_from(uncompressed)
            .map_err(|_| malformed("a negative uncompressed length"))?;
        budget.charge(uncompressed, 1)?;
        Ok(std::borrow::Cow::Owned(if budget.strict() {
            crate::lz4::decompress_bounded(frame, uncompressed, || budget.tick().is_err())?
        } else {
            decompress_frame(frame, uncompressed)?
        }))
    }
}

fn clone_cell(value: &DaxValue, budget: &mut Budget<'_>) -> Result<DaxValue, ArrowError> {
    if let DaxValue::String(s) | DaxValue::DateTime(s) | DaxValue::Decimal(s) = value {
        budget.charge(s.len(), 1)?;
    }
    Ok(value.clone())
}

fn time_cell(millis: i64, budget: &mut Budget<'_>) -> Result<DaxValue, ArrowError> {
    if budget.strict() && !(-62_167_219_200_000..253_402_300_800_000).contains(&millis) {
        return Err(malformed("a date-time outside calendar range"));
    }
    budget.charge(1, 64)?;
    Ok(DaxValue::DateTime(date_time_text(millis)))
}

fn array<const N: usize>(bytes: &[u8]) -> Result<[u8; N], ArrowError> {
    <[u8; N]>::try_from(bytes).map_err(|_| malformed("a value of the wrong width"))
}

fn integer(bytes: &[u8], signed: bool) -> Result<i64, ArrowError> {
    let mut wide = [0u8; 8];
    wide[..bytes.len()].copy_from_slice(bytes);
    let negative = signed && bytes.last().is_some_and(|b| b & 0x80 != 0);
    if negative {
        for b in &mut wide[bytes.len()..] {
            *b = 0xFF;
        }
        return Ok(i64::from_le_bytes(wide));
    }
    let value = u64::from_le_bytes(wide);
    i64::try_from(value)
        .map_err(|_| ArrowError::Unsupported("unsigned integers above the i64 range".to_owned()))
}

const MILLIS_PER_DAY: i64 = 86_400_000;

/// A decimal's text: the digits with the point `scale` places from the right, without
/// trailing zeros after the first fraction digit (`12.3456`, `5.0`), as the JSON endpoint
/// writes a currency value.
fn decimal_text(value: i128, scale: i32) -> String {
    let digits = value.unsigned_abs().to_string();
    let sign = if value < 0 { "-" } else { "" };
    let scale = usize::try_from(scale).unwrap_or(0);
    let padded = format!("{digits:0>width$}", width = scale + 1);
    let (whole, fraction) = padded.split_at(padded.len() - scale);
    let fraction = fraction.trim_end_matches('0');
    let fraction = if fraction.is_empty() { "0" } else { fraction };
    format!("{sign}{whole}.{fraction}")
}

/// A date-time's text, `YYYY-MM-DDTHH:MM:SS[.fff]`, as the JSON endpoint writes one.
fn date_time_text(millis: i64) -> String {
    let days = millis.div_euclid(MILLIS_PER_DAY);
    let rest = millis.rem_euclid(MILLIS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let (seconds, fraction) = (rest / 1_000, rest % 1_000);
    let time = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    );
    if fraction == 0 {
        time
    } else {
        format!("{time}.{fraction:03}")
    }
}

/// The proleptic Gregorian date of a day count from 1970-01-01 (H. Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_keep_their_digits() {
        assert_eq!(decimal_text(123_456, 4), "12.3456");
        assert_eq!(decimal_text(50_000, 4), "5.0");
        assert_eq!(decimal_text(-5, 4), "-0.0005");
        assert_eq!(decimal_text(0, 4), "0.0");
        assert_eq!(decimal_text(7, 0), "7.0");
    }

    #[test]
    fn date_times_are_written_as_the_json_endpoint_writes_them() {
        assert_eq!(date_time_text(0), "1970-01-01T00:00:00");
        assert_eq!(date_time_text(951_782_400_000), "2000-02-29T00:00:00");
        assert_eq!(date_time_text(-1), "1969-12-31T23:59:59.999");
        assert_eq!(date_time_text(1_700_000_000_123), "2023-11-14T22:13:20.123");
    }

    #[test]
    fn integers_of_every_width_and_sign() {
        assert_eq!(integer(&[0xFF], true).unwrap(), -1);
        assert_eq!(integer(&[0xFF], false).unwrap(), 255);
        assert_eq!(integer(&[0x00, 0x80], true).unwrap(), -32_768);
        assert!(integer(&[0xFF; 8], false).is_err());
    }

    #[test]
    fn a_body_that_is_not_arrow_is_an_error() {
        assert!(read_streams(b"{\"error\":1}").is_err());
        assert!(read_streams(&[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]).is_err());
        assert_eq!(read_streams(&[]).unwrap(), Vec::new());
    }
}
