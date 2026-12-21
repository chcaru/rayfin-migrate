use super::{
    DataPlan, Deviation, PlanOptions, TREE, Value, assert_text_key_proof_cases, case_split_keys,
    counts, dax, json, lookup_model, plan_workbook, query, refused_member, refuses_key_collation,
    run_derive, sheet, sql, sql_table, text_key_fields, tree_names_of,
};
use rfm_ir::plan::{
    BinaryOperator, ColumnRef, ExprNode, FilterPredicate, Literal, ScalarFunction, TypedExpr,
};
use rfm_ir::semantic::AggregateFunction;

const JOIN: &str = include_str!("../fixtures/relationship_join_grain.twb");
const VIEW: &str = "Weighted Value";
const VALUE: &str = "[Amount] * IFNULL({FIXED [Event Key] : MAX([Score])}, 1)";
const ROW_DIMENSION: &str = "<rows>[federated.join-grain].[none:Plan Key:ok]</rows>";
const COLS: &str = "<cols>[federated.join-grain].[sum:Join Value:qk]</cols>";
const ZERO_ELSE_COLS: &str = "<cols>[federated.join-grain].[usr:Zero Else:qk]</cols>";
const ROWS: &str = "
CREATE TABLE plans_0a1b (plan_key INTEGER, amount REAL);
INSERT INTO plans_0a1b VALUES (1, 2), (2, 8), (3, 7), (4, NULL), (5, 1);
CREATE TABLE members_2c3d (members_plan_key INTEGER, members_event_key INTEGER);
INSERT INTO members_2c3d VALUES (1, 101), (2, 102), (3, 103), (4, 104);
CREATE TABLE events_4e5f (event_key INTEGER, score INTEGER);
INSERT INTO events_4e5f VALUES (101, 1), (101, 2), (101, 4), (102, 2), (104, 3), (5, 99);";

fn plan(xml: &str, deviation: Option<&str>) -> DataPlan {
    let (model, names) = lookup_model(xml);
    let options = PlanOptions {
        deviation: deviation.map(|name| Deviation::from_name(name).unwrap()),
        ..PlanOptions::default()
    };
    plan_workbook(&model, &names, &options).plan
}

fn aggregate(xml: &str, derivation: &str, name: &str) -> String {
    xml.replace(
        "derivation='Sum' name='[sum:Join Value",
        &format!("derivation='{derivation}' name='[sum:Join Value"),
    )
    .replace("sum:Join Value:qk", &format!("{name}:Join Value:qk"))
}

fn add_column(xml: &str, xml_column: &str) -> String {
    xml.replacen(
        "      <extract",
        &format!("      {xml_column}\n      <extract"),
        1,
    )
}

fn instance(xml: &str, xml_instance: &str) -> String {
    xml.replace(
        "          </datasource-dependencies>",
        &format!("            {xml_instance}\n          </datasource-dependencies>"),
    )
}

fn with_filter(xml: &str, filter: &str) -> String {
    xml.replace(
        "          <aggregation value='true' />",
        &format!("          {filter}\n          <aggregation value='true' />"),
    )
}

fn zero_else_sum() -> String {
    let xml = add_column(JOIN, "<column datatype='integer' name='[Zero Else]' role='measure' type='quantitative'><calculation class='tableau' formula='SUM(IF [Join Value] &gt; [Parameters].[Floor] THEN 1 ELSE 0 END)' /></column>")
        .replace("  <datasources>\n    <datasource caption='Join Grain'", "  <datasources>\n    <datasource name='Parameters'><column datatype='integer' name='[Floor]' param-domain-type='any' role='measure' type='quantitative' value='30'><calculation class='tableau' formula='30' /></column></datasource>\n    <datasource caption='Join Grain'");
    instance(&xml, "<column-instance column='[Zero Else]' derivation='User' name='[usr:Zero Else:qk]' pivot='key' type='quantitative' />")
        .replace(COLS, ZERO_ELSE_COLS)
}

fn column_for<'a>(plan: &'a DataPlan, column: &ColumnRef) -> &'a str {
    &plan
        .designs
        .iter()
        .flat_map(|d| d.tables.iter())
        .find(|t| t.name == column.table)
        .unwrap()
        .columns
        .iter()
        .find(|c| c.name == column.column)
        .unwrap()
        .delta_name
}

fn sum_column(expr: &TypedExpr) -> &ColumnRef {
    let ExprNode::Aggregate {
        function: AggregateFunction::Sum,
        arg,
        ..
    } = &expr.node
    else {
        panic!("wanted a physical sum, found {expr:?}");
    };
    let ExprNode::Column { column } = &arg.node else {
        panic!("wanted a model column, found {arg:?}");
    };
    column
}

fn joined(plan: &DataPlan) -> Option<&str> {
    query(plan, VIEW)
        .filters
        .iter()
        .find(|filter| {
            matches!(&filter.predicate,
            FilterPredicate::In { values, .. } if values == &[Literal::Boolean { value: true }])
        })
        .map(|filter| column_for(plan, &filter.column))
}

fn plans_values(plan: &DataPlan, select: &str) -> Value {
    let table = sql_table(plan, "Plans");
    let result = run_derive(&table, ROWS, &format!("SELECT {select}"));
    assert_eq!(result["table"]["rows"], 5, "{result}");
    result["value"].clone()
}

