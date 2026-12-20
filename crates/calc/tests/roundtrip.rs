//! Property tests on generated formulas: the printer round-trips, noise (keyword case,
//! whitespace, comments) does not change the tree, and arbitrary token soup never panics and
//! keeps every span in bounds.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_calc::{parse, print, print_with_comments};
use rfm_ir::Span;
use rfm_ir::calc::Expr;

/// A small deterministic generator (xorshift64*), so failures are reproducible from the seed.
#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap()
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

/// Generates formula text. The structure comes from `rng`; when `noise` is set, whitespace,
/// comments and keyword case come from it, so the same seed gives the same formula with and
/// without noise.
struct Gen {
    rng: Rng,
    noise: Option<Rng>,
    comments: Vec<String>,
}

const ATOMS: &[&str] = &[
    "0",
    "42",
    "007",
    "3.25",
    "1e3",
    "2.5E-2",
    "'text'",
    "'it''s'",
    "\"say \"\"hi\"\"\"",
    "''",
    "'two\nlines'",
    "#2024-01-31#",
    "#2024-01-31 10:20:30#",
    "[Sales]",
    "[Widget Date]",
    "[odd]]name]",
    "[Orders].[Qty]",
    "[Parameters].[Rate]",
    "qty",
];

const KEYWORD_ATOMS: &[&str] = &["TRUE", "FALSE", "NULL"];

const OPERATORS: &[&str] = &[
    "OR", "AND", "=", "==", "!=", "<>", "<", "<=", ">", ">=", "+", "-", "*", "/", "%", "^",
];

/// Functions with the argument counts used: every one is in the function table with that
/// arity, so generated formulas produce no diagnostics at all.
const FUNCTIONS: &[(&str, usize)] = &[
    ("SUM", 1),
    ("ABS", 1),
    ("LEFT", 2),
    ("ROUND", 1),
    ("ROUND", 2),
    ("IIF", 3),
    ("IIF", 4),
    ("DATEADD", 3),
    ("ZN", 1),
    ("MAX", 1),
    ("MAX", 2),
    ("TODAY", 0),
    ("USERNAME", 0),
    ("CONTAINS", 2),
];

impl Gen {
    fn new(seed: u64, noise: bool) -> Self {
        Self {
            rng: Rng::new(seed),
            noise: noise.then(|| Rng::new(seed ^ 0xA5A5)),
            comments: Vec::new(),
        }
    }

    /// Whitespace between two tokens: a single space, or noise.
    fn ws(&mut self) -> String {
        let Some(noise) = self.noise.as_mut() else {
            return " ".to_owned();
        };
        match noise.below(10) {
            0 => "  ".to_owned(),
            1 => "\t".to_owned(),
            2 => "\n".to_owned(),
            3 => "\r\n  ".to_owned(),
            4 => {
                let text = format!(" note {} ", self.comments.len());
                let comment = format!(" /*{text}*/ ");
                self.comments.push(format!("/*{text}*/"));
                comment
            }
            5 => {
                let text = format!("// note {}", self.comments.len());
                self.comments.push(text.clone());
                format!(" {text}\n")
            }
            _ => " ".to_owned(),
        }
    }

    /// A keyword, in random case when noisy.
    fn kw(&mut self, word: &str) -> String {
        let Some(noise) = self.noise.as_mut() else {
            return word.to_owned();
        };
        word.chars()
            .map(|c| {
                if noise.below(2) == 0 {
                    c.to_ascii_lowercase()
                } else {
                    c
                }
            })
            .collect()
    }

    fn formula(&mut self, depth: usize) -> String {
        let lead = self.ws();
        let body = self.expr(depth);
        let trail = self.ws();
        format!("{lead}{body}{trail}")
    }

    fn list(&mut self, count: usize, depth: usize) -> String {
        let mut out = String::new();
        for i in 0..count {
            if i > 0 {
                out.push(',');
                out.push_str(&self.ws());
            }
            out.push_str(&self.expr(depth));
        }
        out
    }

    fn atom(&mut self) -> String {
        if self.rng.below(5) == 0 {
            let word = self.rng.pick(KEYWORD_ATOMS);
            self.kw(word)
        } else {
            self.rng.pick(ATOMS).to_owned()
        }
    }

