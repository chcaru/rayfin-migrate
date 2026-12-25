use std::fs;

use super::super::super::{
    Column, Finding, Link, LinkKind, ReadFailure, Sha256Digest, bundle_budget, inspect,
};
use super::super::plan::plan;
use super::*;
use crate::Kept;
use rfm_testkit::access::bundle;

const FROM: &str = "FROM Parcel INNER JOIN Crate ON Crate.CrateId=Parcel.CrateId";

fn join_fixture() -> (rfm_testkit::Fixture, Bundle) {
    let f = bundle("synthetic4");
    let mut b = inspect(f.dir()).unwrap().bundle;
    for table in &mut b.oracle.tables {
        if let Some(rows) = &mut table.rows {
            rows.count = 0;
        }
    }
    b.oracle.queries[1].result = b.oracle.queries[0].result.clone();
    b.oracle.queries[1].result.as_mut().unwrap().count = 0;
    b.oracle.queries[1].sql = format!("SELECT Crate.Label, Parcel.ParcelId {FROM}");
    let cols = &mut b.oracle.queries[1].result.as_mut().unwrap().columns;
    cols.swap(0, 1);
    cols[1].name = "ParcelId".into();
    (f, b)
}

fn joined<'a>(f: &Path, b: &'a Bundle) -> Admission<'a> {
    let plans = plan(&b.oracle);
    let (views, reports) = admit_at(b, &plans, &bundle_budget(f), f);
    assert!(views.contains_key(&b.oracle.queries[0].id), "{reports:?}");
    (views, reports)
}

fn refused_join(f: &Path, b: &Bundle, cause: &str) -> serde_json::Value {
    let (views, reports) = joined(f, b);
    let report = &reports[1];
    assert!(
        !views.contains_key(&b.oracle.queries[1].id),
        "{cause}: {report:?}"
    );
    assert_eq!(report.reasons.last().unwrap().cause, cause, "{report:?}");
    assert!(
        report.columns.is_empty() && report.proof.is_none(),
        "{report:?}"
    );
    serde_json::to_value(report).unwrap()
}

#[test]
fn joined_query_expands_a_qualified_star_in_place() {
    let (f, mut b) = join_fixture();
    b.oracle.queries[1].sql = format!("SELECT Crate.Label, Parcel.* {FROM}");
    let columns = &mut b.oracle.queries[1].result.as_mut().unwrap().columns;
    for (name, value_type, type_code) in [
        ("CrateId", ValueType::LongInteger, 4),
        ("Remark", ValueType::Text, 10),
    ] {
        columns.push(Column {
            name: name.into(),
            type_code,
            value_type,
            scale: None,
        });
    }
    let (views, reports) = joined(f.dir(), &b);
    let view = views[&b.oracle.queries[1].id].join.as_ref().unwrap();
    assert_eq!(view.edges, [[(0, 1), (1, 0)]]);
    let report = serde_json::to_value(&reports[1]).unwrap();
    assert_eq!(report["expandedColumns"], 3);
    assert_eq!(
        report["columns"],
        serde_json::json!([
            {"table":"t0001","field":"Label"}, {"table":"t0002","field":"ParcelId"},
            {"table":"t0002","field":"CrateId"}, {"table":"t0002","field":"Remark"}
        ])
    );
}

#[test]
fn joined_query_refuses_unsafe_keys_sources_and_projections() {
    let (f, mut b) = join_fixture();
    let good = b.oracle.queries[1].sql.clone();
    for (from, to, cause) in [
        ("JOIN Crate", "JOIN Parcel", "joinSelf"),
        (
            "Crate.CrateId=Parcel.CrateId",
            "Parcel.ParcelId=Parcel.CrateId",
            "joinPredicate",
        ),
        (
            "Crate.CrateId=Parcel.CrateId",
            "Unknown.CrateId=Parcel.CrateId",
            "joinPredicate",
        ),
        ("Crate.CrateId", "Crate.Label", "joinKeyType"),
        ("Crate.Label, Parcel.ParcelId", "CrateId", "field"),
        ("Crate.Label, Parcel.ParcelId", "*", "starMixed"),
        ("Crate.Label, Parcel.ParcelId", "Unknown.*", "starQualifier"),
        ("Crate.Label", "Crate.Sealed", "type"),
        ("JOIN Crate", "JOIN Absent", "sourceAbsent"),
        ("JOIN Crate", "JOIN CrateLabels", "sourceNotLocalTable"),
    ] {
        b.oracle.queries[1].sql = good.replacen(from, to, 1);
        let report = refused_join(f.dir(), &b, cause);
        if cause == "joinKeyType" {
            assert_eq!(report["reasons"][0]["field"], "Label");
            assert_eq!(report["reasons"][0]["source"], "Crate");
        }
    }
    b.oracle.queries[1].result = None;
    let denied = refused_join(f.dir(), &b, "sourceNotLocalTable");
    assert_eq!(
        denied["reasons"],
        serde_json::json!([
            {"code":"ACC0712","cause":"noResult"},
            {"code":"ACC0714","cause":"sourceNotLocalTable","source":"CrateLabels"}
        ])
    );
    b.oracle.queries[1].sql =
        "SELECT Crate.Label FROM Crate INNER JOIN Parcel ON Parcel.CrateId=Crate.CrateId".into();
    b.oracle.tables[1].rows = None;
    let (views, reports) = admit_at(&b, &plan(&b.oracle), &bundle_budget(f.dir()), f.dir());
    // Refuse the right side before consulting the result, regardless of which table is uncarried.
    assert!(views.contains_key(&b.oracle.queries[0].id));
    assert_eq!(reports[1].reasons.last().unwrap().cause, "sourceNotCarried");
    assert_eq!(
        reports[1].reasons.last().unwrap().source.as_deref(),
        Some("Parcel")
    );
    b.oracle.tables.pop();
    b.oracle.links.push(Link {
        name: "Parcel".into(),
        kind: LinkKind::Access,
        digest: Sha256Digest::of(b"invented"),
    });
    refused_join(f.dir(), &b, "sourceNotLocalTable");
}

