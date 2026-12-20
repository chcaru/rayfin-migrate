//! Structured connections are omitted; checks of retained text are advisory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
#![allow(clippy::disallowed_types, reason = "synthetic input and expectations")]

use std::io::Cursor;

use rfm_access::inventory::{ExternalSource, InventoryEntry, InventoryRead};
use rfm_access::{Limits, codes, read_inventory};
use rfm_ir::{DocumentPath, NodeId, Severity, SourceLocation};
use rfm_testkit::TwbxBuilder;
use rfm_testkit::access::{connection_package, fixture};

const QUERY_PART: &str = "template/database/objects/queryRemote.txt";
const FORM_PART: &str = "template/database/objects/formCrateCard.txt";
const FORM_NODE: &str = "form:CrateCard";
const QUERY_NODE: &str = "query:Remote";
const UNCHECKED: &str = "A statement in a block the reader does not read was not checked.";
const QUOTED_TYPE: &str = "The RowSourceTypeInt property was written in quotes.";
const INVALID_TYPE: &str = "The RowSourceTypeInt values are invalid or disagree.";
const UNDECIDED_TYPE: &str =
    "The row source type text or list does not establish how to read the row source.";
const PLANTED_QUERY: &str = concat!(
    "dbMemo \"SQL\" =\"SELECT 1 AS One\"\n",
    "dbMemo \"Connect\" =\"ODBC;DSN=Planted;UID=someone;PWD=PLANTED-SECRET-1\"\n",
    "Begin\nEnd\n",
);
const PLANTED_LINK: &str = r"\\host\share\PLANTED-SECRET-2.accdb";

fn read(builder: TwbxBuilder) -> InventoryRead {
    read_inventory(
        Cursor::new(builder.build()),
        "synthetic2.accdt",
        &Limits::default(),
    )
    .unwrap()
}

fn planted_connections(malformed: bool) -> TwbxBuilder {
    let mut query = PLANTED_QUERY.to_owned();
    if malformed {
        query.push_str("End\n");
    }
    connection_package(&query, PLANTED_LINK)
}

fn assert_no_secrets(result: &InventoryRead, needles: &[&str]) {
    let InventoryRead {
        package,
        template_format,
        inventory,
        coverage,
        diagnostics,
        ..
    } = result;
    let json = serde_json::to_string(&(package, template_format, inventory, coverage, diagnostics))
        .unwrap();
    let debug = format!("{result:?}");
    for &needle in needles {
        let escaped = serde_json::to_string(needle).unwrap();
        let escaped = escaped.trim_matches('"');
        for output in [&json, &debug] {
            assert!(!output.contains(needle) && !output.contains(escaped));
        }
    }
}

fn assert_undecided_warnings(result: &InventoryRead, part: &str, node: &str, messages: &[&str]) {
    let code = codes::EXTERNAL_SOURCE_UNDECIDED;
    let findings: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.code == code)
        .collect();
    assert_eq!(findings.len(), messages.len(), "{messages:?}");
    assert_eq!(
        result
            .diagnostic_counts_by_code
            .get(&code)
            .copied()
            .unwrap_or_default(),
        messages.len()
    );
    #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
    let location = SourceLocation::whole_document(DocumentPath::new(part).unwrap());
    for message in messages {
        let finding = findings.iter().find(|d| d.message == *message).unwrap();
        assert_eq!(finding.node.as_ref().map(NodeId::as_str), Some(node));
        assert_eq!(finding.location.as_ref(), Some(&location));
        assert_eq!(finding.severity, Severity::Warning);
    }
}

#[test]
fn original_connection_text_is_not_in_the_reader_result() {
    let result = read(fixture("synthetic2"));
    assert_no_secrets(&result, &["NoSuchSource", "linked.accdb", r"C:\synthetic"]);
}

#[test]
fn a_rewritten_query_retains_its_redacted_sql_and_escaped_characters() {
    const REDACTED: &str =
        "kind:access;digest:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let part = format!(
        concat!(
            r#"dbMemo "SQL" ="SELECT \"a\\b\"\015\012FROM Depot IN '{}';\015\012""#,
            "\nBegin\nEnd\n",
        ),
        REDACTED,
    );
    let result = read(connection_package(&part, REDACTED));
    let query = result.inventory.queries[0].as_read().unwrap();
    let expected = format!("SELECT \"a\\b\"\r\nFROM Depot IN '{REDACTED}';\r\n");
    assert_eq!(query.sql.as_deref(), Some(expected.as_str()));
}

