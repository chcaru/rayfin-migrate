#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Variants of the synthetic level-of-detail workbook (`fixtures/lod_variants.twb`) with
//! hostile names and values: quotes, brackets, backticks, backslashes and comment markers in
//! data source, field and calculation names, filter members and string literals, and names the
//! emitters reserve for themselves. Every name must reach the DAX and the Spark SQL quoted, so
//! that no part of it is read as code; a name that cannot be made safe must block.

use std::io::Cursor;

use rfm_ir::plan::{DataPlan, LodRealization};
use rfm_plan::{NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/lod_variants.twb");

/// Plans the fixture after each `(from, to)` replacement of its XML.
fn plan_variant(replacements: &[(&str, &str)]) -> DataPlan {
    let mut xml = FIXTURE.replace("\r\n", "\n");
    for (from, to) in replacements {
        assert!(xml.contains(from), "the fixture has no {from}");
        xml = xml.replace(from, to);
    }
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Variants.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

fn planned(plan: &DataPlan) -> Vec<&str> {
    plan.worksheets
        .iter()
        .filter(|w| w.query.is_some())
        .map(|w| w.name.as_str())
        .collect()
}

/// Reads `text` as DAX tokens and fails on a comment outside a literal, or a string, quoted
/// table name or bracketed name that does not end.
fn check_dax(text: &str) -> Result<(), String> {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let next = chars.get(i + 1).copied();
        match chars[i] {
            open @ ('"' | '\'' | '[') => {
                let close = if open == '[' { ']' } else { open };
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(format!("unterminated {open} in {text}")),
                        Some(c) if *c == close && chars.get(i + 1) == Some(&close) => i += 2,
                        Some(c) if *c == close => break,
                        Some(_) => i += 1,
                    }
                }
            }
            '-' if next == Some('-') => return Err(format!("a comment at {i} in {text}")),
            '/' if matches!(next, Some('/' | '*')) => {
                return Err(format!("a comment at {i} in {text}"));
            }
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

/// Reads `text` as Spark SQL tokens and fails on a comment or statement separator outside a
/// literal, or a literal or quoted identifier that does not end.
fn check_spark(text: &str) -> Result<(), String> {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let next = chars.get(i + 1).copied();
        match chars[i] {
            quote @ ('\'' | '"') => {
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(format!("unterminated {quote} in {text}")),
                        Some('\\') => i += 2,
                        Some(c) if *c == quote => break,
                        Some(_) => i += 1,
                    }
                }
            }
            '`' => {
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(format!("unterminated ` in {text}")),
                        Some('`') if chars.get(i + 1) == Some(&'`') => i += 2,
                        Some('`') => break,
                        Some(_) => i += 1,
                    }
                }
            }
            '-' if next == Some('-') => return Err(format!("a comment at {i} in {text}")),
            '/' if next == Some('*') => return Err(format!("a comment at {i} in {text}")),
            ';' => return Err(format!("a statement separator at {i} in {text}")),
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

fn check_emitted(plan: &DataPlan) -> (String, String) {
    let mut all_dax = String::new();
    for w in &plan.worksheets {
        if let Some(q) = &w.query {
            let dax = rfm_plan::dax::query(q).unwrap();
            check_dax(&dax).unwrap();
            all_dax.push_str(&dax);
        }
    }
    let mut all_sql = String::new();
    for design in &plan.designs {
        for table in rfm_plan::sql::derive_sql(design).unwrap() {
            check_spark(&table.sql).unwrap();
            all_sql.push_str(&table.sql);
        }
    }
    (all_dax, all_sql)
}

#[test]
fn the_checks_catch_what_they_look_for() {
    assert!(check_dax("'a''b'[c]]d] + \"e\"\"f\"").is_ok());
    assert!(check_dax("(--5)").is_err());
    assert!(check_dax("[a] // b").is_err());
    assert!(check_dax("'a'b'").is_err());
    assert!(check_spark("`a``b` = 'c\\'d' AND \"e\"").is_ok());
    assert!(check_spark("'a' -- b'").is_err());
    assert!(check_spark("1; DROP TABLE t").is_err());
    assert!(check_spark("`a`b`").is_err());
}