#[test]
fn joined_query_keeps_the_saved_select_requirements() {
    let (f, mut b) = join_fixture();
    b.oracle.queries[1].parameters = None;
    refused_join(f.dir(), &b, "parameterMetadataUnknown");
    b.oracle.queries[1].parameters = Some(Vec::new());
    b.oracle.queries[1].name = "PackagePartMissing".into();
    refused_join(f.dir(), &b, "queryPartAbsent");
    let good =
        "SELECT Crate.Label FROM Crate INNER JOIN [#Local] ON [#Local].CrateId=Crate.CrateId";
    b.oracle.queries[1].sql = good.into();
    b.oracle.tables[1].name = "#Local".into();
    refused_join(f.dir(), &b, "sourceName");
    b.oracle.links.push(Link {
        name: "#Local".into(),
        kind: LinkKind::Access,
        digest: Sha256Digest::of(b"invented"),
    });
    refused_join(f.dir(), &b, "sourceAmbiguous");
}

#[test]
fn joined_query_refuses_non_inline_and_calculated_slots_and_keys() {
    let (f, mut b) = join_fixture();
    for (inline, expression, code, cause) in [
        (false, None, 4, "joinKeyType"),
        (true, Some("1"), 4, "joinKeyType"),
        (false, None, 101, "joinKeyType"),
        (false, None, 104, "joinKeyType"),
        (false, None, 10, "starColumnNotCarried"),
        (true, Some("[Remark]"), 10, "starCalculatedField"),
    ] {
        let parcel = &mut b.oracle.tables[1];
        let good = parcel.fields.clone();
        let star = cause.starts_with("star");
        let field = &mut parcel.fields[if star { 2 } else { 1 }];
        field.in_row = inline;
        field.expression = expression.map(str::to_owned);
        field.type_code = code;
        if star {
            b.oracle.queries[1].sql = format!("SELECT Parcel.* {FROM}");
        }
        let mut plans = plan(&b.oracle);
        // Isolate the binder guard when the planner already refuses this table.
        plans
            .get_mut(&b.oracle.tables[1].id)
            .unwrap()
            .reasons
            .clear();
        let (views, reports) = admit_at(&b, &plans, &bundle_budget(f.dir()), f.dir());
        assert!(views.contains_key(&b.oracle.queries[0].id));
        assert!(!views.contains_key(&b.oracle.queries[1].id));
        assert_eq!(
            reports[1].reasons[0].cause, cause,
            "{inline}: {expression:?}, {code}"
        );
        b.oracle.tables[1].fields = good;
    }
}

#[test]
fn joined_query_checks_dao_column_count_order_name_type_and_uniqueness() {
    let (f, mut b) = join_fixture();
    let original = b.oracle.queries[1].result.clone();
    let crate_id = b.oracle.queries[0].result.as_ref().unwrap().columns[0].clone();
    for case in [
        "short",
        "long",
        "order",
        "name",
        "duplicate",
        "type",
        "code",
        "scale",
        "256",
    ] {
        b.oracle.queries[1].sql = format!("SELECT Crate.Label, Parcel.ParcelId {FROM}");
        b.oracle.queries[1].result.clone_from(&original);
        let q = &mut b.oracle.queries[1];
        let cols = &mut q.result.as_mut().unwrap().columns;
        match case {
            "short" => {
                cols.pop();
            }
            "long" => cols.push(cols[0].clone()),
            "order" => cols.swap(0, 1),
            "name" => cols[0].name = "label".into(),
            "duplicate" => {
                q.sql = format!("SELECT Crate.CrateId, Parcel.CrateId {FROM}");
                *cols = vec![crate_id.clone(); 2];
            }
            "type" => cols[0].value_type = ValueType::LongText,
            "code" => cols[0].type_code = 12,
            "scale" => cols[0].scale = Some(1),
            _ => {
                b.oracle.tables[0].fields.pop();
                q.sql = format!("SELECT {} {FROM}", vec!["Crate.*"; 86].join(", "));
                cols.resize(258, cols[0].clone());
            }
        }
        refused_join(f.dir(), &b, "joinSchema");
    }
}

#[test]
fn joined_query_resolves_a_saved_sort_only_on_exposed_fields() {
    let (f, mut b) = join_fixture();
    b.oracle.queries[1].sql += " ORDER BY Crate.Kind";
    for (saved, cause) in [
        ("Parcel.ParcelId DESC", "savedOrderBy"),
        ("Crate.ParcelId DESC", "savedOrderByUnresolved"),
        ("Crate.Kind DESC", "savedOrderByUnresolved"),
    ] {
        b.package.inventory.queries[1]
            .as_read_mut()
            .unwrap()
            .saved_sort = Some(Kept::fixed(saved));
        let (views, reports) = joined(f.dir(), &b);
        assert!(views.contains_key(&b.oracle.queries[1].id));
        let report = serde_json::to_value(&reports[1]).unwrap();
        assert_eq!(report["proof"], "offlineJoinEvaluation");
        assert_eq!(report["reasons"][1]["cause"], cause);
        assert_eq!(
            report["orderBy"][0],
            serde_json::json!({
                "table":"t0001","field":"Kind","descending":false,"exposed":false
            })
        );
        if cause == "savedOrderBy" {
            assert_eq!(
                report["savedOrderBy"][0],
                serde_json::json!({
                    "table":"t0002","field":"ParcelId","descending":true,"exposed":true
                })
            );
        } else {
            assert!(report.get("savedOrderBy").is_none());
        }
    }
    b.package.inventory.queries[1]
        .as_read_mut()
        .unwrap()
        .saved_filter = true;
    refused_join(f.dir(), &b, "savedFilter");
}

