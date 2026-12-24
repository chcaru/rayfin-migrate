//! Small Arrow IPC stream writer for invented test data. No service access or external writer.

pub const EOS: [u8; 8] = [255, 255, 255, 255, 0, 0, 0, 0];

#[derive(Clone, Copy)]
pub enum Kind {
    Null,
    Int,
    #[allow(dead_code, reason = "Used by CLI bracket tests")]
    Int8,
    Bool,
    Float,
    Text,
    Decimal,
    ScaledDecimal {
        precision: i32,
        scale: i32,
    },
    Date32,
    DateUnit(i16),
    Date64,
    Seconds,
    Micros,
}

#[derive(Default)]
struct Flat(Vec<u8>);

impl Flat {
    fn write(&mut self, at: usize, bytes: impl AsRef<[u8]>) {
        let bytes = bytes.as_ref();
        self.0[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn align(&mut self, width: usize, after: usize) {
        self.0
            .resize((self.0.len() + after).next_multiple_of(width) - after, 0);
    }

    fn table(&mut self, width: u16, offsets: &[u16]) -> usize {
        self.align(2, 0);
        let vt = self.0.len();
        for n in [4 + 2 * offsets.len() as u16, width].iter().chain(offsets) {
            self.0.extend(n.to_le_bytes());
        }
        self.align(8, 0);
        let t = self.0.len();
        self.0.resize(t + usize::from(width), 0);
        self.write(t, ((t - vt) as i32).to_le_bytes());
        t
    }

    fn link(&mut self, from: usize, to: usize) {
        self.write(from, ((to - from) as u32).to_le_bytes());
    }

    fn vector(&mut self, n: usize, width: usize) -> usize {
        self.align(if width == 16 { 8 } else { 4 }, 4);
        let v = self.0.len();
        self.0.extend((n as u32).to_le_bytes());
        self.0.resize(v + 4 + n * width, 0);
        v
    }

    fn message(tag: u8, body_len: usize) -> (Self, usize) {
        let mut f = Self(vec![0; 4]);
        let m = f.table(24, &[4, 6, 8, 16]);
        f.link(0, m);
        f.write(m + 4, 4i16.to_le_bytes()); // MetadataVersion::V5
        f.write(m + 6, [tag]);
        f.write(m + 16, (body_len as i64).to_le_bytes());
        (f, m + 8)
    }

    fn finish(mut self, body: &[u8]) -> Vec<u8> {
        self.align(8, 0);
        let mut out = vec![255; 4];
        out.extend((self.0.len() as u32).to_le_bytes());
        out.extend(self.0);
        out.extend(body);
        out
    }

    fn int(&mut self, width: i32) -> usize {
        let t = self.table(12, &[4, 8]);
        self.write(t + 4, width.to_le_bytes());
        self.write(t + 8, [1]);
        t
    }
}

pub fn schema(fields: &[(&str, Kind, bool)]) -> Vec<u8> {
    schema_endian(fields, None)
}

pub fn schema_endian(fields: &[(&str, Kind, bool)], endian: Option<i16>) -> Vec<u8> {
    let fields = fields
        .iter()
        .map(|&(name, kind, dict)| (name, kind, dict.then_some((0, 32))))
        .collect::<Vec<_>>();
    schema_with_children(&fields, None, endian)
}

pub fn broken_nested(vtable: bool) -> Vec<u8> {
    schema_with_children(&[("x", Kind::Int, None)], Some(vtable), None)
}

type Field<'a> = (&'a str, Kind, Option<(i64, i32)>);

pub fn dictionary_schema(fields: &[Field<'_>]) -> Vec<u8> {
    schema_with_children(fields, None, None)
}

fn schema_with_children(
    fields: &[Field<'_>],
    broken: Option<bool>,
    endian: Option<i16>,
) -> Vec<u8> {
    use Kind::*;
    let (mut f, root) = Flat::message(1, 0);
    let t = f.table(
        if endian.is_some() { 12 } else { 8 },
        &[endian.map_or(0, |_| 8), 4],
    );
    if let Some(endian) = endian {
        f.write(t + 8, endian.to_le_bytes());
    }
    f.link(root, t);
    let fields_vec = f.vector(fields.len(), 4);
    f.link(t + 4, fields_vec);
    for (i, &(name, kind, dictionary)) in fields.iter().enumerate() {
        let field = f.table(
            24,
            &[
                4,
                8,
                9,
                12,
                if dictionary.is_some() { 16 } else { 0 },
                if broken.is_some() { 20 } else { 0 },
            ],
        );
        f.link(fields_vec + 4 + 4 * i, field);
        let text = f.vector(name.len(), 1);
        f.write(text + 4, name);
        f.0.push(0);
        f.link(field + 4, text);
        let (tag, ty) = match kind {
            Null => (1, f.table(4, &[])),
            Int => (2, f.int(64)),
            Int8 => (2, f.int(8)),
            Bool => (6, f.table(4, &[])),
            Float => {
                let t = f.table(8, &[4]);
                f.write(t + 4, 2i16.to_le_bytes());
                (3, t)
            }
            Text => (5, f.table(4, &[])),
            Decimal | ScaledDecimal { .. } => {
                let (precision, scale) = match kind {
                    ScaledDecimal { precision, scale } => (precision, scale),
                    _ => (38, 4),
                };
                let t = f.table(16, &[4, 8, 12]);
                for (i, n) in [precision, scale, 128].into_iter().enumerate() {
                    f.write(t + 4 + 4 * i, n.to_le_bytes());
                }
                (7, t)
            }
            Date32 | Date64 | Seconds | Micros | DateUnit(_) => {
                let t = f.table(8, &[4]);
                let unit = match kind {
                    Date64 => 1,
                    Micros => 2,
                    DateUnit(unit) => unit,
                    _ => 0,
                };
                f.write(t + 4, unit.to_le_bytes());
                (
                    if matches!(kind, Seconds | Micros) {
                        10
                    } else {
                        8
                    },
                    t,
                )
            }
        };
        f.write(field + 8, [1, tag]);
        f.link(field + 12, ty);
        if let Some((id, width)) = dictionary {
            let dict = f.table(16, &[8, 4]);
            f.write(dict + 8, id.to_le_bytes());
            let index = f.int(width);
            f.link(field + 16, dict);
            f.link(dict + 4, index);
        }
        if let Some(vtable) = broken {
            let v = f.vector(1, 4);
            f.link(field + 20, v);
            if vtable {
                f.write(v + 4, 4u32.to_le_bytes());
                f.0.extend(i32::MAX.to_le_bytes());
            } else {
                f.write(v + 4, u32::MAX.to_le_bytes());
            }
        }
    }
    f.finish(&[])
}

#[derive(Clone)]
pub enum Buffer {
    Raw(Vec<u8>),
    Repeated(u8, usize),
    Frame(Vec<u8>),
}

fn lz4_repeat(byte: u8, len: usize) -> Vec<u8> {
    let mut out = (len as i64).to_le_bytes().to_vec();
    out.extend([4, 34, 77, 24, 0x60, 0x40, 0x82]); // Independent 64 KiB blocks.
    let mut left = len;
    while left != 0 {
        let size = left.min(64 * 1024);
        if size < 25 {
            out.extend((size as u32 | 0x8000_0000).to_le_bytes());
            out.extend(std::iter::repeat_n(byte, size));
        } else {
            let extra = size - 1 - 5 - 4 - 15;
            let block_len = 11 + extra / 255;
            out.extend((block_len as u32).to_le_bytes());
            out.extend([0x1f, byte, 1, 0]);
            out.extend(std::iter::repeat_n(255, extra / 255));
            out.extend([(extra % 255) as u8, 0x50]);
            out.extend([byte; 5]);
        }
        left -= size;
    }
    out.extend([0; 4]);
    out
}

pub type Column = (i64, Vec<Buffer>);

pub fn raw(parts: impl IntoIterator<Item = Vec<u8>>) -> Column {
    (0, parts.into_iter().map(Buffer::Raw).collect())
}

#[derive(Clone, Copy)]
pub enum Batch {
    Record,
    Dictionary,
    DictionaryId { id: i64, delta: bool },
    BadDelta,
}

pub fn batch(n: usize, cols: &[Column], kind: Batch) -> Vec<u8> {
    batch_layout(n, cols, kind, None, None, None)
}

pub fn batch_layout(
    n: usize,
    cols: &[Column],
    kind: Batch,
    node_length: Option<usize>,
    method: Option<u8>,
    overlapping_value: Option<usize>,
) -> Vec<u8> {
    let compressed = cols
        .iter()
        .flat_map(|(_, parts)| parts)
        .any(|p| !matches!(p, Buffer::Raw(_)));
    let mut body = Vec::new();
    let mut buffers = Vec::new();
    for part in cols.iter().flat_map(|(_, parts)| parts) {
        let offset = body.len();
        match part {
            Buffer::Raw(bytes) => {
                if compressed && !bytes.is_empty() {
                    body.extend((-1i64).to_le_bytes());
                }
                body.extend(bytes);
            }
            Buffer::Repeated(byte, size) => body.extend(lz4_repeat(*byte, *size)),
            Buffer::Frame(frame) => body.extend(frame),
        }
        buffers.push((offset, body.len() - offset));
        body.resize(body.len().next_multiple_of(8), 0);
    }
    let (mut f, header) = Flat::message(
        if matches!(kind, Batch::Record) { 3 } else { 2 },
        body.len(),
    );
    let record = if matches!(kind, Batch::Record) {
        header
    } else {
        let (id, flag) = match kind {
            Batch::DictionaryId { id, delta } => (id, if delta { 16 } else { 0 }),
            Batch::BadDelta => (0, u16::MAX),
            _ => (0, 0),
        };
        let dictionary = f.table(24, &[8, 4, flag]);
        f.write(dictionary + 8, id.to_le_bytes());
        if flag == 16 {
            f.write(dictionary + 16, [1]);
        }
        f.link(header, dictionary);
        dictionary + 4
    };
    let t = f.table(32, &[8, 16, 20, if compressed { 24 } else { 0 }]);
    f.link(record, t);
    f.write(t + 8, (n as i64).to_le_bytes());
    let nodes = f.vector(cols.len(), 16);
    f.link(t + 16, nodes);
    for (i, (nulls, _)) in cols.iter().enumerate() {
        f.write(
            nodes + 4 + i * 16,
            (node_length.unwrap_or(n) as i64).to_le_bytes(),
        );
        f.write(nodes + 12 + i * 16, nulls.to_le_bytes());
    }
    let bufs = f.vector(buffers.len(), 16);
    f.link(t + 20, bufs);
    for (i, (offset, length)) in buffers.into_iter().enumerate() {
        let offset = if overlapping_value == Some(i) {
            0
        } else {
            offset
        };
        f.write(bufs + 4 + i * 16, (offset as i64).to_le_bytes());
        f.write(bufs + 12 + i * 16, (length as i64).to_le_bytes());
    }
    if compressed {
        let compression = if let Some(method) = method {
            let t = f.table(8, &[0, 4]);
            f.write(t + 4, [method]);
            t
        } else {
            f.table(4, &[]) // LZ4_FRAME, BUFFER
        };
        f.link(t + 24, compression);
    }
    f.finish(&body)
}

pub fn lz4_stored(bytes: &[u8]) -> Buffer {
    Buffer::Frame(
        [
            &(bytes.len() as i64).to_le_bytes()[..],
            &[4, 34, 77, 24, 0x60, 0x40, 0x82],
            &((bytes.len() as u32) | 0x8000_0000).to_le_bytes(),
            bytes,
            &[0; 4],
        ]
        .concat(),
    )
}

pub fn typed() -> Vec<u8> {
    use Kind::*;
    let mut out = schema(&[
        ("[group0]", Int, false),
        ("[value0]", Decimal, false),
        ("Text", Text, false),
        ("Day", Date32, false),
        ("Wall clock", Date64, false),
        ("Real", Float, false),
    ]);
    out.extend(batch(
        2,
        &[
            raw([vec![], [0i64, 1].map(i64::to_le_bytes).concat()]),
            (
                1,
                vec![
                    Buffer::Raw(vec![1]),
                    Buffer::Raw(
                        [90071992547409930001i128, 0]
                            .map(i128::to_le_bytes)
                            .concat(),
                    ),
                ],
            ),
            raw([
                vec![],
                [0i32, 0, 4].map(i32::to_le_bytes).concat(),
                b"atom".to_vec(),
            ]),
            raw([vec![], [0i32, 11016].map(i32::to_le_bytes).concat()]),
            // Invented -1 ms tests the service convention of wall-clock time in Date64,
            // rather than a whole-day value.
            raw([vec![], [-1i64, 0].map(i64::to_le_bytes).concat()]),
            raw([vec![], [1.25f64, 2.0].map(f64::to_le_bytes).concat()]),
        ],
        Batch::Record,
    ));
    out.extend(EOS);
    out
}
