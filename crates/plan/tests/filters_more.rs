#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Planning of a synthetic workbook (`fixtures/filters_more.twb`) with the filters added after
//! the first ones: top-N filters (ranked by a shown measure, a hidden one, an aggregate
//! calculation, on a dimension the view does not show, as a context filter, beside a context
//! filter and beside a dimension filter, with N set by a parameter, hostile names), a Viz in
//! Tooltip filter and its host, members escaped as Tableau escapes them, and the variants that
//! must block.
//!
//! The plans and each DAX query are snapshot-tested; the assertions name the rule each
//! worksheet exercises, and each deliberate violation is checked to change exactly what its
//! rule governs. Every name and value in the fixture is invented.

use std::fmt::Write as _;
use std::io::Cursor;

use rfm_ir::plan::{
    DataPlan, FilterOrigin, FilterPredicate, Literal, QueryFilter, QueryPlan, WorksheetPlan,
};
use rfm_ir::semantic::Stage;
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/filters_more.twb");

fn plan_xml(xml: &str, options: &PlanOptions) -> DataPlan {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "More.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, options).plan
}

fn default_plan() -> DataPlan {
    plan_xml(FIXTURE, &PlanOptions::default())
}

fn deviated(deviation: Deviation) -> DataPlan {
    plan_xml(
        FIXTURE,
        &PlanOptions {
            deviation: Some(deviation),
            ..PlanOptions::default()
        },
    )
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

fn query<'p>(plan: &'p DataPlan, name: &str) -> &'p QueryPlan {
    let w = sheet(plan, name);
    w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
}

fn dax(plan: &DataPlan, name: &str) -> String {
    rfm_plan::dax::query(query(plan, name)).unwrap()
}

/// The one top-N filter of a worksheet, and its predicate's parts.
fn top(plan: &DataPlan, name: &str) -> (QueryFilter, u64, String, Vec<String>) {
    let q = query(plan, name);
    let tops: Vec<&QueryFilter> = q
        .filters
        .iter()
        .filter(|f| matches!(f.predicate, FilterPredicate::Top { .. }))
        .collect();
    assert_eq!(tops.len(), 1, "{name}: {:?}", q.filters);
    let FilterPredicate::Top {
        count, by, within, ..
    } = &tops[0].predicate
    else {
        unreachable!()
    };
    (
        tops[0].clone(),
        *count,
        by.as_str().to_owned(),
        within.iter().map(|w| w.as_str().to_owned()).collect(),
    )
}

fn blocked(plan: &DataPlan) -> Vec<(String, Vec<String>)> {
    plan.worksheets
        .iter()
        .filter(|w| w.query.is_none())
        .map(|w| {
            (
                w.name.clone(),
                w.blockers.iter().map(|b| b.construct.clone()).collect(),
            )
        })
        .collect()
}

