//! Deep, well-formed parts run on the test harness's ordinary stack.

#![allow(
    clippy::unwrap_used,
    reason = "a failed synthetic inventory should fail the test"
)]
#![allow(clippy::disallowed_types, reason = "synthetic input and expectations")]

use std::io::{Cursor, sink};

use rfm_access::{Limits, codes, inventory::InventoryRead, read_inventory};
use rfm_testkit::TwbxBuilder;
use rfm_testkit::access::TEMPLATE_XML;

const DEPTH: usize = 200_000;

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

#[test]
fn deeply_nested_non_schema_xml_is_counted_without_recursion() {
    let text = format!(
        "<root>{}{}</root>",
        "<Group>".repeat(DEPTH),
        "</Group>".repeat(DEPTH)
    );
    let result = read(template().file("template/database/navpane.xml", text));
    assert_eq!(
        result.coverage.xml.coverage.elements.unhandled,
        DEPTH as u64
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == codes::UNHANDLED_ELEMENT)
    );
    serde_json::to_writer(sink(), &result.coverage).unwrap();
}

#[test]
fn deeply_nested_text_controls_are_read_and_serialized_as_a_flat_inventory() {
    // 199,999 entries, just below the text budget; far deeper than a recursive walk
    // could survive on the test thread's ordinary stack.
    let controls = 66_665;
    let source = format!(
        "Begin Form\nBegin\nBegin Section\nName =\"Detail\"\n{}{}End\nEnd\nEnd\n",
        "Begin\nBegin TextBox\nName =\"Nested\"\n".repeat(controls),
        "End\nEnd\n".repeat(controls),
    );
    let result = read(
        template()
            .file("template/database/objects/formExample.txt", source)
            .file(
                "template/database/objects/_rels/formExample.txt.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                                Target="properties/formExample_Metadata.xml"/>
                </Relationships>"#,
            )
            .file(
                "template/database/objects/properties/formExample_Metadata.xml",
                r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                  <Name>Example</Name><Type>Form</Type>
                </AccessObject>"#,
            ),
    );
    let form = result.inventory.forms[0].as_read().unwrap();
    assert_eq!(form.controls.len(), controls);
    assert_eq!(form.controls.last().unwrap().parent, Some(controls - 2));
    assert_eq!(result.coverage.text.unhandled_blocks, 0);
    assert_eq!(result.coverage.text.properties.unhandled, 0);
    serde_json::to_writer(sink(), &result.inventory).unwrap();
}
