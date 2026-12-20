//! The measures a filter control on Measure Names lists (`SemanticModel::measure_names_domain`):
//! each of the four sets and each refusal on synthetic workbooks, then, when the captures are
//! present, the derivation against the database domains Tableau reported.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers may panic"
)]

use std::io::Cursor;
use std::path::{Path, PathBuf};

use rfm_ir::semantic::{
    AggregateFunction, DomainRefusal, DomainSource, DrawingOrder, FieldKind, InstanceDerivation,
    MeasureDomain, MeasureNamesDomain, SemanticModel, TailOrder, UnlistedDomain, ViewRole,
};
use rfm_ir::workbook::{FieldRef, Workbook};
use rfm_resolve::resolve;
use rfm_tableau::{Limits, extract, open, read};

const DS: &str = "federated.x";

/// The data source's one logical table, whose row count is the object count.
const OBJECT_GRAPH: &str = "<object-graph><objects><object caption='Sales' id='Sales_0A1B2C3D'>\
<properties context=''><relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' /></properties>\
</object></objects></object-graph>";

/// The declaration of the logical table's object-id column.
const OBJECT_COLUMN: &str = "<column caption='Sales' datatype='table' name='[__tableau_internal_object_id__].[Sales_0A1B2C3D]' role='measure' type='quantitative' />";

/// A column record of the extract's metadata.
fn record(name: &str, local_type: &str, aggregation: Option<&str>) -> String {
    let aggregation = aggregation
        .map(|value| format!("<aggregation>{value}</aggregation>"))
        .unwrap_or_default();
    format!(
        "<metadata-record class='column'><remote-name>{name}</remote-name>\
         <local-name>[{name}]</local-name><parent-name>[Extract]</parent-name>\
         <local-type>{local_type}</local-type>{aggregation}</metadata-record>"
    )
}

/// A synthetic workbook: one data source with `columns` and `records`, and a worksheet whose
/// filter on Measure Names keeps `members`. Every name and value is invented.
fn book(columns: &str, records: &str, members: &[&str]) -> String {
    let members: String = members
        .iter()
        .map(|member| {
            format!(
                "<groupfilter function='member' level='[:Measure Names]' \
                 member='&quot;[{DS}].[{member}]&quot;' />"
            )
        })
        .collect();
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\
<workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1' xmlns:user='http://www.tableausoftware.com/xml/user'>\
<datasources><datasource caption='Shop' inline='true' name='{DS}' version='18.1'>\
<connection class='federated'><relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' /></connection>\
{columns}\
<extract count='-1' enabled='true' units='records'><connection class='hyper' dbname='Data/Extracts/x.hyper' schema='Extract' tablename='Extract'>\
<relation name='Extract' table='[Extract].[Extract]' type='table' /><metadata-records>{records}</metadata-records></connection></extract>\
{OBJECT_GRAPH}\
</datasource></datasources>\
<worksheets><worksheet name='W'><table><view>\
<datasources><datasource caption='Shop' name='{DS}' /></datasources>\
<filter class='categorical' column='[{DS}].[:Measure Names]'><groupfilter function='union' user:op='manual'>{members}</groupfilter></filter>\
<aggregation value='true' /></view><style /><panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>\
<rows>[{DS}].[:Measure Names]</rows><cols>[{DS}].[Multiple Values]</cols></table></worksheet></worksheets>\
</workbook>"
    )
}

/// The base data source: a declared and an undeclared column, a column declared real over an
/// integer record, a hidden column, a dimension, the object count, a row-level calculation and
/// a Measure Names alias.
fn base_columns() -> String {
    format!(
        "<column datatype='string' name='[Region]' role='dimension' type='nominal' />\
<column datatype='real' name='[Amount]' role='measure' type='quantitative' />\
<column datatype='real' name='[Price]' role='measure' type='quantitative' />\
<column datatype='real' hidden='true' name='[Secret]' role='measure' type='quantitative' />\
{OBJECT_COLUMN}\
<column caption='Margin' datatype='real' name='[Calculation_1]' role='measure' type='quantitative'><calculation class='tableau' formula='[Amount] - [Price]' /></column>\
<column datatype='string' name='[:Measure Names]' role='dimension' type='nominal'><aliases><alias key='&quot;[{DS}].[sum:Units:qk]&quot;' value='Pieces' /></aliases></column>"
    )
}

