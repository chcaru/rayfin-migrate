//! Recognises external sources in Access statements without inspecting string literals.

use crate::inventory::ExternalSource;
use rfm_bounded::budget::{Budget, Spent};

mod names;
pub(crate) mod projection;
pub(crate) use names::{
    ExpressionClause, ExpressionFailure, ExpressionProblem, expression_problem,
    select_equality_filter, select_problem, sql_text_call_problem,
};

enum Token<'a> {
    Literal,
    Bracketed(&'a str),
    Word(&'a str),
    Number,
    Punctuation(char),
}

enum TokenError {
    Unclosed,
    Budget(Spent),
}

fn token<'a>(budget: &Budget, text: &'a str) -> Result<Option<(Token<'a>, &'a str)>, TokenError> {
    let text = text.trim_start();
    let Some(c) = text.chars().next() else {
        return Ok(None);
    };
    let rest = &text[c.len_utf8()..];
    match c {
        '\'' | '"' => {
            let mut tail = rest;
            loop {
                let (_, after) = tail.split_once(c).ok_or(TokenError::Unclosed)?;
                if let Some(after_doubled) = after.strip_prefix(c) {
                    budget.step(1).map_err(TokenError::Budget)?;
                    tail = after_doubled;
                } else {
                    return Ok(Some((Token::Literal, after)));
                }
            }
        }
        '[' | '`' => rest
            .split_once(if c == '[' { ']' } else { c })
            .map(|(name, tail)| Some((Token::Bracketed(name), tail)))
            .ok_or(TokenError::Unclosed),
        c if word_char(c) => {
            let end = text.find(|c| !word_char(c)).unwrap_or(text.len());
            let (word, tail) = text.split_at(end);
            budget.work(word.len()).map_err(TokenError::Budget)?;
            let token = if word.bytes().all(|b| b.is_ascii_digit()) {
                Token::Number
            } else {
                Token::Word(word)
            };
            Ok(Some((token, tail)))
        }
        _ => Ok(Some((Token::Punctuation(c), rest))),
    }
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn has_token_pair<'a>(
    budget: &Budget,
    mut text: &'a str,
    matches_pair: impl Fn(&Token<'a>, &Token<'a>) -> bool,
) -> Result<bool, Spent> {
    budget.work(text.len())?;
    let mut previous = None;
    loop {
        budget.step(1)?;
        let (current, tail) = match token(budget, text) {
            Ok(Some(pair)) => pair,
            Ok(None) | Err(TokenError::Unclosed) => return Ok(false),
            Err(TokenError::Budget(spent)) => return Err(spent),
        };
        if previous
            .as_ref()
            .is_some_and(|prior| matches_pair(prior, &current))
        {
            return Ok(true);
        }
        previous = Some(current);
        text = tail;
    }
}

pub(crate) fn has_subquery(budget: &Budget, text: &str) -> Result<bool, Spent> {
    has_token_pair(budget, text, |prior, current| {
        matches!((prior, current), (Token::Punctuation('('), Token::Word(word))
            if word.eq_ignore_ascii_case("SELECT"))
            || matches!((prior, current), (Token::Word(word), Token::Punctuation('('))
                if word.eq_ignore_ascii_case("EXISTS"))
    })
}

pub(crate) fn has_form_reference(budget: &Budget, text: &str) -> Result<bool, Spent> {
    has_token_pair(budget, text, |prior, current| {
        matches!(
            (prior, current),
            (Token::Word(name) | Token::Bracketed(name), Token::Punctuation('!' | '.' | '('))
                if ["Forms", "Screen", "Reports", "TempVars"]
                    .iter()
                    .any(|prefix| name.eq_ignore_ascii_case(prefix))
        )
    })
}

