//! Assemble the five form shapes from a template and a separately read engine record.

#![allow(clippy::unwrap_used, reason = "tests may panic")]
#![allow(
    clippy::disallowed_types,
    reason = "unbudgeted synthetic expectations and input"
)]

use std::{fs, io::Cursor, path::Path};

use rfm_access::forms::{AssemblyError, Sources, ViewSource, assemble, assemble_with_limits};
use rfm_access::inventory::{ExternalSource, Inventory, InventoryEntry, SqlSource};
use rfm_access::{KeptList, Limits, Spent, codes, read_inventory};
use rfm_bounded::budget::Budget;
use rfm_ir::data_app::{
    AccessType, Binding, ControlKind, DataAppInput, DataMode, FormExpr, FormView, ListSource,
    NavStep, PageFilter, ValueRef, WindowMode,
};
use rfm_testkit::TwbxBuilder;
use rfm_testkit::access::fixture;

const ENGINE: &str = include_str!("../../testkit/fixtures/access/forms/engine.json");
const F4: &str =
    include_str!("../../testkit/fixtures/access/synthetic7/template/database/objects/formF4.txt");
const F1: &str =
    include_str!("../../testkit/fixtures/access/synthetic7/template/database/objects/formF1.txt");
const F2: &str =
    include_str!("../../testkit/fixtures/access/synthetic7/template/database/objects/formF2.txt");
const STAGE_QUERY: &str = include_str!(
    "../../testkit/fixtures/access/synthetic7/template/database/objects/queryqStageList.txt"
);
const LOTS_QUERY: &str = include_str!(
    "../../testkit/fixtures/access/synthetic7/template/database/objects/queryqLots.txt"
);

fn inventory(package: TwbxBuilder) -> Inventory {
    read_inventory(
        Cursor::new(package.build()),
        "synthetic7.accdt",
        &Limits::default(),
    )
    .unwrap()
    .inventory
}

fn sources() -> Sources {
    serde_json::from_str::<Sources>(ENGINE)
        .unwrap()
        .with_package("synthetic7")
}

fn with_unread_list(record_source: bool) -> Inventory {
    let record = if record_source {
        r#"    RecordSource ="qPartLots""#
    } else {
        ""
    };
    let form = format!(
        r#"Version =21
Begin Form
    DefaultView =0
    Width =2000
{record}
    Begin
        Begin Section
            Name ="Detail"
            Height =900
            Begin
                Begin ComboBox
                    Name ="ChooseLot"
                    Width =1000
                    Height =300
                    RowSourceType ="Table/Query"
                    RowSource ="qPartLots"
                End
                Begin TextBox
                    Name ="Number"
                    Top =300
                    Width =1000
                    Height =300
                    ControlSource ="LotID"
                End
                Begin TextBox
                    Name ="AlsoNumber"
                    Top =600
                    Width =1000
                    Height =300
                    ControlSource ="LotID"
                End
                Begin TextBox
                    Name ="NextNumber"
                    Width =1000
                    Height =300
                    ControlSource ="=[LotID]+1"
                End
            End
        End
    End
End
"#
    );
    inventory(fixture("synthetic7").replace_file("template/database/objects/formF2.txt", form))
}

fn with_lot_metadata(entity: serde_json::Value) -> Sources {
    let mut json: serde_json::Value = serde_json::from_str(ENGINE).unwrap();
    json["entities"]["query:qPartLots"] = entity;
    serde_json::from_value::<Sources>(json)
        .unwrap()
        .with_package("synthetic7")
}

#[test]
fn forms_sources_names_one_unread_source_used_for_record_and_list() {
    let engine = with_lot_metadata(serde_json::json!({
        "notJudged": "failed", "engineErrorNumber": 3085, "engineError": "MustStayPrivate"
    }));
    let input = assemble(&with_unread_list(true), &engine, &["F2"]).unwrap();
    let diagnostic = serde_json::to_value(&input.diagnostics).unwrap();
    let warnings: Vec<_> = diagnostic
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["code"] == "ACC0611")
        .collect();
    assert_eq!(warnings.len(), 1, "{diagnostic}");
    assert_eq!(warnings[0]["node"], "query:qPartLots");
    assert_eq!(
        warnings[0]["message"],
        "The query calls a function that the engine does not have outside Access (error 3085), so its fields are not known."
    );
    assert!(!diagnostic.to_string().contains("ACC0609"));
    assert!(!diagnostic.to_string().contains("MustStayPrivate"));
}

#[test]
fn forms_sources_reports_an_unread_list_without_a_record_source() {
    for (reason, message) in [
        (
            "parameters",
            "The query needs parameters, so its fields are not known.",
        ),
        (
            "legacy message not for output",
            "The engine did not read this source, so its fields are not known.",
        ),
    ] {
        let engine = with_lot_metadata(serde_json::json!({
            "notJudged": reason, "engineError": "MustStayPrivate"
        }));
        let input = assemble(&with_unread_list(false), &engine, &["F2"]).unwrap();
        let warnings: Vec<_> = input
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::UNREAD_FORM_SOURCE)
            .collect();
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            warnings[0].node.as_ref().unwrap().as_str(),
            "query:qPartLots"
        );
        assert_eq!(warnings[0].message, message);
    }
}

#[test]
fn forms_sources_still_warns_for_a_missing_field_on_a_read_source() {
    let engine = with_lot_metadata(serde_json::json!({
        "columns": [{"name": "Other", "type": 4, "size": 4}]
    }));
    let input = assemble(&with_unread_list(true), &engine, &["F2"]).unwrap();
    assert!(
        input
            .diagnostics
            .iter()
            .any(|d| d.code == codes::UNRESOLVED_CONTROL_FIELD)
    );
}

#[test]
fn forms_sources_keeps_a_good_query_when_another_has_a_binary_field() {
    let bad = serde_json::json!({"columns": [{"name": "Bits", "type": 9, "size": 8}]});
    let mut json: serde_json::Value = serde_json::from_str(ENGINE).unwrap();
    json["entities"]["query:UnusedBinary"] = bad.clone();
    let engine = serde_json::from_value::<Sources>(json)
        .expect("an unrelated query is unread")
        .with_package("synthetic7");
    let template = with_unread_list(true);
    let good = assemble(&template, &engine, &["F2"]).unwrap();
    assert!(
        !good
            .diagnostics
            .iter()
            .any(|d| d.code == codes::UNREAD_FORM_SOURCE)
    );

    let unread = assemble(&template, &with_lot_metadata(bad), &["F2"]).unwrap();
    assert!(unread.diagnostics.iter().any(|d| {
        d.code == codes::UNREAD_FORM_SOURCE && d.message.contains("Unsupported field type")
    }));
}

#[test]
fn forms_sources_empty_columns_warn_once_without_blaming_fields() {
    let engine = with_lot_metadata(serde_json::json!({"columns": []}));
    let input = assemble(&with_unread_list(true), &engine, &["F2"]).unwrap();
    assert_eq!(
        input
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::UNREAD_FORM_SOURCE)
            .count(),
        1
    );
    assert!(
        !input
            .diagnostics
            .iter()
            .any(|d| d.code == codes::UNRESOLVED_CONTROL_FIELD)
    );
}

#[test]
fn forms_sources_warns_that_an_expression_could_not_be_checked() {
    let engine = with_lot_metadata(serde_json::json!({"notJudged": "failed"}));
    let input = assemble(&with_unread_list(true), &engine, &["F2"]).unwrap();
    let warning = input
        .diagnostics
        .iter()
        .find(|d| d.code == codes::EXPRESSION_NOT_ADMITTED);
    assert_eq!(
        warning.map(|d| d.message.as_str()),
        Some(
            "The control's value expression could not be checked, because the form's source was not read."
        )
    );
}

fn with_extra_image(picture: &str) -> Inventory {
    const FORM: &str = include_str!(
        "../../testkit/fixtures/access/unbound-single/template/database/objects/formUnboundWitness.txt"
    );
    const BUTTON: &str = "                Begin CommandButton\n";
    let extra = format!(
        "                Begin Image\n\
         \x20                   Name =\"Unshared\"\n\
         \x20                   Left =120\n\
         \x20                   Top =600\n\
         \x20                   Width =240\n\
         \x20                   Height =360\n\
         {picture}\n                End\n{BUTTON}"
    );
    inventory(fixture("unbound-single").replace_file(
        "template/database/objects/formUnboundWitness.txt",
        FORM.replacen(BUTTON, &extra, 1),
    ))
}

fn image_picture_placeholder(picture: &str) {
    let data = assemble(&with_extra_image(picture), &sources(), &["UnboundWitness"]).unwrap();
    let controls = &data.forms[0].controls;
    let image = controls.iter().find(|c| c.name == "Unshared").unwrap();
    let ControlKind::Residue { item, access_kind } = &image.kind else {
        panic!("unshared image is not a named place");
    };
    assert_eq!(access_kind, "Image");
    assert_eq!(
        (
            image.rect.left,
            image.rect.top,
            image.rect.width,
            image.rect.height
        ),
        (120, 600, 240, 360)
    );
    assert_eq!(data.residue.len(), 2, "one existing residue and one image");
    let residue = data.residue.iter().find(|x| &x.id == item).unwrap();
    assert_eq!(residue.code, codes::REFUSED_CONTROL);
    assert!(data.diagnostics.iter().any(|d| {
        d.code == codes::REFUSED_CONTROL
            && d.node.as_ref().map(|n| n.as_str()) == Some(item.as_str())
    }));
    assert!(
        data.slots
            .iter()
            .any(|slot| Some(&slot.id) == residue.slot.as_ref())
    );
    assert_eq!(data.assets.len(), 1);
    let shared = controls.iter().find(|c| c.name == "Mark").unwrap();
    assert!(
        matches!(&shared.kind, ControlKind::Image { picture, .. } if picture == &data.assets[0].file)
    );
    let report = serde_json::to_string(&data).unwrap();
    assert!(report.contains("The picture is not shared."));
    assert!(!report.contains("InventedMissing.png"));
}

#[test]
fn image_picture_linked_keeps_a_place() {
    image_picture_placeholder(
        "                    PictureType =1\n                    Picture =\"InventedMissing.png\"",
    );
}

#[test]
fn image_picture_unnamed_embedded_keeps_a_place() {
    image_picture_placeholder(
        "                    PictureType =0\n                    PictureData = Begin\n                        0x0102\n                    End",
    );
    image_picture_placeholder(
        "                    ImageData = Begin\n                        0x0102\n                    End",
    );
}