    #[allow(clippy::too_many_lines, reason = "one arm per construct")]
    fn expr(&mut self, depth: usize) -> String {
        if depth == 0 || self.rng.below(4) == 0 {
            return self.atom();
        }
        let d = depth - 1;
        match self.rng.below(11) {
            0 | 1 => {
                let left = self.expr(d);
                let op = self.rng.pick(OPERATORS);
                let op = self.kw(op);
                let right = self.expr(d);
                let (a, b) = (self.ws(), self.ws());
                format!("{left}{a}{op}{b}{right}")
            }
            2 => {
                let operand = self.expr(d);
                if self.rng.below(2) == 0 {
                    format!("-{operand}")
                } else {
                    let not = self.kw("NOT");
                    let ws = self.ws();
                    format!("{not}{ws}{operand}")
                }
            }
            3 => {
                let (a, b) = (self.ws(), self.ws());
                let inner = self.expr(d);
                format!("({a}{inner}{b})")
            }
            4 => {
                let value = self.expr(d);
                let in_kw = self.kw("IN");
                let (a, b) = (self.ws(), self.ws());
                if self.rng.below(3) == 0 {
                    format!("{value}{a}{in_kw}{b}[Some Set]")
                } else {
                    let count = 1 + self.rng.below(3);
                    let items = self.list(count, d);
                    format!("{value}{a}{in_kw}{b}({items})")
                }
            }
            5 => {
                let mut out = self.kw("IF");
                let branches = 1 + self.rng.below(3);
                for i in 0..branches {
                    if i > 0 {
                        out.push_str(&self.ws());
                        out.push_str(&self.kw("ELSEIF"));
                    }
                    let condition = self.expr(d);
                    let then = self.expr(d);
                    let then_kw = self.kw("THEN");
                    let (a, b, c) = (self.ws(), self.ws(), self.ws());
                    out.push_str(&format!("{a}{condition}{b}{then_kw}{c}{then}"));
                }
                if self.rng.below(2) == 0 {
                    let otherwise = self.expr(d);
                    let else_kw = self.kw("ELSE");
                    let (a, b) = (self.ws(), self.ws());
                    out.push_str(&format!("{a}{else_kw}{b}{otherwise}"));
                }
                let end = self.kw("END");
                let ws = self.ws();
                format!("{out}{ws}{end}")
            }
            6 => {
                let case = self.kw("CASE");
                let subject = self.expr(d);
                let ws = self.ws();
                let mut out = format!("{case}{ws}{subject}");
                for _ in 0..1 + self.rng.below(3) {
                    let when = self.kw("WHEN");
                    let test = if self.rng.below(3) == 0 {
                        let in_kw = self.kw("IN");
                        let count = 1 + self.rng.below(3);
                        let items = self.list(count, d);
                        let ws = self.ws();
                        format!("{in_kw}{ws}({items})")
                    } else {
                        self.expr(d)
                    };
                    let then = self.kw("THEN");
                    let result = self.expr(d);
                    let (a, b, c, e) = (self.ws(), self.ws(), self.ws(), self.ws());
                    out.push_str(&format!("{a}{when}{b}{test}{c}{then}{e}{result}"));
                }
                if self.rng.below(2) == 0 {
                    let otherwise = self.expr(d);
                    let else_kw = self.kw("ELSE");
                    let (a, b) = (self.ws(), self.ws());
                    out.push_str(&format!("{a}{else_kw}{b}{otherwise}"));
                }
                let end = self.kw("END");
                let ws = self.ws();
                format!("{out}{ws}{end}")
            }
            7 | 8 => {
                let (name, arity) = FUNCTIONS[self.rng.below(FUNCTIONS.len())];
                let args = self.list(arity, d);
                format!("{name}({args})")
            }
            _ => {
                let body = self.expr(d);
                let (a, b) = (self.ws(), self.ws());
                let kind = self.rng.below(4);
                if kind == 3 {
                    return format!("{{{a}{body}{b}}}");
                }
                let keyword = self.kw(["FIXED", "INCLUDE", "EXCLUDE"][kind]);
                let count = self.rng.below(3);
                let dims = self.list(count, d);
                let (c, e) = (self.ws(), self.ws());
                format!("{{{a}{keyword}{c}{dims}{e}:{b}{body}}}")
            }
        }
    }
}

