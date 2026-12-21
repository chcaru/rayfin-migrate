//! Inventory and diagnostic checks against reconstructed synthetic packages.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
#![allow(
    clippy::disallowed_types,
    reason = "unbudgeted synthetic expectations and input"
)]

use std::collections::BTreeSet;
use std::io::{Cursor, Read as _};

use rfm_access::inventory::{
    EventHandler, ExternalSource, InventoryEntry, InventoryRead, ResourceMediaType,
};
use rfm_access::{Error, Limits, Spent, codes, read_inventory};
use rfm_ir::{DiagnosticCode, DocumentPath, Severity, SourceLocation, Span};
use rfm_testkit::TwbxBuilder;
use rfm_testkit::access::{TEMPLATE_XML, fixture};
use serde_json::Value;
use zip::ZipArchive;

const FIXTURES: [(&str, &str); 4] = [
    ("synthetic1", include_str!("expected/synthetic1.json")),
    ("synthetic2", include_str!("expected/synthetic2.json")),
    ("synthetic3", include_str!("expected/synthetic3.json")),
    ("synthetic4", include_str!("expected/synthetic4.json")),
];
const ITEM_SCHEMA: &str = "template/database/objects/tableItem.xsd";
const ITEM_METADATA: &str = "template/database/objects/properties/tableItem_Metadata.xml";

fn template() -> TwbxBuilder {
    TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML)
}

fn read(builder: TwbxBuilder) -> InventoryRead {
    read_inventory(
        Cursor::new(builder.build()),
        "synthetic.accdt",
        &Limits::default(),
    )
    .unwrap()
}

fn has_diagnostic(
    result: &InventoryRead,
    code: DiagnosticCode,
    severity: Severity,
    node: Option<&str>,
) -> bool {
    result.diagnostics.iter().any(|d| {
        d.code == code
            && d.severity == severity
            && d.node.as_ref().map(rfm_ir::NodeId::as_str) == node
    })
}

fn diagnostics_except_missing_pane(
    result: &InventoryRead,
) -> impl Iterator<Item = &rfm_ir::Diagnostic> {
    result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code != codes::NAVIGATION_PANE_MISSING)
}

#[test]
fn quoted_property_names_keep_coverage_labels_but_not_diagnostic_names() {
    let result = read(one_text_object(
        "formExample.txt",
        "Form",
        r#"dbText "A long custom name" ="PWD=SYNTHETIC-CREDENTIAL"
Begin Form
 dbLongBinary "a\040b/c=d" = Begin
  Extra =1
 End
End
"#,
    ));
    let property = &result.inventory.forms[0].as_read().unwrap().properties[0];
    assert_eq!(property.name, "A long custom name");
    assert_eq!(property.text, "PWD=SYNTHETIC-CREDENTIAL");
    let gap = &result.coverage.text.unhandled[0];
    assert_eq!(gap.path.as_slice(), ["form", "Form", "a b/c=d="]);
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == codes::CONNECTION_ADVISORY)
        .unwrap();
    assert_eq!(
        diagnostic.message,
        "This value may hold a connection or a credential (property 1)."
    );
}

#[test]
fn each_fixture_has_the_expected_inventory() {
    for (name, expected) in FIXTURES {
        let expected: Value = serde_json::from_str(expected).unwrap();
        let result = read(fixture(name));
        let mut inventory = serde_json::to_value(result.inventory).unwrap();
        for kind in ["forms", "reports"] {
            for design in inventory[kind].as_array_mut().unwrap() {
                let design = design.as_object_mut().unwrap();
                design.remove("properties");
                let names = |key: &str| {
                    design[key]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|block| block["name"].clone())
                        .collect::<Vec<_>>()
                };
                let sections = names("sections");
                let controls = names("controls");
                #[expect(clippy::disallowed_methods, reason = "synthetic inventory index")]
                let index = |value: &Value| usize::try_from(value.as_u64().unwrap()).unwrap();
                for control in design.get_mut("controls").unwrap().as_array_mut().unwrap() {
                    control["section"] = sections[index(&control["section"])].clone();
                    if let Some(parent) = control.get_mut("parent") {
                        *parent = controls[index(parent)].clone();
                    }
                }
                for event in design.get_mut("events").unwrap().as_array_mut().unwrap() {
                    if let Some(on) = event.get_mut("on") {
                        *on = if let Some(section) = on.get("section") {
                            sections[index(section)].clone()
                        } else {
                            controls[index(&on["control"])].clone()
                        };
                    }
                }
                for default in design["controlDefaults"].as_array_mut().unwrap() {
                    *default = default["kind"].clone();
                }
                for child in ["controls", "sections", "groupLevels"] {
                    if let Some(blocks) = design.get_mut(child).and_then(Value::as_array_mut) {
                        for block in blocks {
                            block.as_object_mut().unwrap().remove("properties");
                        }
                    }
                }
            }
        }
        #[expect(clippy::disallowed_methods, reason = "synthetic template format")]
        let expected_format: Option<u8> = expected["templateFormat"]
            .as_str()
            .and_then(|value| value.parse().ok());
        assert_eq!(result.template_format, expected_format, "{name}");
        let keys = expected["inventory"].as_object().unwrap().keys();
        assert_eq!(inventory.as_object().unwrap().len(), keys.len(), "{name}");
        for key in keys {
            assert_eq!(inventory[key], expected["inventory"][key], "{name}: {key}");
        }
    }
}

#[test]
fn each_fixture_has_the_expected_diagnostics() {
    for (name, expected) in FIXTURES {
        let expected: Value = serde_json::from_str(expected).unwrap();
        let expected: BTreeSet<_> = expected["diagnostics"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                (
                    d["code"].as_str().unwrap(),
                    serde_json::from_value::<Severity>(d["severity"].clone()).unwrap(),
                    d["node"].as_str(),
                )
            })
            .collect();
        let result = read(fixture(name));
        let actual: BTreeSet<_> = result
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code != codes::UNHANDLED_TEXT)
            .map(|d| {
                assert!(
                    d.location
                        .as_ref()
                        .is_some_and(|location| location.document.is_some()),
                    "{name}: {}",
                    d.code
                );
                (
                    d.code.as_str(),
                    d.severity,
                    d.node.as_ref().map(rfm_ir::NodeId::as_str),
                )
            })
            .collect();
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn each_fixture_has_the_expected_coverage_totals_and_xml_classes() {
    let split: Value =
        serde_json::from_str(include_str!("expected/coverage-xml-split.json")).unwrap();
    for (name, expected) in FIXTURES {
        let expected: Value = serde_json::from_str(expected).unwrap();
        let result = read(fixture(name));
        let coverage = serde_json::to_value(&result.coverage).unwrap();
        let xml = &coverage["xml"];
        assert_eq!(
            xml["parts"], expected["coverageTotals"]["xml"]["parts"],
            "{name}"
        );
        assert_eq!(
            xml["elements"]["total"], expected["coverageTotals"]["xml"]["elements"],
            "{name}"
        );
        for key in ["parts", "elements", "attributes"] {
            assert_eq!(xml[key], split[name][key], "{name}: XML {key}");
        }
        assert!(result.coverage.xml.coverage.unhandled_elements.is_empty());
        assert!(result.coverage.xml.coverage.unhandled_attributes.is_empty());
        let properties = &result.coverage.text.properties;
        assert_eq!(
            properties.total,
            properties.consumed + properties.ignored + properties.unhandled,
            "{name}"
        );
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.code == codes::UNREADABLE_PART),
            "{name}"
        );
        let text = &coverage["text"];
        for (key, expected) in expected["coverageTotals"]["text"].as_object().unwrap() {
            let actual = if key == "properties" {
                &text[key]["total"]
            } else {
                &text[key]
            };
            assert_eq!(actual, expected, "{name}: text {key}");
        }
    }
}

#[test]
fn each_fixture_reconciles_its_ignored_and_unhandled_text_counts() {
    for name in FIXTURES
        .map(|(name, _)| name)
        .into_iter()
        .chain(["synthetic6"])
    {
        let text = read(fixture(name)).coverage.text;
        assert_eq!(
            text.ignored
                .iter()
                .map(|rule| rule.occurrences)
                .sum::<u64>(),
            text.properties.ignored,
            "{name}"
        );
        assert_eq!(
            text.ignored_binary
                .iter()
                .map(|rule| rule.occurrences)
                .sum::<u64>()
                + text.read_binary_blocks
                + text.unhandled_binary_blocks,
            text.binary_blocks,
            "{name}"
        );
        assert_eq!(
            text.unhandled.iter().map(|row| row.blocks).sum::<u64>(),
            text.unhandled_blocks,
            "{name}"
        );
        assert_eq!(
            text.unhandled.iter().map(|row| row.properties).sum::<u64>(),
            text.properties.unhandled,
            "{name}"
        );
    }
}

#[test]
fn report_page_setup_is_unhandled_and_device_names_are_ignored_as_binary_values() {
    let result = read(one_text_object(
        "reportExample.txt",
        "Report",
        concat!(
            "Begin Report\n Checksum =1\n OnOpen =\"[Embedded Macro]\"\n OnOpenEmMacro = Begin\n End\n",
            " PrtMip = Begin\n  0x00\n End\n PrtDevMode = Begin\n  0x00\n End\n",
            " PrtDevModeW = Begin\n  0x00\n End\n PrtDevNames = Begin\n  0x00\n End\n",
            " PrtDevNamesW = Begin\n  0x00\n End\nEnd\n",
        ),
    ));
    let text = &result.coverage.text;
    assert_eq!(
        (
            text.binary_blocks,
            text.read_binary_blocks,
            text.unhandled_binary_blocks
        ),
        (6, 1, 3)
    );
    assert_eq!(
        text.ignored_binary
            .iter()
            .map(|rule| (rule.rule.as_str(), rule.occurrences))
            .collect::<Vec<_>>(),
        [("PrtDevNames", 1), ("PrtDevNamesW", 1)]
    );
    assert_eq!(
        text.ignored
            .iter()
            .map(|rule| (rule.rule.as_str(), rule.occurrences))
            .collect::<Vec<_>>(),
        [("Checksum", 1)]
    );
    for (row, label) in text
        .unhandled
        .iter()
        .zip(["PrtDevMode=", "PrtDevModeW=", "PrtMip="])
    {
        assert_eq!(row.path.as_slice(), ["report", "Report", label]);
        assert_eq!((row.blocks, row.properties), (1, 0));
    }
    assert_eq!(text.unhandled.len(), 3);
    assert_eq!(result.diagnostic_counts_by_code[&codes::UNHANDLED_TEXT], 1);
}

#[test]
fn each_fixture_records_the_coverage_rules_that_matched() {
    for (name, _) in FIXTURES {
        insta::assert_json_snapshot!(format!("{name}_coverage"), read(fixture(name)).coverage);
    }
}

#[test]
fn inventory_serialization_is_stable_across_reads_and_archive_entry_order() {
    let builder = fixture("synthetic2");
    let first = read(builder.clone());
    let second = read(builder.clone());
    let serialize = |result: &InventoryRead| {
        serde_json::to_string(&(
            &result.package.parts,
            &result.template_format,
            &result.inventory,
            &result.coverage,
            &result.diagnostics,
        ))
        .unwrap()
    };
    assert_eq!(
        (
            serde_json::to_string(&first.package.source).unwrap(),
            serialize(&first)
        ),
        (
            serde_json::to_string(&second.package.source).unwrap(),
            serialize(&second)
        )
    );

    #[expect(clippy::disallowed_methods, reason = "reads a test fixture's layout")]
    let mut archive = ZipArchive::new(Cursor::new(builder.build())).unwrap();
    let mut reversed = TwbxBuilder::new();
    for i in (0..archive.len()).rev() {
        let mut part = archive.by_index(i).unwrap();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        reversed = reversed.file(part.name().unwrap(), bytes);
    }
    let reversed = read(reversed);
    assert_ne!(first.package.source.sha256, reversed.package.source.sha256);
    assert_eq!(serialize(&first), serialize(&reversed));
}

#[test]
fn unhandled_subtrees_and_attributes_are_aggregated_at_the_first_occurrence() {
    const PART: &str = "template/template.xml";
    let source = r#"<t:Template xmlns:t="http://schemas.microsoft.com/office/access/2005/04/template/start">
  <t:TemplateFormat Added="one">2<t:New><t:Nested Added="not counted"/></t:New><t:New/></t:TemplateFormat>
  <t:TemplateFormat Added="two">2</t:TemplateFormat>
</t:Template>"#;
    let result = read(template().replace_file(PART, source));
    let coverage = &result.coverage.xml.coverage;
    assert_eq!(coverage.elements.unhandled, 3);
    assert_eq!(coverage.attributes.unhandled, 2);
    assert_eq!(coverage.unhandled_elements.len(), 1);
    assert_eq!(coverage.unhandled_attributes.len(), 1);
    assert_eq!(
        coverage.unhandled_elements[0].path,
        "template/t:Template/t:TemplateFormat/t:New"
    );
    assert_eq!(coverage.unhandled_elements[0].occurrences, 2);
    assert_eq!(coverage.unhandled_attributes[0].attribute, "Added");
    assert_eq!(coverage.unhandled_attributes[0].occurrences, 2);
    assert_eq!(diagnostics_except_missing_pane(&result).count(), 2);
    for (code, path, column) in [
        (
            codes::UNHANDLED_ELEMENT,
            "/Template/TemplateFormat[1]/New[1]",
            34,
        ),
        (
            codes::UNHANDLED_ATTRIBUTE,
            "/Template/TemplateFormat[1]",
            21,
        ),
    ] {
        let diagnostic = result.diagnostics.iter().find(|d| d.code == code).unwrap();
        assert!(diagnostic.message.contains("2 occurrences"));
        let location = diagnostic.location.as_ref().unwrap();
        assert_eq!(
            location.document.as_ref().map(DocumentPath::as_str),
            Some(PART)
        );
        assert_eq!(location.path, path);
        assert_eq!((location.line, location.column), (2, column));
    }
}

