use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, de};

use super::{BundleFile, ComplexField, Error, Payload, Sha256Digest, Table, v1};

pub(super) const FILE_BYTES: usize = 512 * 1024;
pub(super) const TABLE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const TABLE_ENTRIES: usize = 10_000;

#[derive(Default)]
pub(super) struct Totals {
    bytes: usize,
    entries: usize,
}

impl Totals {
    fn add(&mut self, bytes: usize) -> bool {
        self.bytes += bytes;
        self.entries += 1;
        bytes <= FILE_BYTES && self.bytes <= TABLE_BYTES && self.entries <= TABLE_ENTRIES
    }
}

pub(super) type Parents = Vec<Parent>;

#[derive(Debug)]
pub(super) struct Parent {
    pub(super) key: Vec<String>,
    pub(super) files: Vec<File>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct File {
    pub(super) metadata: Metadata,
    pub(super) bytes: Vec<u8>,
    pub(super) row_sha256: Sha256Digest,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Metadata {
    pub(super) name: Option<String>,
    pub(super) kind: Option<String>,
    pub(super) flags: Option<String>,
    pub(super) timestamp: Option<String>,
    pub(super) url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParent {
    #[serde(deserialize_with = "read_key")]
    key: Vec<String>,
    files: Vec<RawFile>,
}

fn read_key<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    struct Key;
    impl<'de> de::Visitor<'de> for Key {
        type Value = Vec<String>;

        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                out,
                "an attachment key with at most {} parts",
                v1::MAX_COLUMNS
            )
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut key = Vec::new();
            while let Some(part) = seq.next_element()? {
                if key.len() == v1::MAX_COLUMNS {
                    return Err(de::Error::invalid_length(key.len() + 1, &self));
                }
                key.push(part);
            }
            Ok(key)
        }
    }
    deserializer.deserialize_seq(Key)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawFile {
    bytes: String,
    byte_length: usize,
    sha256: Sha256Digest,
    row_sha256: Sha256Digest,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    name: Option<String>,
    #[serde(rename = "type", deserialize_with = "Deserialize::deserialize")]
    kind: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    flags: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    timestamp: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    url: Option<String>,
}

fn decode(raw: RawParent, arity: usize, totals: &mut Totals) -> Option<Parent> {
    if raw.key.is_empty()
        || raw.key.len() != arity
        || raw.key.iter().any(|key| key.len() > v1::MAX_CELL_BYTES)
    {
        return None;
    }
    let files = raw
        .files
        .into_iter()
        .map(|file| {
            if file.bytes.len() > FILE_BYTES.div_ceil(3) * 4 {
                return None;
            }
            let bytes = STANDARD.decode(file.bytes.as_bytes()).ok()?;
            if bytes.len() != file.byte_length
                || Sha256Digest::of(&bytes) != file.sha256
                || !totals.add(bytes.len())
                || [
                    &file.name,
                    &file.kind,
                    &file.flags,
                    &file.timestamp,
                    &file.url,
                ]
                .into_iter()
                .flatten()
                .any(|value| value.len() > v1::MAX_CELL_BYTES)
            {
                return None;
            }
            Some(File {
                metadata: Metadata {
                    name: file.name,
                    kind: file.kind,
                    flags: file.flags,
                    timestamp: file.timestamp,
                    url: file.url,
                },
                bytes,
                row_sha256: file.row_sha256,
            })
        })
        .collect::<Option<_>>()?;
    Some(Parent {
        key: raw.key,
        files,
    })
}

pub(super) fn read(
    dir: &Path,
    table: &Table,
    ordinal: usize,
    complex: &ComplexField,
    payload: &mut Payload<'_>,
    totals: &mut Totals,
    retain: bool,
) -> Result<Parents, Error> {
    let file = BundleFile::Attachments(table.id, ordinal + 1);
    let counts_error = |count| Error::AttachmentCount { file, count };
    let (Some(rows), Some(parents), Some(count), Some(part)) = (
        &table.rows,
        complex.parent_rows,
        complex.entries,
        &complex.attachment,
    ) else {
        return Err(counts_error("manifest"));
    };
    if count > TABLE_ENTRIES as u64 || parents > rows.count {
        return Err(counts_error("manifest"));
    }
    let arity = table
        .indexes
        .iter()
        .find(|i| i.primary)
        .map_or(0, |i| i.fields.len());
    let mut lines = payload.lines(
        dir,
        &format!("oracle/{}", part.file),
        file,
        v1::MAX_ROW_BYTES,
    )?;
    let start = totals.entries;
    let mut output = Vec::new();
    let mut populated = 0;
    let result = (|| {
        for i in 1..=rows.count {
            let invalid = || Error::InvalidRow { file, line: i };
            let line = lines.line(i)?.ok_or(Error::RowCount { file, line: i })?;
            payload.shared.charge(
                (3 * line.len() + size_of::<Parent>() + 2 * arity * size_of::<String>()) as u64,
            )?;
            let raw = serde_json::from_slice(line).map_err(|_| invalid())?;
            let parent = decode(raw, arity, totals).ok_or_else(invalid)?;
            populated += u64::from(!parent.files.is_empty());
            if retain {
                output.push(parent);
            }
        }
        super::require_end(lines.has_remaining(), file, rows.count)?;
        if populated != parents {
            return Err(counts_error("populated parents"));
        }
        if (totals.entries - start) as u64 != count {
            return Err(counts_error("file entries"));
        }
        Ok(())
    })();
    if matches!(result, Err(Error::Budget(_))) {
        return result.map(|()| output);
    }
    lines.verify(part.sha256)?;
    result.map(|()| output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_key_and_metadata_bounds() {
        let valid = |key: Vec<String>, name: String| {
            let raw = serde_json::json!({"key": key, "files":[{
                "bytes": "", "byteLength": 0, "sha256": Sha256Digest::of(b""),
                "rowSha256": Sha256Digest::of(b""), "name": name, "type": null,
                "flags": null, "timestamp": null, "url": null
            }]});
            serde_json::from_value::<RawParent>(raw)
                .ok()
                .and_then(|raw| decode(raw, key.len(), &mut Totals::default()))
                .is_some()
        };
        for over in 0..=1 {
            let size = v1::MAX_CELL_BYTES + over;
            assert_eq!(
                valid(vec!["k".repeat(size)], "invented".into()),
                over == 0,
                "key bytes"
            );
            assert_eq!(
                valid(vec!["key".into()], "m".repeat(size)),
                over == 0,
                "metadata bytes"
            );
            assert_eq!(
                valid(
                    vec![String::new(); v1::MAX_COLUMNS + over],
                    "invented".into()
                ),
                over == 0,
                "key columns"
            );
        }
    }

    #[test]
    fn attachment_part_budget_exhaustion_is_a_bundle_error() {
        let fixture = rfm_testkit::access::bundle("attachments");
        let oracle = super::super::open(fixture.dir()).unwrap().oracle;
        let table = &oracle.tables[0];
        let complex = table.fields[2].complex.as_ref().unwrap();
        let mut payload = Payload {
            shared: &super::super::ReadBudget::new(0, 0),
            bytes: u64::MAX,
        };
        assert!(matches!(
            read(
                fixture.dir(),
                table,
                2,
                complex,
                &mut payload,
                &mut Totals::default(),
                false
            ),
            Err(Error::Budget(_))
        ));
    }

    #[test]
    fn attachment_limits_match_the_exporter() {
        let writer = include_str!("../../export/export.ps1");
        for (constant, limit) in [
            ("MaxAttachmentBytes", FILE_BYTES),
            ("MaxTableAttachmentBytes", TABLE_BYTES),
            ("MaxTableAttachmentEntries", TABLE_ENTRIES),
        ] {
            let declaration = format!("$script:{constant} = {limit}");
            assert!(writer.lines().any(|line| line == declaration), "{constant}");
        }
    }

    #[test]
    fn file_table_and_entry_bounds_include_the_limit() {
        let mut totals = Totals::default();
        assert!(totals.add(FILE_BYTES));
        assert!(!Totals::default().add(FILE_BYTES + 1));
        for _ in 1..TABLE_BYTES / FILE_BYTES {
            assert!(totals.add(FILE_BYTES));
        }
        assert!(!totals.add(1));
        let mut totals = Totals::default();
        for _ in 0..TABLE_ENTRIES {
            assert!(totals.add(0));
        }
        assert!(!totals.add(0));
    }
}
