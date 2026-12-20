//! A bounded JSON syntax reader. Only scalar decoding is delegated to serde.

use serde_json::Number;

use crate::budget::{At, Budget, Index, List, Text};
use crate::error::Reason;
use crate::limits::JSON_DEPTH;
use crate::{Bound, Limit, Limits};

#[derive(Debug)]
pub(crate) struct Json {
    pub(crate) at: At,
    pub(crate) value: Value,
}

#[derive(Debug)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(Text),
    Text(Text),
    RedactedString,
    Array(List<Json>),
    Object(Index<Json>),
}

impl Json {
    pub(crate) fn len_is_one(&self) -> Result<&Self, Failure> {
        match &self.value {
            Value::Array(values) if values.len() == 1 => values.first().ok_or(self.invalid()),
            _ => Err(self.invalid()),
        }
    }

    pub(crate) fn get(&self, budget: &Budget, key: &str) -> Result<Option<&Self>, Failure> {
        let Value::Object(members) = &self.value else {
            return Err(self.invalid());
        };
        members
            .get(budget, key)
            .map_err(|limit| self.fail(limit.into()))
    }

    pub(crate) fn required(&self, budget: &Budget, key: &str) -> Result<&Self, Failure> {
        self.get(budget, key)?.ok_or(self.invalid())
    }

    pub(crate) fn text(&self) -> Result<&Text, Failure> {
        match &self.value {
            Value::Text(text) => Ok(text),
            _ => Err(self.invalid()),
        }
    }

    pub(crate) fn bool(&self) -> Result<bool, Failure> {
        match self.value {
            Value::Bool(value) => Ok(value),
            _ => Err(self.invalid()),
        }
    }

    pub(crate) fn number(&self, budget: &Budget) -> Result<Number, Failure> {
        match &self.value {
            Value::Number(token) => budget
                .json_number(token)
                .map_err(|limit| self.fail(limit.into()))?
                .ok_or_else(|| self.invalid()),
            _ => Err(self.invalid()),
        }
    }

    pub(crate) fn items(&self) -> Result<&List<Self>, Failure> {
        match &self.value {
            Value::Array(values) => Ok(values),
            _ => Err(self.invalid()),
        }
    }

    pub(crate) fn members(&self) -> Result<&Index<Self>, Failure> {
        match &self.value {
            Value::Object(members) => Ok(members),
            _ => Err(self.invalid()),
        }
    }

    pub(crate) fn present(&self) -> bool {
        !matches!(self.value, Value::Null)
    }

    pub(crate) fn invalid(&self) -> Failure {
        self.fail(Reason::Invalid)
    }

    pub(crate) fn fail(&self, reason: Reason) -> Failure {
        Failure {
            reason,
            at: self.at,
            path: "",
        }
    }
}

pub(crate) struct Failure {
    pub(crate) reason: Reason,
    pub(crate) at: At,
    pub(crate) path: &'static str,
}

impl Failure {
    pub(crate) fn at_path(self, path: &'static str) -> Self {
        Self { path, ..self }
    }
}

pub(crate) fn read(
    bytes: &[u8],
    budget: &Budget,
    limits: Limits,
    report_reference: bool,
) -> Result<Json, Failure> {
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    let offset = if bytes.starts_with(BOM) { BOM.len() } else { 0 };
    let at = At {
        start: offset,
        end: offset,
        ..At::START
    };
    let start = |reason| Failure {
        reason,
        at,
        path: "",
    };
    budget
        .work(bytes.len())
        .map_err(|limit| start(limit.into()))?;
    let text = str::from_utf8(bytes).map_err(|_| start(Reason::Json))?;
    budget
        .work(bytes.len())
        .map_err(|limit| start(limit.into()))?;
    let mut parser = Parser {
        text,
        budget,
        limits,
        at,
        tokens: 0,
    };
    parser.space();
    let root = parser.value(
        1,
        if report_reference {
            Mode::Report
        } else {
            Mode::Normal
        },
    )?;
    parser.space();
    if parser.peek().is_some() {
        return Err(parser.fail(Reason::Json));
    }
    Ok(root)
}

#[derive(Clone, Copy)]
enum Mode {
    Normal,
    Report,
    Dataset,
    Opaque,
}