#[test]
fn joined_aliases_use_exact_labels_and_only_saved_sorts_name_them() {
    let (f, mut b) = join_fixture();
    for t in &mut b.oracle.tables {
        t.rows.as_mut().unwrap().count = 0;
    }
    let good = format!("SELECT Crate.Label AS [ParcelId], Parcel.ParcelId AS [Original] {FROM}");
    let q = &mut b.oracle.queries[1];
    q.result.as_mut().unwrap().count = 0;
    q.result.as_mut().unwrap().columns[0].name = "ParcelId".into();
    q.result.as_mut().unwrap().columns[1].name = "Original".into();
    for sql in [
        good.replace("Parcel.ParcelId AS", "ParcelId AS"),
        format!("{good} ORDER BY [parcelid]"),
    ] {
        b.oracle.queries[1].sql = sql;
        assert_eq!(
            refused_join(f.dir(), &b, "field")["reasons"][0]["code"],
            "ACC0717"
        );
    }
    for (field, label, expected) in [
        ("ParcelId", "parcelid", "joinSchema"),
        ("Original", "PARCELID", "joinSchema"),
        ("Original", "Original ", "joinSchema"),
    ] {
        b.oracle.queries[1].sql = good.replace(&format!("AS [{field}]"), &format!("AS [{label}]"));
        let column = usize::from(field == "Original");
        let col = &mut b.oracle.queries[1].result.as_mut().unwrap().columns[column];
        if column == 1 {
            col.name = label.into();
        }
        refused_join(f.dir(), &b, expected);
        b.oracle.queries[1].result.as_mut().unwrap().columns[column].name = field.into();
    }
    b.oracle.queries[1].sql = format!("SELECT Crate.Label AS [PARCELID], Parcel.ParcelId {FROM}");
    let columns = &mut b.oracle.queries[1].result.as_mut().unwrap().columns;
    columns[0].name = "PARCELID".into();
    columns[1].name = "ParcelId".into();
    refused_join(f.dir(), &b, "joinSchema");
    let columns = &mut b.oracle.queries[1].result.as_mut().unwrap().columns;
    columns[0].name = "ParcelId".into();
    columns[1].name = "Original".into();
    b.oracle.queries[1].sql = format!("{good} ORDER BY Parcel.ParcelId");
    for (saved, resolved) in [
        ("[Original] DESC", true),
        ("[ParcelsPerCrate].[Original] DESC", true),
        ("[Parcel].[Original] DESC", false),
        ("[Label] DESC", false),
    ] {
        b.package.inventory.queries[1]
            .as_read_mut()
            .unwrap()
            .saved_sort = Some(Kept::fixed(saved));
        let (views, reports) = joined(f.dir(), &b);
        assert!(views.contains_key(&b.oracle.queries[1].id), "{reports:?}");
        let report = serde_json::to_value(&reports[1]).unwrap();
        assert_eq!(report["orderBy"][0]["field"], "ParcelId");
        assert_eq!(report["orderBy"][0]["exposed"], true);
        assert_eq!(report["columns"][1]["alias"], "Original");
        if resolved {
            assert_eq!(
                report["savedOrderBy"][0],
                serde_json::json!({
                    "table":"t0002","field":"ParcelId","alias":"Original","descending":true,"exposed":true
                })
            );
        } else {
            assert!(report.get("savedOrderBy").is_none());
            assert_eq!(report["reasons"][1]["cause"], "savedOrderByUnresolved");
        }
    }
}

#[test]
fn joined_star_can_expand_to_255_distinct_ordinal_labels_but_not_256() {
    let (f, mut b) = join_fixture();
    for t in &mut b.oracle.tables {
        t.rows.as_mut().unwrap().count = 0;
    }
    let q = &mut b.oracle.queries[1];
    let want = q.result.as_mut().unwrap();
    want.count = 0;
    let number = want.columns[1].clone();
    let numeric = |name| Column {
        name,
        ..number.clone()
    };
    let text = Column {
        name: "Remark".into(),
        ..want.columns[0].clone()
    };
    for width in [255, 256] {
        let wanted = b.oracle.queries[1].result.as_mut().unwrap();
        wanted.columns = (0..width - 3)
            .map(|i| numeric(format!("Col{i}")))
            .chain([
                numeric("ParcelId".into()),
                numeric("CrateId".into()),
                text.clone(),
            ])
            .collect();
        let projection = (0..width - 3)
            .map(|i| format!("Parcel.ParcelId AS Col{i}"))
            .chain(std::iter::once("Parcel.*".into()))
            .collect::<Vec<_>>()
            .join(", ");
        b.oracle.queries[1].sql = format!("SELECT {projection} {FROM}");
        if width == 255 {
            let (views, reports) = joined(f.dir(), &b);
            assert_eq!(
                views[&b.oracle.queries[1].id]
                    .join
                    .as_ref()
                    .unwrap()
                    .slots
                    .len(),
                255,
                "{reports:?}"
            );
        } else {
            refused_join(f.dir(), &b, "joinSchema");
        }
    }
}