fn base_records() -> String {
    [
        record("Region", "string", Some("Count")),
        record("Amount", "real", Some("Sum")),
        record("Units", "integer", Some("Sum")),
        record("Price", "integer", Some("Sum")),
        record("Secret", "real", Some("Sum")),
    ]
    .concat()
}

/// The domain of the worksheet's only filter on Measure Names.
fn domain_of(xml: &str) -> Result<MeasureNamesDomain, UnlistedDomain> {
    let (workbook, model) = resolve_book(xml);
    let ws = model.worksheets.iter().find(|ws| ws.name == "W").unwrap();
    let filter = measure_names_filters(&model, ws).next().unwrap();
    model.measure_names_domain(ws, &filter, &workbook)
}

fn resolve_book(xml: &str) -> (Workbook, SemanticModel) {
    let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = resolve(&workbook).model;
    (workbook, model)
}

fn measure_names_filters<'a>(
    model: &'a rfm_ir::semantic::SemanticModel,
    ws: &'a rfm_ir::semantic::WorksheetSemantics,
) -> impl Iterator<Item = rfm_ir::NodeId> + 'a {
    ws.filters.iter().filter_map(move |id| {
        let info = model.filter(id)?;
        let field = model.field(info.field.field.as_ref()?)?;
        (field.kind == FieldKind::MeasureNames).then(|| id.clone())
    })
}

fn refusal(columns: &str, records: &str, members: &[&str]) -> (DomainRefusal, String) {
    let error = domain_of(&book(columns, records, members)).unwrap_err();
    (error.refusal, error.subject)
}

#[test]
fn listed_domain_adds_only_implied_instances() {
    let (_, model) = resolve_book(&book(&base_columns(), &base_records(), &["sum:Amount:qk"]));
    let ws = &model.worksheets[0];
    let filter = measure_names_filters(&model, ws).next().unwrap();
    let entry = model.measure_domain(&filter).unwrap();
    let MeasureDomain::Listed(domain) = &entry.domain else {
        panic!("{:?}", entry.domain);
    };
    assert_eq!(entry.worksheet, ws.id);
    assert_eq!(ws.measures.len(), 1);
    for member in &domain.members {
        let name = FieldRef::parse(&member.id).unwrap().name;
        let instance = model.instances.iter().find(|i| i.name == name).unwrap();
        assert_eq!(instance.worksheet.as_ref(), Some(&ws.id));
        assert_eq!(instance.role, ViewRole::Measure);
        assert_eq!(instance.field, member.field);
        assert_eq!(
            instance.derivation,
            InstanceDerivation::Aggregate {
                function: member.aggregation,
            }
        );
        if name != "[sum:Amount:qk]" {
            assert!(!instance.declared);
            assert!(!ws.measures.contains(&instance.id));
            assert!(
                ws.usages
                    .iter()
                    .all(|usage| usage.field.instance.as_ref() != Some(&instance.id))
            );
        }
    }
}

#[test]
fn domain_refusals_are_recorded_without_order_or_implied_instances() {
    let columns = format!(
        "{}<column datatype='real' name='[Code]' role='measure' type='quantitative' />",
        base_columns()
    );
    let records = format!(
        "{}{}",
        base_records(),
        record("Code", "string", Some("Count"))
    );
    let (_, model) = resolve_book(&book(&columns, &records, &["sum:Amount:qk"]));
    let entry = &model.measure_domains[0];
    assert!(matches!(
        entry.domain,
        MeasureDomain::Unlisted(UnlistedDomain {
            refusal: DomainRefusal::TextSource,
            ..
        })
    ));
    assert!(entry.order.is_none());
    assert!(model.instances.iter().all(|i| i.name != "[sum:Price:qk]"));
    let json = serde_json::to_value(entry).unwrap();
    assert_eq!(json["domain"]["unlisted"]["refusal"], "textSource");
    assert!(json.get("order").is_none());
}