/// The same tree without its parenthesized-expression nodes.
fn strip_parens(expr: &Expr) -> Expr {
    fn strip(expr: &mut Expr) {
        while let Expr::Paren(paren) = expr {
            let inner = (*paren.inner).clone();
            *expr = inner;
        }
        for child in expr.children_mut() {
            strip(child);
        }
    }
    let mut expr = expr.clone();
    strip(&mut expr);
    expr
}

fn check_span(text: &str, span: Span, what: &str) {
    let (start, end) = (
        usize::try_from(span.start).unwrap(),
        usize::try_from(span.end).unwrap(),
    );
    assert!(
        start <= end && end <= text.len(),
        "{what} span {start}..{end} out of bounds in {text:?}"
    );
    assert!(
        text.is_char_boundary(start) && text.is_char_boundary(end),
        "{what} span {start}..{end} splits a character in {text:?}"
    );
}

/// Every node span is in bounds; in a formula without errors, children also lie inside their
/// parent and leaves cover exactly the text they were parsed from.
fn check_tree_spans(text: &str, expr: &Expr, parent: Option<Span>, valid: bool) {
    let span = expr.span();
    check_span(text, span, "node");
    if !valid {
        for child in expr.children() {
            check_tree_spans(text, child, Some(span), valid);
        }
        return;
    }
    if let Some(parent) = parent {
        assert!(
            parent.start <= span.start && span.end <= parent.end,
            "child span outside its parent in {text:?}"
        );
    }
    let slice = &text[usize::try_from(span.start).unwrap()..usize::try_from(span.end).unwrap()];
    let raw = match expr {
        Expr::Number(n) => Some(&n.raw),
        Expr::String(s) => Some(&s.raw),
        Expr::Date(d) => Some(&d.raw),
        Expr::Field(f) => Some(&f.raw),
        Expr::Qualified(q) => Some(&q.raw),
        Expr::Parameter(p) => Some(&p.raw),
        _ => None,
    };
    if let Some(raw) = raw {
        assert_eq!(slice, raw, "leaf span does not cover its text in {text:?}");
    }
    for child in expr.children() {
        check_tree_spans(text, child, Some(span), valid);
    }
}

#[test]
fn generated_formulas_round_trip() {
    for seed in 0..3000 {
        let text = Gen::new(seed, false).formula(1 + (seed % 6) as usize);
        let parsed = parse(&text);
        assert!(
            parsed.diagnostics.is_empty(),
            "seed {seed}: {text:?}: {:?}",
            parsed.diagnostics
        );
        let expr = parsed.expr.as_ref().unwrap();
        check_tree_spans(&text, expr, None, true);

        // print(parse(x)) parses back to the same tree, and printing is idempotent.
        let printed = print(expr);
        let reparsed = parse(&printed);
        assert!(reparsed.diagnostics.is_empty(), "seed {seed}: {printed:?}");
        let reparsed = reparsed.expr.unwrap();
        assert_eq!(
            reparsed.without_spans(),
            expr.without_spans(),
            "seed {seed}: {text:?} printed as {printed:?}"
        );
        assert_eq!(print(&reparsed), printed, "seed {seed}");

        // A tree with no parenthesized nodes (as a later stage may build) prints with the
        // parentheses its shape needs.
        let bare = strip_parens(expr);
        let printed = print(&bare);
        let reparsed = parse(&printed);
        assert!(!reparsed.has_errors(), "seed {seed}: {printed:?}");
        assert_eq!(
            strip_parens(reparsed.expr.as_ref().unwrap()).without_spans(),
            bare.without_spans(),
            "seed {seed}: {text:?} without parentheses printed as {printed:?}"
        );
    }
}

