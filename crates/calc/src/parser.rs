//! The Pratt parser: tokens to an [`Expr`], with error recovery.

use rfm_ir::calc::{
    BinaryExpr, BinaryOp, BooleanLiteral, CallExpr, CaseArm, CaseExpr, CaseTest, DateLiteral, Expr,
    FieldRef, IfBranch, IfExpr, InExpr, InList, InTarget, InvalidExpr, LodExpr, LodKind,
    NullLiteral, NumberLiteral, ParameterRef, ParenExpr, QualifiedRef, Quote, ResolvedFunction,
    StringLiteral, UnaryExpr, UnaryOp, source_location,
};
use rfm_ir::{Diagnostic, DiagnosticCode, Span};

use crate::date::{self, DateReading};
use crate::functions::{self, Resolution};
use crate::lexer::{Token, TokenKind, span};
use crate::{MAX_DEPTH, codes};

/// Binding powers of the operators: an operator binds its operands more tightly than any
/// operator with lower powers. An infix operator has a left power (compared with the power of
/// the context it appears in) and a right power (the minimum power of operators that its right
/// operand may contain). Left-associative operators have `right = left + 1`.
pub(crate) mod bp {
    use rfm_ir::calc::BinaryOp;

    /// The operand of `NOT` contains comparisons and tighter operators, but not `AND` or `OR`.
    pub const NOT: u8 = 5;
    /// `IN` sits with the comparisons.
    pub const IN: (u8, u8) = (7, 8);
    /// The operand of unary `-` is a primary or another prefix operation, so `-2 ^ 2` is
    /// `(-2) ^ 2`.
    pub const NEG: u8 = 15;

    /// Left and right binding powers of a binary operator.
    pub const fn infix(op: BinaryOp) -> (u8, u8) {
        match op {
            BinaryOp::Or => (1, 2),
            BinaryOp::And => (3, 4),
            BinaryOp::Eq
            | BinaryOp::EqEq
            | BinaryOp::Ne
            | BinaryOp::LtGt
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => (7, 8),
            BinaryOp::Add | BinaryOp::Sub => (9, 10),
            BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => (11, 12),
            BinaryOp::Pow => (13, 14),
        }
    }
}

const fn binary_op(kind: TokenKind) -> Option<BinaryOp> {
    Some(match kind {
        TokenKind::Or => BinaryOp::Or,
        TokenKind::And => BinaryOp::And,
        TokenKind::Eq => BinaryOp::Eq,
        TokenKind::EqEq => BinaryOp::EqEq,
        TokenKind::Ne => BinaryOp::Ne,
        TokenKind::LtGt => BinaryOp::LtGt,
        TokenKind::Lt => BinaryOp::Lt,
        TokenKind::Le => BinaryOp::Le,
        TokenKind::Gt => BinaryOp::Gt,
        TokenKind::Ge => BinaryOp::Ge,
        TokenKind::Plus => BinaryOp::Add,
        TokenKind::Minus => BinaryOp::Sub,
        TokenKind::Star => BinaryOp::Mul,
        TokenKind::Slash => BinaryOp::Div,
        TokenKind::Percent => BinaryOp::Mod,
        TokenKind::Caret => BinaryOp::Pow,
        _ => return None,
    })
}

/// Tokens at which an expression that is missing is reported without consuming the token, so
/// that the enclosing construct can pick up from there.
const fn is_closer(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::RParen
            | TokenKind::RBrace
            | TokenKind::Comma
            | TokenKind::Colon
            | TokenKind::Then
            | TokenKind::Elseif
            | TokenKind::Else
            | TokenKind::End
            | TokenKind::When
            | TokenKind::Eof
    )
}

/// Tokens that begin an expression.
const fn can_start_expression(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Number(_)
            | TokenKind::String(_)
            | TokenKind::Date
            | TokenKind::Bracket
            | TokenKind::Ident
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Null
            | TokenKind::LParen
            | TokenKind::LBrace
            | TokenKind::Minus
            | TokenKind::Plus
            | TokenKind::Not
            | TokenKind::If
            | TokenKind::Case
            | TokenKind::Error
    )
}