/// A MIN or MAX of the join calculation, as the view's query computes it from the model table:
/// the function over the payload column where the joined-rows column holds, per plan and over
/// every plan, on the rows the query's own filter keeps. The structure is asserted first: the
/// payload is a plain column (no weight) guarded by the joined rows inside the aggregate.
fn extreme(function: AggregateFunction, derivation: &str, name: &str) -> (Value, Value) {
    let p = plan(&aggregate(JOIN, derivation, name), None);
    let expr = &query(&p, VIEW).measures[0].expr;
    let ExprNode::Aggregate {
        function: found,
        arg,
        ..
    } = &expr.node
    else {
        panic!("wanted a physical {function:?}, found {expr:?}");
    };
    assert_eq!(*found, function, "{expr:?}");
    let ExprNode::If {
        branches,
        otherwise: None,
    } = &arg.node
    else {
        panic!("the payload must be guarded by the joined rows: {arg:?}");
    };
    let [branch] = branches.as_slice() else {
        panic!("one guard: {branches:?}");
    };
    let (ExprNode::Column { column: test }, ExprNode::Column { column: payload }) =
        (&branch.when.node, &branch.then.node)
    else {
        panic!("wanted the joined rows guarding an unweighted column: {branch:?}");
    };
    let (test, payload) = (column_for(&p, test), column_for(&p, payload));
    let kept = joined(&p).expect("only joined groups appear");
    assert_eq!(
        kept, test,
        "the filter and the guard test the same joined rows"
    );
    let sql = format!(
        "{}(CASE WHEN `{test}` THEN `{payload}` END)",
        derivation.to_uppercase()
    );
    let per_plan = plans_values(
        &p,
        &format!(
            "json_group_array(json_array(plan_key, v)) FROM (SELECT plan_key, {sql} AS v \
             FROM plans_0a1b_model WHERE `{kept}` GROUP BY plan_key ORDER BY plan_key)"
        ),
    );
    let per_plan = serde_json::from_str::<Value>(per_plan.as_str().unwrap()).unwrap();
    let total = plans_values(&p, &format!("{sql} FROM plans_0a1b_model WHERE `{kept}`"));
    (per_plan, total)
}

#[test]
fn join_grain_weight_sum() {
    let good = plan(JOIN, None);
    let q = query(&good, VIEW);
    assert_eq!(q.table, "Plans");
    let value = column_for(&good, sum_column(&q.measures[0].expr));
    let table = sql_table(&good, "Plans");
    assert_eq!(table.reads, ["events_4e5f", "members_2c3d"]);
    assert!(table.lookup_rows_sql.is_some());
    let values = plans_values(
        &good,
        &format!(
            "json_group_array(json_array(plan_key, `{value}`)) FROM (SELECT * FROM plans_0a1b_model ORDER BY plan_key)"
        ),
    );
    assert_eq!(
        serde_json::from_str::<Value>(values.as_str().unwrap()).unwrap(),
        json!([[1, 24.0], [2, 16.0], [3, null], [4, null], [5, null]])
    );
    let query_text = dax(&good, VIEW);
    assert!(!query_text.contains("SUMX("), "{query_text}");
    insta::assert_json_snapshot!("model_relationship_join_grain_plan", good);
    insta::assert_snapshot!(
        "model_relationship_join_grain_sql_dax",
        format!("{}\n{query_text}", sql(&good))
    );

    let bad = plan(JOIN, Some("join-calc-as-lookup"));
    let value = column_for(&bad, sum_column(&query(&bad, VIEW).measures[0].expr));
    assert_eq!(
        plans_values(&bad, &format!("SUM(`{value}`) FROM plans_0a1b_model")),
        24.0
    );

    let zero_else = plan(&zero_else_sum(), None);
    let expr = &query(&zero_else, VIEW).measures[0].expr;
    let ExprNode::If {
        branches,
        otherwise: None,
    } = &expr.node
    else {
        panic!("a synthetic zero must be blank until the group has a joined row: {expr:?}");
    };
    let branch = &branches[0];
    let ExprNode::Binary {
        op: BinaryOperator::Gt,
        left,
        right,
    } = &branch.when.node
    else {
        panic!("expected SUM(w) > 0: {:?}", branch.when);
    };
    assert!(matches!(
        right.node,
        ExprNode::Literal {
            value: Literal::Integer { value: 0 }
        }
    ));
    let weight = column_for(&zero_else, sum_column(left));
    let ExprNode::Call {
        function: ScalarFunction::IfNull,
        args,
    } = &branch.then.node
    else {
        panic!("the joined group must get the ELSE zero: {:?}", branch.then);
    };
    let ExprNode::Aggregate {
        function: AggregateFunction::Sum,
        arg,
        ..
    } = &args[0].node
    else {
        panic!("expected a weighted conditional SUM: {:?}", args[0]);
    };
    let ExprNode::If {
        branches,
        otherwise: None,
    } = &arg.node
    else {
        panic!("expected a query-time condition: {arg:?}");
    };
    let ExprNode::Binary {
        op: BinaryOperator::Gt,
        left,
        ..
    } = &branches[0].when.node
    else {
        panic!("expected the comparison with Floor: {:?}", branches[0].when);
    };
    let column = |e: &TypedExpr| {
        let ExprNode::Column { column } = &e.node else {
            panic!("expected a physical column: {e:?}");
        };
        column_for(&zero_else, column)
    };
    let test = column(left);
    let value = column(&branches[0].then);
    let total = format!(
        "CASE WHEN SUM(`{weight}`) > 0 THEN COALESCE(SUM(CASE WHEN `{test}` > 30 THEN `{value}` END), 0) END"
    );
    assert_eq!(
        plans_values(
            &zero_else,
            &format!("{total} FROM plans_0a1b_model WHERE plan_key = 1")
        ),
        0
    );
    assert_eq!(
        plans_values(
            &zero_else,
            &format!("{total} FROM plans_0a1b_model WHERE plan_key = 3")
        ),
        Value::Null
    );
    let kept = joined(&zero_else).expect("an unjoined-only group must not appear");
    assert_eq!(
        plans_values(
            &zero_else,
            &format!("COUNT(*) FROM plans_0a1b_model WHERE plan_key = 3 AND `{kept}`")
        ),
        0
    );

    let constant = add_column(
        &zero_else_sum(),
        "<column datatype='integer' name='[Constant]' role='measure' type='quantitative'><calculation class='tableau' formula='MIN(1)' /></column>",
    );
    let constant = instance(&constant, "<column-instance column='[Constant]' derivation='User' name='[usr:Constant:qk]' pivot='key' type='quantitative' />")
        .replace(ZERO_ELSE_COLS, "<cols>([federated.join-grain].[usr:Zero Else:qk] + [federated.join-grain].[usr:Constant:qk])</cols>");
    assert_eq!(query(&plan(&constant, None), VIEW).measures.len(), 2);
}