#[test]
fn noise_does_not_change_the_tree() {
    for seed in 0..2000 {
        let depth = 1 + (seed % 6) as usize;
        let clean = Gen::new(seed, false).formula(depth);
        let mut noisy_gen = Gen::new(seed, true);
        let noisy = noisy_gen.formula(depth);
        let clean = parse(&clean);
        let parsed = parse(&noisy);
        assert!(
            parsed.diagnostics.is_empty(),
            "seed {seed}: {noisy:?}: {:?}",
            parsed.diagnostics
        );
        let expr = parsed.expr.as_ref().unwrap();
        check_tree_spans(&noisy, expr, None, true);
        assert_eq!(
            expr.without_spans(),
            clean.expr.as_ref().unwrap().without_spans(),
            "seed {seed}: {noisy:?}"
        );
        assert_eq!(print(expr), print(clean.expr.as_ref().unwrap()));

        // Comments are all kept, in order, with exact spans, and survive printing. They were
        // generated out of text order, so sort them by position (each text is unique).
        let mut expected = noisy_gen.comments.clone();
        expected.sort_by_key(|c| {
            let needle = if c.starts_with("//") {
                format!("{c}\n")
            } else {
                c.clone()
            };
            noisy.find(&needle).unwrap()
        });
        let texts: Vec<&str> = parsed.comments.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, expected, "seed {seed}: {noisy:?}");
        for comment in &parsed.comments {
            check_span(&noisy, comment.span, "comment");
            let start = usize::try_from(comment.span.start).unwrap();
            let end = usize::try_from(comment.span.end).unwrap();
            assert_eq!(&noisy[start..end], comment.text, "seed {seed}");
        }
        let printed = print_with_comments(expr, &parsed.comments);
        let reparsed = parse(&printed);
        assert!(reparsed.diagnostics.is_empty(), "seed {seed}: {printed:?}");
        assert_eq!(
            reparsed.expr.as_ref().unwrap().without_spans(),
            expr.without_spans(),
            "seed {seed}: {printed:?}"
        );
        let retexts: Vec<&str> = reparsed.comments.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(retexts, texts, "seed {seed}: {printed:?}");
    }
}

#[test]
fn token_soup_never_panics_and_keeps_spans_in_bounds() {
    const SOUP: &[&str] = &[
        "1",
        "2.5",
        "1e",
        "1e+",
        ".",
        "'a",
        "\"b",
        "'x'",
        "\"\"",
        "[f",
        "[f]",
        "]",
        "[a]]",
        "]]",
        "#2024-01-01#",
        "#",
        "#x#",
        "#1/2/2024#",
        "(",
        ")",
        "{",
        "}",
        ",",
        ":",
        "+",
        "-",
        "*",
        "/",
        "%",
        "^",
        "=",
        "==",
        "!=",
        "!",
        "<>",
        "<",
        ">",
        "<=",
        ">=",
        "AND",
        "or",
        "Not",
        "IN",
        "IF",
        "THEN",
        "ELSEIF",
        "ElSe",
        "END",
        "CASE",
        "WHEN",
        "FIXED",
        "include",
        "exclude",
        "SUM",
        "iif",
        "foo",
        "TRUE",
        "null",
        "/*",
        "*/",
        "//",
        "\n",
        "\r\n",
        "\t",
        "é",
        "€",
        "\u{0}",
        "@",
        "$",
        "`",
        "\\",
        ";",
        "[Parameters].[p]",
        " ",
    ];
    for seed in 0..20_000u64 {
        let mut rng = Rng::new(seed);
        let len = rng.below(40);
        let mut text = String::new();
        for _ in 0..len {
            text.push_str(rng.pick(SOUP));
            if rng.below(2) == 0 {
                text.push(' ');
            }
        }
        let parsed = parse(&text);
        for diagnostic in parsed.diagnostics.iter() {
            let location = diagnostic
                .location
                .as_ref()
                .unwrap_or_else(|| panic!("diagnostic without a location for {text:?}"));
            check_span(&text, location.span, "diagnostic");
        }
        for comment in &parsed.comments {
            check_span(&text, comment.span, "comment");
        }
        let Some(expr) = parsed.expr.as_ref() else {
            continue;
        };
        let valid = !parsed.has_errors();
        check_tree_spans(&text, expr, None, valid);
        let printed = print(expr);
        let _ = print_with_comments(expr, &parsed.comments);
        let _ = rfm_calc::features(expr);
        let _ = rfm_calc::references(expr);
        if valid {
            let reparsed = parse(&printed);
            assert!(!reparsed.has_errors(), "{text:?} printed as {printed:?}");
            assert_eq!(
                reparsed.expr.unwrap().without_spans(),
                expr.without_spans(),
                "{text:?} printed as {printed:?}"
            );
        }
    }
}
