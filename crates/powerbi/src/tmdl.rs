//! Bounded syntax reader for TMDL declarations, properties and references.

use crate::budget::{At, Budget};
use crate::error::Reason;
use crate::{Bound, Limit, Limits, List, Text};

#[derive(Debug)]
pub(crate) struct Row<'a> {
    pub(crate) depth: u64,
    pub(crate) at: At,
    pub(crate) kind: Kind<'a>,
}

impl Row<'_> {
    pub(crate) fn units(&self) -> u64 {
        1 + u64::from(matches!(
            self.kind,
            Kind::Declaration {
                expression: Some(_),
                ..
            }
        ))
    }
}

#[derive(Debug)]
pub(crate) enum Kind<'a> {
    Description,
    Property {
        key: &'a str,
        value: Value<'a>,
    },
    Declaration {
        key: &'a str,
        name: Option<&'a str>,
        expression: Option<Expression<'a>>,
        reference: bool,
    },
}

impl Kind<'_> {
    fn can_parent(&self) -> bool {
        matches!(self, Self::Declaration { .. })
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Value<'a> {
    Flag,
    Scalar(&'a str),
    Expression(Expression<'a>),
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Expression<'a> {
    Inline(&'a str),
    Block {
        raw: &'a str,
        margin: &'a str,
        fenced: bool,
    },
}

impl Expression<'_> {
    pub(crate) fn retain(self, budget: &Budget) -> Result<Text, Limit> {
        match self {
            Self::Inline(text) => budget.text(text),
            Self::Block {
                raw,
                margin,
                fenced,
            } => budget.expression_block(raw, margin, fenced),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) reason: Reason,
    pub(crate) at: At,
}

pub(crate) fn parse<'a>(
    bytes: &'a [u8],
    budget: &Budget,
    limits: Limits,
) -> Result<List<Row<'a>>, Failure> {
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let offset = bytes.len() - body.len();
    let start = At {
        start: offset,
        end: offset,
        ..At::START
    };
    // Covers validation, line lookahead, indentation and scalar token scans. The
    // parser also pays for each line and row before advancing or allocating.
    budget
        .work(body.len().saturating_mul(16))
        .map_err(|limit| failure(start, limit.into()))?;
    let text = str::from_utf8(body).map_err(|error| {
        let valid = &body[..error.valid_up_to()];
        let prefix = valid.rsplit(|&b| b == b'\n').next().unwrap_or_default();
        let start = offset + valid.len();
        failure(
            At {
                start,
                end: start + error.error_len().unwrap_or(body.len() - valid.len()),
                line: one_based(valid.iter().filter(|&&b| b == b'\n').count()),
                column: one_based(prefix.iter().filter(|&&b| b & 0xc0 != 0x80).count()),
            },
            Reason::Tmdl,
        )
    })?;
    let mut parser = Parser {
        text,
        offset,
        cursor: 0,
        lines: 0,
        indent: None,
        tokens: 0,
        limits,
        budget,
    };
    let mut rows: List<Row<'a>> = List::default();
    while let Some(line) = parser.take()? {
        let head = line.head.trim_ascii_end();
        if head.is_empty() {
            continue;
        }
        let mut at = line.at();
        let depth = parser.depth(line)?;
        if rows.last().map_or(depth != 1, |prior| {
            depth > prior.depth + 1 || (depth > prior.depth && !prior.kind.can_parent())
        }) {
            return Err(failure(at, Reason::Tmdl));
        }
        if depth > limits.max_tmdl_depth {
            return Err(limit_failure(at, Bound::TmdlDepth, limits.max_tmdl_depth));
        }
        parser.token(at)?;
        let kind = parser.kind(line, head, depth, &mut at)?;
        budget
            .list_push(&mut rows, Row { depth, at, kind })
            .map_err(|limit| failure(at, limit.into()))?;
    }
    Ok(rows)
}

fn failure(at: At, reason: Reason) -> Failure {
    Failure { reason, at }
}

fn limit_failure(at: At, bound: Bound, max: u64) -> Failure {
    failure(at, Limit { bound, max }.into())
}

fn one_based(n: usize) -> u32 {
    (n.min(u32::MAX as usize) as u32).saturating_add(1)
}

#[derive(Clone, Copy)]
struct Line<'a> {
    indent: &'a str,
    head: &'a str,
    start: usize,
    next: usize,
    number: u32,
}

