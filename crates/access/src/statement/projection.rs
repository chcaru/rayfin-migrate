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
    Alias(Field<'a>, &'a str),
    Star(Option<&'a str>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Order<'a>(pub Field<'a>, pub bool);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Select<'a> {
    pub items: Vec<Item<'a>>,
    pub table: &'a str,
    pub join: Option<Inner<'a>>,
    pub order: Vec<Order<'a>>,
}

type Parsed<T> = Result<T, &'static str>;
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Inner<'a> {
    pub tables: Vec<&'a str>,
    pub edges: Vec<[Field<'a>; 2]>,
}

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

    fn predicate(&mut self) -> Parsed<[Field<'a>; 2]> {
        if !self.word("on") {
            return Err(self.cause("clause"));
        }
        let enclosed = self.punct('(');
        let key = |p: &mut Self| match p.item(false) {
            Ok(Item::Field(f @ Field(Some(_), _))) => Ok(f),
            _ => Err("joinPredicate"),
        };
        let left = key(self)?;
        if !self.punct('=') {
            return Err("joinPredicate");
        }
        let other = key(self)?;
        if (enclosed && !self.punct(')'))
            || self.word("and")
            || self.word("or")
            || matches!(self.0.peek(), Some(Token::Punctuation(c)) if !matches!(c, ')' | ';' | ','))
        {
            return Err("joinPredicate");
        }
        Ok([left, other])
    }

    fn relation(&mut self, tree: &mut Inner<'a>, depth: usize, group: bool) -> Parsed<()> {
        let start = tree.tables.len();
        self.operand(tree, depth)?;
        if !self.word("inner") {
            return if group {
                Err(self.cause("expression"))
            } else {
                Ok(())
            };
        }
        if !self.word("join") {
            return Err("join");
        }
        let mid = tree.tables.len();
        self.operand(tree, depth)?;
        let keys = self.predicate()?;
        let side = |k: &Field<'_>, range: &[&str]| {
            k.0.is_some_and(|q| range.iter().any(|name| q.eq_ignore_ascii_case(name)))
        };
        let (left, right) = tree.tables[start..].split_at(mid - start);
        if !(side(&keys[0], left) && side(&keys[1], right)
            || side(&keys[1], left) && side(&keys[0], right))
        {
            return Err("joinPredicate");
        }
        tree.edges.push(keys);
        Ok(())
    }

    fn operand(&mut self, tree: &mut Inner<'a>, depth: usize) -> Parsed<()> {
        if self.punct('(') {
            if matches!(self.0.peek(), Some(Token::Word(w)) if w.eq_ignore_ascii_case("select")) {
                return Err("expression");
            }
            if depth == 4 {
                return Err("joinLimit");
            }
            self.relation(tree, depth + 1, true)?;
            return self
                .punct(')')
                .then_some(())
                .ok_or_else(|| self.cause("expression"));
        }
        let table = self.name()?;
        if self.punct('.') {
            return Err("externalSource");
        }
        if tree.tables.len() == 5 {
            return Err("joinLimit");
        }
        if tree
            .tables
            .iter()
            .any(|name| table.eq_ignore_ascii_case(name))
        {
            return Err("joinSelf");
        }
        tree.tables.push(table);
        Ok(())
    }
}

pub(crate) enum FirstPass<'a> {
    Select(Select<'a>),
    Extend(&'static str),
}

pub(crate) fn parse_first<'a>(budget: &Budget, text: &'a str) -> Parsed<FirstPass<'a>> {
    let mut p = Parser::new(budget, text)?;
    let mut opening = false;
    let why = match legacy(&mut p, &mut opening) {
        Ok(select) => return Ok(FirstPass::Select(select)),
        Err(why) => why,
    };
    if !opening {
        return Err(why);
    }
    if why != "join" {
        let mut inner = false;
        let mut source = p.0.take_while(|t| match t {
            Token::Punctuation(';') => false,
            Token::Word(w) => !["select", "where", "order", "group", "union"]
                .iter()
                .any(|k| w.eq_ignore_ascii_case(k)),
            _ => true,
        });
        if !source.any(|token| {
            let pair = inner && matches!(token, Token::Word(w) if w.eq_ignore_ascii_case("join"));
            inner = matches!(token, Token::Word(w) if w.eq_ignore_ascii_case("inner"));
            pair
        }) {
            return Err(why);
        }
    }
    Ok(FirstPass::Extend(why))
}