#[test]
fn hostile_names_and_values_are_quoted_in_both_emitters() {
    let baseline = plan_variant(&[]);
    let hostile = plan_variant(&[
        // The data source's caption becomes the model table's name.
        ("caption='Shop'", "caption='Sh&apos;op]&quot;-- /*'"),
        // A calculation's caption becomes a model column's name (FIXED) or a measure's.
        (
            "caption='Fixed Area'",
            "caption='Fixed ]] Ar&apos;ea -- &quot;x&quot;'",
        ),
        (
            "caption='Include Client'",
            "caption='Incl`ude &apos;Cl]ient&apos; // n'",
        ),
        // A field's name, wherever it is used.
        ("Line", "Li`n&apos;e&quot;"),
        // A filter member and a string literal of a calculation. A member with a backslash or a
        // double quote that is not escaped blocks (`quotedMember`, see below).
        (
            "member='&quot;North&quot;'",
            "member='&quot;No&apos;rth -- /*&quot;'",
        ),
        (
            "IF [Amount] &gt; 1000000 THEN",
            "IF [Amount] &gt; 1000000 AND NOT ISNULL(IFNULL([Area], &apos;O&apos;&apos;Brien\\ -- ;/*&apos;)) THEN",
        ),
    ]);
    assert_eq!(planned(&hostile), planned(&baseline));
    let (dax, sql) = check_emitted(&hostile);
    assert!(dax.contains("'Sh''op]\"-- /*'["), "{dax}");
    assert!(dax.contains("\"No'rth -- /*\""), "{dax}");
    assert!(sql.contains("'O\\'Brien\\\\ -- ;/*'"), "{sql}");
}

#[test]
fn a_filter_member_with_a_double_quote_inside_blocks_by_its_own_name() {
    // Tableau escapes a quote inside a member (an inch mark, say) with a backslash. One that is
    // not escaped must block under its own name rather than be read one way or the other.
    let baseline = plan_variant(&[]);
    let quoted = plan_variant(&[(
        "member='&quot;North&quot;'",
        "member='&quot;12&quot; North&quot;'",
    )]);
    let blocked: Vec<&str> = quoted
        .worksheets
        .iter()
        .filter(|w| w.blockers.iter().any(|b| b.construct == "quotedMember"))
        .map(|w| w.name.as_str())
        .collect();
    assert!(!blocked.is_empty());
    let mut expected = planned(&baseline);
    expected.retain(|name| !blocked.contains(name));
    assert_eq!(planned(&quoted), expected);
}

