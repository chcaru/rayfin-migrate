//! The canonical printer.
//!
//! The output is one line (unless a line comment or a string with a line break forces another):
//! keywords and operators that are words in upper case, one space around binary operators and
//! after commas, references, literals and function names exactly as written. Parentheses are
//! printed where the tree has a [`Expr::Paren`] node, and also where the tree's shape needs
//! them (a tree built by hand may lack them); a tree that came from [`crate::parse`] never
//! needs extra ones, so `parse(print(parse(x)))` equals `parse(x)` apart from spans.
//!
//! One shape has no faithful text: an [`InTarget::Expr`] whose expression needs parentheses
//! (such as `NOT [a]` or `[a] = [b]`), because `x IN (…)` always reads as a list. It prints with
//! the parentheses, which read back as a one-item list. The parser never produces this shape.

use std::fmt::Write as _;

use rfm_ir::calc::{CaseTest, Comment, CommentKind, Expr, InTarget, LodKind, UnaryOp};

use crate::parser::bp;

/// Prints `expr` in canonical form, without comments.
#[must_use]
pub fn print(expr: &Expr) -> String {
    let mut printer = Printer {
        out: String::new(),
        comments: &[],
        next_comment: 0,
    };
    printer.expr(expr, 0, 0);
    printer.out
}

/// Prints `expr` in canonical form, keeping `comments` (as returned by [`crate::parse`] for the
/// same text). Each comment is placed before the first node that starts after it; comments
/// after the last node are appended. Comments between a node and a keyword or punctuation that
/// follows it move past that keyword.
#[must_use]
pub fn print_with_comments(expr: &Expr, comments: &[Comment]) -> String {
    let mut printer = Printer {
        out: String::new(),
        comments,
        next_comment: 0,
    };
    printer.expr(expr, 0, 0);
    printer.flush_comments(u64::MAX);
    printer.out
}

struct Printer<'a> {
    out: String,
    comments: &'a [Comment],
    next_comment: usize,
}

impl Printer<'_> {
    fn flush_comments(&mut self, before: u64) {
        while let Some(comment) = self.comments.get(self.next_comment) {
            if comment.span.start >= before {
                break;
            }
            self.next_comment += 1;
            if !self.out.is_empty() && !self.out.ends_with([' ', '\n', '(', '{']) {
                self.out.push(' ');
            }
            self.out.push_str(&comment.text);
            match comment.kind {
                CommentKind::Line => self.out.push('\n'),
                CommentKind::Block => self.out.push(' '),
            }
        }
        if before == u64::MAX {
            let trimmed = self.out.trim_end_matches([' ', '\n']).len();
            self.out.truncate(trimmed);
        }
    }

    fn list(&mut self, items: &[Expr]) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.expr(item, 0, 0);
        }
    }

    fn in_target(&mut self, target: &InTarget, right: u8) {
        match target {
            InTarget::List(list) => {
                self.out.push('(');
                self.list(&list.items);
                self.out.push(')');
            }
            InTarget::Expr(e) => self.expr(e, bp::IN.1, right),
        }
    }

    /// Prints `expr` where the operator to its left (if any) has right binding power
    /// `left_min` and the operator to its right (if any) has left binding power `right`.
    fn expr(&mut self, expr: &Expr, left_min: u8, right: u8) {
        if !self.comments.is_empty() {
            self.flush_comments(expr.span().start);
        }
        let parens = match expr {
            Expr::Binary(b) => {
                let (l, r) = bp::infix(b.op);
                l < left_min || right >= r
            }
            Expr::In(e) => {
                bp::IN.0 < left_min || (matches!(e.target, InTarget::Expr(_)) && right >= bp::IN.1)
            }
            Expr::Unary(u) => right >= unary_power(u.op),
            _ => false,
        };
        let (left_min, right) = if parens {
            self.out.push('(');
            (0, 0)
        } else {
            (left_min, right)
        };
        match expr {
            Expr::Number(n) => self.out.push_str(&n.raw),
            Expr::String(s) => self.out.push_str(&s.raw),
            Expr::Boolean(b) => self.out.push_str(if b.value { "TRUE" } else { "FALSE" }),
            Expr::Null(_) => self.out.push_str("NULL"),
            Expr::Date(d) => self.out.push_str(&d.raw),
            Expr::Field(f) => self.out.push_str(&f.raw),
            Expr::Qualified(q) => self.out.push_str(&q.raw),
            Expr::Parameter(p) => self.out.push_str(&p.raw),
            Expr::Unary(u) => {
                let power = unary_power(u.op);
                match u.op {
                    UnaryOp::Neg => self.out.push('-'),
                    UnaryOp::Not => self.out.push_str("NOT "),
                }
                self.expr(&u.operand, power, right);
            }
            Expr::Binary(b) => {
                let (l, r) = bp::infix(b.op);
                self.expr(&b.left, left_min, l);
                let _ = write!(self.out, " {} ", b.op.symbol());
                self.expr(&b.right, r, right);
            }
            Expr::In(e) => {
                self.expr(&e.value, left_min, bp::IN.0);
                self.out.push_str(" IN ");
                self.in_target(&e.target, right);
            }
            Expr::If(e) => {
                for (i, branch) in e.branches.iter().enumerate() {
                    self.out.push_str(if i == 0 { "IF " } else { " ELSEIF " });
                    self.expr(&branch.condition, 0, 0);
                    self.out.push_str(" THEN ");
                    self.expr(&branch.then, 0, 0);
                }
                if let Some(otherwise) = &e.otherwise {
                    self.out.push_str(" ELSE ");
                    self.expr(otherwise, 0, 0);
                }
                self.out.push_str(" END");
            }
            Expr::Case(e) => {
                self.out.push_str("CASE ");
                self.expr(&e.subject, 0, 0);
                for arm in &e.arms {
                    self.out.push_str(" WHEN ");
                    match &arm.test {
                        CaseTest::Value(v) => self.expr(v, 0, 0),
                        CaseTest::In(target) => {
                            self.out.push_str("IN ");
                            self.in_target(target, 0);
                        }
                    }
                    self.out.push_str(" THEN ");
                    self.expr(&arm.result, 0, 0);
                }
                if let Some(otherwise) = &e.otherwise {
                    self.out.push_str(" ELSE ");
                    self.expr(otherwise, 0, 0);
                }
                self.out.push_str(" END");
            }
            Expr::Call(c) => {
                self.out.push_str(&c.name);
                self.out.push('(');
                self.list(&c.args);
                self.out.push(')');
            }
            Expr::Lod(l) => {
                self.out.push('{');
                let keyword = match l.kind {
                    LodKind::Fixed => Some("FIXED"),
                    LodKind::Include => Some("INCLUDE"),
                    LodKind::Exclude => Some("EXCLUDE"),
                    LodKind::Table => None,
                };
                if let Some(keyword) = keyword {
                    self.out.push_str(keyword);
                    if !l.dimensions.is_empty() {
                        self.out.push(' ');
                        self.list(&l.dimensions);
                    }
                    self.out.push_str(" : ");
                }
                self.expr(&l.body, 0, 0);
                self.out.push('}');
            }
            Expr::Paren(p) => {
                self.out.push('(');
                self.expr(&p.inner, 0, 0);
                self.out.push(')');
            }
            Expr::Invalid(_) => self.out.push_str("<invalid>"),
        }
        if parens {
            self.out.push(')');
        }
    }
}

const fn unary_power(op: UnaryOp) -> u8 {
    match op {
        UnaryOp::Neg => bp::NEG,
        UnaryOp::Not => bp::NOT,
    }
}
