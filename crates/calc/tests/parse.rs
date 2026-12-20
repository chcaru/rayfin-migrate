//! Parser tests on formulas written for these tests: every construct, the precedence table,
//! and the error cases with their codes and spans.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use rfm_calc::{Parsed, codes, parse, print};
use rfm_ir::calc::{CaseTest, Expr, FunctionCategory, InTarget, LodKind, NumberKind, Quote};
use rfm_ir::{DiagnosticCode, Severity, Span};

/// The tree as an s-expression, to check its shape compactly.
fn sexpr(expr: &Expr) -> String {
    let list = |items: &[Expr]| items.iter().map(sexpr).collect::<Vec<_>>().join(" ");
    let target = |t: &InTarget| match t {
        InTarget::List(l) => format!("(list {})", list(&l.items)),
        InTarget::Expr(e) => sexpr(e),
    };
    match expr {
        Expr::Number(n) => n.raw.clone(),
        Expr::String(s) => s.raw.clone(),
        Expr::Boolean(b) => if b.value { "TRUE" } else { "FALSE" }.to_owned(),
        Expr::Null(_) => "NULL".to_owned(),
        Expr::Date(d) => d.raw.clone(),
        Expr::Field(f) => f.raw.clone(),
        Expr::Qualified(q) => format!("(qual {})", q.raw),
        Expr::Parameter(p) => format!("(param {})", p.raw),
        Expr::Unary(u) => format!("({} {})", u.op.symbol().to_lowercase(), sexpr(&u.operand)),
        Expr::Binary(b) => format!("({} {} {})", b.op.symbol(), sexpr(&b.left), sexpr(&b.right)),
        Expr::In(e) => format!("(in {} {})", sexpr(&e.value), target(&e.target)),
        Expr::If(e) => {
            let mut s = "(if".to_owned();
            for b in &e.branches {
                s += &format!(" {} {}", sexpr(&b.condition), sexpr(&b.then));
            }
            if let Some(o) = &e.otherwise {
                s += &format!(" else {}", sexpr(o));
            }
            s + ")"
        }
        Expr::Case(e) => {
            let mut s = format!("(case {}", sexpr(&e.subject));
            for a in &e.arms {
                let test = match &a.test {
                    CaseTest::Value(v) => sexpr(v),
                    CaseTest::In(t) => format!("in {}", target(t)),
                };
                s += &format!(" (when {test} {})", sexpr(&a.result));
            }
            if let Some(o) = &e.otherwise {
                s += &format!(" else {}", sexpr(o));
            }
            s + ")"
        }
        Expr::Call(c) => {
            if c.args.is_empty() {
                format!("({})", c.name)
            } else {
                format!("({} {})", c.name, list(&c.args))
            }
        }
        Expr::Lod(l) => format!(
            "({:?} ({}) {})",
            l.kind,
            list(&l.dimensions),
            sexpr(&l.body)
        )
        .to_lowercase(),
        Expr::Paren(p) => format!("(paren {})", sexpr(&p.inner)),
        Expr::Invalid(_) => "!".to_owned(),
    }
}

/// Parses a formula that must have no errors or warnings.
fn clean(text: &str) -> Expr {
    let parsed = parse(text);
    assert!(
        parsed.diagnostics.is_empty(),
        "{text}: {:#?}",
        parsed.diagnostics
    );
    parsed.expr.unwrap()
}

fn shape(text: &str) -> String {
    sexpr(&clean(text))
}

/// The codes, severities and spans of the diagnostics.
fn diags(parsed: &Parsed) -> Vec<(String, Severity, Span)> {
    parsed
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.code.to_string(),
                d.severity,
                d.location.as_ref().unwrap().span,
            )
        })
        .collect()
}

fn one_error(text: &str, code: DiagnosticCode, start: u64, end: u64) -> Parsed {
    let parsed = parse(text);
    assert_eq!(
        diags(&parsed),
        [(code.to_string(), Severity::Error, Span::new(start, end))],
        "{text}: {:#?}",
        parsed.diagnostics
    );
    parsed
}

fn codes_of(parsed: &Parsed) -> Vec<String> {
    parsed
        .diagnostics
        .iter()
        .map(|d| d.code.to_string())
        .collect()
}