pub(crate) fn parse_extension<'a>(
    budget: &Budget,
    text: &'a str,
    legacy_cause: &'static str,
) -> Parsed<Select<'a>> {
    let mut p = Parser::new(budget, text)?;
    p.word("select");
    let items = p.list(|p| match p.item(true)? {
        Item::Field(f) if p.word("as") => Ok(Item::Alias(f, p.name()?)),
        item => Ok(item),
    })?;
    if !p.word("from") {
        return Err(p.cause("projection"));
    }
    let mut tree = Inner {
        tables: Vec::new(),
        edges: Vec::new(),
    };
    p.relation(&mut tree, 0, false).map_err(|why| {
        if tree.edges.is_empty()
            && legacy_cause == "expression"
            && matches!(
                why,
                "expression" | "identifier" | "externalSource" | "alias" | "join"
            )
        {
            "expression"
        } else {
            why
        }
    })?;
    if tree.edges.is_empty() {
        return Err(legacy_cause);
    }
    let order = finish(&mut p)?;
    Ok(Select {
        items,
        table: tree.tables[0],
        join: Some(tree),
        order,
    })
}

#[cfg(test)]
pub(crate) fn parse<'a>(budget: &Budget, text: &'a str) -> Parsed<Select<'a>> {
    match parse_first(budget, text)? {
        FirstPass::Select(select) => Ok(select),
        FirstPass::Extend(why) => parse_extension(budget, text, why),
    }
}

fn legacy<'a>(p: &mut Parser<'a>, opening: &mut bool) -> Parsed<Select<'a>> {
    if !p.word("select") {
        return Err(p.cause("statement"));
    }
    let items = p.list(|p| p.item(true))?;
    if !p.word("from") {
        *opening = matches!(items.last(), Some(Item::Field(_))) && p.cause("") == "alias";
        return Err(p.cause("projection"));
    }
    let enclosed = p.punct('(');
    let source_error = |why| if enclosed { "expression" } else { why };
    *opening = enclosed && matches!(p.0.peek(), Some(Token::Punctuation('(')));
    let table = p.name().map_err(source_error)?;
    if p.punct('.') {
        return Err(source_error("externalSource"));
    }
    let join = if p.word("inner") {
        if !p.word("join") {
            return Err("join");
        }
        *opening = matches!(p.0.peek(), Some(Token::Punctuation('(')));
        let right = p.name()?;
        if p.punct('.') {
            return Err("externalSource");
        }
        Some(Inner {
            tables: vec![table, right],
            edges: vec![p.predicate()?],
        })
    } else {
        if enclosed {
            return Err("expression");
        }
        None
    };
    if enclosed && !p.punct(')') {
        return Err(p.cause("joinPredicate"));
    }
    if join.is_some() && p.word("inner") {
        *opening = p.word("join");
        return Err("join");
    }
    let order = finish(p)?;
    Ok(Select {
        items,
        table,
        join,
        order,
    })
}