#[test]
fn planted_connection_text_is_reduced_to_presence_flags() {
    let result = read(planted_connections(false));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "Remote")
        .unwrap();
    assert!(query.has_connection_string);
    assert_eq!(query.external_source, ExternalSource::External);
    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.code == codes::CONNECTION_ADVISORY)
    );
    let link = result
        .inventory
        .linked_tables
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|t| t.name == "Depot")
        .unwrap();
    assert!(link.has_data_source);
    assert_eq!(link.external_source, ExternalSource::External);
    assert_eq!(result.inventory.counts.reads_external_source, 2);
    assert_no_secrets(&result, &["PLANTED-SECRET"]);
}

#[test]
fn a_malformed_query_does_not_disclose_its_connection_text_in_a_diagnostic() {
    let result = read(planted_connections(true));
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNREADABLE_PART)
        .unwrap();
    assert_eq!(
        diagnostic
            .location
            .as_ref()
            .and_then(|location| location.document.as_ref().map(DocumentPath::as_str)),
        Some(QUERY_PART)
    );
    assert!(diagnostic.node.is_none());
    assert!(result.inventory.queries.iter().any(|entry| {
        matches!(entry, InventoryEntry::NotRead(object)
            if object.name.as_deref() == Some("Remote") && object.refused_by.code() == &codes::UNREADABLE_PART)
    }));
    assert_no_secrets(&result, &["PLANTED-SECRET"]);
}

#[test]
fn a_query_needing_engine_sql_is_not_local() {
    let result = read(fixture("synthetic4"));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "ParcelsPerCrate")
        .unwrap();
    assert_eq!(query.external_source, ExternalSource::Undecided);
    assert!(query.sql.is_none());
    assert_eq!(result.inventory.counts.external_source_undecided, 1);
    assert_eq!(
        result.diagnostic_counts_by_code[&codes::QUERY_NEEDS_ENGINE],
        1
    );
    assert!(
        !result
            .diagnostic_counts_by_code
            .contains_key(&codes::EXTERNAL_SOURCE_UNDECIDED)
    );
}

#[test]
fn a_query_needing_engine_sql_still_reports_an_unrelated_cause() {
    let result = read(fixture("synthetic2").replace_file(
        QUERY_PART,
        "Operation =1\ndbMemo \"connect\" =\"ODBC;PWD=CASE-SYNTHETIC-CREDENTIAL\"\n",
    ));
    assert_eq!(
        result.diagnostic_counts_by_code[&codes::QUERY_NEEDS_ENGINE],
        1
    );
    assert_undecided_warnings(
        &result,
        QUERY_PART,
        QUERY_NODE,
        &["The Connect property has noncanonical letter case."],
    );
    assert_no_secrets(&result, &["CASE-SYNTHETIC-CREDENTIAL"]);
}

#[test]
fn a_query_code_marker_does_not_hide_a_connection() {
    let result = read(fixture("synthetic2").replace_file(
        QUERY_PART,
        concat!(
            "dbMemo \"SQL\" =\"SELECT 1\"\n",
            "CodeBehindForm\n",
            "dbMemo \"Connect\" =\"ODBC;PWD=MARKER-SYNTHETIC-CREDENTIAL\"\n",
        ),
    ));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "Remote")
        .unwrap();
    assert_eq!(query.external_source, ExternalSource::External);
    assert!(query.has_connection_string);
    assert_eq!(result.coverage.text.code_lines, 0);
    assert_query_text_gap(&result, 2);
    assert_no_secrets(&result, &["MARKER-SYNTHETIC-CREDENTIAL"]);
}

#[test]
fn a_noncanonical_query_connection_is_unhandled_but_redacted() {
    let result = read(fixture("synthetic2").replace_file(
        QUERY_PART,
        concat!(
            "dbMemo \"SQL\" =\"SELECT 1\"\n",
            "dbMemo \"connect\" =\"ODBC;PWD=CASE-SYNTHETIC-CREDENTIAL\"\n",
        ),
    ));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "Remote")
        .unwrap();
    assert_eq!(query.external_source, ExternalSource::Undecided);
    assert!(!query.has_connection_string);
    assert_query_text_gap(&result, 2);
    assert_undecided_warnings(
        &result,
        QUERY_PART,
        QUERY_NODE,
        &["The Connect property has noncanonical letter case."],
    );
    assert_no_secrets(&result, &["CASE-SYNTHETIC-CREDENTIAL"]);
}