#[test]
fn image_picture_native_embedded_keeps_a_place() {
    image_picture_placeholder(
        "                    Picture =\"InventedMissing.png\"\n                    ImageData = Begin\n                        0x0102\n                    End",
    );
}

#[test]
fn image_picture_missing_shared_resource_still_refuses() {
    let input = with_extra_image(
        "                    PictureType =2\n                    Picture =\"AbsentResource\"",
    );
    assert!(matches!(
        assemble(&input, &sources(), &["UnboundWitness"]),
        Err(AssemblyError::Unsupported(message)) if message.contains("has no resource")
    ));
}

#[test]
fn image_picture_absent_still_refuses() {
    let input = with_extra_image("");
    assert!(matches!(
        assemble(&input, &sources(), &["UnboundWitness"]),
        Err(AssemblyError::Unsupported(message)) if message.contains("no shared picture")
    ));
}

fn lots_query(text: impl AsRef<[u8]>) -> Inventory {
    inventory(
        fixture("synthetic7")
            .replace_file("template/database/objects/queryqLots.txt", text.as_ref()),
    )
}

fn source_refusal(inventory: &Inventory, form: &str, site: &str, reason: &str) {
    let Err(AssemblyError::Unsupported(message)) = assemble(inventory, &sources(), &[form]) else {
        panic!("expected ACC0608 for {form}.{site}: {reason}");
    };
    assert!(
        message.starts_with("ACC0608")
            && message.contains(&format!("{form:?}"))
            && message.contains(&format!("{site:?}"))
            && message.contains(reason),
        "{message}"
    );
}

fn design_source_refusal(inventory: &Inventory) {
    let query = inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|query| query.name.as_str() == "qLots")
        .unwrap();
    assert!(query.design.is_some());
    source_refusal(
        inventory,
        "F3",
        "qLots",
        "external source or locality could not be established",
    );
}

#[test]
fn form_source_refuses_design_criterion_subquery() {
    design_source_refusal(&lots_query(format!(
        "Where =\"Lots.LotID iN (  sElEcT LotID FROM Lots)\"\n{LOTS_QUERY}"
    )));
}

#[test]
fn form_source_refuses_design_join_subquery() {
    design_source_refusal(&lots_query(LOTS_QUERY.replacen(
        "Lots.StageID = Stages.StageID",
        "Lots.StageID = (\tSELECT StageID FROM Stages)",
        1,
    )));
}

#[test]
fn form_source_refuses_design_having_subquery() {
    design_source_refusal(&lots_query(format!(
        "Having =\"ExIsTs   ( SELECT StageID FROM Stages)\"\n{LOTS_QUERY}"
    )));
}

#[test]
fn form_source_refuses_design_group_subquery() {
    design_source_refusal(&lots_query(format!(
        "{LOTS_QUERY}\nBegin Groups\n    Expression =\"(SELECT LotID FROM Lots)\"\n    GroupLevel =0\nEnd\n"
    )));
}

#[test]
fn form_source_refuses_design_order_subquery() {
    design_source_refusal(&lots_query(LOTS_QUERY.replacen(
        "Begin OrderBy\n    Expression =\"Lots.LotID\"",
        "Begin OrderBy\n    Expression =\"(SELECT LotID FROM Lots)\"",
        1,
    )));
}

#[test]
fn form_source_refuses_design_field_subquery() {
    design_source_refusal(&lots_query(LOTS_QUERY.replacen(
        "    Expression =\"Stages.StageName\"\nEnd",
        "    Expression =\"Stages.StageName\"\n    Alias =\"Extra\"\n    Expression =\"(SELECT LotID FROM Lots)\"\nEnd",
        1,
    )));
}

fn with_linked_input(package: TwbxBuilder, name: &str) -> TwbxBuilder {
    package
        .file(
            format!("template/database/objects/link{name}.axl"),
            "<LinkedTable/>",
        )
        .file(
            format!("template/database/objects/_rels/link{name}.axl.rels"),
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                                Target="properties/link{name}_Metadata.xml"/>
                </Relationships>"#,
            )
        )
        .file(
            format!("template/database/objects/properties/link{name}_Metadata.xml"),
            format!(
                r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                  <Type>Link</Type><Name>{name}</Name>
                </AccessObject>"#,
            ),
        )
}

#[test]
fn form_source_refuses_design_linked_input() {
    let inventory = inventory(with_linked_input(fixture("synthetic7"), "Lots"));
    assert!(inventory.linked_tables.iter().any(|entry| {
        entry.as_read().is_some_and(|table| {
            table.name.as_str() == "Lots" && table.external_source == ExternalSource::External
        })
    }));
    design_source_refusal(&inventory);
}

#[test]
fn form_source_refuses_design_external_database_input() {
    design_source_refusal(&lots_query(LOTS_QUERY.replacen(
        "Name =\"Lots\"",
        "Name =\"Lots IN 'other.accdb'\"",
        1,
    )));
}

#[test]
fn form_source_refuses_parameters_connection_and_external_sql() {
    for (text, reason) in [
        (
            "SQL =\"PARAMETERS p Long; SELECT LotID FROM Lots;\"\n",
            "parameters",
        ),
        (
            "SQL =\"SELECT LotID FROM Lots;\"\ndbText \"Connect\" =\"ODBC;DSN=Invented;\"\n",
            "connection string",
        ),
        (
            "SQL =\"SELECT LotID FROM Lots IN 'other.accdb';\"\n",
            "external source",
        ),
    ] {
        source_refusal(&lots_query(text), "F3", "qLots", reason);
    }
}

#[test]
fn form_source_refuses_unmapped_form_references() {
    let predicate = "[Lots].[LotID] = Forms!F1!FindPart";
    for text in [
        format!("SQL =\"SELECT LotID FROM Lots WHERE {predicate};\"\n"),
        format!("Begin Parameters\n    Name =\"Forms!F1!FindPart\"\nEnd\n{LOTS_QUERY}"),
        format!("Having =\"{predicate}\"\n{LOTS_QUERY}"),
    ] {
        source_refusal(
            &lots_query(text),
            "F3",
            "qLots",
            "form reference did not become a page filter",
        );
    }
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        "SELECT PartID, PartName FROM Parts WHERE PartID = Forms!F1!FindPart;",
    );
    assert_ne!(form, F1);
    source_refusal(
        &inventory(
            fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form),
        ),
        "F1",
        "FindPart",
        "form reference did not become a page filter",
    );
}

#[test]
fn form_source_design_needs_locality_evidence_and_acyclic_local_inputs() {
    for (text, reason) in [
        (
            format!("sql =\"SELECT LotID FROM Lots;\"\n{LOTS_QUERY}"),
            "external source",
        ),
        (
            LOTS_QUERY.replace("Name =\"Lots\"", "Name =\"Absent\""),
            "external source",
        ),
        (
            LOTS_QUERY.replace("Name =\"Lots\"", "Name =\"qLots\""),
            "query dependency cycle",
        ),
        (
            format!("Begin OtherBlock\n    Token =\"invented\"\nEnd\n{LOTS_QUERY}"),
            "external source",
        ),
        (
            format!("Begin\n    Token =\"invented\"\nEnd\n{LOTS_QUERY}"),
            "external source",
        ),
    ] {
        assert_ne!(text, LOTS_QUERY);
        source_refusal(&lots_query(text), "F3", "qLots", reason);
    }
}

#[test]
fn form_source_refuses_an_in_clause_even_when_the_design_parses() {
    for property in [
        "SourceDatabase =\"other.accdb\"",
        "dbText \"SourceConnectStr\" =\"invented\"",
    ] {
        let inventory = lots_query(format!("{property}\n{LOTS_QUERY}"));
        let query = inventory
            .queries
            .iter()
            .filter_map(|entry| entry.as_read())
            .find(|query| query.name.as_str() == "qLots")
            .unwrap();
        assert!(query.design.is_some());
        assert_eq!(query.external_source, ExternalSource::Undecided);
        source_refusal(&inventory, "F3", "qLots", "external source");
    }
}

#[test]
fn form_source_row_sql_needs_a_local_input() {
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        "SELECT PartID, PartName FROM Absent ORDER BY PartName;",
    );
    assert_ne!(form, F1);
    source_refusal(
        &inventory(
            fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form),
        ),
        "F1",
        "FindPart",
        "external source",
    );
}

#[test]
fn form_source_refuses_union_with_an_external_arm() {
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        "SELECT PartID, PartName FROM Parts \
         UNION ALL SELECT PartID, PartName FROM Parts IN 'other.accdb';",
    );
    assert_ne!(form, F1);
    source_refusal(
        &inventory(
            fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form),
        ),
        "F1",
        "FindPart",
        "external source",
    );
}

fn select_design(inputs: &[&str]) -> String {
    let inputs: String = inputs
        .iter()
        .map(|name| format!("    Name =\"{name}\"\n"))
        .collect();
    format!(
        "Operation =1\nOption =0\nBegin InputTables\n{inputs}End\n\
         Begin OutputColumns\n    Expression =\"*\"\nEnd\n"
    )
}

fn with_saved_query(package: TwbxBuilder, name: &str, body: impl Into<Vec<u8>>) -> TwbxBuilder {
    package
        .file(format!("template/database/objects/query{name}.txt"), body)
        .file(
            format!("template/database/objects/_rels/query{name}.txt.rels"),
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                    <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                                  Target="properties/query{name}_Metadata.xml"/>
                </Relationships>"#
            ),
        )
        .file(
            format!("template/database/objects/properties/query{name}_Metadata.xml"),
            format!(
                r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                    <Type>Query</Type><Name>{name}</Name>
                </AccessObject>"#
            ),
        )
}

fn nested_lots_query(text: &str) -> Inventory {
    let package = fixture("synthetic7").replace_file(
        "template/database/objects/queryqLots.txt",
        select_design(&["qNested"]),
    );
    let inventory = inventory(with_saved_query(package, "qNested", text));
    assert!(
        inventory
            .queries
            .iter()
            .filter_map(InventoryEntry::as_read)
            .any(|query| query.name.as_str() == "qNested"),
        "the injected dependency must have matching metadata"
    );
    inventory
}

#[test]
fn form_source_refuses_nested_parameters() {
    source_refusal(
        &nested_lots_query("SQL =\"PARAMETERS p Long; SELECT LotID FROM Lots;\"\n"),
        "F3",
        "qLots",
        "parameters are declared",
    );
}

