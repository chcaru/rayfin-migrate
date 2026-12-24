use super::super::super::{
    Column, Finding, Link, LinkKind, ReadFailure, Sha256Digest, bundle_budget, inspect,
};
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
fn select_listed_with_into_reports_an_action() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    data.oracle.queries[1].sql = "SELECT [Name] INTO [Copy] FROM [Order Details]".into();
    let (views, reports) = admit(&data, &plan(&data.oracle), &bundle_budget(fixture.dir()));
    assert!(!views.contains_key(&data.oracle.queries[1].id));
    assert_eq!(
        serde_json::to_value(&reports[1].reasons).unwrap(),
        serde_json::json!([{"code":"ACC0711","cause":"action"}])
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
        (vec![not_run(QueryNotRunReason::Action)], "actionNotRun"),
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
            serde_json::json!(reasons),
            "{cause}"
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
    let budget = bundle_budget(fixture.dir());
    let refusal = |sql: &str, plan: &TablePlan<'_>, columns: &[Column]| {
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
    for (edge, change) in [
        (
            "canonical type",
            (|col: &mut Column| col.value_type = ValueType::Integer) as fn(&mut Column),
        ),
        ("type code", |col: &mut Column| col.type_code = 3),
        ("scale", |col: &mut Column| col.scale = Some(2)),
    ] {
        let mut bad = columns.clone();
        change(&mut bad[0]);
        let issue = refusal(&q.sql, table, &bad);
        assert_eq!(
            (issue.code, issue.cause, issue.field.as_deref()),
            (codes::SQL_QUERY_SCHEMA, "schema", Some("Order ID")),
            "{edge}"
        );
    }
    let missing = refusal(&q.sql, table, &columns[..1]);
    let mut wider = columns.clone();
    wider.push(columns[0].clone());
    for issue in [missing, refusal(&q.sql, table, &wider)] {
        assert_eq!(
            (issue.code, issue.cause, issue.field.as_deref()),
            (codes::SQL_QUERY_SCHEMA, "schema", None)
        );
    }
    let duplicate = refusal(
        "SELECT [Order ID], [Order ID] FROM [Order Details]",
        table,
        &[columns[0].clone(), columns[0].clone()],
    );
    assert_eq!(
        (duplicate.code, duplicate.cause, duplicate.field.as_deref()),
        (codes::SQL_QUERY_SCHEMA, "schema", Some("Order ID"))
    );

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
fn unverifiable_description_has_no_query_id() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    for (name, object_kind) in [
        ("Unreadable", ObjectKind::Query),
        ("Table", ObjectKind::Table),
    ] {
        data.oracle.findings.push(Finding {
            exporter: "invented".to_owned(),
            detail: FindingDetail::ReadFailed {
                object: ReadFailureObject::Description {
                    name: name.into(),
                    object_kind,
                },
                failure: ReadFailure::EngineError { error: 900 },
            },
        });
    }
    let (views, reports) = admit(&data, &plan(&data.oracle), &bundle_budget(fixture.dir()));
    assert_eq!(views.len(), 2);
    assert_eq!(reports.len(), 3);
    assert_eq!(
        serde_json::to_value(reports.last().unwrap()).unwrap(),
        serde_json::json!({"name":"Unreadable","state":"refused",
            "reasons":[{"code":"ACC0711","cause":"descriptionAbsent"}]})
    );
}

#[test]
fn parsed_refusal_loci_omit_unsafe_names_without_losing_the_cause() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    for (name, keep) in [
        ("Absent".to_owned(), true),
        ("🦊".repeat(65), false),
        ("Trailing ".to_owned(), false),
    ] {
        for (sql, locus, code, cause) in [
            (
                format!("SELECT [Name] FROM [{name}]"),
                "source",
                "ACC0714",
                "sourceAbsent",
            ),
            (
                format!("SELECT [Order Details].[{name}] FROM [Order Details]"),
                "field",
                "ACC0717",
                "field",
            ),
        ] {
            data.oracle.queries[1].sql = sql;
            let (views, reports) = admit(&data, &plan(&data.oracle), &bundle_budget(fixture.dir()));
            let mut reason = serde_json::json!({"code":code,"cause":cause});
            if keep {
                reason[locus] = serde_json::json!(name);
            }
            assert!(!views.contains_key(&data.oracle.queries[1].id));
            assert_eq!(
                serde_json::to_value(&reports[1].reasons).unwrap(),
                serde_json::json!([reason]),
                "{locus}: {name:?}"
            );
        }
    }
}