impl Mode {
    fn child(self, key: &str) -> Self {
        match (self, key) {
            (Self::Report, "datasetReference") => Self::Dataset,
            (Self::Dataset, "byConnection") | (Self::Opaque, _) => Self::Opaque,
            _ => Self::Normal,
        }
    }
}

struct Parser<'a> {
    text: &'a str,
    budget: &'a Budget,
    limits: Limits,
    at: At,
    tokens: u64,
}

impl Parser<'_> {
    fn fail(&self, reason: Reason) -> Failure {
        Failure {
            reason,
            at: self.at,
            path: "",
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at.start).copied()
    }

    fn take(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at.start += 1;
        self.at.end = self.at.start;
        if byte == b'\n' {
            self.at.line = self.at.line.saturating_add(1);
            self.at.column = 1;
        } else if byte & 0xc0 != 0x80 {
            self.at.column = self.at.column.saturating_add(1);
        }
        Some(byte)
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.take();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), Failure> {
        if self.eat(byte) {
            Ok(())
        } else {
            Err(self.fail(Reason::Json))
        }
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.take();
        }
    }

    fn token(&mut self) -> Result<(), Failure> {
        let max = self.limits.max_json_tokens;
        if self.tokens >= max {
            return Err(self.fail(Reason::Limit(Limit {
                bound: Bound::JsonTokens,
                max,
            })));
        }
        self.budget
            .step(1)
            .map_err(|limit| self.fail(limit.into()))?;
        self.tokens += 1;
        Ok(())
    }

    fn value(&mut self, depth: u64, mode: Mode) -> Result<Json, Failure> {
        let max = self.limits.max_json_depth.min(JSON_DEPTH);
        if depth > max {
            return Err(self.fail(Reason::Limit(Limit {
                bound: Bound::JsonDepth,
                max,
            })));
        }
        self.token()?;
        let at = self.at;
        let value = match self.peek() {
            Some(b'{') => Value::Object(self.object(depth, mode)?),
            Some(b'[') => Value::Array(self.array(depth, mode)?),
            Some(b'"') => match self.string(matches!(mode, Mode::Opaque))? {
                Some(text) => Value::Text(text),
                None => Value::RedactedString,
            },
            Some(b't') => {
                self.word(b"true")?;
                Value::Bool(true)
            }
            Some(b'f') => {
                self.word(b"false")?;
                Value::Bool(false)
            }
            Some(b'n') => {
                self.word(b"null")?;
                Value::Null
            }
            Some(b'-' | b'0'..=b'9') => Value::Number(self.number_token()?),
            _ => return Err(self.fail(Reason::Json)),
        };
        Ok(Json {
            at: At {
                end: self.at.start,
                ..at
            },
            value,
        })
    }

    fn object(&mut self, depth: u64, mode: Mode) -> Result<Index<Json>, Failure> {
        self.expect(b'{')?;
        self.space();
        let mut members = Index::default();
        if self.eat(b'}') {
            return Ok(members);
        }
        loop {
            self.token()?;
            let at = self.at;
            let key = self.string(false)?.ok_or_else(|| self.fail(Reason::Json))?;
            if members
                .get(self.budget, &key)
                .map_err(|limit| self.fail(limit.into()))?
                .is_some()
            {
                return Err(Failure {
                    reason: Reason::Invalid,
                    at,
                    path: "",
                });
            }
            self.space();
            self.expect(b':')?;
            self.space();
            let value = self.value(depth + 1, mode.child(&key))?;
            members
                .insert(self.budget, key, value)
                .map_err(|limit| self.fail(limit.into()))?;
            self.space();
            if self.eat(b'}') {
                return Ok(members);
            }
            self.expect(b',')?;
            self.space();
        }
    }

    fn array(&mut self, depth: u64, mode: Mode) -> Result<List<Json>, Failure> {
        self.expect(b'[')?;
        self.space();
        let mut items = List::default();
        if self.eat(b']') {
            return Ok(items);
        }
        let mode = if matches!(mode, Mode::Opaque) {
            Mode::Opaque
        } else {
            Mode::Normal
        };
        loop {
            let item = self.value(depth + 1, mode)?;
            self.budget
                .list_push(&mut items, item)
                .map_err(|limit| self.fail(limit.into()))?;
            self.space();
            if self.eat(b']') {
                return Ok(items);
            }
            self.expect(b',')?;
            self.space();
        }
    }

    fn word(&mut self, word: &[u8]) -> Result<(), Failure> {
        for &byte in word {
            self.expect(byte)?;
        }
        Ok(())
    }

    fn digits(&mut self) -> Result<(), Failure> {
        if !matches!(self.peek(), Some(b'0'..=b'9')) {
            return Err(self.fail(Reason::Json));
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.take();
        }
        Ok(())
    }

    fn number_token(&mut self) -> Result<Text, Failure> {
        let at = self.at;
        self.eat(b'-');
        if !self.eat(b'0') {
            self.digits()?;
        }
        if self.eat(b'.') {
            self.digits()?;
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            self.digits()?;
        }
        let token = self
            .text
            .get(at.start..self.at.start)
            .ok_or_else(|| self.fail(Reason::Json))?;
        self.budget
            .text(token)
            .map_err(|limit| self.fail(limit.into()))
    }

    fn string(&mut self, redact: bool) -> Result<Option<Text>, Failure> {
        let start = self.at.start;
        self.expect(b'"')?;
        let mut escaped = false;
        loop {
            match self.take() {
                None | Some(0..=31) => return Err(self.fail(Reason::Json)),
                Some(b'"') => break,
                Some(b'\\') => {
                    escaped = true;
                    match self.take() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {}
                        Some(b'u') => match self.hex()? {
                            0xd800..=0xdbff => {
                                self.word(b"\\u")?;
                                if !matches!(self.hex()?, 0xdc00..=0xdfff) {
                                    return Err(self.fail(Reason::Json));
                                }
                            }
                            0xdc00..=0xdfff => return Err(self.fail(Reason::Json)),
                            _ => {}
                        },
                        _ => return Err(self.fail(Reason::Json)),
                    }
                }
                _ => {}
            }
        }
        if redact {
            return Ok(None);
        }
        let bounds = if escaped {
            start..self.at.start
        } else {
            start + 1..self.at.start - 1
        };
        let token = self
            .text
            .get(bounds)
            .ok_or_else(|| self.fail(Reason::Json))?;
        if escaped {
            self.budget
                .escaped_text(token)
                .map_err(|limit| self.fail(limit.into()))?
                .ok_or_else(|| self.fail(Reason::Json))
                .map(Some)
        } else {
            self.budget
                .text(token)
                .map(Some)
                .map_err(|limit| self.fail(limit.into()))
        }
    }

    fn hex(&mut self) -> Result<u16, Failure> {
        let at = self.at.start;
        for _ in 0..4 {
            if !self.take().is_some_and(|byte| byte.is_ascii_hexdigit()) {
                return Err(self.fail(Reason::Json));
            }
        }
        let hex = self
            .text
            .get(at..self.at.start)
            .ok_or_else(|| self.fail(Reason::Json))?;
        u16::from_str_radix(hex, 16).map_err(|_| self.fail(Reason::Json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codes;

    fn parse(bytes: &[u8], limits: Limits) -> Result<Json, Failure> {
        read(bytes, &Budget::new(limits), limits, false)
    }

    #[test]
    fn decodes_string_escapes_and_surrogate_pairs() {
        let value = parse(
            br#""\"\\\/\b\f\n\r\t\u0000\u00e9\uD83D\uDCE6""#,
            Limits::default(),
        )
        .and_then(|value| value.text().cloned())
        .map_err(|failure| failure.reason)
        .unwrap();
        assert_eq!(value.as_str(), "\"\\/\u{8}\u{c}\n\r\t\0é📦");
    }

    #[test]
    fn refuses_invalid_string_escapes_and_unpaired_surrogates() {
        for input in [
            r#""\q""#,
            r#""\u123""#,
            r#""\uD83D""#,
            r#""\uDCE6""#,
            r#""\uD83D\u0041""#,
        ] {
            let failure = parse(input.as_bytes(), Limits::default()).unwrap_err();
            assert_eq!(failure.reason, Reason::Json, "{input}");
        }
    }

    #[test]
    fn refuses_unescaped_control_characters_inside_strings() {
        for byte in 0..=0x1f {
            let failure = parse(&[b'"', b'a', byte, b'b', b'"'], Limits::default()).unwrap_err();
            assert_eq!(failure.reason, Reason::Json, "control byte {byte}");
        }
    }

    #[test]
    fn reads_signed_fractions_and_exponents() {
        for (input, expected) in [
            ("0", 0.0),
            ("-0", 0.0),
            ("10", 10.0),
            ("-9", -9.0),
            ("-12.5", -12.5),
            ("2e2", 200.0),
            ("1.25e+2", 125.0),
            ("125E-3", 0.125),
        ] {
            let limits = Limits::default();
            let budget = Budget::new(limits);
            let value = read(input.as_bytes(), &budget, limits, false)
                .and_then(|value| value.number(&budget))
                .map_err(|failure| failure.reason)
                .unwrap();
            assert_eq!(value.as_f64(), Some(expected), "{input}");
        }
    }

    #[test]
    fn refuses_leading_zeroes_and_incomplete_number_forms() {
        for input in [
            "01", "-01", "-", "--1", "+1", ".1", "1.", "1e", "1e+", "1E-", "1e+-2",
        ] {
            let failure = parse(input.as_bytes(), Limits::default()).unwrap_err();
            assert_eq!(failure.reason, Reason::Json, "{input}");
        }
    }

    #[test]
    fn accepts_only_whitespace_after_the_value() {
        assert!(parse(b"true \r\n\t", Limits::default()).is_ok());
        let failure = parse(b"true \n false", Limits::default()).unwrap_err();
        assert_eq!(failure.reason, Reason::Json);
        assert_eq!((failure.at.line, failure.at.column), (2, 2));
    }

    #[test]
    fn locates_a_duplicate_member_after_decoding_its_key() {
        let input = b"{\n  \"name\": 1,\n  \"\\u006eame\": 2\n}";
        let failure = parse(input, Limits::default()).unwrap_err();
        assert_eq!(failure.reason, Reason::Invalid);
        assert_eq!((failure.at.line, failure.at.column), (3, 3));
    }

    #[test]
    fn depth_admits_the_limit_on_a_one_mib_stack_and_refuses_one_more() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let defaults = Limits::default();
                let nested = |depth: u64| {
                    let objects = depth as usize - 1;
                    format!("{}null{}", r#"{"a":"#.repeat(objects), "}".repeat(objects))
                };
                for max in [3, defaults.max_json_depth] {
                    let limits = Limits {
                        max_json_depth: max,
                        ..defaults
                    };
                    assert!(parse(nested(max).as_bytes(), limits).is_ok());
                    let failure = parse(nested(max + 1).as_bytes(), limits).unwrap_err();
                    assert_eq!(failure.reason.code(), codes::READ_LIMIT);
                    assert_eq!(
                        failure.reason,
                        Reason::Limit(Limit {
                            bound: Bound::JsonDepth,
                            max,
                        })
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn counts_member_names_and_values_toward_the_token_limit() {
        let max = 4;
        let limits = Limits {
            max_json_tokens: max,
            ..Limits::default()
        };
        assert!(parse(br#"{"items":[null]}"#, limits).is_ok());
        let failure = parse(br#"{"items":[0,null]}"#, limits).unwrap_err();
        assert_eq!(failure.reason.code(), codes::READ_LIMIT);
        assert_eq!(
            failure.reason,
            Reason::Limit(Limit {
                bound: Bound::JsonTokens,
                max,
            })
        );
    }

    #[test]
    fn token_counter_accepts_the_default_and_refuses_the_next_token() {
        let limits = Limits::default();
        let max = limits.max_json_tokens;
        let budget = Budget::new(limits);
        let mut parser = Parser {
            text: "",
            budget: &budget,
            limits,
            at: At::START,
            tokens: max - 1,
        };
        assert!(parser.token().is_ok());
        let failure = parser.token().unwrap_err();
        assert_eq!(failure.reason.code(), codes::READ_LIMIT);
        assert_eq!(
            failure.reason,
            Reason::Limit(Limit {
                bound: Bound::JsonTokens,
                max,
            })
        );
    }
}