#[test]
fn form_source_refuses_nested_connection() {
    source_refusal(
        &nested_lots_query(
            "SQL =\"SELECT LotID FROM Lots;\"\ndbText \"Connect\" =\"ODBC;DSN=Invented;\"\n",
        ),
        "F3",
        "qLots",
        "a connection string is present",
    );
}

#[test]
fn form_source_admits_a_saved_query_as_a_row_source() {
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        "qPartList",
    );
    assert_ne!(form, F1);
    let package = fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form);
    let input = assemble(&inventory(package), &sources(), &["F1"]).unwrap();
    let list = input
        .lists
        .iter()
        .find(|list| list.id == "f-1.FindPart")
        .unwrap();
    let ListSource::Entity { entity, order } = &list.source else {
        panic!("expected a saved query row source");
    };
    assert_eq!(entity, "query:qPartList");
    assert_eq!(order[0].field, "PartName");
}

fn with_query_chain(
    mut package: TwbxBuilder,
    prefix: &str,
    levels: usize,
    first_input: &str,
    repeat_input: bool,
) -> (TwbxBuilder, String) {
    let mut input = first_input.to_owned();
    for level in 0..levels {
        let query = format!("{prefix}{level:02}");
        let inputs = [&*input, &*input];
        let design = select_design(&inputs[..if repeat_input { 2 } else { 1 }]);
        package = with_saved_query(package, &query, design);
        input = query;
    }
    (package, input)
}

fn lots_chain(nested_queries: usize) -> Inventory {
    let (package, input) = with_query_chain(
        fixture("synthetic7"),
        "qDepth",
        nested_queries,
        "Lots",
        false,
    );
    inventory(package.replace_file(
        "template/database/objects/queryqLots.txt",
        select_design(&[&input]),
    ))
}

#[test]
fn form_source_stops_at_the_query_depth_limit() {
    // qLots itself occupies one level.
    assemble(&lots_chain(31), &sources(), &["F3"]).unwrap();
    source_refusal(
        &lots_chain(32),
        "F3",
        "qLots",
        "external source: query dependency depth limit",
    );
}

fn with_memo_projection_leaf(package: TwbxBuilder) -> TwbxBuilder {
    let package = with_saved_query(
        package,
        "qMemoLeaf",
        projection_query(
            &["Lots"],
            "    Alias =\"Total\"\n    Expression =\"Sum(Lots.LotID)\"",
        ),
    );
    with_saved_query(
        package,
        "qMemoLeafUse",
        projection_query(&["qMemoLeaf"], "    Expression =\"qMemoLeaf.Total\""),
    )
}

#[test]
fn form_source_proves_a_diamond_chain_within_a_linear_step_bound() {
    let form = include_str!(
        "../../testkit/fixtures/access/synthetic7/template/database/objects/formM0.txt"
    )
    .replace("RecordSource =\"Parts\"", "RecordSource =\"qLots\"")
    .replace("ControlSource =\"PartID\"", "ControlSource =\"LotID\"");
    for levels in [24, 20] {
        let package = with_memo_projection_leaf(fixture("synthetic7"));
        let (package, top) =
            with_query_chain(package, "qDiamond", levels - 2, "qMemoLeafUse", true);
        let inventory = inventory(
            package
                .replace_file("template/database/objects/formM0.txt", form.as_bytes())
                .replace_file(
                    "template/database/objects/queryqLots.txt",
                    select_design(&[&top]),
                ),
        );
        let read_steps = inventory.budget_used.steps;
        // The form name reservations and host projection add fixed work unrelated to the chain.
        let max_steps = read_steps + 250_000 + 2_048 * (levels as u64 + 1);
        let limits = Limits {
            max_steps,
            ..Limits::default()
        };
        let input = assemble_with_limits(&inventory, &sources(), &["M0"], &limits).unwrap_or_else(
            |error| panic!("{levels} dependency levels exceed {max_steps} steps ({read_steps} to read): {error}"),
        );
        assert!(input.forms.iter().any(|form| {
            form.record_source
                .as_ref()
                .is_some_and(|record| record.read == "query:qLots")
        }));
        println!(
            "{levels} dependency levels admitted within {max_steps} steps ({read_steps} to read)"
        );
    }
}

#[test]
fn form_source_refuses_depth_beyond_a_shared_dependency() {
    let package = with_memo_projection_leaf(fixture("synthetic7"));
    let shared = "qMemoLeafUse";
    let (package, deep) = with_query_chain(package, "qDepth", 30, shared, false);
    let inventory = inventory(package.replace_file(
        "template/database/objects/queryqLots.txt",
        select_design(&[shared, &deep]),
    ));
    source_refusal(
        &inventory,
        "F3",
        "qLots",
        "external source: query dependency depth limit",
    );
}

const OUTPUT_METADATA: &str = "\
Begin
    Begin
        dbText \"Name\" =\"LotID\"
        dbLong \"AggregateType\" =\"-1\"
        dbLong \"ColumnOrder\" =\"0\"
        dbBinary \"GUID\" = Begin
            0x00112233445566778899aabbccddeeff
        End
    End
End
";
const DESIGNER_RECTANGLE: &str = "\
Begin
    State =0
    Left =0
    Top =0
    Right =100
    Bottom =50
    ColumnsShown =539
    Begin
        Left =1
        Top =2
        Right =20
        Bottom =15
        Name =\"Lots\"
    End
End
";

fn lots_with_metadata(metadata: &str) -> Inventory {
    let (design, _) = LOTS_QUERY.split_once("\nBegin\n    Begin\n").unwrap();
    lots_query(format!("{design}\n{metadata}"))
}

#[test]
fn form_source_admits_output_metadata() {
    assemble(&lots_with_metadata(OUTPUT_METADATA), &sources(), &["F3"])
        .expect("the output metadata does not change the source");
}

#[test]
fn form_source_admits_designer_rectangle() {
    assemble(&lots_with_metadata(DESIGNER_RECTANGLE), &sources(), &["F3"])
        .expect("the designer rectangle does not change the source");
}

#[test]
fn form_source_refuses_extra_or_nested_metadata_properties() {
    for metadata in [
        OUTPUT_METADATA.replace(
            "        dbLong \"ColumnOrder\"",
            "        Extra =1\n        dbLong \"ColumnOrder\"",
        ),
        DESIGNER_RECTANGLE.replace("    ColumnsShown", "    Extra =1\n    ColumnsShown"),
        OUTPUT_METADATA.replace(
            "            0x00112233445566778899aabbccddeeff",
            "            Extra =1",
        ),
    ] {
        source_refusal(
            &lots_with_metadata(&metadata),
            "F3",
            "qLots",
            "external source",
        );
    }
}

#[test]
fn form_source_checks_references_and_external_properties_in_metadata() {
    for (metadata, reason) in [
        (
            OUTPUT_METADATA.replace("=\"LotID\"", "=\"Forms!F1!FindPart\""),
            "form reference did not become a page filter",
        ),
        (
            DESIGNER_RECTANGLE.replace(
                "        Name",
                "        SourceDatabase =\"other.accdb\"\n        Name",
            ),
            "external source",
        ),
    ] {
        source_refusal(&lots_with_metadata(&metadata), "F3", "qLots", reason);
    }
}

#[test]
fn form_source_admits_stock_design_and_a_mapped_page_filter() {
    let filtered = format!("Where =\"[Lots].[LotID] = Forms!F1!FindPart\"\n{LOTS_QUERY}");
    for (text, expected_filter) in [(LOTS_QUERY, false), (&filtered, true)] {
        let input = assemble(&lots_query(text), &sources(), &["F3"]).unwrap();
        let filter = input
            .forms
            .iter()
            .find(|form| form.source.as_str() == "form:F3")
            .unwrap()
            .record_source
            .as_ref()
            .unwrap()
            .filter
            .as_ref();
        assert_eq!(filter.is_some(), expected_filter);
        if let Some(filter) = filter {
            assert_eq!(filter.terms[0].field, "LotID");
        }
    }
}

fn lots_criterion(predicate: &str) -> Inventory {
    let quoted = predicate.replace('"', "\\\"");
    let inventory = lots_query(format!("Where =\"{quoted}\"\n{LOTS_QUERY}"));
    let filter = inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|query| query.name.as_str() == "qLots")
        .and_then(|query| query.design.as_ref())
        .and_then(|design| design.filter.as_ref());
    assert_eq!(filter.map(|filter| filter.as_str()), Some(predicate));
    inventory
}

fn find_part_inline_sql(sql: &str) -> String {
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        &sql.replace('"', "\\\""),
    );
    assert_ne!(form, F1);
    form
}

const DOMAIN_CALL_REASON: &str = "whose table and criteria are text the tool does not read";
const EVAL_CALL_REASON: &str = "whose argument is text the tool does not read";

fn text_call_refusal(
    inventory: &Inventory,
    form: &str,
    site: &str,
    name: &str,
    context: &str,
    reason: &str,
) {
    source_refusal(
        inventory,
        form,
        site,
        &format!("calls {name:?} in {context}, {reason}"),
    );
}