/// The worksheets whose plan differs between two plans of the fixture.
fn changed(a: &DataPlan, b: &DataPlan) -> Vec<String> {
    a.worksheets
        .iter()
        .zip(&b.worksheets)
        .filter(|(x, y)| x != y)
        .map(|(x, _)| x.name.clone())
        .collect()
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn every_variant_plans_but_those_that_must_block() {
    let plan = default_plan();
    let expected: Vec<(String, Vec<String>)> = [
        ("Tooltip Saved", vec!["actionFilter"]),
        ("Top Ascending", vec!["topNFilter:direction"]),
        ("Top Bottom", vec!["topNFilter:bottom"]),
        ("Top By Boolean", vec!["topNFilter:by"]),
        (
            "Top By Dynamic Fixed",
            vec!["topNFilter:by", "topNFilter:lod"],
        ),
        ("Top By Fixed", vec!["topNFilter:by"]),
        ("Top By Measure Value", vec!["topNFilter:by"]),
        ("Top By Nested Fixed", vec!["topNFilter:by"]),
        ("Top By Unknown", vec!["topNFilter:by"]),
        ("Top Percent", vec!["topNFilter:units"]),
        ("Top Running", vec!["topNFilter:by"]),
        ("Top Selection", vec!["topNFilter:selection"]),
        ("Top Two Contexts", vec!["topNFilter:context"]),
        ("Top With Lod", vec!["topNFilter:lod"]),
        ("Top Zero", vec!["topNFilter:count"]),
    ]
    .into_iter()
    .map(|(w, c)| (w.to_owned(), names(&c)))
    .collect();
    let mut got = blocked(&plan);
    for (_, constructs) in &mut got {
        constructs.sort();
    }
    assert_eq!(got, expected);
    assert_eq!(plan.worksheets.len(), 28);
}

#[test]
fn a_ranking_measure_of_a_kind_rule_5_does_not_cover_blocks_by_its_own_name() {
    // Rule 5 ranks by the query's own measure evaluated per member of the filtered dimension.
    // Every other kind of ranking blocks as `topNFilter:by`, whatever its own lane plans.
    let plan = default_plan();
    for (worksheet, kind) in [
        ("Top Running", "a table calculation"),
        ("Top By Fixed", "a level-of-detail value"),
        ("Top By Nested Fixed", "a level-of-detail value"),
        ("Top By Dynamic Fixed", "a level-of-detail value"),
        ("Top By Boolean", "a true-or-false value"),
        ("Top By Measure Value", "a member of Measure Values"),
    ] {
        let messages: Vec<&str> = sheet(&plan, worksheet)
            .blockers
            .iter()
            .filter(|b| b.construct == "topNFilter:by")
            .map(|b| b.message.as_str())
            .collect();
        assert_eq!(
            messages,
            vec![format!("a top-N filter ranked by {kind}")],
            "{worksheet}"
        );
    }
}

#[test]
fn a_ranking_that_reads_a_parameter_ranks_at_the_states_value() {
    // The ranking measure reads the parameter's value in the state planned, as the view does,
    // and the read is recorded at the filter: another value changes which members are kept.
    let plan = default_plan();
    let (f, count, by, _) = top(&plan, "Top By Parameter");
    assert_eq!(count, 3);
    assert!(by.ends_with("/sum:Calc_Scaled:qk"), "{by}");
    let d = dax(&plan, "Top By Parameter");
    assert!(d.contains("> 4"), "{d}");
    let q = query(&plan, "Top By Parameter");
    assert!(
        q.result.iter().all(|r| !r.name.contains("Scaled")),
        "{:?}",
        q.result
    );
    let uses: Vec<&rfm_ir::plan::ParameterUse> = sheet(&plan, "Top By Parameter")
        .parameters
        .iter()
        .flat_map(|p| &p.uses)
        .collect();
    assert!(
        uses.iter().any(|u| matches!(
            &u.site,
            rfm_ir::plan::ParameterSite::Filter { filter } if *filter == f.filter
        )),
        "{uses:?}"
    );

    // The violation ranks at another value of the parameter and changes nothing else: the
    // result is the same, the ranking is not. A measure planned for the ranking alone is
    // replaced.
    let violated = deviated(Deviation::TopNRankedAtOtherValue);
    assert_eq!(changed(&plan, &violated), names(&["Top By Parameter"]));
    let v = query(&violated, "Top By Parameter");
    assert_eq!(v.result, q.result);
    let d_other = dax(&violated, "Top By Parameter");
    assert!(
        !d.contains("> 1") && d_other.contains("> 1") && !d_other.contains("> 4"),
        "{d_other}"
    );

    // A ranking measure the view shows keeps its value in the result, and the ranking reads a
    // copy at the other value.
    let shown = FIXTURE.replace("\r\n", "\n").replacen(
        "<cols>[federated.shop].[sum:Amount:qk]</cols>\n      </table>\n    </worksheet>\n    <worksheet name='Top By Fixed'>",
        "<cols>[federated.shop].[sum:Calc_Scaled:qk]</cols>\n      </table>\n    </worksheet>\n    <worksheet name='Top By Fixed'>",
        1,
    );
    assert_ne!(shown, FIXTURE.replace("\r\n", "\n"));
    let plan = plan_xml(&shown, &PlanOptions::default());
    let violated = plan_xml(
        &shown,
        &PlanOptions {
            deviation: Some(Deviation::TopNRankedAtOtherValue),
            ..PlanOptions::default()
        },
    );
    let (_, _, by, _) = top(&plan, "Top By Parameter");
    let (_, _, by_other, _) = top(&violated, "Top By Parameter");
    assert_ne!(by_other, by);
    assert_eq!(
        query(&violated, "Top By Parameter").result,
        query(&plan, "Top By Parameter").result
    );
    let d_other = dax(&violated, "Top By Parameter");
    assert!(
        d_other.contains("> 4")
            && d_other.contains("> 1")
            && d_other.contains("\"@by\", [SUM(Scaled) ranked]"),
        "{d_other}"
    );
}

#[test]
fn top_n_ranks_by_its_measure_over_the_rows_the_context_filters_keep() {
    // Rule 5: N values of the dimension by the aggregate, ranked after the data source and
    // context filters and before the dimension filters.
    let plan = default_plan();
    let (f, count, by, within) = top(&plan, "Top Shown");
    assert_eq!(f.stage, Stage::FixedAndTopN);
    assert_eq!((count, within.len()), (3, 0));
    assert!(by.ends_with("/sum:Amount:qk"), "{by}");
    assert_eq!(f.origin, FilterOrigin::Workbook);
    let d = dax(&plan, "Top Shown");
    assert!(d.contains("TOPN(") && d.contains("[@by], DESC"), "{d}");

    // A context filter is ranked under; a dimension filter is not.
    let q = query(&plan, "Top Within Context");
    let context: Vec<String> = q
        .filters
        .iter()
        .filter(|f| f.stage == Stage::ContextFilter)
        .map(|f| f.filter.as_str().to_owned())
        .collect();
    assert_eq!(context.len(), 1);
    assert_eq!(top(&plan, "Top Within Context").3, context);
    assert!(top(&plan, "Top And Dimension").3.is_empty());
    assert_eq!(query(&plan, "Top And Dimension").filters.len(), 2);

    // A top-N context filter is ranked alone, at its own stage.
    let (f, _, _, within) = top(&plan, "Top Context");
    assert_eq!((f.stage, within.len()), (Stage::ContextFilter, 0));

    // N set by a parameter is the parameter's value in this state.
    let (f, count, _, _) = top(&plan, "Top Parameter");
    assert_eq!(count, 4);
    assert!(matches!(
        f.predicate,
        FilterPredicate::Top {
            count_parameter: Some(_),
            ..
        }
    ));

    // An aggregate calculation ranks as itself.
    let (_, count, by, _) = top(&plan, "Top Calc");
    assert_eq!(count, 2);
    assert!(by.ends_with("/usr:Calc_Ratio:qk"), "{by}");

    // The filtered dimension need not be in the view.
    let (f, _, _, _) = top(&plan, "Top Off View");
    let q = query(&plan, "Top Off View");
    assert!(!q.group_by.contains(&f.column), "{:?}", q.group_by);
}

#[test]
fn a_top_n_on_members_with_aliases_blocks_by_name() {
    // Ties at the N-th place break by the field's order, which Tableau takes from the alias
    // text, by a collation not established.
    let xml = FIXTURE.replace("\r\n", "\n").replacen(
        "<column datatype='string' name='[Client]' role='dimension' type='nominal' />",
        "<column datatype='string' name='[Client]' role='dimension' type='nominal'>\n        \
         <aliases>\n          <alias key='\"Acme\"' value='Zenith' />\n        </aliases>\n      \
         </column>",
        1,
    );
    let plan = plan_xml(&xml, &PlanOptions::default());
    let got: Vec<&str> = sheet(&plan, "Top Shown")
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(got, vec!["topNFilter:alias"]);
}

#[test]
fn a_ranking_measure_the_view_does_not_show_is_planned_and_left_out_of_the_result() {
    let plan = default_plan();
    let q = query(&plan, "Top Hidden");
    let (_, _, by, _) = top(&plan, "Top Hidden");
    assert!(by.ends_with("/sum:Units:qk"), "{by}");
    assert_eq!(q.measures.len(), 2, "{:?}", q.measures);
    assert!(
        q.result.iter().all(|r| !r.name.contains("Units")),
        "{:?}",
        q.result
    );
    let d = dax(&plan, "Top Hidden");
    let main = d.rsplit("SUMMARIZECOLUMNS(").next().unwrap();
    assert!(!main.contains("Units"), "{d}");
    // The view's own measure ranks as itself: one measure.
    assert_eq!(query(&plan, "Top Shown").measures.len(), 1);
}

#[test]
fn a_viz_in_tooltip_filter_keeps_every_row_and_names_its_hosts() {
    // Rule 6: outside a hover the tooltip's worksheet is unfiltered; the hosts are recorded.
    let plan = default_plan();
    let q = query(&plan, "Tooltip Inner");
    assert_eq!(q.filters.len(), 1, "{:?}", q.filters);
    let f = &q.filters[0];
    assert_eq!(f.predicate, FilterPredicate::All);
    assert!(!f.interactive);
    let FilterOrigin::Tooltip { hosts } = &f.origin else {
        panic!("{:?}", f.origin)
    };
    assert_eq!(
        hosts.iter().map(|h| h.as_str()).collect::<Vec<_>>(),
        ["ws:Tooltip Host"]
    );
    assert!(query(&plan, "Tooltip Host").filters.is_empty());
}

#[test]
fn members_escaped_by_backslash_are_their_text() {
    let plan = default_plan();
    let q = query(&plan, "Escaped Member");
    assert_eq!(q.filters.len(), 1);
    assert_eq!(
        q.filters[0].predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![
                Literal::String {
                    value: r"100% \ sure".to_owned()
                },
                Literal::String {
                    value: r#"say "hi" #1"#.to_owned()
                },
            ]
        }
    );
}