fn full_join_spools() -> (rfm_testkit::Fixture, Bundle) {
    let (f, mut b) = join_fixture();
    for t in &mut b.oracle.tables {
        t.rows.as_mut().unwrap().count = 64;
    }
    let plans = plan(&b.oracle);
    for (p, values) in [
        (&plans[&b.oracle.tables[0].id], "1, NULL, 0, 0"),
        (&plans[&b.oracle.tables[1].id], "1, 1, NULL"),
    ] {
        let line = format!("{}{values});\n", super::super::sql::insert_prefix(p));
        fs::write(f.dir().join(p.table.id.to_string()), line.repeat(64)).unwrap();
    }
    (f, b)
}

fn heavy_alias(mut q: Query, width: usize) -> Query {
    let result = q.result.as_mut().unwrap();
    let text = result.columns[0].clone();
    let labels: Vec<_> = (0..width).map(|i| format!("Label{i}")).collect();
    let fields = labels
        .iter()
        .map(|name| format!("Crate.Label AS {name}"))
        .collect::<Vec<_>>();
    result.columns = labels
        .into_iter()
        .map(|name| Column {
            name,
            ..text.clone()
        })
        .collect();
    result.count = 4096;
    // 4096 candidate pairs at 128 units plus 4096 rows of NULL slots at 64.
    q.sql = format!("SELECT {} {FROM}", fields.join(", "));
    q
}

fn append_join(b: &mut Bundle, mut q: Query, n: usize, filtered: bool, budget: &ReadBudget) {
    q.id = serde_json::from_value(serde_json::json!(format!("q{n:04}"))).unwrap();
    q.name = format!("Join{n}");
    let mut part = b.package.inventory.queries[1].clone();
    let props = part.as_read_mut().unwrap();
    props.name = budget.keep(&q.name).unwrap();
    props.saved_filter = filtered;
    b.oracle.queries.push(q);
    budget.push(&mut b.package.inventory.queries, part).unwrap();
}

#[test]
fn joined_alias_preflight_does_not_apply_the_retired_work_gate() {
    let (f, mut b) = full_join_spools();
    for width in [14, 15] {
        b.oracle.queries[1] = heavy_alias(b.oracle.queries[1].clone(), width);
        let (views, reports) = joined(f.dir(), &b);
        assert!(views.contains_key(&b.oracle.queries[1].id), "{reports:?}");
    }
}

#[test]
fn aliased_joins_fit_beside_a_plain_join() {
    let (f, mut b) = full_join_spools();
    let old = b.oracle.queries[1].id;
    let heavy = heavy_alias(b.oracle.queries[1].clone(), 14);
    let budget = bundle_budget(f.dir());
    for n in 3..=7 {
        append_join(&mut b, heavy.clone(), n, false, &budget);
    }
    let (views, reports) = joined(f.dir(), &b);
    assert!(views.contains_key(&old));
    for q in &b.oracle.queries[2..] {
        assert!(views.contains_key(&q.id), "{reports:?}");
    }
}

#[test]
fn already_refused_joins_do_not_use_the_preflight_work_allowance() {
    let (f, mut b) = full_join_spools();
    let heavy = heavy_alias(b.oracle.queries[1].clone(), 14);
    let budget = bundle_budget(f.dir());
    for n in 3..=7 {
        append_join(&mut b, heavy.clone(), n, n < 7, &budget);
    }
    let [left, right] = [0, 1].map(|i| {
        fs::metadata(f.dir().join(b.oracle.tables[i].id.to_string()))
            .unwrap()
            .len()
    });
    let (views, reports) =
        query_proof::with_preflight_reads(2 * (left + right), || joined(f.dir(), &b));
    assert!(views.contains_key(&b.oracle.queries[6].id), "{reports:?}");
    for i in 2..6 {
        assert!(!views.contains_key(&b.oracle.queries[i].id));
    }
    for refused in &reports[2..6] {
        assert_eq!(refused.reasons.len(), 1);
        assert_eq!(refused.reasons[0].cause, "savedFilter");
    }
}

#[test]
fn admitting_a_deferred_alias_does_not_reorder_the_reports() {
    let (f, mut b) = full_join_spools();
    let old = b.oracle.queries[1].clone();
    let budget = bundle_budget(f.dir());
    for n in 3..=12 {
        append_join(&mut b, old.clone(), n, false, &budget);
    }
    append_join(&mut b, heavy_alias(old, 14), 13, false, &budget);
    let extra = b.oracle.queries.last().unwrap().id;
    b.oracle.queries.rotate_right(1);
    let (actual, reports) = admit_at(&b, &plan(&b.oracle), &bundle_budget(f.dir()), f.dir());
    assert!(actual.contains_key(&extra), "{reports:?}");
    assert!(
        reports
            .iter()
            .zip(&b.oracle.queries)
            .all(|(r, q)| r.id == Some(q.id))
    );
}

const TREE3: &str =
    "(Atlas INNER JOIN Birch ON Atlas.ToB=Birch.BKey) INNER JOIN Cedar ON Birch.ToC=Cedar.CKey";

