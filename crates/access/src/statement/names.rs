use super::{MAX_PARENTHESES, Token, TokenError, has_form_reference, token};
use rfm_bounded::budget::{Budget, Spent};

fn expression_token<'a>(
    budget: &Budget,
    text: &'a str,
) -> Result<Option<(Token<'a>, &'a str)>, TokenError> {
    let text = text.trim_start();
    if let Some(date) = text.strip_prefix('#') {
        return date
            .split_once('#')
            .map(|(_, tail)| Some((Token::Literal, tail)))
            .ok_or(TokenError::Unclosed);
    }
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let whole = digits(text);
    let mut end = whole;
    if let Some(fraction) = text[end..].strip_prefix('.') {
        let fraction_len = digits(fraction);
        if fraction_len > 0 || whole > 0 {
            end += 1 + fraction_len;
        }
    }
    if end > 0 {
        if let Some(exponent) = text[end..].strip_prefix(['e', 'E']) {
            let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            let len = digits(exponent_digits);
            if len > 0 {
                end += 1 + exponent.len() - exponent_digits.len() + len;
            }
        }
        return Ok(Some((Token::Number, &text[end..])));
    }
    let current = token(budget, text)?;
    if let Some((Token::Word(word), tail)) = &current
        && let Some(after) = tail.strip_prefix('$')
        && after.trim_start().starts_with('(')
    {
        return Ok(Some((Token::Word(&text[..word.len() + 1]), after)));
    }
    Ok(current)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    Select,
    Inputs,
    Expression(ExpressionClause),
    Order,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExpressionClause {
    Field,
    Criterion,
    Join,
    Having,
    Group,
    Order,
    Filter,
    Sql,
}

impl ExpressionClause {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::Criterion => "criterion",
            Self::Join => "join",
            Self::Having => "Having",
            Self::Group => "Group By",
            Self::Order => "Order By",
            Self::Filter => "Filter",
            Self::Sql => "SQL",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ExpressionFailure<'a> {
    Syntax,
    Unresolved(&'a str),
    TextCall(&'a str),
    VbaCall(&'a str),
}

#[derive(Clone, Copy)]
pub(crate) struct ExpressionProblem<'a> {
    pub(crate) clause: ExpressionClause,
    pub(crate) failure: ExpressionFailure<'a>,
}

impl Clause {
    fn problem(self, failure: ExpressionFailure<'_>) -> ExpressionProblem<'_> {
        let clause = match self {
            Self::Select => ExpressionClause::Field,
            Self::Order => ExpressionClause::Order,
            Self::Expression(clause) => clause,
            Self::Inputs => ExpressionClause::Sql,
        };
        ExpressionProblem { clause, failure }
    }
}

fn check_expression<'a>(
    budget: &Budget,
    mut text: &'a str,
    clause: Clause,
    resolve: &mut impl FnMut(Option<&str>, Option<&str>) -> Result<bool, Spent>,
    is_vba_call: &mut impl FnMut(&str) -> Result<bool, Spent>,
) -> Result<Option<ExpressionProblem<'a>>, TokenError> {
    let syntax = || Ok(Some(clause.problem(ExpressionFailure::Syntax)));
    while let Some((current, tail)) = expression_token(budget, text)? {
        budget.step(1).map_err(TokenError::Budget)?;
        let start = text.trim_start();
        let unresolved = |after: &str| {
            let spelling = &start[..start.len() - after.len()];
            Ok(Some(
                clause.problem(ExpressionFailure::Unresolved(spelling)),
            ))
        };
        text = tail;
        let name = match current {
            Token::Word(name) => {
                if clause == Clause::Select && name.eq_ignore_ascii_case("AS") {
                    let Some((Token::Word(_) | Token::Bracketed(_), tail)) =
                        expression_token(budget, text)?
                    else {
                        return syntax();
                    };
                    text = tail;
                    continue;
                }
                name
            }
            Token::Bracketed(name) => name,
            Token::Punctuation('.' | '!') => return syntax(),
            _ => continue,
        };
        match expression_token(budget, text)? {
            Some((Token::Punctuation(separator @ ('.' | '!')), tail)) => {
                let Some((field, tail)) = expression_token(budget, tail)? else {
                    return syntax();
                };
                let field = match field {
                    Token::Word(field) | Token::Bracketed(field) => Some(field),
                    Token::Punctuation('*') if separator == '.' => None,
                    _ => return syntax(),
                };
                if tail.trim_start().starts_with('(')
                    && let Some(field) = field
                    && let Some(failure) = call_failure(field, is_vba_call)?
                {
                    return Ok(Some(clause.problem(failure)));
                }
                if !resolve(Some(name), field).map_err(TokenError::Budget)? {
                    return unresolved(tail);
                }
                text = tail;
            }
            Some((Token::Punctuation('('), _)) => {
                if let Some(failure) = call_failure(name, is_vba_call)? {
                    return Ok(Some(clause.problem(failure)));
                }
            }
            _ => {
                if matches!(current, Token::Word(_)) && expression_keyword(name, clause) {
                    continue;
                }
                if !resolve(None, Some(name)).map_err(TokenError::Budget)? {
                    return unresolved(text);
                }
            }
        }
    }
    Ok(None)
}

fn one_of(name: &str, words: &[&str]) -> bool {
    words.iter().any(|word| name.eq_ignore_ascii_case(word))
}

fn reads_text_arguments(name: &str) -> bool {
    one_of(
        name,
        &[
            "DLookup", "DCount", "DSum", "DAvg", "DMin", "DMax", "DFirst", "DLast", "DStDev",
            "DStDevP", "DVar", "DVarP", "Eval",
        ],
    )
}

fn call_failure<'a>(
    name: &'a str,
    is_vba_call: &mut impl FnMut(&str) -> Result<bool, Spent>,
) -> Result<Option<ExpressionFailure<'a>>, TokenError> {
    if reads_text_arguments(name) {
        Ok(Some(ExpressionFailure::TextCall(name)))
    } else if is_vba_call(name).map_err(TokenError::Budget)? {
        Ok(Some(ExpressionFailure::VbaCall(name)))
    } else {
        Ok(None)
    }
}

