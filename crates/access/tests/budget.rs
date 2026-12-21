//! The writing gate sees only values the serializer reaches. An optional field absent
//! in every package, or the elements of a list that is always empty, are not checked.
//! The only skipped subtrees are shared IR diagnostics and the five shared XML coverage
//! lists. `diagnose` and `XmlScan::finish` charge those records and strings at construction.

#![allow(clippy::unwrap_used, reason = "test helpers may panic")]
#![allow(
    clippy::disallowed_types,
    reason = "the test serializer tracks structural paths"
)]

use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::PathBuf;

use rfm_access::inventory::InventoryRead;
use rfm_access::{Error, Limits, Spent, open_inventory_with, read_inventory};
use rfm_testkit::bounded::{assert_charged, visit_sources};
use rfm_testkit::{access::fixture, samples};
use serde::Serialize;

const SKIPPED: &[(&str, &str)] = &[
    ("$", "diagnostics"),
    ("$.coverage.xml", "ignored"),
    ("$.coverage.xml", "genericElements"),
    ("$.coverage.xml", "unhandledElements"),
    ("$.coverage.xml", "ignoredAttributes"),
    ("$.coverage.xml", "unhandledAttributes"),
];

fn check_package(
    label: &str,
    read: impl Fn(&Limits) -> Result<InventoryRead, Error>,
    all_paths: &mut BTreeSet<String>,
) {
    use rfm_access::coverage::InventoryCoverage;
    use rfm_access::inventory::Inventory;
    use rfm_access::{DiagnosticKey, KeptMap, Package};
    use rfm_ir::{Diagnostics, SeverityCounts};

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Output<'a> {
        package: &'a Package,
        template_format: Option<u8>,
        inventory: &'a Inventory,
        coverage: &'a InventoryCoverage,
        diagnostics: &'a Diagnostics,
        diagnostic_counts_by_code: &'a KeptMap<DiagnosticKey, usize>,
        diagnostic_counts_by_severity: SeverityCounts,
    }

    let limits = Limits::default();
    let Ok(output) = read(&limits) else {
        panic!("{label}: inventory refused")
    };
    let used = output.inventory.budget_used;
    let seen = assert_charged(
        label,
        &Output {
            package: &output.package,
            template_format: output.template_format,
            inventory: &output.inventory,
            coverage: &output.coverage,
            diagnostics: &output.diagnostics,
            diagnostic_counts_by_code: &output.diagnostic_counts_by_code,
            diagnostic_counts_by_severity: output.diagnostic_counts_by_severity,
        },
        SKIPPED,
    );
    println!(
        "{label}: {} bytes, {} steps, {} paths, {} undecided",
        used.bytes,
        used.steps,
        seen.len(),
        output.inventory.counts.external_source_undecided
    );
    all_paths.extend(seen);

    let exact = Limits {
        max_kept_bytes: used.bytes,
        max_steps: used.steps,
        ..limits
    };
    let Ok(at_limit) = read(&exact) else {
        panic!("{label}: exact budget refused")
    };
    assert!(
        at_limit == output,
        "{label}: exact budget changed the output"
    );
    assert!(
        matches!(read(&Limits { max_kept_bytes: used.bytes - 1, ..exact }),
        Err(Error::Budget(Spent::Bytes { limit })) if limit == used.bytes - 1),
        "{label}: one less byte should refuse"
    );
    assert!(
        matches!(read(&Limits { max_steps: used.steps - 1, ..exact }),
        Err(Error::Budget(Spent::Steps { limit })) if limit == used.steps - 1),
        "{label}: one less step should refuse"
    );
}

fn supplemental_fixture() -> Vec<u8> {
    fixture("synthetic1")
        .replace_file(
            "template/database/navpane.xml",
            "<root><dataroot><MSysNavPaneObjectIDs><Name>Example</Name><Type>7654</Type>\
             </MSysNavPaneObjectIDs></dataroot></root>",
        )
        .replace_file(
            "template/database/objects/tableItem.xsd",
            r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema"
                            xmlns:od="urn:schemas-microsoft-com:officedata">
 <xsd:element name="Item"><xsd:complexType><xsd:sequence>
  <xsd:element name="Outer" od:jetType="complex">
   <xsd:complexType><xsd:sequence>
    <xsd:element name="Inner" od:jetType="complex" od:jetComplexType="attachment">
     <xsd:annotation><xsd:appinfo>
      <od:fieldProperty name="Caption" value="Inner example"/>
     </xsd:appinfo></xsd:annotation>
     <xsd:complexType><xsd:sequence>
      <xsd:element name="Amount" od:jetType="decimal" od:sqlSType="decimal" od:expression="=1">
       <xsd:annotation><xsd:appinfo>
        <od:fieldProperty name="Caption" value="Leaf example"/>
       </xsd:appinfo></xsd:annotation>
       <xsd:simpleType><xsd:restriction base="xsd:decimal">
        <xsd:totalDigits value="8"/><xsd:fractionDigits value="2"/>
       </xsd:restriction></xsd:simpleType>
      </xsd:element>
     </xsd:sequence></xsd:complexType>
    </xsd:element>
   </xsd:sequence></xsd:complexType>
  </xsd:element>
 </xsd:sequence></xsd:complexType></xsd:element>
</xsd:schema>"#,
        )
        .build()
}

