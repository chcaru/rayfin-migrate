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
use std::fmt;
use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};

use rfm_access::inventory::InventoryRead;
use rfm_access::{Error, Limits, Spent, open_inventory_with, read_inventory};
use rfm_testkit::{access::fixture, samples};
use serde::ser::{
    Impossible, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct,
};
use serde::{Serialize, Serializer};

#[derive(Debug)]
struct Uncharged(String);

impl fmt::Display for Uncharged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Uncharged {}

impl serde::ser::Error for Uncharged {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self("serializer reported an error".to_owned())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Text,
    List,
    Map,
}

struct Walk<'a> {
    path: String,
    seen: &'a mut BTreeSet<String>,
    mark: Mark,
}

impl Walk<'_> {
    fn child(&mut self, suffix: &str, value: &(impl Serialize + ?Sized)) -> Result<(), Uncharged> {
        value.serialize(Walk {
            path: format!("{}{suffix}", self.path),
            seen: self.seen,
            mark: Mark::None,
        })
    }

    fn check(&self, required: Mark) -> Result<(), Uncharged> {
        if self.mark == required {
            Ok(())
        } else {
            Err(Uncharged(format!(
                "missing or misplaced retention tag at {}",
                self.path
            )))
        }
    }

    fn checked(self, required: Mark) -> Result<Self, Uncharged> {
        self.check(required)?;
        self.seen.insert(self.path.clone());
        Ok(self)
    }

    fn field(
        &mut self,
        key: &'static str,
        value: &(impl Serialize + ?Sized),
    ) -> Result<(), Uncharged> {
        if matches!(
            (self.path.as_str(), key),
            ("$", "diagnostics")
                | (
                    "$.coverage.xml",
                    "ignored"
                        | "genericElements"
                        | "unhandledElements"
                        | "ignoredAttributes"
                        | "unhandledAttributes"
                )
        ) {
            Ok(())
        } else {
            self.child(&format!(".{key}"), value)
        }
    }
}

macro_rules! scalars {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(
            fn $method(self, _: $ty) -> Result<(), Uncharged> {
                self.checked(Mark::None).map(|_| ())
            }
        )*
    };
}

