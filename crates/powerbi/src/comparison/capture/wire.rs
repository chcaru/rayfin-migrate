use std::{cell::Cell, collections::BTreeMap, fs::File, io::Read, path::Path};

use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{CaptureIssue, Error, MAX_BYTES, MAX_COLUMNS, MAX_ROWS, MAX_TEXT};

pub(in crate::comparison) fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(in crate::comparison) fn hash(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

pub(in crate::comparison) fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_BYTES {
        return Err(CaptureIssue::Limit.into());
    }
    Ok(data)
}

pub(in crate::comparison) fn decode<T: serde::de::DeserializeOwned>(
    input: &[u8],
) -> Result<T, Error> {
    if input.len() > MAX_BYTES {
        return Err(CaptureIssue::Limit.into());
    }
    let mut de = serde_json::Deserializer::from_slice(input);
    let remaining = Cell::new(1_500_000);
    let exceeded = Cell::new(false);
    let value = Strict {
        remaining: &remaining,
        exceeded: &exceeded,
    }
    .deserialize(&mut de)
    .map_err(|err| {
        if exceeded.get() {
            CaptureIssue::Limit.into()
        } else {
            json_position(&err)
        }
    })?;
    de.end().map_err(|err| json_position(&err))?;
    if value.get("version").and_then(Value::as_u64) != Some(1)
        || value.get("source").and_then(Value::as_str) != Some("powerBi")
        || value.get("completed").and_then(Value::as_bool) != Some(true)
    {
        return Err(CaptureIssue::Envelope.into());
    }
    let pages = array(&value, "pages", 128)?;
    let mut remaining = MAX_ROWS;
    for (p, page) in pages.iter().enumerate() {
        for (v, visual) in array(page, "visuals", 512)
            .map_err(|err| err.at(p, None))?
            .iter()
            .enumerate()
        {
            let located = |err: Error| err.at(p, Some(v));
            let rows = array(visual, "rows", remaining).map_err(located)?;
            remaining -= rows.len();
            array(visual, "columns", MAX_COLUMNS).map_err(located)?;
            array(visual, "grainKeys", MAX_COLUMNS).map_err(located)?;
            for row in rows {
                array(row, "cells", MAX_COLUMNS).map_err(located)?;
            }
        }
    }
    serde_json::from_value(value).map_err(|_| Error::Json)
}

fn json_position(err: &serde_json::Error) -> Error {
    Error::JsonAt {
        line: err.line(),
        column: err.column(),
    }
}

fn array<'a>(value: &'a Value, key: &str, max: usize) -> Result<&'a [Value], Error> {
    let items = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or(Error::Json)?;
    if items.len() > max {
        return Err(CaptureIssue::Limit.into());
    }
    Ok(items)
}

#[derive(Clone, Copy)]
struct Strict<'a> {
    remaining: &'a Cell<usize>,
    exceeded: &'a Cell<bool>,
}

impl Strict<'_> {
    fn exceed<E: serde::de::Error>(self) -> E {
        self.exceeded.set(true);
        E::custom("capture size limit")
    }
}

impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        let Some(left) = self.remaining.get().checked_sub(1) else {
            return Err(self.exceed());
        };
        self.remaining.set(left);
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON without duplicate keys")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Value, E> {
        if v.len() > MAX_TEXT {
            return Err(self.exceed());
        }
        Ok(v.into())
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(value) = a.next_element_seed(self)? {
            if out.len() == MAX_ROWS {
                return Err(self.exceed());
            }
            out.push(value);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
        let mut out = serde_json::Map::new();
        while let Some(key) = a.next_key::<String>()? {
            if out.len() == MAX_ROWS || key.len() > MAX_TEXT {
                return Err(self.exceed());
            }
            let value = a.next_value_seed(self)?;
            if out.insert(key, value).is_some() {
                return Err(A::Error::custom("duplicate key"));
            }
        }
        Ok(Value::Object(out))
    }
}

pub(in crate::comparison) fn canonical(v: &Value) -> String {
    match v {
        Value::Array(values) => format!(
            "[{}]",
            values.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::Object(object) => {
            let sorted: BTreeMap<_, _> = object
                .iter()
                .map(|(k, v)| (k.encode_utf16().collect::<Vec<_>>(), (k, v)))
                .collect();
            let joined = sorted
                .values()
                .map(|(k, v)| format!("{}:{}", Value::String((*k).clone()), canonical(v)))
                .collect::<Vec<_>>()
                .join(",");
            format!("{{{joined}}}")
        }
        Value::Number(number) => canonical_number(number.as_f64().unwrap_or_default()),
        _ => v.to_string(),
    }
}

fn canonical_number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_owned();
    }

    if (1e-6..1e21).contains(&n.abs()) {
        return n.to_string();
    }
    let repr = format!("{n:e}");
    match repr.split_once('e') {
        Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
        _ => repr,
    }
}

#[cfg(test)]
#[test]
fn canonical_orders_property_names_in_utf16_and_prints_fractional_numbers() {
    let value = serde_json::json!({"\u{e000}": 1.25, "\u{10000}": 1e-7, "z": 1e21});
    assert_eq!(
        canonical(&value),
        "{\"z\":1e+21,\"\u{10000}\":1e-7,\"\u{e000}\":1.25}"
    );
}
