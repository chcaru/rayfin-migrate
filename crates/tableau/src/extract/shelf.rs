//! Parser for the rows and columns shelves.
//!
//! A shelf is an expression over field references: `/` nests (binds tightest), `*` crosses and
//! `+` concatenates (binds loosest), with parentheses for grouping. A chain of the same operator
//! is one n-ary node. References are bracketed lists such as `[ds].[sum:Sales:qk]`, where `]]`
//! escapes a `]`.

use rfm_ir::workbook::FieldRef;
use rfm_ir::workbook::worksheet::ShelfExpr;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Field(FieldRef),
    Open,
    Close,
    Op(u8),
}

/// Why a shelf did not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShelfError(pub(crate) String);

/// Parses a shelf. Empty or blank text is `Ok(None)`.
pub(crate) fn parse(text: &str, max_depth: usize) -> Result<Option<ShelfExpr>, ShelfError> {
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return Ok(None);
    }
    let mut parser = Parser {
        tokens: &tokens,
        at: 0,
        max_depth,
    };
    let expr = parser.chain(0, 0)?;
    if parser.at != tokens.len() {
        return Err(ShelfError(format!(
            "unexpected {} at token {}",
            describe(tokens.get(parser.at)),
            parser.at + 1
        )));
    }
    Ok(Some(expr))
}

fn describe(token: Option<&Token>) -> String {
    match token {
        None => "end of shelf".to_owned(),
        Some(Token::Field(field)) => format!("field {}", field.to_xml()),
        Some(Token::Open) => "'('".to_owned(),
        Some(Token::Close) => "')'".to_owned(),
        Some(Token::Op(op)) => format!("'{}'", char::from(*op)),
    }
}

fn tokenize(text: &str) -> Result<Vec<Token>, ShelfError> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'(' => {
                tokens.push(Token::Open);
                i += 1;
            }
            b')' => {
                tokens.push(Token::Close);
                i += 1;
            }
            b'+' | b'*' | b'/' => {
                tokens.push(Token::Op(byte));
                i += 1;
            }
            b'[' => {
                let end = reference_end(bytes, i)
                    .ok_or_else(|| ShelfError(format!("unterminated field at byte {i}")))?;
                let reference = text.get(i..end).unwrap_or_default();
                let field = FieldRef::parse(reference)
                    .ok_or_else(|| ShelfError(format!("invalid field {reference:?}")))?;
                tokens.push(Token::Field(field));
                i = end;
            }
            _ => {
                let rest: String = text.get(i..).unwrap_or_default().chars().take(16).collect();
                return Err(ShelfError(format!("unexpected text {rest:?} at byte {i}")));
            }
        }
    }
    Ok(tokens)
}

/// The end of a bracketed reference list starting at `start` (`[a].[b]...`).
fn reference_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    loop {
        if bytes.get(i) != Some(&b'[') {
            return None;
        }
        i += 1;
        loop {
            match bytes.get(i)? {
                b']' if bytes.get(i + 1) == Some(&b']') => i += 2,
                b']' => {
                    i += 1;
                    break;
                }
                _ => i += 1,
            }
        }
        if bytes.get(i) == Some(&b'.') && bytes.get(i + 1) == Some(&b'[') {
            i += 1;
        } else {
            return Some(i);
        }
    }
}

/// Operators from loosest to tightest.
const LEVELS: [u8; 3] = *b"+*/";

struct Parser<'t> {
    tokens: &'t [Token],
    at: usize,
    max_depth: usize,
}

impl Parser<'_> {
    fn chain(&mut self, level: usize, depth: usize) -> Result<ShelfExpr, ShelfError> {
        let Some(&op) = LEVELS.get(level) else {
            return self.primary(depth);
        };
        let mut operands = vec![self.chain(level + 1, depth)?];
        while self.tokens.get(self.at) == Some(&Token::Op(op)) {
            self.at += 1;
            operands.push(self.chain(level + 1, depth)?);
        }
        if operands.len() == 1 {
            return Ok(operands.remove(0));
        }
        Ok(match op {
            b'+' => ShelfExpr::Concat { operands },
            b'*' => ShelfExpr::Cross { operands },
            _ => ShelfExpr::Nest { operands },
        })
    }

    fn primary(&mut self, depth: usize) -> Result<ShelfExpr, ShelfError> {
        match self.tokens.get(self.at) {
            Some(Token::Field(field)) => {
                self.at += 1;
                Ok(ShelfExpr::Field {
                    field: field.clone(),
                })
            }
            Some(Token::Open) => {
                if depth >= self.max_depth {
                    return Err(ShelfError(format!(
                        "parentheses nest deeper than {} levels",
                        self.max_depth
                    )));
                }
                self.at += 1;
                let inner = self.chain(0, depth + 1)?;
                if self.tokens.get(self.at) != Some(&Token::Close) {
                    return Err(ShelfError(format!(
                        "expected ')' but found {}",
                        describe(self.tokens.get(self.at))
                    )));
                }
                self.at += 1;
                Ok(inner)
            }
            other => Err(ShelfError(format!(
                "expected a field or '(' but found {}",
                describe(other)
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str) -> ShelfExpr {
        ShelfExpr::Field {
            field: FieldRef::new(Some("ds"), name),
        }
    }

    #[test]
    fn empty_shelves_have_no_expression() {
        assert_eq!(parse("", 8), Ok(None));
        assert_eq!(parse("  \n", 8), Ok(None));
    }

    #[test]
    fn precedence_is_nest_then_cross_then_concat() {
        let parsed = parse("[ds].[a] / [ds].[b] * [ds].[c] + [ds].[d]", 8).unwrap();
        let expected = ShelfExpr::Concat {
            operands: vec![
                ShelfExpr::Cross {
                    operands: vec![
                        ShelfExpr::Nest {
                            operands: vec![field("[a]"), field("[b]")],
                        },
                        field("[c]"),
                    ],
                },
                field("[d]"),
            ],
        };
        assert_eq!(parsed, Some(expected));
    }

    #[test]
    fn parentheses_group_and_chains_are_n_ary() {
        let parsed = parse("([ds].[a] + [ds].[b] + [ds].[c]) / [ds].[d]", 8).unwrap();
        let expected = ShelfExpr::Nest {
            operands: vec![
                ShelfExpr::Concat {
                    operands: vec![field("[a]"), field("[b]"), field("[c]")],
                },
                field("[d]"),
            ],
        };
        assert_eq!(parsed, Some(expected));
    }

    #[test]
    fn names_may_contain_operators_and_escaped_brackets() {
        let parsed = parse("[ds].[sum:a / b]]:qk]", 8).unwrap();
        assert_eq!(parsed, Some(field("[sum:a / b]]:qk]")));
        let compound = parse("[ds].[__obj].[cnt:Rows:qk]", 8).unwrap();
        assert_eq!(compound, Some(field("[__obj].[cnt:Rows:qk]")));
    }

    #[test]
    fn malformed_shelves_are_errors() {
        for bad in [
            "[ds].[a] +",
            "([ds].[a]",
            "[ds].[a])",
            "[ds].[a] [ds].[b]",
            "[ds].[a",
            "Sales",
            "+",
        ] {
            assert!(parse(bad, 8).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn nesting_is_bounded() {
        let deep = format!("{}[ds].[a]{}", "(".repeat(50), ")".repeat(50));
        assert!(parse(&deep, 8).is_err());
        assert!(parse(&deep, 64).is_ok());
    }
}