#[test]
fn a_saved_member_resolving_to_a_datasource_instance_refuses() {
    let xml = book(&base_columns(), &base_records(), &["sum:Amount:qk"]).replacen(
        "</connection>",
        "</connection><column-instance column='[Amount]' derivation='Sum' \
         name='[sum:Amount:qk]' type='quantitative' />",
        1,
    );
    let (_, model) = resolve_book(&xml);
    let entry = &model.measure_domains[0];
    assert_eq!(
        entry.domain,
        MeasureDomain::Unlisted(UnlistedDomain {
            refusal: DomainRefusal::InstanceMismatch,
            subject: format!("[{DS}].[sum:Amount:qk]"),
        })
    );
    assert!(entry.order.is_none());
}

fn drawing_book(
    saved: &[&str],
    manual: &[&str],
    record_order: &[&str],
    count: bool,
) -> (Workbook, SemanticModel) {
    let mut columns = ["Alpha", "Beta", "Gamma", "Low adjusted", "Low"]
        .iter()
        .map(|name| {
            format!("<column datatype='real' name='[{name}]' role='measure' type='quantitative' />")
        })
        .collect::<String>();
    let object = if count {
        OBJECT_COLUMN.to_owned()
    } else {
        OBJECT_COLUMN.replace("datatype='table'", "datatype='table' hidden='true'")
    };
    columns.push_str(&object);
    let records: String = record_order
        .iter()
        .map(|name| record(name, "real", Some("Sum")))
        .collect();
    let saved: Vec<String> = saved.iter().map(|name| format!("sum:{name}:qk")).collect();
    let saved: Vec<&str> = saved.iter().map(String::as_str).collect();
    let mut xml = book(&columns, &records, &saved).replacen(
        "</connection>",
        &format!("<metadata-records>{records}</metadata-records></connection>"),
        1,
    );
    if !manual.is_empty() {
        let buckets: String = manual
            .iter()
            .map(|name| format!("<bucket>\"[{DS}].[sum:{name}:qk]\"</bucket>"))
            .collect();
        let sort = format!(
            "<manual-sort column='[{DS}].[:Measure Names]'><dictionary>{buckets}</dictionary>\
             </manual-sort>"
        );
        xml = xml.replacen(
            "<aggregation value=",
            &format!("{sort}<aggregation value="),
            1,
        );
    }
    resolve_book(&xml)
}

const DECLARATIONS: &[&str] = &["Alpha", "Beta", "Gamma", "Low adjusted", "Low"];

fn drawing_order(model: &SemanticModel) -> &DrawingOrder {
    model.measure_domains[0].order.as_ref().unwrap()
}

fn member_ids(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("[{DS}].[sum:{name}:qk]"))
        .collect()
}