#[test]
fn join_grain_weight_count_and_avg() {
    let counted = plan(&aggregate(JOIN, "Count", "cnt"), None);
    let expr = &query(&counted, VIEW).measures[0].expr;
    let ExprNode::If {
        branches,
        otherwise: None,
    } = &expr.node
    else {
        panic!("the count must be blank until the group has a joined row: {expr:?}");
    };
    let branch = &branches[0];
    let ExprNode::Binary {
        op: BinaryOperator::Gt,
        left,
        right,
    } = &branch.when.node
    else {
        panic!("the count must test SUM(w) > 0: {:?}", branch.when);
    };
    assert!(matches!(
        right.node,
        ExprNode::Literal {
            value: Literal::Integer { value: 0 }
        }
    ));
    let weight = column_for(&counted, sum_column(left));
    let ExprNode::Call {
        function: rfm_ir::plan::ScalarFunction::IfNull,
        args,
    } = &branch.then.node
    else {
        panic!(
            "the count must be zero when every joined argument is null: {:?}",
            branch.then
        );
    };
    let rows = column_for(&counted, sum_column(&args[0]));
    assert!(matches!(
        args[1].node,
        ExprNode::Literal {
            value: Literal::Integer { value: 0 }
        }
    ));
    let total = format!("CASE WHEN SUM(`{weight}`) > 0 THEN COALESCE(SUM(`{rows}`), 0) END");
    assert_eq!(
        plans_values(&counted, &format!("{total} FROM plans_0a1b_model")),
        4
    );
    assert_eq!(
        plans_values(
            &counted,
            &format!("{total} FROM plans_0a1b_model WHERE plan_key = 4")
        ),
        0
    );
    assert_eq!(
        plans_values(
            &counted,
            &format!("{total} FROM plans_0a1b_model WHERE plan_key = 3")
        ),
        Value::Null
    );
    let kept = joined(&counted).expect("an unjoined-only group must not appear");
    assert_eq!(
        plans_values(
            &counted,
            &format!("COUNT(*) FROM plans_0a1b_model WHERE plan_key = 3 AND `{kept}`")
        ),
        0
    );

    let averaged = plan(&aggregate(JOIN, "Avg", "avg"), None);
    let expr = &query(&averaged, VIEW).measures[0].expr;
    let ExprNode::Binary {
        op: BinaryOperator::Div,
        left,
        right,
    } = &expr.node
    else {
        panic!("the average must divide two weighted physical sums: {expr:?}");
    };
    let sum = column_for(&averaged, sum_column(left));
    let n = column_for(&averaged, sum_column(right));
    let ratio = format!("SUM(`{sum}`) * 1.0 / SUM(`{n}`)");
    assert_eq!(
        plans_values(&averaged, &format!("{ratio} FROM plans_0a1b_model")),
        10.0
    );
    assert_eq!(
        plans_values(
            &averaged,
            &format!("{ratio} FROM plans_0a1b_model WHERE plan_key = 4")
        ),
        Value::Null
    );

    let distinct = aggregate(JOIN, "CountD", "ctd");
    let constant = add_column(
        &distinct,
        "<column datatype='integer' name='[Constant]' role='measure' type='quantitative'><calculation class='tableau' formula='MIN(1)' /></column>",
    );
    let constant = instance(&constant, "<column-instance column='[Constant]' derivation='User' name='[usr:Constant:qk]' pivot='key' type='quantitative' />")
        .replace("<cols>[federated.join-grain].[ctd:Join Value:qk]</cols>", "<cols>([federated.join-grain].[ctd:Join Value:qk] + [federated.join-grain].[usr:Constant:qk])</cols>");
    assert_eq!(query(&plan(&constant, None), VIEW).measures.len(), 2);
    let native = instance(&distinct, "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />")
        .replace("<cols>[federated.join-grain].[ctd:Join Value:qk]</cols>", "<cols>([federated.join-grain].[ctd:Join Value:qk] + [federated.join-grain].[sum:Amount:qk])</cols>");
    refused_member(&plan(&native, None), VIEW, "joinGrainAggregate");
}

#[test]
fn join_grain_countd_keeps_joined() {
    let xml = aggregate(JOIN, "CountD", "ctd");
    let xml = instance(&xml, "<column-instance column='[Join Value]' derivation='Attribute' name='[attr:Join Value:nk]' pivot='key' type='nominal' />")
        .replace("<cols>[federated.join-grain].[ctd:Join Value:qk]</cols>", "<cols>([federated.join-grain].[ctd:Join Value:qk] + [federated.join-grain].[attr:Join Value:nk])</cols>");
    let p = plan(&xml, None);
    let q = query(&p, VIEW);
    let count = q
        .measures
        .iter()
        .find(|m| matches!(m.expr.node, ExprNode::If { .. }))
        .expect("COUNTD must not return zero for an unjoined group");
    assert!(
        matches!(&count.expr.node, ExprNode::If { branches, otherwise: None }
            if matches!(branches[0].when.node, ExprNode::Binary { op: BinaryOperator::Gt, .. })),
        "COUNTD must not return zero for an unjoined group: {count:?}"
    );
    let text = dax(&p, VIEW);
    assert!(text.contains("DISTINCTCOUNTNOBLANK("), "{text}");
    assert!(
        text.contains("MIN('Plans'") && text.contains("MAX('Plans'"),
        "{text}"
    );
    let kept = joined(&p).expect("only joined groups appear");
    let table = sql_table(&p, "Plans");
    let result = run_derive(
        &table,
        ROWS,
        &format!(
            "SELECT group_concat(plan_key) FROM (SELECT plan_key FROM plans_0a1b_model WHERE `{kept}` ORDER BY plan_key)"
        ),
    );
    assert_eq!(result["value"], "1,2,4");
    let result = run_derive(
        &table,
        ROWS,
        &format!("SELECT MIN(join_value) FROM plans_0a1b_model WHERE plan_key=1 AND `{kept}`"),
    );
    assert_eq!(
        result["value"], 8.0,
        "ATTR takes the one value shared by all three joined copies"
    );
}