fn tree_budget_fixture(
    counts: &[u64],
    exposed: u64,
    alias: bool,
) -> (rfm_testkit::Fixture, Bundle) {
    let f = bundle("query-join-tree");
    let mut b = inspect(f.dir()).unwrap().bundle;
    b.oracle
        .queries
        .retain(|q| matches!(q.name.as_str(), "QA02_ChainLeft" | "QA07_Control"));
    let q = &mut b.oracle.queries[0];
    q.sql = format!(
        "SELECT Atlas.AId{} FROM {TREE3}",
        if alias { " AS Pick" } else { "" }
    );
    let result = q.result.as_mut().unwrap();
    result.columns.truncate(1);
    if alias {
        result.columns[0].name = "Pick".into();
    }
    result.count = exposed;
    for (t, count) in b.oracle.tables.iter_mut().zip(counts.iter().copied()) {
        t.rows.as_mut().unwrap().count = count;
    }
    let plans = plan(&b.oracle);
    for (i, t) in b.oracle.tables.iter().take(counts.len()).enumerate() {
        let prefix = super::super::sql::insert_prefix(&plans[&t.id]);
        let mut spool = String::new();
        for key in 1..=counts[i] {
            use std::fmt::Write as _;
            match i {
                0 | 2 | 3 | 4 => writeln!(spool, "{prefix}{key}, {key}, {key}, NULL);"),
                1 => writeln!(spool, "{prefix}{key}, {key}, {key}, {key}, NULL);"),
                _ => unreachable!(),
            }
            .unwrap();
        }
        fs::write(f.dir().join(t.id.to_string()), spool).unwrap();
    }
    (f, b)
}

fn tree_budget_report(f: &Path, b: &Bundle) -> serde_json::Value {
    let (views, reports) = admit_at(b, &plan(&b.oracle), &bundle_budget(f), f);
    assert!(views.contains_key(&b.oracle.queries[1].id), "{reports:?}");
    let q = &reports[0];
    assert_eq!(
        views.contains_key(&b.oracle.queries[0].id),
        q.proof.is_some()
    );
    serde_json::to_value(q).unwrap()
}

#[test]
fn protected_join_and_then_smaller_candidates_admit_before_earlier_large_join() {
    let (f, mut b) = tree_budget_fixture(&[300, 300, 100, 400, 50], 100, false);
    let budget = bundle_budget(f.dir());
    let large = b.oracle.queries[0].clone();
    let mut medium = large.clone();
    medium.sql = "SELECT Atlas.AId FROM Atlas INNER JOIN Birch ON Atlas.ToB=Birch.BKey".into();
    medium.result.as_mut().unwrap().count = 300;
    let mut big = medium.clone();
    big.sql = "SELECT Atlas.AId FROM Atlas INNER JOIN Delta ON Atlas.ToB=Delta.DKey".into();
    append_join(&mut b, big, 12, false, &budget);
    append_join(&mut b, medium.clone(), 10, false, &budget);
    append_join(&mut b, medium, 9, false, &budget);
    let mut small = large;
    small.sql = "SELECT Atlas.AId FROM Atlas INNER JOIN Cedar ON Atlas.ToB=Cedar.CKey".into();
    let mut least = small.clone();
    least.sql = "SELECT Atlas.AId FROM Atlas INNER JOIN Elm ON Atlas.ToB=Elm.EKey".into();
    least.result.as_mut().unwrap().count = 50;
    append_join(&mut b, small, 11, false, &budget);
    append_join(&mut b, least, 13, false, &budget);
    let sizes: Vec<_> = b.oracle.tables[..5]
        .iter()
        .map(|t| fs::metadata(f.dir().join(t.id.to_string())).unwrap().len())
        .collect();
    let (views, reports) =
        query_proof::with_preflight_reads(3 * sizes[0] + sizes[1] + sizes[2] + sizes[4], || {
            admit_at(&b, &plan(&b.oracle), &budget, f.dir())
        });
    assert_eq!(
        reports.iter().map(|r| r.id).collect::<Vec<_>>(),
        b.oracle
            .queries
            .iter()
            .map(|q| Some(q.id))
            .collect::<Vec<_>>(),
        "admission priority does not reorder the report"
    );
    assert_eq!(
        reports[0].reasons.first().map(|r| r.cause),
        Some("joinShared"),
        "the protected and smaller joins take the space before the first large join"
    );
    assert_eq!(reports[2].reasons[0].cause, "joinShared");
    assert_eq!(reports[4].reasons[0].cause, "joinShared");
    for i in [3, 5, 6] {
        assert!(
            views
                .get(&b.oracle.queries[i].id)
                .and_then(|view| view.join.as_ref())
                .is_some_and(|join| join.reservation.is_some()),
            "report[{i}]: protected and smaller queries keep the available reservations"
        );
    }
    let (views, reports) = query_proof::with_preflight_reads(sizes[0] + sizes[2], || {
        admit_at(&b, &plan(&b.oracle), &budget, f.dir())
    });
    assert!(
        views.contains_key(&b.oracle.queries[5].id),
        "protected joins keep the listing order"
    );
    assert_eq!(reports[6].reasons[0].cause, "joinShared");
}

#[test]
fn preflight_reserves_column_slots_from_the_verified_counts() {
    let (f, b) = tree_budget_fixture(&[2, 3, 2], 2, false);
    let plans = plan(&b.oracle);
    let (views, _) = admit_at(&b, &plans, &bundle_budget(f.dir()), f.dir());
    let join = views[&b.oracle.queries[0].id].join.as_ref().unwrap();
    let reservation = join.reservation.as_ref().unwrap();
    assert_eq!(reservation.eval.steps, 112, "grouped preflight steps");
    let columns = &reservation.columns;
    assert_eq!(
        [
            columns[&(b.oracle.tables[0].id, 1)],
            columns[&(b.oracle.tables[1].id, 1)]
        ],
        [128, 192],
        "preflight slot charge uses the verified count for each table"
    );
}