#[test]
fn a_noncanonical_sql_copy_makes_a_canonical_query_undecided() {
    let result = read(fixture("synthetic2").replace_file(
        QUERY_PART,
        concat!(
            "dbMemo \"Sql\" =\"SELECT * FROM T IN 'elsewhere.accdb'\"\n",
            "dbMemo \"SQL\" =\"SELECT 1\"\n",
        ),
    ));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "Remote")
        .unwrap();
    assert_eq!(query.external_source, ExternalSource::Undecided);
    assert_eq!(query.sql.as_deref(), Some("SELECT 1"));
    assert_query_text_gap(&result, 1);
    assert_undecided_warnings(
        &result,
        QUERY_PART,
        QUERY_NODE,
        &["The SQL property has noncanonical letter case."],
    );
}

#[test]
fn a_local_sql_copy_does_not_hide_an_earlier_external_statement() {
    let result = read(fixture("synthetic2").replace_file(
        QUERY_PART,
        concat!(
            "dbMemo \"SQL\" =\"SELECT * FROM T IN 'archive.accdb'\"\n",
            "dbMemo \"SQL\" =\"SELECT * FROM T\"\n",
        ),
    ));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "Remote")
        .unwrap();
    assert_eq!(query.external_source, ExternalSource::External);
    assert_eq!(query.sql.as_deref(), Some("SELECT * FROM T"));
    assert_query_text_gap(&result, 1);
}

#[test]
fn an_empty_connect_copy_does_not_hide_an_earlier_connection() {
    let result = read(fixture("synthetic2").replace_file(
        QUERY_PART,
        concat!(
            "dbMemo \"SQL\" =\"SELECT 1\"\n",
            "dbMemo \"Connect\" =\"ODBC;PWD=DUPLICATE-SYNTHETIC-CREDENTIAL\"\n",
            "dbMemo \"Connect\" =\"\"\n",
        ),
    ));
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "Remote")
        .unwrap();
    assert_eq!(query.external_source, ExternalSource::External);
    assert!(query.has_connection_string);
    assert_eq!(
        result.diagnostic_counts_by_code[&codes::QUERY_CONNECTION],
        1
    );
    assert_no_secrets(&result, &["DUPLICATE-SYNTHETIC-CREDENTIAL"]);
}

fn assert_query_text_gap(result: &InventoryRead, line: u32) {
    let location = result
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::UNHANDLED_TEXT)
        .filter_map(|d| d.location.as_ref())
        .find(|l| l.document.as_ref().map(DocumentPath::as_str) == Some(QUERY_PART))
        .unwrap();
    assert_eq!(location.line, line);
}

#[test]
fn record_sources_but_not_captions_can_flag_a_design_without_sections() {
    let result = read(
        fixture("synthetic4")
            .replace_file(
                "template/database/objects/formCrateCard.txt",
                "Begin Form\n RecordSource =\"SELECT * FROM Example IN 'SYNTHETIC-SOURCE.accdb'\"\nEnd\n",
            )
            .replace_file(
                "template/database/objects/reportCratesByKind.txt",
                "Begin Report\n Caption =\"UID=5\"\nEnd\n",
            ),
    );
    let form = result
        .inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|f| f.name == "CrateCard")
        .unwrap();
    let report = result
        .inventory
        .reports
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|r| r.design.name == "CratesByKind")
        .unwrap();
    assert_eq!(form.external_source, ExternalSource::External);
    assert_eq!(report.design.external_source, ExternalSource::Local);
    assert_eq!(
        form.record_source.as_deref(),
        Some("SELECT * FROM Example IN 'SYNTHETIC-SOURCE.accdb'")
    );
    assert_eq!(report.design.caption.as_deref(), Some("UID=5"));
    assert!(
        !result
            .diagnostic_counts_by_code
            .contains_key(&codes::CONNECTION_ADVISORY)
    );
}