#[test]
fn precedence_follows_the_operator_table() {
    for (text, expected) in [
        ("1 + 2 * 3", "(+ 1 (* 2 3))"),
        ("1 * 2 + 3", "(+ (* 1 2) 3)"),
        ("1 - 2 - 3", "(- (- 1 2) 3)"),
        ("8 / 4 / 2", "(/ (/ 8 4) 2)"),
        ("7 % 3 * 2", "(* (% 7 3) 2)"),
        ("2 ^ 3 ^ 2", "(^ (^ 2 3) 2)"),
        ("2 * 3 ^ 2", "(* 2 (^ 3 2))"),
        ("-2 ^ 2", "(^ (- 2) 2)"),
        ("-[a] * [b]", "(* (- [a]) [b])"),
        ("[a] * -[b]", "(* [a] (- [b]))"),
        ("- - 1", "(- (- 1))"),
        ("--1", "(- (- 1))"),
        ("[a] % 2 = 0", "(= (% [a] 2) 0)"),
        ("1 + 2 < 3 * 4", "(< (+ 1 2) (* 3 4))"),
        ("[a] < [b] = [c]", "(= (< [a] [b]) [c])"),
        ("[a] OR [b] AND [c]", "(OR [a] (AND [b] [c]))"),
        ("[a] AND [b] OR [c]", "(OR (AND [a] [b]) [c])"),
        ("[a] OR [b] OR [c]", "(OR (OR [a] [b]) [c])"),
        ("NOT [a] = [b]", "(not (= [a] [b]))"),
        ("NOT [a] AND [b]", "(AND (not [a]) [b])"),
        ("NOT [a] + 1 > 2", "(not (> (+ [a] 1) 2))"),
        ("NOT NOT [a]", "(not (not [a]))"),
        ("NOT([a] = [b])", "(not (paren (= [a] [b])))"),
        ("[a] = NOT [b] AND [c]", "(AND (= [a] (not [b])) [c])"),
        ("[a] * NOT [b] + [c]", "(* [a] (not (+ [b] [c])))"),
        ("-NOT [a] + [b]", "(- (not (+ [a] [b])))"),
        ("[a] IN (1, 2) AND [b]", "(AND (in [a] (list 1 2)) [b])"),
        ("[a] + 1 IN (2, 3)", "(in (+ [a] 1) (list 2 3))"),
        ("[a] IN [s] OR [b]", "(OR (in [a] [s]) [b])"),
        ("[a] IN [b] + [c]", "(in [a] (+ [b] [c]))"),
        ("[a] = [b] IN (TRUE)", "(in (= [a] [b]) (list TRUE))"),
        ("NOT [a] IN ('x')", "(not (in [a] (list 'x')))"),
        ("[a] IN (1) + 2", "(+ (in [a] (list 1)) 2)"),
        (
            "1 + 2 < 3 * 4 OR NOT [x] AND [y] <> 5",
            "(OR (< (+ 1 2) (* 3 4)) (AND (not [x]) (<> [y] 5)))",
        ),
        ("(1 + 2) * 3", "(* (paren (+ 1 2)) 3)"),
        ("((1))", "(paren (paren 1))"),
    ] {
        assert_eq!(shape(text), expected, "{text}");
    }
}

#[test]
fn every_comparison_operator_is_kept_as_written() {
    for op in ["=", "==", "!=", "<>", "<", "<=", ">", ">="] {
        let text = format!("[a] {op} [b] {op} [c]");
        assert_eq!(shape(&text), format!("({op} ({op} [a] [b]) [c])"));
        assert_eq!(print(&clean(&text)), text);
    }
    assert_eq!(shape("1<2"), "(< 1 2)");
    assert_eq!(shape("1<>2"), "(<> 1 2)");
    assert_eq!(shape("1>=2"), "(>= 1 2)");
}