#[test]
fn coverage_keeps_long_unicode_names_and_the_spelled_prefix() {
    let wide = "é".repeat(1_024 - "b:".len());
    let source = format!(
        r#"<t:Template xmlns:t="http://schemas.microsoft.com/office/access/2005/04/template/start"
             xmlns:a="urn:invented" xmlns:b="urn:invented" {wide}="1" b:{wide}="2">
          <t:TemplateFormat>2<{wide}/></t:TemplateFormat>
        </t:Template>"#,
    );
    let result = read(template().replace_file("template/template.xml", source));
    let coverage = &result.coverage.xml.coverage;
    assert_eq!(coverage.unhandled_elements.len(), 1);
    assert!(
        coverage.unhandled_elements[0]
            .path
            .ends_with(&format!("/{wide}"))
    );
    let names = coverage
        .unhandled_attributes
        .iter()
        .map(|attribute| attribute.attribute.as_str())
        .collect::<BTreeSet<_>>();
    let prefixed = format!("b:{wide}");
    assert!(names == BTreeSet::from([wide.as_str(), prefixed.as_str()]));
    assert_eq!(
        result
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == codes::UNHANDLED_ATTRIBUTE)
            .count(),
        2
    );
}

#[test]
fn a_part_cut_mid_character_is_reported_without_reading_it() {
    const PART: &str = "template/database/databaseProperties.xml";
    let result = read(template().file(PART, b"<Application>\xc3".to_vec()));
    assert_eq!(diagnostics_except_missing_pane(&result).count(), 1);
    assert!(has_diagnostic(
        &result,
        codes::UNREADABLE_PART,
        Severity::Error,
        None
    ));
    let location = diagnostics_except_missing_pane(&result)
        .next()
        .unwrap()
        .location
        .as_ref()
        .unwrap();
    assert_eq!(
        location.document.as_ref().map(DocumentPath::as_str),
        Some(PART)
    );
}

#[test]
fn wide_schema_keeps_the_first_hundred_positions_and_one_aggregate() {
    let name = "T".repeat(1_000);
    let fields = r#"<xsd:element name="Field"/>"#.repeat(8_000);
    let schema = format!(
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
          <xsd:element name="{name}"><xsd:complexType><xsd:sequence>{fields}</xsd:sequence>
          </xsd:complexType></xsd:element>
        </xsd:schema>"#,
    );
    let builder = fixture("synthetic1")
        .replace_file(ITEM_SCHEMA, schema)
        .replace_file(
            ITEM_METADATA,
            format!(r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
              <Type>Table</Type><Name>{name}</Name></AccessObject>"#),
        );
    let result = read(builder);
    let steps = result.inventory.budget_used.steps;
    // Keep the diagnostic-work bound, plus the wide schema's precharge and up to
    // the whole original fixture's XML precharge for the other parts.
    let parser_steps = 32_020 + 12_172;
    assert!(
        steps <= 550_000 + parser_steps,
        "{steps} steps for the diagnostic cap and XML parser"
    );
    let findings: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == codes::NO_ACCESS_TYPE
                && diagnostic
                    .location
                    .as_ref()
                    .and_then(|location| location.document.as_ref())
                    .is_some_and(|document| document.as_str() == ITEM_SCHEMA)
        })
        .collect();
    assert_eq!(findings.len(), 101);
    let aggregate = findings
        .iter()
        .find(|diagnostic| diagnostic.location.as_ref().unwrap().path.is_empty())
        .unwrap();
    assert!(aggregate.message.starts_with("7900 more findings"));
    let individual = findings
        .iter()
        .map(|diagnostic| diagnostic.location.as_ref().unwrap())
        .filter(|location| !location.path.is_empty());
    for (index, location) in individual.enumerate() {
        assert!(
            location
                .path
                .ends_with(&format!("/xsd:element[{}]", index + 1))
        );
    }
    let table = result
        .inventory
        .tables
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|table| table.name.as_str() == name)
        .unwrap();
    assert_eq!(table.fields.len(), 8_000);
}

#[test]
fn a_linked_table_with_the_wrong_root_name_keeps_its_metadata_name() {
    const PART: &str = "template/database/objects/linkDepot.axl";
    let result = read(fixture("synthetic2").replace_file(
        PART,
        r#"<NotLinkedTable xmlns="http://schemas.microsoft.com/office/accessservices/2009/11/application"><ForeignName>Other</ForeignName></NotLinkedTable>"#,
    ));
    let table = result.inventory.linked_tables[0].as_read().unwrap();
    assert_eq!(table.name, "Depot");
    assert!(table.foreign_name.is_none());
    assert!(has_diagnostic(
        &result,
        codes::LINK_ONLY,
        Severity::Warning,
        Some("link:Depot")
    ));
    assert_unhandled_root(&result, PART, "/NotLinkedTable");
}

#[test]
fn a_table_with_the_right_root_name_in_the_wrong_namespace_keeps_its_metadata_name() {
    let result = read(fixture("synthetic1").replace_file(
        ITEM_SCHEMA,
        r#"<xsd:schema xmlns:xsd="urn:synthetic:wrong"><xsd:element name="Item"/></xsd:schema>"#,
    ));
    let table = result.inventory.tables[0].as_read().unwrap();
    assert_eq!(table.name, "Item");
    assert!(table.fields.is_empty());
    assert_unhandled_root(&result, ITEM_SCHEMA, "/schema");
}

fn assert_unhandled_root(result: &InventoryRead, part: &str, path: &str) {
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.code == codes::UNHANDLED_ELEMENT
                && diagnostic
                    .location
                    .as_ref()
                    .and_then(|location| location.document.as_ref())
                    .is_some_and(|document| document.as_str() == part)
        })
        .unwrap();
    let location = diagnostic.location.as_ref().unwrap();
    assert_eq!(
        location.document.as_ref().map(DocumentPath::as_str),
        Some(part)
    );
    assert_eq!(location.path, path);
    assert_eq!((location.line, location.column), (1, 1));
}

#[test]
fn malformed_block_text_reports_the_decoded_line_and_omits_the_object() {
    const PART: &str = "template/database/objects/formCrateCard.txt";
    let prefix =
        "Begin Form\r\n  Begin\r\n    Begin Section\r\n    End\r\n    Begin Section\r\n      ";
    let result = read(fixture("synthetic4").replace_file(PART, format!("{prefix}?\r\n")));
    assert!(
        !result
            .inventory
            .forms
            .iter()
            .filter_map(InventoryEntry::as_read)
            .any(|form| form.name == "CrateCard")
    );
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNREADABLE_PART)
        .unwrap();
    assert!(diagnostic.node.is_none());
    #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
    let document = Some(DocumentPath::new(PART).unwrap());
    assert_eq!(
        diagnostic.location.as_ref().unwrap(),
        &SourceLocation {
            document,
            span: Span::new(prefix.len() as u64, prefix.len() as u64 + 1),
            line: 6,
            column: 7,
            path: "/Form/*/Section[2]".into(),
        }
    );
}

#[test]
fn module_line_count_keeps_interior_blank_lines_but_not_trailing_breaks() {
    const PART: &str = "template/database/objects/moduleHelpers.txt";
    let result = read(fixture("synthetic4").replace_file(PART, "one\r\n\r\nthree\n\n\r\n"));
    let module = result
        .inventory
        .modules
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|module| module.name == "Helpers")
        .unwrap();
    assert_eq!(module.lines, 3);
}

#[test]
fn unread_vba_modules_report_that_function_calls_may_be_admitted() {
    const PART: &str = "template/database/objects/moduleHelpers.txt";
    let limits = Limits {
        max_part_bytes: 2_048,
        ..Limits::default()
    };
    for (package, refusal, code, severity) in [
        (
            template().file(PART, vec![b'A'; 2_049]),
            codes::PART_TOO_LARGE,
            codes::PART_TOO_LARGE,
            Severity::Warning,
        ),
        (
            template().file(PART, b"\xff\xfeA".to_vec()),
            codes::UNREADABLE_PART,
            codes::UNREADABLE_PART,
            Severity::Error,
        ),
        (
            template().file(PART, "Function Example()\nEnd Function"),
            codes::OBJECT_METADATA,
            codes::OBJECT_METADATA,
            Severity::Warning,
        ),
        (
            template().file(
                "template/database/navpane.xml",
                "<root><dataroot><MSysNavPaneObjectIDs><Name>Helpers</Name><Type>32775</Type>\
                 </MSysNavPaneObjectIDs></dataroot></root>",
            ),
            codes::OBJECT_WITHOUT_PART,
            codes::OBJECT_WITHOUT_PART,
            Severity::Warning,
        ),
        (
            one_text_object(
                "moduleHelpers.txt",
                "Module",
                "Function Example()\nEnd Function",
            )
            .replace_file(
                "template/database/objects/properties/example_Metadata.xml",
                "<AccessObject",
            ),
            codes::UNREADABLE_PART,
            codes::OBJECT_METADATA,
            Severity::Warning,
        ),
    ] {
        let result =
            read_inventory(Cursor::new(package.build()), "synthetic.accdt", &limits).unwrap();
        assert!(matches!(
            &result.inventory.modules[..],
            [InventoryEntry::NotRead(entry)] if entry.refused_by.code() == &refusal
        ));
        let notice = result
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == code && diagnostic.severity == severity)
            .unwrap_or_else(|| panic!("missing {code} unread-module notice"));
        assert!(
            notice
                .message
                .contains("calls to its functions may be admitted"),
            "{}: {}",
            notice.code,
            notice.message,
        );
    }
}

#[test]
fn malformed_xml_is_reported_even_in_a_part_whose_contents_are_ignored() {
    let result = read(template().file("template/database/databaseProperties.xml", "<Application>"));
    assert!(has_diagnostic(
        &result,
        codes::UNREADABLE_PART,
        Severity::Error,
        None
    ));
    assert_eq!(result.template_format, Some(2));
}

#[test]
fn xml_preflight_refuses_wide_tags_and_excess_namespaces_before_parsing() {
    const PART: &str = "template/database/navpane.xml";
    let wide_tag = format!("<root{}/>", " a='>'".repeat(257));
    let declarations = format!("<root>{}</root>", "<entry xmlns:x='urn:x'/>".repeat(65));
    for (xml, message) in [
        (
            wide_tag,
            "A tag exceeds the XML attribute limit and the part was not read.",
        ),
        (
            declarations,
            "The part exceeds the raw XML namespace marker limit and was not read.",
        ),
    ] {
        let result = read(template().file(PART, xml));
        assert_eq!(result.diagnostics.len(), 1);
        let finding = &result.diagnostics.as_slice()[0];
        assert_eq!(finding.code, codes::PART_TOO_LARGE);
        assert_eq!(
            finding.message,
            format!(
                "{message} Modules without a part could not be found; calls to their functions may be admitted."
            )
        );
        assert_eq!(finding.severity, Severity::Warning);
        #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
        let expected = SourceLocation::whole_document(DocumentPath::new(PART).unwrap());
        assert_eq!(finding.location.as_ref().unwrap(), &expected);
        assert_eq!(result.coverage.xml.parts, 1);
    }
}

#[test]
fn xml_preflight_refuses_overlong_namespace_uris_only_in_their_part() {
    const PART: &str = "template/database/navpane.xml";
    let uri = "u".repeat(256);
    let attributes: String = (0..256)
        .map(|index| {
            let prefix = if index % 2 == 0 { 'a' } else { 'b' };
            format!(" {prefix}:n{index}='v'")
        })
        .collect();
    let tags = format!("<entry{attributes}/>").repeat(3);
    let xml = format!("<root xmlns:a='{uri}a' xmlns:b='{uri}b'>{tags}</root>");
    let result = read(template().file(PART, xml));
    assert_eq!(result.template_format, Some(2));
    assert_eq!(result.coverage.xml.parts, 1);
    assert_eq!(result.diagnostics.len(), 1);
    let finding = &result.diagnostics.as_slice()[0];
    assert_eq!(finding.code, codes::PART_TOO_LARGE);
    assert_eq!(
        finding.message,
        "The part exceeds the XML namespace URI length limit and was not read. \
         Modules without a part could not be found; calls to their functions may be admitted."
    );
    assert_eq!(finding.severity, Severity::Warning);
    #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
    let expected = SourceLocation::whole_document(DocumentPath::new(PART).unwrap());
    assert_eq!(finding.location.as_ref().unwrap(), &expected);
}

#[test]
fn xml_qualified_names_at_the_limit_are_read_and_one_more_refuses_the_object() {
    const TEMPLATE_PART: &str = "template/template.xml";
    let prefix = "字".repeat(1_024 - ":Template".len());
    let ns = "http://schemas.microsoft.com/office/access/2005/04/template/start";
    let write = |start, end, attrib| {
        format!(
            "<{start}:Template xmlns:{prefix}='{ns}' xmlns:p='urn:invented'{attrib}>\
            <t:TemplateFormat xmlns:t='{ns}'>2</t:TemplateFormat></{end}:Template>"
        )
    };
    let attribute = format!(" p:{}='a'", "字".repeat(1_022));
    let good = write(prefix.as_str(), prefix.as_str(), attribute.as_str());
    let result = read(template().replace_file(TEMPLATE_PART, good));
    assert_eq!(result.template_format, Some(2));
    assert!(
        !result
            .diagnostic_counts_by_code
            .contains_key(&codes::NAME_TOO_LONG)
    );

    let over = format!("{prefix}字");
    let long_attribute = format!(" p:{}='a'", "字".repeat(1_023));
    for source in [
        write(over.as_str(), prefix.as_str(), ""),
        write(prefix.as_str(), over.as_str(), ""),
        write(prefix.as_str(), prefix.as_str(), long_attribute.as_str()),
    ] {
        let result = read(template().replace_file(TEMPLATE_PART, source));
        assert_eq!(result.template_format, None);
        assert_eq!(result.coverage.xml.parts, 0);
        let diagnostics: Vec<_> = diagnostics_except_missing_pane(&result).collect();
        let [finding] = diagnostics.as_slice() else {
            panic!("expected exactly one qualified-name refusal");
        };
        assert_eq!(finding.code, codes::NAME_TOO_LONG);
        #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
        let expected = SourceLocation::whole_document(DocumentPath::new(TEMPLATE_PART).unwrap());
        assert_eq!(finding.location.as_ref().unwrap(), &expected);
    }
}