#[test]
fn a_datasource_top_n_filter_blocks_every_worksheet_of_the_source() {
    let xml = FIXTURE.replace(
        "      </extract>\n    </datasource>",
        "      </extract>\n      <filter class='categorical' column='[Client]'>\n        <groupfilter count='3' end='top' function='end' units='records'>\n          <groupfilter direction='DESC' expression='SUM([Amount])' function='order'>\n            <groupfilter function='level-members' level='[Client]' />\n          </groupfilter>\n        </groupfilter>\n      </filter>\n    </datasource>",
    );
    assert_ne!(xml, FIXTURE);
    let plan = plan_xml(&xml, &PlanOptions::default());
    for w in &plan.worksheets {
        assert!(
            w.blockers
                .iter()
                .any(|b| b.construct == "topNFilter:datasource"),
            "{}: {:?}",
            w.name,
            w.blockers
        );
    }
}

#[test]
fn each_deliberate_violation_changes_only_what_its_rule_governs() {
    let base = default_plan();

    // Ranked under the dimension filters too: only the worksheet with one changes.
    let plan = deviated(Deviation::TopNAfterDimensionFilters);
    assert_eq!(changed(&base, &plan), names(&["Top And Dimension"]));
    let dimension: Vec<String> = query(&plan, "Top And Dimension")
        .filters
        .iter()
        .filter(|f| f.stage == Stage::DimensionFilter)
        .map(|f| f.filter.as_str().to_owned())
        .collect();
    assert_eq!(top(&plan, "Top And Dimension").3, dimension);

    let plan = deviated(Deviation::TooltipFilterEmpty);
    assert_eq!(changed(&base, &plan), names(&["Tooltip Inner"]));
    assert_eq!(
        query(&plan, "Tooltip Inner").filters[0].predicate,
        FilterPredicate::Empty
    );
}