#[test]
fn drawing_order_preserves_the_saved_visual_order_not_the_data_plan_order() {
    let saved = ["Alpha", "Beta", "Gamma"];
    let (workbook, model) = drawing_book(&saved, &["Beta", "Gamma", "Alpha"], DECLARATIONS, false);
    let order = drawing_order(&model);
    assert_eq!(
        order.members,
        member_ids(&["Beta", "Gamma", "Alpha", "Low adjusted", "Low"])
    );
    assert!(order.sorted && order.saved_agrees);
    assert_eq!(order.tail, TailOrder::Agrees);
    let ws = &model.worksheets[0];
    let drawn = model
        .measure_members(ws, &workbook.worksheets[0].sorts)
        .unwrap()
        .members;
    let data = model.measure_members(ws, &[]).unwrap().members;
    assert_ne!(drawn, data);
    let drawn: Vec<String> = drawn
        .iter()
        .map(|id| {
            let instance = model.instance(id).unwrap();
            FieldRef::new(Some(&instance.datasource), &instance.name).to_xml()
        })
        .collect();
    assert_eq!(drawn, order.members[..3]);

    let (_, model) = drawing_book(&saved, &[], DECLARATIONS, false);
    let order = drawing_order(&model);
    assert_eq!(
        order.members,
        member_ids(&["Alpha", "Beta", "Gamma", "Low", "Low adjusted"])
    );
    assert!(!order.sorted && order.saved_agrees);
    assert_eq!(order.tail, TailOrder::Unchecked);

    let (_, model) = drawing_book(&["Beta", "Alpha", "Gamma"], &[], DECLARATIONS, false);
    assert!(!drawing_order(&model).saved_agrees);
}

#[test]
fn drawing_order_records_when_a_manual_sort_does_not_decide_the_tail() {
    let saved = ["Alpha", "Beta", "Gamma"];
    let reverse = ["Alpha", "Beta", "Gamma", "Low", "Low adjusted"];
    let (_, model) = drawing_book(&saved, &saved, &reverse, false);
    assert_eq!(drawing_order(&model).tail, TailOrder::Differs);

    let (_, model) = drawing_book(
        &saved,
        &["Alpha", "Beta", "Gamma", "Low adjusted"],
        DECLARATIONS,
        true,
    );
    assert_eq!(drawing_order(&model).tail, TailOrder::HasCount);

    let (_, model) = drawing_book(&saved, DECLARATIONS, DECLARATIONS, true);
    let order = drawing_order(&model);
    assert_eq!(order.tail, TailOrder::Unchecked);
    assert_eq!(
        order.members.last().map(String::as_str),
        Some("[federated.x].[__tableau_internal_object_id__].[cnt:Sales_0A1B2C3D:qk]")
    );
}

#[test]
fn lists_the_four_sets_in_the_order_of_their_labels() {
    let xml = book(
        &base_columns(),
        &base_records(),
        &["sum:Amount:qk", "avg:Amount:qk", "attr:Region:qk"],
    );
    let domain = domain_of(&xml).unwrap();
    assert_eq!(domain.datasource, DS);
    let listed: Vec<_> = domain
        .members
        .iter()
        .map(|m| (m.label.as_str(), m.id.as_str(), m.aggregation, m.source))
        .collect();
    use AggregateFunction::{Attribute, Avg, Count, Sum};
    use DomainSource::{Calculation, Column, FilterMember, ObjectCount};
    assert_eq!(
        listed,
        [
            ("Amount", "[federated.x].[sum:Amount:qk]", Sum, Column),
            (
                "Avg. Amount",
                "[federated.x].[avg:Amount:qk]",
                Avg,
                FilterMember
            ),
            (
                "Count of Sales",
                "[federated.x].[__tableau_internal_object_id__].[cnt:Sales_0A1B2C3D:qk]",
                Count,
                ObjectCount
            ),
            (
                "Margin",
                "[federated.x].[sum:Calculation_1:qk]",
                Sum,
                Calculation
            ),
            ("Pieces", "[federated.x].[sum:Units:qk]", Sum, Column),
            ("Price", "[federated.x].[sum:Price:qk]", Sum, Column),
            (
                "Region",
                "[federated.x].[attr:Region:qk]",
                Attribute,
                FilterMember
            ),
        ]
    );
}

#[test]
fn a_hidden_object_count_is_not_listed() {
    let columns = base_columns().replace(
        "caption='Sales' datatype='table'",
        "caption='Sales' datatype='table' hidden='true'",
    );
    let domain = domain_of(&book(&columns, &base_records(), &["sum:Amount:qk"])).unwrap();
    assert!(
        domain
            .members
            .iter()
            .all(|m| m.source != DomainSource::ObjectCount)
    );
    assert_eq!(domain.members.len(), 4);
}