fn finish<'a>(p: &mut Parser<'a>) -> Parsed<Vec<Order<'a>>> {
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
    Ok(order)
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
                join: None,
                order: vec![Order(Field(Some("T"), "Null"), true)]
            })
        );
        for (refused, cause) in [
            ("X FROM T", "statement"),
            ("SELECT `X` FROM T", "identifier"),
            ("SELECT 1X FROM T", "identifier"),
            ("SELECT [Forms]![F] FROM T", "controlReference"),
            ("SELECT X FROM D.T", "externalSource"),
            ("SELECT X FROM (SELECT X FROM T) AS A", "expression"),
            ("SELECT X FROM (D.T)", "expression"),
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
            ("SELECT X FROM T INNER JOIN U ON X=U.X", "joinPredicate"),
            ("SELECT X FROM T INNER JOIN U ON T.X<>U.X", "joinPredicate"),
            ("SELECT X FROM T INNER JOIN U ON T.X=U.X+1", "joinPredicate"),
            ("SELECT X FROM T UNION SELECT X FROM U", "setOperation"),
            ("SELECT X INTO U FROM T", "action"),
            ("SELECT X FROM T IN 'file'", "externalSource"),
            ("SELECT X FROM T ORDER", "orderByUnsupported"),
        ] {
            assert_eq!(parse(&budget, refused), Err(cause), "{refused}");
        }
    }

    #[test]
    fn join_grammar_keeps_one_qualified_inner_equality() {
        let budget = Budget::new(1_000_000, 1_000_000);
        for (tail, cause) in [
            ("T INNER JOIN U ON X=U.X", "joinPredicate"),
            ("T INNER JOIN U ON T.X<>U.X", "joinPredicate"),
            ("T INNER JOIN U ON T.X=U.X+1", "joinPredicate"),
            ("T INNER JOIN U ON Abs(T.X)=U.X", "joinPredicate"),
            ("T INNER JOIN U ON T.X=U.X AND T.Y=U.Y", "joinPredicate"),
            ("T INNER JOIN U ON T.X=U.X OR T.Y=U.Y", "joinPredicate"),
            ("T INNER JOIN U", "clause"),
            ("T INNER JOIN U ON T.X=U.X, V", "join"),
            ("T INNER JOIN U ON T.X=U.X INNER JOIN V ON U.X=V.X", "join"),
            ("T LEFT JOIN U ON T.X=U.X", "join"),
            ("T RIGHT JOIN U ON T.X=U.X", "join"),
            ("T FULL JOIN U ON T.X=U.X", "join"),
            ("T CROSS JOIN U", "join"),
            ("T, U", "join"),
            ("T AS L INNER JOIN U ON L.X=U.X", "alias"),
            ("T INNER JOIN U R ON T.X=R.X", "clause"),
            ("(T AS L INNER JOIN U ON L.X=U.X)", "expression"),
            ("(T LEFT JOIN U ON T.X=U.X)", "expression"),
            ("(T, U)", "expression"),
            (
                "T INNER JOIN (U LEFT JOIN V ON U.X=V.X) ON T.X=U.X",
                "expression",
            ),
            ("((T INNER JOIN U ON T.X=U.X))", "expression"),
        ] {
            assert_eq!(
                parse(&budget, &format!("SELECT T.X FROM {tail}")),
                Err(cause),
                "{tail}"
            );
        }
        for head in ["DISTINCT", "DISTINCTROW"] {
            assert_eq!(
                parse(
                    &budget,
                    &format!("SELECT {head} T.X FROM T INNER JOIN U ON T.X=U.X")
                ),
                Err("distinct")
            );
        }
        for (tail, tables, edges) in [
            (
                "T INNER JOIN U ON T.X=U.X",
                &["T", "U"][..],
                &[["T", "U"]][..],
            ),
            (
                "(T INNER JOIN U ON T.X=U.X) INNER JOIN V ON U.X=V.X",
                &["T", "U", "V"][..],
                &[["T", "U"], ["U", "V"]][..],
            ),
            (
                "T INNER JOIN (U INNER JOIN V ON U.X=V.X) ON T.X=U.X",
                &["T", "U", "V"][..],
                &[["U", "V"], ["T", "U"]][..],
            ),
            (
                "(T INNER JOIN U ON T.X=U.X) INNER JOIN (V INNER JOIN W ON V.X=W.X) ON W.X=U.X",
                &["T", "U", "V", "W"],
                &[["T", "U"], ["V", "W"], ["W", "U"]],
            ),
        ] {
            let sql = format!("SELECT T.X AS [Named] FROM {tail}");
            let ast = parse(&budget, &sql).unwrap();
            let join = ast.join.unwrap();
            assert_eq!(join.tables, tables);
            assert_eq!(
                join.edges,
                edges
                    .iter()
                    .map(|[a, b]| [Field(Some(a), "X"), Field(Some(b), "X")])
                    .collect::<Vec<_>>(),
            );
            assert_eq!(ast.items, [Item::Alias(Field(Some("T"), "X"), "Named")]);
        }
        for (sql, cause) in [
            (
                "SELECT T.X AS Y, (SELECT Max(U.Z) FROM U INNER JOIN V ON U.K=V.K) AS M FROM T",
                "alias",
            ),
            ("SELECT X AS Y, X+1 AS Z FROM T", "alias"),
            ("SELECT X AS Y FROM D.T", "alias"),
            (
                "SELECT T.X FROM ((T INNER JOIN U ON T.X=U.X) INNER JOIN (SELECT A.X FROM A) AS D ON D.X=U.X)",
                "expression",
            ),
            (
                "SELECT T.X FROM (T INNER JOIN U ON T.X=U.X) INNER JOIN (SELECT A.X FROM A) AS D ON D.X=U.X",
                "expression",
            ),
            (
                "SELECT T.X AS Y FROM T INNER JOIN (SELECT A.X FROM A) AS D ON T.X=D.X",
                "expression",
            ),
            (
                "SELECT T.X FROM ((T LEFT JOIN U ON T.X=U.X) INNER JOIN V ON U.X=V.X)",
                "expression",
            ),
            (
                "SELECT T.X FROM ((T AS L INNER JOIN U ON L.X=U.X) INNER JOIN V ON U.X=V.X)",
                "expression",
            ),
            (
                "SELECT T.X FROM ((D.T INNER JOIN U ON T.X=U.X) INNER JOIN V ON U.X=V.X)",
                "expression",
            ),
            (
                "SELECT T.X AS A, T.* AS B FROM (T INNER JOIN U ON T.X=U.X) INNER JOIN V ON U.X=V.X",
                "alias",
            ),
            (
                "SELECT T.X FROM (T INNER JOIN U ON T.X=U.X) INNER JOIN V ON U.X=V.X WHERE V.X=1",
                "filter",
            ),
            (
                "SELECT T.X FROM (T INNER JOIN U ON T.X=U.X) INNER JOIN V ON T.X=U.X",
                "joinPredicate",
            ),
            (
                "SELECT T.X FROM T INNER JOIN (U INNER JOIN V ON T.X=V.X) ON T.X=U.X",
                "joinPredicate",
            ),
            (
                "SELECT T.X AS Named FROM T INNER JOIN T ON T.X=T.Y",
                "joinSelf",
            ),
            (
                "SELECT T.X AS Named FROM T INNER JOIN U ON T.X=U.X AND T.Y=U.Y",
                "joinPredicate",
            ),
            (
                "SELECT T.X AS Named FROM T INNER JOIN U ON T.X=U.X OR T.Y=U.Y",
                "joinPredicate",
            ),
            (
                "SELECT T.X FROM ((((T INNER JOIN U ON T.X=U.X) INNER JOIN V ON U.X=V.X) INNER JOIN W ON V.X=W.X) INNER JOIN Y ON W.X=Y.X) INNER JOIN Z ON Y.X=Z.X",
                "joinLimit",
            ),
        ] {
            assert_eq!(parse(&budget, sql), Err(cause), "{sql}");
        }
    }

    #[test]
    fn opened_tree_refuses_an_outer_join_a_source_alias_and_a_repeated_third_table() {
        let cases = [
            (
                "SELECT A.X FROM (A INNER JOIN B ON A.X=B.X) INNER JOIN (C LEFT JOIN D ON C.X=D.X) ON B.X=C.X",
                "join",
            ),
            (
                "SELECT A.X FROM (A INNER JOIN B ON A.X=B.X) INNER JOIN (C AS T INNER JOIN D ON T.X=D.X) ON B.X=T.X",
                "alias",
            ),
            (
                "SELECT A.X FROM (A INNER JOIN B ON A.X=B.X) INNER JOIN [a] ON B.X=a.X",
                "joinSelf",
            ),
        ];
        for (sql, cause) in cases {
            assert!(matches!(
                parse_first(&Budget::new(1 << 20, 1 << 20), sql),
                Ok(FirstPass::Extend("join"))
            ));
            assert_eq!(
                parse(&Budget::new(1 << 20, 1 << 20), sql),
                Err(cause),
                "{sql}"
            );
        }
    }

    #[test]
    fn opened_tree_includes_four_grouping_levels_but_not_five() {
        let four = "((((A INNER JOIN B ON A.X=B.X) INNER JOIN C ON B.X=C.X) INNER JOIN D ON C.X=D.X) INNER JOIN E ON D.X=E.X)";
        let sql = format!("SELECT A.X FROM {four}");
        let budget = Budget::new(1 << 20, 1 << 20);
        assert_eq!(
            parse(&budget, &sql).unwrap().join.unwrap().tables,
            ["A", "B", "C", "D", "E"]
        );
        assert_eq!(
            parse(&budget, &format!("SELECT A.X FROM ({four})")),
            Err("joinLimit")
        );
    }

    #[test]
    fn the_extension_spends_the_callers_shared_parse_allowance() {
        let sql = "SELECT A.X AS Label FROM (A INNER JOIN B ON A.X=B.X) INNER JOIN C ON B.X=C.X";
        let legacy = Budget::new(1 << 20, 1 << 20);
        let Ok(FirstPass::Extend(why)) = parse_first(&legacy, sql) else {
            panic!("expected an explicit alias opening");
        };
        let measured = Budget::new(1 << 20, 1 << 20);
        assert!(parse_extension(&measured, sql, why).is_ok());
        let used = measured.used();
        let shared = Budget::new(used.bytes * 2, used.steps * 2 - 1);
        assert!(parse_extension(&shared, sql, why).is_ok());
        assert_eq!(parse_extension(&shared, sql, why), Err("limit"));
        assert!(matches!(
            parse_first(&legacy, "SELECT X AS Label FROM A"),
            Err("alias")
        ));
        assert!(matches!(
            parse_first(&legacy, "SELECT X FROM A"),
            Ok(FirstPass::Select(_))
        ));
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