#[test]
fn a_measure_filter_records_the_parameters_its_measure_reads_at_the_filter() {
    // Another value of the parameter changes which rows the filter keeps: the use is recorded
    // at the filter, whether the measure is the view's or one planned for the filter alone.
    const PARAMS: &str = include_str!("fixtures/params_variants.twb");
    let start = PARAMS
        .find("<worksheet name='Literal In Aggregate'>")
        .unwrap();
    let end = start + PARAMS[start..].find("</worksheet>").unwrap() + "</worksheet>".len();
    let shown = PARAMS[start..end].replace(
        "<aggregation value='true' />",
        "<filter class='quantitative' column='[federated.shop].[usr:Calc_Scaled:qk]' included-values='in-range'>\n            <min>10</min>\n            <max>500</max>\n          </filter>\n          <slices>\n            <column>[federated.shop].[usr:Calc_Scaled:qk]</column>\n          </slices>\n          <aggregation value='true' />",
    );
    let hidden = shown
        .replace("'Literal In Aggregate'", "'Hidden Scaled Filter'")
        .replace(
            "<cols>[federated.shop].[usr:Calc_Scaled:qk]</cols>",
            "<cols />",
        );
    let xml = PARAMS
        .replacen(&PARAMS[start..end], &format!("{shown}\n    {hidden}"), 1)
        .replacen(
            "<zone h='3703' id='2' name='Literal In Aggregate' w='100000' x='0' y='0' />",
            "<zone h='3703' id='2' name='Literal In Aggregate' w='100000' x='0' y='0' />\n          <zone h='3703' id='9001' name='Hidden Scaled Filter' w='100000' x='0' y='0' />",
            1,
        );
    let plan = plan_xml(&xml, &PlanOptions::default());
    for name in ["Literal In Aggregate", "Hidden Scaled Filter"] {
        let w = sheet(&plan, name);
        let q = query(&plan, name);
        assert_eq!(q.measure_filters.len(), 1, "{name}");
        let at = &q.measure_filters[0].filter;
        let uses: Vec<&rfm_ir::plan::ParameterUse> =
            w.parameters.iter().flat_map(|p| &p.uses).collect();
        assert!(
            uses.iter().any(|u| matches!(
                &u.site,
                rfm_ir::plan::ParameterSite::Filter { filter } if filter == at
            )),
            "{name}: {uses:?}"
        );
    }
    // The view's own measure keeps its use; the filter's measure is not the view's.
    let shown_uses = &sheet(&plan, "Literal In Aggregate").parameters[0].uses;
    assert!(
        shown_uses
            .iter()
            .any(|u| matches!(u.site, rfm_ir::plan::ParameterSite::Measure { .. }))
    );
    let hidden_uses = &sheet(&plan, "Hidden Scaled Filter").parameters[0].uses;
    assert_eq!(hidden_uses.len(), 1, "{hidden_uses:?}");
}

#[test]
fn plans_and_queries_are_stable() {
    let plan = default_plan();
    insta::assert_json_snapshot!("filters_more_plan", plan);
    let mut queries = String::new();
    for w in &plan.worksheets {
        let _ = writeln!(queries, "-- {}", w.name);
        match &w.query {
            Some(q) => queries.push_str(&rfm_plan::dax::query(q).unwrap()),
            None => {
                for b in &w.blockers {
                    let _ = writeln!(queries, "-- blocked: {} {}", b.code.as_str(), b.construct);
                }
            }
        }
        queries.push('\n');
    }
    insta::assert_snapshot!("filters_more_dax", queries);
}