#[test]
fn a_data_source_with_no_logical_tables_lists_the_count_of_migrated_data() {
    let columns = base_columns().replace(OBJECT_COLUMN, "");
    let xml = book(&columns, &base_records(), &["sum:Amount:qk"]).replace(OBJECT_GRAPH, "");
    let domain = domain_of(&xml).unwrap();
    let count = domain
        .members
        .iter()
        .find(|m| m.source == DomainSource::ImpliedCount)
        .unwrap();
    assert_eq!(
        count.id,
        "[federated.x].[__tableau_internal_object_id__].[cnt:Migrated Data:qk]"
    );
    assert_eq!(count.label, "Count of Migrated Data");
    assert_eq!(count.aggregation, AggregateFunction::Count);
    assert_eq!(count.field, None);
    let labels: Vec<_> = domain.members.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Amount",
            "Count of Migrated Data",
            "Margin",
            "Pieces",
            "Price"
        ]
    );
}

#[test]
fn orders_labels_by_code_point() {
    let base = base_columns();
    let cases = [
        (
            "two labels equal but for case",
            base.replace("caption='Margin'", "caption='amount'"),
            ["Amount", "Count of Sales", "Pieces", "Price", "amount"],
        ),
        (
            "runs of digits",
            base.replace("caption='Margin'", "caption='M10'").replace(
                "datatype='real' name='[Amount]'",
                "caption='M2' datatype='real' name='[Amount]'",
            ),
            ["Count of Sales", "M10", "M2", "Pieces", "Price"],
        ),
        (
            "an accented capital",
            base.replace("caption='Margin'", "caption='\u{c9}cart'"),
            ["Amount", "Count of Sales", "Pieces", "Price", "\u{c9}cart"],
        ),
    ];
    for (what, columns, expected) in cases {
        let domain = domain_of(&book(&columns, &base_records(), &["sum:Amount:qk"])).unwrap();
        let labels: Vec<_> = domain.members.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, expected, "{what}");
    }
}

