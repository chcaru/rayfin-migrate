//! The lexer: formula text to tokens, comments and lexical diagnostics.

use rfm_ir::calc::{Comment, CommentKind, NumberKind, Quote, source_location};
use rfm_ir::{Diagnostic, DiagnosticCode, Span};

use crate::codes;

/// The kind of a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenKind {
    Number(NumberKind),
    String(Quote),
    Date,
    /// `[…]`, with `]]` standing for `]`.
    Bracket,
    Ident,
    // Keywords, matched case-insensitively.
    If,
    Then,
    Elseif,
    Else,
    End,
    Case,
    When,
    And,
    Or,
    Not,
    In,
    True,
    False,
    Null,
    // Punctuation.
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    // Operators.
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Eq,
    EqEq,
    Ne,
    LtGt,
    Lt,
    Le,
    Gt,
    Ge,
    /// Input already reported by the lexer (an unterminated literal or a stray character).
    Error,
    Eof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn span(self) -> Span {
        span(self.start, self.end)
    }
}

pub(crate) fn span(start: usize, end: usize) -> Span {
    // `usize` is at most 64 bits on every supported target.
    Span::new(start as u64, end as u64)
}

pub(crate) struct Lexed {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
    pub diagnostics: Vec<Diagnostic>,
}

const KEYWORDS: &[(&str, TokenKind)] = &[
    ("IF", TokenKind::If),
    ("THEN", TokenKind::Then),
    ("ELSEIF", TokenKind::Elseif),
    ("ELSE", TokenKind::Else),
    ("END", TokenKind::End),
    ("CASE", TokenKind::Case),
    ("WHEN", TokenKind::When),
    ("AND", TokenKind::And),
    ("OR", TokenKind::Or),
    ("NOT", TokenKind::Not),
    ("IN", TokenKind::In),
    ("TRUE", TokenKind::True),
    ("FALSE", TokenKind::False),
    ("NULL", TokenKind::Null),
];

pub(crate) fn lex(text: &str) -> Lexed {
    let mut lexer = Lexer {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        out: Lexed {
            tokens: Vec::new(),
            comments: Vec::new(),
            diagnostics: Vec::new(),
        },
    };
    lexer.run();
    lexer.out
}

struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    out: Lexed,
}