#[test]
fn a_filter_member_escaped_as_tableau_escapes_it_plans_as_its_text() {
    let escaped = plan_variant(&[(
        "member='&quot;North&quot;'",
        "member='&quot;12\\&quot; \\#No\\%rth\\\\&quot;'",
    )]);
    assert_eq!(planned(&escaped), planned(&plan_variant(&[])));
    let (dax, _) = check_emitted(&escaped);
    assert!(dax.contains(r#""12"" #No%rth\""#), "{dax}");
}

#[test]
fn names_the_query_uses_for_itself_are_never_model_or_measure_names() {
    let reserved = plan_variant(&[
        ("caption='Fixed Area'", "caption='@m1'"),
        ("caption='Fixed Client'", "caption='@ROWS'"),
        ("caption='Include Client'", "caption='@t1'"),
        ("caption='Exclude Channel'", "caption='@m2'"),
    ]);
    assert_eq!(planned(&reserved), planned(&plan_variant(&[])));
    let is_reserved = rfm_plan::dax::is_reserved_column;
    for design in &reserved.designs {
        for table in &design.tables {
            for c in &table.columns {
                assert!(!is_reserved(&c.name), "model column {}", c.name);
            }
        }
    }
    for q in reserved.worksheets.iter().filter_map(|w| w.query.as_ref()) {
        for m in &q.measures {
            assert!(!is_reserved(&m.name), "measure {}", m.name);
        }
        for l in &q.lods {
            assert!(!is_reserved(&l.name), "value {}", l.name);
        }
        for t in &q.table_calcs {
            assert!(!is_reserved(&t.name), "table calculation {}", t.name);
        }
    }
    check_emitted(&reserved);
}

#[test]
fn a_table_named_like_a_query_variable_blocks() {
    let plan = plan_variant(&[("caption='Shop'", "caption='__result'")]);
    for w in &plan.worksheets {
        assert!(w.query.is_none(), "{}", w.name);
    }
    let blocked = plan
        .worksheets
        .iter()
        .filter(|w| w.blockers.iter().any(|b| b.construct == "nameCollision"))
        .count();
    assert_eq!(blocked, planned(&plan_variant(&[])).len());
}

#[test]
fn no_measure_shares_a_name_with_a_column_a_later_worksheet_adds() {
    // Each FIXED calculation's caption (the name of its model column) is the name of a measure
    // or query-time value of another worksheet, so the name is taken in whichever order the
    // worksheets plan.
    let plan = plan_variant(&[
        ("caption='Fixed Client'", "caption='Exclude Channel (lod)'"),
        (
            "caption='Fixed Area Channel'",
            "caption='AVG(Include Client)'",
        ),
        ("caption='Fixed Area'", "caption='SUM(Rare Amount)'"),
    ]);
    assert!(
        plan.worksheets
            .iter()
            .any(|w| w.blockers.iter().any(|b| b.construct == "nameCollision"))
    );
    for w in &plan.worksheets {
        let Some(q) = &w.query else { continue };
        let design = plan
            .designs
            .iter()
            .find(|d| Some(&d.datasource) == w.datasource.as_ref())
            .unwrap();
        let columns: Vec<String> = design.tables[0]
            .columns
            .iter()
            .map(|c| c.name.to_ascii_lowercase())
            .collect();
        let defined = q
            .measures
            .iter()
            .map(|m| &m.name)
            .chain(q.lods.iter().filter_map(|l| match l.realization {
                LodRealization::Query { .. } => Some(&l.name),
                LodRealization::Column { .. } => None,
            }));
        for name in defined {
            assert!(
                !columns.contains(&name.to_ascii_lowercase()),
                "{}: {name}",
                w.name
            );
        }
    }
}

#[test]
fn an_aggregation_of_a_type_the_function_table_does_not_state_blocks() {
    // A FIXED value computed as a Spark window, a query-time INCLUDE value in DAX and a view
    // measure, each aggregating a date or a boolean. Both engines would accept some of these
    // (DAX SUM of a date column is a number of days), so the planner must refuse them.
    let plan = plan_variant(&[
        (
            "{FIXED [Area] : SUM([Amount])}",
            "{FIXED [Area] : SUM([Sold On])}",
        ),
        (
            "{INCLUDE [Client] : SUM([Amount])}",
            "{INCLUDE [Client] : AVG([Sold On])}",
        ),
        (
            "IF [Amount] &gt; 1000000 THEN [Amount] END",
            "[Amount] &gt; 1000000",
        ),
    ]);
    let constructs: Vec<&str> = plan
        .worksheets
        .iter()
        .flat_map(|w| w.blockers.iter().map(|b| b.construct.as_str()))
        .collect();
    for expected in [
        "spark:WINDOW SUM (date)",
        "dax:AGG AVG (date)",
        "dax:AGG SUM (boolean)",
    ] {
        assert!(constructs.contains(&expected), "{expected}: {constructs:?}");
    }
    for w in &plan.worksheets {
        let Some(q) = &w.query else { continue };
        for m in &q.measures {
            rfm_plan::functions::visit(&m.expr, &mut |e| {
                if let rfm_ir::plan::ExprNode::Aggregate { function, arg, .. } = &e.node {
                    assert!(
                        arg.value_type.is_numeric()
                            || !matches!(
                                function,
                                rfm_ir::semantic::AggregateFunction::Sum
                                    | rfm_ir::semantic::AggregateFunction::Avg
                            ),
                        "{}: {function:?} of {:?}",
                        w.name,
                        arg.value_type
                    );
                }
            });
        }
    }
}