impl Line<'_> {
    fn at(self) -> At {
        let start = self.start + self.indent.len();
        At {
            start,
            end: start + self.head.len(),
            line: self.number,
            column: one_based(self.indent.len()),
        }
    }
}

#[derive(Clone, Copy)]
enum Indent {
    Tabs,
    Spaces(usize),
}

impl Indent {
    fn infer(prefix: &str, levels: usize) -> Option<Self> {
        if prefix.starts_with('\t') {
            Some(Self::Tabs)
        } else if prefix.len() >= levels && prefix.len().is_multiple_of(levels) {
            Some(Self::Spaces(prefix.len() / levels))
        } else {
            None
        }
    }

    fn size(self, prefix: &str) -> Option<usize> {
        match self {
            Self::Tabs if prefix.bytes().all(|b| b == b'\t') => Some(prefix.len()),
            Self::Spaces(width)
                if prefix.len().is_multiple_of(width) && prefix.bytes().all(|b| b == b' ') =>
            {
                Some(prefix.len() / width)
            }
            _ => None,
        }
    }

    fn margin(self, prefix: &str, levels: usize) -> Option<&str> {
        let (count, byte) = match self {
            Self::Tabs => (levels, b'\t'),
            Self::Spaces(width) => (levels.checked_mul(width)?, b' '),
        };
        prefix.get(..count).filter(|p| p.bytes().all(|b| b == byte))
    }
}

struct Parser<'a, 'b> {
    text: &'a str,
    offset: usize,
    cursor: usize,
    lines: usize,
    indent: Option<Indent>,
    tokens: u64,
    limits: Limits,
    budget: &'b Budget,
}