// The joined rows of `ROWS` (plans, then the bridge on the plan key, then events on the event
// key): plan 1 relates to event 101, whose three rows have scores 1, 2 and 4; plan 2 to event
// 102 (score 2); plan 4 to event 104 (score 3). Plan 3's bridge row names event 103, which has
// no row, and plan 5 has no bridge row: neither has a joined row. Event 5 has no bridge row.
// FIXED [Event Key] : MAX([Score]) is 4 for 101, 2 for 102 and 3 for 104, so
// [Join Value] = [Amount] * IFNULL(that, 1) on each joined row is:
//   plan 1: 2 * 4 = 8, on each of three rows; plan 2: 8 * 2 = 16; plan 4: NULL * 3 = NULL.
// Were unjoined rows counted, plan 3 would add 7 * IFNULL(NULL, 1) = 7 and plan 5 1 * 1 = 1;
// were the three copies weighted, plan 1 would be 3 * 8 = 24.

#[test]
fn join_grain_min_skips_unjoined_rows_without_weights() {
    let (per_plan, total) = extreme(AggregateFunction::Min, "Min", "min");
    // Per plan, over its joined rows: 1 -> MIN(8, 8, 8) = 8 (weighted: 24); 2 -> MIN(16) = 16;
    // 4 -> MIN(NULL) = NULL. Plans 3 and 5 have no joined row and do not appear (unjoined
    // rows would make them 7 and 1).
    assert_eq!(per_plan, json!([[1, 8.0], [2, 16.0], [4, null]]));
    // Over every plan: MIN(8, 8, 8, 16, NULL) = 8. With unjoined rows it would be
    // MIN(8, 16, 7, 1) = 1.
    assert_eq!(total, 8.0);
}

#[test]
fn join_grain_max_skips_unjoined_rows_without_weights() {
    let (per_plan, total) = extreme(AggregateFunction::Max, "Max", "max");
    // Per plan, over its joined rows: 1 -> MAX(8, 8, 8) = 8 (weighted: 24); 2 -> MAX(16) = 16;
    // 4 -> MAX(NULL) = NULL. Plans 3 and 5 have no joined row and do not appear (unjoined
    // rows would make them 7 and 1).
    assert_eq!(per_plan, json!([[1, 8.0], [2, 16.0], [4, null]]));
    // Over every plan: MAX(8, 8, 8, 16, NULL) = 16. With plan 1 weighted it would be
    // MAX(24, 16) = 24.
    assert_eq!(total, 16.0);
}

#[test]
fn join_grain_dimension_keeps_joined() {
    let xml = instance(JOIN, "<column-instance column='[Join Value]' derivation='None' name='[none:Join Value:ok]' pivot='key' type='ordinal' />")
        .replace(ROW_DIMENSION, "<rows>[federated.join-grain].[none:Join Value:ok]</rows>");
    let p = plan(&xml, None);
    let column = column_for(&p, &query(&p, VIEW).group_by[0]);
    let filter = joined(&p).expect("the J dimension must use joined members");
    let values = plans_values(
        &p,
        &format!(
            "json_group_array(v) FROM (SELECT `{column}` AS v FROM plans_0a1b_model WHERE `{filter}` ORDER BY v)"
        ),
    );
    assert_eq!(
        serde_json::from_str::<Value>(values.as_str().unwrap()).unwrap(),
        json!([null, 8.0, 16.0])
    );
}

#[test]
fn join_grain_refuses_dimension_with_native() {
    let xml = add_column(
        JOIN,
        "<column datatype='integer' name='[Constant]' role='measure' type='quantitative'><calculation class='tableau' formula='MIN(1)' /></column>",
    );
    let xml = instance(&xml, "<column-instance column='[Join Value]' derivation='None' name='[none:Join Value:ok]' pivot='key' type='ordinal' />\
        <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />\
        <column-instance column='[Constant]' derivation='User' name='[usr:Constant:qk]' pivot='key' type='quantitative' />")
        .replace(ROW_DIMENSION, "<rows>[federated.join-grain].[none:Join Value:ok]</rows>");
    let constant = xml.replace(
        COLS,
        "<cols>[federated.join-grain].[usr:Constant:qk]</cols>",
    );
    assert!(joined(&plan(&constant, None)).is_some());
    let native = xml.replace(COLS, "<cols>[federated.join-grain].[sum:Amount:qk]</cols>");
    refused_member(&plan(&native, None), VIEW, "joinDimensionWithNative");
}

#[test]
fn join_grain_refuses_j_sort_with_native() {
    let xml = instance(
        JOIN,
        "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />",
    );
    let xml = with_filter(
        &xml,
        "<computed-sort column='[federated.join-grain].[none:Plan Key:ok]' direction='DESC' using='[federated.join-grain].[sum:Join Value:qk]' />",
    );
    for cols in [
        "<cols>([federated.join-grain].[sum:Join Value:qk] + [federated.join-grain].[sum:Amount:qk])</cols>",
        "<cols>[federated.join-grain].[sum:Amount:qk]</cols>",
    ] {
        refused_member(
            &plan(&xml.replace(COLS, cols), None),
            VIEW,
            "joinDimensionWithNative",
        );
    }
}

