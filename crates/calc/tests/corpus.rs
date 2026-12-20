//! Every calculated-field formula in the corpus workbooks parses and round-trips through the
//! printer.
//!
//! The corpus is third-party content: this file asserts counts and properties only. When a
//! check fails, the formula is printed to stderr at test time; it is never stored.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};

use rfm_calc::{codes, features, parse, print, print_with_comments, references};
use rfm_ir::Severity;

/// Where a `<calculation>` element sits in the workbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// On a column of a data source of the workbook (a calculated field).
    DataSource,
    /// On a column of the `Parameters` data source (a parameter's value or list).
    Parameters,
    /// Anywhere else, such as the copies kept in each worksheet's data-source dependencies.
    Copy,
}

/// The formulas of every `<calculation class='tableau' formula='…'>` element.
fn formulas(xml: &str) -> Vec<(Place, String)> {
    let document = roxmltree::Document::parse(xml).unwrap();
    document
        .descendants()
        .filter(|node| {
            node.has_tag_name("calculation") && node.attribute("class") == Some("tableau")
        })
        .filter_map(|node| {
            let formula = node.attribute("formula")?;
            let column = node.parent().filter(|n| n.has_tag_name("column"));
            let datasource = column
                .and_then(|n| n.parent())
                .filter(|n| n.has_tag_name("datasource"));
            let top_level = datasource
                .and_then(|n| n.parent())
                .filter(|n| n.has_tag_name("datasources"))
                .and_then(|n| n.parent())
                .is_some_and(|n| n.has_tag_name("workbook"));
            let place = match datasource {
                Some(ds) if top_level && ds.attribute("name") == Some("Parameters") => {
                    Place::Parameters
                }
                Some(_) if top_level => Place::DataSource,
                _ => Place::Copy,
            };
            Some((place, formula.to_owned()))
        })
        .collect()
}