#[test]
fn ordinary_text_and_value_lists_are_retained_without_flags_or_advisories() {
    let unchanged = [
        r#"Like "*in";"#,
        r#""Sign-in""#,
        r#"="Checked in""#,
        "Enter the date in 'dd/mm/yyyy' format",
        "[Enter region; use ALL=every region]",
    ];
    let properties: String = unchanged
        .iter()
        .map(|value| format!(" Mystery =\"{}\"\n", value.replace('"', "\\\"")))
        .collect();
    let form = format!(
        "Begin Form\n{properties} Begin\n  Begin Section\n   Name =\"Detail\"\n   Begin\n    Begin ComboBox\n     Name =\"Choice\"\n     RowSourceType =\"Value List\"\n     RowSourceTypeInt =1\n     RowSource =\"In 'transit';Delivered\"\n    End\n   End\n  End\n End\nEnd\n"
    );
    let sql = r#"SELECT * FROM T WHERE [Status]="Checked in";"#;
    let builder = fixture("synthetic4")
        .replace_file("template/database/objects/formCrateCard.txt", form)
        .replace_file(
            "template/database/objects/queryParcelsPerCrate.txt",
            format!("dbMemo \"SQL\" =\"{}\"\n", sql.replace('"', "\\\"")),
        );
    let result = read(builder);
    let form = result
        .inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|f| f.name == "CrateCard")
        .unwrap();
    let query = result
        .inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|q| q.name == "ParcelsPerCrate")
        .unwrap();
    assert_eq!(query.sql.as_deref(), Some(sql));
    assert_eq!(query.external_source, ExternalSource::Local);
    assert_eq!(form.external_source, ExternalSource::Local);
    assert_eq!(
        form.properties
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>(),
        unchanged
    );
    assert_eq!(
        form.controls[0].row_source.as_deref(),
        Some("In 'transit';Delivered")
    );
    assert!(
        !result
            .diagnostic_counts_by_code
            .contains_key(&codes::CONNECTION_ADVISORY)
    );
    assert!(
        !result
            .diagnostic_counts_by_code
            .contains_key(&codes::EXTERNAL_SOURCE_UNDECIDED)
    );
}

#[test]
fn an_undecided_statement_blocks_even_without_a_certain_external_source() {
    use rfm_access::inventory::EventHandler;

    let result = read(fixture("synthetic4").replace_file(
        FORM_PART,
        concat!(
            "Begin Form\n RecordSource =\"SELECT * FROM U WHERE X='unclosed\"\n",
            " RecordSource =\"SELECT * FROM T WHERE X='unfinished\"\n",
            " Begin\n  Begin Section\n   Name =\"Detail\"\n",
            "   OnClick =\"ODBC;DSN=Invented;UID=nobody;PWD=INVENTED-EVENT\"\n",
            "  End\n End\nEnd\n",
        ),
    ));
    let form = result
        .inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|f| f.name == "CrateCard")
        .unwrap();
    assert_eq!(form.external_source, ExternalSource::Undecided);
    assert_eq!(result.inventory.counts.reads_external_source, 0);
    assert_eq!(
        form.record_source.as_deref(),
        Some("SELECT * FROM T WHERE X='unfinished")
    );
    assert!(
        matches!(&form.events[0].handler, EventHandler::Macro { name }
        if name.as_str() == "ODBC;DSN=Invented;UID=nobody;PWD=INVENTED-EVENT")
    );
    assert_undecided_warnings(
        &result,
        FORM_PART,
        FORM_NODE,
        &["Whether this statement reads an external source was not decided (record source)."],
    );
    assert_eq!(
        result.diagnostic_counts_by_code[&codes::CONNECTION_ADVISORY],
        1
    );
    assert!(result.diagnostics.iter().any(|d| {
        d.code == codes::CONNECTION_ADVISORY
            && d.message == "This value may hold a connection or a credential (event macro name)."
    }));
}

#[test]
fn ambiguous_sql_and_row_source_keep_their_fixed_statement_labels() {
    let text = "SELECT * FROM T WHERE X='unfinished";
    let query = read(
        fixture("synthetic2").replace_file(QUERY_PART, format!("dbMemo \"SQL\" =\"{text}\"\n")),
    );
    assert_undecided_warnings(
        &query,
        QUERY_PART,
        QUERY_NODE,
        &["Whether this statement reads an external source was not decided (SQL)."],
    );
    let row_source = format!("RowSource =\"{text}\"\n");
    let form = read_source_controls("", &[("Chart", &row_source)]);
    assert_undecided_warnings(
        &form,
        FORM_PART,
        FORM_NODE,
        &["Whether this statement reads an external source was not decided (row source)."],
    );
}