#[test]
fn every_written_value_was_charged_and_the_budget_is_exact() {
    let mut paths = BTreeSet::new();
    for name in [
        "synthetic1",
        "synthetic2",
        "synthetic3",
        "synthetic4",
        "synthetic6",
    ] {
        let bytes = fixture(name).build();
        check_package(
            name,
            |limits| read_inventory(Cursor::new(&bytes), "fixture.accdt", limits),
            &mut paths,
        );
    }
    let bytes = supplemental_fixture();
    check_package(
        "Supplemental fixture",
        |limits| read_inventory(Cursor::new(&bytes), "fixture.accdt", limits),
        &mut paths,
    );
    println!("Synthetic union: {} paths", paths.len());
    // `RFM_ACCESS_BUDGET_SAMPLE` names one sample file to check; without it, the samples listed in
    // the source's manifest are checked, and Access has none yet.
    // The separate forms check also takes RFM_ACCESS_SAMPLE_ENGINE for the same template.
    if let Some(path) = std::env::var_os("RFM_ACCESS_BUDGET_SAMPLE").map(PathBuf::from) {
        check_package(
            "Public sample",
            |limits| open_inventory_with(&path, limits),
            &mut paths,
        );
    } else {
        for (_, path) in samples::all("access") {
            check_package(
                "Public sample",
                |limits| open_inventory_with(&path, limits),
                &mut paths,
            );
        }
    }
    println!("Union: {} paths", paths.len());
    if std::env::var_os("RFM_ACCESS_BUDGET_PATHS").is_some() {
        for path in paths {
            println!("{path}");
        }
    }
}

#[test]
fn a_fixture_charges_the_directory_retention_in_addition_to_the_inventory() {
    let bytes = fixture("synthetic3").build();
    #[expect(clippy::disallowed_methods, reason = "reads a test fixture's layout")]
    let archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let directory_bytes = bytes.len() as u64 - 22 - archive.central_directory_start();
    let output = read_inventory(Cursor::new(&bytes), "fixture.accdt", &Limits::default()).unwrap();
    // Before charging ZIP metadata, this fixture used 47,750 bytes.
    assert_eq!(
        output.inventory.budget_used.bytes,
        47_750 + 16 * directory_bytes
    );
}

#[test]
fn serialized_output_uses_only_allowed_field_types() {
    // An absent field can evade the writing gate, and aliases evade Clippy.
    let allowed: BTreeSet<_> = "\
        bool i64 u8 u64 usize Option BudgetUsed Kept KeptList KeptMap \
        Counts Coverage DiagnosticKey Diagnostics DocumentPath PartKind SeverityCounts \
        Control ControlDefault DataMacro Design DesignProperty Event EventHandler EventOwner \
        ExternalSource ExpressionClause Field FormQueryEvidence FormQueryExpression GroupLevel HeldAs IgnoredText Index IndexField Inventory \
        InventoryCounts InventoryCoverage InventoryEntry InventoryKind LinkedTable Macro \
        MacroArgument MacroStep Module NamedObject NavigationPane NotRead Package Part Query \
        QueryColumn QueryDesign QueryJoin QueryOrder Relationship RelationshipField Report \
        Resource ResourceMediaType Section SourceInfo SqlSource \
        Table TextCoverage UnhandledText UnknownObjectType XmlCoverage"
        .split_whitespace()
        .collect();
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in ["model.rs", "inventory.rs"] {
        let source = std::fs::read_to_string(src.join(name)).unwrap();
        let mut in_definition = false;
        let mut in_inventory_entry = false;
        for (index, raw) in source.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty()
                || line.starts_with("//")
                || (line.starts_with("#[") && line.ends_with(']'))
            {
                continue;
            }
            let line = without_visibility(line);
            let location = || format!("src/{name}:{}", index + 1);
            let fields = if let Some(declaration) = line
                .strip_prefix("struct ")
                .or_else(|| line.strip_prefix("enum "))
            {
                if declaration == "InventoryEntry<T> {" {
                    in_definition = true;
                    in_inventory_entry = true;
                    continue;
                }
                if declaration.strip_suffix(" {").is_some_and(identifier) {
                    in_definition = true;
                    continue;
                }
                if declaration.strip_suffix(';').is_some_and(identifier) {
                    continue;
                }
                declaration
                    .split_once('(')
                    .filter(|(name, _)| identifier(name))
                    .and_then(|(_, fields)| fields.strip_suffix(");"))
            } else if !in_definition {
                continue;
            } else if line == "}" {
                in_definition = false;
                in_inventory_entry = false;
                continue;
            } else if line == "},"
                || line.strip_suffix(" {").is_some_and(identifier)
                || line.strip_suffix(',').is_some_and(identifier)
            {
                continue;
            } else if let Some((variant, fields)) = line.split_once('(') {
                identifier(variant)
                    .then_some(fields.strip_suffix("),"))
                    .flatten()
            } else {
                line.split_once(':')
                    .filter(|(field, _)| identifier(field))
                    .and_then(|(_, field_type)| field_type.strip_suffix(','))
            };
            // Anything outside the output declarations' small grammar must be reviewed,
            // not silently skipped. Check arguments to generic fields as well as their heads.
            let fields =
                fields.unwrap_or_else(|| panic!("{}: unrecognized output field", location()));
            for argument in fields.split(',').map(|ty| without_visibility(ty.trim())) {
                for ty in argument.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>')) {
                    assert!(
                        ty.is_empty() || allowed.contains(ty) || (in_inventory_entry && ty == "T"),
                        "{}: field type `{ty}` is not on the retention allow-list",
                        location()
                    );
                }
            }
        }
    }
}