pub(crate) fn fixed_crosstab_headings(budget: &Budget, mut text: &str) -> Result<bool, Spent> {
    #[derive(Clone, Copy)]
    enum Heading {
        Search,
        Value,
        Separator,
        Close,
        End,
    }
    budget.work(text.len())?;
    let mut state = Heading::Search;
    let mut depth = 0_i32;
    let mut pivot = false;
    let mut after_in = false;
    loop {
        budget.step(1)?;
        let (current, tail) = match token(budget, text) {
            Ok(Some(pair)) => pair,
            Ok(None) => return Ok(matches!(state, Heading::Close | Heading::End)),
            Err(TokenError::Unclosed) => return Ok(false),
            Err(TokenError::Budget(spent)) => return Err(spent),
        };
        state = match (state, &current) {
            (Heading::Search, Token::Word(word))
                if depth == 0 && word.eq_ignore_ascii_case("PIVOT") =>
            {
                pivot = true;
                Heading::Search
            }
            (Heading::Search, Token::Punctuation('(')) if depth == 0 && pivot && after_in => {
                Heading::Value
            }
            (Heading::Search, _) => Heading::Search,
            (
                Heading::Value,
                Token::Word(_) | Token::Number | Token::Literal | Token::Bracketed(_),
            ) => Heading::Separator,
            (Heading::Separator, Token::Punctuation(',')) => Heading::Value,
            (Heading::Separator, Token::Punctuation(')')) => Heading::Close,
            (Heading::Close, Token::Punctuation(';')) => Heading::End,
            _ => return Ok(false),
        };
        match current {
            Token::Punctuation('(') => depth += 1,
            Token::Punctuation(')') => depth -= 1,
            _ => {}
        }
        after_in = matches!(current, Token::Word(word) if word.eq_ignore_ascii_case("IN"));
        text = tail;
    }
}