#[test]
fn join_grain_refuses_j_lod_dimension_with_native() {
    let xml = add_column(
        JOIN,
        "<column datatype='real' name='[By Join Value]' role='measure' type='quantitative'><calculation class='tableau' formula='{INCLUDE [Join Value] : SUM([Amount])}' /></column>",
    );
    let xml = instance(&xml, "<column-instance column='[By Join Value]' derivation='Avg' name='[avg:By Join Value:qk]' pivot='key' type='quantitative' />")
        .replace(COLS, "<cols>([federated.join-grain].[sum:Join Value:qk] + [federated.join-grain].[avg:By Join Value:qk])</cols>");
    refused_member(&plan(&xml, None), VIEW, "joinDimensionWithNative");
}

#[test]
fn join_grain_native_measure_keeps_unjoined_rows() {
    let xml = instance(JOIN, "<column-instance column='[Join Value]' derivation='None' name='[none:Join Value:qk]' pivot='key' type='quantitative' />\
        <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />")
        .replace(COLS, "<cols>[federated.join-grain].[sum:Amount:qk]</cols>");
    let xml = with_filter(
        &xml,
        "<filter class='quantitative' column='[federated.join-grain].[none:Join Value:qk]' included-values='in-range'><min>4</min><max>20</max></filter>",
    );
    for (deviation, expected) in [(None, 17.0), (Some("join-filter-drops-unjoined"), 10.0)] {
        let p = plan(&xml, deviation);
        let q = query(&p, VIEW);
        let f = q
            .filters
            .iter()
            .find(|f| matches!(f.predicate, FilterPredicate::Range { .. }))
            .unwrap();
        let column = column_for(&p, &f.column);
        let kept = joined(&p);
        assert_eq!(kept.is_some(), deviation.is_some());
        let mask = kept.map_or_else(String::new, |c| format!(" AND `{c}`"));
        let result = plans_values(
            &p,
            &format!("SUM(amount) FROM plans_0a1b_model WHERE `{column}` BETWEEN 4 AND 20{mask}"),
        );
        assert_eq!(result, expected, "{deviation:?}");
    }
}

#[test]
fn join_grain_decided_before_conditional_lowering() {
    let xml = add_column(JOIN, "<column datatype='real' name='[Conditional]' role='measure' type='quantitative'><calculation class='tableau' formula='SUM(IF [Join Value] &gt; [Parameters].[Floor] THEN [Amount] END)' /></column>")
        .replace("  <datasources>\n    <datasource caption='Join Grain'", "  <datasources>\n    <datasource name='Parameters'><column datatype='integer' name='[Floor]' param-domain-type='any' role='measure' type='quantitative' value='4'><calculation class='tableau' formula='4' /></column></datasource>\n    <datasource caption='Join Grain'");
    let xml = instance(&xml, "<column-instance column='[Conditional]' derivation='User' name='[usr:Conditional:qk]' pivot='key' type='quantitative' />")
        .replace(COLS, "<cols>[federated.join-grain].[usr:Conditional:qk]</cols>");
    let p = plan(&xml, None);
    let expr = &query(&p, VIEW).measures[0].expr;
    let ExprNode::Aggregate {
        function: AggregateFunction::Sum,
        arg,
        ..
    } = &expr.node
    else {
        panic!("the conditional SUM must stay a SUM: {expr:?}");
    };
    let ExprNode::If { branches, .. } = &arg.node else {
        panic!("no query-time condition: {arg:?}");
    };
    let ExprNode::Column { column } = &branches[0].then.node else {
        panic!("not a physical summand");
    };
    let value = column_for(&p, column);
    assert_eq!(
        plans_values(
            &p,
            &format!("SUM(`{value}`) FROM plans_0a1b_model WHERE plan_key IN (1,2)")
        ),
        14.0,
        "weight the Amount value even when only the condition reads a J column"
    );
    let text = dax(&p, VIEW);
    assert!(text.contains("KEEPFILTERS("), "{text}");
}

#[test]
fn join_grain_refuses_other_aggregates() {
    let xml = aggregate(JOIN, "Stdev", "stdev");
    refused_member(&plan(&xml, None), VIEW, "joinGrainAggregate");

    let xml = instance(&zero_else_sum(), "<column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />")
        .replace(ZERO_ELSE_COLS, "<cols>([federated.join-grain].[usr:Zero Else:qk] + [federated.join-grain].[sum:Amount:qk])</cols>");
    refused_member(&plan(&xml, None), VIEW, "joinGrainAggregate");
}

#[test]
fn join_grain_refuses_row_value_of_b() {
    for formula in [
        "[Amount] * [Score]",
        "[Amount] * {FIXED [Score] : MAX([Event Key])}",
        "[Amount] * {INCLUDE [Event Key] : MAX([Score])}",
    ] {
        refused_member(
            &plan(&JOIN.replace(VALUE, formula), None),
            VIEW,
            "joinRowValue",
        );
    }
}

#[test]
fn join_grain_refuses_context_filter() {
    let xml = with_filter(
        JOIN,
        "<filter class='categorical' column='[federated.join-grain].[none:Plan Key:ok]' context='true'><groupfilter function='member' level='[none:Plan Key:ok]' member='1' /></filter>",
    );
    refused_member(&plan(&xml, None), VIEW, "joinContextFilter");
}

