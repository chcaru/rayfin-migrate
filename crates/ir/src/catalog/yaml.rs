//! The YAML of catalog files: a deterministic writer and a reader of the subset it writes.
//!
//! The writer emits block mappings and sequences with two-space indentation, keys in the order
//! the type declares its fields (map keys sorted), every string double-quoted as JSON (a subset of
//! YAML's double-quoted style), `{}` and `[]` for empty collections and LF line endings. The same
//! value always gives the same bytes.
//!
//! The reader accepts what the writer emits plus what a person editing such a file is likely to
//! write: plain and single-quoted scalars, comments, sequences at their key's indentation. It
//! rejects anything else (anchors, tags, block scalars, flow collections that are not empty) with
//! the line it stopped at, rather than guessing.

use std::fmt::Write as _;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A YAML text that is not in the subset the catalog uses, or does not match its type.
#[derive(Debug, thiserror::Error)]
pub enum YamlError {
    /// The text is not in the YAML subset.
    #[error("line {line}: {message}")]
    Syntax {
        /// The 1-based line.
        line: usize,
        /// What is wrong.
        message: String,
    },
    /// The value does not match the type, or cannot be written.
    #[error("{0}")]
    Shape(#[from] serde_json::Error),
}

/// Writes `value` as YAML, after `header` (each of its lines becomes a `#` comment).
///
/// # Errors
///
/// When `value` cannot be serialized (a map with keys that are not strings).
pub fn to_string<T: Serialize>(value: &T, header: &str) -> Result<String, YamlError> {
    let json = serde_json::to_string(value)?;
    let node = Ordered::parse(&json).map_err(|message| YamlError::Syntax { line: 0, message })?;
    let mut out = String::new();
    for line in header.lines() {
        if line.is_empty() {
            out.push_str("#\n");
        } else {
            let _ = writeln!(out, "# {line}");
        }
    }
    match &node {
        Ordered::Map(entries) if !entries.is_empty() => write_map(&mut out, entries, 0),
        Ordered::Seq(items) if !items.is_empty() => write_seq(&mut out, items, 0),
        other => {
            out.push_str(&scalar(other));
            out.push('\n');
        }
    }
    Ok(out)
}

/// Reads YAML text into a value of type `T`.
///
/// # Errors
///
/// When the text is outside the subset, or its value does not match `T`.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, YamlError> {
    Ok(serde_json::from_value(to_value(text)?)?)
}

/// Reads YAML text into a JSON value.
///
/// # Errors
///
/// When the text is outside the subset.
pub fn to_value(text: &str) -> Result<Value, YamlError> {
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let content = raw.trim_start_matches(' ');
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        if content.starts_with('\t') {
            return Err(syntax(number, "tabs are not allowed for indentation"));
        }
        if lines.is_empty() && content == "---" {
            continue;
        }
        lines.push(Line {
            number,
            indent: raw.len() - content.len(),
            text: content.trim_end().to_owned(),
        });
    }
    let Some(first) = lines.first() else {
        return Ok(Value::Null);
    };
    let indent = first.indent;
    let mut parser = Parser { lines, at: 0 };
    let value = parser.block(indent)?;
    if let Some(line) = parser.peek() {
        return Err(syntax(line.number, "unexpected indentation"));
    }
    Ok(value)
}

/// A JSON value with the order of its object keys kept.
enum Ordered {
    Scalar(String),
    Seq(Vec<Ordered>),
    Map(Vec<(String, Ordered)>),
}

impl Ordered {
    fn parse(json: &str) -> Result<Self, String> {
        let bytes = json.as_bytes();
        let mut at = 0;
        let node = Self::value(json, bytes, &mut at)?;
        skip_ws(bytes, &mut at);
        if at != bytes.len() {
            return Err("trailing characters in JSON".to_owned());
        }
        Ok(node)
    }

    fn value(json: &str, bytes: &[u8], at: &mut usize) -> Result<Self, String> {
        skip_ws(bytes, at);
        match bytes.get(*at) {
            Some(b'{') => {
                *at += 1;
                let mut entries = Vec::new();
                loop {
                    skip_ws(bytes, at);
                    if bytes.get(*at) == Some(&b'}') {
                        *at += 1;
                        return Ok(Self::Map(entries));
                    }
                    if !entries.is_empty() {
                        expect(bytes, at, b',')?;
                        skip_ws(bytes, at);
                    }
                    let key = string_token(json, bytes, at)?;
                    let key: String =
                        serde_json::from_str(key).map_err(|e| format!("bad JSON key: {e}"))?;
                    skip_ws(bytes, at);
                    expect(bytes, at, b':')?;
                    entries.push((key, Self::value(json, bytes, at)?));
                }
            }
            Some(b'[') => {
                *at += 1;
                let mut items = Vec::new();
                loop {
                    skip_ws(bytes, at);
                    if bytes.get(*at) == Some(&b']') {
                        *at += 1;
                        return Ok(Self::Seq(items));
                    }
                    if !items.is_empty() {
                        expect(bytes, at, b',')?;
                    }
                    items.push(Self::value(json, bytes, at)?);
                }
            }
            Some(b'"') => Ok(Self::Scalar(string_token(json, bytes, at)?.to_owned())),
            Some(_) => {
                let start = *at;
                while bytes
                    .get(*at)
                    .is_some_and(|b| !matches!(b, b',' | b']' | b'}') && !b.is_ascii_whitespace())
                {
                    *at += 1;
                }
                Ok(Self::Scalar(json[start..*at].to_owned()))
            }
            None => Err("unexpected end of JSON".to_owned()),
        }
    }
}

