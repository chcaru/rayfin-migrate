use super::*;
use rfm_ir::plan::{ExistenceRule, FilterPredicate};
use rfm_ir::semantic::Stage;

const LOOKUP: &str = include_str!("../fixtures/relationship_lookup.twb");
const SOURCE: &str = "federated.lookup";
const WORKSHEET: &str = "Z Native";
const ROOT_KEY: &str = "Product ID";
const LOOKUP_KEY: &str = "Product ID (Catalogue)";
const ONE_PANE: &str =
    "<panes><pane><view><breakdown value='auto' /></view><mark class='Bar' /></pane></panes>";
const NO_ROOT_MEASURE: &str = "(no measure reads `Products`; no measure reads `Sales`)";
const CASES: [(&str, &str, &str); 4] = [
    ("Units", "Units", "qk"),
    ("Label", "Label", "nk"),
    ("Marker", "Marker", "nk"),
    ("Product ID", "Product ID", "ok"),
];

#[derive(Clone, Copy)]
enum Filter {
    ExceptNull,
    ExceptSelected,
    All,
    Selected,
}

fn workbook(groups: &[usize], counts: [Option<u64>; 4], filter: Filter, reverse: bool) -> String {
    let mut xml = LOOKUP.replace(
        "      <extract count=",
        "      <column datatype='string' name='[Marker]' role='dimension' type='nominal'>\
         <calculation class='tableau' formula='&quot;card&quot;' /></column>\n      <extract count=",
    );
    for (field, count) in [ROOT_KEY, "Units", LOOKUP_KEY, "Label"]
        .into_iter()
        .zip(counts)
    {
        if let Some(count) = count {
            let local = format!("<local-name>[{field}]</local-name>");
            let (live, extract) = xml.split_once("<extract ").unwrap();
            xml = format!(
                "{live}<extract {}",
                extract.replace(
                    &local,
                    &format!("{local}<approx-count>{count}</approx-count>")
                )
            );
        }
    }
    let (main, sheet) = xml.split_once("<worksheet name='Z Native'>").unwrap();
    let (sheet, rest) = sheet.split_once("</worksheet>").unwrap();
    let view = |i: usize| {
        let (_, field, kind) = CASES[i];
        format!("[{SOURCE}].[none:{field}:{kind}]")
    };
    let instances = CASES
        .iter()
        .map(|(column, field, kind)| {
            let ty = match *kind {
                "qk" => "quantitative",
                "ok" => "ordinal",
                _ => "nominal",
            };
            format!("<column-instance column='[{column}]' derivation='None' name='[none:{field}:{kind}]' pivot='key' type='{ty}' />")
        })
        .collect::<String>();
    let level = "[none:Label:nk]";
    let all = format!("<groupfilter function='level-members' level='{level}' />");
    let member =
        |value| format!("<groupfilter function='member' level='{level}' member='{value}' />");
    let predicate = match filter {
        Filter::ExceptNull => format!(
            "<groupfilter function='except'>{all}<groupfilter function='union'>{}</groupfilter></groupfilter>",
            member("%null%")
        ),
        Filter::ExceptSelected => format!(
            "<groupfilter function='except'>{all}<groupfilter function='union'>{}</groupfilter></groupfilter>",
            member("&quot;active&quot;")
        ),
        Filter::All => all,
        Filter::Selected => member("&quot;active&quot;"),
    };
    let sheet = sheet
        .replace(
            "<column-instance column='[Label]' derivation='None' name='[none:Label:nk]' pivot='key' type='nominal' />",
            &instances,
        )
        .replace(
            "</datasource-dependencies>",
            &format!("</datasource-dependencies><filter class='categorical' column='{}'>{predicate}</filter><slices><column>{}</column></slices>", view(1), view(1)),
        )
        .replace(
            "<rows>[federated.lookup].[none:Label:nk]</rows>",
            &format!("<rows>{}</rows>", groups.iter().map(|&i| view(i)).collect::<Vec<_>>().join(" / ")),
        )
        .replace("<cols>[federated.lookup].[sum:Units:qk]</cols>", "<cols />");
    let xml = format!("{main}<worksheet name='{WORKSHEET}'>{sheet}</worksheet>{rest}");
    let root_filter = "<filter class='categorical' column='[federated.lookup].[none:Product ID:ok]'>\
        <groupfilter function='except'>\
        <groupfilter function='level-members' level='[none:Product ID:ok]' />\
        <groupfilter function='union'><groupfilter function='member' level='[none:Product ID:ok]' member='42' /></groupfilter>\
        </groupfilter></filter>";
    let xml = xml.replace("</slices>", &format!("</slices>{root_filter}"));
    if reverse {
        let (datasources, native) = xml.split_once("<worksheet name='A Lookup'>").unwrap();
        let (native, variant) = native.split_once("</worksheet>").unwrap();
        let (variant, end) = variant.split_once("</worksheets>").unwrap();
        format!("{datasources}{variant}<worksheet name='A Lookup'>{native}</worksheet></worksheets>{end}")
            .replace("caption='Sales'", "caption='Zeta'")
            .replace("caption='Products'", "caption='Alpha'")
            .replace(
                "<expression op='[Product ID]' />\n              <expression op='[Product ID (Catalogue)]' />",
                "<expression op='[Product ID (Catalogue)]' />\n              <expression op='[Product ID]' />",
            )
            .replace(
                "<first-end-point object-id='Sales_0A1B' />\n            <second-end-point object-id='Supply_2C3D' />",
                "<first-end-point object-id='Supply_2C3D' />\n            <second-end-point object-id='Sales_0A1B' />",
            )
    } else {
        xml
    }
}