#[test]
fn plain_join_preflight_reserves_matches_and_leaves_a_mismatch_to_the_proof() {
    let (f, mut b) = tree_budget_fixture(&[2, 3], 2, false);
    let q = &mut b.oracle.queries[0];
    q.sql = "SELECT Atlas.AId FROM Atlas INNER JOIN Birch ON Atlas.ToB=Birch.BKey".into();
    let plans = plan(&b.oracle);
    let (views, _) = admit_at(&b, &plans, &bundle_budget(f.dir()), f.dir());
    let join = views[&b.oracle.queries[0].id].join.as_ref().unwrap();
    let reservation = join
        .reservation
        .as_ref()
        .expect("plain join reserved before proof");
    assert_eq!(reservation.eval.steps, 77, "plain preflight steps");
    assert_eq!(
        reservation.columns.values().sum::<u64>(),
        448,
        "reserve both retained left columns and the right key"
    );
    drop(views);
    // Let the independent staged proof decide a late mismatch as before.
    b.oracle.queries[0].result.as_mut().unwrap().count = 1;
    let plans = plan(&b.oracle);
    let (views, _) = admit_at(&b, &plans, &bundle_budget(f.dir()), f.dir());
    let join = views[&b.oracle.queries[0].id].join.as_ref().unwrap();
    assert!(join.reservation.is_none());
}

#[test]
fn tree_names_a_missing_third_table_and_the_wrong_type_on_a_later_edge() {
    let (f, mut b) = tree_budget_fixture(&[1, 1, 1], 1, false);
    let sql = b.oracle.queries[0].sql.clone();
    for (old, bad, expected) in [
        (
            "Cedar",
            "Missing",
            serde_json::json!({"code":"ACC0714","cause":"sourceAbsent","source":"Missing"}),
        ),
        (
            "Cedar.CKey",
            "Cedar.Mark",
            serde_json::json!({"code":"ACC0716","cause":"joinKeyType","source":"Cedar","field":"Mark"}),
        ),
    ] {
        b.oracle.queries[0].sql = sql.replace(old, bad);
        let report = tree_budget_report(f.dir(), &b);
        assert_eq!(report["reasons"], serde_json::json!([expected]));
        assert!(report.get("proof").is_none());
    }
}

#[test]
fn extended_trees_apply_the_input_row_cap_with_or_without_an_alias() {
    for alias in [false, true] {
        let (f, mut b) = tree_budget_fixture(&[499_998, 1, 1], 1, alias);
        for (first, carries) in [(499_998, true), (499_999, false)] {
            b.oracle.tables[0].rows.as_mut().unwrap().count = first;
            let report = tree_budget_report(f.dir(), &b);
            if carries {
                assert_eq!(
                    report["proof"], "offlineJoinEvaluation",
                    "500,000 input rows fit"
                );
            } else {
                assert_eq!(
                    report["reasons"][0]["cause"], "joinRows",
                    "500,001 input rows refuse"
                );
            }
        }
    }
}

#[test]
fn actual_and_recorded_match_caps_refuse_alone() {
    let (f, mut b) = tree_budget_fixture(&[501, 501], 250_000, false);
    b.oracle.queries[0].sql =
        "SELECT Atlas.AId FROM Atlas INNER JOIN Birch ON Atlas.ToB=Birch.BKey".into();
    let plans = plan(&b.oracle);
    let stage = |t: usize, last| {
        let id = b.oracle.tables[t].id;
        let prefix = super::super::sql::insert_prefix(&plans[&id]);
        let mut spool = String::new();
        for n in 1..=501 {
            use std::fmt::Write as _;
            let key = if n == 501 { last } else { 1 };
            if t == 0 {
                writeln!(spool, "{prefix}{n}, {key}, {n}, NULL);").unwrap();
            } else {
                writeln!(spool, "{prefix}{n}, {key}, {n}, {n}, NULL);").unwrap();
            }
        }
        fs::write(f.dir().join(id.to_string()), spool).unwrap();
    };
    stage(0, 2);
    stage(1, 3);
    let report = tree_budget_report(f.dir(), &b);
    assert_eq!(
        report["proof"], "offlineJoinEvaluation",
        "250,000 actual and recorded matches fit"
    );
    stage(1, 2);
    assert_eq!(
        tree_budget_report(f.dir(), &b)["reasons"][0]["cause"],
        "joinMatches",
        "actual match overflow must not become a count mismatch"
    );
    stage(1, 3);
    b.oracle.queries[0].result.as_mut().unwrap().count = 250_001;
    assert_eq!(
        tree_budget_report(f.dir(), &b)["reasons"][0]["cause"],
        "joinMatches",
        "recorded match overflow is refused before staged reads"
    );
    b.oracle.tables[0].rows.as_mut().unwrap().count = 499_500;
    assert_eq!(
        tree_budget_report(f.dir(), &b)["reasons"][0]["cause"],
        "joinRows",
        "the verified input-row cap outranks the recorded match cap"
    );
}

#[test]
fn extended_trees_do_not_refuse_possible_pairs_on_a_later_edge() {
    for alias in [false, true] {
        for last in [64, 65] {
            let (f, b) = tree_budget_fixture(&[64, 64, last], 64, alias);
            let report = tree_budget_report(f.dir(), &b);
            assert_eq!(report["proof"], "offlineJoinEvaluation");
        }
    }
}