#[test]
fn text_parts_accept_the_entry_limit_and_refuse_larger_parts() {
    const PART: &str = "template/database/objects/queryOver.txt";
    let result = read(template().file(PART, "A=1\n".repeat(250_000)));
    assert_eq!(result.diagnostic_counts_by_code[&codes::PART_TOO_LARGE], 1);
    assert_eq!(result.coverage.text.parts, 0);
    let steps = result.inventory.budget_used.steps;
    assert!(steps <= 625_000, "{steps} steps for a refused text part");
    for (count, parts) in [(200_000, 1), (200_001, 0)] {
        let result = read(template().file(PART, "A=1\n".repeat(count)));
        assert_eq!(result.coverage.text.parts, parts);
        assert_eq!(
            result.coverage.text.properties.total,
            if parts == 0 { 0 } else { count as u64 }
        );
        assert_eq!(
            result
                .diagnostic_counts_by_code
                .get(&codes::PART_TOO_LARGE)
                .copied(),
            (parts == 0).then_some(1)
        );
    }
}

#[test]
fn steps_accumulate_across_parts_and_the_refusal_hides_the_file_name() {
    const PROPERTIES: usize = 5_000;
    let properties = "A=1\n".repeat(PROPERTIES);
    let first = || {
        template().file(
            "template/database/objects/queryLater.txt",
            properties.as_str(),
        )
    };
    let limit = read(first()).inventory.budget_used.steps;
    let both = first()
        .file(
            "template/database/objects/queryEarlier.txt",
            properties.as_str(),
        )
        .build();
    let error = read_inventory(
        Cursor::new(&both),
        "planted-name.accdt",
        &Limits {
            max_steps: limit,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::Budget(Spent::Steps { limit: n }) if n == limit));
    assert_eq!(
        error.to_string(),
        format!("ACC0002: the template package needs more than {limit} steps")
    );
    assert!(!format!("{error:?}").contains("planted-name"));
}

#[test]
fn oversized_parts_are_not_read_and_unreferenced_resources_are_not_decompressed() {
    let builder = template()
        .file("template/database/databaseProperties.xml", vec![0_u8; 1024])
        .file(
            "template/database/resources/synthetic.bin",
            vec![0_u8; 1024],
        );
    let result = read_inventory(
        Cursor::new(builder.build()),
        "synthetic.accdt",
        &Limits {
            max_part_bytes: 512,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(diagnostics_except_missing_pane(&result).count(), 1);
    assert!(has_diagnostic(
        &result,
        codes::PART_TOO_LARGE,
        Severity::Warning,
        None
    ));
}

#[test]
fn total_decompression_budget_counts_even_parts_that_cannot_be_decoded() {
    let database = b"\xff";
    let navigation = "<root/>";
    let bytes = template()
        .file(
            "template/database/databaseProperties.xml",
            database.as_slice(),
        )
        .file("template/database/navpane.xml", navigation)
        .file(
            "template/database/resources/synthetic.bin",
            vec![0_u8; 1024],
        )
        .build();
    let total = (TEMPLATE_XML.len() + database.len() + navigation.len()) as u64;
    let read = |max_content_bytes| {
        read_inventory(
            Cursor::new(&bytes),
            "synthetic.accdt",
            &Limits {
                max_content_bytes,
                ..Limits::default()
            },
        )
    };
    assert!(matches!(read(total - 1), Err(Error::TotalContentLimit)));
    let result = read(total).unwrap();
    assert!(has_diagnostic(
        &result,
        codes::UNREADABLE_PART,
        Severity::Error,
        None
    ));
    assert_eq!(result.coverage.xml.parts, 2);
}

#[test]
fn another_template_format_is_reported_without_refusing_the_package() {
    let result =
        read(template().replace_file("template/template.xml", TEMPLATE_XML.replace(">2<", ">3<")));
    assert_eq!(result.template_format, Some(3));
    assert!(has_diagnostic(
        &result,
        codes::UNKNOWN_FORMAT,
        Severity::Warning,
        None
    ));
}

#[test]
fn an_unrecognised_part_is_reported_without_reading_it() {
    let result = read(template().file("unrecognised.xml", vec![0xff_u8]));
    let diagnostics: Vec<_> = diagnostics_except_missing_pane(&result).collect();
    let [finding] = diagnostics.as_slice() else {
        panic!("expected exactly one unrecognised part warning");
    };
    assert!(has_diagnostic(
        &result,
        codes::UNKNOWN_PART,
        Severity::Warning,
        None
    ));
    #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
    let document = Some(DocumentPath::new("unrecognised.xml").unwrap());
    assert_eq!(
        finding.location.as_ref().unwrap(),
        &SourceLocation {
            document,
            span: Span::new(0, 0),
            line: 1,
            column: 1,
            path: String::new(),
        }
    );
}

#[test]
fn malformed_and_out_of_range_template_formats_are_not_retained() {
    for (value, expected) in [("", None), ("-1", None), ("256", None), (" 2 ", Some(2))] {
        let package = template().replace_file(
            "template/template.xml",
            TEMPLATE_XML.replace(">2<", &format!(">{value}<")),
        );
        let result = read(package);
        assert_eq!(result.template_format, expected);
        assert_eq!(
            has_diagnostic(&result, codes::UNKNOWN_FORMAT, Severity::Warning, None),
            expected.is_none()
        );
    }
}

#[test]
fn a_relationship_with_missing_references_stays_in_the_inventory_in_ordinal_order() {
    let row = |index, column, foreign_column| {
        format!(
            "<MSysRelationships><ccolumn>3</ccolumn><grbit>0</grbit><icolumn>{index}</icolumn>\
         <szColumn>{foreign_column}</szColumn><szObject>Missing</szObject>\
         <szReferencedColumn>{column}</szReferencedColumn><szReferencedObject>Parent</szReferencedObject>\
         <szRelationship>Ref</szRelationship></MSysRelationships>"
        )
    };
    let rows = format!(
        "<dataroot>{}{}</dataroot>",
        row(1, "B", "Y"),
        row(0, "A", "X")
    );
    let result = read(template().file("template/database/relationships.xml", rows));
    assert!(has_diagnostic(
        &result,
        codes::RELATIONSHIP_INCOMPLETE,
        Severity::Warning,
        Some("relationship:Ref")
    ));
    let relationship = &result.inventory.relationships[0];
    assert_eq!(relationship.fields.len(), 2);
    assert_eq!(relationship.fields[0].column, "A");
    assert_eq!(relationship.fields[1].foreign_column, "Y");
}

#[test]
fn a_table_without_metadata_or_with_the_wrong_kind_has_no_trusted_name() {
    let builder = fixture("synthetic1");
    for modified in [
        builder.clone().remove_file(ITEM_METADATA),
        builder.replace_file(
            ITEM_METADATA,
            r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"><Name>Item</Name><Type>Query</Type></AccessObject>"#,
        ),
    ] {
        let result = read(modified);
        assert!(has_diagnostic(
            &result,
            codes::OBJECT_METADATA,
            Severity::Warning,
            None
        ));
        assert!(
            !result
                .inventory
                .tables
                .iter()
                .filter_map(InventoryEntry::as_read)
                .any(|table| table.name == "Item")
        );
        assert!(result.diagnostics.iter().any(|d| {
            d.code == codes::UNHANDLED_ELEMENT
                && d.location.as_ref().is_some_and(|location| {
                    location.path == "/xsd:schema"
                        && location
                            .document
                            .as_ref()
                            .is_some_and(|part| part.as_str() == ITEM_SCHEMA)
                })
        }));
    }
}

fn one_text_object(file: &str, kind: &str, source: &str) -> TwbxBuilder {
    const OBJECTS: &str = "template/database/objects";
    template()
        .file(format!("{OBJECTS}/{file}"), source)
        .file(
            format!("{OBJECTS}/_rels/{file}.rels"),
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                            Target="properties/example_Metadata.xml"/>
            </Relationships>"#,
        )
        .file(
            format!("{OBJECTS}/properties/example_Metadata.xml"),
            format!(r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
              <Name>Example</Name><Type>{kind}</Type>
            </AccessObject>"#),
        )
}

#[test]
fn a_report_has_code_after_the_code_behind_form_marker() {
    let result = read(one_text_object(
        "reportExample.txt",
        "Report",
        "Version =21\nBegin Report\nEnd\nCodeBehindForm\nOption Compare Database\n",
    ));
    assert!(
        result.inventory.reports[0]
            .as_read()
            .unwrap()
            .design
            .has_code
    );
    assert_eq!(result.coverage.text.code_lines, 1);
}

#[test]
fn a_design_without_its_root_is_not_local() {
    let result = read(one_text_object("formExample.txt", "Form", "Version =21\n"));
    assert_eq!(
        result.inventory.forms[0].as_read().unwrap().external_source,
        ExternalSource::Undecided
    );
    assert_eq!(result.inventory.counts.external_source_undecided, 1);
}

#[test]
fn a_noncanonical_record_source_is_unhandled_and_not_kept() {
    let result = read(one_text_object(
        "formExample.txt",
        "Form",
        "Begin Form\n recordsource =\"SELECT * FROM T IN 'C:\\\\a.accdb'\"\nEnd\n",
    ));
    let form = result.inventory.forms[0].as_read().unwrap();
    assert_eq!(
        serde_json::to_value(form).unwrap()["externalSource"],
        "undecided"
    );
    assert!(form.record_source.is_none());
    assert!(form.properties.is_empty());
    let gap = result
        .diagnostics
        .iter()
        .find(|d| d.code == codes::UNHANDLED_TEXT)
        .unwrap();
    assert_eq!(gap.location.as_ref().unwrap().line, 2);
}

#[test]
fn design_properties_keep_their_order_owner_and_text() {
    let result = read(one_text_object(
        "reportExample.txt",
        "Report",
        r#"Preamble ="first"
Begin Report
 Mystery ="x"
 Mystery ="y"
 Caption ="Synthetic"
 Begin
  Begin TextBox
   Other ="default"
  End
  Begin BreakLevel
   ControlSource ="SortField"
   Other ="group"
  End
  Begin Section
   Name ="Detail"
   Other ="section"
   Begin
    Begin TextBox
     Name ="Label"
     Left =15
     Other ="[Text;DATABASE=SYNTHETIC-SOURCE]"
    End
   End
  End
 End
End
"#,
    ));
    let report = result.inventory.reports[0].as_read().unwrap();
    fn property_pairs(properties: &[rfm_access::inventory::DesignProperty]) -> Vec<(&str, &str)> {
        properties
            .iter()
            .map(|p| (p.name.as_str(), p.text.as_str()))
            .collect::<Vec<_>>()
    }
    assert_eq!(
        property_pairs(&report.design.properties),
        [("Preamble", "first"), ("Mystery", "x"), ("Mystery", "y")]
    );
    assert_eq!(
        report.design.control_defaults[0].properties[0].text,
        "default"
    );
    assert_eq!(report.group_levels[0].properties[0].text, "group");
    assert_eq!(report.design.sections[0].properties[0].text, "section");
    assert_eq!(
        report.design.controls[0].properties[0].text,
        "[Text;DATABASE=SYNTHETIC-SOURCE]"
    );
    assert_eq!(report.design.external_source, ExternalSource::Local);
    let properties = &result.coverage.text.properties;
    assert_eq!(
        (
            properties.total,
            properties.consumed,
            properties.generic,
            properties.ignored,
            properties.unhandled
        ),
        (12, 12, 7, 0, 0)
    );
}

#[test]
fn owner_positions_distinguish_controls_and_sections_with_the_same_names() {
    use rfm_access::inventory::EventOwner;

    let result = read(one_text_object(
        "formExample.txt",
        "Form",
        r#"Begin Form
 OnOpen ="[Event Procedure]"
 Begin
  Begin Section
   Name ="Repeated"
   OnEnter ="[Event Procedure]"
   Begin
    Begin TextBox
     Name ="Repeated"
     OnEnter ="[Event Procedure]"
     Begin
      Begin Label
       Name ="Repeated"
      End
     End
    End
   End
  End
  Begin PageHeader
   Name ="Repeated"
   OnEnter ="[Event Procedure]"
   Begin
    Begin Label
     Name ="Repeated"
     OnClick ="[Event Procedure]"
    End
   End
  End
 End
End
"#,
    ));
    let design = result.inventory.forms[0].as_read().unwrap();
    assert_eq!(
        design
            .controls
            .iter()
            .map(|c| (c.section, c.parent))
            .collect::<Vec<_>>(),
        [(0, None), (0, Some(0)), (1, None)]
    );
    assert_eq!(
        design.events.iter().map(|e| e.on).collect::<Vec<_>>(),
        [
            None,
            Some(EventOwner::Section(0)),
            Some(EventOwner::Control(0)),
            Some(EventOwner::Section(1)),
            Some(EventOwner::Control(2)),
        ]
    );
}

#[test]
fn a_caption_equal_to_an_event_marker_is_kept_as_text() {
    let result = read(one_text_object(
        "formExample.txt",
        "Form",
        "Begin Form\nBegin\nBegin Section\nName =\"Detail\"\nBegin\n\
         Begin Label\nName =\"ExampleLabel\"\nCaption =\"[Event Procedure]\"\nEnd\nEnd\nEnd\nEnd\nEnd\n",
    ));
    let form = result.inventory.forms[0].as_read().unwrap();
    assert!(form.events.is_empty());
    let [caption] = form.controls[0].properties.as_slice() else {
        panic!("expected the ordinary caption");
    };
    assert_eq!(caption.name, "Caption");
    assert_eq!(caption.text, "[Event Procedure]");
}

#[test]
fn a_macro_block_for_an_ordinary_property_is_unhandled() {
    let result = read(one_text_object(
        "formExample.txt",
        "Form",
        "Begin Form\nBegin\nBegin Section\nName =\"Detail\"\nBegin\n\
         Begin Label\nName =\"ExampleLabel\"\nTag =\"[Embedded Macro]\"\n\
         TagEmMacro = Begin\nAction =\"SyntheticAction\"\nEnd\nEnd\nEnd\nEnd\nEnd\nEnd\n",
    ));
    let form = result.inventory.forms[0].as_read().unwrap();
    assert!(form.events.is_empty());
    let [tag] = form.controls[0].properties.as_slice() else {
        panic!("expected the ordinary tag");
    };
    assert_eq!(tag.name, "Tag");
    assert_eq!(tag.text, "[Embedded Macro]");
    assert_eq!(result.coverage.text.unhandled_blocks, 1);
    assert_eq!(result.diagnostic_counts_by_code[&codes::UNHANDLED_TEXT], 1);
}

#[test]
fn click_events_keep_code_and_embedded_macro_handlers() {
    use rfm_access::inventory::EventHandler;

    for (body, code) in [
        ("OnClick =\"[Event Procedure]\"\n", true),
        (
            "OnClick =\"[Embedded Macro]\"\n\
             OnClickEmMacro = Begin\nAction =\"SyntheticAction\"\nEnd\n",
            false,
        ),
    ] {
        let result = read(one_text_object(
            "formExample.txt",
            "Form",
            &format!(
                "Begin Form\nBegin\nBegin Section\nName =\"Detail\"\nBegin\n\
                 Begin CommandButton\nName =\"ExampleButton\"\n{body}End\nEnd\nEnd\nEnd\nEnd\n"
            ),
        ));
        let [event] = result.inventory.forms[0]
            .as_read()
            .unwrap()
            .events
            .as_slice()
        else {
            panic!("expected one click event");
        };
        assert_eq!(event.event, "OnClick");
        match (&event.handler, code) {
            (EventHandler::Code, true) => {}
            (EventHandler::EmbeddedMacro { actions, .. }, false) => {
                assert_eq!(actions.as_slice(), ["SyntheticAction"]);
            }
            _ => panic!("unexpected click handler"),
        }
    }
}

fn assert_name_refusal(result: &InventoryRead, part: &str) {
    let refusals: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == codes::NAME_TOO_LONG)
        .collect();
    assert_eq!(refusals.len(), 1);
    let finding = refusals[0];
    assert_eq!(finding.severity, Severity::Warning);
    assert!(finding.node.is_none());
    #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
    let expected = SourceLocation::whole_document(DocumentPath::new(part).unwrap());
    assert_eq!(finding.location.as_ref().unwrap(), &expected);
    assert_eq!(
        finding.message,
        "A name exceeds the length limit; the object was not read."
    );
}

fn form_with_labels(section: &str, labels: &str) -> TwbxBuilder {
    one_text_object(
        "formExample.txt",
        "Form",
        &format!(
            "Begin Form\n Begin\n  Begin Section\n   Name =\"{section}\"\n   Begin\n{labels}   End\n  End\n End\nEnd\n"
        ),
    )
}

#[test]
fn design_name_limits_count_scalars_and_refuse_the_whole_object() {
    const PART: &str = "template/database/objects/formExample.txt";
    let limit = "筆".repeat(1_024);
    let excessive = format!("{limit}筆");
    let labels = |name| format!("    Begin Label\n     Name =\"{name}\"\n    End\n").repeat(3);
    let result = read(form_with_labels(&limit, &labels(&limit)));
    let form = result.inventory.forms[0].as_read().unwrap();
    assert_eq!(form.sections[0].name.as_str(), limit);
    assert_eq!(form.controls.len(), 3);
    assert_eq!(form.controls[0].name.as_str(), limit);
    for (section, control) in [(&excessive, &limit), (&limit, &excessive)] {
        let result = read(form_with_labels(section, &labels(control)));
        assert!(matches!(
            result.inventory.forms.as_slice(),
            [InventoryEntry::NotRead(object)] if object.refused_by.code() == &codes::NAME_TOO_LONG
        ));
        assert_eq!(result.coverage.text.parts, 0);
        assert_name_refusal(&result, PART);
    }
}

#[test]
fn many_controls_do_not_repeat_their_section_name_in_the_inventory() {
    let labels = "    Begin Label\n     Name =\"Short\"\n    End\n".repeat(20_000);
    let result = read(form_with_labels(&"S".repeat(1_024), &labels));
    let form = result.inventory.forms[0].as_read().unwrap();
    assert_eq!(form.controls.len(), 20_000);
    assert!(form.controls.iter().all(|control| control.section == 0));
    assert!(serde_json::to_vec(&result.inventory).unwrap().len() < 2_000_000);
}

#[test]
fn object_and_field_name_limits_apply_to_the_decoded_names() {
    let limit = "筆".repeat(1_024);
    let excessive = format!("{limit}筆");
    let schema = |count: usize| {
        let field = "_x7B46_".repeat(count);
        format!(
            r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:od="urn:schemas-microsoft-com:officedata">
          <xsd:element name="{limit}"><xsd:complexType><xsd:sequence>
            <xsd:element name="{field}" od:jetType="text"/>
          </xsd:sequence></xsd:complexType></xsd:element>
        </xsd:schema>"#
        )
    };
    let builder = |object, count| {
        fixture("synthetic1")
        .replace_file(ITEM_SCHEMA, schema(count))
        .replace_file(
            ITEM_METADATA,
            format!(r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
              <Type>Table</Type><Name>{object}</Name></AccessObject>"#),
        )
    };
    let result = read(builder(&limit, 1_024));
    let table = result
        .inventory
        .tables
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|table| table.name.as_str() == limit)
        .unwrap();
    assert_eq!(table.fields[0].name.as_str(), limit);
    for (object, count, part) in [
        (&excessive, 1_024, ITEM_METADATA),
        (&limit, 1_025, ITEM_SCHEMA),
    ] {
        let result = read(builder(object, count));
        assert!(
            result
                .inventory
                .tables
                .iter()
                .filter_map(InventoryEntry::as_read)
                .all(|table| table.name.as_str() != object)
        );
        assert_name_refusal(&result, part);
    }
}

#[test]
fn parsed_property_names_and_navigation_names_cannot_exceed_the_limit() {
    const FORM: &str = "template/database/objects/formExample.txt";
    const NAVIGATION: &str = "template/database/navpane.xml";
    let name = format!("{} space", "筆".repeat(1_020));
    let source = format!("dbText \"{name}\" =\"Synthetic\"\nBegin Form\nEnd\n");
    let row = |name| {
        format!("<MSysNavPaneObjectIDs><Name>{name}</Name><Type>1</Type></MSysNavPaneObjectIDs>")
    };
    let result = read(one_text_object("formExample.txt", "Form", &source).file(
        NAVIGATION,
        format!(
            "<root><dataroot>{}{}</dataroot></root>",
            row("Short"),
            row(&name)
        ),
    ));
    assert!(matches!(
        result.inventory.forms.as_slice(),
        [InventoryEntry::NotRead(object)] if object.refused_by.code() == &codes::NAME_TOO_LONG
    ));
    assert_eq!(result.inventory.navigation_pane.objects_named, 0);
    let documents: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == codes::NAME_TOO_LONG)
        .map(|diagnostic| {
            diagnostic
                .location
                .as_ref()
                .unwrap()
                .document
                .as_ref()
                .unwrap()
                .as_str()
        })
        .collect();
    assert_eq!(documents, [NAVIGATION, FORM]);
}

#[test]
fn synthetic7_reads_the_forms_and_saved_queries_with_the_located_baseline() {
    let result = read(fixture("synthetic7"));
    let query_parts = [
        ("queryqLineHistory.txt", 21, Span::new(449, 481)),
        ("queryqLinePartList.txt", 15, Span::new(261, 293)),
        ("queryqLotLines.txt", 9, Span::new(127, 159)),
        ("queryqLots.txt", 24, Span::new(467, 499)),
        ("queryqNewestLots.txt", 3, Span::new(26, 39)),
        ("queryqPartList.txt", 14, Span::new(227, 259)),
        ("queryqPartLots.txt", 27, Span::new(626, 658)),
        ("queryqParts.txt", 13, Span::new(188, 220)),
        ("queryqStageList.txt", 14, Span::new(234, 266)),
    ];
    let expected: Vec<_> = [("formM4.txt", 45, 5, Span::new(1866, 1880))]
        .into_iter()
        .chain(query_parts.map(|(part, line, span)| (part, line, 1, span)))
        .map(|(part, line, column, span)| {
            (
                codes::UNHANDLED_TEXT,
                Severity::Warning,
                part,
                line,
                column,
                span,
                "",
            )
        })
        .chain([(
            codes::NO_ACCESS_TYPE,
            Severity::Warning,
            "tableParts.xsd",
            64,
            1,
            Span::new(2089, 2453),
            "/xsd:schema/xsd:element[2]/xsd:complexType/xsd:sequence/xsd:element[5]",
        )])
        .chain(query_parts.into_iter().map(|(part, _, _)| {
            (
                codes::QUERY_NEEDS_ENGINE,
                Severity::Info,
                part,
                1,
                1,
                Span::new(0, 0),
                "",
            )
        }))
        .collect();
    let actual: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let location = diagnostic.location.as_ref().unwrap();
            let part = location
                .document
                .as_ref()
                .unwrap()
                .as_str()
                .strip_prefix("template/database/objects/")
                .unwrap();
            (
                diagnostic.code.clone(),
                diagnostic.severity,
                part,
                location.line,
                location.column,
                location.span,
                location.path.as_str(),
            )
        })
        .collect();
    assert_eq!(actual, expected);

    let forms: BTreeSet<_> = result
        .inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .map(|form| form.name.as_str())
        .collect();
    assert_eq!(
        forms,
        BTreeSet::from([
            "F1", "F2", "F3", "F4", "F5", "M0", "M1", "M2", "M3", "M4", "P"
        ])
    );
    assert_eq!(result.inventory.counts.queries, 9);
}

