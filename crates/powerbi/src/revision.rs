//! Service-independent revision encoding for PBIR and TMDL definition parts.

#![allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "The revision path bounds its input and uses the bounded JSON parser before encoding"
)]

use std::collections::BTreeSet;

use sha2::{Digest, Sha256};

use crate::Limits;
use crate::budget::Budget;
use crate::json::{self, Json, Value};

mod definitions;
pub use definitions::{DefinitionEntry, DefinitionEvidence, DefinitionParts};

/// A definition cannot supply a revision under the supported recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A path is ambiguous, unsupported, or repeated.
    #[error("invalid definition path")]
    Path,
    /// A part is malformed or cannot be represented without changing its meaning.
    #[error("invalid definition bytes")]
    Content,
    /// The report does not bind to the checked model.
    #[error("definition binding")]
    Binding,
    /// An unexpected part was added.
    #[error("definition addition")]
    Addition,
    /// The normalized parts differ.
    #[error("definition changed")]
    Changed,
    /// Import storage cannot be established.
    #[error("definition partition mode")]
    Mode,
    /// The opened path set is not the proven comparison project scope.
    #[error("definition coverage")]
    Coverage,
}

/// The sorted, normalized parts used for exact comparison and hashing.
#[derive(PartialEq, Eq)]
pub struct Revision(Vec<(String, String)>);

impl Revision {
    /// Validates and normalizes a set of already-selected definition parts.
    ///
    /// The caller must verify and restore any rewritten reference and remove approved additions
    /// before calling; every supplied part, including `.platform`, contributes to the digest.
    /// Paths and recursive JSON object keys sort by UTF-16 code units. JSON is compact with
    /// ECMAScript number spelling and preserved array order. An input decimal must equal either
    /// the emitted spelling or, below 2^53 in magnitude, the binary64 value rounded to 17
    /// significant digits, ties to even. A whole number is never written as a different whole number.
    /// TMDL must be UTF-8 without a BOM; only CRLF is normalized to LF.
    ///
    /// # Errors
    /// The set is empty, exceeds the reader's limits, has invalid or ambiguous paths, or
    /// its bytes cannot be normalized.
    pub fn from_parts<'a>(
        parts: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<Self, Error> {
        let mut folded = BTreeSet::new();
        let mut normalized = Vec::new();
        let limits = Limits::default();
        let budget = Budget::new(limits);
        let mut total = 0_u64;
        for (path, bytes) in parts {
            total = total
                .saturating_add(path.len() as u64)
                .saturating_add(bytes.len() as u64);
            if normalized.len() as u64 >= limits.max_parts
                || total > limits.max_total_bytes
                || bytes.len() as u64 > limits.max_part_bytes
            {
                return Err(Error::Content);
            }
            if path.len() as u64 > limits.max_path_bytes
                || path.split('/').count() as u64 > limits.max_path_depth
                || !valid_path(path)
                || !folded.insert(path.to_lowercase().to_uppercase())
            {
                return Err(Error::Path);
            }
            let text = if path.ends_with(".tmdl") {
                let text = str::from_utf8(bytes)
                    .map_err(|_| Error::Content)?
                    .replace("\r\n", "\n");
                if text.starts_with('\u{feff}') || text.contains('\r') {
                    return Err(Error::Content);
                }
                text
            } else if path.ends_with(".json")
                || matches!(path, "definition.pbir" | "definition.pbism" | ".platform")
            {
                canonical_json(bytes, &budget, limits)?
            } else {
                return Err(Error::Path);
            };
            normalized.push((path.to_owned(), text));
        }
        if normalized.is_empty() {
            return Err(Error::Path);
        }
        normalized.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        Ok(Self(normalized))
    }

    /// Lower-case SHA-256 of compact JSON `[path, normalizedPartText]` pairs.
    ///
    /// # Errors
    /// The normalized strings cannot be serialized.
    pub fn digest(&self) -> Result<String, Error> {
        let framed = serde_json::to_vec(&self.0).map_err(|_| Error::Content)?;
        Ok(hex(&framed))
    }
}