#[test]
fn refuses_each_unestablished_branch_by_name() {
    let base = base_columns();
    let records = base_records();
    let cases: [(&str, String, String, &[&str], DomainRefusal); 15] = [
        (
            "declared numeric over a text record",
            format!(
                "{base}<column datatype='real' name='[Code]' role='measure' type='quantitative' />"
            ),
            format!("{records}{}", record("Code", "string", Some("Count"))),
            &[],
            DomainRefusal::TextSource,
        ),
        (
            "a record that does not sum",
            base.clone(),
            format!("{records}{}", record("Rate", "real", Some("Avg"))),
            &[],
            DomainRefusal::RecordAggregation,
        ),
        (
            "a declared default aggregation",
            format!(
                "{base}<column aggregation='Avg' datatype='real' name='[Rate]' role='measure' type='quantitative' />"
            ),
            format!("{records}{}", record("Rate", "real", Some("Sum"))),
            &[],
            DomainRefusal::DeclaredAggregation,
        ),
        (
            "a measure column with no record",
            format!(
                "{base}<column datatype='real' name='[Ghost]' role='measure' type='quantitative' />"
            ),
            records.clone(),
            &[],
            DomainRefusal::NoRecord,
        ),
        (
            "a calculation with a level-of-detail expression",
            format!(
                "{base}<column datatype='real' name='[Calculation_2]' role='measure' type='quantitative'><calculation class='tableau' formula='{{FIXED [Region] : SUM([Amount])}}' /></column>"
            ),
            records.clone(),
            &[],
            DomainRefusal::LodCalc,
        ),
        (
            "an aggregate calculation",
            format!(
                "{base}<column datatype='real' name='[Calculation_2]' role='measure' type='quantitative'><calculation class='tableau' formula='SUM([Amount])' /></column>"
            ),
            records.clone(),
            &[],
            DomainRefusal::AggregateCalc,
        ),
        (
            "a calculation that is not numeric",
            format!(
                "{base}<column datatype='string' name='[Calculation_2]' role='measure' type='nominal'><calculation class='tableau' formula='STR([Amount])' /></column>"
            ),
            records.clone(),
            &[],
            DomainRefusal::CalcType,
        ),
        (
            "a calculation with a declared aggregation",
            format!(
                "{base}<column aggregation='Avg' datatype='real' name='[Calculation_2]' role='measure' type='quantitative'><calculation class='tableau' formula='[Amount] * 2' /></column>"
            ),
            records.clone(),
            &[],
            DomainRefusal::CalcAggregation,
        ),
        (
            "two logical tables",
            format!(
                "{base}<column caption='Stock' datatype='table' name='[__tableau_internal_object_id__].[Stock_9F8E7D6C]' role='measure' type='quantitative' />"
            ),
            records.clone(),
            &[],
            DomainRefusal::Objects,
        ),
        (
            "a logical table with no object-id column",
            base.replace(OBJECT_COLUMN, ""),
            records.clone(),
            &[],
            DomainRefusal::ObjectModel,
        ),
        (
            "a saved member of another aggregation",
            base.clone(),
            records.clone(),
            &["min:Amount:qk"],
            DomainRefusal::SavedMember,
        ),
        (
            "a saved member whose field is hidden",
            base.clone(),
            records.clone(),
            &["avg:Secret:qk"],
            DomainRefusal::HiddenMember,
        ),
        (
            "two members with one label",
            base.replace("caption='Margin'", "caption='Amount'"),
            records.clone(),
            &[],
            DomainRefusal::LabelTie,
        ),
        (
            "a label outside the Basic Multilingual Plane",
            base.replace("caption='Margin'", "caption='Marg\u{1d400}'"),
            records.clone(),
            &[],
            DomainRefusal::LabelCollation,
        ),
        (
            "a numeric column declared with no role",
            format!("{base}<column datatype='real' name='[Loose]' type='quantitative' />"),
            format!("{records}{}", record("Loose", "real", Some("Sum"))),
            &[],
            DomainRefusal::NoRole,
        ),
    ];
    for (what, columns, records, members, expected) in cases {
        let (got, subject) = refusal(&columns, &records, members);
        assert_eq!(got, expected, "{what}: refused {subject} as {}", got.key());
    }
}

#[test]
fn refuses_a_member_of_another_data_source() {
    let xml = book(&base_columns(), &base_records(), &["sum:Amount:qk"]).replace(
        "member='&quot;[federated.x].[sum:Amount:qk]&quot;'",
        "member='&quot;[federated.y].[sum:Amount:qk]&quot;'",
    );
    let error = domain_of(&xml).unwrap_err();
    assert_eq!(error.refusal, DomainRefusal::Datasources);
    assert_eq!(error.refusal.key(), "datasources");
}

// The derivation against the captured database domains. `RFM_MN_DOMAIN_EXPECTED` names a JSON
// array of `{app, worksheet, datasource, database: [{id, label}], refused?}`, the lists Tableau
// reported; `refused` is the key the derivation refuses the list under, for a list captured for
// its order whose branch the derivation does not admit yet. `RFM_MN_DOMAIN_WORKBOOKS` names the
// directory of `<app>.twbx`. Both stay outside the repository; without them the test says so
// and passes.

/// The refusals the captures allow without naming them: a column declared numeric over a text
/// record, and two members with one label, which Tableau does not order the same from one list
/// to another.
const CAPTURED_REFUSALS: [DomainRefusal; 2] = [DomainRefusal::TextSource, DomainRefusal::LabelTie];

const STACK_BYTES: usize = 16 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Expected {
    app: String,
    worksheet: String,
    datasource: String,
    database: Vec<ExpectedMember>,
    #[serde(default)]
    refused: Option<String>,
}