#[test]
fn synthetic7_resolves_two_controls_to_the_same_template_picture() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    let inventory = read(fixture("synthetic7")).inventory;
    let form = inventory.forms[0].as_read().unwrap();
    assert_eq!(form.name, "F1");
    let pictures: Vec<_> = form
        .controls
        .iter()
        .flat_map(|control| &control.properties)
        .filter(|property| property.name == "Picture")
        .map(|property| inventory.picture(&property.text).unwrap())
        .collect();
    assert_eq!(pictures.len(), 2);
    assert!(std::ptr::eq(pictures[0], pictures[1]));
    assert!(std::ptr::eq(
        inventory.picture("eMBLEM").unwrap(),
        pictures[0]
    ));
    assert_eq!(inventory.resources.len(), 1);
    let image = pictures[0];
    assert_eq!(image.media_type, ResourceMediaType::Png);
    assert_eq!(image.part.as_str(), "template/database/resources/Res1.png");
    let bytes = include_bytes!(
        "../../testkit/fixtures/access/synthetic7/template/database/resources/Res1.png"
    );
    assert_eq!(STANDARD.decode(image.base64.as_str()).unwrap(), bytes);
    assert_eq!(image.size, bytes.len() as u64);
}

#[test]
fn synthetic7_keeps_the_expected_designs_macro_steps_and_resources() {
    let inventory = read(fixture("synthetic7")).inventory;
    let queries: Vec<_> = inventory
        .queries
        .iter()
        .filter_map(InventoryEntry::as_read)
        .map(|query| serde_json::json!({"name": query.name, "design": query.design}))
        .collect();
    let mut macros = Vec::new();
    for form in inventory.forms.iter().filter_map(InventoryEntry::as_read) {
        for event in &form.events {
            if let EventHandler::EmbeddedMacro { actions, steps } = &event.handler {
                macros.push(serde_json::json!({
                    "form": form.name,
                    "event": event.event,
                    "actions": actions,
                    "steps": steps,
                }));
            }
        }
    }
    assert_eq!(
        serde_json::json!({"queries": queries, "macros": macros, "resources": inventory.resources}),
        serde_json::from_str::<Value>(include_str!("expected/synthetic7.json")).unwrap()
    );
}

fn picture_links(builder: TwbxBuilder, relations: &[(&str, &str)]) -> TwbxBuilder {
    let mut body = String::from(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (id, target) in relations {
        body.push_str(&format!(
            r#"<Relationship Id="{id}" Type="http://schemas.microsoft.com/office/2007/relationships/shared-image" Target="{target}"/>"#,
        ));
    }
    body.push_str("</Relationships>");
    builder.file("template/_rels/template.xml.rels", body)
}

fn shared_picture_refusal(result: &InventoryRead) -> &rfm_ir::Diagnostic {
    assert!(result.inventory.resources.is_empty());
    let mut diagnostics = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == codes::SHARED_PICTURE);
    let diagnostic = diagnostics.next().unwrap();
    assert!(diagnostics.next().is_none());
    assert_eq!(
        diagnostic
            .location
            .as_ref()
            .unwrap()
            .document
            .as_ref()
            .unwrap()
            .as_str(),
        "template/_rels/template.xml.rels",
    );
    diagnostic
}

#[test]
fn shared_picture_refuses_a_missing_target() {
    let result = read(picture_links(
        template().file("template/database/resources/A-name.txt", "Emblem"),
        &[("A", "database/resources/missing.png")],
    ));
    assert!(shared_picture_refusal(&result).message.contains("target"));
}