#[test]
fn keywords_are_case_insensitive() {
    assert_eq!(
        shape("if [a] and not [b] then true elseIf [c] Or [d] tHeN null else FALSE end"),
        "(if (AND [a] (not [b])) TRUE (OR [c] [d]) NULL else FALSE)"
    );
    assert_eq!(
        shape("case [a] when 1 then 'x' when in (2, 3) then 'y' Else 'z' End"),
        "(case [a] (when 1 'x') (when in (list 2 3) 'y') else 'z')"
    );
    assert_eq!(shape("[a] in ('p')"), "(in [a] (list 'p'))");
}

#[test]
fn numbers() {
    for (text, kind, value) in [
        ("0", NumberKind::Integer, 0.0),
        ("42", NumberKind::Integer, 42.0),
        ("1.5", NumberKind::Real, 1.5),
        (".25", NumberKind::Real, 0.25),
        ("5.", NumberKind::Real, 5.0),
        ("1e3", NumberKind::Real, 1000.0),
        ("1.5E-3", NumberKind::Real, 0.0015),
        ("2e+2", NumberKind::Real, 200.0),
    ] {
        let Expr::Number(n) = clean(text) else {
            panic!("{text}")
        };
        assert_eq!((n.raw.as_str(), n.kind), (text, kind));
        assert!((n.as_f64().unwrap() - value).abs() < 1e-12, "{text}");
    }
    let Expr::Number(n) = clean("9223372036854775807") else {
        panic!()
    };
    assert_eq!(n.as_i64(), Some(i64::MAX));
    // `e` without a digit after it is not an exponent.
    one_error("1e", codes::TRAILING_INPUT, 1, 2);
}

#[test]
fn strings_double_their_quote_and_have_no_backslash_escapes() {
    for (text, value, quote) in [
        ("'abc'", "abc", Quote::Single),
        ("\"abc\"", "abc", Quote::Double),
        ("''", "", Quote::Single),
        ("'it''s'", "it's", Quote::Single),
        ("\"say \"\"hi\"\"\"", "say \"hi\"", Quote::Double),
        ("\"it's\"", "it's", Quote::Double),
        ("'say \"hi\"'", "say \"hi\"", Quote::Single),
        ("'a\\nb'", "a\\nb", Quote::Single),
        ("'line\r\nbreak'", "line\r\nbreak", Quote::Single),
        ("'naïve – ✓'", "naïve – ✓", Quote::Single),
        ("'// not a comment'", "// not a comment", Quote::Single),
    ] {
        let Expr::String(s) = clean(text) else {
            panic!("{text}")
        };
        assert_eq!(
            (s.raw.as_str(), s.value.as_str(), s.quote),
            (text, value, quote)
        );
    }
}

#[test]
fn booleans_and_null() {
    assert_eq!(shape("true"), "TRUE");
    assert_eq!(shape("False"), "FALSE");
    assert_eq!(shape("Null"), "NULL");
    assert!(matches!(clean("NULL"), Expr::Null(_)));
}

#[test]
fn dates() {
    let value = |text: &str| {
        let Expr::Date(d) = clean(text) else {
            panic!("{text}")
        };
        assert_eq!(d.raw, text);
        let v = d.value.unwrap();
        let time = v.time.map(|t| (t.hour, t.minute, t.second));
        (v.year, v.month, v.day, time)
    };
    assert_eq!(value("#2024-01-31#"), (2024, 1, 31, None));
    assert_eq!(value("#2024-1-5#"), (2024, 1, 5, None));
    assert_eq!(
        value("#2024-02-29 13:45:07#"),
        (2024, 2, 29, Some((13, 45, 7)))
    );
    assert_eq!(value("#2024-02-29T08:05#"), (2024, 2, 29, Some((8, 5, 0))));
    assert_eq!(value("#January 31, 2024#"), (2024, 1, 31, None));
    assert_eq!(value("#Aug 22, 2005#"), (2005, 8, 22, None));
    assert_eq!(
        value("#January 23, 1972 12:32:00 AM#"),
        (1972, 1, 23, Some((0, 32, 0)))
    );
    assert_eq!(
        value("#Jan 2, 2020 1:05 pm#"),
        (2020, 1, 2, Some((13, 5, 0)))
    );

    // Locale-dependent forms are kept without a value, with a note.
    let parsed = parse("#03/04/2024#");
    assert_eq!(
        diags(&parsed),
        [(
            codes::DATE_NOT_INTERPRETED.to_string(),
            Severity::Info,
            Span::new(0, 12)
        )]
    );
    let Some(Expr::Date(d)) = parsed.expr else {
        panic!()
    };
    assert_eq!((d.raw.as_str(), d.value), ("#03/04/2024#", None));

    for text in [
        "#2023-02-29#",
        "#2024-13-01#",
        "#2024-01-01 24:00#",
        "#Feb 30, 2024#",
    ] {
        let parsed = parse(text);
        assert_eq!(
            diags(&parsed),
            [(
                codes::INVALID_DATE.to_string(),
                Severity::Warning,
                Span::new(0, text.len() as u64)
            )],
            "{text}"
        );
    }
}