#[test]
fn join_grain_refuses_filter_on_other() {
    let xml = instance(
        JOIN,
        "<column-instance column='[Event Key]' derivation='None' name='[none:Event Key:ok]' pivot='key' type='ordinal' />\
        <column-instance column='[Score]' derivation='Sum' name='[sum:Score:qk]' pivot='key' type='quantitative' />",
    );
    for filter in [
        "<filter class='categorical' column='[federated.join-grain].[none:Event Key:ok]'><groupfilter function='member' level='[none:Event Key:ok]' member='101' /></filter>",
        "<filter class='quantitative' column='[federated.join-grain].[sum:Score:qk]' included-values='in-range'><min>1</min><max>9</max></filter>",
        "<filter class='categorical' column='[federated.join-grain].[none:Event Key:ok]'><groupfilter count='1' end='top' function='end' units='records'><groupfilter direction='DESC' expression='SUM([Score])' function='order'><groupfilter function='level-members' level='[none:Event Key:ok]' /></groupfilter></groupfilter></filter>",
    ] {
        refused_member(
            &plan(&with_filter(&xml, filter), None),
            VIEW,
            "joinFilterOnOther",
        );
    }
    let set = add_column(
        JOIN,
        "<group caption='An Event' name='[An Event]' name-style='unqualified' user:ui-builder='filter-group'><groupfilter function='union' user:ui-domain='database' user:ui-enumeration='inclusive' user:ui-marker='enumerate'><groupfilter function='member' level='[Event Key]' member='101' /></groupfilter></group>",
    );
    let xml = with_filter(
        &set,
        "<filter class='categorical' column='[federated.join-grain].[An Event]' />",
    );
    refused_member(&plan(&xml, None), VIEW, "joinFilterOnOther");
}

#[test]
fn join_grain_refuses_data_source_filter_on_b() {
    let xml = JOIN.replace("    </datasource>", "      <filter class='categorical' column='[Event Key]'><groupfilter function='member' level='[Event Key]' member='101' /></filter>\n    </datasource>");
    refused_member(&plan(&xml, None), VIEW, "joinDataSourceFilter");
}

#[test]
fn join_grain_refuses_data_source_filter_on_u() {
    let xml = JOIN.replace("    </datasource>", "      <filter class='categorical' column='[Members Plan Key]'><groupfilter function='member' level='[Members Plan Key]' member='1' /></filter>\n    </datasource>");
    refused_member(&plan(&xml, None), VIEW, "joinDataSourceFilter");
}

#[test]
fn join_grain_refuses_dimension_of_other() {
    let xml = instance(JOIN, "<column-instance column='[Event Key]' derivation='None' name='[none:Event Key:ok]' pivot='key' type='ordinal' />")
        .replace(ROW_DIMENSION, "<rows>[federated.join-grain].[none:Event Key:ok]</rows>");
    refused_member(&plan(&xml, None), VIEW, "joinDimensionOfOther");

    let lod = add_column(
        JOIN,
        "<column datatype='real' name='[Amount by Event]' role='measure' type='quantitative'><calculation class='tableau' formula='{FIXED [Event Key] : SUM([Amount])}' /></column>",
    );
    let lod = instance(&lod, "<column-instance column='[Amount by Event]' derivation='Avg' name='[avg:Amount by Event:qk]' pivot='key' type='quantitative' />")
        .replace(COLS, "<cols>([federated.join-grain].[sum:Join Value:qk] + [federated.join-grain].[avg:Amount by Event:qk])</cols>");
    refused_member(&plan(&lod, None), VIEW, "joinDimensionOfOther");
}

fn live_plan(
    xml: &str,
    mut replace_count: impl FnMut(&str, &str, super::KeyCounts) -> super::KeyCounts,
) -> DataPlan {
    let (model, mut names) = lookup_model(xml);
    let binding = names.sources.get_mut("federated.join-grain").unwrap();
    binding.statistics_command = Some("rayfin-migrate migrate statistics".to_owned());
    let is_bridge = |relation: &str| matches!(relation, "Members_2C3D" | "Accounts_2C3D");
    for table in &mut binding.tables {
        table.row_count = Some(if is_bridge(&table.relation) { 4 } else { 6 });
    }
    for r in &mut binding.relationships {
        for key in [&mut r.first, &mut r.second] {
            let t = key.relation.as_str();
            key.counts = Some(replace_count(
                t,
                &key.describe(),
                counts(if is_bridge(t) { 4 } else { 3 }, 0, 0),
            ));
        }
    }
    plan_workbook(&model, &names, &PlanOptions::default()).plan
}

#[test]
fn key_collation_is_checked_on_the_other_edge_of_a_join_grain() {
    let fields = ["[Members Event Key]", "[Event Key]"];
    let (model, mut names) = lookup_model(&text_key_fields(JOIN, &fields));
    case_split_keys(
        &mut names,
        "federated.join-grain",
        1,
        [(fields[0], Some("binary")), (fields[1], Some("LEN_RUS_S2"))],
    );
    let plan = plan_workbook(&model, &names, &PlanOptions::default()).plan;
    refuses_key_collation(&plan, VIEW, fields[1], "LEN_RUS_S2");
}

#[test]
fn text_key_proof_on_the_other_edge_of_a_join_grain() {
    // Vary the bridge key so the worksheet's FIXED expression does not read the changed column.
    let fields = ["[Event Key]", "[Members Event Key]"];
    let source = "federated.join-grain";
    let (model, mut names) = lookup_model(&text_key_fields(JOIN, &fields));
    let binding = names.sources.get_mut(source).unwrap();
    for table in &mut binding.tables {
        table.row_count = Some(if table.relation == "Members_2C3D" {
            4
        } else {
            6
        });
    }
    names.set_key_counts(source, 0, counts(4, 0, 0), counts(4, 0, 0));
    names.set_key_counts(source, 1, counts(4, 0, 1), counts(3, 0, 0));
    assert_text_key_proof_cases(&model, names, source, 1, fields, VIEW);
}

#[test]
fn join_grain_refuses_null_keys() {
    for table in ["Plans_0A1B", "Events_4E5F", "Members_2C3D"] {
        let p = live_plan(JOIN, |t, _, c| {
            if t == table {
                counts(c.distinct.min(3), 1, 0)
            } else {
                c
            }
        });
        refused_member(&p, VIEW, "joinNullKey");
    }
}