#[test]
fn a_chart_row_source_is_checked_only_when_it_can_be_a_statement() {
    use ExternalSource::{External, Local, Undecided};

    type Property = (&'static str, &'static str);

    let sql = r"SELECT X FROM T IN 'C:\a.accdb'";
    let text = sql.replace('\\', "\\\\");
    let cases: &[(&[Property], ExternalSource)] = &[
        (&[], External),
        (&[("RowSourceType", "Table/Query")], External),
        (&[("RowSourceType", "Value List")], External),
        (&[("RowSourceType", "Field List")], External),
        (
            &[("RowSourceType", "Value List"), ("RowSourceTypeInt", "1")],
            Local,
        ),
        (
            &[("RowSourceType", "value list"), ("RowSourceTypeInt", "1")],
            Local,
        ),
        (&[("RowSourceType", "TABLE/QUERY")], External),
        (&[("RowSourceType", "")], Undecided),
        (&[("RowSourceType", "Value List ")], Undecided),
        (&[("RowSourceType", "RowCallback")], Undecided),
        (&[("RowSourceTypeInt", "1")], Undecided),
        (
            &[("RowSourceTypeInt", "1"), ("RowSourceType", "Table/Query")],
            Undecided,
        ),
        (
            &[("RowSourceTypeInt", "10"), ("RowSourceType", "Value List")],
            External,
        ),
        (
            &[("RowSourceTypeInt", "0"), ("RowSourceType", "Value List")],
            External,
        ),
        (
            &[("RowSourceTypeInt", "4"), ("RowSourceType", "RowCallback")],
            Undecided,
        ),
        (
            &[("RowSourceTypeInt", "01"), ("RowSourceType", "Value List")],
            Undecided,
        ),
        (
            &[("RowSourceTypeInt", "1 "), ("RowSourceType", "Value List")],
            Local,
        ),
        (
            &[
                ("RowSourceTypeInt", "\"1 \""),
                ("RowSourceType", "Value List"),
            ],
            Undecided,
        ),
        (
            &[
                ("RowSourceTypeInt", "1"),
                ("RowSourceTypeInt", "10"),
                ("RowSourceType", "Value List"),
            ],
            Undecided,
        ),
        (
            &[("RowSourceTypeInt", "0"), ("RowSourceTypeInt", "10")],
            Undecided,
        ),
        (
            &[
                ("RowSourceTypeInt", "1"),
                ("RowSourceTypeInt", "1"),
                ("RowSourceType", "Value List"),
            ],
            Local,
        ),
        (
            &[
                ("ROWSOURCETYPEINT", "1"),
                ("RowSourceTypeInt", "1"),
                ("RowSourceType", "Value List"),
            ],
            Undecided,
        ),
        (
            &[
                ("RowSourceType", "Value List"),
                ("RowSourceType", "Table/Query"),
            ],
            External,
        ),
        (
            &[
                ("RowSourceTypeInt", "1"),
                ("RowSourceType", "Table/Query"),
                ("RowSourceType", "Value List"),
            ],
            Undecided,
        ),
        (
            &[
                ("RowSourceTypeInt", "1"),
                ("RowSourceType", "Value List"),
                ("RowSourceType", "Field List"),
            ],
            Undecided,
        ),
        (
            &[
                ("RowSourceType", "Table/Query"),
                ("RowSourceType", "TABLE/QUERY"),
            ],
            External,
        ),
        (
            &[
                ("RowSourceTypeInt", "1"),
                ("RowSourceType", "Value List"),
                ("ROWSOURCETYPE", "Table/Query"),
            ],
            Undecided,
        ),
        (&[("ROWSOURCETYPE", "Value List")], External),
        (
            &[
                ("RowSourceTypeInt", "1"),
                ("RowSourceType", "Value List"),
                ("rowsourcetype", "Value List"),
            ],
            Undecided,
        ),
    ];
    for (types, expected) in cases {
        let source_types: String = types
            .iter()
            .map(|(name, value)| {
                if name.eq_ignore_ascii_case("RowSourceTypeInt") {
                    format!("     {name} ={value}\n")
                } else {
                    format!("     {name} =\"{value}\"\n")
                }
            })
            .collect();
        let chart = if *expected == Local {
            Undecided
        } else {
            *expected
        };
        for (kind, expected) in [("ListBox", *expected), ("Chart", chart)] {
            let form = format!(
                "Begin Form\n Begin\n  Begin Section\n   Name =\"Detail\"\n   Begin\n    Begin {kind}\n     Name =\"Summary\"\n{source_types}     RowSource =\"T\"\n     RowSource =\"{text}\"\n    End\n   End\n  End\n End\nEnd\n"
            );
            let result = read_form(form);
            let form = result
                .inventory
                .forms
                .iter()
                .filter_map(InventoryEntry::as_read)
                .find(|f| f.name == "CrateCard")
                .unwrap();
            assert_eq!(form.controls[0].row_source.as_deref(), Some(sql));
            assert_eq!(form.external_source, expected, "{kind}: {types:?}");
            assert!(
                !result.diagnostics.iter().any(|d| {
                    d.code == codes::EXTERNAL_SOURCE_UNDECIDED && d.message == UNCHECKED
                }),
                "a skipped statement copy was revisited for {kind}: {types:?}"
            );
        }
    }
}