pub(crate) fn sql_text_call_problem<'a>(
    budget: &Budget,
    mut sql: &'a str,
) -> Result<Option<ExpressionProblem<'a>>, Spent> {
    budget.work(sql.len())?;
    let mut call = None;
    loop {
        budget.step(1)?;
        let (token, tail) = match expression_token(budget, sql) {
            Ok(Some(pair)) => pair,
            Ok(None) => return Ok(call),
            Err(TokenError::Unclosed) => {
                return Ok(Some(ExpressionProblem {
                    clause: ExpressionClause::Sql,
                    failure: ExpressionFailure::Syntax,
                }));
            }
            Err(TokenError::Budget(spent)) => return Err(spent),
        };
        if call.is_none()
            && let Token::Word(name) | Token::Bracketed(name) = token
            && reads_text_arguments(name)
            && tail.trim_start().starts_with('(')
        {
            call = Some(ExpressionProblem {
                clause: ExpressionClause::Sql,
                failure: ExpressionFailure::TextCall(name),
            });
        }
        sql = tail;
    }
}

fn expression_keyword(word: &str, clause: Clause) -> bool {
    one_of(
        word,
        &[
            "And", "Or", "Not", "Is", "Null", "Like", "Between", "In", "True", "False", "Yes",
            "No", "On", "Off",
        ],
    ) || (clause == Clause::Select
        && one_of(word, &["All", "Distinct", "DistinctRow", "Top", "Percent"]))
        || (clause == Clause::Order && one_of(word, &["Asc", "Desc"]))
}

fn checked<'a>(
    result: Result<Option<ExpressionProblem<'a>>, TokenError>,
    clause: ExpressionClause,
) -> Result<Option<ExpressionProblem<'a>>, Spent> {
    match result {
        Ok(problem) => Ok(problem),
        Err(TokenError::Unclosed) => Ok(Some(ExpressionProblem {
            clause,
            failure: ExpressionFailure::Syntax,
        })),
        Err(TokenError::Budget(spent)) => Err(spent),
    }
}

pub(crate) fn expression_problem<'a>(
    budget: &Budget,
    text: &'a str,
    clause: ExpressionClause,
    mut resolve: impl FnMut(Option<&str>, Option<&str>) -> Result<bool, Spent>,
    mut is_vba_call: impl FnMut(&str) -> Result<bool, Spent>,
) -> Result<Option<ExpressionProblem<'a>>, Spent> {
    budget.work(text.len())?;
    checked(
        check_expression(
            budget,
            text,
            Clause::Expression(clause),
            &mut resolve,
            &mut is_vba_call,
        ),
        clause,
    )
}