impl<'a> Parser<'a, '_> {
    fn token(&mut self, at: At) -> Result<(), Failure> {
        if self.tokens >= self.limits.max_tmdl_tokens {
            return Err(limit_failure(
                at,
                Bound::TmdlTokens,
                self.limits.max_tmdl_tokens,
            ));
        }
        self.tokens += 1;
        Ok(())
    }

    fn peek(&self) -> Option<Line<'a>> {
        let tail = &self.text[self.cursor..];
        if tail.is_empty() {
            return None;
        }
        let (line, width) = tail
            .split_once('\n')
            .map_or((tail, tail.len()), |(line, _)| {
                (line.strip_suffix('\r').unwrap_or(line), line.len() + 1)
            });
        let head = line.trim_start_matches([' ', '\t']);
        Some(Line {
            indent: &line[..line.len() - head.len()],
            head,
            start: self.offset + self.cursor,
            next: self.cursor + width,
            number: one_based(self.lines),
        })
    }

    fn take(&mut self) -> Result<Option<Line<'a>>, Failure> {
        let Some(line) = self.peek() else {
            return Ok(None);
        };
        if self.lines as u64 >= self.limits.max_tmdl_lines {
            return Err(limit_failure(
                line.at(),
                Bound::TmdlLines,
                self.limits.max_tmdl_lines,
            ));
        }
        self.budget
            .step(1)
            .map_err(|limit| failure(line.at(), limit.into()))?;
        self.cursor = line.next;
        self.lines += 1;
        Ok(Some(line))
    }

    fn depth(&mut self, line: Line<'a>) -> Result<u64, Failure> {
        if line.indent.is_empty() {
            return Ok(1);
        }
        let style = self
            .indent
            .or_else(|| Indent::infer(line.indent, 1))
            .ok_or_else(|| failure(line.at(), Reason::Tmdl))?;
        self.indent = Some(style);
        style
            .size(line.indent)
            .map(|levels| levels as u64 + 1)
            .ok_or_else(|| failure(line.at(), Reason::Tmdl))
    }

    fn skip_blank_lines(&mut self) -> Result<Option<Line<'a>>, Failure> {
        while let Some(next) = self.peek() {
            if !next.head.is_empty() {
                return Ok(Some(next));
            }
            self.take()?;
        }
        Ok(None)
    }

    fn has_children(&mut self, line: Line<'a>) -> Result<bool, Failure> {
        Ok(self
            .skip_blank_lines()?
            .is_some_and(|next| next.indent.len() > line.indent.len()))
    }

    fn kind(
        &mut self,
        line: Line<'a>,
        head: &'a str,
        depth: u64,
        at: &mut At,
    ) -> Result<Kind<'a>, Failure> {
        if head.starts_with("///") {
            while let Some(next) = self.peek().filter(|next| next.indent == line.indent) {
                if !next.head.starts_with("///") {
                    if next.head.is_empty() {
                        break;
                    }
                    return Ok(Kind::Description);
                }
                self.take()?;
                at.end = next.at().end;
            }
            return Err(failure(*at, Reason::Tmdl));
        }
        let malformed = failure(*at, Reason::Tmdl);
        if head.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return Err(malformed);
        }
        let (key, tail) = keyword(head).ok_or(malformed)?;
        let reference = key.eq_ignore_ascii_case("ref");
        if !reference {
            let value = if tail.is_empty() {
                if self.has_children(line)? {
                    return Ok(Kind::Declaration {
                        key,
                        name: None,
                        expression: None,
                        reference: false,
                    });
                }
                Some(Value::Flag)
            } else if let Some(value) = tail.strip_prefix(':') {
                let value = value.trim_ascii();
                if ["sortByColumn", "column", "fromColumn", "toColumn"]
                    .iter()
                    .any(|word| key.eq_ignore_ascii_case(word))
                    && value.contains('\'')
                    && qualified_name(value).is_none()
                {
                    return Err(failure(*at, Reason::Tmdl));
                }
                Some(Value::Scalar(value))
            } else if let Some(value) = tail.strip_prefix('=') {
                let property_depth = depth as usize;
                let (expression, levels) = self.expression(value, property_depth, true, at)?;
                if self.has_children(line)? {
                    self.token(*at)?;
                    return Ok(Kind::Declaration {
                        key,
                        name: None,
                        expression: Some(expression),
                        reference: false,
                    });
                }
                let expression = if levels > property_depth
                    && let Expression::Block {
                        raw,
                        margin,
                        fenced,
                    } = expression
                {
                    // With no children, retain a property expression's relative indentation.
                    Expression::Block {
                        raw,
                        margin: &margin[..margin.len() - margin.len() / levels],
                        fenced,
                    }
                } else {
                    expression
                };
                Some(Value::Expression(expression))
            } else {
                None
            };
            if let Some(value) = value {
                return Ok(Kind::Property { key, value });
            }
        }
        let (key, tail) = if reference {
            keyword(tail).ok_or_else(|| failure(*at, Reason::Tmdl))?
        } else {
            (key, tail)
        };
        let (name, tail) = name_token(tail).ok_or_else(|| failure(*at, Reason::Tmdl))?;
        let expression = if tail.is_empty() {
            None
        } else if !reference && let Some(value) = tail.strip_prefix('=') {
            self.token(*at)?;
            Some(self.expression(value, depth as usize + 1, false, at)?.0)
        } else {
            return Err(failure(*at, Reason::Tmdl));
        };
        Ok(Kind::Declaration {
            key,
            name: Some(name),
            expression,
            reference,
        })
    }

    fn expression(
        &mut self,
        value: &'a str,
        levels: usize,
        allow_default: bool,
        at: &mut At,
    ) -> Result<(Expression<'a>, usize), Failure> {
        let (expression, levels) = match value.trim_ascii() {
            "```" => (self.fenced(at)?, levels),
            "" => self.indented(levels, allow_default, at)?,
            line if line.starts_with("```") => return Err(failure(*at, Reason::Tmdl)),
            inline => (Expression::Inline(inline), levels),
        };
        let len = match expression {
            Expression::Inline(text) => text.len(),
            Expression::Block { raw, .. } => raw.len(),
        };
        let max = self.limits.max_tmdl_expression_bytes;
        if len as u64 > max {
            return Err(limit_failure(*at, Bound::TmdlExpressionBytes, max));
        }
        Ok((expression, levels))
    }

    fn fenced(&mut self, at: &mut At) -> Result<Expression<'a>, Failure> {
        let start = self.cursor;
        while let Some(line) = self.take()? {
            if line.head == "```" {
                at.end = line.at().end;
                return Ok(Expression::Block {
                    raw: &self.text[start..line.start - self.offset],
                    margin: line.indent,
                    fenced: true,
                });
            }
        }
        Err(failure(*at, Reason::Tmdl))
    }

    fn indented(
        &mut self,
        levels: usize,
        allow_default: bool,
        at: &mut At,
    ) -> Result<(Expression<'a>, usize), Failure> {
        let start = self.cursor;
        let first = self
            .skip_blank_lines()?
            .ok_or_else(|| failure(*at, Reason::Tmdl))?;
        let style = self
            .indent
            .or_else(|| Indent::infer(first.indent, levels))
            .ok_or_else(|| failure(first.at(), Reason::Tmdl))?;
        // An indented default is one level deeper than an expression property.
        let levels =
            levels + usize::from(allow_default && style.margin(first.indent, levels + 1).is_some());
        let margin = style
            .margin(first.indent, levels)
            .ok_or_else(|| failure(first.at(), Reason::Tmdl))?;
        self.indent = Some(style);
        while let Some(line) = self.peek() {
            if !line.head.is_empty() && !line.indent.starts_with(margin) {
                break;
            }
            self.take()?;
            if !line.head.is_empty() {
                at.end = line.at().end;
            }
        }
        Ok((
            Expression::Block {
                raw: &self.text[start..self.cursor],
                margin,
                fenced: false,
            },
            levels,
        ))
    }
}