#[test]
fn extended_preflight_does_not_retain_unused_text() {
    let (f, b) = tree_budget_fixture(&[2, 1, 1], 1, false);
    let plans = plan(&b.oracle);
    let (views, _) = admit_at(&b, &plans, &bundle_budget(f.dir()), f.dir());
    let join = views[&b.oracle.queries[0].id].join.as_ref().unwrap();
    let sources: Vec<_> = join.tables.iter().map(|id| &plans[id]).collect();
    let atlas = f.dir().join(join.tables[0].to_string());
    let original = fs::read_to_string(&atlas).unwrap();
    let retained = || {
        let result = query_proof::preflight(join, &sources, f.dir(), 1, &mut Default::default());
        let Ok(Some(reservation)) = result else {
            panic!("the narrow preflight case must match");
        };
        reservation.columns.values().sum::<u64>()
    };
    let baseline = retained();
    fs::write(&atlas, original.replacen("NULL);", "N'xxxxxxxxxxxx');", 1)).unwrap();
    assert_eq!(retained(), baseline, "unused text is decoded, not retained");

    let wide = format!("N'{}');", "x".repeat(500_000));
    for count in [2, 3] {
        let (f, b) = tree_budget_fixture(&[count, 1, 1], 1, false);
        let atlas = f.dir().join(b.oracle.tables[0].id.to_string());
        let spool = fs::read_to_string(&atlas).unwrap();
        fs::write(&atlas, spool.replace("NULL);", &wide)).unwrap();
        let report = tree_budget_report(f.dir(), &b);
        assert_eq!(report["proof"], "offlineJoinEvaluation");
    }
}

#[test]
fn unreadable_third_stage_is_a_proof_refusal_not_a_limit() {
    let (f, b) = tree_budget_fixture(&[2, 1, 1], 1, true);
    let file = f.dir().join(b.oracle.tables[2].id.to_string());
    let valid = fs::read(&file).unwrap();
    assert_eq!(
        tree_budget_report(f.dir(), &b)["proof"],
        "offlineJoinEvaluation"
    );
    let bad_mark = std::str::from_utf8(&valid)
        .unwrap()
        .replace("NULL);", "1);");
    for (case, bytes) in [
        ("empty", &[][..]),
        ("not an INSERT", b"not an INSERT"),
        ("invalid UTF-8", b"\xff"),
        ("truncated", &valid[..valid.len() - 2]),
        ("extra row", valid.repeat(2).as_slice()),
        ("unused Cedar.Mark", bad_mark.as_bytes()),
    ] {
        fs::write(&file, bytes).unwrap();
        let report = tree_budget_report(f.dir(), &b);
        assert_eq!(
            report["reasons"],
            serde_json::json!([
                {"code":"ACC0718","cause":"queryProofUnreadable"}
            ]),
            "{case}"
        );
    }
    fs::remove_file(file).unwrap();
    assert_eq!(
        tree_budget_report(f.dir(), &b)["reasons"][0]["cause"],
        "queryProofUnreadable"
    );
}

#[test]
fn plain_join_uses_staged_rows_for_mismatch_and_unreadable_input() {
    let (f, mut b) = full_join_spools();
    for (count, mismatch) in [(4096, false), (4097, true)] {
        b.oracle.queries[1].result.as_mut().unwrap().count = count;
        let (views, _) = joined(f.dir(), &b);
        assert_eq!(
            views[&b.oracle.queries[1].id]
                .join
                .as_ref()
                .unwrap()
                .reservation
                .is_none(),
            mismatch
        );
    }
    fs::write(f.dir().join("t0002"), b"not an INSERT").unwrap();
    refused_join(f.dir(), &b, "queryProofUnreadable");
}

#[test]
fn joined_query_charges_binding_work_including_saved_sort() {
    let (_, b) = join_fixture();
    let plans = plan(&b.oracle);
    let q = &b.oracle.queries[1];
    let parse_budget = ReadBudget::new(1_000_000, 1_000_000);
    let run = |budget: &ReadBudget, saved| {
        let ast = projection::parse(&parse_budget, &q.sql).unwrap();
        bind_join(
            ast,
            &[
                &plans[&b.oracle.tables[1].id],
                &plans[&b.oracle.tables[0].id],
            ],
            q.result.as_ref().unwrap(),
            saved,
            budget,
            &mut report(&q.name, Some(q.id)),
        )
    };
    assert_eq!(
        run(&ReadBudget::new(1_000_000, 6), None)
            .err()
            .unwrap()
            .cause,
        "bindingLimit"
    );
    let enough = ReadBudget::new(1_000_000, 1_000_000);
    assert!(run(&enough, None).is_ok());
    assert_eq!(
        run(
            &ReadBudget::new(1_000_000, enough.used().steps),
            Some("Crate.Label")
        )
        .err()
        .unwrap()
        .cause,
        "bindingLimit"
    );
}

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
fn parenthesized_nonjoin_sources_keep_the_expression_refusal() {
    let fixture = bundle("synthetic4");
    let mut data = inspect(fixture.dir()).unwrap().bundle;
    for tail in ["(SELECT CrateId FROM Crate) AS A", "(D.Crate)"] {
        data.oracle.queries[1].sql = format!("SELECT CrateId FROM {tail}");
        let (_, reports) = joined(fixture.dir(), &data);
        assert_eq!(
            serde_json::to_string(&reports[1].reasons).unwrap(),
            r#"[{"code":"ACC0716","cause":"expression"}]"#
        );
    }
}

