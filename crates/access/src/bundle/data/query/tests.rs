use super::super::super::{Column, Finding, ReadFailure, bundle_budget, inspect};
use super::super::plan::plan;
use super::*;
use crate::Kept;
use rfm_testkit::access::bundle;

#[test]
fn admission_requires_a_part_an_oracle_and_the_exact_schema() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    let inspect = |data: &Bundle| {
        let plans = plan(&data.oracle);
        let budget = bundle_budget(fixture.dir());
        let (views, reports) = admit(data, &plans, &budget);
        (
            views.len(),
            reports
                .iter()
                .flat_map(|r| r.reasons.iter().map(|r| r.cause))
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(inspect(&data), (2, Vec::new()));
    data.oracle.queries[0].result.as_mut().unwrap().columns[0]
        .name
        .push('x');
    data.oracle.queries[1].parameters = None;
    assert_eq!(
        inspect(&data),
        (0, vec!["schema", "parameterMetadataUnknown"])
    );
    data.package.inventory.queries = Default::default();
    let (_, causes) = inspect(&data);
    assert_eq!(
        causes.iter().filter(|&&c| c == "queryPartAbsent").count(),
        2
    );
}

#[test]
fn missing_query_result_reports_named_findings_without_detail() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    let unchanged = inspect(fixture.dir()).unwrap().bundle;
    let plans = plan(&unchanged.oracle);
    let query = data.oracle.queries[0].id;
    let table = data.oracle.tables[0].id;
    let query_object = ObjectId::Query { query };
    let failed = QueryNotRunReason::Failed {
        failure: ReadFailure::EngineError { error: 900 },
    };
    let not_run = |reason| FindingDetail::QueryNotRun { query, reason };
    let row_large = |object| FindingDetail::RowTooLarge {
        object,
        count: 1,
        bytes: 900,
        limit: 500,
    };
    let finding = |detail| Finding {
        exporter: "invented".to_owned(),
        detail,
    };
    data.oracle.queries[0].result = None;
    for (details, cause) in [
        (vec![], "noResult"),
        (vec![row_large(ObjectId::Table { table })], "noResult"),
        (vec![not_run(failed)], "failed"),
        (vec![not_run(QueryNotRunReason::Parameters)], "parameters"),
        (vec![not_run(QueryNotRunReason::Action)], "action"),
        (
            vec![not_run(QueryNotRunReason::DataDefinition)],
            "dataDefinition",
        ),
        (vec![not_run(QueryNotRunReason::PassThrough)], "passThrough"),
        (vec![not_run(QueryNotRunReason::Crosstab)], "crosstab"),
        (vec![not_run(QueryNotRunReason::ColumnType)], "columnType"),
        (vec![not_run(QueryNotRunReason::UnknownKind)], "unknownKind"),
        (
            vec![not_run(QueryNotRunReason::EngineNotSandboxed)],
            "engineNotSandboxed",
        ),
        (
            vec![FindingDetail::ResultTooLarge {
                query,
                count: Some(11),
                limit: 10,
            }],
            "resultTooLarge",
        ),
        (
            vec![row_large(query_object), not_run(failed)],
            "rowTooLarge",
        ),
        (
            vec![
                not_run(failed),
                FindingDetail::ValueTooLarge {
                    object: query_object,
                    column: std::num::NonZeroU32::MIN,
                    count: 1,
                    bytes: 900,
                    limit: 500,
                },
            ],
            "valueTooLarge",
        ),
        (
            vec![not_run(QueryNotRunReason::ExternalSource)],
            "externalSourceNotRun",
        ),
    ] {
        data.oracle.findings = details.into_iter().map(finding).collect();
        let (views, reports) = admit(&data, &plans, &bundle_budget(fixture.dir()));
        assert!(!views.contains_key(&query));
        let mut reasons = vec![serde_json::json!({"code":"ACC0712","cause":cause})];
        if cause == "externalSourceNotRun" {
            reasons.push(serde_json::json!({"code":"ACC0714","cause":"externalSource"}));
        }
        assert_eq!(
            serde_json::to_value(&reports[0].reasons).unwrap(),
            serde_json::json!(reasons)
        );
    }
}

#[test]
fn an_explicit_alias_is_unsupported_syntax() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    data.oracle.queries[0].sql = "SELECT [Order ID] AS [New Name] FROM [Order Details]".into();
    let (views, reports) = admit(&data, &plan(&data.oracle), &bundle_budget(fixture.dir()));
    assert!(!views.contains_key(&data.oracle.queries[0].id));
    assert_eq!(
        serde_json::to_value(&reports[0].reasons).unwrap(),
        serde_json::json!([{"code":"ACC0715","cause":"alias"}])
    );
}