#[test]
fn a_row_source_uses_the_control_kind_and_the_integer_spelling() {
    use ExternalSource::{External, Local, Undecided};

    let none = "";
    let bare = "RowSourceTypeInt =1\n";
    let quoted = "RowSourceTypeInt =\"1\"\n";
    let list = "RowSourceType =\"Value List\"\n";
    let table = "RowSourceType =\"Table/Query\"\n";
    let mut mismatches = Vec::new();
    for (kind, integer, text, expected) in [
        ("Chart", bare, list, Undecided),
        ("ModernChart", bare, none, External),
        ("ModernChart", none, table, Undecided),
        ("ListBox", quoted, list, Undecided),
        ("ListBox", bare, list, Local),
        ("Chart", none, table, External),
        (
            "ListBox",
            "RowSourceTypeInt =1\nRowSourceTypeInt =\"1\"\n",
            list,
            Undecided,
        ),
        ("Chart", "rowsourcetypeint =\"1\"\n", none, External),
        (
            "ModernChart",
            none,
            "rowsourcetype =\"Table/Query\"\n",
            External,
        ),
    ] {
        let result = read_form(format!(
            "Begin Form\nBegin\nBegin Section\nName =\"Detail\"\nBegin\n\
             Begin {kind}\nName =\"Named\"\n{integer}{text}\
             RowSource =\"SELECT X FROM shared.T\"\nEnd\nEnd\nEnd\nEnd\nEnd\n"
        ));
        let actual = result.inventory.forms[0].as_read().unwrap().external_source;
        if actual != expected {
            mismatches.push((kind, integer, text, expected, actual));
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn a_local_design_source_copy_does_not_hide_an_earlier_external_statement() {
    let sql = r"SELECT * FROM T IN 'C:\a.accdb'";
    let text = sql.replace('\\', "\\\\");
    for property in ["RecordSource", "RowSource"] {
        let duplicate = format!("{property} =\"{text}\"\n{property} =\"T\"\n");
        let (record, row) = if property == "RecordSource" {
            (duplicate.as_str(), "")
        } else {
            ("", duplicate.as_str())
        };
        let form = format!(
            "Begin Form\n{record}Begin\nBegin Section\nName =\"Detail\"\nBegin\nBegin Chart\nName =\"Summary\"\n{row}End\nEnd\nEnd\nEnd\nEnd\n"
        );
        let result = read(
            fixture("synthetic4").replace_file("template/database/objects/formCrateCard.txt", form),
        );
        let form = result
            .inventory
            .forms
            .iter()
            .filter_map(InventoryEntry::as_read)
            .find(|f| f.name == "CrateCard")
            .unwrap();
        let (typed, generic) = if property == "RecordSource" {
            (&form.record_source, &form.properties)
        } else {
            (&form.controls[0].row_source, &form.controls[0].properties)
        };
        assert_eq!(form.external_source, ExternalSource::External, "{property}");
        assert_eq!(typed.as_deref(), Some("T"), "{property}");
        assert_eq!(generic.len(), 1);
        assert_eq!(generic[0].name, property);
        assert_eq!(generic[0].text, sql);
    }
}

fn read_form(text: impl AsRef<str>) -> InventoryRead {
    read(fixture("synthetic4").replace_file(FORM_PART, text.as_ref()))
}

fn read_source_controls(root: &str, controls: &[(&str, &str)]) -> InventoryRead {
    let text: String = controls
        .iter()
        .enumerate()
        .map(|(i, (kind, properties))| {
            format!("Begin {kind}\nName =\"Control{i}\"\n{properties}End\n")
        })
        .collect();
    read_form(format!(
        "Begin Form\n{root}Begin\nBegin Section\nName =\"Detail\"\nBegin\n{text}End\nEnd\nEnd\nEnd\n"
    ))
}

#[test]
fn a_qualified_table_in_a_record_source_or_row_source_is_external() {
    const SQL: &str = "SELECT CrateId FROM shared.Crate";
    for property in ["RecordSource", "RowSource"] {
        let line = format!("{property} =\"{SQL}\"\n");
        let (root, control) = if property == "RecordSource" {
            (line.as_str(), "")
        } else {
            ("", line.as_str())
        };
        let result = read_form(format!(
            "Begin Form\n{root}Begin\nBegin Section\nName =\"Detail\"\nBegin\n\
             Begin Chart\nName =\"Preview\"\n{control}End\nEnd\nEnd\nEnd\nEnd\n"
        ));
        let form = result.inventory.forms[0].as_read().unwrap();
        let source = if property == "RecordSource" {
            &form.record_source
        } else {
            &form.controls[0].row_source
        };
        assert_eq!(source.as_deref(), Some(SQL), "{property}");
        assert_eq!(form.external_source, ExternalSource::External, "{property}");
    }
}

#[test]
fn a_control_default_keeps_unchecked_sources_but_blocks_migration() {
    let result = read_form(
        "Begin Form\nBegin\nBegin Chart\nRowSource =\"SELECT * FROM T\"\n\
         RecordSource =\"T\"\nEnd\nEnd\nEnd\n",
    );
    let form = result.inventory.forms[0].as_read().unwrap();
    assert_eq!(form.external_source, ExternalSource::Undecided);
    let default = &form.control_defaults[0];
    assert_eq!(default.properties[0].name, "RowSource");
    assert_eq!(default.properties[0].text, "SELECT * FROM T");
    assert_eq!(default.properties[1].name, "RecordSource");
    assert_eq!(default.properties[1].text, "T");
    assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[UNCHECKED]);
}

#[test]
fn nameless_controls_and_their_children_do_not_hide_unchecked_sources() {
    for chart in [
        r#"RowSource ="SELECT * FROM T IN 'C:\\a.accdb'""#,
        "NAME =\"Alias\"\nRowSource =\"SELECT * FROM T IN 'elsewhere.accdb'\"",
        "Begin\nBegin Chart\nName =\"Nested\"\nRowSource =\"SELECT * FROM T\"\nEnd\nEnd",
    ] {
        let result = read_form(format!(
            "Begin Form\nBegin\nBegin Section\nName =\"Detail\"\nBegin\n\
             Begin Chart\n{chart}\nEnd\nEnd\nEnd\nEnd\nEnd\n"
        ));
        let form = result.inventory.forms[0].as_read().unwrap();
        assert!(form.controls.is_empty());
        assert_eq!(form.external_source, ExternalSource::Undecided);
        assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[UNCHECKED]);
    }
}

#[test]
fn a_statement_in_an_unknown_block_cannot_make_certain_external_evidence_uncertain() {
    for (source, expected) in [
        ("T", ExternalSource::Undecided),
        (
            "SELECT * FROM T IN 'elsewhere.accdb'",
            ExternalSource::External,
        ),
    ] {
        let result = read_form(format!(
            "Begin Form\nRecordSource =\"{source}\"\nBegin\n\
             Begin Mystery\nrecordsource =\"SELECT * FROM T\"\nEnd\nEnd\nEnd\n",
        ));
        assert_eq!(
            result.inventory.forms[0].as_read().unwrap().external_source,
            expected
        );
        assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[UNCHECKED]);
    }
}