#[test]
fn a_join_inside_a_select_list_subquery_does_not_open_a_one_table_alias() {
    let (f, mut b) = join_fixture();
    b.oracle.queries[1].sql =
        "SELECT T.X AS Y, (SELECT Max(U.Z) FROM U INNER JOIN V ON U.K=V.K) AS M FROM T".into();
    let (views, reports) = joined(f.dir(), &b);
    assert!(!views.contains_key(&b.oracle.queries[1].id));
    assert_eq!(
        serde_json::to_string(&reports[1].reasons).unwrap(),
        r#"[{"code":"ACC0715","cause":"alias"}]"#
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
fn refuses_named_projection_schema_drift() {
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
}

fn star_result_columns(table: &super::super::super::Table) -> Vec<Column> {
    table
        .fields
        .iter()
        .filter(|f| f.in_row)
        .map(|f| Column {
            name: f.name.clone(),
            value_type: f.value_type.unwrap(),
            type_code: f.type_code,
            scale: None,
        })
        .collect()
}

fn star_issue(
    table: &TablePlan<'_>,
    projection: &str,
    columns: &[Column],
) -> (DiagnosticCode, &'static str, Option<String>) {
    let budget = ReadBudget::new(65536, 65536);
    let sql = format!("SELECT {projection} FROM [{}]", table.table.name);
    let issue = bind(
        projection::parse(&budget, &sql).unwrap(),
        table,
        columns,
        None,
        &budget,
        &mut report("invented", None),
    )
    .unwrap_err();
    (issue.code, issue.cause, issue.field)
}

#[test]
fn star_refusals() {
    let fixture = bundle("query-star");
    let mut oracle = inspect(fixture.dir()).unwrap().bundle.oracle;
    let id = oracle.tables[1].id;
    let plans = plan(&oracle);
    let table = &plans[&id];
    let columns = &oracle.queries[0].result.as_ref().unwrap().columns;
    for (projection, code, cause) in [
        ("*, [Zulu]", codes::SQL_QUERY_PROJECTION, "starMixed"),
        ("[Zulu], *", codes::SQL_QUERY_PROJECTION, "starMixed"),
        ("*, StarRows.*", codes::SQL_QUERY_PROJECTION, "starMixed"),
        ("[Missing].*", codes::SQL_QUERY_SCHEMA, "starQualifier"),
    ] {
        assert_eq!(star_issue(table, projection, columns), (code, cause, None));
    }
    let mut wrong_order = columns.clone();
    wrong_order.swap(0, 1);
    assert_eq!(
        star_issue(table, "*", &wrong_order),
        (codes::SQL_QUERY_SCHEMA, "starSchema", Some("Zulu".into()))
    );
    assert_eq!(
        star_issue(table, "*", &columns[..2]),
        (codes::SQL_QUERY_SCHEMA, "starSchema", None)
    );
    oracle.tables[1].fields[0].value_type = Some(ValueType::YesNo);
    oracle.tables[1].fields[0].type_code = 1;
    let plans = plan(&oracle);
    let table = &plans[&id];
    assert!(table.reasons.is_empty());
    assert_eq!(
        star_issue(table, "*", &star_result_columns(table.table)),
        (codes::SQL_QUERY_PROJECTION, "type", Some("Zulu".into()))
    );
    oracle.tables[1].fields[0].name.push(' ');
    let plans = plan(&oracle);
    let table = &plans[&id];
    assert_eq!(
        star_issue(table, "*", &star_result_columns(table.table)),
        (codes::SQL_QUERY_PROJECTION, "type", None)
    );
    oracle.tables[1].fields[0].value_type = Some(ValueType::LongInteger);
    oracle.tables[1].fields[0].type_code = 4;
    let plans = plan(&oracle);
    let table = &plans[&id];
    assert!(table.reasons.is_empty());
    assert_eq!(
        star_issue(table, "*", &star_result_columns(table.table)),
        (codes::SQL_QUERY_SCHEMA, "starSchema", None)
    );
}

#[test]
fn star_cannot_omit_an_attachment_or_include_a_calculation() {
    for (fixture, cause, field) in [
        ("attachments", "starColumnNotCarried", "Files"),
        ("calculated-text", "starCalculatedField", "SameText"),
    ] {
        let fixture = bundle(fixture);
        let data = inspect(fixture.dir()).unwrap().bundle;
        let plans = plan(&data.oracle);
        let table = plans.values().find(|p| p.reasons.is_empty()).unwrap();
        assert_eq!(
            star_issue(table, "*", &star_result_columns(table.table)),
            (codes::SQL_QUERY_PROJECTION, cause, Some(field.into()))
        );
    }
}

#[test]
fn star_charges_for_expansion_and_schema_binding() {
    let fixture = bundle("query-star");
    let data = inspect(fixture.dir()).unwrap().bundle;
    let plans = plan(&data.oracle);
    let table = &plans[&data.oracle.tables[1].id];
    let columns = &data.oracle.queries[0].result.as_ref().unwrap().columns;
    let attempt = |steps| {
        let ast =
            projection::parse(&bundle_budget(fixture.dir()), "SELECT * FROM StarRows").unwrap();
        bind(
            ast,
            table,
            columns,
            None,
            &ReadBudget::new(4096, steps),
            &mut report("invented", None),
        )
        .map_err(|issue| (issue.code, issue.cause))
    };
    assert_eq!(attempt(15), Ok(vec![0, 1, 2]));
    assert_eq!(attempt(14), Err((codes::SQL_QUERY_SYNTAX, "bindingLimit")));
}

#[test]
fn withholding_a_calculated_read_clears_its_mark() {
    let mut report = report("invented", None);
    report.reads_calculated_field = Some(true);
    report.withhold(Issue::new(codes::SQL_QUERY_PROOF, "queryProof"));
    assert!(report.reads_calculated_field.is_none());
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