pub(crate) fn select_problem<'a>(
    budget: &Budget,
    text: &'a str,
    mut resolve: impl FnMut(Option<&str>, Option<&str>) -> Result<bool, Spent>,
    mut is_vba_call: impl FnMut(&str) -> Result<bool, Spent>,
) -> Result<Option<ExpressionProblem<'a>>, Spent> {
    budget.work(text.len())?;
    checked(
        check_select(budget, text, &mut resolve, &mut is_vba_call),
        ExpressionClause::Sql,
    )
}

fn check_select<'a>(
    budget: &Budget,
    text: &'a str,
    resolve: &mut impl FnMut(Option<&str>, Option<&str>) -> Result<bool, Spent>,
    is_vba_call: &mut impl FnMut(&str) -> Result<bool, Spent>,
) -> Result<Option<ExpressionProblem<'a>>, TokenError> {
    let syntax = |clause: Clause| Ok(Some(clause.problem(ExpressionFailure::Syntax)));
    let Some((Token::Word(select), mut rest)) = expression_token(budget, text)? else {
        return syntax(Clause::Inputs);
    };
    if !select.eq_ignore_ascii_case("SELECT") {
        return syntax(Clause::Inputs);
    }
    let mut clause = Clause::Select;
    let mut expression = rest;
    let mut depth = 0_usize;
    let mut expect_input = false;
    loop {
        budget.step(1).map_err(TokenError::Budget)?;
        let start = rest.trim_start();
        let current = expression_token(budget, start)?;
        if matches!(current, None | Some((Token::Punctuation(';'), _))) {
            let tail_empty = current.is_none_or(|(_, tail)| tail.trim().is_empty());
            if !tail_empty || depth != 0 || (clause == Clause::Inputs && expect_input) {
                return syntax(clause);
            }
            return if clause == Clause::Inputs {
                Ok(None)
            } else {
                check_expression(
                    budget,
                    &expression[..expression.len() - start.len()],
                    clause,
                    resolve,
                    is_vba_call,
                )
            };
        }
        let Some((current, mut tail)) = current else {
            return syntax(clause);
        };
        if matches!(current, Token::Word(word) if one_of(word, &["SELECT", "UNION"])) {
            return syntax(clause);
        }
        if depth == 0
            && let Token::Word(word) = current
        {
            let next = if one_of(word, &["FROM", "JOIN"]) {
                Some(Clause::Inputs)
            } else if word.eq_ignore_ascii_case("WHERE") {
                Some(Clause::Expression(ExpressionClause::Criterion))
            } else if word.eq_ignore_ascii_case("HAVING") {
                Some(Clause::Expression(ExpressionClause::Having))
            } else if clause == Clause::Inputs && word.eq_ignore_ascii_case("ON") {
                Some(Clause::Expression(ExpressionClause::Join))
            } else if one_of(word, &["ORDER", "GROUP"])
                && let Some((Token::Word(by), after)) = expression_token(budget, tail)?
                && by.eq_ignore_ascii_case("BY")
            {
                tail = after;
                Some(if word.eq_ignore_ascii_case("ORDER") {
                    Clause::Order
                } else {
                    Clause::Expression(ExpressionClause::Group)
                })
            } else {
                None
            };
            if let Some(next) = next {
                let body = &expression[..expression.len() - start.len()];
                let body = if word.eq_ignore_ascii_case("JOIN") {
                    trim_join_modifier(body)
                } else {
                    body
                };
                if clause == Clause::Inputs && expect_input {
                    return syntax(clause);
                }
                if clause != Clause::Inputs
                    && let Some(problem) =
                        check_expression(budget, body, clause, resolve, is_vba_call)?
                {
                    return Ok(Some(problem));
                }
                clause = next;
                expect_input = next == Clause::Inputs;
                expression = tail;
                rest = tail;
                continue;
            }
        }
        if clause == Clause::Inputs {
            match current {
                Token::Word(_) | Token::Bracketed(_) if expect_input => expect_input = false,
                Token::Word(word)
                    if one_of(word, &["INNER", "LEFT", "RIGHT", "FULL", "OUTER", "CROSS"]) => {}
                Token::Punctuation(',') if !expect_input => expect_input = true,
                _ => return syntax(clause),
            }
        } else {
            match current {
                Token::Punctuation('(') => depth += 1,
                Token::Punctuation(')') if depth == 0 => return syntax(clause),
                Token::Punctuation(')') => depth -= 1,
                _ => {}
            }
        }
        rest = tail;
    }
}