#[test]
fn shared_picture_refuses_a_missing_sidecar() {
    let result = read(picture_links(
        template().file("template/database/resources/A.png", b"BM".as_slice()),
        &[("A", "database/resources/A.png")],
    ));
    assert!(shared_picture_refusal(&result).message.contains("sidecar"));
}

#[test]
fn a_shared_picture_sidecar_is_subject_to_the_text_part_limit() {
    let name = "X".repeat(1024);
    let builder = picture_links(
        template()
            .file("template/database/resources/A.png", b"BM".as_slice())
            .file("template/database/resources/A-name.txt", name.clone()),
        &[("A", "database/resources/A.png")],
    );
    assert!(read(builder.clone()).inventory.picture(&name).is_some());
    let result = read_inventory(
        Cursor::new(builder.build()),
        "synthetic.accdt",
        &Limits {
            max_part_bytes: 512,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(shared_picture_refusal(&result).message.contains("sidecar"));
}

#[test]
fn shared_picture_refuses_both_case_insensitive_name_matches() {
    let result = read(picture_links(
        template()
            .file("template/database/resources/A-name.txt", "Étoile")
            .file("template/database/resources/B-name.txt", "éTOILE")
            .file("template/database/resources/A.blob", b"BM".as_slice())
            .file("template/database/resources/B.blob", b"GIF89a".as_slice()),
        &[
            ("A", "database/resources/A.blob"),
            ("B", "database/resources/B.blob"),
        ],
    ));
    let diagnostic = shared_picture_refusal(&result);
    assert!(diagnostic.message.contains("same name"));
    assert!(result.inventory.picture("ÉTOILE").is_none());
}

#[test]
fn shared_picture_signature_does_not_follow_the_target_extension() {
    let result = read(picture_links(
        template()
            .file("template/database/resources/A-name.txt", "Emblem")
            .file("template/database/resources/banner.png", "invented content"),
        &[("A", "database/resources/banner.png")],
    ));
    let image = result.inventory.picture("Emblem").unwrap();
    assert_eq!(image.media_type, ResourceMediaType::Unrecognised);
    assert_eq!(image.base64, "aW52ZW50ZWQgY29udGVudA==");
    assert_eq!(
        image.sha256,
        "92620f454fdcc7d34f80beb554ff1d98c17b2c1ddc23f3beb717632bbc7e561e"
    );
}

#[test]
fn a_design_reports_a_shared_picture_with_no_matching_relationship() {
    let result = read(one_text_object(
        "formExample.txt",
        "Form",
        r#"Begin Form
  PictureType =2
  Picture ="Emblem"
End
"#,
    ));
    assert!(result.inventory.picture("Emblem").is_none());
    assert!(has_diagnostic(
        &result,
        codes::SHARED_PICTURE,
        Severity::Warning,
        None
    ));
}

#[test]
fn synthetic6_keeps_every_measured_control_and_form_section() {
    let result = read(fixture("synthetic6"));
    let inventory = &result.inventory;
    assert_eq!(inventory.counts.controls, 52);

    let form_controls: Vec<_> = inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .flat_map(|form| &form.controls)
        .collect();
    let report_controls: Vec<_> = inventory
        .reports
        .iter()
        .filter_map(InventoryEntry::as_read)
        .flat_map(|report| &report.design.controls)
        .collect();
    for (controls, is_form) in [(&form_controls, true), (&report_controls, false)] {
        for (code, kind) in [
            (100, "Label"),
            (101, "Rectangle"),
            (102, "Line"),
            (103, "Image"),
            (104, "CommandButton"),
            (105, "OptionButton"),
            (106, "CheckBox"),
            (107, "OptionGroup"),
            (108, "BoundObjectFrame"),
            (109, "TextBox"),
            (110, "ListBox"),
            (111, "ComboBox"),
            (112, "Subform"),
            (114, "UnboundObjectFrame"),
            (118, "PageBreak"),
            (119, "CustomControl"),
            (122, "ToggleButton"),
            (126, "Attachment"),
            (128, "WebBrowser"),
            (129, "NavigationControl"),
            (130, "NavigationButton"),
        ] {
            let name = format!("k{code}");
            let expected = (is_form || code < 128).then_some(kind);
            assert_eq!(
                controls
                    .iter()
                    .find(|control| control.name.as_str() == name)
                    .map(|control| control.kind.as_str()),
                expected,
                "form={is_form}, control={name}"
            );
        }
        let designs: Vec<_> = if is_form {
            inventory
                .forms
                .iter()
                .filter_map(InventoryEntry::as_read)
                .collect()
        } else {
            inventory
                .reports
                .iter()
                .filter_map(InventoryEntry::as_read)
                .map(|report| &report.design)
                .collect()
        };
        let (tab, controls) = designs
            .into_iter()
            .find_map(|design| {
                design
                    .controls
                    .iter()
                    .position(|control| control.kind == "Tab")
                    .map(|tab| (tab, &design.controls))
            })
            .unwrap();
        assert_eq!(
            controls
                .iter()
                .filter(|control| { control.kind == "Page" && control.parent == Some(tab) })
                .count(),
            2
        );
    }

    let form = inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|form| form.name == "FormSections")
        .unwrap();
    for (number, kind) in [
        "Section",
        "FormHeader",
        "FormFooter",
        "PageHeader",
        "PageFooter",
    ]
    .into_iter()
    .enumerate()
    {
        let section = form
            .sections
            .iter()
            .position(|section| section.kind == kind)
            .unwrap();
        assert!(form.controls.iter().any(|control| {
            control.name.as_str() == format!("s{number}")
                && control.kind == "Label"
                && control.section == section
        }));
    }
}

#[test]
fn unknown_typed_and_binary_blocks_leave_located_coverage_gaps() {
    let form = |extra| {
        format!(
            "Begin Form\n Begin\n  Begin Section\n   Name =\"Detail\"\n   Begin\n{extra}   End\n  End\n End\nEnd\n",
        )
    };
    let read_form = |source: &str| read(one_text_object("formExample.txt", "Form", source));
    let clean = read_form(&form(""));
    assert_eq!(clean.coverage.text.properties.unhandled, 0);
    for (extra, properties) in [
        (
            "    Begin UnlistedBlock\n     Mystery =\"invented\"\n    End\n",
            1,
        ),
        (
            "    Begin UnlistedControl\n     Name =\"Canary\"\n     Left =15\n    End\n",
            2,
        ),
        (
            "    Begin ObjectFrame\n     Name =\"Canary\"\n     Left =15\n    End\n",
            2,
        ),
        ("    UnlistedBinary = Begin\n      0x1234\n    End\n", 0),
    ] {
        let result = read_form(&form(extra));
        assert_eq!(result.coverage.text.properties.unhandled, properties);
        assert_eq!(result.coverage.text.unhandled_blocks, 1);
        assert_eq!(result.inventory.counts.controls, 0);
        let gaps: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::UNHANDLED_TEXT)
            .collect();
        assert_eq!(gaps.len(), 1);
        let location = gaps[0].location.as_ref().unwrap();
        assert_eq!((location.line, location.column), (6, 5));
        assert!(location.path.is_empty());
        assert!(!gaps[0].message.contains("Unlisted"));
        assert!(!gaps[0].message.contains("ObjectFrame"));
    }
}

#[test]
fn a_query_design_is_retained_but_an_unknown_design_block_is_reported() {
    let known = "Operation =1\nOption =0\nBegin InputTables\n Name =\"Example\"\nEnd\n";
    let builder = one_text_object("queryExample.txt", "Query", known);
    let result = read(builder.clone());
    assert_eq!(result.inventory.counts.queries_sql_from_engine, 1);
    let query = result.inventory.queries[0].as_read().unwrap();
    assert_eq!(
        query.design.as_ref().unwrap().inputs.as_slice(),
        ["Example"]
    );
    assert_eq!(result.coverage.text.properties.unhandled, 0);

    let result = read(builder.replace_file(
        "template/database/objects/queryExample.txt",
        format!("{known}Begin UnlistedDesigner\n Mystery =\"invented\"\nEnd\n"),
    ));
    assert!(
        result.inventory.queries[0]
            .as_read()
            .unwrap()
            .design
            .is_none()
    );
    assert!(
        result
            .coverage
            .text
            .unhandled
            .iter()
            .any(|gap| { gap.path.as_slice() == ["query", "UnlistedDesigner"] && gap.blocks == 1 })
    );
    assert!(has_diagnostic(
        &result,
        codes::UNHANDLED_TEXT,
        Severity::Warning,
        None
    ));
}

#[test]
fn text_gap_rows_count_direct_properties_in_read_and_unhandled_blocks() {
    let result = read(one_text_object(
        "queryExample.txt",
        "Query",
        "Operation =1\nUnexpected =2\nBegin Other\nOne =1\nBegin Child\nTwo =2\nEnd\nEnd\nBegin Other\nOne =3\nEnd\n",
    ));
    let text = &result.coverage.text;
    assert_eq!(
        serde_json::to_value(&text.unhandled).unwrap(),
        serde_json::json!([
            {"path":["query", "(top)"], "blocks":0, "properties":1, "propertiesInReadBlocks":1},
            {"path":["query", "Other"], "blocks":2, "properties":2, "propertiesInReadBlocks":0},
            {"path":["query", "Other", "Child"], "blocks":1, "properties":1, "propertiesInReadBlocks":0}
        ])
    );
    let diagnostics: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == codes::UNHANDLED_TEXT)
        .collect();
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .contains("4 text properties and 3 blocks")
    );
}

#[test]
fn long_text_gap_labels_keep_their_kind_and_fit_64_unicode_scalars() {
    let long = "é".repeat(65);
    let exact_typed = "ø".repeat(64);
    let exact_value = "ö".repeat(63);
    let source = format!(
        "Operation =1\nBegin {long}\nEnd\ndbMemo \"{long}\" = Begin\nEnd\nBegin {exact_typed}\nEnd\n{exact_value} = Begin\nEnd\n"
    );
    let text = read(one_text_object("queryExample.txt", "Query", &source))
        .coverage
        .text;
    let labels: BTreeSet<_> = text
        .unhandled
        .iter()
        .map(|row| {
            assert!(!row.path_truncated);
            assert_eq!(row.path[1].chars().count(), 64);
            row.path[1].as_str().to_owned()
        })
        .collect();
    assert_eq!(
        labels,
        BTreeSet::from([
            format!("{}…", "é".repeat(63)),
            format!("{}=…", "é".repeat(62)),
            exact_typed,
            format!("{exact_value}=")
        ])
    );
}

#[test]
fn text_gap_paths_fold_descendants_at_the_eighth_block_label() {
    use std::fmt::Write as _;

    let mut source = "Operation =1\n".to_owned();
    for level in 1..=10 {
        writeln!(source, "Begin Level{level}\n Gap =1").unwrap();
    }
    source.push_str("End\nEnd\nEnd\nBegin AtLimit\n Gap =1\nEnd\n");
    source.push_str(&"End\n".repeat(7));
    let text = read(one_text_object("queryExample.txt", "Query", &source))
        .coverage
        .text;
    let rows = &text.unhandled;
    assert_eq!(rows.len(), 9);
    assert!(rows.iter().all(|row| row.path.len() <= 9));
    let folded: Vec<_> = rows.iter().filter(|row| row.path_truncated).collect();
    assert_eq!(folded.len(), 1);
    assert_eq!(
        folded[0].path.as_slice(),
        [
            "query", "Level1", "Level2", "Level3", "Level4", "Level5", "Level6", "Level7", "Level8"
        ]
    );
    assert_eq!((folded[0].blocks, folded[0].properties), (3, 3));
    let sibling = rows.iter().find(|row| {
        row.path
            .get(8)
            .is_some_and(|label| label.as_str() == "AtLimit")
    });
    assert!(
        sibling
            .is_some_and(|row| (row.blocks, row.properties, row.path_truncated) == (1, 1, false))
    );
}

#[test]
fn text_gap_row_limit_keeps_the_first_sorted_paths_and_counts_the_rest() {
    use std::fmt::Write as _;

    let read_rows = |count, descending| {
        let mut order: Vec<_> = (0..count).collect();
        if descending {
            order.reverse();
        }
        let mut source = "Operation =1\n".to_owned();
        for number in order {
            writeln!(source, "Begin Gap{number:03}\n Mystery =1\nEnd").unwrap();
        }
        source.push_str("Begin Gap199\n Mystery =1\nEnd\n");
        read(one_text_object("queryExample.txt", "Query", &source))
            .coverage
            .text
    };
    let exact = read_rows(200, true);
    assert_eq!(exact.unhandled.len(), 200);
    assert_eq!(exact.unhandled[199].path.as_slice(), ["query", "Gap199"]);
    assert_eq!(exact.unhandled[199].blocks, 2);
    assert!(!exact.unhandled[199].overflow);

    let extra = read_rows(203, true);
    assert_eq!(extra, read_rows(203, false));
    let rows = &extra.unhandled;
    assert_eq!(rows.len(), 200);
    for (number, row) in rows[..199].iter().enumerate() {
        assert_eq!(row.path.as_slice(), ["query", &format!("Gap{number:03}")]);
        assert_eq!((row.blocks, row.properties, row.overflow), (1, 1, false));
    }
    let overflow = &rows[199];
    assert!(overflow.overflow && overflow.path.is_empty());
    assert_eq!((overflow.blocks, overflow.properties), (5, 5));
}