#[test]
fn references() {
    let Expr::Field(f) = clean("[Widget Date]") else {
        panic!()
    };
    assert_eq!(
        (f.raw.as_str(), f.name.as_str(), f.bare),
        ("[Widget Date]", "Widget Date", false)
    );

    let Expr::Field(f) = clean("[a]]b [c]]]") else {
        panic!()
    };
    assert_eq!(f.name, "a]b [c]");

    let Expr::Field(f) = clean("[ spaced (x) ]") else {
        panic!()
    };
    assert_eq!(f.name, " spaced (x) ");

    let Expr::Field(f) = clean("Gizmos") else {
        panic!()
    };
    assert_eq!(
        (f.raw.as_str(), f.name.as_str(), f.bare),
        ("Gizmos", "Gizmos", true)
    );

    let Expr::Qualified(q) = clean("[Sample Source].[Region]") else {
        panic!()
    };
    assert_eq!(
        (q.raw.as_str(), q.qualifier.as_str(), q.name.as_str()),
        ("[Sample Source].[Region]", "Sample Source", "Region")
    );
    assert_eq!(q.span, Span::new(0, 24));

    // Whitespace around the dot is allowed and normalized away in `raw`.
    let Expr::Qualified(q) = clean("[s] . [f]") else {
        panic!()
    };
    assert_eq!((q.raw.as_str(), q.span), ("[s].[f]", Span::new(0, 9)));

    let Expr::Parameter(p) = clean("[Parameters].[Top N]") else {
        panic!()
    };
    assert_eq!(
        (p.raw.as_str(), p.name.as_str()),
        ("[Parameters].[Top N]", "Top N")
    );

    // The parameter qualifier is matched exactly.
    assert!(matches!(clean("[parameters].[Top N]"), Expr::Qualified(_)));
    assert!(matches!(clean("[Parameters]"), Expr::Field(_)));
}

#[test]
fn calls_resolve_against_the_function_table() {
    let Expr::Call(c) = clean("sum([a])") else {
        panic!()
    };
    let f = c.function.unwrap();
    assert_eq!((c.name.as_str(), f.name.as_str()), ("sum", "SUM"));
    assert_eq!(f.category, FunctionCategory::Aggregate);
    assert!(f.aggregate && !f.table_calculation);

    let Expr::Call(c) = clean("Max(1, 2)") else {
        panic!()
    };
    let f = c.function.unwrap();
    assert_eq!(f.category, FunctionCategory::Number);
    assert!(!f.aggregate);

    let Expr::Call(c) = clean("NOW()") else {
        panic!()
    };
    assert!(c.args.is_empty() && c.function.unwrap().clock);

    assert_eq!(shape("IIF([a], 1, 2)"), "(IIF [a] 1 2)");
    assert_eq!(shape("IIF([a], 1, 2, 3)"), "(IIF [a] 1 2 3)");
    assert_eq!(
        shape("RANK_UNIQUE(SUM([a]), 'desc')"),
        "(RANK_UNIQUE (SUM [a]) 'desc')"
    );
    assert_eq!(shape("ROUND([a], -2)"), "(ROUND [a] (- 2))");
    assert_eq!(
        shape("WINDOW_SUM(SUM([a]), -2, 0)"),
        "(WINDOW_SUM (SUM [a]) (- 2) 0)"
    );
    assert_eq!(shape("ZN ( [a] )"), "(ZN [a])");
}

