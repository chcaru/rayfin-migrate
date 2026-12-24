#![allow(
    clippy::disallowed_types,
    reason = "tokens and both lists have explicit bounds"
)]

use super::{Token, TokenError, token};
use rfm_bounded::budget::Budget;
use std::{iter::Peekable, vec::IntoIter};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Field<'a>(pub Option<&'a str>, pub &'a str);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Item<'a> {
    Field(Field<'a>),
    Star(Option<&'a str>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Order<'a>(pub Field<'a>, pub bool);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Select<'a> {
    pub items: Vec<Item<'a>>,
    pub table: &'a str,
    pub order: Vec<Order<'a>>,
}

type Parsed<T> = Result<T, &'static str>;

struct Parser<'a>(Peekable<IntoIter<Token<'a>>>);

impl<'a> Parser<'a> {
    fn new(budget: &Budget, mut text: &'a str) -> Parsed<Self> {
        budget.work(text.len()).map_err(|_| "limit")?;
        let mut tokens = Vec::new();
        loop {
            if text.trim_start().starts_with('`') {
                return Err("identifier");
            }
            let Some((next, tail)) = token(budget, text).map_err(|error| match error {
                TokenError::Budget(_) => "limit",
                TokenError::Unclosed => "token",
            })?
            else {
                return Ok(Self(tokens.into_iter().peekable()));
            };
            if tokens.len() == 4096 {
                return Err("limit");
            }
            budget.record::<Token<'_>>().map_err(|_| "limit")?;
            tokens.push(next);
            text = tail;
        }
    }

    fn word(&mut self, word: &str) -> bool {
        self.0
            .next_if(|t| matches!(t, Token::Word(w) if w.eq_ignore_ascii_case(word)))
            .is_some()
    }

    fn punct(&mut self, char: char) -> bool {
        self.0
            .next_if(|t| matches!(t, Token::Punctuation(c) if *c == char))
            .is_some()
    }

    fn cause(&mut self, otherwise: &'static str) -> &'static str {
        match self.0.peek() {
            Some(Token::Word(w)) => match w.to_ascii_lowercase().as_str() {
                "as" => "alias",
                "join" | "inner" | "left" | "right" | "outer" | "cross" | "full" => "join",
                "where" => "filter",
                "group" => "group",
                "having" => "having",
                "distinct" | "distinctrow" => "distinct",
                "top" => "top",
                "in" => "externalSource",
                "into" => "action",
                "union" | "intersect" | "except" => "setOperation",
                "parameters" => "parameter",
                _ => otherwise,
            },
            Some(Token::Punctuation('!')) => "controlReference",
            Some(
                Token::Literal
                | Token::Number
                | Token::Punctuation('(' | '+' | '-' | '&' | '/' | '*' | '#' | '\\'),
            ) => "expression",
            _ => otherwise,
        }
    }

    fn name(&mut self) -> Parsed<&'a str> {
        const RESERVED: &str = "select from as order by asc desc join inner left right outer cross full on where group having distinct distinctrow top percent all in into union intersect except parameters null true false yes no and or not is like between exists any some on off date time now user current_user current_timestamp value values table pivot transform select update insert delete create drop alter set with";
        match self.0.peek() {
            Some(Token::Bracketed(_)) => {}
            Some(Token::Word(w))
                if w.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && !RESERVED
                        .split_ascii_whitespace()
                        .any(|r| w.eq_ignore_ascii_case(r)) => {}
            _ => return Err(self.cause("identifier")),
        }
        match self.0.next() {
            Some(Token::Bracketed(w) | Token::Word(w)) => Ok(w),
            _ => Err("identifier"),
        }
    }

    fn item(&mut self, star: bool) -> Parsed<Item<'a>> {
        if star && self.punct('*') {
            return Ok(Item::Star(None));
        }
        let first = self.name()?;
        if !self.punct('.') {
            return Ok(Item::Field(Field(None, first)));
        }
        if star && self.punct('*') {
            return Ok(Item::Star(Some(first)));
        }
        Ok(Item::Field(Field(Some(first), self.name()?)))
    }

    fn list<T>(&mut self, mut element: impl FnMut(&mut Self) -> Parsed<T>) -> Parsed<Vec<T>> {
        let mut items = vec![element(self)?];
        while self.punct(',') {
            if items.len() == 255 {
                return Err("limit");
            }
            items.push(element(self)?);
        }
        Ok(items)
    }

    fn order(&mut self) -> Parsed<Vec<Order<'a>>> {
        self.list(|p| {
            let Item::Field(field) = p.item(false)? else {
                return Err("orderByUnsupported");
            };
            let desc = !p.word("asc") && p.word("desc");
            Ok(Order(field, desc))
        })
    }
}

pub(crate) fn parse<'a>(budget: &Budget, text: &'a str) -> Parsed<Select<'a>> {
    let mut p = Parser::new(budget, text)?;
    if !p.word("select") {
        return Err(p.cause("statement"));
    }
    let items = p.list(|p| p.item(true))?;
    if !p.word("from") {
        return Err(p.cause("projection"));
    }
    let table = p.name()?;
    if p.punct('.') {
        return Err("externalSource");
    }
    let order = if p.word("order") {
        if !p.word("by") {
            return Err("orderByUnsupported");
        }
        p.order()?
    } else {
        if p.0
            .peek()
            .is_some_and(|t| matches!(t, Token::Punctuation(',')))
        {
            return Err("join");
        }
        Vec::new()
    };
    p.punct(';');
    if p.0.peek().is_some() {
        return Err(p.cause(if order.is_empty() {
            "clause"
        } else {
            "orderByUnsupported"
        }));
    }
    Ok(Select {
        items,
        table,
        order,
    })
}