#[test]
fn join_grain_refuses_unmatched_a() {
    let p = live_plan(JOIN, |t, _, c| {
        if t == "Plans_0A1B" {
            counts(c.distinct, 0, 1)
        } else {
            c
        }
    });
    refused_member(&p, VIEW, "joinUnmatched");
}

const BRIDGE: [(u64, u64); 4] = [(1, 101), (2, 102), (3, 103), (4, 104)];
const ROOT_WITH_MATCHES: [u64; 6] = [1, 1, 2, 2, 3, 4];
const OTHER_WITH_MATCHES: [u64; 6] = [101, 101, 102, 102, 103, 103];

fn live_plan_for_keys(root: [u64; 6], bridge: [(u64, u64); 4], other: [u64; 6]) -> DataPlan {
    let bridge_root = bridge.map(|(a, _)| a);
    let bridge_other = bridge.map(|(_, b)| b);
    let end = |own: &[u64], related: &[u64]| {
        let distinct = own.iter().collect::<std::collections::BTreeSet<_>>().len();
        let unmatched = own.iter().filter(|k| !related.contains(k)).count();
        counts(distinct as u64, 0, unmatched as u64)
    };
    live_plan(JOIN, |table, key, _| match (table, key) {
        ("Plans_0A1B", _) => end(&root, &bridge_root),
        ("Members_2C3D", "[Members Plan Key]") => end(&bridge_root, &root),
        ("Members_2C3D", "[Members Event Key]") => end(&bridge_other, &other),
        ("Events_4E5F", _) => end(&other, &bridge_other),
        _ => panic!("unexpected key {key} of {table}"),
    })
}

#[test]
fn join_grain_non_root_unmatched_other_is_refused() {
    let p = live_plan_for_keys(ROOT_WITH_MATCHES, BRIDGE, [101, 101, 102, 102, 105, 105]);
    let message = refused_member(&p, VIEW, "joinUnmatched");
    assert!(
        message.contains("`Events`") && message.contains("`Members`"),
        "{message}"
    );
}

#[test]
fn join_grain_non_root_unmatched_bridge_is_refused() {
    // The unmatched bridge row carries no events in the first case and two in the second.
    for bridge in [BRIDGE, [(1, 101), (2, 102), (3, 104), (4, 103)]] {
        let p = live_plan_for_keys([1, 1, 2, 2, 3, 3], bridge, OTHER_WITH_MATCHES);
        let message = refused_member(&p, VIEW, "joinUnmatched");
        assert!(
            message.contains("`Members`") && message.contains("`Plans`"),
            "{message}"
        );
        assert!(
            message.contains("`Events`") && message.contains("would be left out"),
            "{message}"
        );
    }
}

#[test]
fn join_grain_non_root_unmatched_control_plans() {
    let p = live_plan_for_keys(ROOT_WITH_MATCHES, BRIDGE, OTHER_WITH_MATCHES);
    assert_eq!(query(&p, VIEW).table, "Plans");
}

#[test]
fn join_grain_refuses_non_unique_u() {
    let p = live_plan(JOIN, |t, _, c| {
        if t == "Members_2C3D" {
            counts(3, 0, 0)
        } else {
            c
        }
    });
    refused_member(&p, VIEW, "manyToMany");
}

#[test]
fn join_grain_refuses_fan_out_chain() {
    let star = live_plan(JOIN, |_, _, c| c);
    assert_eq!(query(&star, VIEW).table, "Plans");

    // The same key-constant FIXED now reaches Plans from Events through two many ends.
    let chain = live_plan(JOIN, |table, key, c| match (table, key) {
        ("Events_4E5F", _) => counts(6, 0, 0),
        ("Members_2C3D", "[Members Event Key]") => counts(3, 0, 0),
        _ => c,
    });
    refused_member(&chain, VIEW, "fanOutChain");
}

#[test]
fn join_grain_refuses_two_paths() {
    // Clone the two related tables and their FIXED measure, but keep Plans as the common root.
    let mut xml = JOIN.replace("\r\n", "\n");
    for (start, end) in [
        (
            "          <relation connection='db.one' name='Members'",
            "\n        </relation>",
        ),
        (
            "      <column datatype='integer' name='[Members Plan Key]'",
            "\n      <extract",
        ),
        (
            "            <relation name='Members_2C3D'",
            "\n          </relation>",
        ),
        (
            "            <metadata-record class='column'>\n              <remote-name>Members Plan Key",
            "\n          </metadata-records>",
        ),
        (
            "          <object caption='Members'",
            "\n        </objects>",
        ),
        ("          <relationship>", "\n        </relationships>"),
    ] {
        let start = xml.find(start).unwrap();
        let end = start + xml[start..].find(end).unwrap();
        let second = xml[start..end]
            .replace("Members", "Accounts")
            .replace("Events", "Renewals")
            .replace("Event", "Renewal")
            .replace("Score", "Price")
            .replace("Join Value", "Renewal Value");
        xml.insert_str(end, &format!("\n{second}"));
    }
    let xml = instance(
        &xml,
        "<column-instance column='[Renewal Value]' derivation='Sum' name='[sum:Renewal Value:qk]' pivot='key' type='quantitative' />",
    );
    let first = "[federated.join-grain].[sum:Join Value:qk]";
    let second = "[federated.join-grain].[sum:Renewal Value:qk]";
    let with_counts = |xml: &str| live_plan(xml, |_, _, _| counts(4, 0, 0));
    for measure in [first, second] {
        let one = with_counts(&xml.replace(COLS, &format!("<cols>{measure}</cols>")));
        assert!(joined(&one).is_some(), "{measure} must plan on its own");
    }

    let both = with_counts(&xml.replace(COLS, &format!("<cols>({first} + {second})</cols>")));
    refused_member(&both, VIEW, "fanOutChain");
}