#[test]
fn unknown_functions_and_wrong_arity_are_warnings() {
    let parsed = parse("FROBNICATE([a]) + 1");
    assert_eq!(
        diags(&parsed),
        [(
            codes::UNKNOWN_FUNCTION.to_string(),
            Severity::Warning,
            Span::new(0, 10)
        )]
    );
    assert!(
        parsed.diagnostics.as_slice()[0]
            .message
            .contains("FROBNICATE")
    );
    let Some(Expr::Binary(b)) = parsed.expr else {
        panic!()
    };
    let Expr::Call(c) = *b.left else { panic!() };
    assert_eq!((c.name.as_str(), c.function), ("FROBNICATE", None));

    let parsed = parse("LEFT([a])");
    assert_eq!(
        diags(&parsed),
        [(
            codes::WRONG_ARGUMENT_COUNT.to_string(),
            Severity::Warning,
            Span::new(0, 4)
        )]
    );
    assert!(
        parsed.diagnostics.as_slice()[0]
            .message
            .contains("2 arguments")
    );
    let Some(Expr::Call(c)) = parsed.expr else {
        panic!()
    };
    assert_eq!(c.function.unwrap().name, "LEFT");
}

#[test]
fn level_of_detail_expressions() {
    for (text, expected) in [
        ("{FIXED [a], [b] : SUM([c])}", "(fixed ([a] [b]) (sum [c]))"),
        ("{ include [a] : sum([c]) }", "(include ([a]) (sum [c]))"),
        ("{EXCLUDE [a]: AVG([b])}", "(exclude ([a]) (avg [b]))"),
        ("{FIXED : MIN([d])}", "(fixed () (min [d]))"),
        ("{MAX([d])}", "(table () (max [d]))"),
        ("{ COUNTD([d]) }", "(table () (countd [d]))"),
        (
            "{FIXED DATETRUNC('month', [d]), [e] : SUM([s])}",
            "(fixed ((datetrunc 'month' [d]) [e]) (sum [s]))",
        ),
        (
            "{FIXED [a] : SUM({INCLUDE [b] : MAX({EXCLUDE [c] : MIN([d])})})}",
            "(fixed ([a]) (sum (include ([b]) (max (exclude ([c]) (min [d]))))))",
        ),
        (
            "{FIXED [a] : SUM([s])} / {SUM([s])}",
            "(/ (fixed ([a]) (sum [s])) (table () (sum [s])))",
        ),
        ("{[a] + 1}", "(table () (+ [a] 1))"),
        // The keywords are recognised by what follows them, and are never function names.
        (
            "{FIXED ([a]) : SUM([b])}",
            "(fixed ((paren [a])) (sum [b]))",
        ),
        ("{Fixed [a]:1}", "(fixed ([a]) 1)"),
        ("{fixed}", "(table () fixed)"),
        ("{include + 1}", "(table () (+ include 1))"),
        ("{exclude IN (1)}", "(table () (in exclude (list 1)))"),
        ("{INCLUDE -[a] : 1}", "(include ((- [a])) 1)"),
        (
            "{FIXED [a] = 1, [b] IN (2) : 3}",
            "(fixed ((= [a] 1) (in [b] (list 2))) 3)",
        ),
        ("{fixed + {FIXED : 1}}", "(table () (+ fixed (fixed () 1)))"),
    ] {
        assert_eq!(shape(text), expected, "{text}");
    }
    let Expr::Lod(l) = clean("{exclude [a] : SUM([b])}") else {
        panic!()
    };
    assert_eq!((l.kind, l.span), (LodKind::Exclude, Span::new(0, 24)));
}