#[test]
fn text_from_an_object_without_metadata_is_all_unhandled() {
    let result = read(
        one_text_object(
            "formExample.txt",
            "Form",
            "Checksum =0\nBegin Form\n Mystery =\"not kept\"\nEnd\n",
        )
        .remove_file("template/database/objects/properties/example_Metadata.xml"),
    );
    assert!(matches!(
        result.inventory.forms.as_slice(),
        [InventoryEntry::NotRead(_)]
    ));
    assert_eq!(result.coverage.text.properties.unhandled, 2);
    assert_eq!(result.coverage.text.unhandled_blocks, 1);
    for code in [codes::OBJECT_METADATA, codes::UNHANDLED_TEXT] {
        assert!(has_diagnostic(&result, code, Severity::Warning, None));
    }
}

#[test]
fn a_form_body_without_metadata_is_counted_with_or_without_a_pane_name() {
    use serde_json::json;

    let actual = [
        ("Begin Form\nEnd\n", false),
        ("End\n", false),
        ("Begin Form\nEnd\n", true),
        ("End\n", true),
    ]
    .map(|(body, in_pane)| {
        let mut package = one_text_object("formExample.txt", "Form", body)
            .remove_file("template/database/objects/properties/example_Metadata.xml");
        if in_pane {
            package = package.file(
                "template/database/navpane.xml",
                "<root><dataroot><MSysNavPaneObjectIDs><Name>Example</Name><Type>32768</Type>\
                 </MSysNavPaneObjectIDs></dataroot></root>",
            );
        }
        let inventory = serde_json::to_value(read(package).inventory).unwrap();
        (
            inventory["forms"].clone(),
            inventory["counts"]["notRead"].clone(),
            inventory["counts"]["forms"].as_u64().unwrap(),
        )
    });
    let parsed = json!({ "read": false, "refusedBy": "ACC0503", "position": 0 });
    let malformed = json!({ "read": false, "refusedBy": "ACC0001", "position": 0 });
    let missing =
        json!({ "read": false, "refusedBy": "ACC0501", "name": "Example", "position": 1 });
    assert_eq!(
        actual,
        [
            (json!([parsed]), json!({ "forms": 1 }), 0),
            (json!([malformed]), json!({ "forms": 1 }), 0),
            (json!([parsed, missing]), json!({ "forms": 2 }), 0),
            (json!([malformed, missing]), json!({ "forms": 2 }), 0),
        ]
    );
}

#[test]
fn refused_form_metadata_cannot_be_matched_to_the_navigation_name() {
    let result = read(
        one_text_object("formExample.txt", "Form", "Begin Form\nEnd\n")
            .replace_file(
                "template/database/objects/properties/example_Metadata.xml",
                "<AccessObject",
            )
            .file(
                "template/database/navpane.xml",
                "<root><dataroot><MSysNavPaneObjectIDs><Name>Example</Name><Type>32768</Type>\
                 </MSysNavPaneObjectIDs></dataroot></root>",
            ),
    );
    let inventory = serde_json::to_value(result.inventory).unwrap();
    assert_eq!(
        inventory["forms"],
        serde_json::json!([
            { "read": false, "refusedBy": "ACC0001", "position": 0 },
            { "read": false, "refusedBy": "ACC0501", "name": "Example", "position": 1 }
        ])
    );
    assert_eq!(inventory["counts"]["forms"], 0);
    assert_eq!(
        inventory["counts"]["notRead"],
        serde_json::json!({ "forms": 2 })
    );
}

#[test]
fn a_data_macro_with_no_relative_owner_is_not_consumed() {
    use serde_json::json;

    const MACRO: &str = "template/database/objects/dataMacros/datamacrosShelf.axl";
    const RELS: &str = "template/database/objects/_rels/tableShelf.xsd.rels";
    const ORIGINAL: &str = include_str!(
        "../../testkit/fixtures/access/synthetic2/template/database/objects/_rels/tableShelf.xsd.rels"
    );
    for target in ["missing.axl", "/dataMacros/datamacrosShelf.axl"] {
        let package = fixture("synthetic2").replace_file(
            RELS,
            ORIGINAL.replace("dataMacros/datamacrosShelf.axl", target),
        );
        let malformed = read(package.clone().replace_file(MACRO, "<DataMacros"));
        let result = read(package);
        for code in [codes::OBJECT_METADATA, codes::UNHANDLED_ELEMENT] {
            assert!(result.diagnostics.iter().any(|d| {
                d.code == code
                    && d.location
                        .as_ref()
                        .and_then(|location| location.document.as_ref())
                        .is_some_and(|part| part.as_str() == MACRO)
            }));
        }
        let actual = [result.inventory, malformed.inventory].map(|inventory| {
            let inventory = serde_json::to_value(inventory).unwrap();
            (
                inventory["dataMacros"].clone(),
                inventory["counts"]["notRead"]["dataMacros"].as_u64(),
            )
        });
        assert_eq!(
            actual,
            [
                (
                    json!([{ "read": false, "refusedBy": "ACC0503", "position": 0 }]),
                    Some(1),
                ),
                (
                    json!([{ "read": false, "refusedBy": "ACC0001", "position": 0 }]),
                    Some(1),
                ),
            ],
            "{target}"
        );
    }
}

#[test]
fn an_owned_data_macro_with_another_root_is_not_read() {
    const MACRO: &str = "template/database/objects/dataMacros/datamacrosShelf.axl";
    let actual = ["<DataMacros/>", "<Other/>"].map(|root| {
        let result = read(fixture("synthetic2").replace_file(MACRO, root));
        let diagnostic_at_macro = |code| {
            result.diagnostics.iter().any(|d| {
                d.code == code
                    && d.severity == Severity::Warning
                    && d.location
                        .as_ref()
                        .and_then(|location| location.document.as_ref())
                        .is_some_and(|part| part.as_str() == MACRO)
            })
        };
        let owner_read = result
            .inventory
            .tables
            .iter()
            .filter_map(InventoryEntry::as_read)
            .any(|table| table.name == "Shelf");
        let list = serde_json::to_string(&result.inventory.data_macros).unwrap();
        let inventory = serde_json::to_value(result.inventory).unwrap();
        (
            list,
            inventory["counts"]["notRead"]["dataMacros"].as_u64(),
            inventory["counts"]["dataMacros"].as_u64(),
            diagnostic_at_macro(codes::OBJECT_METADATA),
            diagnostic_at_macro(codes::UNHANDLED_ELEMENT),
            owner_read,
        )
    });
    let expected = (
        r#"[{"read":false,"refusedBy":"ACC0503","name":"Shelf","position":0}]"#.to_owned(),
        Some(1),
        Some(0),
        true,
        true,
        true,
    );
    assert_eq!(actual, [expected.clone(), expected]);
}

#[test]
fn additional_table_schemas_are_counted_as_unhandled_subtrees() {
    let result = read(fixture("synthetic1").replace_file(
        ITEM_SCHEMA,
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:od="urn:schemas-microsoft-com:officedata">
          <xsd:element name="Item"><xsd:complexType><xsd:sequence><xsd:element name="Primary" od:jetType="text"/></xsd:sequence></xsd:complexType></xsd:element>
          <xsd:element name="Unused"><xsd:complexType><xsd:sequence><xsd:element name="Secondary"/></xsd:sequence></xsd:complexType></xsd:element>
        </xsd:schema>"#,
    ));
    let table = result
        .inventory
        .tables
        .iter()
        .filter_map(InventoryEntry::as_read)
        .find(|table| table.name == "Item")
        .unwrap();
    assert_eq!(table.fields.len(), 1);
    assert_eq!(table.fields[0].name, "Primary");
    assert_eq!(result.coverage.xml.coverage.elements.unhandled, 4);
    assert!(result.diagnostics.iter().any(|d| {
        d.code == codes::UNHANDLED_ELEMENT
            && d.location
                .as_ref()
                .is_some_and(|location| location.path == "/xsd:schema/xsd:element[2]")
    }));
}

#[test]
fn a_schema_name_that_disagrees_does_not_replace_the_metadata_name() {
    let result = read(fixture("synthetic1").replace_file(
        ITEM_SCHEMA,
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
          <xsd:element name="Different"/>
        </xsd:schema>"#,
    ));
    assert!(has_diagnostic(
        &result,
        codes::OBJECT_METADATA,
        Severity::Warning,
        Some("table:Item")
    ));
    let table = result.inventory.tables[0].as_read().unwrap();
    assert_eq!(table.name, "Item");
    assert_eq!(table.rows, Some(3));
}

#[test]
fn a_relationship_reuses_the_field_index_for_every_column_pair() {
    use std::fmt::Write as _;

    const FIELDS: usize = 255;
    const PAIRS: usize = 1_000;
    let mut schema = String::from(
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema"
            xmlns:od="urn:schemas-microsoft-com:officedata">
        <xsd:element name="Item"><xsd:complexType><xsd:sequence>"#,
    );
    for field in 1..=FIELDS {
        write!(
            schema,
            r#"<xsd:element name="F{field}" od:jetType="long"/>"#
        )
        .unwrap();
    }
    schema.push_str("</xsd:sequence></xsd:complexType></xsd:element></xsd:schema>");
    let mut relations = String::from("<dataroot>");
    for ordinal in (0..PAIRS).rev() {
        write!(
            relations,
            "<MSysRelationships><szRelationship>ManyPairs</szRelationship>\
             <szReferencedObject>Item</szReferencedObject><szObject>Item</szObject>\
             <szReferencedColumn>F{FIELDS}</szReferencedColumn><szColumn>F{FIELDS}</szColumn>\
             <ccolumn>{PAIRS}</ccolumn><icolumn>{ordinal}</icolumn></MSysRelationships>"
        )
        .unwrap();
    }
    relations.push_str("</dataroot>");
    let result = read(
        fixture("synthetic1")
            .replace_file(ITEM_SCHEMA, schema)
            .replace_file("template/database/relationships.xml", relations),
    );
    assert_eq!(
        result.inventory.tables[0].as_read().unwrap().fields.len(),
        FIELDS
    );
    assert_eq!(result.inventory.relationships[0].fields.len(), PAIRS);
    assert!(
        !result
            .diagnostic_counts_by_code
            .contains_key(&codes::RELATIONSHIP_INCOMPLETE)
    );
    let steps = result.inventory.budget_used.steps;
    assert!(
        steps <= 1_050_000,
        "{steps} steps for {PAIRS} pairs over {FIELDS} fields"
    );
}

#[test]
fn a_repeated_embedded_event_reads_its_actions_once() {
    const REPEATS: usize = 1_000;
    const ACTIONS: usize = 512;
    let handler = " OnOpen =\"[Embedded Macro]\"\n";
    let actions = "  Action =\"SyntheticAction\"\n".repeat(ACTIONS);
    let form = format!(
        "Begin Form\n{} OnOpenEmMacro = Begin\n{actions} End\nEnd\n",
        handler.repeat(REPEATS)
    );
    let result = read(one_text_object("formExample.txt", "Form", &form));
    let [event] = result.inventory.forms[0]
        .as_read()
        .unwrap()
        .events
        .as_slice()
    else {
        panic!("expected exactly one event");
    };
    assert_eq!(event.event, "OnOpen");
    let EventHandler::EmbeddedMacro { actions, steps } = &event.handler else {
        panic!("expected the embedded macro");
    };
    assert_eq!(actions.len(), ACTIONS);
    assert!(steps.is_empty());
    assert_eq!(
        result.coverage.text.properties.unhandled,
        (REPEATS - 1) as u64
    );
    let gaps: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == codes::UNHANDLED_TEXT)
        .collect();
    assert_eq!(gaps.len(), 1);
    assert!(gaps[0].message.contains("999 text properties and 0 blocks"));
    assert_eq!(gaps[0].location.as_ref().unwrap().line, 3);
    let steps = result.inventory.budget_used.steps;
    assert!(
        steps <= 45_000,
        "{steps} steps for {REPEATS} copies of {ACTIONS} actions"
    );
}

fn embedded_axl_form(fragments: &[(&str, &str)]) -> String {
    let quote = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let mut form =
        String::from("Begin Form\n OnOpen =\"[Embedded Macro]\"\n OnOpenEmMacro = Begin\n");
    for (first, continuation) in fragments {
        form.push_str(&format!(
            "  Begin\n   Comment =\"_AXL:{}\"\n     \"{}\"\n  End\n",
            quote(first),
            quote(continuation)
        ));
    }
    form.push_str(
        "  Begin\n   Action =\"OpenForm\"\n   Argument =\"Positional\"\n  End\n End\nEnd\n",
    );
    form
}

fn embedded_handler(result: &InventoryRead) -> &EventHandler {
    &result.inventory.forms[0].as_read().unwrap().events[0].handler
}

const AXL_HEAD: &str = r#"<UserInterfaceMacro xmlns="http://schemas.microsoft.com/office/accessservices/2009/11/application"><Statements>"#;
const AXL_IF: &str = "<ConditionalBlock><If><Condition>[Quantity] &lt; 2</Condition><Statements>";
const AXL_ACTION: &str =
    r#"<Action Name="OpenForm"><Argument Name="FormName">Sample &amp; Spare</Argument></Action>"#;
const AXL_END: &str = "</Statements></UserInterfaceMacro>";

#[test]
fn an_embedded_macro_keeps_a_single_if_and_named_arguments_from_split_axl() {
    let first = format!("{AXL_HEAD}{AXL_IF}");
    let second = format!("{AXL_ACTION}</Statements></If></ConditionalBlock>{AXL_END}");
    let form = embedded_axl_form(&[(&first, ""), ("", &second)]);
    let result = read(one_text_object("formExample.txt", "Form", &form));
    let EventHandler::EmbeddedMacro { actions, steps } = embedded_handler(&result) else {
        panic!("expected the embedded macro");
    };
    assert!(diagnostics_except_missing_pane(&result).next().is_none());
    assert_eq!(actions.as_slice(), ["OpenForm"]);
    assert_eq!(steps.len(), 1);
    let step = &steps[0];
    assert_eq!(step.action, "OpenForm");
    assert_eq!(step.condition.as_deref(), Some("[Quantity] < 2"));
    assert_eq!(step.arguments.len(), 1);
    assert_eq!(step.arguments[0].name, "FormName");
    assert_eq!(step.arguments[0].value, "Sample & Spare");
}

