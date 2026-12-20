//! Lexer, parser, analysis and printer for the Tableau calculation language.
//!
//! [`parse`] turns the text of a calculated field into the syntax tree of [`rfm_ir::calc`],
//! with exact byte spans, comments kept beside the tree, and diagnostics (codes `CALC…`, listed
//! in [`codes::CODES`]) instead of panics. [`print`] writes a tree back in a canonical form,
//! [`references`] and [`features`] answer syntactic questions about it, and [`visit`] helps
//! later stages walk it. Nothing here resolves names or types against a workbook.
//!
//! # Grammar
//!
//! Keywords and function names are case-insensitive; the tree keeps names as written.
//! Whitespace and comments (`// …` to the end of the line, `/* … */` not nested) may appear
//! between any two tokens.
//!
//! ```text
//! formula    = expr EOF ;
//! expr       = prefix { infix-op expr | "IN" in-target } ;   (* precedence climbing, below *)
//! prefix     = literal | reference | call | "(" expr ")" | lod | if | case
//!            | "-" expr | "NOT" expr ;
//! literal    = NUMBER | STRING | DATE | "TRUE" | "FALSE" | "NULL" ;
//! reference  = FIELD [ "." FIELD ] | IDENT ;                 (* IDENT not followed by "(" *)
//! call       = IDENT "(" [ expr { "," expr } ] ")" ;
//! lod        = "{" [ ( "FIXED" | "INCLUDE" | "EXCLUDE" ) [ expr { "," expr } ] ":" ] expr "}" ;
//! if         = "IF" expr "THEN" expr { "ELSEIF" expr "THEN" expr } [ "ELSE" expr ] "END" ;
//! case       = "CASE" expr when { when } [ "ELSE" expr ] "END" ;
//! when       = "WHEN" ( expr | "IN" in-target ) "THEN" expr ;
//! in-target  = "(" expr { "," expr } ")" | expr ;
//! infix-op   = "OR" | "AND" | "=" | "==" | "!=" | "<>" | "<" | "<=" | ">" | ">="
//!            | "+" | "-" | "*" | "/" | "%" | "^" ;
//!
//! NUMBER     = digits [ "." [ digits ] ] [ exponent ] | "." digits [ exponent ] ;
//! exponent   = ( "e" | "E" ) [ "+" | "-" ] digits ;
//! STRING     = "'" { char | "''" } "'" | '"' { char | '""' } '"' ;   (* no backslash escapes *)
//! FIELD      = "[" { char | "]]" } "]" ;
//! DATE       = "#" { char except "#" and line breaks } "#" ;
//! IDENT      = ( letter | "_" ) { letter | digit | "_" } ;     (* not a keyword *)
//! ```
//!
//! `FIXED`, `INCLUDE` and `EXCLUDE` are recognised only right after `{`, when the braces contain
//! a `:` outside nested parentheses and braces (a table-scoped body never has one). Without a
//! `:` the word is still taken as the keyword (to report the missing `:`) unless the next token
//! is `}`, `IN` or a binary operator: then it is a bare field (`{fixed}`, `{fixed + 1}`).
//! `[Parameters].[Name]` (qualifier exactly `Parameters`) is a parameter; any other
//! `[Qualifier].[Name]` is a qualified field. A string or field may contain line breaks.
//!
//! # Precedence
//!
//! From Tableau's operator reference,
//! <https://help.tableau.com/current/pro/desktop/en-us/functions_operators.htm> ("Operator
//! precedence"): operators of one row are evaluated left to right, and rows bind from tightest
//! (1) to loosest (8).
//!
//! | Row | Operators                                       | Associativity |
//! |-----|-------------------------------------------------|---------------|
//! | 1   | `-` (negation)                                  | prefix        |
//! | 2   | `^`                                             | left          |
//! | 3   | `*` `/` `%`                                     | left          |
//! | 4   | `+` `-`                                         | left          |
//! | 5   | `==` `=` `>` `<` `>=` `<=` `!=` `<>`, and `IN`  | left          |
//! | 6   | `NOT`                                           | prefix        |
//! | 7   | `AND`                                           | left          |
//! | 8   | `OR`                                            | left          |
//!
//! The documentation lists `IN` in no row; it behaves as a comparison here. Because `^` is
//! evaluated left to right and negation binds tighter, `2 ^ 3 ^ 2` is `(2 ^ 3) ^ 2` and
//! `-2 ^ 2` is `(-2) ^ 2`. The operand of `NOT`
//! extends over comparisons and arithmetic but stops at `AND` and `OR`, also when `NOT` appears
//! as an operand (`a = NOT b AND c` is `(a = (NOT b)) AND c`).
//!
//! # Limits
//!
//! Formulas are untrusted. Input longer than [`MAX_INPUT_BYTES`] is rejected (`CALC0021`);
//! nesting deeper than [`MAX_DEPTH`] stops the parse (`CALC0020`), which also bounds the
//! recursion of the printer and the visitors.
//!
//! ```
//! let parsed = rfm_calc::parse("IF SUM([Sales]) > 0 THEN 'up' ELSE 'down' END");
//! assert!(!parsed.diagnostics.has_errors());
//! let expr = parsed.expr.unwrap();
//! assert_eq!(rfm_calc::print(&expr), "IF SUM([Sales]) > 0 THEN 'up' ELSE 'down' END");
//! assert!(rfm_calc::features(&expr).aggregate);
//! ```