fn valid_path(path: &str) -> bool {
    path.split('/').all(|segment| {
        let stem = segment
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        !segment.is_empty()
            && !segment.starts_with(' ')
            && !segment.ends_with([' ', '.'])
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|s| {
                    matches!(
                        s,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            })
            && segment
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
    })
}

fn canonical_json(bytes: &[u8], budget: &Budget, limits: Limits) -> Result<String, Error> {
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        return Err(Error::Content);
    }
    let tree = json::read(bytes, budget, limits, false).map_err(|_| Error::Content)?;
    canonical(&tree)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn canonical(tree: &Json) -> Result<String, Error> {
    Ok(match &tree.value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Text(value) => quote(value)?,
        Value::RedactedString => return Err(Error::Content),
        Value::Number(raw) => number(raw)?,
        Value::Array(values) => {
            let parts = values
                .iter()
                .map(canonical)
                .collect::<Result<Vec<_>, _>>()?;
            format!("[{}]", parts.join(","))
        }
        Value::Object(object) => {
            let mut keys: Vec<_> = object.iter().collect();
            keys.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            let parts = keys
                .into_iter()
                .map(|(key, value)| Ok(format!("{}:{}", quote(key)?, canonical(value)?)))
                .collect::<Result<Vec<_>, _>>()?;
            format!("{{{}}}", parts.join(","))
        }
    })
}

fn quote(text: &str) -> Result<String, Error> {
    serde_json::to_string(text).map_err(|_| Error::Content)
}

fn decimal(text: &str) -> Option<(bool, String, i64)> {
    let negative = text.starts_with('-');
    let unsigned = text.trim_start_matches('-');
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return Some((false, String::new(), 0));
    }
    let stripped = significant.trim_end_matches('0');
    let trailing = i64::try_from(significant.len() - stripped.len()).ok()?;
    let scale = exponent
        .parse::<i64>()
        .ok()?
        .checked_sub(i64::try_from(fraction.len()).ok()?)?;
    Some((negative, stripped.to_owned(), scale.checked_add(trailing)?))
}

fn number(raw: &str) -> Result<String, Error> {
    let n: f64 = raw.parse().map_err(|_| Error::Content)?;
    if !n.is_finite() {
        return Err(Error::Content);
    }
    let text = if n == 0.0 {
        "0".to_owned()
    } else {
        let shortest = format!("{n:e}");
        let (_, digits, _) = decimal(&shortest).ok_or(Error::Content)?;
        // The shortest print supplies the precision. Explicit precision rounds ties to even.
        let rounded = format!("{n:.p$e}", p = digits.len() - 1);
        let scientific = if rounded.parse::<f64>().ok() == Some(n) {
            rounded
        } else {
            shortest
        };
        let (negative, digits, scale) = decimal(&scientific).ok_or(Error::Content)?;
        let len = i64::try_from(digits.len()).map_err(|_| Error::Content)?;
        let point = len + scale;
        let sign = if negative { "-" } else { "" };
        match point {
            1..=21 if point >= len => {
                format!("{sign}{digits}{}", "0".repeat((point - len) as usize))
            }
            1..=21 => {
                let (a, b) = digits.split_at(point as usize);
                format!("{sign}{a}.{b}")
            }
            -5..=0 => format!("{sign}0.{}{digits}", "0".repeat((-point) as usize)),
            _ => {
                let (first, rest) = digits.split_at(1);
                let dot = if rest.is_empty() { "" } else { "." };
                format!("{sign}{first}{dot}{rest}e{:+}", point - 1)
            }
        }
    };
    // A saved layout may use the same binary64 rounded to 17 significant digits, ties to even.
    let input = decimal(raw).ok_or(Error::Content)?;
    if Some(&input) != decimal(&text).as_ref()
        && (n.abs() >= 9_007_199_254_740_992.0
            || Some(&input) != decimal(&format!("{n:.16e}")).as_ref())
    {
        return Err(Error::Content);
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