#[test]
fn binder_charges_field_lookup_work_and_retained_sort_keys_separately() {
    let fixture = bundle("synthetic3");
    let data = inspect(fixture.dir()).unwrap().bundle;
    let plans = plan(&data.oracle);
    let table = &plans[&data.oracle.tables[0].id];
    let attempt = |index: usize, sql, budget: &ReadBudget, saved| {
        let q = &data.oracle.queries[index];
        bind(
            projection::parse(&bundle_budget(fixture.dir()), sql).unwrap(),
            table,
            &q.result.as_ref().unwrap().columns,
            saved,
            budget,
            &mut report(&q.name, None),
        )
        .map_err(|issue| (issue.code, issue.cause))
    };
    let limit = Err((codes::SQL_QUERY_SYNTAX, "bindingLimit"));
    let plain = "SELECT [Name] FROM [Order Details]";
    let sorted = "SELECT [Name] FROM [Order Details] ORDER BY [Name]";
    let work = table.table.fields.len() as u64;
    assert!(attempt(1, plain, &ReadBudget::new(4096, work), None).is_ok());
    assert_eq!(
        attempt(1, plain, &ReadBudget::new(4096, work - 1), None),
        limit
    );
    assert!(attempt(1, plain, &ReadBudget::new(0, 1000), None).is_ok());
    let record = ReadBudget::new(4096, 1000);
    record.record::<SortKey>().unwrap();
    let name = ReadBudget::new(4096, 1000);
    name.charge_text("Name".len()).unwrap();
    for cap in [record.used().bytes, name.used().bytes] {
        assert_eq!(attempt(1, sorted, &ReadBudget::new(cap, 1000), None), limit);
    }
    assert!(attempt(1, sorted, &ReadBudget::new(4096, 1000), None).is_ok());
    let two = "SELECT [Order ID], [Unit Price] FROM [Order Details]";
    let saved = "[It's mine].[Order ID] DESC";
    let parse_budget = ReadBudget::new(4096, 1000);
    projection::saved_order(&parse_budget, saved).unwrap();
    let sort_name = ReadBudget::new(4096, 1000);
    sort_name.charge_text("Order ID".len()).unwrap();
    let exact =
        2 * work + parse_budget.used().steps + record.used().steps + sort_name.used().steps + 4; // Two projected columns for lookup and two for exposure.
    assert_eq!(
        attempt(0, two, &ReadBudget::new(4096, exact - 1), Some(saved)),
        limit
    );
    assert!(attempt(0, two, &ReadBudget::new(4096, exact), Some(saved)).is_ok());
}

#[test]
fn mapped_table_types_outside_the_query_whitelist_are_refused() {
    let fixture = bundle("synthetic3");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    let index = data.oracle.tables[0]
        .fields
        .iter()
        .position(|f| f.name == "Name")
        .unwrap();
    for (ty, code) in [
        (ValueType::YesNo, 1),
        (ValueType::Byte, 2),
        (ValueType::LargeNumber, 16),
        (ValueType::Single, 6),
        (ValueType::Double, 7),
        (ValueType::Decimal, 20),
        (ValueType::Guid, 15),
        (ValueType::OleObject, 11),
    ] {
        let field = &mut data.oracle.tables[0].fields[index];
        field.value_type = Some(ty);
        field.type_code = code;
        field.precision = (ty == ValueType::Decimal).then_some(10);
        field.scale = (ty == ValueType::Decimal).then_some(2);
        let column = Column {
            name: field.name.clone(),
            value_type: ty,
            type_code: code,
            scale: None,
        };
        let plans = plan(&data.oracle);
        let table = &plans[&data.oracle.tables[0].id];
        assert!(table.kinds[index].is_some(), "{ty:?}");
        let budget = bundle_budget(fixture.dir());
        let ast = projection::parse(&budget, &data.oracle.queries[1].sql).unwrap();
        let result = bind(
            ast,
            table,
            &[column],
            None,
            &budget,
            &mut report("invented", None),
        );
        assert_eq!(
            result
                .as_ref()
                .map_err(|i| (&i.code, i.cause, i.field.as_deref())),
            Err((&codes::SQL_QUERY_PROJECTION, "type", Some("Name"))),
            "{ty:?}"
        );
    }
}