mod analysis;
pub mod codes;
mod date;
pub mod functions;
mod lexer;
mod parser;
mod print;
pub mod visit;

use rfm_ir::calc::{Comment, Expr, source_location};
use rfm_ir::{Diagnostic, Diagnostics};
use serde::Serialize;

pub use analysis::{Features, Reference, features, height, references};
pub use print::{print, print_with_comments};

/// The longest formula accepted, in bytes (1 MiB). The longest formula in the sample workbooks
/// is a few kilobytes.
pub const MAX_INPUT_BYTES: usize = 1 << 20;

/// The deepest nesting accepted: each operator, parenthesis, call, conditional or
/// level-of-detail expression on the path from the root to a leaf counts once, so this also
/// bounds the height of the tree.
pub const MAX_DEPTH: usize = 256;

/// The result of [`parse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Parsed {
    /// The tree; absent when the formula is empty or too large. When there are errors, the
    /// parts that could not be parsed are [`Expr::Invalid`] nodes.
    pub expr: Option<Expr>,
    /// The comments, in source order.
    pub comments: Vec<Comment>,
    /// Errors, warnings and notes, with locations in the formula.
    pub diagnostics: Diagnostics,
}

impl Parsed {
    /// Whether any diagnostic is an error.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.diagnostics.has_errors()
    }
}

/// Parses the text of a calculated field. Never panics.
#[must_use]
pub fn parse(text: &str) -> Parsed {
    if text.len() > MAX_INPUT_BYTES {
        let location = source_location(text, lexer::span(0, text.len()));
        let diagnostic = Diagnostic::error(
            codes::TOO_LARGE,
            format!(
                "the formula is {} bytes long; the limit is {MAX_INPUT_BYTES}",
                text.len()
            ),
        )
        .with_location(location);
        return Parsed {
            expr: None,
            comments: Vec::new(),
            diagnostics: Diagnostics::from(vec![diagnostic]),
        };
    }
    let lexed = lexer::lex(text);
    let mut diagnostics: Diagnostics = lexed.diagnostics.into_iter().collect();
    let only_eof = lexed.tokens.len() <= 1;
    if only_eof {
        if diagnostics.is_empty() {
            let location = source_location(text, lexer::span(0, text.len()));
            diagnostics.push(
                Diagnostic::error(
                    codes::EMPTY_FORMULA,
                    "the formula is empty (it has no expression, only whitespace or comments)",
                )
                .with_location(location),
            );
        }
        return Parsed {
            expr: None,
            comments: lexed.comments,
            diagnostics,
        };
    }
    let mut parser = parser::Parser::new(text, lexed.tokens);
    let expr = parser.parse_formula();
    diagnostics.extend(parser.diagnostics);
    Parsed {
        expr: Some(expr),
        comments: lexed.comments,
        diagnostics,
    }
}