#[test]
fn join_grain_refuses_inside_lod_beside_other_dimension() {
    let xml = JOIN.replace(VALUE, &format!("{{FIXED [Plan Key] : MAX({VALUE})}}"));
    let p = plan(&xml, None);
    let w = sheet(&p, VIEW);
    assert!(w.query.is_none(), "{VIEW} planned");
    assert!(
        w.blockers.iter().any(|b| {
            b.message.contains("reads a join calculation")
                && b.message
                    .contains("the view groups by a dimension from `Plans`")
        }),
        "{:?}",
        w.blockers
    );
}

#[test]
fn join_grain_refuses_inside_lod() {
    let xml = JOIN
        .replace(VALUE, &format!("{{FIXED [Plan Key] : MAX({VALUE})}}"))
        .replace(ROW_DIMENSION, "<rows />");
    refused_member(&plan(&xml, None), VIEW, "joinInsideLod");
}

#[test]
fn join_grain_refuses_lod_of_own() {
    let xml = JOIN.replace(
        VALUE,
        &format!("{VALUE} + {{FIXED [Plan Key] : MIN([Amount])}}"),
    );
    refused_member(&plan(&xml, None), VIEW, "joinLodOfOwn");
}

#[test]
fn join_grain_refuses_three_tables() {
    let xml = TREE
        .replace("[Amount] * LEN([Manager])", "[Amount] * {FIXED [Region (Regions)] : MAX(LEN([Region Name]))} * {FIXED [Product (Products)] : MAX(LEN([Category]))}")
        .replace("<expression op='[Product]' />", "<expression op='[Zone (Staff)]' />")
        .replace("<first-end-point object-id='Sales_0A1B' />\n            <second-end-point object-id='Products_6A7B' />",
            "<first-end-point object-id='Staff_2C3D' />\n            <second-end-point object-id='Products_6A7B' />");
    let (model, names) = tree_names_of(&xml);
    refused_member(
        &plan_workbook(&model, &names, &PlanOptions::default()).plan,
        "Mixed Calc",
        "joinThreeTables",
    );
}

#[test]
fn join_grain_refuses_relationship_settings() {
    let xml = JOIN.replace(
        "<second-end-point object-id='Events_4E5F' />",
        "<second-end-point object-id='Events_4E5F' made-up='1' />",
    );
    refused_member(&plan(&xml, None), VIEW, "relationshipSettings");
}

#[test]
fn join_grain_table_calc_reads_the_weighted_aggregate() {
    let xml = add_column(
        JOIN,
        "<column datatype='real' name='[Running]' role='measure' type='quantitative'><calculation class='tableau' formula='RUNNING_SUM(SUM([Join Value]))' /></column>",
    );
    let xml = instance(&xml, "<column-instance column='[Running]' derivation='User' name='[usr:Running:qk]' pivot='key' type='quantitative'><table-calc ordering-type='Columns' /></column-instance>")
        .replace(COLS, "<cols>[federated.join-grain].[usr:Running:qk]</cols>");
    let p = plan(&xml, None);
    let q = query(&p, VIEW);
    assert_eq!(q.table_calcs.len(), 1);
    let value = column_for(&p, sum_column(&q.measures[0].expr));
    assert_eq!(
        plans_values(&p, &format!("SUM(`{value}`) FROM plans_0a1b_model")),
        40.0
    );
}

#[test]
fn join_grain_sums_non_integer_values() {
    let p = plan(JOIN, None);
    let value = column_for(&p, sum_column(&query(&p, VIEW).measures[0].expr));
    let rows = ROWS.replace("(1, 2), (2, 8)", "(1, 2.25), (2, 8.5)");
    let table = sql_table(&p, "Plans");
    let result = run_derive(
        &table,
        &rows,
        &format!("SELECT SUM(`{value}`) FROM plans_0a1b_model"),
    );
    assert_eq!(result["value"], 44.0);
}

#[test]
fn join_grain_grouped_and_plain_lookups_stay_separate() {
    let xml = add_column(
        JOIN,
        "<column datatype='real' name='[Bridge Value]' role='measure' type='quantitative'><calculation class='tableau' formula='[Amount] + [Members Event Key]' /></column>",
    );
    let xml = instance(&xml, "<column-instance column='[Bridge Value]' derivation='Sum' name='[sum:Bridge Value:qk]' pivot='key' type='quantitative' />")
        .replace(COLS, "<cols>([federated.join-grain].[sum:Join Value:qk] + [federated.join-grain].[sum:Bridge Value:qk])</cols>");
    let p = plan(&xml, None);
    assert_eq!(query(&p, VIEW).measures.len(), 2);
    let table = p
        .designs
        .iter()
        .flat_map(|d| d.tables.iter())
        .find(|t| t.name == "Plans")
        .unwrap();
    assert_eq!(table.lookups.len(), 2);
    assert_eq!(table.lookups[0].table, "members_2c3d");
    assert_eq!(table.lookups[1].table, "members_2c3d");
    assert_eq!(
        sql_table(&p, "Plans").reads,
        ["events_4e5f", "members_2c3d"]
    );
}

#[test]
fn join_grain_restaging_other_changes_recorded_inputs() {
    let table = sql_table(&plan(JOIN, None), "Plans");
    let read = |b| {
        super::run_derive_with_versions(
            &table,
            ROWS,
            "SELECT COUNT(*) FROM plans_0a1b_model",
            json!({"plans_0a1b": 7, "members_2c3d": 12, "events_4e5f": b}),
        )
    };
    let before = read(3);
    let after = read(4);
    assert_eq!(before["value"], 5);
    assert_eq!(after["value"], 5);
    assert_eq!(
        before["versionedReads"],
        json!([["plans_0a1b", 7], ["events_4e5f", 3], ["members_2c3d", 12]])
    );
    assert_eq!(
        after["versionedReads"],
        json!([["plans_0a1b", 7], ["events_4e5f", 4], ["members_2c3d", 12]])
    );
}