#[test]
fn form_source_text_calls_refuse_lookup_and_eval_in_a_saved_design() {
    for (name, expression, reason) in [
        (
            "DLookUp",
            r#"DLookUp("LotID","Lots","LotID=Forms!F1!FindPart")"#,
            DOMAIN_CALL_REASON,
        ),
        ("Eval", r#"Eval("Forms!F1!FindPart")"#, EVAL_CALL_REASON),
    ] {
        let inventory = lots_criterion(&format!("Lots.LotID > {expression}"));
        text_call_refusal(
            &inventory,
            "F3",
            "qLots",
            name,
            "criterion of qLots",
            reason,
        );
    }
}

#[test]
fn form_source_text_calls_name_the_child_query_and_clause() {
    let package = with_saved_query(
        fixture("synthetic7"),
        "qDomainChild",
        format!(
            "Where =\"DCount('*', 'Lots') > 0\"\n{}",
            select_design(&["Lots"])
        ),
    );
    let inventory = inventory(package.replace_file(
        "template/database/objects/queryqLots.txt",
        select_design(&["qDomainChild"]),
    ));
    text_call_refusal(
        &inventory,
        "F3",
        "qLots",
        "DCount",
        "criterion of qDomainChild",
        DOMAIN_CALL_REASON,
    );
}

#[test]
fn form_source_text_calls_refuse_eval_and_lookup_in_saved_sql() {
    for (name, expression, reason) in [
        ("Eval", r#"Eval("Forms!F1!FindPart")"#, EVAL_CALL_REASON),
        (
            "DLookUp",
            r#"DLookUp("LotID","Lots","LotID=Forms!F1!FindPart")"#,
            DOMAIN_CALL_REASON,
        ),
    ] {
        let sql = format!("SELECT LotID FROM Lots WHERE LotID > {expression};");
        let inventory = lots_query(format!("SQL =\"{}\"\n", sql.replace('"', "\\\"")));
        text_call_refusal(
            &inventory,
            "F3",
            "qLots",
            name,
            "criterion of qLots",
            reason,
        );
    }
}

#[test]
fn form_source_text_calls_refuse_lookup_and_eval_in_inline_sql() {
    for (name, expression, reason) in [
        (
            "DLookUp",
            r#"DLookUp("PartID","Parts","PartID=Forms!F1!FindPart")"#,
            DOMAIN_CALL_REASON,
        ),
        ("Eval", r#"Eval("Forms!F1!FindPart")"#, EVAL_CALL_REASON),
    ] {
        let form = find_part_inline_sql(&format!(
            "SELECT PartID, PartName FROM Parts WHERE PartID > {expression};"
        ));
        let inventory = inventory(
            fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form),
        );
        text_call_refusal(
            &inventory,
            "F1",
            "FindPart",
            name,
            "criterion of inline row source",
            reason,
        );
    }
}

#[test]
fn form_source_text_calls_refuse_a_domain_that_names_a_linked_input() {
    let package = with_linked_input(fixture("synthetic7"), "LinkedLots").replace_file(
        "template/database/objects/queryqLots.txt",
        format!("Where =\"DCount('*', 'LinkedLots') > 0\"\n{LOTS_QUERY}"),
    );
    let inventory = inventory(package);
    assert!(inventory.linked_tables.iter().any(|entry| {
        entry
            .as_read()
            .is_some_and(|table| table.name.as_str() == "LinkedLots")
    }));
    text_call_refusal(
        &inventory,
        "F3",
        "qLots",
        "DCount",
        "criterion of qLots",
        DOMAIN_CALL_REASON,
    );
}

#[test]
fn form_source_text_calls_refuse_lower_case() {
    for (name, expression, reason) in [
        ("dvarp", "dvarp ('LotID', 'Lots') > 0", DOMAIN_CALL_REASON),
        ("eval", r#"eval("Forms!F1!FindPart") > 0"#, EVAL_CALL_REASON),
    ] {
        let inventory = lots_criterion(expression);
        text_call_refusal(
            &inventory,
            "F3",
            "qLots",
            name,
            "criterion of qLots",
            reason,
        );
    }
}

#[test]
fn form_source_text_calls_do_not_refuse_plain_text_with_a_form_reference() {
    let inventory = lots_criterion(r#""Forms!F1!FindPart" <> 'Eval(1)'"#);
    assemble(&inventory, &sources(), &["F3"]).unwrap();
}

#[test]
fn form_source_text_calls_refuse_eval_in_sql_even_with_a_saved_design() {
    let inventory =
        lots_with_engine_sql(r#"SELECT LotID FROM Lots WHERE LotID = Eval("Forms!F1!FindPart");"#);
    text_call_refusal(&inventory, "F3", "qLots", "Eval", "qLots", EVAL_CALL_REASON);
}

#[test]
fn form_source_refuses_linked_input_before_a_call_with_or_without_engine_sql() {
    let package = with_linked_input(fixture("synthetic7"), "LinkedLots").replace_file(
        "template/database/objects/queryqLots.txt",
        format!(
            "Where =\"DLookUp('LotID', 'Lots') > 0\"\n{}",
            select_design(&["LinkedLots"])
        ),
    );
    let design = inventory(package);
    let merged = with_lots_engine_sql(
        design.clone(),
        "SELECT LotID FROM LinkedLots WHERE DLookUp('LotID', 'Lots') > 0;",
    );
    let refusal = |inventory: &Inventory| {
        let Err(AssemblyError::Unsupported(message)) = assemble(inventory, &sources(), &["F3"])
        else {
            panic!("expected ACC0608 for a linked input");
        };
        message
    };
    let reason = refusal(&design);
    assert_eq!(
        reason,
        refusal(&merged),
        "a linked input must be refused before a text call",
    );
    assert!(
        reason.starts_with("ACC0608") && reason.contains("linked input \"LinkedLots\""),
        "{reason}"
    );
}

fn runtime_filter_query(reference: &str) -> Inventory {
    lots_criterion(&format!("[Lots].[LotID] = {reference}"))
}

fn runtime_page_filter(reference: &str) -> PageFilter {
    assemble(&runtime_filter_query(reference), &sources(), &["F3"])
        .unwrap()
        .forms
        .into_iter()
        .find(|form| form.source.as_str() == "form:F3")
        .unwrap()
        .record_source
        .unwrap()
        .filter
        .unwrap_or_else(|| panic!("the query must not be admitted without a page filter"))
}

fn runtime_reference_refusal(reference: &str) {
    source_refusal(
        &runtime_filter_query(reference),
        "F3",
        "qLots",
        "form reference did not become a page filter",
    );
}

#[test]
fn form_source_runtime_reference_bang() {
    let filter = runtime_page_filter("Forms!F1!FindPart");
    let [term] = filter.terms.as_slice() else {
        panic!("one page filter term expected");
    };
    assert_eq!(term.field, "LotID");
    assert!(
        matches!(&term.equals, ValueRef::Control { control, through: None, .. }
        if control == "FindPart")
    );
}

#[test]
fn form_source_runtime_reference_bracketed() {
    assert_eq!(
        runtime_page_filter("[fOrMs]![F1]![FindPart]"),
        runtime_page_filter("Forms!F1!FindPart")
    );
}

#[test]
fn form_source_runtime_reference_collection_call() {
    runtime_reference_refusal(r#"Forms("F1")!FindPart"#);
}

#[test]
fn form_source_runtime_reference_bang_and_dot() {
    assert_eq!(
        runtime_page_filter("Forms!F1.FindPart"),
        runtime_page_filter("Forms!F1!FindPart")
    );
}

#[test]
fn form_source_runtime_reference_dotted() {
    assert_eq!(
        runtime_page_filter("Forms . F1 . FindPart"),
        runtime_page_filter("Forms!F1!FindPart")
    );
}

#[test]
fn form_source_runtime_reference_screen() {
    runtime_reference_refusal("Screen.ActiveControl");
}

#[test]
fn form_source_runtime_reference_bracketed_screen() {
    runtime_reference_refusal("[Screen].ActiveForm!FindPart");
}

#[test]
fn form_source_runtime_reference_reports() {
    runtime_reference_refusal("Reports!R!C");
}

#[test]
fn form_source_runtime_reference_tempvars() {
    runtime_reference_refusal("TempVars!X");
}

const UNRESOLVED_NAME: &str = "unresolved name";

#[test]
fn form_source_reads_dollar_calls_and_local_bang_fields() {
    let inventory = lots_criterion("Trim$([Lots]![Received] & \" \" & Lots!LotID) <> ''");
    assemble(&inventory, &sources(), &["F3"]).unwrap();
}

#[test]
fn form_source_refuses_an_absent_bang_field() {
    source_refusal(
        &lots_criterion("[Lots]![Absent] = 1"),
        "F3",
        "qLots",
        "unresolved name \"[Lots]![Absent]\" in criterion of qLots",
    );
}

#[test]
fn form_source_refuses_an_unmapped_bang_reference_in_a_call() {
    source_refusal(
        &lots_criterion("Trim$(Forms!F1!FindPart) <> ''"),
        "F3",
        "qLots",
        "form reference did not become a page filter",
    );
}

fn projection_query(inputs: &[&str], columns: &str) -> String {
    let inputs: String = inputs
        .iter()
        .map(|name| format!("    Name =\"{name}\"\n"))
        .collect();
    format!(
        "Operation =1\nOption =0\nBegin InputTables\n{inputs}End\n\
         Begin OutputColumns\n{columns}\nEnd\n"
    )
}

fn proof_projection(
    inputs: &[&str],
    expression: &str,
    children: &[(&str, &str)],
) -> (Inventory, Sources) {
    let root = projection_query(inputs, &format!("    Expression =\"{expression}\""));
    let mut package =
        fixture("synthetic7").replace_file("template/database/objects/queryqLots.txt", root);
    for (name, body) in children {
        package = with_saved_query(package, name, *body);
    }
    let inventory = inventory(package);
    for (name, _) in children {
        assert!(
            inventory
                .queries
                .iter()
                .filter_map(|q| q.as_read())
                .any(|q| q.name.as_str() == *name),
            "missing test query {name}"
        );
    }
    (inventory, sources())
}

fn proof_projection_refuses(inventory: &Inventory, sources: &Sources, reason: &str) {
    match assemble(inventory, sources, &["F3"]) {
        Err(AssemblyError::Unsupported(message)) => {
            assert!(
                message.starts_with("ACC0608") && message.contains(reason),
                "{message}"
            );
        }
        result => panic!(
            "expected {reason:?} to be refused; admitted={}",
            result.is_ok()
        ),
    }
}

#[test]
fn form_source_proves_outputs_of_a_child_without_recorded_columns() {
    for (expression, columns) in [
        (
            "qProofChild.Total",
            "    Alias =\"Total\"\n    Expression =\"Sum(Lots.LotID)\"",
        ),
        ("qProofChild.LotID", "    Expression =\"Lots.LotID\""),
        ("qProofChild.LotID", "    Expression =\"Lots.*\""),
    ] {
        let child = projection_query(&["Lots"], columns);
        let (inventory, sources) =
            proof_projection(&["qProofChild"], expression, &[("qProofChild", &child)]);
        let input = assemble(&inventory, &sources, &["F3"]).unwrap();
        assert!(
            !input
                .entities
                .iter()
                .any(|entity| entity.id == "query:qProofChild")
        );
    }
}

#[test]
fn form_source_refuses_a_field_the_child_does_not_project() {
    let child = projection_query(&["Lots"], "    Expression =\"Lots.Received\"");
    let (inventory, sources) = proof_projection(
        &["qProofChild"],
        "qProofChild.LotID",
        &[("qProofChild", &child)],
    );
    proof_projection_refuses(
        &inventory,
        &sources,
        "unresolved name \"qProofChild.LotID\" in field of qLots",
    );
}

#[test]
fn form_source_refuses_a_wildcard_of_an_input_with_unknown_columns() {
    let child = projection_query(&["qProofUnknown"], "    Expression =\"qProofUnknown.*\"");
    let (inventory, sources) = proof_projection(
        &["qProofChild"],
        "qProofChild.LotID",
        &[
            ("qProofChild", &child),
            ("qProofUnknown", "SQL =\"SELECT LotID FROM Lots;\"\n"),
        ],
    );
    proof_projection_refuses(
        &inventory,
        &sources,
        "unresolved name \"qProofChild.LotID\" in field of qLots",
    );
}

#[test]
fn form_source_refuses_a_name_carried_by_two_proven_inputs() {
    let child = projection_query(
        &["Lots"],
        "    Alias =\"LotID\"\n    Expression =\"Lots.Received\"",
    );
    let (inventory, sources) = proof_projection(
        &["qProofChild", "Lots"],
        "LotID",
        &[("qProofChild", &child)],
    );
    proof_projection_refuses(
        &inventory,
        &sources,
        "unresolved name \"LotID\" in field of qLots",
    );
}

#[test]
fn form_source_refuses_an_ambiguous_child_projection() {
    let child = projection_query(
        &["Lots"],
        "    Expression =\"Lots.*\"\n    Alias =\"LotID\"\n    Expression =\"Lots.Received\"",
    );
    let (inventory, sources) = proof_projection(
        &["qProofChild"],
        "qProofChild.LotID",
        &[("qProofChild", &child)],
    );
    proof_projection_refuses(
        &inventory,
        &sources,
        "unresolved name \"qProofChild.LotID\" in field of qLots",
    );
}

#[test]
fn form_source_refuses_an_unproved_child_even_with_an_output_alias() {
    let child = projection_query(
        &["Lots"],
        "    Alias =\"Total\"\n    Expression =\"Sum([Absent])\"",
    );
    let (inventory, sources) = proof_projection(
        &["qProofChild"],
        "qProofChild.Total",
        &[("qProofChild", &child)],
    );
    proof_projection_refuses(
        &inventory,
        &sources,
        "unresolved name \"[Absent]\" in field of qProofChild",
    );
}

#[test]
fn form_source_does_not_override_recorded_child_columns() {
    let child = projection_query(&["Lots"], "    Expression =\"Lots.LotID\"");
    let (inventory, mut engine) = proof_projection(
        &["qProofChild"],
        "qProofChild.LotID",
        &[("qProofChild", &child)],
    );
    engine.views.insert(
        "query:qProofChild".into(),
        sources().views.remove("query:qPartList").unwrap(),
    );
    proof_projection_refuses(
        &inventory,
        &engine,
        "unresolved name \"qProofChild.LotID\" in field of qLots",
    );
}

#[test]
fn form_source_names_bad_syntax_without_guessing_a_parameter() {
    source_refusal(
        &lots_criterion("Lots.LotID.. = 1"),
        "F3",
        "qLots",
        "unsupported expression syntax in criterion of qLots",
    );
}

#[test]
fn form_source_refuses_undeclared_criterion_parameter() {
    let inventory = lots_criterion("[Lots].[Received] > [Enter a date]");

    match assemble(&inventory, &sources(), &["F3"]) {
        Err(AssemblyError::Unsupported(message)) => {
            assert!(
                message.starts_with("ACC0608")
                    && message.contains("qLots")
                    && message.contains(
                        "unresolved name \"[Enter a date]\" in criterion of qLots; \
                         could not prove it as an input field or mapped filter",
                    )
                    && !message.contains("[Lots].[Received]"),
                "{message}"
            );
        }
        Err(error) => panic!("expected ACC0608, got {error:?}"),
        Ok(input) => {
            let record = input
                .forms
                .iter()
                .find(|form| form.source.as_str() == "form:F3")
                .and_then(|form| form.record_source.as_ref())
                .unwrap();
            panic!(
                "undeclared criterion parameter admitted: read={:?}, page_filter={}, write={:?}",
                record.read,
                record.filter.is_some(),
                record.write,
            );
        }
    }
}

#[test]
fn form_source_refuses_bare_undeclared_criterion_parameter() {
    source_refusal(
        &lots_criterion("LotID = Prompt"),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_unknown_qualified_criterion_field() {
    source_refusal(
        &lots_criterion("[Lots].[Nope] = 1"),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_unresolved_output_expression() {
    source_refusal(
        &lots_query(LOTS_QUERY.replacen(
            "Expression =\"Stages.StageName\"\nEnd",
            "Expression =\"Stages.StageName\"\n    Alias =\"Extra\"\n    Expression =\"[Nope] + Lots.LotID\"\nEnd",
            1,
        )),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_unresolved_having_expression() {
    source_refusal(
        &lots_query(format!("Having =\"[Nope] > 0\"\n{LOTS_QUERY}")),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_unresolved_order_expression() {
    source_refusal(
        &lots_query(LOTS_QUERY.replacen(
            "Begin OrderBy\n    Expression =\"Lots.LotID\"",
            "Begin OrderBy\n    Expression =\"Lots.Nope\"",
            1,
        )),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_ambiguous_unqualified_field() {
    source_refusal(
        &lots_criterion("[StageID] = 1"),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_alias_only_criterion_name() {
    let design = LOTS_QUERY.replacen(
        "Expression =\"Stages.StageName\"\nEnd",
        "Expression =\"Stages.StageName\"\n    Alias =\"LotKey\"\n    Expression =\"Lots.LotID\"\nEnd",
        1,
    );
    source_refusal(
        &lots_query(format!("Where =\"[LotKey] = 1\"\n{design}")),
        "F3",
        "qLots",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_refuses_undeclared_row_source_parameter() {
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        "SELECT PartID, PartName FROM Parts WHERE PartID = [Enter a part] ORDER BY PartName;",
    );
    assert_ne!(form, F1);
    source_refusal(
        &inventory(
            fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form),
        ),
        "F1",
        "FindPart",
        UNRESOLVED_NAME,
    );
}

#[test]
fn form_source_admits_proven_fields_and_ignores_literals() {
    assemble(
        &lots_criterion(
            "[Lots].[LotID] In (1, 2.5e-2) And [Received] Between #1/1/2001# And #2/1/2001# \
             And Not (StageName Like 'invented*') And PartID Is Not Null",
        ),
        &sources(),
        &["F3"],
    )
    .unwrap();
}

#[test]
fn form_source_omits_an_undeclared_call_from_a_saved_query() {
    let input = assemble(
        &lots_criterion("[Lots].[LotID] = MyVbaFn([LotID])"),
        &sources(),
        &["F3"],
    )
    .unwrap();
    assert!(
        input
            .entities
            .iter()
            .any(|entity| entity.source.as_str() == "query:qLots")
    );
    assert!(!serde_json::to_string(&input).unwrap().contains("MyVbaFn"));
}

fn with_vba_module(package: TwbxBuilder, body: &str) -> TwbxBuilder {
    package
        .file("template/database/objects/moduleFixtureCode.txt", body)
        .file(
            "template/database/objects/_rels/moduleFixtureCode.txt.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                              Target="properties/moduleFixtureCode_Metadata.xml"/>
            </Relationships>"#,
        )
        .file(
            "template/database/objects/properties/moduleFixtureCode_Metadata.xml",
            r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                <Type>Module</Type><Name>FixtureCode</Name>
            </AccessObject>"#,
        )
}

fn vba_lots_query(query: impl Into<Vec<u8>>, module: &str) -> Inventory {
    let package =
        fixture("synthetic7").replace_file("template/database/objects/queryqLots.txt", query);
    let inventory = inventory(with_vba_module(package, module));
    assert!(inventory.modules.iter().any(|entry| {
        entry
            .as_read()
            .is_some_and(|module| module.name.as_str() == "FixtureCode")
    }));
    inventory
}

#[test]
fn form_source_vba_refuses_a_declared_function_in_a_criterion_case_insensitively() {
    let inventory = vba_lots_query(
        format!("Where =\"Lots.LotID = getlot(Lots.LotID)\"\n{LOTS_QUERY}"),
        "Public Function GetLot(v)\nGetLot = v\nEnd Function\n",
    );
    source_refusal(
        &inventory,
        "F3",
        "qLots",
        "calls \"getlot\" in criterion of qLots, a function defined in the database's VBA; the app does not run VBA",
    );
}

#[test]
fn form_source_vba_refuses_a_declared_property_get_in_a_field() {
    let inventory = vba_lots_query(
        projection_query(&["Lots"], "    Expression =\"CurrentLot(Lots.LotID)\""),
        "Private Property _\n Get CurrentLot(v)\nCurrentLot = v\nEnd Property\n",
    );
    source_refusal(
        &inventory,
        "F3",
        "qLots",
        "calls \"CurrentLot\" in field of qLots, a function defined in the database's VBA; the app does not run VBA",
    );
}

#[test]
fn form_source_vba_refuses_declare_functions() {
    for declaration in [
        r#"Declare Function ImportedLot Lib "invented" () As Long"#,
        "Private Declare _\n PtrSafe Function ImportedLot Lib \"invented\" Alias \"ExternalLot\" () As Long",
    ] {
        let inventory = vba_lots_query(
            projection_query(&["Lots"], "    Expression =\"ImportedLot()\""),
            declaration,
        );
        source_refusal(
            &inventory,
            "F3",
            "qLots",
            "calls \"ImportedLot\" in field of qLots, a function defined in the database's VBA; the app does not run VBA",
        );
    }
}

#[test]
fn form_source_vba_refuses_a_declared_function_in_inline_sql() {
    let form = F1.replace(
        "SELECT PartID, PartName FROM Parts ORDER BY PartName;",
        "SELECT PartID, PartName FROM Parts WHERE PartID = ChoosePart(PartID);",
    );
    assert_ne!(form, F1);
    let package = fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form);
    let inventory = inventory(with_vba_module(
        package,
        "Function ChoosePart(v)\nChoosePart = v\nEnd Function\n",
    ));
    source_refusal(
        &inventory,
        "F1",
        "FindPart",
        "calls \"ChoosePart\" in criterion of inline row source, a function defined in the database's VBA; the app does not run VBA",
    );
}

#[test]
fn form_source_vba_does_not_refuse_a_builtin_with_no_module_declaration() {
    let inventory = vba_lots_query(
        format!("Where =\"Trim(Lots.LotID) <> ''\"\n{LOTS_QUERY}"),
        "Public Function AnotherLot(v)\nAnotherLot = v\nEnd Function\n",
    );
    assemble(&inventory, &sources(), &["F3"]).unwrap();
}

#[test]
fn form_source_vba_does_not_read_declarations_in_comments_or_strings() {
    let inventory = vba_lots_query(
        format!(
            "Where =\"Lots.LotID = CommentOnly(Lots.LotID) + StringOnly(Lots.LotID)\"\n{LOTS_QUERY}"
        ),
        "' Function CommentOnly(v)\nRem Property Get CommentOnly(v)\n\
         Sub DisplayText()\n  Debug.Print \"text: Function StringOnly(v)\"\nEnd Sub\n",
    );
    assemble(&inventory, &sources(), &["F3"]).unwrap();
}

#[test]
fn form_source_vba_refuses_a_pure_function_declared_in_a_module_too() {
    let inventory = vba_lots_query(
        projection_query(&["Lots"], "    Expression =\"PureLot(Lots.LotID)\""),
        "Function PureLot(v)\nPureLot = v + 1\nEnd Function\n",
    );
    source_refusal(
        &inventory,
        "F3",
        "qLots",
        "calls \"PureLot\" in field of qLots, a function defined in the database's VBA; the app does not run VBA",
    );
}

const ENGINE_FILTER_SQL: &str = "\
SELECT [Lots].[LotID], [Stages].[StageName] FROM [Lots] INNER JOIN [Stages] \
ON [Lots].[StageID] = [Stages].[StageID] \
WHERE ((([Lots].[LotID])=[Forms]![F1]![FindPart])) ORDER BY [Lots].[LotID];";

fn lots_with_engine_sql(sql: &str) -> Inventory {
    with_lots_engine_sql(lots_criterion("[Lots].[LotID] = Forms!F1!FindPart"), sql)
}

fn with_lots_engine_sql(mut inventory: Inventory, sql: &str) -> Inventory {
    let index = inventory
        .queries
        .iter()
        .position(|entry| {
            entry
                .as_read()
                .is_some_and(|query| query.name.as_str() == "qLots")
        })
        .unwrap();
    let InventoryEntry::Read(query) = &mut inventory.queries[index] else {
        panic!("expected a saved query design");
    };
    assert!(query.design.is_some() && query.sql.is_none());
    query.sql = Some(Budget::new(u64::MAX, u64::MAX).keep(sql).unwrap());
    query.sql_source = SqlSource::Engine;
    inventory
}

#[test]
fn form_source_names_the_design_criterion_with_engine_sql() {
    let inventory = with_lots_engine_sql(
        lots_criterion("DCount('*', 'Lots') > 0"),
        "SELECT LotID FROM Lots WHERE DCount('*', 'Lots') > 0;",
    );
    text_call_refusal(
        &inventory,
        "F3",
        "qLots",
        "DCount",
        "criterion of qLots",
        DOMAIN_CALL_REASON,
    );
}

#[test]
fn form_source_admits_engine_sql_repeating_the_mapped_filter() {
    let inventory = lots_with_engine_sql(ENGINE_FILTER_SQL);
    let input = assemble(&inventory, &sources(), &["F3"]).unwrap();
    let filter = input
        .forms
        .iter()
        .find(|form| form.source.as_str() == "form:F3")
        .and_then(|form| form.record_source.as_ref())
        .and_then(|record| record.filter.as_ref());
    assert_eq!(filter, Some(&runtime_page_filter("Forms!F1!FindPart")));
}

#[test]
fn form_source_refuses_unclosed_literals_in_recorded_sql() {
    for sql in [
        r#"SELECT LotID FROM Lots WHERE LotID = "DLookUp('LotID', 'Lots')"#,
        "SELECT LotID FROM Lots WHERE DLookUp('LotID', 'Lots') > 0 AND LotID = 'unfinished",
    ] {
        source_refusal(
            &lots_with_engine_sql(sql),
            "F3",
            "qLots",
            "unsupported expression syntax in SQL of qLots",
        );
    }
}

#[test]
fn form_source_refuses_runtime_references_in_engine_sql_beyond_the_mapped_filter() {
    for sql in [
        ENGINE_FILTER_SQL.replace("([Lots].[LotID])=", "([Lots].[PartID])="),
        ENGINE_FILTER_SQL.replace(
            "SELECT [Lots].[LotID]",
            "SELECT [Forms]![F1]![FindPart] AS Runtime, [Lots].[LotID]",
        ),
        ENGINE_FILTER_SQL.replace("ORDER BY [Lots].[LotID]", "ORDER BY TempVars!X"),
    ] {
        assert_ne!(sql, ENGINE_FILTER_SQL);
        source_refusal(
            &lots_with_engine_sql(&sql),
            "F3",
            "qLots",
            "form reference did not become a page filter",
        );
    }
}

#[test]
fn query_filter_resolves_the_qualified_column_to_its_output_alias() {
    let text = LOTS_QUERY.replacen(
        "    Expression =\"Lots.LotID\"",
        "    Alias =\"lotkey\"\n    Expression =\"Lots.LotID\"",
        1,
    );
    assert_ne!(text, LOTS_QUERY);
    let text = format!("Where =\"[lots].[lotid] = Forms!F1!FindPart\"\n{text}");
    let mut engine = sources();
    let ViewSource::Read { columns, .. } = engine.views.get_mut("query:qLots").unwrap() else {
        panic!("qLots is missing its engine columns");
    };
    columns
        .iter_mut()
        .find(|column| column.name == "LotID")
        .unwrap()
        .name = "LotKey".into();
    let input = assemble(&lots_query(text), &engine, &["F3"]).unwrap();
    let form = input
        .forms
        .iter()
        .find(|form| form.source.as_str() == "form:F3")
        .unwrap();
    let filter = form
        .record_source
        .as_ref()
        .unwrap()
        .filter
        .as_ref()
        .unwrap();
    assert_eq!(filter.terms[0].field, "LotKey");
}

#[test]
fn query_filter_refuses_the_wrong_qualifier_or_a_missing_output() {
    for field in ["[Stages].[LotID]", "[Lots].[Unprojected]"] {
        source_refusal(
            &lots_query(format!(
                "Where =\"{field} = Forms!F1!FindPart\"\n{LOTS_QUERY}"
            )),
            "F3",
            "qLots",
            "form reference did not become a page filter",
        );
    }
    let text = LOTS_QUERY.replacen(
        "    Expression =\"Lots.LotID\"",
        "    Alias =\"AbsentInEngine\"\n    Expression =\"Lots.LotID\"",
        1,
    );
    assert_ne!(text, LOTS_QUERY);
    source_refusal(
        &lots_query(format!(
            "Where =\"[Lots].[LotID] = Forms!F1!FindPart\"\n{text}"
        )),
        "F3",
        "qLots",
        "form reference did not become a page filter",
    );
}

fn assert_diagnostic(input: &DataAppInput, code: &str, object: &str, property: &str) {
    let count = input
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code.as_str() == code
                && diagnostic.message.contains(property)
                && (diagnostic.message.contains(object)
                    || diagnostic.node.as_ref().is_some_and(|node| {
                        node.segments().last().is_some_and(|name| name == object)
                    }))
        })
        .count();
    assert_eq!(count, 1, "expected one {code} for {object}.{property}");
}

fn changed_f4(old: &str, new: &str) -> DataAppInput {
    let design = F4.replacen(old, new, 1);
    assert_ne!(design, F4);
    let template = inventory(
        fixture("synthetic7").replace_file("template/database/objects/formF4.txt", design),
    );
    assemble(&template, &sources(), &["F4"]).unwrap()
}

#[test]
fn reports_a_table_field_default_that_is_not_literal() {
    const SCHEMA: &str = include_str!(
        "../../testkit/fixtures/access/synthetic7/template/database/objects/tableParts.xsd"
    );
    let part_code = "<xsd:element name=\"PartCode\" minOccurs=\"0\" od:jetType=\"text\" od:sqlSType=\"nvarchar\">\n<xsd:annotation>\n<xsd:appinfo>";
    let schema = SCHEMA.replacen(
        part_code,
        &format!("{part_code}\n<od:fieldProperty name=\"DefaultValue\" type=\"10\" value=\"Invented()\"/>"),
        1,
    );
    assert_ne!(schema, SCHEMA);
    let template = inventory(
        fixture("synthetic7").replace_file("template/database/objects/tableParts.xsd", schema),
    );
    let input = assemble(&template, &sources(), &["F1"]).unwrap();
    let part_code = input
        .entities
        .iter()
        .find(|entity| entity.source.as_str() == "table:Parts")
        .unwrap()
        .fields
        .iter()
        .find(|field| field.name == "PartCode")
        .unwrap();
    assert!(part_code.default.is_none());
    assert_diagnostic(&input, "ACC0606", "PartCode", "DefaultValue");
}

#[test]
fn reports_an_unsupported_type_for_a_skipped_engine_field() {
    let mut engine: serde_json::Value = serde_json::from_str(ENGINE).unwrap();
    let columns = engine["entities"]["table:Parts"]["columns"]
        .as_array_mut()
        .unwrap();
    columns
        .iter_mut()
        .find(|column| column["name"] == "PartCode")
        .unwrap()["type"] = 999.into();
    let engine = serde_json::from_value::<Sources>(engine)
        .unwrap()
        .with_package("synthetic7");
    assert!(!engine.table_types_from_engine["Parts"].contains_key("PartCode"));
    let input = assemble(&inventory(fixture("synthetic7")), &engine, &["F1"]).unwrap();
    assert_diagnostic(&input, "ACC0610", "PartCode", "type");
}

#[test]
fn reports_an_unknown_engine_entity_prefix() {
    let mut engine: serde_json::Value = serde_json::from_str(ENGINE).unwrap();
    engine["entities"]["invented:Detached"] = serde_json::json!({});
    let engine = serde_json::from_value::<Sources>(engine)
        .unwrap()
        .with_package("synthetic7");
    assert!(!engine.views.contains_key("invented:Detached"));
    let input = assemble(&inventory(fixture("synthetic7")), &engine, &["F1"]).unwrap();
    assert_diagnostic(&input, "ACC0610", "invented:Detached", "entities");
}

#[test]
fn reports_a_plain_control_source_without_a_field() {
    let input = changed_f4(
        "ControlSource =\"LinePrice\"",
        "ControlSource =\"InventedField\"",
    );
    let control = input.forms[0]
        .controls
        .iter()
        .find(|control| control.name == "UnitPrice")
        .unwrap();
    assert!(
        matches!(&control.kind, ControlKind::TextBox { binding: Binding::Field { name }, .. }
            if name == "InventedField")
    );
    assert_diagnostic(&input, "ACC0609", "UnitPrice", "ControlSource");
}

#[test]
fn reports_an_unresolved_colour_without_a_theme_index() {
    let input = changed_f4(
        "Name =\"UnitPrice\"",
        "Name =\"UnitPrice\"\nForeColor =16777216\nForeThemeColorIndex =\"invented\"",
    );
    let control = input.forms[0]
        .controls
        .iter()
        .find(|control| control.name == "UnitPrice")
        .unwrap();
    assert!(control.style.fore.is_none());
    assert_diagnostic(&input, "ACC0607", "UnitPrice", "ForeThemeColorIndex");
}

#[test]
fn reports_an_unparseable_decimal_places_setting() {
    let input = changed_f4("DecimalPlaces =0", "DecimalPlaces =\"invented\"");
    let control = input.forms[0]
        .controls
        .iter()
        .find(|control| control.name == "UnitPrice")
        .unwrap();
    assert!(
        matches!(&control.kind, ControlKind::TextBox { display, .. } if display.decimals.is_none())
    );
    assert_diagnostic(&input, "ACC0606", "UnitPrice", "DecimalPlaces");
}

#[test]
fn reports_the_font_size_and_weight_fallbacks() {
    let input = changed_f4(
        "Name =\"UnitPrice\"",
        "Name =\"UnitPrice\"\nFontSize =\"invented\"",
    );
    let font = input.forms[0]
        .controls
        .iter()
        .find(|control| control.name == "UnitPrice")
        .unwrap()
        .style
        .font
        .as_ref()
        .unwrap();
    assert_eq!((font.size, font.weight), (11, 400));
    for message in [
        "FontSize uses the base default 11.",
        "FontWeight uses the base default 400.",
    ] {
        assert_diagnostic(
            &input,
            codes::BASE_DEFAULT_USED.as_str(),
            "UnitPrice",
            message,
        );
    }
}

#[test]
fn refuses_two_designs_with_the_same_folded_name() {
    let inventory = inventory(
        fixture("synthetic7")
            .file("template/database/objects/formSecond.txt", F4)
            .file(
                "template/database/objects/_rels/formSecond.txt.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                                Target="properties/formSecond_Metadata.xml"/>
                </Relationships>"#,
            )
            .file(
                "template/database/objects/properties/formSecond_Metadata.xml",
                r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                  <Type>Form</Type><Name>f4</Name>
                </AccessObject>"#,
            ),
    );
    assert_eq!(
        inventory
            .forms
            .iter()
            .filter_map(|form| form.as_read())
            .filter(|form| form.name.as_str().eq_ignore_ascii_case("F4"))
            .count(),
        2
    );
    let Err(AssemblyError::Unsupported(message)) = assemble(&inventory, &sources(), &["F4"]) else {
        panic!("expected a refusal for the two folded form names");
    };
    assert!(
        message.contains("\"F4\"") && message.contains("\"f4\"") && message.contains("folded name"),
        "{message}"
    );
}

fn unit_price_in_section(section_kind: Option<&str>) -> DataAppInput {
    let budget = Budget::new(u64::MAX, u64::MAX);
    let mut inventory = inventory(fixture("synthetic7"));
    let mut entries = KeptList::default();
    for entry in &inventory.forms {
        let mut entry = entry.clone();
        if let InventoryEntry::Read(design) = &mut entry
            && design.name.as_str() == "F4"
        {
            if let Some(kind) = section_kind {
                let mut sections = KeptList::default();
                for section in &design.sections {
                    let mut section = section.clone();
                    if section.kind.as_str() == "Section" {
                        section.kind = budget.keep(kind).unwrap();
                    }
                    budget.push(&mut sections, section).unwrap();
                }
                design.sections = sections;
            } else {
                let mut controls = KeptList::default();
                for control in &design.controls {
                    let mut control = control.clone();
                    if control.name.as_str() == "UnitPrice" {
                        control.section = usize::MAX;
                    }
                    budget.push(&mut controls, control).unwrap();
                }
                design.controls = controls;
            }
        }
        budget.push(&mut entries, entry).unwrap();
    }
    inventory.forms = entries;
    assemble(&inventory, &sources(), &["F4"]).unwrap()
}

#[test]
fn reports_an_out_of_range_section_without_calling_it_print_only() {
    assert_diagnostic(
        &unit_price_in_section(None),
        "ACC0601",
        "UnitPrice",
        "out of range",
    );
}

#[test]
fn distinguishes_an_unknown_section_from_a_print_only_section() {
    for (kind, reason) in [
        ("InventedSection", "unknown section"),
        ("PageHeader", "print-only section"),
    ] {
        assert_diagnostic(
            &unit_price_in_section(Some(kind)),
            "ACC0601",
            "UnitPrice",
            reason,
        );
    }
}

#[test]
fn inherited_text_is_charged_for_each_form_control_that_copies_it() {
    let font = "invented-font".repeat(10_000);
    let design = F4.replacen(
        "\n            FontName =\"Aptos\"",
        &format!("\n            FontName =\"{font}\""),
        1,
    );
    let package =
        fixture("synthetic7").replace_file("template/database/objects/formF4.txt", design);
    let inventory = inventory(package);
    let engine = sources();
    let input = assemble(&inventory, &engine, &["F4"]).unwrap();
    let copies = input.forms[0]
        .controls
        .iter()
        .filter(|control| {
            control
                .style
                .font
                .as_ref()
                .is_some_and(|style| style.name == font)
        })
        .count();
    assert!(copies >= 3);

    let limits = Limits {
        max_kept_bytes: inventory.budget_used.bytes + (2 * font.len()) as u64,
        ..Limits::default()
    };
    assert!(matches!(
        assemble_with_limits(&inventory, &engine, &["F4"], &limits),
        Err(AssemblyError::Budget(Spent::Bytes { limit })) if limit == limits.max_kept_bytes
    ));

    let limits = Limits {
        max_steps: inventory.budget_used.steps,
        ..Limits::default()
    };
    assert!(matches!(
        assemble_with_limits(&inventory, &engine, &["F4"], &limits),
        Err(AssemblyError::Budget(Spent::Steps { limit })) if limit == limits.max_steps
    ));
}

#[test]
fn uses_the_exact_engine_match_only_for_an_untyped_inventory_field() {
    let inventory = inventory(fixture("synthetic7"));
    let mut engine = sources();
    engine
        .table_types_from_engine
        .get_mut("Parts")
        .unwrap()
        .insert("PartCode".into(), AccessType::LongInteger);
    let input = assemble(&inventory, &engine, &["F1"]).unwrap();
    let table = input
        .entities
        .iter()
        .find(|entity| entity.id == "table:Parts")
        .unwrap();
    let field = |name: &str| {
        table
            .fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
    };
    assert_eq!(field("PartNumber").access_type, AccessType::LargeNumber);
    assert!(field("PartNumber").exact);
    assert!(matches!(
        field("PartCode").access_type,
        AccessType::ShortText { .. }
    ));
    assert_eq!(table.key, ["PartID"]);

    let columns = engine.table_types_from_engine.get_mut("Parts").unwrap();
    let kind = columns.remove("PartNumber").unwrap();
    columns.insert("partnumber".into(), kind);
    let error = assemble(&inventory, &engine, &["F1"])
        .unwrap_err()
        .to_string();
    assert!(error.contains("no type for Parts.PartNumber"), "{error}");
}

#[test]
fn each_form_shape_has_a_complete_and_stable_input() {
    let inventory = inventory(fixture("synthetic7"));
    let sources = sources();
    for (host, expected_reachable) in [("F1", 5), ("F2", 4), ("F3", 3), ("F4", 1), ("F5", 1)] {
        let input = assemble(&inventory, &sources, &[host]).unwrap();
        assert_eq!(input.forms.len(), expected_reachable);
        for form in &input.forms {
            let original = inventory
                .forms
                .iter()
                .filter_map(|form| form.as_read())
                .find(|original| {
                    original
                        .name
                        .as_str()
                        .eq_ignore_ascii_case(form_name(form.source.as_str()))
                })
                .unwrap();
            let names: Vec<_> = original
                .controls
                .iter()
                .map(|control| control.name.as_str())
                .collect();
            let emitted: Vec<_> = form
                .controls
                .iter()
                .map(|control| control.name.as_str())
                .collect();
            assert_eq!(names, emitted);
            for control in &form.controls {
                if let ControlKind::Residue { item, .. } = &control.kind {
                    assert!(input.residue.iter().any(|residue| &residue.id == item));
                }
            }
        }
        let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("expected")
            .join(format!("forms_{}.json", host.to_ascii_lowercase()));
        let output = format!("{}\n", serde_json::to_string_pretty(&input).unwrap());
        if std::env::var_os("RFM_WRITE_FORM_GOLDENS").is_some_and(|value| value == "1") {
            fs::write(&expected, &output).unwrap();
        }
        assert_eq!(output, fs::read_to_string(expected).unwrap());
    }
    let first = assemble(&inventory, &sources, &["F1", "F3"]).unwrap();
    let second = assemble(&inventory, &sources, &["f3", "f1", "F3"]).unwrap();
    assert_eq!(
        serde_json::to_vec(&first).unwrap(),
        serde_json::to_vec(&second).unwrap()
    );
}

fn form_name(source: &str) -> &str {
    source.strip_prefix("form:").unwrap()
}

#[test]
fn a_datasheet_column_without_tab_index_sorts_before_an_explicit_index() {
    let omitted = F2.replace(
        "TabIndex =3\n                    Name =\"LineTotalBox\"",
        "Name =\"LineTotalBox\"",
    );
    assert_ne!(omitted, F2);
    let package =
        fixture("synthetic7").replace_file("template/database/objects/formF2.txt", omitted);
    let input = assemble(&inventory(package), &sources(), &["F2"]).unwrap();
    let sheet = input.forms.iter().find(|form| form.id == "f-2").unwrap();
    let column = |name| {
        sheet
            .controls
            .iter()
            .find(|control| control.name == name)
            .unwrap()
    };
    let late = column("LineTotalBox");
    let early = column("ReceivedBox");
    assert!(late.index > early.index);
    let mut columns = [early, late];
    columns.sort_by_key(|control| control.tab.as_ref().unwrap().index);
    assert_eq!(
        columns.map(|control| control.name.as_str()),
        ["LineTotalBox", "ReceivedBox"]
    );
    assert_eq!(early.tab.as_ref().unwrap().index, 1);
}

#[test]
fn a_datasheet_column_can_store_a_rank_without_being_a_tab_stop() {
    for (property, expected) in [("", 0), ("TabIndex =3\n                    ", 3)] {
        let design = F2.replace(
            "TabIndex =3\n                    Name =\"LineTotalBox\"",
            &format!("TabStop = NotDefault\n                    {property}Name =\"LineTotalBox\""),
        );
        assert_ne!(design, F2);
        let package =
            fixture("synthetic7").replace_file("template/database/objects/formF2.txt", design);
        let input = assemble(&inventory(package), &sources(), &["F2"]).unwrap();
        let column = input
            .forms
            .iter()
            .find(|form| form.id == "f-2")
            .and_then(|form| {
                form.controls
                    .iter()
                    .find(|control| control.name == "LineTotalBox")
            })
            .unwrap();
        assert!(column.tab.is_none());
        let ControlKind::TextBox {
            column: Some(column),
            ..
        } = &column.kind
        else {
            panic!("Expected a datasheet text box");
        };
        assert_eq!(column.tab_index, Some(expected));
        assert!(column.order.is_none());
    }
}

fn inventory_with_unprojected_order() -> Inventory {
    let query = STAGE_QUERY.replace(
        "Begin OrderBy\n    Expression =\"Stages.StageName\"",
        "Begin OrderBy\n    Expression =\"Stages.HiddenSort\"",
    );
    assert_ne!(query, STAGE_QUERY);
    let schema = include_str!(
        "../../testkit/fixtures/access/synthetic7/template/database/objects/tableStages.xsd"
    )
    .replace(
        "<xsd:element name=\"StageName\"",
        concat!(
            "<xsd:element name=\"HiddenSort\" minOccurs=\"0\" od:jetType=\"longinteger\" ",
            "od:sqlSType=\"int\" type=\"xsd:int\"/>\n<xsd:element name=\"StageName\"",
        ),
    );
    inventory(
        fixture("synthetic7")
            .replace_file("template/database/objects/queryqStageList.txt", query)
            .replace_file("template/database/objects/tableStages.xsd", schema),
    )
}

#[test]
fn a_saved_list_with_unprojected_order_gets_a_read_only_position_column() {
    let input = assemble(&inventory_with_unprojected_order(), &sources(), &["F3"]).unwrap();
    let entity = input
        .entities
        .iter()
        .find(|entity| entity.id == "query:qStageList")
        .unwrap();
    let order_field = entity.source_order.as_ref().unwrap();
    let position = entity.fields.last().unwrap();
    assert_eq!(&position.name, order_field);
    assert!(position.server_filled && position.exact);
    assert_eq!(position.access_type, AccessType::LargeNumber);
    assert!(!entity.fields.iter().any(|field| field.name == "HiddenSort"));
    let lists: Vec<_> = input
        .lists
        .iter()
        .filter_map(|list| match &list.source {
            ListSource::Entity {
                entity: read,
                order,
            } if read == &entity.id => Some(order),
            _ => None,
        })
        .collect();
    assert!(!lists.is_empty());
    for order in lists {
        assert_eq!(order.len(), 1);
        assert_eq!(&order[0].field, order_field);
        assert!(!order[0].descending);
    }
}

#[test]
fn refuses_a_saved_query_field_colliding_with_the_source_position_column() {
    let mut engine = sources();
    let ViewSource::Read { columns, .. } = engine.views.get_mut("query:qStageList").unwrap() else {
        panic!("Expected a read query");
    };
    let mut collision = columns[0].clone();
    collision.name = "Rfm_Source_Order".into();
    columns.push(collision);
    let error = assemble(&inventory_with_unprojected_order(), &engine, &["F3"]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("source-order column rfm_source_order collides with a query field")
    );
}

#[test]
fn uses_declared_order_write_targets_and_runtime_slots() {
    let input = assemble(&inventory(fixture("synthetic7")), &sources(), &["F1"]).unwrap();
    let form = |name: &str| input.forms.iter().find(|form| form.id == name).unwrap();
    let f3 = form("f-3");
    assert_eq!(f3.record_source.as_ref().unwrap().order[0].field, "LotID");
    let write = f3.record_source.as_ref().unwrap().write.as_ref().unwrap();
    assert_eq!(write.entity, "table:Lots");
    assert!(!write.fields.iter().any(|field| field == "StageName"));
    let f5 = form("f-5");
    assert_eq!(f5.view, FormView::Continuous);
    assert!(f5.record_source.as_ref().unwrap().write.is_none());
    assert!(f5.record_source.as_ref().unwrap().order[0].descending);
    let list = input
        .lists
        .iter()
        .find(|list| list.id.ends_with(".FindPart"))
        .unwrap();
    let ListSource::Entity { entity, order } = &list.source else {
        panic!("not an entity list");
    };
    assert_eq!(entity, "rowsource:F1.FindPart");
    assert_eq!(order[0].field, "PartName");
    assert_eq!(list.widths, [0, 1440]);
    assert!(list.limit_to_list);
    let click = input
        .slots
        .iter()
        .find(|slot| slot.id.ends_with(".LotNumber.OnClick"))
        .unwrap();
    assert_eq!(
        click.location.document.as_ref().unwrap().as_str(),
        "template/database/objects/formF2.txt"
    );
    assert!(
        matches!(&input.navigation[click.navigation.unwrap() as usize].steps[..],
        [NavStep::OpenForm { form, at: Some(at), data_mode: DataMode::Edit, window: WindowMode::Dialog }]
            if form == "f-3" && at.key == "LotID")
    );
    assert_eq!(
        input.assets.len(),
        1,
        "the image and button share one resource"
    );
    for code in [
        codes::EXPRESSION_NOT_ADMITTED,
        codes::MACRO_OFF_LIST,
        codes::WRITES_ON_READ_ONLY_SOURCE,
        codes::SUBFORM_NOT_LINKED,
        codes::BASE_DEFAULT_USED,
        codes::THEME_COLOUR_UNRESOLVED,
    ] {
        assert!(
            input
                .diagnostics
                .iter()
                .any(|reported| reported.code == code),
            "{code}"
        );
    }
}

#[test]
fn keeps_only_inline_row_source_sql_as_written_in_the_inventory() {
    let input = assemble(&inventory(fixture("synthetic7")), &sources(), &["F1"]).unwrap();
    let retained: Vec<_> = input
        .entities
        .iter()
        .filter_map(|entity| Some((entity.id.as_str(), entity.source_text.as_deref()?)))
        .collect();
    assert_eq!(
        retained,
        [(
            "rowsource:F1.FindPart",
            "SELECT PartID, PartName FROM Parts ORDER BY PartName; "
        )]
    );
}

#[test]
fn form_source_keeps_an_undeclared_call_in_the_whole_inline_select() {
    let sql =
        "SELECT PartID, PartName FROM Parts WHERE PartID <> MyVbaFn(PartID) ORDER BY PartName;";
    let form = find_part_inline_sql(sql);
    let inventory =
        inventory(fixture("synthetic7").replace_file("template/database/objects/formF1.txt", form));
    let input = assemble(&inventory, &sources(), &["F1"]).unwrap();
    let row_source = input
        .entities
        .iter()
        .find(|entity| entity.id.as_str() == "rowsource:F1.FindPart")
        .unwrap();
    assert_eq!(
        row_source.source_text.as_deref(),
        Some(format!("{sql} ").as_str())
    );
}

#[test]
fn decodes_written_combo_columns_without_changing_the_omitted_default() {
    let input = assemble(&inventory(fixture("synthetic7")), &sources(), &["F3"]).unwrap();
    let list = |name| input.lists.iter().find(|list| list.id == name).unwrap();
    let written = list("f-3.ListColumnTwo");
    assert_eq!((written.columns, written.bound_column), (2, 2));
    assert!(written.limit_to_list);
    let omitted = list("f-3.ListDefault");
    assert_eq!((omitted.columns, omitted.bound_column), (1, 1));
    assert!(!omitted.limit_to_list);
}

#[test]
fn attaches_the_aggregate_only_to_a_generator_added_column() {
    let inventory = inventory(fixture("synthetic7"));
    let mut engine = sources();
    let input = assemble(&inventory, &engine, &["F4"]).unwrap();
    let field = input
        .entities
        .iter()
        .find(|entity| entity.id == "query:qLotLines")
        .unwrap()
        .fields
        .iter()
        .find(|field| field.name == "rfm_sum_4")
        .unwrap();
    assert_eq!(field.access_type, AccessType::Currency);
    assert!(field.exact && matches!(field.computed, Some(FormExpr::Binary { .. })));
    assert!(input.forms[0].controls.iter().any(|control| {
        control.name == "LineTotal"
            && matches!(
                &control.kind,
                ControlKind::TextBox {
                    binding: Binding::Expression { expr: None, .. },
                    ..
                }
            )
    }));
    let ViewSource::Read { columns, .. } = engine.views.get_mut("query:qLotLines").unwrap() else {
        panic!("expected a read view");
    };
    columns
        .iter_mut()
        .find(|field| field.name == "rfm_sum_4")
        .unwrap()
        .generated_for_aggregate = false;
    let error = assemble(&inventory, &engine, &["F4"])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("control:F4/LotTotal") && error.contains("rfm_sum_4"),
        "{error}"
    );
}

#[test]
fn keeps_a_declined_control_in_residue_and_rejects_an_unshared_button_picture() {
    let web = F4.replacen(
        "Begin TextBox\n                    OverlapFlags",
        "Begin WebBrowser\n                    OverlapFlags",
        1,
    );
    assert_ne!(F4, web);
    let changed = fixture("synthetic7").replace_file("template/database/objects/formF4.txt", web);
    let input = assemble(&inventory(changed), &sources(), &["F4"]).unwrap();
    assert_eq!(input.residue.len(), 1);
    let residue = &input.residue[0];
    assert_eq!(residue.code, codes::REFUSED_CONTROL);
    assert!(
        input
            .slots
            .iter()
            .any(|slot| Some(&slot.id) == residue.slot.as_ref() && slot.event == "Render")
    );

    let embedded = fixture("synthetic7").replace_file(
        "template/database/objects/formF1.txt",
        F1.replace(
            "Begin CommandButton\n                    OverlapFlags =215\n                    PictureType =2",
            "Begin CommandButton\n                    OverlapFlags =215\n                    PictureType =0",
        ),
    );
    let error = assemble(&inventory(embedded), &sources(), &["F1"])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("control:F1/Help") && error.contains("not shared"),
        "{error}"
    );
}