fn identifier(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn without_visibility(text: &str) -> &str {
    text.strip_prefix("pub ")
        .or_else(|| {
            text.strip_prefix("pub(")
                .and_then(|restriction| restriction.split_once(')'))
                .map(|(_, tail)| tail.trim_start())
        })
        .unwrap_or(text)
}

#[test]
fn shared_coverage_rows_are_only_named_at_the_charged_boundary() {
    // Clippy catches type annotations and imports, but not a fully qualified
    // struct literal with an inferred type.
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let boundary = src.join("coverage").join("xml_scan").join("finish.rs");
    visit_sources(&src, |path, source| {
        if path != boundary {
            for word in source.split(|c: char| !c.is_alphanumeric() && c != '_') {
                assert!(
                    !matches!(
                        word,
                        "IgnoredPath"
                            | "GenericPath"
                            | "UnhandledElement"
                            | "IgnoredAttribute"
                            | "UnhandledAttribute"
                    ),
                    "{} names {word} outside the charged boundary",
                    path.display()
                );
            }
        }
    });
}

#[test]
fn undecided_observations_only_go_through_the_diagnostic_helper() {
    // Visibility keeps other modules out; this backs it up inside Values.
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let values = src.join("values.rs");
    let count = |source: &str| {
        source
            .split_whitespace()
            .collect::<String>()
            .matches(".observe(ExternalSource::Undecided")
            .count()
    };
    visit_sources(&src, |path, source| {
        let expected = if path == values {
            let helper: String = source
                .lines()
                .skip_while(|line| !line.starts_with("    pub(crate) fn observe_undecided("))
                .take_while(|line| *line != "    }")
                .collect();
            assert_eq!(count(&helper), 1);
            1
        } else {
            0
        };
        assert_eq!(
            count(source),
            expected,
            "{} bypasses the diagnostic helper",
            path.display()
        );
    });
}

#[test]
fn undecided_is_only_constructed_at_the_diagnostic_boundary() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let excluded = [src.join("values.rs"), src.join("statement.rs")];
    let inventory = src.join("inventory.rs");
    let count = |source: &str| {
        let compact: String = source.split_whitespace().collect();
        [
            "ExternalSource::Undecided",
            "Self::Undecided",
            "ExternalSource::{",
            "ExternalSource::*",
            "ExternalSourceas",
            "=ExternalSource;",
        ]
        .into_iter()
        .map(|needle| compact.matches(needle).count())
        .sum::<usize>()
    };
    visit_sources(&src, |path, source| {
        if excluded.iter().any(|allowed| path == allowed) {
            return;
        }
        let expected = if path == inventory {
            let lines = [
                concat!(
                    "        self.external_source_undecided += ",
                    "usize::from(source == ExternalSource::Undecided);"
                ),
                "            (Self::Undecided, _) | (_, Self::Undecided) => Self::Undecided,",
            ];
            for line in lines {
                assert_eq!(
                    source
                        .lines()
                        .filter(|candidate| *candidate == line)
                        .count(),
                    1,
                    "{} changed the allowed line: {line}",
                    path.display()
                );
            }
            lines.into_iter().map(count).sum()
        } else {
            0
        };
        assert_eq!(
            count(source),
            expected,
            "{} uses Undecided outside the diagnostic boundary",
            path.display()
        );
    });
}

#[test]
fn inventory_sources_do_not_name_the_bundle() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let module = src.join("bundle.rs");
    let submodules = src.join("bundle");
    let lib = src.join("lib.rs");
    visit_sources(&src, |path, source| {
        if path == module || path.parent() == Some(submodules.as_path()) {
            return;
        }
        let source: String = source
            .lines()
            .filter(|line| path != lib || line.trim() != "pub mod bundle;")
            .flat_map(str::split_whitespace)
            .collect();
        assert!(
            !source.contains("bundle::") && !source.contains("crate::bundle"),
            "{} depends on the separate bundle representation",
            path.display()
        );
    });
}