const MAX_PARENTHESES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TablePosition {
    Table,
    Into,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClauseToken {
    Start(TablePosition),
    End,
    Index,
    On,
    Name,
    Other,
    Open,
    Close,
    Comma,
    Dot,
}

impl ClauseToken {
    fn of(token: &Token<'_>, previous: Option<&Token<'_>>) -> Self {
        match token {
            Token::Word(word) => {
                let one_of = |words: &[&str]| words.iter().any(|w| word.eq_ignore_ascii_case(w));
                let follows = |words: &[&str]| matches!(previous, Some(Token::Word(last)) if words.iter().any(|w| last.eq_ignore_ascii_case(w)));
                let starts_table = word.eq_ignore_ascii_case("TABLE")
                    && (matches!(previous, None | Some(Token::Punctuation(';')))
                        || follows(&["CREATE", "ALTER", "DROP", "UNION", "ALL"]));
                if word.eq_ignore_ascii_case("INTO") {
                    Self::Start(TablePosition::Into)
                } else if starts_table || one_of(&["FROM", "JOIN", "UPDATE"]) {
                    Self::Start(TablePosition::Table)
                } else if word.eq_ignore_ascii_case("INDEX")
                    && follows(&["CREATE", "UNIQUE", "DROP"])
                {
                    Self::Index
                } else if word.eq_ignore_ascii_case("ON") {
                    Self::On
                } else if one_of(&[
                    "WHERE", "GROUP", "ORDER", "HAVING", "UNION", "SET", "VALUES", "SELECT",
                    "PIVOT",
                ]) {
                    Self::End
                } else if one_of(&["INNER", "LEFT", "RIGHT", "OUTER", "AS"]) {
                    Self::Other
                } else {
                    Self::Name
                }
            }
            Token::Bracketed(_) => Self::Name,
            Token::Punctuation(';') => Self::End,
            Token::Punctuation('(') => Self::Open,
            Token::Punctuation(')') => Self::Close,
            Token::Punctuation(',') => Self::Comma,
            Token::Punctuation('.') => Self::Dot,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Group {
    #[default]
    Empty,
    Name,
    Other,
}

#[derive(Clone, Copy, Default)]
struct Level {
    in_clause: bool,
    expecting: Option<TablePosition>,
    index_on: bool,
    group: Group,
}

pub(crate) fn external_source(budget: &Budget, text: &str) -> Result<ExternalSource, Spent> {
    scan_sources(budget, text, None::<fn(&str) -> Result<(), Spent>>)
}

pub(crate) fn select_inputs<'a>(
    budget: &Budget,
    text: &'a str,
    visit: impl FnMut(&'a str) -> Result<(), Spent>,
) -> Result<ExternalSource, Spent> {
    budget.work(text.len())?;
    if !text
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("SELECT"))
    {
        return Ok(ExternalSource::Undecided);
    }
    scan_sources(budget, text, Some(visit))
}

fn scan_sources<'a>(
    budget: &Budget,
    mut text: &'a str,
    mut visit: Option<impl FnMut(&'a str) -> Result<(), Spent>>,
) -> Result<ExternalSource, Spent> {
    budget.work(text.len())?;
    let mut previous = None;
    let mut source = ExternalSource::Local;
    let mut level = Level::default();
    let mut parents = [level; MAX_PARENTHESES];
    let mut depth = 0;
    let mut table_name = false;
    let mut single_name_group = None;
    // IN followed by a literal or bracketed name is a source; IN (...) is not.
    // Outside table positions, a qualified bracket still needs a connection or path.
    // A certain external source needs no further evidence; a doubt might be resolved by one.
    loop {
        budget.step(1)?;
        let (current, tail) = match token(budget, text) {
            Ok(Some(pair)) => pair,
            Ok(None) => break,
            Err(TokenError::Unclosed) => return Ok(ExternalSource::Undecided),
            Err(TokenError::Budget(spent)) => return Err(spent),
        };
        match (&previous, &current) {
            (Some(Token::Word(word)), Token::Literal | Token::Bracketed(_))
                if word.eq_ignore_ascii_case("IN") =>
            {
                return Ok(ExternalSource::External);
            }
            (Some(Token::Bracketed(name)), Token::Punctuation('.')) => {
                budget.work(name.len())?;
                if is_path(name)
                    || name
                        .split_once(';')
                        .is_some_and(|(_, rest)| rest.contains('='))
                {
                    return Ok(ExternalSource::External);
                } else if name.contains(';') {
                    source = ExternalSource::Undecided;
                }
            }
            _ => {}
        }

        let clause = ClauseToken::of(&current, previous.as_ref());
        if visit.is_some() && clause == ClauseToken::Start(TablePosition::Into) {
            return Ok(ExternalSource::Undecided);
        }
        if visit.is_some()
            && table_name
            && matches!(current, Token::Word(word) if word.eq_ignore_ascii_case("IN"))
        {
            return Ok(ExternalSource::External);
        }
        if visit.is_some()
            && level.expecting.is_some()
            && !matches!(clause, ClauseToken::Name | ClauseToken::Open)
            && !(matches!(previous, Some(Token::Punctuation('(')))
                && matches!(current, Token::Word(word) if word.eq_ignore_ascii_case("SELECT")))
        {
            return Ok(ExternalSource::Undecided);
        }
        if table_name && clause == ClauseToken::Dot {
            return Ok(ExternalSource::External);
        }
        if let Some(position) = single_name_group.take()
            && clause == ClauseToken::Name
        {
            if position == TablePosition::Into {
                return Ok(ExternalSource::External);
            }
            source = ExternalSource::Undecided;
        }
        table_name = false;
        if clause != ClauseToken::Close {
            level.group = match (level.group, clause) {
                (Group::Empty, ClauseToken::Name) => Group::Name,
                _ => Group::Other,
            };
        }
        match clause {
            ClauseToken::Start(position) => {
                level.in_clause = true;
                level.expecting = Some(position);
                level.index_on = false;
            }
            ClauseToken::End => {
                level.in_clause = false;
                level.expecting = None;
                level.index_on = false;
            }
            ClauseToken::Index => level.index_on = true,
            ClauseToken::On => {
                if std::mem::take(&mut level.index_on) {
                    level.in_clause = true;
                    level.expecting = Some(TablePosition::Table);
                } else {
                    level.expecting = None;
                }
            }
            ClauseToken::Comma if level.in_clause => level.expecting = Some(TablePosition::Table),
            ClauseToken::Open => {
                let Some(parent) = parents.get_mut(depth) else {
                    return Ok(ExternalSource::Undecided);
                };
                *parent = level;
                depth += 1;
                let expecting = level.expecting.map(|_| TablePosition::Table);
                level = Level {
                    in_clause: expecting.is_some(),
                    expecting,
                    ..Level::default()
                };
            }
            ClauseToken::Close => {
                if depth > 0 {
                    depth -= 1;
                    let only_name = matches!(level.group, Group::Name);
                    level = parents[depth];
                    if only_name {
                        single_name_group = level.expecting;
                    }
                }
                level.expecting = None;
            }
            ClauseToken::Name if level.expecting.is_some() => {
                if let Some(visit) = visit.as_mut()
                    && let Token::Word(name) | Token::Bracketed(name) = &current
                {
                    visit(name)?;
                }
                table_name = true;
                level.expecting = None;
            }
            _ => {}
        }
        previous = Some(current);
        text = tail;
    }
    if visit.is_some() && (level.expecting.is_some() || depth != 0) {
        return Ok(ExternalSource::Undecided);
    }
    Ok(source)
}

fn is_path(name: &str) -> bool {
    if matches!(name.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
        || name.starts_with(r"\\")
        || name.starts_with("//")
    {
        return true;
    }
    name.rsplit_once(['\\', '/']).is_some_and(|(_, file)| {
        file.rsplit_once('.').is_some_and(|(stem, extension)| {
            !stem.is_empty()
                && (2..=5).contains(&extension.len())
                && extension.bytes().all(|b| b.is_ascii_alphabetic())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::working::Vec;

    #[test]
    fn token_boundaries_distinguish_sources_from_literals_and_in_lists() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        use ExternalSource::{External, Local, Undecided};
        let cases = [
            (r#"SELECT * FROM T WHERE [Status]="Checked in";"#, Local),
            (
                r#"SELECT [City] & " in " & [Country] FROM Customers;"#,
                Local,
            ),
            (
                r#"SELECT "FROM [ODBC;DSN=X].T IN 'data.accdb'" FROM T"#,
                Local,
            ),
            ("SELECT 'It''s in ''here''' FROM T", Local),
            (r#"SELECT "quoted ""IN 'here'"" text" FROM T"#, Local),
            (
                "WHERE X IN ('new', 'old') OR Y IN (SELECT Id FROM T)",
                Local,
            ),
            ("SELECT [Enter region; use ALL=every region]", Local),
            ("SELECT [Local].Column FROM T", Local),
            ("SELECT [Q:A Log].Entry FROM T", Local),
            ("SELECT [A/B v1.2].Field FROM T", Local),
            ("SELECT * FROM [ODBC;DSN=Invented].T", External),
            ("SELECT * FROM T IN 'data.accdb'", External),
            ("SELECT * FROM T IN '' [ODBC;DSN=Invented]", External),
            ("SELECT * FROM T IN [C:\\data.accdb]", External),
            ("SELECT * FROM [folder/data.accdb].T", External),
            (r"SELECT * FROM [C:\data.accdb].T", External),
            (r"SELECT * FROM [\\machine\share\x.mdb].T", External),
            ("SELECT * FROM [qualifier;prompt].T", External),
            ("SELECT [qualifier;prompt].Column FROM T", Undecided),
            ("SELECT * FROM [unfinished", Undecided),
            ("SELECT * FROM T WHERE X='unfinished", Undecided),
            // The IN source is certain; doubt after it cannot make the statement local.
            (
                "SELECT * FROM T IN 'data.accdb' WHERE X='unfinished",
                External,
            ),
            (
                r"SELECT [Lots; 2019].Qty FROM [Lots; 2019] IN 'C:\archive\stock.accdb';",
                External,
            ),
            (r"SELECT * FROM `C:\x.accdb`.T", External),
            ("SELECT `CrateId` FROM Crate", Local),
            ("SELECT * FROM `T", Undecided),
            ("SELECT * FROM shared.Orders", External),
            ("FROM [archive.accdb].Orders", External),
            ("FROM [archive].Orders", External),
            ("SELECT * INTO archive.T FROM T", External),
            ("SELECT CrateId FROM [shared].Crate;", External),
            ("SELECT CrateId FROM [archive].Crate;", External),
            ("SELECT CrateId FROM [archive.accdb].Crate;", External),
            ("SELECT CrateId FROM [Crate].Crate;", External),
            (
                "SELECT a.CrateId FROM Crate AS a INNER JOIN [shared].Crate AS b ON a.CrateId = b.CrateId;",
                External,
            ),
            (
                "SELECT a.CrateId FROM Crate AS a, [shared].Crate AS b;",
                External,
            ),
            ("SELECT CrateId INTO (archive) T FROM Crate;", External),
            (
                "INSERT INTO (shared) Crate ( CrateId ) VALUES (9);",
                External,
            ),
            ("UPDATE [shared].Crate SET CrateId = CrateId;", External),
            ("DELETE * FROM [shared].Crate WHERE CrateId = 9;", External),
            (
                "SELECT Crate.CrateId FROM Crate WHERE Crate.CrateId > 0",
                Local,
            ),
            ("FROM A INNER JOIN B ON (A.x = B.x) AND (A.y = B.y)", Local),
            ("FROM A INNER JOIN B ON Nz(A.x, B.y) = B.z", Local),
            (
                "FROM (A INNER JOIN B ON A.x = B.x) INNER JOIN C ON B.y = C.y",
                Local,
            ),
            ("FROM (SELECT T.x FROM T) AS s, U", Local),
            ("INSERT INTO T ( a, b ) SELECT U.a, U.b FROM U", Local),
            ("SELECT * INTO T FROM U", Local),
            ("FROM (SELECT T.x FROM T) AS s, shared.U", External),
            ("FROM A JOIN B ON A.x = B.x, shared.U", External),
            ("FROM (shared.Crate)", External),
            ("FROM (archive) T", Undecided),
            ("CREATE TABLE shared.Made (x LONG)", External),
            // Access rejects any word between CREATE and TABLE (ANSI-89 and ANSI-92, 2026-12-19).
            ("CREATE TEMPORARY TABLE shared.Made (x LONG)", Local),
            ("CREATE TABLE [shared].Made (x LONG)", External),
            ("ALTER TABLE shared.Crate ADD COLUMN Extra LONG", External),
            ("DROP TABLE shared.Gone", External),
            ("CREATE INDEX ix ON shared.Crate (CrateId)", External),
            (
                "CREATE UNIQUE INDEX ix ON [shared].Crate (CrateId)",
                External,
            ),
            ("DROP INDEX ix ON shared.Crate", External),
            (
                "SELECT CrateId FROM Crate UNION ALL TABLE shared.Crate",
                External,
            ),
            (
                "TABLE shared.Crate UNION ALL SELECT CrateId FROM Crate",
                External,
            ),
            ("SELECT CrateId FROM Crate; TABLE shared.Crate", External),
            ("CREATE TABLE T (a LONG, b TEXT)", Local),
            ("CREATE INDEX ix ON T (a, b) WITH PRIMARY", Local),
            ("DROP INDEX ix ON T", Local),
            (
                "ALTER TABLE T ADD CONSTRAINT fk FOREIGN KEY (a) REFERENCES U (b)",
                Local,
            ),
            (
                "ALTER TABLE T ADD CONSTRAINT fk FOREIGN KEY (a) REFERENCES shared.U (b)",
                Local,
            ),
            ("SELECT CrateId FROM Crate UNION ALL TABLE Crate", Local),
            (
                "SELECT T.Index, U.y FROM T INNER JOIN U ON T.x = U.x",
                Local,
            ),
            ("SELECT T.Table, U.y FROM T, U", Local),
        ];
        let mismatches: Vec<_> = cases
            .into_iter()
            .filter_map(|(text, expected)| {
                let actual = external_source(&budget, text).unwrap();
                (actual != expected).then_some((text, expected, actual))
            })
            .collect();
        assert!(
            mismatches.is_empty(),
            "classification mismatches: {mismatches:?}"
        );
        for (depth, expected) in [(64, Local), (65, Undecided)] {
            let text = format!("FROM {}T{}", "(".repeat(depth), ")".repeat(depth));
            assert_eq!(external_source(&budget, &text).unwrap(), expected);
        }
    }
}