pub(crate) fn saved_order<'a>(budget: &Budget, text: &'a str) -> Parsed<Vec<Order<'a>>> {
    let mut p = Parser::new(budget, text)?;
    let order = p.order()?;
    if p.0.peek().is_some() {
        Err("orderByUnsupported")
    } else {
        Ok(order)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_budget_exhaustion_is_not_malformed_syntax() {
        assert_eq!(
            parse(&Budget::new(1024, 1), "SELECT X FROM T"),
            Err("limit")
        );
        let ample = Budget::new(1024, 32);
        assert!(parse(&ample, "SELECT X FROM T").is_ok());
        assert_eq!(parse(&ample, "SELECT [X FROM T"), Err("token"));
    }

    #[test]
    fn projection_consumes_the_statement_and_never_treats_keywords_as_fields() {
        let budget = Budget::new(1_000_000, 1_000_000);
        assert_eq!(
            parse(
                &budget,
                " SELECT T.[Null], [T].* FROM [T] ORDER BY T.[Null] DESC; "
            ),
            Ok(Select {
                items: vec![Item::Field(Field(Some("T"), "Null")), Item::Star(Some("T"))],
                table: "T",
                order: vec![Order(Field(Some("T"), "Null"), true)]
            })
        );
        for (refused, cause) in [
            ("X FROM T", "statement"),
            ("SELECT `X` FROM T", "identifier"),
            ("SELECT 1X FROM T", "identifier"),
            ("SELECT [Forms]![F] FROM T", "controlReference"),
            ("SELECT X FROM D.T", "externalSource"),
            ("SELECT TOP FROM T", "top"),
            ("SELECT Null FROM T", "identifier"),
            ("SELECT X AS Y FROM T", "alias"),
            ("SELECT X FROM T T2", "clause"),
            ("SELECT X FROM T; DROP TABLE T", "clause"),
            ("SELECT X FROM T ORDER BY 1", "expression"),
            ("SELECT X FROM T;;", "clause"),
            ("SELECT X/*x*/ FROM T", "expression"),
            ("SELECT DISTINCT X FROM T", "distinct"),
            ("SELECT X FROM T WHERE X", "filter"),
            ("SELECT X FROM T GROUP BY X", "group"),
            ("SELECT X FROM T HAVING X", "having"),
            ("SELECT X FROM T LEFT JOIN U ON T.X = U.X", "join"),
            ("SELECT X FROM T,U", "join"),
            ("SELECT X FROM T UNION SELECT X FROM U", "setOperation"),
            ("SELECT X INTO U FROM T", "action"),
            ("SELECT X FROM T IN 'file'", "externalSource"),
            ("SELECT X FROM T ORDER", "orderByUnsupported"),
        ] {
            assert_eq!(parse(&budget, refused), Err(cause), "{refused}");
        }
    }

    #[test]
    fn token_limit_precedes_grammar() {
        let tokens = |n| format!("SELECT X FROM T{}", ";".repeat(n));
        let budget = Budget::new(1_000_000, 1_000_000);
        assert_eq!(parse(&budget, &tokens(4092)), Err("clause"));
        assert_eq!(parse(&budget, &tokens(4093)), Err("limit"));
    }

    #[test]
    fn projection_and_sort_lists_refuse_the_256th_item() {
        let budget = Budget::new(1_000_000, 1_000_000);
        let list = |n| "X,".repeat(n) + "X";
        assert_eq!(
            parse(&budget, &format!("SELECT {} FROM T", list(254)))
                .unwrap()
                .items
                .len(),
            255
        );
        assert_eq!(
            parse(&budget, &format!("SELECT {} FROM T", list(255))),
            Err("limit")
        );
        assert_eq!(
            parse(&budget, &format!("SELECT X FROM T ORDER BY {}", list(254)))
                .unwrap()
                .order
                .len(),
            255
        );
        assert_eq!(
            parse(&budget, &format!("SELECT X FROM T ORDER BY {}", list(255))),
            Err("limit")
        );
    }
}