#[derive(serde::Deserialize, PartialEq, Eq, Debug)]
struct ExpectedMember {
    id: String,
    label: String,
}

#[test]
fn matches_the_captured_database_domains() {
    let (Some(expected), Some(dir)) = (
        std::env::var_os("RFM_MN_DOMAIN_EXPECTED"),
        std::env::var_os("RFM_MN_DOMAIN_WORKBOOKS"),
    ) else {
        eprintln!(
            "skipped: set RFM_MN_DOMAIN_EXPECTED and RFM_MN_DOMAIN_WORKBOOKS to check the captures"
        );
        return;
    };
    let expected: Vec<Expected> =
        serde_json::from_str(&std::fs::read_to_string(expected).unwrap()).unwrap();
    let dir = PathBuf::from(dir);
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(move || check_captures(&expected, &dir))
        .unwrap()
        .join()
        .unwrap();
}

fn load(path: &Path) -> Workbook {
    let raw = open(path).unwrap();
    extract(&raw).unwrap().workbook
}

fn check_captures(expected: &[Expected], dir: &Path) {
    let mut failures = Vec::new();
    let (mut admitted, mut refused) = (0, 0);
    let mut apps: Vec<&str> = expected.iter().map(|e| e.app.as_str()).collect();
    apps.dedup();
    for app in apps {
        let workbook = load(&dir.join(format!("{app}.twbx")));
        let model = resolve(&workbook).model;
        for list in expected.iter().filter(|e| e.app == app) {
            if let Some(pair) = list
                .database
                .windows(2)
                .find(|pair| pair[0].label > pair[1].label)
            {
                failures.push(format!(
                    "{app} / {}: captured `{}` before `{}`, not in code-point order",
                    list.worksheet, pair[0].label, pair[1].label
                ));
            }
            let Some(ws) = model.worksheets.iter().find(|ws| ws.name == list.worksheet) else {
                failures.push(format!("{app} / {}: no worksheet", list.worksheet));
                continue;
            };
            let filter = measure_names_filters(&model, ws).find(|id| {
                model
                    .filter(id)
                    .and_then(|info| info.field.field.as_ref())
                    .and_then(|field| model.field(field))
                    .is_some_and(|field| field.datasource == list.datasource)
            });
            let Some(filter) = filter else {
                failures.push(format!(
                    "{app} / {}: no filter on Measure Names",
                    list.worksheet
                ));
                continue;
            };
            match model.measure_names_domain(ws, &filter, &workbook) {
                Ok(_) if list.refused.is_some() => failures.push(format!(
                    "{app} / {}: derived, but the fixture expects domainMember:{}",
                    list.worksheet,
                    list.refused.as_deref().unwrap_or_default()
                )),
                Ok(domain) => {
                    admitted += 1;
                    let got: Vec<ExpectedMember> = domain
                        .members
                        .into_iter()
                        .map(|m| ExpectedMember {
                            id: m.id,
                            label: m.label,
                        })
                        .collect();
                    if got != list.database {
                        failures.push(format!(
                            "{app} / {}: derived {got:#?}\ncaptured {:#?}",
                            list.worksheet, list.database
                        ));
                    }
                }
                Err(error) => {
                    refused += 1;
                    eprintln!(
                        "{app} / {}: domainMember:{} ({})",
                        list.worksheet,
                        error.refusal.key(),
                        error.subject
                    );
                    let named = list.refused.as_deref() == Some(error.refusal.key());
                    if !named
                        && (list.refused.is_some() || !CAPTURED_REFUSALS.contains(&error.refusal))
                    {
                        failures.push(format!(
                            "{app} / {}: refused domainMember:{} ({})",
                            list.worksheet,
                            error.refusal.key(),
                            error.subject
                        ));
                    }
                }
            }
        }
    }
    eprintln!("captured lists: {admitted} derived, {refused} refused");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