#[derive(Default)]
struct Stats {
    total: usize,
    by_place: BTreeMap<&'static str, usize>,
    distinct: BTreeSet<String>,
    failing: BTreeSet<String>,
    functions: BTreeSet<String>,
    unknown_functions: BTreeSet<String>,
    lod_kinds: BTreeSet<String>,
    max_lod_depth: u32,
    max_height: usize,
    max_len: usize,
    with_comments: usize,
    diagnostics: BTreeMap<String, usize>,
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one pass over the corpus with its report"
)]
fn every_corpus_formula_parses_and_round_trips() {
    let workbooks = rfm_testkit::corpus::all();
    let complete = workbooks.len() == rfm_testkit::corpus::manifest().workbooks.len();
    let mut stats = Stats::default();
    let mut problems = 0usize;

    for (id, path) in &workbooks {
        let workbook = rfm_tableau::open(path).unwrap_or_else(|e| panic!("{id}: {e}"));
        for (place, formula) in formulas(&workbook.xml) {
            stats.total += 1;
            *stats
                .by_place
                .entry(match place {
                    Place::DataSource => "data source",
                    Place::Parameters => "parameters",
                    Place::Copy => "copy",
                })
                .or_default() += 1;
            if !stats.distinct.insert(formula.clone()) {
                continue;
            }
            stats.max_len = stats.max_len.max(formula.len());

            let parsed = parse(&formula);
            for diagnostic in parsed.diagnostics.iter() {
                *stats
                    .diagnostics
                    .entry(format!("{} {:?}", diagnostic.code, diagnostic.severity))
                    .or_default() += 1;
            }
            if parsed.has_errors() {
                stats.failing.insert(formula.clone());
                let codes: Vec<String> = parsed
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == Severity::Error)
                    .map(|d| d.code.to_string())
                    .collect();
                eprintln!(
                    "[{id}] formula with errors {codes:?}:\n{formula}\n{:#?}",
                    parsed.diagnostics
                );
                continue;
            }
            let expr = parsed.expr.as_ref().unwrap();
            if !parsed.comments.is_empty() {
                stats.with_comments += 1;
            }

            // Round trip without comments, idempotence, and round trip with comments.
            let printed = print(expr);
            let reparsed = parse(&printed);
            let same = !reparsed.has_errors()
                && reparsed
                    .expr
                    .as_ref()
                    .map(rfm_ir::calc::Expr::without_spans)
                    == Some(expr.without_spans());
            let stable = same && print(reparsed.expr.as_ref().unwrap()) == printed;
            let printed_with = print_with_comments(expr, &parsed.comments);
            let reparsed_with = parse(&printed_with);
            let comments_kept = !reparsed_with.has_errors()
                && reparsed_with
                    .expr
                    .as_ref()
                    .map(rfm_ir::calc::Expr::without_spans)
                    == Some(expr.without_spans())
                && reparsed_with
                    .comments
                    .iter()
                    .map(|c| &c.text)
                    .eq(parsed.comments.iter().map(|c| &c.text));
            if !(same && stable && comments_kept) {
                problems += 1;
                eprintln!(
                    "[{id}] round trip failed (same tree: {same}, stable: {stable}, comments: \
                     {comments_kept}):\n{formula}\n--- printed ---\n{printed}\n--- with comments \
                     ---\n{printed_with}"
                );
            }

            let found = features(expr);
            let _ = references(expr);
            stats.functions.extend(found.functions.iter().cloned());
            stats
                .unknown_functions
                .extend(found.unknown_functions.iter().cloned());
            stats
                .lod_kinds
                .extend(found.lod_kinds.iter().map(|k| format!("{k:?}")));
            stats.max_lod_depth = stats.max_lod_depth.max(found.lod_depth);
            stats.max_height = stats.max_height.max(rfm_calc::height(expr));
        }
    }

    eprintln!("corpus calculation report (counts and language names only):");
    eprintln!("  workbooks: {} (complete: {complete})", workbooks.len());
    eprintln!("  formulas: {} ({:?})", stats.total, stats.by_place);
    eprintln!(
        "  distinct formulas: {}, with errors: {}, round-trip problems: {problems}",
        stats.distinct.len(),
        stats.failing.len()
    );
    eprintln!("  distinct formulas with comments: {}", stats.with_comments);
    eprintln!("  longest formula: {} bytes", stats.max_len);
    eprintln!(
        "  max tree height: {}, max LOD nesting: {}, LOD kinds: {:?}",
        stats.max_height, stats.max_lod_depth, stats.lod_kinds
    );
    eprintln!("  diagnostics by code: {:?}", stats.diagnostics);
    eprintln!("  functions ({}):", stats.functions.len());
    for name in &stats.functions {
        let in_table = !rfm_calc::functions::overloads(name).is_empty();
        eprintln!(
            "    {name}: {}",
            if in_table { "in table" } else { "UNKNOWN" }
        );
    }
    eprintln!("  unknown functions: {:?}", stats.unknown_functions);

    assert_eq!(problems, 0, "formulas that do not round-trip (see stderr)");
    assert!(
        stats.unknown_functions.is_empty(),
        "unknown functions: {:?}",
        stats.unknown_functions
    );
    assert!(
        !stats
            .diagnostics
            .keys()
            .any(|code| code.starts_with(&codes::WRONG_ARGUMENT_COUNT.to_string())),
        "calls with a wrong number of arguments (see stderr)"
    );

    if complete {
        // The census in docs/evidence.md: 297 calculated fields on the workbooks' data sources,
        // 27 parameter definitions, and the copies of both inside worksheets.
        assert_eq!(stats.by_place.get("data source"), Some(&297));
        assert_eq!(stats.by_place.get("parameters"), Some(&27));
        assert_eq!(stats.total, 1074);
        assert_eq!(stats.distinct.len(), 324);
        // Exactly one formula in the corpus is broken: a scratch note whose string literal is
        // never closed. Tableau stores it as written; the parser must report it, not guess.
        assert_eq!(stats.failing.len(), 1, "formulas with errors (see stderr)");
        let broken = parse(stats.failing.iter().next().unwrap());
        assert!(
            broken
                .diagnostics
                .iter()
                .any(|d| d.code == codes::UNTERMINATED_STRING),
            "the broken formula should be reported as an unterminated string"
        );
    } else {
        eprintln!("  corpus incomplete: count checks skipped");
    }
}