const WITNESS: [Option<u64>; 4] = [Some(3), Some(9), Some(3), Some(3)];

fn plan_root(xml: &str, exact: Option<[Option<u64>; 2]>) -> DataPlan {
    plan_root_with_counts(xml, exact, 0, Some([0, 0]))
}

fn plan_root_with_counts(
    xml: &str,
    exact: Option<[Option<u64>; 2]>,
    null_keys: u64,
    unmatched: Option<[u64; 2]>,
) -> DataPlan {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(Cursor::new(xml.as_bytes()), "Root.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let mut names = NameMap::synthetic(&workbook);
    if let Some(exact) = exact {
        let source = names.sources.get_mut(SOURCE).unwrap();
        source.statistics_command = Some("statistics".into());
        for table in &mut source.tables {
            table.row_count = Some(if table.relation == "Sales_0A1B" { 9 } else { 3 });
        }
        for (field, distinct) in [ROOT_KEY, LOOKUP_KEY].into_iter().zip(exact) {
            let column = source.fields.get_mut(&format!("[{field}]")).unwrap();
            column.distinct_count = distinct;
            column.null_count = Some(if field == ROOT_KEY { null_keys } else { 0 });
        }
        let label = source.fields.get_mut("[Label]").unwrap();
        label.distinct_count = Some(3);
        label.case_folded_distinct_count = Some(3);
        label.null_count = Some(0);
        if let ([Some(many), Some(one)], Some([root_unmatched, related_unmatched])) =
            (exact, unmatched)
        {
            let key = |distinct, null_keys, unmatched| KeyCounts {
                distinct,
                null_keys,
                unmatched,
            };
            names.set_key_counts(
                SOURCE,
                0,
                key(many, null_keys, root_unmatched),
                key(one, 0, related_unmatched),
            );
        }
    }
    plan_workbook(
        &rfm_resolve::resolve(&workbook).model,
        &names,
        &PlanOptions::default(),
    )
    .plan
}

fn refusal(plan: &DataPlan, reason: &str) {
    let sheet = sheet(plan, WORKSHEET);
    assert!(sheet.query.is_none(), "planned despite {reason}");
    assert!(
        sheet
            .blockers
            .iter()
            .any(|b| b.construct == "multipleTables" && b.message.contains(reason)),
        "expected {reason}: {:?}",
        sheet.blockers
    );
}

fn assert_root(plan: &DataPlan, root: &str, group: &str) {
    let q = query(plan, WORKSHEET);
    assert_eq!(q.table, root);
    assert_eq!(q.group_by.len(), 1);
    assert_eq!(q.group_by[0].table, root);
    assert_eq!(q.group_by[0].column, group);
    assert_eq!(q.row_existence.rule, ExistenceRule::Rows);
    assert!(q.measures.is_empty() && q.grains.is_empty());
}

#[test]
fn logical_root_column_groups_on_root_rows_only() {
    let plan = plan_root(&workbook(&[3], WITNESS, Filter::ExceptNull, false), None);
    assert_root(&plan, "Sales", ROOT_KEY);
    let written = dax(&plan, WORKSHEET);
    assert!(written.contains("COUNTROWS('Sales')"), "{written}");
    assert!(
        written.contains("NOT 'Products'[Label] IN {BLANK()}"),
        "{written}"
    );
    assert!(!written.contains("COUNTROWS('Products')"), "{written}");
}

#[test]
fn logical_root_literal_groups_on_root_rows_only() {
    let plan = plan_root(&workbook(&[2], WITNESS, Filter::All, false), None);
    assert_root(&plan, "Sales", "card (constant)");
    let written = dax(&plan, WORKSHEET);
    assert!(written.contains("COUNTROWS('Sales')"), "{written}");
    assert!(
        !written.contains("NOT 'Products'[Label] IN {BLANK()}"),
        "{written}"
    );
}

#[test]
fn logical_root_ignores_saved_endpoint_table_and_worksheet_order() {
    for (group, field) in [(2, "card (constant)"), (3, ROOT_KEY)] {
        let plan = plan_root(&workbook(&[group], WITNESS, Filter::Selected, true), None);
        assert_root(&plan, "Zeta", field);
        let query = query(&plan, WORKSHEET);
        let selected = query
            .filters
            .iter()
            .find(|f| f.column.table == "Alpha")
            .unwrap();
        assert_eq!(selected.stage, Stage::DimensionFilter);
        assert!(matches!(selected.predicate, FilterPredicate::In { .. }));
        let written = dax(&plan, WORKSHEET);
        assert!(
            written.contains("TREATAS({\"active\"}, 'Alpha'[Label])"),
            "{written}"
        );
        assert!(written.contains("COUNTROWS('Zeta')"), "{written}");
    }
}

fn refusal_with_saved(counts: [Option<u64>; 4], reason: &str) {
    refusal(
        &plan_root(&workbook(&[2], counts, Filter::ExceptNull, false), None),
        reason,
    );
}

#[test]
fn logical_root_refuses_two_saved_many_sides() {
    refusal_with_saved([3, 9, 3, 9].map(Some), "no single many side");
}

#[test]
fn logical_root_refuses_no_saved_many_side() {
    refusal_with_saved([3, 3, 3, 3].map(Some), "no single many side");
}

#[test]
fn logical_root_refuses_exactly_half_as_many_side() {
    refusal_with_saved([3, 6, 3, 3].map(Some), "no single many side");
}

#[test]
fn logical_root_refuses_missing_saved_key_count() {
    refusal_with_saved(
        [Some(3), Some(9), None, Some(3)],
        "missing saved key counts",
    );
}

#[test]
fn logical_root_uses_staged_direction_even_when_saved_counts_disagree() {
    let counts = [3, 3, 3, 9].map(Some);
    let plan = plan_root(
        &workbook(&[3], counts, Filter::ExceptNull, false),
        Some([Some(8), Some(3)]),
    );
    assert_root(&plan, "Sales", ROOT_KEY);
}

#[test]
fn logical_root_uses_staged_direction_when_neither_saved_key_repeats() {
    let plan = plan_root(
        &workbook(&[3], [3, 3, 3, 3].map(Some), Filter::ExceptNull, false),
        Some([Some(8), Some(3)]),
    );
    assert_root(&plan, "Sales", ROOT_KEY);
}

#[test]
fn logical_root_refuses_a_one_side_group() {
    let plan = plan_root(&workbook(&[1], WITNESS, Filter::ExceptNull, false), None);
    refusal(&plan, "a related table is read outside the filters");
    refusal(&plan, "the root is not the many side");
}

#[test]
fn logical_root_refuses_a_mixed_side_group() {
    let plan = plan_root(&workbook(&[3, 1], WITNESS, Filter::ExceptNull, false), None);
    refusal(&plan, "a related table is read outside the filters");
}

fn with_panes(xml: &str, panes: &str) -> String {
    let (main, variant) = xml.split_once("<worksheet name='Z Native'>").unwrap();
    format!(
        "{main}<worksheet name='{WORKSHEET}'>{}",
        variant.replace(ONE_PANE, panes)
    )
}

fn without_lookup_filter(xml: &str) -> String {
    let (before, from) = xml
        .split_once("<filter class='categorical' column='[federated.lookup].[none:Label:nk]'>")
        .unwrap();
    let (_, after) = from.split_once("</slices>").unwrap();
    format!("{before}{after}")
}

#[test]
fn logical_root_refuses_several_panes_at_one_grain() {
    let pane = |i| {
        format!(
            "<pane id='{i}'><view><breakdown value='auto' /></view><mark class='Text' /></pane>"
        )
    };
    let panes = format!("<panes>{}{}{}</panes>", pane(0), pane(1), pane(2));
    let xml = with_panes(&workbook(&[2], WITNESS, Filter::ExceptNull, false), &panes);
    assert_root(
        &plan_root(&without_lookup_filter(&xml), None),
        "Sales",
        "card (constant)",
    );
    refusal(&plan_root(&xml, None), NO_ROOT_MEASURE);
}

#[test]
fn logical_root_refuses_four_literal_panes_at_three_grains() {
    let xml = workbook(&[2], WITNESS, Filter::ExceptNull, false)
        .replace(
            "<calculation class='tableau' formula='&quot;card&quot;' /></column>",
            "<calculation class='tableau' formula='&quot;card&quot;' /></column>\
             <column datatype='string' name='[Badge]' role='dimension' type='nominal'>\
             <calculation class='tableau' formula='&quot;badge&quot;' /></column>\
             <column datatype='string' name='[Icon]' role='dimension' type='nominal'>\
             <calculation class='tableau' formula='&quot;icon&quot;' /></column>",
        )
        .replace(
            "<column-instance column='[Marker]'",
            "<column-instance column='[Badge]' derivation='None' name='[none:Badge:nk]' pivot='key' type='nominal' />\
             <column-instance column='[Icon]' derivation='None' name='[none:Icon:nk]' pivot='key' type='nominal' />\
             <column-instance column='[Marker]'",
        );
    let pane = |i, key: &str| {
        let encoding = if key.is_empty() {
            String::new()
        } else {
            format!("<encodings><text column='[{SOURCE}].[none:{key}:nk]' /></encodings>")
        };
        format!(
            "<pane id='{i}'><view><breakdown value='auto' /></view><mark class='Text' />{encoding}</pane>"
        )
    };
    let multi = format!(
        "<panes>{}{}{}{}</panes>",
        pane(1, ""),
        pane(2, "Marker"),
        pane(3, "Badge"),
        pane(4, "Icon")
    );
    let xml = with_panes(&xml, &multi);
    let control = plan_root(&without_lookup_filter(&xml), None);
    assert_eq!(query(&control, WORKSHEET).grains.len(), 3);
    refusal(&plan_root(&xml, None), NO_ROOT_MEASURE);
}

#[test]
fn logical_root_refuses_missing_actual_many_count() {
    let plan = plan_root(
        &workbook(&[2], WITNESS, Filter::ExceptNull, false),
        Some([None, Some(3)]),
    );
    refusal(&plan, "missing staged key counts");
}

#[test]
fn logical_root_refuses_two_repeating_exact_keys() {
    let plan = plan_root(
        &workbook(&[2], WITNESS, Filter::ExceptNull, false),
        Some([Some(3), Some(2)]),
    );
    refusal(&plan, "is not unique");
}

#[test]
fn logical_root_refuses_two_unique_exact_keys() {
    let plan = plan_root(
        &workbook(&[2], WITNESS, Filter::ExceptNull, false),
        Some([Some(9), Some(3)]),
    );
    refusal(&plan, "no single many side");
}

#[test]
fn logical_root_refuses_an_unmatched_root_row() {
    let xml = workbook(&[3], WITNESS, Filter::ExceptSelected, false);
    let plan = plan_root_with_counts(&xml, Some([Some(3), Some(3)]), 0, Some([1, 0]));
    refusal(&plan, "root rows have no related row");
}

#[test]
fn logical_root_refuses_a_null_root_key() {
    let xml = workbook(&[3], WITNESS, Filter::ExceptSelected, false);
    let plan = plan_root_with_counts(&xml, Some([Some(3), Some(3)]), 1, Some([0, 0]));
    refusal(&plan, "root rows have no related row");
}

#[test]
fn logical_root_refuses_missing_relationship_counts() {
    let xml = workbook(&[3], WITNESS, Filter::ExceptSelected, false);
    let plan = plan_root_with_counts(&xml, Some([Some(3), Some(3)]), 0, None);
    refusal(&plan, "missing staged key counts");
}

#[test]
fn logical_root_allows_an_unused_related_row() {
    let xml = workbook(&[3], WITNESS, Filter::ExceptSelected, false);
    let plan = plan_root_with_counts(&xml, Some([Some(2), Some(3)]), 0, Some([0, 1]));
    assert_root(&plan, "Sales", ROOT_KEY);
}

#[test]
fn logical_root_counts_nulls_when_testing_whether_the_root_key_repeats() {
    let xml = workbook(&[3], WITNESS, Filter::ExceptSelected, false);
    let plan = plan_root_with_counts(&xml, Some([Some(8), Some(3)]), 1, Some([0, 0]));
    refusal(&plan, "no single many side");
}

#[test]
fn logical_root_refuses_a_constant_measure_beside_literals() {
    let xml = workbook(&[2], WITNESS, Filter::ExceptNull, false).replace(
        "<calculation class='tableau' formula='&quot;card&quot;' /></column>",
        "<calculation class='tableau' formula='&quot;card&quot;' /></column>\
         <column datatype='integer' name='[Badge]' role='measure' type='quantitative'>\
         <calculation class='tableau' formula='MIN(1)' /></column>",
    );
    let (main, variant) = xml.split_once("<worksheet name='Z Native'>").unwrap();
    let xml = format!("{main}<worksheet name='{WORKSHEET}'>{}", variant
        .replace("</datasource-dependencies>", "<column-instance column='[Badge]' derivation='User' name='[usr:Badge:qk]' pivot='key' type='quantitative' /></datasource-dependencies>")
        .replace("<cols />", "<cols>[federated.lookup].[usr:Badge:qk]</cols>"));
    let control = plan_root(&without_lookup_filter(&xml), None);
    assert_eq!(query(&control, WORKSHEET).measures.len(), 1);
    refusal(&plan_root(&xml, None), NO_ROOT_MEASURE);
}

#[test]
fn logical_root_refuses_a_composite_key() {
    let xml = workbook(&[2], WITNESS, Filter::ExceptNull, false)
        .replace("datatype='real' name='[Unit Cost]'", "datatype='integer' name='[Unit Cost]'")
        .replace(
            "<local-name>[Unit Cost]</local-name>\n              <parent-name>[Supply_2C3D]</parent-name>\n              <local-type>real</local-type>",
            "<local-name>[Unit Cost]</local-name>\n              <parent-name>[Supply_2C3D]</parent-name>\n              <local-type>integer</local-type>",
        )
        .replace(
            "<expression op='='>\n              <expression op='[Product ID]' />\n              <expression op='[Product ID (Catalogue)]' />\n            </expression>",
            "<expression op='AND'>\
             <expression op='='><expression op='[Product ID]' /><expression op='[Product ID (Catalogue)]' /></expression>\
             <expression op='='><expression op='[Units]' /><expression op='[Unit Cost]' /></expression>\
             </expression>",
        );
    refusal(&plan_root(&xml, None), NO_ROOT_MEASURE);
}

#[test]
fn logical_root_refuses_two_edges() {
    let xml = workbook(&[2], WITNESS, Filter::ExceptNull, false)
        .replace(
            "<relation name='Supply_2C3D' table='[Extract].[Supply_2C3D]' type='table' />",
            "<relation name='Supply_2C3D' table='[Extract].[Supply_2C3D]' type='table' />\
             <relation name='Stores_4E5F' table='[Extract].[Stores_4E5F]' type='table' />",
        )
        .replace(
            "</metadata-records>",
            "<metadata-record class='column'><remote-name>Store ID</remote-name><local-name>[Store ID]</local-name>\
             <approx-count>3</approx-count><parent-name>[Stores_4E5F]</parent-name><local-type>integer</local-type></metadata-record>\
             </metadata-records>",
        )
        .replace(
            "</objects>",
            "<object caption='Stores' id='Stores_4E5F'><properties context='extract'>\
             <relation name='Stores_4E5F' table='[Extract].[Stores_4E5F]' type='table' />\
             </properties></object></objects>",
        )
        .replace(
            "</relationships>",
            "<relationship><expression op='='><expression op='[Product ID]' /><expression op='[Store ID]' /></expression>\
             <first-end-point object-id='Sales_0A1B' /><second-end-point object-id='Stores_4E5F' /></relationship></relationships>",
        )
        .replace("<extract count=", "<column datatype='integer' name='[Store ID]' role='dimension' type='ordinal' /><extract count=");
    let (main, variant) = xml.split_once("<worksheet name='Z Native'>").unwrap();
    let xml = format!("{main}<worksheet name='{WORKSHEET}'>{}", variant
        .replace("</datasource-dependencies>", "<column-instance column='[Store ID]' derivation='None' name='[none:Store ID:ok]' pivot='key' type='ordinal' /></datasource-dependencies>")
        .replace("<aggregation value='true' />", "<filter class='categorical' column='[federated.lookup].[none:Store ID:ok]'><groupfilter function='member' level='[none:Store ID:ok]' member='1' /></filter><aggregation value='true' />"));
    refusal(
        &plan_root(&xml, None),
        "(no measure reads `Products`; no measure reads `Sales`; no measure reads `Stores`)",
    );
}