#[test]
fn nested_query_sql_or_connect_is_unchecked_and_connect_remains_redacted() {
    for nested in [
        "dbMemo \"SQL\" =\"SELECT * FROM T IN 'elsewhere.accdb'\"",
        "dbMemo \"cOnNeCt\" =\"ODBC;PWD=INVENTED-NESTED-SECRET\"",
    ] {
        let result = read(fixture("synthetic2").replace_file(
            QUERY_PART,
            format!("dbMemo \"SQL\" =\"SELECT 1\"\nBegin Mystery\n{nested}\nEnd\n"),
        ));
        let query = result
            .inventory
            .queries
            .iter()
            .filter_map(InventoryEntry::as_read)
            .find(|query| query.name == "Remote")
            .unwrap();
        assert_eq!(query.external_source, ExternalSource::Undecided);
        assert_eq!(query.sql.as_deref(), Some("SELECT 1"));
        assert!(!query.has_connection_string);
        assert_no_secrets(&result, &["INVENTED-NESTED-SECRET"]);
        assert_undecided_warnings(&result, QUERY_PART, QUERY_NODE, &[UNCHECKED]);
    }
}

#[test]
fn a_confirmed_value_list_does_not_add_an_undecided_warning() {
    let result = read_source_controls(
        "",
        &[(
            "ListBox",
            "RowSourceType =\"Value List\"\nRowSourceTypeInt =1\nRowSource =\"1;2\"\nRowSource =\"3;4\"\n",
        )],
    );
    assert_eq!(
        result.inventory.forms[0].as_read().unwrap().external_source,
        ExternalSource::Local
    );
    assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[]);
}