#[test]
fn conditionals() {
    assert_eq!(
        shape("IF [a] > 1 THEN 'x' ELSEIF [a] > 0 THEN 'y' ELSEIF [b] THEN 'w' ELSE 'z' END"),
        "(if (> [a] 1) 'x' (> [a] 0) 'y' [b] 'w' else 'z')"
    );
    assert_eq!(shape("IF [a] THEN 1 END"), "(if [a] 1)");
    assert_eq!(
        shape("IF IF [a] THEN [b] END THEN 1 END"),
        "(if (if [a] [b]) 1)"
    );
    assert_eq!(
        shape("CASE [a] WHEN 'x' THEN 1 WHEN 'y' THEN 2 END"),
        "(case [a] (when 'x' 1) (when 'y' 2))"
    );
    assert_eq!(
        shape("CASE LEFT([a], 1) WHEN IN ('x', 'y') THEN 1 WHEN IN [s] THEN 2 ELSE 3 END"),
        "(case (LEFT [a] 1) (when in (list 'x' 'y') 1) (when in [s] 2) else 3)"
    );
    let Expr::If(e) = clean("IF [a] THEN 1 ELSEIF [b] THEN 2 END") else {
        panic!()
    };
    assert_eq!(e.span, Span::new(0, 35));
    assert_eq!(e.branches[0].span, Span::new(0, 13));
    assert_eq!(e.branches[1].span, Span::new(14, 31));
}

#[test]
fn spans_are_exact_byte_ranges() {
    let text = "SUM([ä]) + -2 * ( [b] )";
    let Expr::Binary(add) = clean(text) else {
        panic!()
    };
    assert_eq!(add.span, Span::new(0, text.len() as u64));
    assert_eq!(add.left.span(), Span::new(0, 9));
    let Expr::Binary(mul) = *add.right else {
        panic!()
    };
    assert_eq!(mul.span, Span::new(12, 24));
    assert_eq!(mul.left.span(), Span::new(12, 14));
    assert_eq!(mul.right.span(), Span::new(17, 24));

    let Expr::In(e) = clean("[a] IN (1, 2) ") else {
        panic!()
    };
    assert_eq!(e.span, Span::new(0, 13));
    let InTarget::List(l) = e.target else {
        panic!()
    };
    assert_eq!(l.span, Span::new(7, 13));
}

#[test]
fn comments_are_kept_beside_the_tree() {
    let text = "// heading\r\nSUM([a]) /* inline */ + 1 // tail";
    let parsed = parse(text);
    assert!(parsed.diagnostics.is_empty());
    let comments: Vec<_> = parsed
        .comments
        .iter()
        .map(|c| (c.text.as_str(), c.span))
        .collect();
    assert_eq!(
        comments,
        [
            ("// heading", Span::new(0, 10)),
            ("/* inline */", Span::new(21, 33)),
            ("// tail", Span::new(38, 45)),
        ]
    );
    assert_eq!(sexpr(parsed.expr.as_ref().unwrap()), "(+ (SUM [a]) 1)");
}

#[test]
fn empty_formulas() {
    for text in ["", "   \r\n\t", "// nothing here", "/* nor */ // here"] {
        let parsed = parse(text);
        assert_eq!(parsed.expr, None, "{text:?}");
        assert_eq!(
            diags(&parsed),
            [(
                codes::EMPTY_FORMULA.to_string(),
                Severity::Error,
                Span::new(0, text.len() as u64)
            )],
            "{text:?}"
        );
    }
}

#[test]
fn syntax_errors_have_exact_spans() {
    one_error("1 +", codes::EXPECTED_EXPRESSION, 3, 3);
    one_error("1 + * 2", codes::EXPECTED_EXPRESSION, 4, 5);
    one_error("SUM([a]", codes::EXPECTED_TOKEN, 7, 7);
    one_error("SUM([a] [b])", codes::EXPECTED_TOKEN, 8, 11);
    one_error("(1 + 2", codes::EXPECTED_TOKEN, 6, 6);
    one_error("IF [a] THEN 1", codes::EXPECTED_TOKEN, 13, 13);
    one_error("IF [a] 1 END", codes::EXPECTED_TOKEN, 7, 8);
    one_error("CASE [a] END", codes::CASE_WITHOUT_WHEN, 9, 12);
    one_error("[a] IN ()", codes::EMPTY_IN_LIST, 7, 9);
    one_error("+1", codes::UNARY_PLUS, 0, 1);
    one_error("1 2", codes::TRAILING_INPUT, 2, 3);
    one_error("[a]) + 1", codes::TRAILING_INPUT, 3, 4);
    one_error("{FIXED [a] SUM([b])}", codes::EXPECTED_TOKEN, 11, 14);
    one_error("{FIXED [a] : SUM([b])", codes::EXPECTED_TOKEN, 21, 21);
    one_error("[a].", codes::EXPECTED_TOKEN, 4, 4);
    one_error("[a].b", codes::EXPECTED_TOKEN, 4, 5);
    one_error("IF THEN 1 END", codes::EXPECTED_EXPRESSION, 3, 7);
    one_error("NOT", codes::EXPECTED_EXPRESSION, 3, 3);
    one_error("[a] IN", codes::EXPECTED_EXPRESSION, 6, 6);
    one_error("END", codes::EXPECTED_EXPRESSION, 0, 3);

    let parsed = parse("SUM([a]");
    assert_eq!(
        parsed.diagnostics.as_slice()[0].message,
        "expected `,` or `)`, found the end of the formula"
    );
}