fn skip_ws(bytes: &[u8], at: &mut usize) {
    while bytes.get(*at).is_some_and(u8::is_ascii_whitespace) {
        *at += 1;
    }
}

fn expect(bytes: &[u8], at: &mut usize, byte: u8) -> Result<(), String> {
    if bytes.get(*at) == Some(&byte) {
        *at += 1;
        Ok(())
    } else {
        Err(format!("expected `{}` in JSON", char::from(byte)))
    }
}

/// The JSON string token at `at`, quotes and escapes included.
fn string_token<'a>(json: &'a str, bytes: &[u8], at: &mut usize) -> Result<&'a str, String> {
    let start = *at;
    expect(bytes, at, b'"')?;
    loop {
        match bytes.get(*at) {
            Some(b'\\') => *at += 2,
            Some(b'"') => {
                *at += 1;
                return json
                    .get(start..*at)
                    .ok_or_else(|| "bad JSON string".to_owned());
            }
            Some(_) => *at += 1,
            None => return Err("unterminated JSON string".to_owned()),
        }
    }
}

fn scalar(node: &Ordered) -> String {
    match node {
        Ordered::Scalar(text) => text.clone(),
        Ordered::Seq(_) => "[]".to_owned(),
        Ordered::Map(_) => "{}".to_owned(),
    }
}

/// A key as written: plain when it is an identifier YAML reads back as the same string.
fn key(text: &str) -> String {
    let plain = text
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !matches!(
            text.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n"
        );
    if plain {
        text.to_owned()
    } else {
        serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
    }
}

fn is_block(node: &Ordered) -> bool {
    match node {
        Ordered::Scalar(_) => false,
        Ordered::Seq(items) => !items.is_empty(),
        Ordered::Map(entries) => !entries.is_empty(),
    }
}

fn write_map(out: &mut String, entries: &[(String, Ordered)], indent: usize) {
    for (index, (name, value)) in entries.iter().enumerate() {
        // The first entry of a map inside a sequence item follows its `- `.
        if !(index == 0 && out.ends_with("- ")) {
            out.push_str(&" ".repeat(indent));
        }
        out.push_str(&key(name));
        out.push(':');
        if is_block(value) {
            out.push('\n');
            match value {
                Ordered::Map(entries) => write_map(out, entries, indent + 2),
                Ordered::Seq(items) => write_seq(out, items, indent + 2),
                Ordered::Scalar(_) => {}
            }
        } else {
            out.push(' ');
            out.push_str(&scalar(value));
            out.push('\n');
        }
    }
}

fn write_seq(out: &mut String, items: &[Ordered], indent: usize) {
    for item in items {
        out.push_str(&" ".repeat(indent));
        match item {
            Ordered::Map(entries) if !entries.is_empty() => {
                out.push_str("- ");
                write_map(out, entries, indent + 2);
            }
            Ordered::Seq(inner) if !inner.is_empty() => {
                out.push_str("-\n");
                write_seq(out, inner, indent + 2);
            }
            other => {
                out.push_str("- ");
                out.push_str(&scalar(other));
                out.push('\n');
            }
        }
    }
}

struct Line {
    number: usize,
    indent: usize,
    text: String,
}

struct Parser {
    lines: Vec<Line>,
    at: usize,
}

fn syntax(line: usize, message: &str) -> YamlError {
    YamlError::Syntax {
        line,
        message: message.to_owned(),
    }
}

impl Parser {
    fn peek(&self) -> Option<&Line> {
        self.lines.get(self.at)
    }

    fn block(&mut self, indent: usize) -> Result<Value, YamlError> {
        match self.peek() {
            Some(line) if is_item(&line.text) => self.seq(indent),
            Some(_) => self.map(indent),
            None => Ok(Value::Null),
        }
    }