impl Serializer for Walk<'_> {
    type Ok = ();
    type Error = Uncharged;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Impossible<(), Uncharged>;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    scalars! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_i128(i128), serialize_u8(u8), serialize_u16(u16),
        serialize_u32(u32), serialize_u64(u64), serialize_u128(u128), serialize_f32(f32),
        serialize_f64(f64)
    }

    fn serialize_char(self, _: char) -> Result<(), Uncharged> {
        self.checked(Mark::Text).map(|_| ())
    }
    fn serialize_str(self, _: &str) -> Result<(), Uncharged> {
        self.checked(Mark::Text).map(|_| ())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), Uncharged> {
        self.checked(Mark::Text).map(|_| ())
    }
    fn serialize_none(self) -> Result<(), Uncharged> {
        self.check(Mark::None)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Uncharged> {
        self.check(Mark::None)?;
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Uncharged> {
        self.checked(Mark::None).map(|_| ())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Uncharged> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<(), Uncharged> {
        self.serialize_unit()
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        mut self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Uncharged> {
        self.check(Mark::None)?;
        self.mark = match name {
            "$access::Kept" => Mark::Text,
            "$access::KeptList" => Mark::List,
            "$access::KeptMap" => Mark::Map,
            _ => Mark::None,
        };
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Uncharged> {
        self.check(Mark::None)?;
        self.child(&format!(".{variant}"), value)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self, Uncharged> {
        let mut walk = self.checked(Mark::List)?;
        walk.mark = Mark::None;
        Ok(walk)
    }
    fn serialize_tuple(self, len: usize) -> Result<Self, Uncharged> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<Self, Uncharged> {
        self.serialize_tuple(len)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Uncharged> {
        Err(Uncharged(format!(
            "uncharged tuple variant at {}",
            self.path
        )))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self, Uncharged> {
        let mut walk = self.checked(Mark::Map)?;
        walk.mark = Mark::None;
        Ok(walk)
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self, Uncharged> {
        self.checked(Mark::None)
    }
    fn serialize_struct_variant(
        mut self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self, Uncharged> {
        use std::fmt::Write as _;
        write!(self.path, ".{variant}").unwrap();
        self.serialize_struct(variant, len)
    }
}

macro_rules! sequences {
    ($($trait:ident::$method:ident),* $(,)?) => {
        $(
            impl $trait for Walk<'_> {
                type Ok = ();
                type Error = Uncharged;

                fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Uncharged> {
                    self.child("[]", value)
                }
                fn end(self) -> Result<(), Uncharged> { Ok(()) }
            }
        )*
    };
}

sequences! {
    SerializeSeq::serialize_element, SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
}

impl SerializeMap for Walk<'_> {
    type Ok = ();
    type Error = Uncharged;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Uncharged> {
        self.child("{key}", key)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Uncharged> {
        self.child("{value}", value)
    }
    fn end(self) -> Result<(), Uncharged> {
        Ok(())
    }
}

macro_rules! structs {
    ($($trait:ident),* $(,)?) => {
        $(
            impl $trait for Walk<'_> {
                type Ok = ();
                type Error = Uncharged;

                fn serialize_field<T: Serialize + ?Sized>(
                    &mut self, key: &'static str, value: &T,
                ) -> Result<(), Uncharged> {
                    self.field(key, value)
                }
                fn end(self) -> Result<(), Uncharged> { Ok(()) }
            }
        )*
    };
}

structs!(SerializeStruct, SerializeStructVariant);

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
    let mut seen = BTreeSet::new();
    Output {
        package: &output.package,
        template_format: output.template_format,
        inventory: &output.inventory,
        coverage: &output.coverage,
        diagnostics: &output.diagnostics,
        diagnostic_counts_by_code: &output.diagnostic_counts_by_code,
        diagnostic_counts_by_severity: output.diagnostic_counts_by_severity,
    }
    .serialize(Walk {
        path: "$".to_owned(),
        seen: &mut seen,
        mark: Mark::None,
    })
    .unwrap_or_else(|error| panic!("{label}: {error}"));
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
    // `RFM_ACCESS_BUDGET_SAMPLE` names one sample file to check; without it, the fetched corpus
    // samples are checked.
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
fn writing_gate_rejects_unmarked_values_at_their_field() {
    #[derive(Serialize)]
    struct Unmarked {
        scalar: &'static str,
        list: [u8; 2],
    }

    let mut seen = BTreeSet::new();
    let mut walk = Walk {
        path: "$".to_owned(),
        seen: &mut seen,
        mark: Mark::None,
    };
    let unmarked = Unmarked {
        scalar: "private test text",
        list: [0, 1],
    };
    for (field, failure) in [
        ("scalar", walk.field("scalar", &unmarked.scalar)),
        ("list", walk.field("list", &unmarked.list)),
    ] {
        assert_eq!(
            failure.unwrap_err().to_string(),
            format!("missing or misplaced retention tag at $.{field}")
        );
    }
}

#[test]
fn serialized_output_uses_only_allowed_field_types() {
    // An absent field can evade the writing gate, and aliases evade Clippy.
    let allowed: BTreeSet<_> = "\
        bool i64 u8 u64 usize Option BudgetUsed Kept KeptList KeptMap \
        Counts Coverage DiagnosticKey Diagnostics DocumentPath PartKind SeverityCounts \
        Control ControlDefault DataMacro Design DesignProperty Event EventHandler EventOwner \
        ExternalSource Field GroupLevel HeldAs IgnoredText Index IndexField Inventory \
        InventoryCounts InventoryCoverage InventoryEntry InventoryKind LinkedTable Macro Module \
        NamedObject NavigationPane NotRead Package Part Query Relationship RelationshipField \
        Report Section SourceInfo SqlSource \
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
fn dependency_versions_match_the_bounds_audit() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("Cargo.lock");
    let lock = BufReader::new(std::fs::File::open(path).unwrap());
    let mut dependency = None;
    let mut locked = Vec::new();
    for line in lock.lines() {
        let line = line.unwrap();
        match line.as_str() {
            "[[package]]" => dependency = None,
            "name = \"hashbrown\"" => dependency = Some("hashbrown"),
            "name = \"indexmap\"" => dependency = Some("indexmap"),
            "name = \"roxmltree\"" => dependency = Some("roxmltree"),
            "name = \"zip\"" => dependency = Some("zip"),
            _ => {
                if let Some(version) = line
                    .strip_prefix("version = \"")
                    .and_then(|value| value.strip_suffix('"'))
                    && let Some(name) = dependency.take()
                {
                    locked.push((name, version.to_owned()));
                }
            }
        }
    }
    locked.sort_unstable();
    let versions: Vec<_> = locked
        .iter()
        .map(|(name, version)| (*name, version.as_str()))
        .collect();
    assert_eq!(
        versions,
        [
            ("hashbrown", "0.17.2"),
            ("indexmap", "2.14.2"),
            ("roxmltree", "0.21.2"),
            ("zip", "9.9.0"),
        ],
        "See Inventory bounds in docs/sources/access.md. Re-review the audit tables and ZIP \
         directory retention bound against the new dependency source."
    );
}

#[test]
fn zip_metadata_layout_matches_the_directory_retention_bound() {
    use std::mem::{align_of, size_of};
    use zip::read::{ZipArchiveMetadata, ZipFileEntry};
    use zip::{ExtraField, HasZipMetadata};

    fn entry_sizes<A, T, F>(
        _: for<'a> fn(&'a A) -> &'a T,
        _: for<'a> fn(&'a T) -> &'a F,
    ) -> (usize, usize, usize, usize) {
        (
            size_of::<T>(),
            align_of::<T>(),
            size_of::<(usize, Box<[u8]>, T)>(),
            size_of::<F>(),
        )
    }

    let (record, alignment, map_entry, fields) = entry_sizes(
        <ZipFileEntry<'_> as HasZipMetadata>::get_metadata,
        |entry| &entry.extra_fields,
    );
    let actual = [
        record,
        alignment,
        map_entry,
        size_of::<ExtraField>(),
        fields,
        size_of::<ZipArchiveMetadata>(),
        size_of::<Box<[u8]>>(),
        size_of::<usize>(),
    ];
    let audited = [136, 8, 160, 48, 16, 160, 16, 8];
    if cfg!(target_pointer_width = "64") {
        assert_eq!(actual, audited);
    } else {
        assert!(
            actual
                .into_iter()
                .zip(audited)
                .all(|(size, bound)| size <= bound)
        );
    }
}

fn visit_access_sources(mut visit: impl FnMut(&Path, &str)) {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![src];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                visit(&path, &std::fs::read_to_string(&path).unwrap());
            }
        }
    }
}

#[test]
fn shared_coverage_rows_are_only_named_at_the_charged_boundary() {
    // Clippy catches type annotations and imports, but not a fully qualified
    // struct literal with an inferred type.
    let boundary = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("coverage")
        .join("xml_scan")
        .join("finish.rs");
    visit_access_sources(|path, source| {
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
    let values = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("values.rs");
    let count = |source: &str| {
        source
            .split_whitespace()
            .collect::<String>()
            .matches(".observe(ExternalSource::Undecided")
            .count()
    };
    visit_access_sources(|path, source| {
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
    visit_access_sources(|path, source| {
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