#[test]
fn lexical_errors_are_reported_once() {
    one_error("'abc", codes::UNTERMINATED_STRING, 0, 4);
    one_error("[a] + 'abc", codes::UNTERMINATED_STRING, 6, 10);
    one_error("[abc + 1", codes::UNTERMINATED_FIELD, 0, 8);
    one_error("#2024-01-01 + 1", codes::UNTERMINATED_DATE, 0, 15);
    one_error("1 /* abc", codes::UNTERMINATED_COMMENT, 2, 8);
    one_error("[a] $ [b]", codes::UNEXPECTED_CHARACTER, 4, 5);
    one_error("[a] + $", codes::UNEXPECTED_CHARACTER, 6, 7);
    one_error("SUM($)", codes::UNEXPECTED_CHARACTER, 4, 5);
}

#[test]
fn errors_recover_and_keep_the_rest_of_the_tree() {
    // One error per broken part, and the well-formed parts are still there.
    let parsed = parse("IF THEN 1 ELSEIF [b] THEN ELSE SUM([c]) END");
    assert_eq!(
        diags(&parsed),
        [
            (
                codes::EXPECTED_EXPRESSION.to_string(),
                Severity::Error,
                Span::new(3, 7)
            ),
            (
                codes::EXPECTED_EXPRESSION.to_string(),
                Severity::Error,
                Span::new(26, 30)
            ),
        ]
    );
    assert_eq!(
        sexpr(parsed.expr.as_ref().unwrap()),
        "(if ! 1 [b] ! else (SUM [c]))"
    );

    let parsed = parse("f(1,,2) + SUM(, [a])");
    // `f` is unknown, and SUM gets two arguments (the first one missing).
    assert_eq!(
        codes_of(&parsed),
        ["CALC0010", "CALC0010", "CALC0030", "CALC0031"]
    );
    assert_eq!(
        sexpr(parsed.expr.as_ref().unwrap()),
        "(+ (f 1 ! 2) (SUM ! [a]))"
    );

    let parsed = parse("{FIXED [a] : SUM([b]) + } * 2");
    assert_eq!(codes_of(&parsed), ["CALC0010"]);
    assert_eq!(
        sexpr(parsed.expr.as_ref().unwrap()),
        "(* (fixed ([a]) (+ (sum [b]) !)) 2)"
    );
}