#[test]
fn refuses_a_temporary_view_name_even_with_its_package_part() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    let part = data.package.inventory.queries[0].as_read_mut().unwrap();
    let query = &mut data.oracle.queries[0];
    assert_eq!(part.name.as_str(), query.name);
    part.name = Kept::fixed("#temporary");
    query.name = part.name.as_str().to_owned();
    let id = query.id;
    let plans = plan(&data.oracle);
    let budget = bundle_budget(fixture.dir());
    let (views, reports) = admit(&data, &plans, &budget);
    assert!(!views.contains_key(&id));
    assert_eq!(reports[0].name, "#temporary");
    assert_eq!(reports[0].reasons.len(), 1);
    assert_eq!(reports[0].reasons[0].code, codes::SQL_QUERY_SCHEMA);
    assert_eq!(reports[0].reasons[0].cause, "name");
}

#[test]
fn refuses_star_computed_fields_and_schema_drift() {
    let fixture = bundle("synthetic3");
    let data = inspect(fixture.dir()).unwrap().bundle;
    let plans = plan(&data.oracle);
    let table = &plans[&data.oracle.tables[0].id];
    let q = &data.oracle.queries[0];
    let columns = &q.result.as_ref().unwrap().columns;
    let mut wrong_type = columns.clone();
    wrong_type[0].value_type = ValueType::Integer;
    wrong_type[0].type_code = 3;
    let budget = bundle_budget(fixture.dir());
    let refusal = |sql, plan, columns| {
        bind(
            projection::parse(&budget, sql).unwrap(),
            plan,
            columns,
            None,
            &budget,
            &mut report("invented", None),
        )
        .unwrap_err()
    };
    assert_eq!(
        refusal("SELECT * FROM [Order Details]", table, columns).cause,
        "starDeferred"
    );
    let changed = refusal(&q.sql, table, &wrong_type);
    assert_eq!(
        (changed.cause, changed.field.as_deref()),
        ("schema", Some("Order ID"))
    );
    let missing = refusal(&q.sql, table, &columns[..1]);
    assert_eq!((missing.cause, missing.field.as_deref()), ("schema", None));

    let calculated = bundle("calculated-text");
    let data = inspect(calculated.dir()).unwrap().bundle;
    let plans = plan(&data.oracle);
    let table = plans.values().find(|p| p.reasons.is_empty()).unwrap();
    let field = table
        .table
        .fields
        .iter()
        .find(|f| f.expression.is_some())
        .unwrap();
    let sql = format!("SELECT [{}] FROM [{}]", field.name, table.table.name);
    let columns = [Column {
        name: field.name.clone(),
        value_type: field.value_type.unwrap(),
        type_code: field.type_code,
        scale: None,
    }];
    let computed = refusal(&sql, table, &columns);
    assert_eq!(
        (computed.cause, computed.field.as_deref()),
        ("computedFieldDeferred", Some(field.name.as_str()))
    );
}

#[test]
fn the_query_name_never_qualifies_statement_fields() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    for sql in [
        "SELECT [say \"hi\"].[Name] FROM [Order Details]",
        "SELECT [Name] FROM [Order Details] ORDER BY [say \"hi\"].[Name]",
    ] {
        data.oracle.queries[1].sql = sql.into();
        let (views, reports) = admit(&data, &plan(&data.oracle), &bundle_budget(fixture.dir()));
        assert_eq!(views.len(), 1);
        assert_eq!(reports[1].reasons[0].code, codes::SQL_QUERY_SCHEMA);
        assert_eq!(reports[1].reasons[0].cause, "field");
    }
}

#[test]
fn refusals_identify_the_kind_and_unavailable_source() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    data.oracle.queries[0].kind = Some(QueryKind::Union);
    data.oracle.queries[1].sql = "SELECT [Id] FROM [Absent table]".to_owned();
    let plans = plan(&data.oracle);
    let budget = bundle_budget(fixture.dir());
    let (_, reports) = admit(&data, &plans, &budget);
    let value = serde_json::to_value(reports).unwrap();
    assert_eq!(value[0]["kind"], "union");
    assert_eq!(value[0]["reasons"][0]["cause"], "kind");
    assert_eq!(value[1]["reasons"][0]["source"], "Absent table");
    assert_eq!(value[1]["reasons"][0]["cause"], "sourceAbsent");
}