#[test]
fn catalogue_requires_one_safe_carried_local_source() {
    let fixture = bundle("synthetic3");
    for (name, table, cause, locus) in [
        ("Elsewhere", None, "sourceNotLocalTable", true),
        ("It's mine", None, "sourceNotLocalTable", true),
        ("Order Details", None, "sourceAmbiguous", true),
        ("MSysInvented", Some("MSysInvented"), "sourceName", true),
        ("MSYSInvented", Some("MSYSInvented"), "sourceName", true),
        ("#Temporary", Some("#Temporary"), "sourceName", true),
        ("~Hidden", Some("~Hidden"), "sourceName", true),
        ("Trailing ", Some("Trailing "), "sourceName", false),
        ("Order Details ", Some("Order Details"), "sourceName", false),
        ("äpfel", Some("Äpfel"), "sourceName", true),
        ("Uncarried", Some("Uncarried"), "sourceNotCarried", true),
    ] {
        let mut data = inspect(fixture.dir()).unwrap().bundle;
        for link in ["Elsewhere", "ORDER DETAILS"] {
            if table.is_some() && link == "ORDER DETAILS" {
                continue;
            }
            data.oracle.links.push(Link {
                name: link.into(),
                kind: LinkKind::Access,
                digest: Sha256Digest::of(b"invented"),
            });
        }
        if let Some(table) = table {
            data.oracle.tables[0].name = table.into();
        }
        data.oracle.queries[1].sql = format!("SELECT [Name] FROM [{name}]");
        let mut plans = plan(&data.oracle);
        if cause == "sourceNotCarried" {
            plans
                .get_mut(&data.oracle.tables[0].id)
                .unwrap()
                .reasons
                .insert((codes::SQL_QUERY_SOURCE, None));
        }
        let (views, reports) = admit(&data, &plans, &bundle_budget(fixture.dir()));
        assert!(!views.contains_key(&data.oracle.queries[1].id), "{name}");
        let mut reason = serde_json::json!({"code":"ACC0714","cause":cause});
        if locus {
            reason["source"] = serde_json::json!(name);
        }
        assert_eq!(
            serde_json::to_value(&reports[1].reasons).unwrap(),
            serde_json::json!([reason]),
            "{name}"
        );
    }
}

#[test]
fn view_names_reject_case_collisions_and_unsafe_suffixes() {
    let fixture = bundle("synthetic3");
    for (name, surviving) in [
        ("It's mine".to_owned(), 0),
        ("IT'S MINE".to_owned(), 0),
        ("Trailing ".to_owned(), 1),
        ("x".repeat(129), 1),
    ] {
        let mut data = inspect(fixture.dir()).unwrap().bundle;
        data.oracle.queries[1].name.clone_from(&name);
        data.package.inventory.queries[1]
            .as_read_mut()
            .unwrap()
            .name = bundle_budget(fixture.dir()).keep(&name).unwrap();
        let (views, reports) = admit(&data, &plan(&data.oracle), &bundle_budget(fixture.dir()));
        assert!(!views.contains_key(&data.oracle.queries[1].id), "{name}");
        assert_eq!(views.len(), surviving, "{name}");
        assert_eq!(
            serde_json::to_value(&reports[1].reasons).unwrap(),
            serde_json::json!([{"code":"ACC0717","cause":"name"}]),
            "{name}"
        );
    }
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