fn keyword(input: &str) -> Option<(&str, &str)> {
    let len = input
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    if !input.as_bytes().first()?.is_ascii_alphabetic() {
        return None;
    }
    let tail = &input[len..];
    if !tail.is_empty() && !tail.starts_with([' ', '\t', '=', ':']) {
        return None;
    }
    Some((&input[..len], tail.trim_ascii_start()))
}

pub(crate) fn name_token(input: &str) -> Option<(&str, &str)> {
    name_component(input, false)
}

pub(crate) fn qualified_name(input: &str) -> Option<(Option<&str>, &str)> {
    match name_component(input, true)? {
        (name, "") => Some((None, name)),
        (table, tail) => {
            let (column, rest) = name_token(tail.strip_prefix('.')?)?;
            rest.is_empty().then_some((Some(table), column))
        }
    }
}

fn name_component(input: &str, qualifier: bool) -> Option<(&str, &str)> {
    if input.starts_with('\'') {
        let (name, tail) = quoted_token(input, b'\'')?;
        return (name.len() > 2).then_some((name, tail.trim_ascii_start()));
    }
    let end = input
        .find(|c| matches!(c, ' ' | '\t' | '=' | ':') || (qualifier && c == '.'))
        .unwrap_or(input.len());
    let name = &input[..end];
    if name.is_empty() || name.contains(['\'', '.']) || name.chars().any(char::is_whitespace) {
        return None;
    }
    Some((name, input[end..].trim_ascii_start()))
}