#[test]
fn nesting_is_bounded() {
    let nested = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let ok = parse(&nested(rfm_calc::MAX_DEPTH - 1));
    assert!(ok.diagnostics.is_empty());
    assert_eq!(
        rfm_calc::height(ok.expr.as_ref().unwrap()),
        rfm_calc::MAX_DEPTH
    );

    let parsed = parse(&nested(rfm_calc::MAX_DEPTH));
    assert_eq!(codes_of(&parsed), [codes::TOO_DEEP.to_string()]);

    // Long operator chains count as nesting too: they build a tree as tall as the chain.
    let chain = |n: usize| vec!["1"; n].join(" + ");
    let ok = parse(&chain(rfm_calc::MAX_DEPTH));
    assert!(ok.diagnostics.is_empty());
    assert_eq!(
        rfm_calc::height(ok.expr.as_ref().unwrap()),
        rfm_calc::MAX_DEPTH
    );
    let parsed = parse(&chain(rfm_calc::MAX_DEPTH + 1));
    assert_eq!(codes_of(&parsed), [codes::TOO_DEEP.to_string()]);

    // A chain after a tall operand pushes the whole operand down one level per operator.
    let tall_then_chain =
        |parens: usize, ops: usize| format!("{}{}", nested(parens), " + 1".repeat(ops));
    for (parens, ops) in [(250, 5), (1, 254), (127, 128)] {
        let parsed = parse(&tall_then_chain(parens, ops));
        assert!(parsed.diagnostics.is_empty(), "{parens} {ops}");
        assert_eq!(
            rfm_calc::height(parsed.expr.as_ref().unwrap()),
            rfm_calc::MAX_DEPTH
        );
        let parsed = parse(&tall_then_chain(parens, ops + 1));
        assert_eq!(codes_of(&parsed), [codes::TOO_DEEP.to_string()]);
    }
    // Every accepted tree, whatever its shape, is at most `MAX_DEPTH` tall.
    let parsed = parse(&tall_then_chain(rfm_calc::MAX_DEPTH - 1, 300));
    assert_eq!(codes_of(&parsed), [codes::TOO_DEEP.to_string()]);
    assert!(rfm_calc::height(parsed.expr.as_ref().unwrap()) <= rfm_calc::MAX_DEPTH);
}

#[test]
fn deep_formulas_fit_in_a_small_stack() {
    // The deepest formula of each recursive form, parsed, printed, analysed and serialized on a
    // thread with a 1 MiB stack (the size of the main thread on Windows).
    let n = rfm_calc::MAX_DEPTH - 1;
    let forms = [
        format!("{}1{}", "(".repeat(n), ")".repeat(n)),
        format!("{}1{}", "ABS(".repeat(n), ")".repeat(n)),
        format!("{}1{}", "{FIXED [a] : ".repeat(n), "}".repeat(n)),
        format!("{}1{}", "IF [a] THEN ".repeat(n), " END".repeat(n)),
        format!("{}1{}", "CASE [a] WHEN 1 THEN ".repeat(n), " END".repeat(n)),
        format!("{}1", "-".repeat(n)),
        format!("{}[a]", "NOT ".repeat(n)),
        format!("{}1", "[a] IN ".repeat(n)),
        format!("{}1{}", "[a] IN (".repeat(n), ")".repeat(n)),
        vec!["1"; n + 1].join(" ^ "),
        format!("{}1{}", "1 + (".repeat(n / 2), ")".repeat(n / 2)),
        format!(
            "{}1{}{}",
            "(".repeat(n / 2),
            ")".repeat(n / 2),
            " + 1".repeat(n / 2)
        ),
    ];
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            for text in &forms {
                let parsed = parse(text);
                assert!(!parsed.has_errors(), "{}", &text[..40]);
                let expr = parsed.expr.as_ref().unwrap();
                let printed = print(expr);
                let reparsed = parse(&printed).expr.unwrap();
                assert_eq!(reparsed.without_spans(), expr.without_spans());
                let _ = rfm_calc::features(expr);
                let _ = rfm_calc::references(expr);
                let _ = serde_json::to_string(&parsed).unwrap();
                drop(parsed);
                // One level more is rejected without overflowing.
                let deeper = parse(&format!("({text})"));
                let _ = serde_json::to_string(&deeper).unwrap();
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn input_size_is_bounded() {
    let text = "1".repeat(rfm_calc::MAX_INPUT_BYTES + 1);
    let parsed = parse(&text);
    assert_eq!(parsed.expr, None);
    assert_eq!(codes_of(&parsed), [codes::TOO_LARGE.to_string()]);
}

#[test]
fn diagnostics_carry_line_and_column() {
    let parsed = parse("IF [a]\r\nTHEN 1 +\n  ELSE é $\nEND");
    assert_eq!(codes_of(&parsed), ["CALC0001", "CALC0010"]);
    let positions: Vec<_> = parsed
        .diagnostics
        .iter()
        .map(|d| {
            let l = d.location.as_ref().unwrap();
            (l.line, l.column)
        })
        .collect();
    // `$` is a stray character; `ELSE` is not an expression.
    assert_eq!(positions, [(3, 10), (3, 3)]);
}