#[test]
fn a_noncanonical_design_source_names_its_own_property() {
    for (root, control, message) in [
        (
            "",
            "rowsource =\"SELECT * FROM T\"\n",
            "The RowSource property has noncanonical letter case.",
        ),
        (
            "",
            "rowsourcetype =\"Table/Query\"\n",
            "The RowSourceType property has noncanonical letter case.",
        ),
        (
            "",
            "rowsourcetypeint =0\n",
            "The RowSourceTypeInt property has noncanonical letter case.",
        ),
        (
            "recordsource =\"SELECT * FROM T\"\n",
            "",
            "The RecordSource property has noncanonical letter case.",
        ),
    ] {
        let result = read_source_controls(root, &[("Chart", control)]);
        assert_eq!(
            result.inventory.forms[0].as_read().unwrap().external_source,
            ExternalSource::Undecided
        );
        assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[message]);
    }
}

#[test]
fn a_form_without_a_design_root_reports_why_it_is_undecided() {
    let result = read_form("Begin Other\nCaption =\"Not a form root\"\nEnd\n");
    assert_eq!(
        result.inventory.forms[0].as_read().unwrap().external_source,
        ExternalSource::Undecided
    );
    assert_undecided_warnings(
        &result,
        FORM_PART,
        FORM_NODE,
        &["No recognised design root was found."],
    );
}

#[test]
fn each_unknown_row_source_reason_has_its_own_message() {
    for (kind, control, message) in [
        ("ListBox", "RowSourceTypeInt =\"0\"\n", QUOTED_TYPE),
        (
            "ListBox",
            "RowSourceTypeInt =0\nRowSourceTypeInt =10\n",
            INVALID_TYPE,
        ),
        (
            "ModernChart",
            "RowSourceType =\"Table/Query\"\n",
            UNDECIDED_TYPE,
        ),
    ] {
        let control = format!("{control}RowSource =\"SELECT * FROM T\"\n");
        let result = read_source_controls("", &[(kind, &control)]);
        assert_eq!(
            result.inventory.forms[0].as_read().unwrap().external_source,
            ExternalSource::Undecided
        );
        assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[message]);
    }
}

#[test]
fn only_the_first_unknown_row_source_reason_is_reported() {
    for (integer, message) in [("\"0\"", QUOTED_TYPE), ("4", INVALID_TYPE)] {
        let control = format!(
            "RowSourceTypeInt ={integer}\nRowSourceType =\"Table/Query\"\nRowSource =\"SELECT * FROM T\"\n"
        );
        let result = read_source_controls("", &[("ModernChart", &control)]);
        assert_undecided_warnings(&result, FORM_PART, FORM_NODE, &[message]);
    }
}

#[test]
fn each_cause_is_reported_once_across_controls_even_when_the_form_is_external() {
    let result = read_source_controls(
        "RecordSource =\"SELECT * FROM shared.T\"\n",
        &[
            (
                "ListBox",
                "rowsourcetypeint =0\nrowsourcetype =\"Table/Query\"\n",
            ),
            ("ListBox", "ROWSOURCETYPEINT =0\n"),
        ],
    );
    assert_eq!(
        result.inventory.forms[0].as_read().unwrap().external_source,
        ExternalSource::External
    );
    assert_undecided_warnings(
        &result,
        FORM_PART,
        FORM_NODE,
        &[
            "The RowSourceType property has noncanonical letter case.",
            "The RowSourceTypeInt property has noncanonical letter case.",
        ],
    );
}