fn quoted_token(input: &str, quote: u8) -> Option<(&str, &str)> {
    let mut bytes = input.bytes().enumerate().skip(1).peekable();
    while let Some((i, byte)) = bytes.next() {
        if byte == quote {
            if bytes.peek().is_some_and(|&(_, next)| next == quote) {
                bytes.next();
            } else {
                return Some(input.split_at(i + 1));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests assert parsing succeeds")]

    use super::*;

    #[test]
    fn nameless_declaration_with_children_is_not_a_boolean_flag() {
        let limits = Limits::default();
        let budget = Budget::new(limits);
        let rows = parse(
            b"table T\n\tcalculationGroup\n\n\t\tprecedence: 1\n\tisHidden\n",
            &budget,
            limits,
        )
        .unwrap();
        assert!(
            matches!(
                rows[1].kind,
                Kind::Declaration {
                    key: "calculationGroup",
                    expression: None,
                    reference: false,
                    ..
                }
            ),
            "a bare keyword with child syntax must be a declaration"
        );
        assert!(matches!(
            rows[3].kind,
            Kind::Property {
                key: "isHidden",
                value: Value::Flag
            }
        ));
    }

    #[test]
    fn nameless_declaration_keeps_its_default_value_and_children() {
        let limits = Limits::default();
        let budget = Budget::new(limits);
        let rows = parse(
            b"table T\n\tformatStringDefinition = 12\n\t\tordinal: 1\n\tsetting = 2\n",
            &budget,
            limits,
        )
        .unwrap();
        assert!(
            matches!(
                rows[1].kind,
                Kind::Declaration {
                    key: "formatStringDefinition",
                    expression: Some(Expression::Inline("12")),
                    reference: false,
                    ..
                }
            ),
            "a default value with child syntax belongs to a declaration"
        );
        assert_eq!(rows[1].units(), 2);
        assert!(matches!(
            rows[3].kind,
            Kind::Property {
                key: "setting",
                value: Value::Expression(Expression::Inline("2"))
            }
        ));
    }

    #[test]
    fn nameless_declaration_keeps_children_after_block_defaults() {
        let limits = Limits::default();
        let budget = Budget::new(limits);
        for input in [
            b"table T\n\tformatStringDefinition =\n\t\t\t1\n\t\tordinal: 1\n".as_slice(),
            b"table T\n\tformatStringDefinition = ```\n\t\t1\n\t\t```\n\t\tordinal: 1\n",
        ] {
            let rows = parse(input, &budget, limits).unwrap();
            let Kind::Declaration {
                name: None,
                expression: Some(default),
                ..
            } = rows[1].kind
            else {
                panic!("expected a nameless declaration with a block default");
            };
            assert_eq!(default.retain(&budget).unwrap().as_str(), "1");
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[2].depth, 3);
        }
    }

    #[test]
    fn separates_named_declarations_references_and_properties() {
        let limits = Limits::default();
        let b = Budget::new(limits);
        let input = b"\xef\xbb\xbf/// a model\r\nMoDeL Example\r\n\tisHidden\r\n\tformatString: \" A \"\r\nREF TABLE 'Sales''s'\r\n";
        let rows = parse(input, &b, limits).unwrap();
        assert_eq!(rows.len(), 5);
        assert!(matches!(rows[0].kind, Kind::Description));
        assert_eq!(
            (rows[1].depth, rows[1].at.start, rows[1].at.line),
            (1, 16, 2)
        );
        assert!(matches!(
            rows[2].kind,
            Kind::Property {
                key: "isHidden",
                value: Value::Flag
            }
        ));
        assert!(matches!(
            rows[3].kind,
            Kind::Property {
                key: "formatString",
                value: Value::Scalar("\" A \"")
            }
        ));
        let Kind::Declaration {
            key,
            name,
            expression,
            reference,
        } = rows[4].kind
        else {
            panic!("expected a table reference");
        };
        assert!(key.eq_ignore_ascii_case("table") && reference && expression.is_none());
        assert_eq!(
            b.quoted_literal(name.unwrap()).unwrap().as_deref(),
            Some("Sales's")
        );
    }

    #[test]
    fn preserves_fenced_text_and_indented_relative_whitespace() {
        let limits = Limits::default();
        let b = Budget::new(limits);
        let input = b"table Example\r\n    measure First = ```\r\n            VAR X = 1  \r\n        RETURN X \r\n\r\n        ```\r\n        isHidden\r\n    measure Second =\r\n            VAR X = 1\r\n                + 2\r\n\r\n            RETURN X  \r\n        formatString: 0\r\n    partition Data = m\r\n        source = SUM()\r\n";
        let rows = parse(input, &b, limits).unwrap();
        for (index, line, expression) in [
            (1, 2, "    VAR X = 1  \nRETURN X \n"),
            (3, 8, "VAR X = 1\n    + 2\n\nRETURN X"),
        ] {
            let row = &rows[index];
            assert_eq!(row.units(), 2);
            assert_eq!((row.depth, row.at.line, row.at.column), (2, line, 5));
            let Kind::Declaration {
                expression: Some(expr),
                ..
            } = row.kind
            else {
                panic!("expected a measure expression");
            };
            assert_eq!(expr.retain(&b).unwrap().as_str(), expression);
        }
        let Kind::Property {
            value: Value::Expression(expr),
            ..
        } = rows[6].kind
        else {
            panic!("expected an expression property");
        };
        assert_eq!(expr.retain(&b).unwrap().as_str(), "SUM()");
    }

    #[test]
    fn text_property_only_unquotes_a_complete_quoted_token() {
        use rfm_testkit::powerbi::{MODEL_SALES, base_card_model};

        let tree = base_card_model();
        tree.bytes(
            MODEL_SALES,
            b"table Sales\n\tcolumn Quantity\n\t\tdataType: int64\n\t\tformatString:  \"unit\"0  \n\tmeasure Open = 2\n\t\tformatString:  \"open  \n\tmeasure Total = 1\n\t\tformatString:  \" 0\"\" units \"  \n",
        );
        let out = crate::open_inventory(tree.root(), crate::Entry::Project).unwrap();
        assert!(
            !out.diagnostics
                .iter()
                .any(|d| d.code == crate::codes::MALFORMED_TMDL),
            "a quoted prefix is not a malformed TMDL property"
        );
        let model = out.model.unwrap();
        let table = &model.tables[0];
        assert!(table.status.read);
        assert_eq!(table.columns[0].format_string.as_deref(), Some("\"unit\"0"));
        assert_eq!(table.measures[0].format_string.as_deref(), Some("\"open"));
        assert_eq!(
            table.measures[1].format_string.as_deref(),
            Some(" 0\" units ")
        );
    }

    #[test]
    fn indented_expression_keeps_empty_lines_but_trims_trailing_blanks() {
        let input = b"table T\r\n\tmeasure M =\r\n \t \r\n\t\t\t1\r\n\t \t\r\n\t\t\t+ 2\r\n\t \r\n\t\tformatString: 0\r\n";
        let limits = Limits::default();
        let b = Budget::new(limits);
        let rows = parse(input, &b, limits);
        assert!(
            rows.is_ok(),
            "a whitespace-only first line does not decide the expression indentation"
        );
        let rows = rows.unwrap();
        let Kind::Declaration {
            expression:
                Some(
                    expression @ Expression::Block {
                        raw, fenced: false, ..
                    },
                ),
            ..
        } = rows[1].kind
        else {
            panic!("expected an indented expression");
        };
        assert_eq!(
            raw.as_bytes(),
            b" \t \r\n\t\t\t1\r\n\t \t\r\n\t\t\t+ 2\r\n\t \r\n"
        );
        assert_eq!(expression.retain(&b).unwrap().as_str(), "\n1\n\n+ 2");
        assert!(matches!(
            rows[2].kind,
            Kind::Property {
                key: "formatString",
                value: Value::Scalar("0")
            }
        ));
    }

    #[test]
    fn refuses_unclosed_fences_quotes_bad_indents_and_invalid_encoding() {
        let limits = Limits::default();
        for (text, line, column) in [
            (b"table T\n\tmeasure M = ```\n\t\t1\n".as_slice(), 2, 2),
            (b"table T\n\tmeasure M = ``` trailing\n", 2, 2),
            (b"table 'T\n", 1, 1),
            (b"table T\n\tcolumn C\n\t\tsortByColumn: 'D\n", 3, 3),
            (b"table T\n\tisHidden\n\t  column C\n", 3, 4),
            (b"table T\n\tisHidden: true\n\t\tcolumn C\n", 3, 3),
            (b"table T\n\t\tcolumn C\n", 2, 3),
            (b"table T\n\tcolumn C\n\t\xff", 3, 2),
        ] {
            let error = parse(text, &Budget::new(limits), limits).unwrap_err();
            assert_eq!(error.reason, Reason::Tmdl);
            assert_eq!((error.at.line, error.at.column), (line, column));
        }
    }

    #[test]
    fn admits_exact_tmdl_depth_and_tokens_and_refuses_the_next_unit() {
        let limits = Limits {
            max_tmdl_depth: 2,
            max_tmdl_tokens: 2,
            ..Limits::default()
        };
        let at_limit = b"table T\n\tcolumn C\n";
        assert_eq!(
            parse(at_limit, &Budget::new(limits), limits).unwrap().len(),
            2
        );
        for (text, bound) in [
            (
                b"table T\n\tcolumn C\n\t\tisHidden\n".as_slice(),
                Bound::TmdlDepth,
            ),
            (
                b"table T\n\tcolumn C\n\tcolumn D\n".as_slice(),
                Bound::TmdlTokens,
            ),
        ] {
            let failure = parse(text, &Budget::new(limits), limits).unwrap_err();
            assert_eq!(failure.reason, Reason::Limit(Limit { bound, max: 2 }));
            assert_eq!(failure.at.line, 3);
        }
        let failure =
            parse(b"table T\n\tmeasure M = 1\n", &Budget::new(limits), limits).unwrap_err();
        assert_eq!(
            failure.reason,
            Reason::Limit(Limit {
                bound: Bound::TmdlTokens,
                max: 2
            })
        );
        assert_eq!(failure.at.line, 2);
    }

    #[test]
    fn line_limit_includes_blank_and_expression_lines() {
        let limits = Limits {
            max_tmdl_lines: 5,
            ..Limits::default()
        };
        let exact = b"table T\r\n\r\n\tmeasure M = ```\r\n\t\t1\r\n\t\t```";
        assert_eq!(parse(exact, &Budget::new(limits), limits).unwrap().len(), 2);
        let over = [exact.as_slice(), b"\r\n\r\n"].concat();
        let failure = parse(&over, &Budget::new(limits), limits).unwrap_err();
        assert_eq!(
            failure.reason,
            Reason::Limit(Limit {
                bound: Bound::TmdlLines,
                max: 5
            })
        );
        assert_eq!((failure.at.line, failure.at.column), (6, 1));
    }

    #[test]
    fn expression_limit_counts_source_bytes_before_normalization() {
        for (max, exact, over) in [
            (
                4,
                "table T\n\tmeasure M = \"é\"\n",
                "table T\n\tmeasure M = \"éa\"\n",
            ),
            (
                4,
                "table T\n\tmeasure M =\n\t\t\t1",
                "table T\n\tmeasure M =\n\t\t\t12",
            ),
            (
                4,
                "table T\r\n\tmeasure M = ```\r\n12\r\n\t\t```\r\n",
                "table T\r\n\tmeasure M = ```\r\n123\r\n\t\t```\r\n",
            ),
            (
                7,
                "table T\n\tmeasure M =\n\t\t\t1\n\t\n",
                "table T\n\tmeasure M =\n\t\t\t1\n\t \n",
            ),
        ] {
            let limits = Limits {
                max_tmdl_expression_bytes: max,
                ..Limits::default()
            };
            parse(exact.as_bytes(), &Budget::new(limits), limits).unwrap();
            let failure = parse(over.as_bytes(), &Budget::new(limits), limits).unwrap_err();
            assert_eq!(
                failure.reason,
                Reason::Limit(Limit {
                    bound: Bound::TmdlExpressionBytes,
                    max,
                })
            );
            assert_eq!((failure.at.line, failure.at.column), (2, 2));
        }
    }

    #[test]
    fn default_tmdl_line_limit_accepts_exactly_its_physical_line_count() {
        let limits = Limits::default();
        let max = limits.max_tmdl_lines;
        let mut input = b"\n".repeat(max as usize);
        assert!(
            parse(&input, &Budget::new(limits), limits)
                .unwrap()
                .is_empty()
        );
        input.push(b'\n');
        let failure = parse(&input, &Budget::new(limits), limits).unwrap_err();
        assert_eq!(
            failure.reason,
            Reason::Limit(Limit {
                bound: Bound::TmdlLines,
                max,
            })
        );
    }

    #[test]
    fn default_tmdl_expression_limit_accepts_exactly_its_source_byte_count() {
        let max = Limits::default().max_tmdl_expression_bytes;
        // Isolate the per-expression boundary from the shared work charge.
        let limits = Limits {
            max_steps: max * 32,
            ..Limits::default()
        };
        let mut input = b"table T\n\tmeasure M = ".to_vec();
        input.resize(input.len() + max as usize, b'1');
        assert_eq!(
            parse(&input, &Budget::new(limits), limits).unwrap().len(),
            2
        );
        input.push(b'1');
        let failure = parse(&input, &Budget::new(limits), limits).unwrap_err();
        assert_eq!(
            failure.reason,
            Reason::Limit(Limit {
                bound: Bound::TmdlExpressionBytes,
                max,
            })
        );
    }
}