fn trim_join_modifier(text: &str) -> &str {
    let mut text = text.trim_end();
    for words in [
        &["OUTER"][..],
        &["INNER", "LEFT", "RIGHT", "FULL", "CROSS"][..],
    ] {
        if let Some((head, word)) = text.rsplit_once(char::is_whitespace)
            && one_of(word, words)
        {
            text = head.trim_end();
        }
    }
    text
}

pub(crate) fn select_equality_filter<'a>(
    budget: &Budget,
    text: &'a str,
) -> Result<Option<(&'a str, &'a str)>, Spent> {
    budget.work(text.len())?;
    let read = || {
        let Some((before, predicate, after)) = select_where(budget, text)? else {
            return Ok(None);
        };
        if has_form_reference(budget, before).map_err(TokenError::Budget)?
            || has_form_reference(budget, after).map_err(TokenError::Budget)?
        {
            return Ok(None);
        }
        let Some((left, right)) = ungroup(budget, predicate)?.split_once('=') else {
            return Ok(None);
        };
        Ok(Some((ungroup(budget, left)?, ungroup(budget, right)?)))
    };
    match read() {
        Ok(parts) => Ok(parts),
        Err(TokenError::Unclosed) => Ok(None),
        Err(TokenError::Budget(spent)) => Err(spent),
    }
}

fn select_where<'a>(
    budget: &Budget,
    text: &'a str,
) -> Result<Option<(&'a str, &'a str, &'a str)>, TokenError> {
    let Some((Token::Word(select), mut rest)) = expression_token(budget, text)? else {
        return Ok(None);
    };
    if !select.eq_ignore_ascii_case("SELECT") {
        return Ok(None);
    }
    let mut depth = 0_usize;
    let mut found = None;
    loop {
        budget.step(1).map_err(TokenError::Budget)?;
        let start = rest.trim_start();
        let next = expression_token(budget, start)?;
        if depth == 0 {
            match next {
                Some((Token::Word(word), tail)) if word.eq_ignore_ascii_case("WHERE") => {
                    if found.is_some() {
                        return Ok(None);
                    }
                    found = Some((&text[..text.len() - start.len()], tail));
                }
                Some((Token::Word(word), _)) if word.eq_ignore_ascii_case("UNION") => {
                    return Ok(None);
                }
                Some((Token::Word(word), _)) if one_of(word, &["GROUP", "HAVING", "ORDER"]) => {
                    break;
                }
                None | Some((Token::Punctuation(';'), _)) => break,
                _ => {}
            }
        }
        match next {
            Some((Token::Punctuation('('), _)) if depth == MAX_PARENTHESES => return Ok(None),
            Some((Token::Punctuation('('), _)) => depth += 1,
            Some((Token::Punctuation(')'), _)) if depth == 0 => return Ok(None),
            Some((Token::Punctuation(')'), _)) => depth -= 1,
            None => return Ok(None),
            _ => {}
        }
        let Some((_, tail)) = next else {
            return Ok(None);
        };
        rest = tail;
    }
    Ok(found.map(|(before, predicate)| (before, &predicate[..predicate.len() - rest.len()], rest)))
}

fn ungroup<'a>(budget: &Budget, text: &'a str) -> Result<&'a str, TokenError> {
    let mut text = text.trim();
    for _ in 0..MAX_PARENTHESES {
        let Some(inner) = text
            .strip_prefix('(')
            .and_then(|text| text.strip_suffix(')'))
        else {
            break;
        };
        budget.work(inner.len()).map_err(TokenError::Budget)?;
        let mut depth = 0_usize;
        let mut rest = inner;
        while let Some((current, tail)) = expression_token(budget, rest)? {
            budget.step(1).map_err(TokenError::Budget)?;
            match current {
                Token::Punctuation('(') => depth += 1,
                Token::Punctuation(')') if depth == 0 => return Ok(text),
                Token::Punctuation(')') => depth -= 1,
                _ => {}
            }
            rest = tail;
        }
        if depth != 0 {
            break;
        }
        text = inner.trim();
    }
    Ok(text)
}
