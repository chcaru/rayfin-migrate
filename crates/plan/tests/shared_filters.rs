#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! A filter "applied to all worksheets using this data source" is kept once, under
//! `shared-views/shared-view`, and the worksheets do not repeat it: every worksheet on that data
//! source is filtered by it, and a worksheet on another data source is not.

use std::io::Cursor;

use rfm_ir::plan::{DataPlan, FilterPredicate, Literal, QueryFilter};
use rfm_ir::semantic::Stage;
use rfm_plan::{NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

fn datasource(name: &str) -> String {
    let records: String = [("Id", "integer"), ("Region", "string")]
        .iter()
        .map(|(c, t)| {
            format!(
                "<metadata-record class='column'><remote-name>{c}</remote-name><local-name>[{c}]</local-name>\
                 <parent-name>[Extract]</parent-name><local-type>{t}</local-type></metadata-record>"
            )
        })
        .collect();
    format!(
        "<datasource caption='{name}' inline='true' name='federated.{name}' version='18.1'>\
         <connection class='federated'><relation connection='db.{name}' name='{name}' table='[dbo].[{name}]' type='table' /></connection>\
         <column datatype='integer' name='[Id]' role='measure' type='quantitative' />\
         <column datatype='string' name='[Region]' role='dimension' type='nominal' />\
         <extract count='-1' enabled='true' units='records'>\
         <connection class='hyper' dbname='Data/Extracts/{name}.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' /><metadata-records>{records}</metadata-records>\
         </connection></extract></datasource>"
    )
}

fn worksheet(name: &str, ds: &str) -> String {
    format!(
        "<worksheet name='{name}'><table><view><datasources><datasource caption='{ds}' name='federated.{ds}' /></datasources>\
         <datasource-dependencies datasource='federated.{ds}'>\
         <column datatype='integer' name='[Id]' role='measure' type='quantitative' />\
         <column datatype='string' name='[Region]' role='dimension' type='nominal' />\
         <column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal' />\
         <column-instance column='[Id]' derivation='Sum' name='[sum:Id:qk]' pivot='key' type='quantitative' />\
         </datasource-dependencies>\
         <slices><column>[federated.{ds}].[none:Region:nk]</column></slices>\
         <aggregation value='true' /></view><style />\
         <panes><pane><view><breakdown value='auto' /></view><mark class='Text' />\
         <encodings><text column='[federated.{ds}].[sum:Id:qk]' /></encodings></pane></panes>\
         <rows>[federated.{ds}].[none:Region:nk]</rows><cols /></table></worksheet>"
    )
}

fn workbook() -> String {
    workbook_with("")
}

/// The workbook, with `extra` zones on the dashboard.
fn workbook_with(extra: &str) -> String {
    let sheets = [("On A", "a"), ("Also on A", "a"), ("On B", "b")];
    let worksheets: String = sheets.iter().map(|(n, ds)| worksheet(n, ds)).collect();
    let zones: String = sheets
        .iter()
        .enumerate()
        .map(|(i, (n, _))| {
            format!(
                "<zone h='1000' id='{}' name='{n}' w='100000' x='0' y='{}' />",
                i + 2,
                i * 1000
            )
        })
        .collect();
    let windows: String = sheets
        .iter()
        .map(|(n, _)| format!("<window class='worksheet' hidden='true' name='{n}' />"))
        .collect();
    format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1'>\
         <datasources>{}{}</datasources>\
         <worksheets>{worksheets}</worksheets>\
         <dashboards><dashboard name='Board'><style /><size maxheight='800' maxwidth='1000' minheight='800' minwidth='1000' />\
         <zones><zone h='100000' id='1' type-v2='layout-basic' w='100000' x='0' y='0'>{zones}{extra}</zone></zones>\
         </dashboard></dashboards>\
         <windows source-height='30'>{windows}<window class='dashboard' name='Board' /></windows>\
         <shared-views><shared-view name='federated.a'>\
         <datasources><datasource caption='a' name='federated.a' /></datasources>\
         <datasource-dependencies datasource='federated.a'>\
         <column datatype='string' name='[Region]' role='dimension' type='nominal' />\
         <column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal' />\
         </datasource-dependencies>\
         <filter class='categorical' column='[federated.a].[none:Region:nk]' context='true'>\
         <groupfilter function='member' level='[none:Region:nk]' member='&quot;East&quot;' />\
         </filter></shared-view></shared-views>\
         </workbook>\n",
        datasource("a"),
        datasource("b"),
    )
}

fn plan_it() -> DataPlan {
    plan_xml(&workbook())
}

fn plan_xml(xml: &str) -> DataPlan {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Shared.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(&resolution.model, &names, &PlanOptions::default()).plan
}

fn filters<'a>(plan: &'a DataPlan, name: &str) -> &'a [QueryFilter] {
    let w = plan.worksheets.iter().find(|w| w.name == name).unwrap();
    &w.query
        .as_ref()
        .unwrap_or_else(|| panic!("{name} is not planned: {:?}", w.blockers))
        .filters
}

#[test]
fn a_shared_filter_filters_every_worksheet_on_its_data_source() {
    let plan = plan_it();
    for name in ["On A", "Also on A"] {
        let f = filters(&plan, name);
        assert_eq!(f.len(), 1, "{name}: {f:?}");
        assert_eq!(f[0].stage, Stage::ContextFilter, "{name}");
        assert_eq!(f[0].column.column, "Region", "{name}");
        assert_eq!(
            f[0].predicate,
            FilterPredicate::In {
                ranges: Vec::new(),
                values: vec![Literal::String {
                    value: "East".to_owned()
                }]
            },
            "{name}"
        );
    }
    assert!(filters(&plan, "On B").is_empty());
}

/// A control on a shared filter, shown for one worksheet, sets the filter of every worksheet on
/// the data source: they are one filter input, as a filter group's are.
#[test]
fn a_control_on_a_shared_filter_is_one_input_for_every_worksheet_on_its_data_source() {
    let zone = "<zone h='1000' id='9' mode='checkdropdown' name='On A' \
                param='[federated.a].[none:Region:nk]' type-v2='filter' w='100000' x='0' y='3000' />";
    let plan = plan_xml(&workbook_with(zone));
    let inputs: Vec<_> = ["On A", "Also on A"]
        .iter()
        .map(|name| {
            let f = filters(&plan, name);
            assert_eq!(f.len(), 1, "{name}: {f:?}");
            f[0].input
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: the shared filter is not an input"))
                .id
                .clone()
        })
        .collect();
    assert_eq!(inputs[0], inputs[1]);
    assert!(filters(&plan, "On B").is_empty());
}