impl Lexer<'_> {
    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn push(&mut self, kind: TokenKind, start: usize) {
        self.out.tokens.push(Token {
            kind,
            start,
            end: self.pos,
        });
    }

    fn error(&mut self, code: DiagnosticCode, start: usize, end: usize, message: String) {
        let location = source_location(self.text, span(start, end));
        self.out
            .diagnostics
            .push(Diagnostic::error(code, message).with_location(location));
    }

    fn run(&mut self) {
        while let Some(c) = self.text[self.pos..].chars().next() {
            let start = self.pos;
            match c {
                c if c.is_whitespace() => self.pos += c.len_utf8(),
                '/' if self.peek_at(1) == Some(b'/') => self.line_comment(),
                '/' if self.peek_at(1) == Some(b'*') => self.block_comment(),
                '\'' => self.string(Quote::Single, b'\''),
                '"' => self.string(Quote::Double, b'"'),
                '[' => self.bracket(),
                '#' => self.date(),
                '0'..='9' => self.number(),
                '.' if self.peek_at(1).is_some_and(|b| b.is_ascii_digit()) => self.number(),
                c if c.is_alphabetic() || c == '_' => self.ident(),
                _ => self.punctuation(c, start),
            }
        }
        let end = self.text.len();
        self.out.tokens.push(Token {
            kind: TokenKind::Eof,
            start: end,
            end,
        });
    }

    fn punctuation(&mut self, c: char, start: usize) {
        let next = self.peek_at(1);
        let (kind, len) = match c {
            '(' => (TokenKind::LParen, 1),
            ')' => (TokenKind::RParen, 1),
            '{' => (TokenKind::LBrace, 1),
            '}' => (TokenKind::RBrace, 1),
            ',' => (TokenKind::Comma, 1),
            ':' => (TokenKind::Colon, 1),
            '.' => (TokenKind::Dot, 1),
            '+' => (TokenKind::Plus, 1),
            '-' => (TokenKind::Minus, 1),
            '*' => (TokenKind::Star, 1),
            '/' => (TokenKind::Slash, 1),
            '%' => (TokenKind::Percent, 1),
            '^' => (TokenKind::Caret, 1),
            '=' if next == Some(b'=') => (TokenKind::EqEq, 2),
            '=' => (TokenKind::Eq, 1),
            '!' if next == Some(b'=') => (TokenKind::Ne, 2),
            '<' if next == Some(b'=') => (TokenKind::Le, 2),
            '<' if next == Some(b'>') => (TokenKind::LtGt, 2),
            '<' => (TokenKind::Lt, 1),
            '>' if next == Some(b'=') => (TokenKind::Ge, 2),
            '>' => (TokenKind::Gt, 1),
            _ => {
                self.pos += c.len_utf8();
                self.error(
                    codes::UNEXPECTED_CHARACTER,
                    start,
                    self.pos,
                    format!("unexpected character {c:?}"),
                );
                self.push(TokenKind::Error, start);
                return;
            }
        };
        self.pos += len;
        self.push(kind, start);
    }

    fn line_comment(&mut self) {
        let start = self.pos;
        let end = self.text[start..]
            .find(['\n', '\r'])
            .map_or(self.text.len(), |i| start + i);
        self.pos = end;
        self.out.comments.push(Comment {
            span: span(start, end),
            kind: CommentKind::Line,
            text: self.text[start..end].to_owned(),
        });
    }

    fn block_comment(&mut self) {
        let start = self.pos;
        if let Some(i) = self.text[start + 2..].find("*/") {
            let end = start + 2 + i + 2;
            self.pos = end;
            self.out.comments.push(Comment {
                span: span(start, end),
                kind: CommentKind::Block,
                text: self.text[start..end].to_owned(),
            });
        } else {
            self.pos = self.text.len();
            self.error(
                codes::UNTERMINATED_COMMENT,
                start,
                self.pos,
                "this `/*` comment is not closed with `*/`".to_owned(),
            );
        }
    }

    /// Scans a literal closed by `close`, where a doubled `close` stands for one.
    fn delimited(&mut self, close: u8) -> bool {
        self.pos += 1;
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            if b == close {
                if self.bytes.get(self.pos) == Some(&close) {
                    self.pos += 1;
                } else {
                    return true;
                }
            }
        }
        false
    }

    fn string(&mut self, quote: Quote, close: u8) {
        let start = self.pos;
        if self.delimited(close) {
            self.push(TokenKind::String(quote), start);
        } else {
            let q = char::from(close);
            self.error(
                codes::UNTERMINATED_STRING,
                start,
                self.pos,
                format!("this string is not closed with {q}; to put {q} in a string, double it"),
            );
            self.push(TokenKind::Error, start);
        }
    }

    fn bracket(&mut self) {
        let start = self.pos;
        if self.delimited(b']') {
            self.push(TokenKind::Bracket, start);
        } else {
            self.error(
                codes::UNTERMINATED_FIELD,
                start,
                self.pos,
                "this `[` is not closed with `]`; to put `]` in a name, double it".to_owned(),
            );
            self.push(TokenKind::Error, start);
        }
    }

    fn date(&mut self) {
        let start = self.pos;
        let rest = &self.text[start + 1..];
        match rest.find(['#', '\n', '\r']) {
            Some(i) if rest.as_bytes()[i] == b'#' => {
                self.pos = start + 1 + i + 1;
                self.push(TokenKind::Date, start);
            }
            found => {
                self.pos = found.map_or(self.text.len(), |i| start + 1 + i);
                self.error(
                    codes::UNTERMINATED_DATE,
                    start,
                    self.pos,
                    "this date literal is not closed with `#` on the same line".to_owned(),
                );
                self.push(TokenKind::Error, start);
            }
        }
    }

    fn digits(&mut self) {
        while self.peek_at(0).is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
    }

    fn number(&mut self) {
        let start = self.pos;
        let mut kind = NumberKind::Integer;
        self.digits();
        if self.peek_at(0) == Some(b'.') {
            kind = NumberKind::Real;
            self.pos += 1;
            self.digits();
        }
        if matches!(self.peek_at(0), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(self.peek_at(1), Some(b'+' | b'-')));
            if self.peek_at(1 + sign).is_some_and(|b| b.is_ascii_digit()) {
                kind = NumberKind::Real;
                self.pos += 1 + sign;
                self.digits();
            }
        }
        self.push(TokenKind::Number(kind), start);
    }

    fn ident(&mut self) {
        let start = self.pos;
        let len = self.text[start..]
            .char_indices()
            .find(|&(_, c)| !(c.is_alphanumeric() || c == '_'))
            .map_or(self.text.len() - start, |(i, _)| i);
        self.pos = start + len;
        let word = &self.text[start..self.pos];
        let kind = KEYWORDS
            .iter()
            .find(|(keyword, _)| keyword.eq_ignore_ascii_case(word))
            .map_or(TokenKind::Ident, |&(_, kind)| kind);
        self.push(kind, start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<TokenKind> {
        lex(text).tokens.iter().map(|t| t.kind).collect()
    }

    #[test]
    fn keywords_are_case_insensitive() {
        assert_eq!(
            kinds("iF Then eLsEiF end"),
            [
                TokenKind::If,
                TokenKind::Then,
                TokenKind::Elseif,
                TokenKind::End,
                TokenKind::Eof
            ]
        );
        assert_eq!(kinds("ifx"), [TokenKind::Ident, TokenKind::Eof]);
    }

    #[test]
    fn numbers_take_decimals_and_exponents() {
        let real = TokenKind::Number(NumberKind::Real);
        let int = TokenKind::Number(NumberKind::Integer);
        assert_eq!(kinds("12"), [int, TokenKind::Eof]);
        assert_eq!(kinds("1.5 .5 5. 1e3 1E-3 2.5e+10"), {
            let mut v = vec![real; 6];
            v.push(TokenKind::Eof);
            v
        });
        // An `e` without exponent digits is not part of the number.
        assert_eq!(kinds("2e"), [int, TokenKind::Ident, TokenKind::Eof]);
    }

    #[test]
    fn operators_take_the_longest_match() {
        assert_eq!(
            kinds("= == != <> < <= > >="),
            [
                TokenKind::Eq,
                TokenKind::EqEq,
                TokenKind::Ne,
                TokenKind::LtGt,
                TokenKind::Lt,
                TokenKind::Le,
                TokenKind::Gt,
                TokenKind::Ge,
                TokenKind::Eof
            ]
        );
    }

    #[test]
    fn doubled_delimiters_do_not_close() {
        let lexed = lex("'it''s' [a]]b] \"x\"\"y\"");
        let texts: Vec<_> = lexed.tokens.iter().map(|t| (t.start, t.end)).collect();
        assert_eq!(texts, [(0, 7), (8, 14), (15, 21), (21, 21)]);
        assert!(lexed.diagnostics.is_empty());
    }

    #[test]
    fn comments_are_trivia() {
        let lexed = lex("a // one\r\n/* two\n */ b // three");
        assert_eq!(
            lexed.tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [TokenKind::Ident, TokenKind::Ident, TokenKind::Eof]
        );
        let texts: Vec<_> = lexed.comments.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["// one", "/* two\n */", "// three"]);
    }

    #[test]
    fn unterminated_literals_are_reported_once() {
        for (text, code) in [
            ("'abc", codes::UNTERMINATED_STRING),
            ("\"ab\"\"", codes::UNTERMINATED_STRING),
            ("[abc", codes::UNTERMINATED_FIELD),
            ("[abc]]", codes::UNTERMINATED_FIELD),
            ("#2024-01-01\n+ 1", codes::UNTERMINATED_DATE),
            ("/* abc", codes::UNTERMINATED_COMMENT),
            ("a $ b", codes::UNEXPECTED_CHARACTER),
            ("a ! b", codes::UNEXPECTED_CHARACTER),
        ] {
            let lexed = lex(text);
            assert_eq!(lexed.diagnostics.len(), 1, "{text}");
            assert_eq!(lexed.diagnostics[0].code, code, "{text}");
        }
    }

    #[test]
    fn non_ascii_identifiers_and_whitespace() {
        let lexed = lex("prix\u{a0}é_2");
        assert_eq!(
            lexed.tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
            [TokenKind::Ident, TokenKind::Ident, TokenKind::Eof]
        );
    }
}