    fn seq(&mut self, indent: usize) -> Result<Value, YamlError> {
        let mut items = Vec::new();
        while let Some(line) = self.peek() {
            // A key at the same indentation ends a sequence that sits at its key's indentation.
            if line.indent < indent || (!is_item(&line.text) && line.indent == indent) {
                break;
            }
            if line.indent > indent {
                return Err(syntax(line.number, "expected a sequence item `- `"));
            }
            let number = line.number;
            let rest = line.text[1..].trim_start().to_owned();
            if rest.is_empty() {
                self.at += 1;
                items.push(self.nested(indent)?);
            } else if split_key(&rest).is_some() {
                // `- key: value`: a mapping whose first entry is on this line.
                let inner = indent + line.text.len() - rest.len();
                self.lines[self.at] = Line {
                    number,
                    indent: inner,
                    text: rest,
                };
                items.push(self.map(inner)?);
            } else {
                self.at += 1;
                items.push(parse_scalar(&rest, number)?);
            }
        }
        Ok(Value::Array(items))
    }

    fn map(&mut self, indent: usize) -> Result<Value, YamlError> {
        let mut map = serde_json::Map::new();
        while let Some(line) = self.peek() {
            if line.indent < indent {
                break;
            }
            if line.indent > indent {
                return Err(syntax(line.number, "unexpected indentation"));
            }
            if is_item(&line.text) {
                break;
            }
            let number = line.number;
            let Some((name, rest)) = split_key(&line.text) else {
                return Err(syntax(number, "expected `key: value`"));
            };
            self.at += 1;
            let value = if rest.is_empty() {
                match self.peek() {
                    // A sequence may sit at its key's indentation.
                    Some(next) if next.indent == indent && is_item(&next.text) => {
                        self.seq(indent)?
                    }
                    _ => self.nested(indent)?,
                }
            } else {
                parse_scalar(&rest, number)?
            };
            if map.insert(name, value).is_some() {
                return Err(syntax(number, "duplicate key"));
            }
        }
        Ok(Value::Object(map))
    }