/// Marks each `{` token whose contents have a `:` outside nested parentheses and braces, in one
/// pass (so nested level-of-detail expressions are not rescanned).
fn braces_with_colon(tokens: &[Token]) -> Vec<bool> {
    let mut marks = vec![false; tokens.len()];
    let mut open: Vec<(TokenKind, usize)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::LBrace | TokenKind::LParen => open.push((token.kind, i)),
            TokenKind::RParen => {
                if open
                    .last()
                    .is_some_and(|(kind, _)| *kind == TokenKind::LParen)
                {
                    open.pop();
                }
            }
            TokenKind::RBrace => {
                while let Some((kind, _)) = open.pop() {
                    if kind == TokenKind::LBrace {
                        break;
                    }
                }
            }
            TokenKind::Colon => {
                if let Some(&(TokenKind::LBrace, at)) = open.last() {
                    marks[at] = true;
                }
            }
            _ => {}
        }
    }
    marks
}

pub(crate) struct Parser<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    /// The level of the node being parsed; the root is level 1.
    depth: usize,
    /// The deepest level of any node in the subtree being parsed.
    bottom: usize,
    /// For each token: whether it is a `{` whose contents have a `:` outside nested
    /// parentheses and braces (which makes it a level-of-detail expression with a keyword).
    brace_has_colon: Vec<bool>,
    /// Set when the nesting limit is hit: parsing stops and no further errors are reported.
    aborted: bool,
    last_error_start: Option<u64>,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    pub fn new(text: &'a str, tokens: Vec<Token>) -> Self {
        let brace_has_colon = braces_with_colon(&tokens);
        Self {
            text,
            tokens,
            pos: 0,
            depth: 0,
            bottom: 0,
            brace_has_colon,
            aborted: false,
            last_error_start: None,
            diagnostics: Vec::new(),
        }
    }

    /// Parses the whole formula.
    pub fn parse_formula(&mut self) -> Expr {
        let expr = self.expr(0);
        let token = self.peek();
        // An `Error` token was reported by the lexer.
        if !matches!(token.kind, TokenKind::Eof | TokenKind::Error) {
            let found = self.describe(token);
            self.error(
                codes::TRAILING_INPUT,
                token.span(),
                format!("expected an operator or the end of the formula, found {found}"),
            );
        }
        expr
    }

    fn peek(&self) -> Token {
        // The token list always ends with `Eof`, and `bump` never moves past it.
        self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_kind(&self) -> TokenKind {
        self.peek().kind
    }

    fn peek_next_kind(&self) -> TokenKind {
        self.tokens
            .get(self.pos + 1)
            .map_or(TokenKind::Eof, |t| t.kind)
    }

    fn bump(&mut self) -> Token {
        let token = self.peek();
        if token.kind != TokenKind::Eof {
            self.pos += 1;
        }
        token
    }

    /// The end of the last consumed token.
    fn prev_end(&self) -> usize {
        self.pos
            .checked_sub(1)
            .and_then(|i| self.tokens.get(i))
            .map_or(0, |t| t.end)
    }

    fn slice(&self, token: Token) -> &'a str {
        &self.text[token.start..token.end]
    }

    fn error(&mut self, code: DiagnosticCode, at: Span, message: String) {
        if self.aborted || self.last_error_start == Some(at.start) {
            return;
        }
        self.last_error_start = Some(at.start);
        let location = source_location(self.text, at);
        self.diagnostics
            .push(Diagnostic::error(code, message).with_location(location));
    }

    fn warning(&mut self, code: DiagnosticCode, at: Span, message: String) {
        let location = source_location(self.text, at);
        self.diagnostics
            .push(Diagnostic::warning(code, message).with_location(location));
    }

    fn info(&mut self, code: DiagnosticCode, at: Span, message: String) {
        let location = source_location(self.text, at);
        self.diagnostics
            .push(Diagnostic::info(code, message).with_location(location));
    }

    fn describe(&self, token: Token) -> String {
        let text = self.slice(token);
        let short = |text: &str| {
            let mut s: String = text.chars().take(40).collect();
            if s.len() < text.len() {
                s.push('…');
            }
            s
        };
        match token.kind {
            TokenKind::Eof => "the end of the formula".to_owned(),
            TokenKind::Number(_) => format!("number `{}`", short(text)),
            TokenKind::String(_) => "a string".to_owned(),
            TokenKind::Date => format!("date `{}`", short(text)),
            TokenKind::Bracket => format!("`{}`", short(text)),
            TokenKind::Ident => format!("identifier `{}`", short(text)),
            TokenKind::Error => "invalid input".to_owned(),
            _ => format!("`{}`", text.to_ascii_uppercase()),
        }
    }

    /// Consumes a token of the given kind or reports what was found instead.
    fn expect(&mut self, kind: TokenKind, what: &str) -> bool {
        let token = self.peek();
        if token.kind == kind {
            self.bump();
            return true;
        }
        if token.kind != TokenKind::Error {
            let found = self.describe(token);
            self.error(
                codes::EXPECTED_TOKEN,
                token.span(),
                format!("expected {what}, found {found}"),
            );
        }
        false
    }

    fn invalid(at: usize, end: usize) -> Expr {
        Expr::Invalid(InvalidExpr {
            span: span(at, end),
        })
    }

    /// Reports that the formula nests too deeply (once) and skips the rest of the input.
    #[inline(never)]
    fn too_deep(&mut self) {
        let token = self.peek();
        self.error(
            codes::TOO_DEEP,
            token.span(),
            format!("the formula nests more than {MAX_DEPTH} levels deep; the rest is not parsed"),
        );
        self.aborted = true;
        self.pos = self.tokens.len() - 1;
    }

    /// Parses an expression containing only operators whose left binding power is at least
    /// `min_bp`.
    ///
    /// The tree is kept at most [`MAX_DEPTH`] tall. `depth` is the level of the node being
    /// parsed (the root is level 1) and `bottom` the deepest level of any node parsed so far in
    /// the current subtree. An operator in a chain such as `a + b + c` puts its left operand one
    /// level further down, so before each operator the whole left operand must still fit one
    /// level lower.
    ///
    /// The recursive path (`expr`, `prefix` and the function for one construct) keeps its stack
    /// frames small: everything else, such as building diagnostics, happens in separate
    /// functions that return before the recursion continues.
    fn expr(&mut self, min_bp: u8) -> Expr {
        let outer_depth = self.depth;
        let outer_bottom = self.bottom;
        if self.aborted {
            return self.empty_invalid();
        }
        if outer_depth >= MAX_DEPTH {
            self.too_deep();
            return self.empty_invalid();
        }
        self.depth = outer_depth + 1;
        self.bottom = self.depth;
        let mut lhs = self.prefix();
        loop {
            let kind = self.peek_kind();
            let (left, right) = if kind == TokenKind::In {
                bp::IN
            } else if let Some(op) = binary_op(kind) {
                bp::infix(op)
            } else {
                break;
            };
            if left < min_bp || self.aborted {
                break;
            }
            if self.bottom >= MAX_DEPTH {
                self.too_deep();
                break;
            }
            self.bottom += 1;
            lhs = self.infix(lhs, right);
        }
        self.depth = outer_depth;
        self.bottom = self.bottom.max(outer_bottom);
        lhs
    }

    #[inline(never)]
    fn empty_invalid(&self) -> Expr {
        let at = self.prev_end();
        Self::invalid(at, at)
    }

    /// Parses the operator at the current token and its right operand.
    #[inline(never)]
    fn infix(&mut self, lhs: Expr, right: u8) -> Expr {
        let token = self.bump();
        let start = lhs.span().start;
        match binary_op(token.kind) {
            Some(op) => {
                let rhs = self.expr(right);
                Expr::Binary(BinaryExpr {
                    span: Span::new(start, rhs.span().end.max(start)),
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                })
            }
            None => {
                let target = self.in_target(right);
                Expr::In(InExpr {
                    span: Span::new(start, span(0, self.prev_end()).end.max(start)),
                    value: Box::new(lhs),
                    target,
                })
            }
        }
    }

    fn prefix(&mut self) -> Expr {
        loop {
            return match self.peek_kind() {
                TokenKind::Bracket => self.reference(),
                TokenKind::Ident if self.peek_next_kind() == TokenKind::LParen => self.call(),
                TokenKind::LParen => self.paren(),
                TokenKind::LBrace => self.lod(),
                TokenKind::Minus | TokenKind::Not => self.unary(),
                TokenKind::Plus => self.unary_plus(),
                TokenKind::If => self.if_expr(),
                TokenKind::Case => self.case_expr(),
                _ => match self.atom() {
                    Some(expr) => expr,
                    // A stray token was skipped; the next one starts an expression.
                    None => continue,
                },
            };
        }
    }

    #[inline(never)]
    fn paren(&mut self) -> Expr {
        let open = self.bump();
        let inner = self.expr(0);
        self.expect(TokenKind::RParen, "`)`");
        Expr::Paren(ParenExpr {
            span: span(open.start, self.prev_end()),
            inner: Box::new(inner),
        })
    }

    #[inline(never)]
    fn unary(&mut self) -> Expr {
        let token = self.bump();
        let (op, power) = if token.kind == TokenKind::Minus {
            (UnaryOp::Neg, bp::NEG)
        } else {
            (UnaryOp::Not, bp::NOT)
        };
        let operand = self.expr(power);
        Expr::Unary(UnaryExpr {
            span: Span::new(token.span().start, operand.span().end.max(token.span().end)),
            op,
            operand: Box::new(operand),
        })
    }

    #[inline(never)]
    fn unary_plus(&mut self) -> Expr {
        let token = self.bump();
        self.error(
            codes::UNARY_PLUS,
            token.span(),
            "unary `+` is not part of the calculation language; remove it".to_owned(),
        );
        self.expr(bp::NEG)
    }

    /// Literals, bare identifiers, and tokens that cannot start an expression. Returns `None`
    /// after skipping a stray token (as `*` in `1 + * 2`) that is followed by the start of an
    /// expression, which the caller then parses.
    #[inline(never)]
    fn atom(&mut self) -> Option<Expr> {
        let token = self.peek();
        let text = self.slice(token);
        Some(match token.kind {
            TokenKind::Number(kind) => {
                self.bump();
                Expr::Number(NumberLiteral {
                    span: token.span(),
                    raw: text.to_owned(),
                    kind,
                })
            }
            TokenKind::String(quote) => {
                self.bump();
                let q = match quote {
                    Quote::Single => "'",
                    Quote::Double => "\"",
                };
                let inner = &text[1..text.len() - 1];
                Expr::String(StringLiteral {
                    span: token.span(),
                    raw: text.to_owned(),
                    value: inner.replace(&q.repeat(2), q),
                    quote,
                })
            }
            TokenKind::Date => {
                self.bump();
                self.date(token, text)
            }
            TokenKind::True | TokenKind::False => {
                self.bump();
                Expr::Boolean(BooleanLiteral {
                    span: token.span(),
                    value: token.kind == TokenKind::True,
                })
            }
            TokenKind::Null => {
                self.bump();
                Expr::Null(NullLiteral { span: token.span() })
            }
            TokenKind::Ident => {
                self.bump();
                Expr::Field(FieldRef {
                    span: token.span(),
                    raw: text.to_owned(),
                    name: text.to_owned(),
                    bare: true,
                })
            }
            TokenKind::Error => {
                // Already reported by the lexer.
                self.bump();
                Self::invalid(token.start, token.end)
            }
            kind => {
                let found = self.describe(token);
                self.error(
                    codes::EXPECTED_EXPRESSION,
                    token.span(),
                    format!("expected an expression, found {found}"),
                );
                if is_closer(kind) {
                    return Some(Self::invalid(token.start, token.start));
                }
                self.bump();
                if can_start_expression(self.peek_kind()) {
                    return None;
                }
                Self::invalid(token.start, token.end)
            }
        })
    }

    fn date(&mut self, token: Token, text: &str) -> Expr {
        let value = match date::read(&text[1..text.len() - 1]) {
            DateReading::Value(value) => Some(value),
            DateReading::Invalid => {
                self.warning(
                    codes::INVALID_DATE,
                    token.span(),
                    format!("date literal {text} does not name a real date or time"),
                );
                None
            }
            DateReading::Unrecognized => {
                self.info(
                    codes::DATE_NOT_INTERPRETED,
                    token.span(),
                    format!(
                        "date literal {text} has no locale-independent reading; it is kept as \
                         written"
                    ),
                );
                None
            }
        };
        Expr::Date(DateLiteral {
            span: token.span(),
            raw: text.to_owned(),
            value,
        })
    }

    fn reference(&mut self) -> Expr {
        let first = self.bump();
        let first_text = self.slice(first);
        if self.peek_kind() != TokenKind::Dot {
            return Expr::Field(FieldRef {
                span: first.span(),
                raw: first_text.to_owned(),
                name: unbracket(first_text),
                bare: false,
            });
        }
        self.bump();
        let second = self.peek();
        if second.kind != TokenKind::Bracket {
            if second.kind != TokenKind::Error {
                let found = self.describe(second);
                self.error(
                    codes::EXPECTED_TOKEN,
                    second.span(),
                    format!("expected a bracketed name after `.`, found {found}"),
                );
            }
            return Self::invalid(first.start, self.prev_end());
        }
        self.bump();
        let second_text = self.slice(second);
        let raw = format!("{first_text}.{second_text}");
        let qualifier = unbracket(first_text);
        let name = unbracket(second_text);
        let span = span(first.start, second.end);
        if qualifier == "Parameters" {
            Expr::Parameter(ParameterRef { span, raw, name })
        } else {
            Expr::Qualified(QualifiedRef {
                span,
                raw,
                qualifier,
                name,
            })
        }
    }

    #[inline(never)]
    fn call(&mut self) -> Expr {
        let name_token = self.bump();
        let name = self.slice(name_token).to_owned();
        self.bump(); // `(`
        let mut args = Vec::new();
        if self.peek_kind() != TokenKind::RParen {
            loop {
                args.push(self.expr(0));
                if self.peek_kind() == TokenKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen, "`,` or `)`");
        let function = self.resolve_function(&name, name_token, args.len());
        Expr::Call(CallExpr {
            span: span(name_token.start, self.prev_end()),
            name,
            function,
            args,
        })
    }

    #[inline(never)]
    fn resolve_function(
        &mut self,
        name: &str,
        name_token: Token,
        arg_count: usize,
    ) -> Option<ResolvedFunction> {
        match functions::resolve(name, arg_count) {
            Resolution::Exact(spec) => Some(spec.resolved()),
            Resolution::WrongArity(spec) => {
                let arity = functions::describe_arity(spec.name);
                self.warning(
                    codes::WRONG_ARGUMENT_COUNT,
                    name_token.span(),
                    format!("{} takes {arity}, found {arg_count}", spec.name),
                );
                Some(spec.resolved())
            }
            Resolution::Unknown => {
                self.warning(
                    codes::UNKNOWN_FUNCTION,
                    name_token.span(),
                    format!(
                        "unknown function `{name}`: it is not in the function table and is kept \
                         as written"
                    ),
                );
                None
            }
        }
    }

    #[inline(never)]
    fn lod(&mut self) -> Expr {
        let open = self.bump();
        let mut dimensions = Vec::new();
        let kind = match self.lod_keyword() {
            Some(kind) => {
                self.bump();
                if self.peek_kind() != TokenKind::Colon {
                    loop {
                        dimensions.push(self.expr(0));
                        if self.peek_kind() == TokenKind::Comma {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(TokenKind::Colon, "`,` or `:`");
                kind
            }
            None => LodKind::Table,
        };
        let body = self.expr(0);
        self.expect(TokenKind::RBrace, "`}`");
        Expr::Lod(LodExpr {
            span: span(open.start, self.prev_end()),
            kind,
            dimensions,
            body: Box::new(body),
        })
    }

    /// The level-of-detail keyword at the current token (just after `{`), if any.
    ///
    /// `FIXED`, `INCLUDE` or `EXCLUDE` is the keyword when the braces contain a `:` outside any
    /// nested parentheses or braces: a table-scoped body (`{expr}`) never does, as `:` is not an
    /// operator. Without one (a malformed expression), the word is still the keyword unless the
    /// next token is `}`, `IN` or a binary operator, so that `{FIXED [a] SUM([b])}` reports the
    /// missing `:` while `{fixed}` and `{fixed + 1}` read a bare field.
    #[inline(never)]
    fn lod_keyword(&self) -> Option<LodKind> {
        let keyword = self.peek();
        if keyword.kind != TokenKind::Ident {
            return None;
        }
        let word = self.slice(keyword);
        let kind = [
            ("FIXED", LodKind::Fixed),
            ("INCLUDE", LodKind::Include),
            ("EXCLUDE", LodKind::Exclude),
        ]
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(word))
        .map(|(_, kind)| kind)?;
        let has_colon = self
            .pos
            .checked_sub(1)
            .is_some_and(|open| self.brace_has_colon[open]);
        let next = self.peek_next_kind();
        let field_like =
            matches!(next, TokenKind::RBrace | TokenKind::In) || binary_op(next).is_some();
        (has_colon || !field_like).then_some(kind)
    }

    #[inline(never)]
    fn if_expr(&mut self) -> Expr {
        let start = self.bump().start;
        let mut branches = Vec::new();
        let mut branch_start = start;
        loop {
            let condition = self.expr(0);
            self.expect(TokenKind::Then, "`THEN`");
            let then = self.expr(0);
            branches.push(IfBranch {
                span: span(branch_start, self.prev_end().max(branch_start)),
                condition,
                then,
            });
            if self.peek_kind() == TokenKind::Elseif {
                branch_start = self.bump().start;
            } else {
                break;
            }
        }
        let otherwise = if self.peek_kind() == TokenKind::Else {
            self.bump();
            Some(Box::new(self.expr(0)))
        } else {
            None
        };
        self.expect(TokenKind::End, "`ELSEIF`, `ELSE` or `END`");
        Expr::If(IfExpr {
            span: span(start, self.prev_end()),
            branches,
            otherwise,
        })
    }

    #[inline(never)]
    fn case_without_when(&mut self) {
        let token = self.peek();
        if token.kind != TokenKind::Error {
            let found = self.describe(token);
            self.error(
                codes::CASE_WITHOUT_WHEN,
                token.span(),
                format!("expected `WHEN` after the `CASE` value, found {found}"),
            );
        }
    }

    #[inline(never)]
    fn case_expr(&mut self) -> Expr {
        let start = self.bump().start;
        let subject = self.expr(0);
        let mut arms = Vec::new();
        while self.peek_kind() == TokenKind::When {
            let arm_start = self.bump().start;
            let test = if self.peek_kind() == TokenKind::In {
                self.bump();
                CaseTest::In(self.in_target(bp::IN.1))
            } else {
                CaseTest::Value(Box::new(self.expr(0)))
            };
            self.expect(TokenKind::Then, "`THEN`");
            let result = self.expr(0);
            arms.push(CaseArm {
                span: span(arm_start, self.prev_end().max(arm_start)),
                test,
                result,
            });
        }
        if arms.is_empty() {
            self.case_without_when();
        }
        let otherwise = if self.peek_kind() == TokenKind::Else {
            self.bump();
            Some(Box::new(self.expr(0)))
        } else {
            None
        };
        self.expect(TokenKind::End, "`WHEN`, `ELSE` or `END`");
        Expr::Case(CaseExpr {
            span: span(start, self.prev_end()),
            subject: Box::new(subject),
            arms,
            otherwise,
        })
    }

    /// Parses what follows `IN`: a parenthesized list, or an operand parsed at `power`.
    #[inline(never)]
    fn in_target(&mut self, power: u8) -> InTarget {
        if self.peek_kind() != TokenKind::LParen {
            return InTarget::Expr(Box::new(self.expr(power)));
        }
        let open = self.bump();
        let mut items = Vec::new();
        if self.peek_kind() == TokenKind::RParen {
            let close = self.peek();
            self.error(
                codes::EMPTY_IN_LIST,
                span(open.start, close.end),
                "`IN ()` needs at least one value".to_owned(),
            );
        } else {
            loop {
                items.push(self.expr(0));
                if self.peek_kind() == TokenKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen, "`,` or `)`");
        InTarget::List(InList {
            span: span(open.start, self.prev_end()),
            items,
        })
    }
}

/// The name inside `[…]`, with `]]` decoded.
fn unbracket(text: &str) -> String {
    text.get(1..text.len().saturating_sub(1))
        .unwrap_or_default()
        .replace("]]", "]")
}