#[test]
fn alternate_and_nested_branches_refuse_the_whole_macro_at_the_first_branch() {
    let prefix = format!("{AXL_HEAD}{AXL_IF}{AXL_ACTION}");
    let after_if = format!("{prefix}</Statements></If>");
    let nested = format!("{prefix}<ConditionalBlock>");
    for (before, branch, after) in [
        (
            after_if.as_str(),
            "<Else>",
            "<Statements/></Else></ConditionalBlock>",
        ),
        (
            after_if.as_str(),
            "<ElseIf>",
            "<Condition>False</Condition><Statements/></ElseIf></ConditionalBlock>",
        ),
        (
            nested.as_str(),
            "<If>",
            "<Condition>False</Condition><Statements/></If></ConditionalBlock></Statements></If></ConditionalBlock>",
        ),
    ] {
        let rest = format!("{branch}{after}{AXL_END}");
        let form = embedded_axl_form(&[(before, &rest)]);
        let result = read(one_text_object("formExample.txt", "Form", &form));
        let EventHandler::EmbeddedMacro { actions, steps } = embedded_handler(&result) else {
            panic!("expected the embedded macro");
        };
        assert_eq!(actions.as_slice(), ["OpenForm"]);
        assert!(steps.is_empty());
        let diagnostics: Vec<_> = diagnostics_except_missing_pane(&result).collect();
        let [diagnostic] = diagnostics.as_slice() else {
            panic!("expected exactly one refusal, got {diagnostics:?}");
        };
        assert_eq!(diagnostic.code, codes::UNHANDLED_TEXT);
        assert!(diagnostic.message.contains("alternate or nested branch"));
        let location = diagnostic.location.as_ref().unwrap();
        let start = form.find(&format!("     \"{branch}")).unwrap() as u64 + 6;
        assert_eq!(location.span, Span::new(start, start + 1));
        assert_eq!((location.line, location.column), (6, 7));
    }
}

#[test]
fn malformed_axl_reports_a_gap_without_replacing_legacy_actions() {
    let form = embedded_axl_form(&[(AXL_HEAD, "<Action")]);
    let result = read(one_text_object("formExample.txt", "Form", &form));
    let EventHandler::EmbeddedMacro { actions, steps } = embedded_handler(&result) else {
        panic!("expected the embedded macro");
    };
    assert_eq!(actions.as_slice(), ["OpenForm"]);
    assert!(steps.is_empty());
    let diagnostics: Vec<_> = diagnostics_except_missing_pane(&result).collect();
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected exactly one coverage gap, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.code, codes::UNHANDLED_TEXT);
    assert!(diagnostic.message.contains("XML could not be read"));
}

#[test]
fn rows_and_data_macros_belong_only_to_the_first_table_to_claim_the_part() {
    const OBJECTS: &str = "template/database/objects";
    let mut builder = template();
    for (file, name) in [("tableB", "ALater"), ("tableA", "ZFirst")] {
        builder = builder
            .file(
                format!("{OBJECTS}/{file}.xsd"),
                format!(
                    r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
                         <xsd:element name="{name}"/>
                       </xsd:schema>"#
                ),
            )
            .file(
                format!("{OBJECTS}/properties/{file}_Metadata.xml"),
                format!(
                    r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                         <Type>Table</Type><Name>{name}</Name>
                       </AccessObject>"#
                ),
            )
            .file(
                format!("{OBJECTS}/_rels/{file}.xsd.rels"),
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                        <Relationship Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                                      Target="properties/{file}_Metadata.xml" Id="Meta"/>
                        <Relationship Type="http://schemas.microsoft.com/office/access/2005/04/template/table-data"
                                      Target="sampleData/tableShared.xml" Id="Rows"/>
                        <Relationship Type="http://schemas.microsoft.com/office/2007/relationships/DataMacros"
                                      Target="dataMacros/datamacrosShared.axl" Id="Macro"/>
                       </Relationships>"#
                ),
            );
    }
    let result = read(
        builder
            .file(
                format!("{OBJECTS}/sampleData/tableShared.xml"),
                "<root><dataroot><ZFirst/><ZFirst/><ALater/></dataroot></root>",
            )
            .file(
                format!("{OBJECTS}/dataMacros/datamacrosShared.axl"),
                r#"<DataMacros xmlns="http://schemas.microsoft.com/office/accessservices/2010/12/application">
                      <DataMacro Event="AfterInsert"><Statements/></DataMacro>
                   </DataMacros>"#,
            ),
    );
    let [InventoryEntry::Read(later), InventoryEntry::Read(first)] =
        result.inventory.tables.as_slice()
    else {
        panic!("expected two read tables");
    };
    assert_eq!(later.name, "ALater");
    assert_eq!(later.rows, None);
    assert_eq!(first.name, "ZFirst");
    assert_eq!(first.rows, Some(2));
    let [InventoryEntry::Read(macro_)] = result.inventory.data_macros.as_slice() else {
        panic!("expected one data macro owner");
    };
    assert_eq!(macro_.table, "ZFirst");
    assert_eq!(macro_.events.as_slice(), ["AfterInsert"]);
    assert_eq!(result.diagnostic_counts_by_code[&codes::OBJECT_METADATA], 2);
    for diagnostic in result
        .diagnostics
        .iter()
        .filter(|d| d.code == codes::OBJECT_METADATA)
    {
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(
            diagnostic.node.as_ref().map(rfm_ir::NodeId::as_str),
            Some("table:ALater")
        );
        assert_eq!(
            diagnostic
                .location
                .as_ref()
                .and_then(|location| location.document.as_ref())
                .map(DocumentPath::as_str),
            Some("template/database/objects/tableB.xsd")
        );
    }
}

#[test]
fn a_tilde_prefixed_navigation_name_without_a_part_is_reported() {
    let result = read(template().file(
        "template/database/navpane.xml",
        "<root><dataroot>\
           <MSysNavPaneObjectIDs><Name>~sq_Synthetic</Name><Type>5</Type></MSysNavPaneObjectIDs>\
         </dataroot></root>",
    ));
    let notice = result
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.code == codes::OBJECT_WITHOUT_PART
                && diagnostic.node.as_ref().map(rfm_ir::NodeId::as_str)
                    == Some("query:~sq_Synthetic")
        })
        .unwrap();
    assert_eq!(notice.severity, Severity::Warning);
    assert_eq!(
        notice.message,
        "The navigation pane names this object and the package holds no part for it. \
         A hidden query was observed to be left out of a package this way."
    );
    let navigation = &result.inventory.navigation_pane;
    assert_eq!(navigation.system_objects, 0);
    let [missing] = navigation.named_with_no_part.as_slice() else {
        panic!("expected exactly one missing navigation object")
    };
    assert_eq!(missing.name, "~sq_Synthetic");
    assert_eq!(missing.kind, rfm_access::PartKind::Query);
}

#[test]
fn msys_module_without_part_keeps_its_notice_and_system_count() {
    let result = read(template().file(
        "template/database/navpane.xml",
        "<root><dataroot>\
           <MSysNavPaneObjectIDs><Name>mSySHelper</Name><Type>32775</Type></MSysNavPaneObjectIDs>\
           <MSysNavPaneObjectIDs><Name>MSysQuery</Name><Type>5</Type></MSysNavPaneObjectIDs>\
         </dataroot></root>",
    ));
    let navigation = &result.inventory.navigation_pane;
    assert_eq!(navigation.system_objects, 2);
    let [missing] = navigation.named_with_no_part.as_slice() else {
        panic!("only the module should be named without a part");
    };
    assert_eq!(missing.name, "mSySHelper");
    assert_eq!(missing.kind, rfm_access::PartKind::Module);
    let [InventoryEntry::NotRead(module)] = result.inventory.modules.as_slice() else {
        panic!("expected an unread module");
    };
    assert_eq!(module.refused_by.code(), &codes::OBJECT_WITHOUT_PART);
    assert!(result.inventory.queries.is_empty());
    let notice = result
        .diagnostics
        .iter()
        .find(|d| {
            d.code == codes::OBJECT_WITHOUT_PART
                && d.node.as_ref().map(rfm_ir::NodeId::as_str) == Some("module:mSySHelper")
        })
        .unwrap();
    assert_eq!(notice.severity, Severity::Warning);
    assert_eq!(
        notice.message,
        "The navigation pane names this VBA module and the package holds no part for it. \
         The VBA module's function names were not read; calls to its functions may be admitted."
    );
}

#[test]
fn a_cleaned_generated_navigation_name_is_still_a_system_object() {
    let with_name = |name| {
        read(template().file(
            "template/database/navpane.xml",
            format!(
                "<root><dataroot><MSysNavPaneObjectIDs><Name>{name}</Name><Type>1</Type>\
                 <Id>26</Id></MSysNavPaneObjectIDs></dataroot></root>"
            ),
        ))
    };
    let original = with_name("f_ABCDEF0123456789ABCDEF0123456789_Synthetic");
    let cleaned = with_name("f_0000000000000000000000000000001a_Synthetic");
    assert_eq!(
        original.inventory.navigation_pane,
        cleaned.inventory.navigation_pane
    );
    assert_eq!(cleaned.inventory.navigation_pane.system_objects, 1);
    assert!(
        cleaned
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != codes::OBJECT_WITHOUT_PART)
    );
}

#[test]
fn a_repeated_navigation_name_without_a_part_is_only_counted_once() {
    use serde_json::json;

    const ROW: &str =
        "<MSysNavPaneObjectIDs><Name>Ghost</Name><Type>32768</Type></MSysNavPaneObjectIDs>";
    let result = read(template().file(
        "template/database/navpane.xml",
        format!("<root><dataroot>{ROW}{ROW}</dataroot></root>"),
    ));
    let diagnostics = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == codes::OBJECT_WITHOUT_PART)
        .count();
    let inventory = serde_json::to_value(result.inventory).unwrap();
    assert_eq!(
        (
            inventory["forms"].clone(),
            inventory["counts"]["notRead"].clone(),
            inventory["navigationPane"]["namedWithNoPart"].clone(),
            diagnostics,
        ),
        (
            json!([{ "read": false, "refusedBy": "ACC0501", "name": "Ghost", "position": 0 }]),
            json!({ "forms": 1 }),
            json!([{ "name": "Ghost", "kind": "form" }]),
            1,
        )
    );
}

#[test]
fn oversized_refused_navigation_pane_warns_about_unlisted_modules() {
    let package = template().file("template/database/navpane.xml", vec![b' '; 4097]);
    let result = read_inventory(
        Cursor::new(package.build()),
        "synthetic.accdt",
        &Limits {
            max_part_bytes: 4096,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_refused_navigation_pane(&result, codes::PART_TOO_LARGE, Severity::Warning);
}

#[test]
fn overlong_name_refused_navigation_pane_warns_about_unlisted_modules() {
    let tag = "N".repeat(1025);
    let result = read(template().file(
        "template/database/navpane.xml",
        format!("<root><dataroot><{tag}/></dataroot></root>"),
    ));
    assert_refused_navigation_pane(&result, codes::NAME_TOO_LONG, Severity::Warning);
}

#[test]
fn unreadable_refused_navigation_pane_warns_about_unlisted_modules() {
    for text in [b"<root><dataroot>".as_slice(), b"\xff\xfeA"] {
        let result = read(template().file("template/database/navpane.xml", text));
        assert_refused_navigation_pane(&result, codes::UNREADABLE_PART, Severity::Error);
    }
}

fn assert_refused_navigation_pane(
    result: &InventoryRead,
    code: DiagnosticCode,
    severity: Severity,
) {
    let finding = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == code)
        .unwrap();
    assert_eq!(finding.severity, severity);
    assert_eq!(
        finding
            .location
            .as_ref()
            .and_then(|location| location.document.as_ref())
            .map(DocumentPath::as_str),
        Some("template/database/navpane.xml")
    );
    assert!(finding.message.ends_with(
        "Modules without a part could not be found; calls to their functions may be admitted."
    ));
}

#[test]
fn absent_navigation_pane_warns_once_about_unlisted_modules() {
    const PANE: &str = "template/database/navpane.xml";
    let code = codes::NAVIGATION_PANE_MISSING;
    let result = read(template());
    let notices: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.code == code)
        .collect();
    let [notice] = notices.as_slice() else {
        panic!(
            "expected exactly one missing-pane notice, got {}",
            notices.len()
        );
    };
    assert_eq!(notice.severity, Severity::Warning);
    assert_eq!(
        notice
            .location
            .as_ref()
            .and_then(|location| location.document.as_ref())
            .map(DocumentPath::as_str),
        Some(PANE)
    );
    assert!(
        notice
            .message
            .contains("could not look for modules without a part")
    );
    let empty = read(template().file(PANE, "<root><dataroot/></root>"));
    assert!(!empty.diagnostics.iter().any(|d| d.code == code));
}