    /// The block under a line that ends in `:` or `-`: more indented, or null when there is none.
    fn nested(&mut self, indent: usize) -> Result<Value, YamlError> {
        match self.peek() {
            Some(next) if next.indent > indent => {
                let inner = next.indent;
                self.block(inner)
            }
            Some(_) | None => Ok(Value::Null),
        }
    }
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// Splits `key: rest` (the key plain, double-quoted or single-quoted).
fn split_key(text: &str) -> Option<(String, String)> {
    let (name, rest) = if text.starts_with('"') {
        let end = quoted_end(text, '"')?;
        let name: String = serde_json::from_str(&text[..=end]).ok()?;
        (name, &text[end + 1..])
    } else if text.starts_with('\'') {
        let end = quoted_end(text, '\'')?;
        (text[1..end].replace("''", "'"), &text[end + 1..])
    } else {
        let colon = text
            .find(": ")
            .or_else(|| text.strip_suffix(':').map(str::len))?;
        let name = text[..colon].trim_end();
        if name.is_empty() || name.starts_with(['{', '[', '&', '*', '!', '|', '>', '%', '@']) {
            return None;
        }
        (name.to_owned(), &text[colon..])
    };
    let rest = rest.strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some((name, strip_comment(rest.trim()).to_owned()))
}

/// The byte index of the closing quote of a quoted scalar at the start of `text`.
fn quoted_end(text: &str, quote: char) -> Option<usize> {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((index, c)) = chars.next() {
        if quote == '"' && c == '\\' {
            chars.next();
        } else if c == quote {
            if quote == '\'' && chars.peek().is_some_and(|(_, n)| *n == '\'') {
                chars.next();
                continue;
            }
            return Some(index);
        }
    }
    None
}

/// `text` without a trailing ` # comment`, outside quotes.
fn strip_comment(text: &str) -> &str {
    let quote = match text.chars().next() {
        Some(q @ ('"' | '\'')) => Some(q),
        _ => None,
    };
    let from = match quote {
        Some(quote) => match quoted_end(text, quote) {
            Some(end) => end + 1,
            None => return text,
        },
        None => 0,
    };
    match text[from..].find(" #") {
        Some(hash) => text[..from + hash].trim_end(),
        None => text,
    }
}

fn parse_scalar(text: &str, line: usize) -> Result<Value, YamlError> {
    let text = strip_comment(text);
    for quote in ['"', '\''] {
        if text.starts_with(quote) {
            let end = quoted_end(text, quote).ok_or_else(|| syntax(line, "unterminated string"))?;
            if end + 1 != text.len() {
                return Err(syntax(line, "characters after a quoted string"));
            }
            if quote == '\'' {
                return Ok(Value::String(text[1..end].replace("''", "'")));
            }
            return serde_json::from_str(text)
                .map_err(|e| syntax(line, &format!("bad double-quoted string: {e}")));
        }
    }
    match text {
        "{}" => return Ok(Value::Object(serde_json::Map::new())),
        "[]" => return Ok(Value::Array(Vec::new())),
        "null" | "Null" | "NULL" | "~" => return Ok(Value::Null),
        "true" | "True" | "TRUE" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(Value::Bool(false)),
        _ => {}
    }
    if text.starts_with(['{', '[', '&', '*', '!', '|', '>', '%', '@', '`']) {
        return Err(syntax(
            line,
            "flow collections, anchors, tags and block scalars are not supported",
        ));
    }
    if let Ok(number) = text.parse::<i64>() {
        return Ok(Value::from(number));
    }
    if let Ok(number) = text.parse::<u64>() {
        return Ok(Value::from(number));
    }
    if text.contains(['.', 'e', 'E'])
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
        && let Ok(number) = text.parse::<f64>()
        && let Some(number) = serde_json::Number::from_f64(number)
    {
        return Ok(Value::Number(number));
    }
    Ok(Value::String(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Sample {
        version: u32,
        name: String,
        empty: Vec<String>,
        nothing: BTreeMap<String, u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        absent: Option<String>,
        items: Vec<Item>,
        counts: BTreeMap<String, u32>,
        nested: Vec<Vec<u32>>,
        ratio: f64,
        flag: bool,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Item {
        id: String,
        text: String,
        tags: Vec<String>,
    }

    fn sample() -> Sample {
        Sample {
            version: 2,
            name: "a \"quoted\" name: with # and \u{e9}".to_owned(),
            empty: Vec::new(),
            nothing: BTreeMap::new(),
            absent: None,
            items: vec![
                Item {
                    id: "x".to_owned(),
                    text: "line\nbreak".to_owned(),
                    tags: vec!["true".to_owned(), "1".to_owned()],
                },
                Item {
                    id: "y".to_owned(),
                    text: String::new(),
                    tags: Vec::new(),
                },
            ],
            counts: BTreeMap::from([("b key".to_owned(), 2), ("a".to_owned(), 1)]),
            nested: vec![vec![1, 2], vec![]],
            ratio: 0.5,
            flag: true,
        }
    }

    #[test]
    fn writes_in_field_order_and_reads_back() {
        let text = to_string(&sample(), "Header line.\n\nSecond.").unwrap();
        let expected = [
            "# Header line.",
            "#",
            "# Second.",
            "version: 2",
            "name: \"a \\\"quoted\\\" name: with # and \u{e9}\"",
            "empty: []",
            "nothing: {}",
            "items:",
            "  - id: \"x\"",
            "    text: \"line\\nbreak\"",
            "    tags:",
            "      - \"true\"",
            "      - \"1\"",
            "  - id: \"y\"",
            "    text: \"\"",
            "    tags: []",
            "counts:",
            "  a: 1",
            "  \"b key\": 2",
            "nested:",
            "  -",
            "    - 1",
            "    - 2",
            "  - []",
            "ratio: 0.5",
            "flag: true",
            "",
        ];
        assert_eq!(text, expected.join("\n"));
        let back: Sample = from_str(&text).unwrap();
        assert_eq!(back, sample());
    }

    #[test]
    fn reads_what_a_person_might_write() {
        let text = "---\nversion: 2 # comment\nname: plain text\nempty:\nnothing: {}\nitems:\n- id: 'it''s'\n  text: \"t # not a comment\"\n  tags:\n  - a\ncounts:\n  'b': 3\nnested: []\nratio: 1.5e0\nflag: false\n";
        let value = to_value(text).unwrap();
        assert_eq!(value["name"], "plain text");
        assert_eq!(value["version"], 2);
        assert_eq!(value["empty"], Value::Null);
        assert_eq!(value["items"][0]["id"], "it's");
        assert_eq!(value["items"][0]["text"], "t # not a comment");
        assert_eq!(value["items"][0]["tags"][0], "a");
        assert_eq!(value["counts"]["b"], 3);
        assert_eq!(value["ratio"], 1.5);
        assert_eq!(value["flag"], false);
    }

    #[test]
    fn rejects_what_it_does_not_support_with_the_line() {
        let error = to_value("a: 1\nb: [1, 2]\n").unwrap_err().to_string();
        assert!(error.starts_with("line 2:"), "{error}");
        let error = to_value("a: 1\n   b: 2\n").unwrap_err().to_string();
        assert!(error.starts_with("line 2:"), "{error}");
        let error = to_value("a: 1\na: 2\n").unwrap_err().to_string();
        assert!(error.contains("duplicate"), "{error}");
        assert!(to_value("a: &x 1\n").is_err());
        assert!(to_value("a: |\n  text\n").is_err());
    }
}