#[test]
fn unchecked_navigation_pane_shape_reports_each_reason_once() {
    const PANE: &str = "template/database/navpane.xml";
    const ROW: &str =
        "<MSysNavPaneObjectIDs><Name>Seen</Name><Type>32775</Type></MSysNavPaneObjectIDs>";
    const MISSING: &str = "The navigation pane part has no `root/dataroot` element.";
    const MULTIPLE: &str =
        "The navigation pane part has more than one `dataroot`; only the first was read.";
    const OTHER: &str = "The navigation pane part has elements under `dataroot` that the tool does not recognize; they were not read.";
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    for (xml, reason, rows) in [
        (
            "<root xmlns='urn:fixture'><dataroot/></root>".into(),
            Some(MISSING.into()),
            0,
        ),
        (
            "<root><dataroot xmlns='urn:fixture'/></root>".into(),
            Some(MISSING.into()),
            0,
        ),
        (
            format!("<root><dataroot>{ROW}</dataroot><dataroot>{ROW}</dataroot></root>"),
            Some(MULTIPLE.into()),
            1,
        ),
        (
            format!(
                "<root><dataroot>{ROW}<MSysNavPaneObjectIDs xmlns='urn:fixture'/></dataroot></root>"
            ),
            Some(OTHER.into()),
            1,
        ),
        (
            format!("<root><dataroot>{ROW}<Wrapper>{ROW}</Wrapper></dataroot></root>"),
            Some(OTHER.into()),
            1,
        ),
        (
            format!("<root><dataroot><Wrapper>{ROW}</Wrapper>{ROW}</dataroot><dataroot/></root>"),
            Some(format!("{MULTIPLE} {OTHER}")),
            1,
        ),
        (
            format!(
                "<root><dataroot><MSysNavPaneGroupCategories/>{ROW}<MSysNavPaneGroupToObjects/></dataroot></root>"
            ),
            None,
            1,
        ),
        (
            format!("<root><dataroot>{ROW}<MSysNavPaneGroups/></dataroot></root>"),
            Some(OTHER.into()),
            1,
        ),
    ] {
        let result = read(template().file(PANE, xml));
        assert_eq!(result.inventory.navigation_pane.objects_named, rows);
        actual.push(
            result
                .diagnostics
                .iter()
                .filter(|finding| finding.code.as_str() == "ACC0510")
                .map(|finding| {
                    let document = finding
                        .location
                        .as_ref()
                        .and_then(|location| location.document.as_ref());
                    assert_eq!(document.map(DocumentPath::as_str), Some(PANE));
                    assert_eq!(finding.severity, Severity::Warning);
                    finding.message.to_string()
                })
                .collect::<Vec<_>>(),
        );
        expected.push(
            reason
                .map(|reason| format!(
                    "{reason} Modules without a part could not be found; calls to their functions may be admitted."
                ))
                .into_iter()
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(actual, expected);
}

fn assert_unlisted_pane_rows_notice(result: &InventoryRead, expected: &str) {
    let messages: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|finding| finding.code == codes::NAVIGATION_PANE_UNCHECKED)
        .map(|finding| finding.message.to_string())
        .collect();
    assert_eq!(messages, [expected]);
}

#[test]
fn unlisted_pane_rows_after_the_part_cap_share_the_shape_notice() {
    let rows: String = (0..101)
        .map(|i| format!("<MSysNavPaneObjectIDs><Name>Module{i}</Name><Type>32775</Type></MSysNavPaneObjectIDs>"))
        .collect();
    let result = read(template().file(
        "template/database/navpane.xml",
        format!("<root><dataroot>{rows}</dataroot><dataroot/></root>"),
    ));
    let listed: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|finding| finding.code == codes::OBJECT_WITHOUT_PART)
        .collect();
    assert_eq!(
        listed
            .iter()
            .filter(|finding| finding.node.is_some())
            .count(),
        100
    );
    let aggregates: Vec<_> = listed
        .iter()
        .filter(|finding| finding.node.is_none())
        .map(|finding| finding.message.to_string())
        .collect();
    assert_eq!(
        aggregates,
        ["1 more findings of this code were not listed individually in this part."]
    );
    assert_unlisted_pane_rows_notice(
        &result,
        "The navigation pane part has more than one `dataroot`; only the first was read. \
         1 pane row that may name a module without a part was not listed as an individual finding. \
         Modules without a part could not be found; calls to their functions may be admitted.",
    );
}

#[test]
fn unlisted_pane_rows_after_the_package_cap_still_give_a_notice() {
    let mut builder = template();
    let fields = r#"<xsd:element name="Field"/>"#.repeat(100);
    for i in 0..100 {
        let name = format!("Table{i:03}");
        builder = builder
            .file(
                format!("template/database/objects/table{name}.xsd"),
                format!(
                    r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
                      <xsd:element name="{name}"><xsd:complexType><xsd:sequence>{fields}</xsd:sequence>
                      </xsd:complexType></xsd:element></xsd:schema>"#
                ),
            )
            .file(
                format!("template/database/objects/properties/table{name}_Metadata.xml"),
                format!(
                    r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                      <Type>Table</Type><Name>{name}</Name></AccessObject>"#
                ),
            )
            .file(
                format!("template/database/objects/_rels/table{name}.xsd.rels"),
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                      <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                        Target="properties/table{name}_Metadata.xml"/>
                    </Relationships>"#
                ),
            );
    }
    let result = read(builder.file(
        "template/database/navpane.xml",
        "<root><dataroot>\
           <MSysNavPaneObjectIDs><Name>MissingModule</Name><Type>32775</Type></MSysNavPaneObjectIDs>\
           <MSysNavPaneObjectIDs><Name>UnknownKind</Name><Type>42</Type></MSysNavPaneObjectIDs>\
         </dataroot></root>",
    ));
    assert_eq!(
        result.diagnostic_counts_by_code.get(&codes::NO_ACCESS_TYPE),
        Some(&10_000)
    );
    assert!(has_diagnostic(
        &result,
        codes::DIAGNOSTIC_LIMIT,
        Severity::Warning,
        None
    ));
    for code in [codes::OBJECT_WITHOUT_PART, codes::UNKNOWN_OBJECT_TYPE] {
        assert_eq!(result.diagnostic_counts_by_code.get(&code), Some(&1));
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|finding| finding.code == code)
        );
    }
    assert_unlisted_pane_rows_notice(
        &result,
        "2 pane rows that may name a module without a part were not listed as individual findings; \
         calls to those modules' functions may be admitted.",
    );
}

#[test]
fn a_navigation_row_with_an_unknown_type_is_kept_with_its_type_code() {
    const PART: &str = "template/database/navpane.xml";
    let prefix = "<root>\r\n  <dataroot>\r\n    ";
    let row = "<MSysNavPaneObjectIDs><Name>Unknown</Name><Type>42</Type></MSysNavPaneObjectIDs>";
    let result = read(template().file(PART, format!("{prefix}{row}\r\n  </dataroot>\r\n</root>")));
    assert!(has_diagnostic(
        &result,
        codes::UNKNOWN_OBJECT_TYPE,
        Severity::Warning,
        Some("object:Unknown")
    ));
    assert_eq!(
        result.inventory.navigation_pane.type_codes_not_known[0].type_code,
        Some(42)
    );
    #[expect(clippy::disallowed_methods, reason = "synthetic expected location")]
    let document = Some(DocumentPath::new(PART).unwrap());
    assert_eq!(
        result.diagnostics.as_slice()[0].location.as_ref().unwrap(),
        &SourceLocation {
            document,
            span: Span::new(prefix.len() as u64, (prefix.len() + row.len()) as u64),
            line: 3,
            column: 5,
            path: "/root/dataroot/MSysNavPaneObjectIDs".into(),
        }
    );
}

#[test]
fn navigation_type_without_part_warns_about_unread_functions() {
    let result = read(
        fixture("synthetic1")
            .replace_file(
                "template/database/navpane.xml",
                "<root><dataroot>\
                   <MSysNavPaneObjectIDs><Name>Ghost</Name><Type>5</Type></MSysNavPaneObjectIDs>\
                   <MSysNavPaneObjectIDs><Name>Ghost</Name><Type>42</Type></MSysNavPaneObjectIDs>\
                   <MSysNavPaneObjectIDs><Name>Absent</Name></MSysNavPaneObjectIDs>\
                   <MSysNavPaneObjectIDs><Name>Helpers</Name><Type>42</Type></MSysNavPaneObjectIDs>\
                 </dataroot></root>",
            )
            .replace_file(
                "template/database/objects/moduleHelpers.txt",
                b"\xff\xfeA".to_vec(),
            ),
    );
    let unknown = "The navigation pane states an unknown object type code.";
    let absent = "The navigation pane's object type code is absent or not a number.";
    let notice = "The tool could not tell whether this row names a VBA module; if it does, \
                  the module's function names were not read and calls to its functions may be admitted.";
    for (node, expected) in [
        ("object:Ghost", format!("{unknown} {notice}")),
        ("object:Absent", format!("{absent} {notice}")),
        ("object:Helpers", unknown.to_owned()),
    ] {
        let warning = result
            .diagnostics
            .iter()
            .find(|diagnostic| {
                diagnostic.code == codes::UNKNOWN_OBJECT_TYPE
                    && diagnostic.node.as_ref().map(rfm_ir::NodeId::as_str) == Some(node)
            })
            .unwrap();
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(warning.message, expected, "{node}");
    }
}

#[test]
fn navigation_type_without_module_part_warns_even_when_a_form_has_the_name() {
    let result = read(fixture("synthetic7").replace_file(
        "template/database/navpane.xml",
        "<root><dataroot><MSysNavPaneObjectIDs><Name>F4</Name><Type>42</Type>\
         </MSysNavPaneObjectIDs></dataroot></root>",
    ));
    assert!(result.inventory.forms.iter().any(|entry| {
        entry
            .as_read()
            .is_some_and(|form| form.name.as_str() == "F4")
    }));
    let [unknown] = result
        .inventory
        .navigation_pane
        .type_codes_not_known
        .as_slice()
    else {
        panic!("expected the pane row with an unknown type");
    };
    assert!(
        !unknown.has_matching_part,
        "a form is not a matching module part"
    );
    assert!(result.diagnostics.iter().any(|finding| {
        finding.code == codes::UNKNOWN_OBJECT_TYPE
            && finding.node.as_ref().map(rfm_ir::NodeId::as_str) == Some("object:F4")
            && finding
                .message
                .contains("could not tell whether this row names a VBA module")
    }));
}

#[test]
fn navigation_rows_without_a_numeric_type_are_counted_and_reported() {
    let result = read(template().file(
        "template/database/navpane.xml",
        "<root><dataroot>\
           <MSysNavPaneObjectIDs><Name>Absent</Name></MSysNavPaneObjectIDs>\
           <MSysNavPaneObjectIDs><Name>Malformed</Name><Type>x</Type></MSysNavPaneObjectIDs>\
         </dataroot></root>",
    ));
    assert_eq!(result.inventory.navigation_pane.objects_named, 2);
    assert_eq!(
        serde_json::to_value(&result.inventory.navigation_pane.type_codes_not_known).unwrap(),
        serde_json::json!([{"name": "Absent"}, {"name": "Malformed"}])
    );
    for node in ["object:Absent", "object:Malformed"] {
        assert!(has_diagnostic(
            &result,
            codes::UNKNOWN_OBJECT_TYPE,
            Severity::Warning,
            Some(node)
        ));
    }
}

#[test]
fn the_later_part_with_the_same_object_name_has_a_suffixed_node() {
    let result = read(fixture("synthetic1")
        .file(
            "template/database/objects/tableOther.xsd",
            r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
              <xsd:element name="Item"/>
            </xsd:schema>"#,
        )
        .file(
            "template/database/objects/_rels/tableOther.xsd.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                            Target="properties/tableItem_Metadata.xml"/>
            </Relationships>"#,
        ));
    assert!(has_diagnostic(
        &result,
        codes::DUPLICATE_OBJECT,
        Severity::Warning,
        Some("table:Item~2")
    ));
    assert_eq!(
        result
            .inventory
            .tables
            .iter()
            .filter_map(InventoryEntry::as_read)
            .filter(|table| table.name == "Item")
            .count(),
        2
    );
}

#[test]
fn a_subfield_without_an_access_type_has_a_diagnostic_with_its_escaped_path() {
    let result = read(fixture("synthetic1").replace_file(
        ITEM_SCHEMA,
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema"
              xmlns:od="urn:schemas-microsoft-com:officedata">
          <xsd:element name="Item"><xsd:complexType><xsd:sequence>
            <xsd:element name="Details" od:jetType="complex"><xsd:complexType><xsd:sequence>
              <xsd:element name="Cost_x002f_Unit"/>
            </xsd:sequence></xsd:complexType></xsd:element>
          </xsd:sequence></xsd:complexType></xsd:element>
        </xsd:schema>"#,
    ));
    assert!(has_diagnostic(
        &result,
        codes::NO_ACCESS_TYPE,
        Severity::Warning,
        Some("field:Item/Details/Cost%2FUnit")
    ));
    assert_eq!(
        result.inventory.tables[0].as_read().unwrap().fields[0].sub_fields[0].name,
        "Cost/Unit"
    );
}

#[test]
fn sub_fields_stop_at_the_limit_with_one_located_warning() {
    let open = r#"<xsd:element name="Nested" od:jetType="complex"><xsd:complexType><xsd:sequence>"#;
    let close = "</xsd:sequence></xsd:complexType></xsd:element>";
    let source = format!(
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema"
            xmlns:od="urn:schemas-microsoft-com:officedata">
          <xsd:element name="Item"><xsd:complexType><xsd:sequence>{}{}
          </xsd:sequence></xsd:complexType></xsd:element>
        </xsd:schema>"#,
        open.repeat(10_000),
        close.repeat(10_000),
    );
    let result = read(fixture("synthetic1").replace_file(ITEM_SCHEMA, source));
    let mut fields = result.inventory.tables[0]
        .as_read()
        .unwrap()
        .fields
        .as_slice();
    for _ in 0..3 {
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "Nested");
        fields = &fields[0].sub_fields;
    }
    assert!(fields.is_empty());
    assert!(has_diagnostic(
        &result,
        codes::SUB_FIELD_DEPTH_LIMIT,
        Severity::Warning,
        Some("field:Item/Nested/Nested/Nested")
    ));
    assert_eq!(
        result
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == codes::SUB_FIELD_DEPTH_LIMIT)
            .count(),
        1
    );
    let coverage = &result.coverage.xml.coverage;
    assert!(coverage.ignored.iter().any(|entry| {
        entry.reason == "sub-fields deeper than the inventory limit" && entry.elements == 29_991
    }));
    assert!(serde_json::to_string(&result.inventory).is_ok());
}
