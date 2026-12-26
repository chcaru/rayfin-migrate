//! The writing gate covers the values reached by fixtures. The source checks also
//! cover empty and absent fields and the constructors of shared IR values.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::unwrap_used,
    reason = "the test serializer and source checks use their own scratch storage"
)]

use std::{fmt, fs, path::Path};

use rfm_testkit::powerbi::{FIXTURES, MODEL_FIXTURES};
use serde::ser::{Impossible, SerializeMap, SerializeSeq, SerializeStruct, SerializeTuple};
use serde::{Serialize, Serializer};

use super::{Entry, Error, Inspection, Inventory, Limits, Reader, Scan};
use crate::{Bound, Limit, error::REASONS};

#[test]
fn differing_reads_of_one_definition_part_refuse_the_snapshot() {
    use rfm_testkit::powerbi::{WRAPPER, cli_page};

    let tree = cli_page();
    let mut inspection = Inspection {
        reader: Reader::new(tree.root(), Limits::default()).unwrap(),
        scan: Scan::default(),
        collect_facts: true,
    };
    inspection.reader.definition = Some(Default::default());
    let mut bytes = inspection.reader.read_bytes(WRAPPER).unwrap().to_vec();
    bytes.push(b'\n');
    tree.bytes(WRAPPER, &bytes);
    let Err(error) = inspection.read_definition(Entry::Project) else {
        panic!("different bytes read for the same part must refuse the snapshot")
    };
    assert_eq!(error.reason(), crate::error::Reason::Unavailable);
}

#[derive(Debug)]
struct Uncharged(String);

impl fmt::Display for Uncharged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Uncharged {}

impl serde::ser::Error for Uncharged {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(format!("{message}"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Text,
    List,
}

struct Walk {
    path: String,
    mark: Mark,
    predicate_tag: bool,
}

impl Walk {
    fn root() -> Self {
        Self {
            path: "$".into(),
            mark: Mark::None,
            predicate_tag: false,
        }
    }

    fn child(&self, suffix: &str, value: &(impl Serialize + ?Sized)) -> Result<(), Uncharged> {
        value.serialize(Self {
            path: format!("{}{suffix}", self.path),
            mark: Mark::None,
            predicate_tag: false,
        })
    }

    fn reject(&self) -> Uncharged {
        Uncharged(format!(
            "missing or misplaced retention tag at {}",
            self.path
        ))
    }

    fn require(&self, mark: Mark) -> Result<(), Uncharged> {
        (self.mark == mark)
            .then_some(())
            .ok_or_else(|| self.reject())
    }

    fn field(&self, key: &str, value: &(impl Serialize + ?Sized)) -> Result<(), Uncharged> {
        // Diagnostics and their locations were charged by Budget::finding.
        if self.path != "$" || key != "diagnostics" {
            self.child(&format!(".{key}"), value)?;
        }
        Ok(())
    }
}

macro_rules! scalars {
    ($($method:ident($ty:ty)),+ $(,)?) => {
        $(
            fn $method(self, _: $ty) -> Result<(), Uncharged> {
                self.require(Mark::None)
            }
        )+
    };
}

impl Serializer for Walk {
    type Ok = ();
    type Error = Uncharged;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Impossible<(), Uncharged>;
    type SerializeTupleVariant = Impossible<(), Uncharged>;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Impossible<(), Uncharged>;

    scalars! {
        serialize_bool(bool), serialize_i8(i8), serialize_i16(i16), serialize_i32(i32),
        serialize_i64(i64), serialize_i128(i128), serialize_u8(u8), serialize_u16(u16),
        serialize_u32(u32), serialize_u64(u64), serialize_u128(u128), serialize_f32(f32),
        serialize_f64(f64)
    }

    fn serialize_char(self, _: char) -> Result<(), Uncharged> {
        Err(self.reject())
    }

    fn serialize_str(self, value: &str) -> Result<(), Uncharged> {
        let path = self.path.as_str();
        // Node identifiers and locations use the shared IR types and are charged
        // by Budget::node and Budget::location. The other strings here are static.
        let audited = matches!(path, "$.pages[].id" | "$.pages[].visuals[].id")
            || path.ends_with(".position.document")
            || path.ends_with(".position.path")
            || path.ends_with(".formatting[].object")
            || path.ends_with(".formatting[].property")
            || (path == "$.source.model.kind" && matches!(value, "local" | "external"))
            || ((path.ends_with(".refusedBy") || path == "$.source.model.code")
                && REASONS.iter().any(|reason| reason.code().as_str() == value));
        if audited && self.mark == Mark::None {
            return Ok(());
        }
        self.require(Mark::Text)
    }

    fn serialize_bytes(self, _: &[u8]) -> Result<(), Uncharged> {
        Err(self.reject())
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, _: &T) -> Result<(), Uncharged> {
        // Only fixed-size digests use display formatting in the inventory.
        if matches!(
            self.path.as_str(),
            "$.source.contentKey" | "$.report.resources[].payload.sha256"
        ) {
            self.require(Mark::None)
        } else {
            Err(self.reject())
        }
    }

    fn serialize_none(self) -> Result<(), Uncharged> {
        self.require(Mark::None)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Uncharged> {
        self.require(Mark::None)?;
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), Uncharged> {
        self.require(Mark::None)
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
        self.require(Mark::None)?;
        self.mark = match name {
            "$powerbi::Text" => Mark::Text,
            "$powerbi::List" => Mark::List,
            _ => Mark::None,
        };
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Uncharged> {
        self.require(Mark::None)?;
        self.field(variant, value)
    }

    fn serialize_seq(mut self, _: Option<usize>) -> Result<Self, Uncharged> {
        self.require(Mark::List)?;
        self.mark = Mark::None;
        Ok(self)
    }

    fn serialize_tuple(self, len: usize) -> Result<Self, Uncharged> {
        if self.path == "$.report.themes[].versions" && len == 3 {
            self.require(Mark::None)?;
            Ok(self)
        } else {
            Err(self.reject())
        }
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Uncharged> {
        Err(self.reject())
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Uncharged> {
        Err(self.reject())
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Self, Uncharged> {
        // Serde writes flattened structs as maps; diagnostic counts are an inline array.
        if matches!(
            self.path.as_str(),
            "$.model"
                | "$.model.database"
                | "$.model.definition"
                | "$.model.definition.tableOrder[]"
                | "$.model.tables[]"
                | "$.model.tables[].columns[]"
                | "$.model.tables[].measures[]"
                | "$.model.tables[].hierarchies[]"
                | "$.model.tables[].hierarchies[].levels[]"
                | "$.model.tables[].partitions[]"
                | "$.model.relationships[]"
                | "$.model.context[]"
                | "$.report.themes[]"
                | "$.report.resources[]"
                | "$.pages[]"
                | "$.pages[].visuals[]"
                | "$.bookmarks[]"
                | "$.diagnosticCounts"
        ) {
            self.require(Mark::None)?;
            Ok(self)
        } else {
            Err(self.reject())
        }
    }

    fn serialize_struct(mut self, name: &'static str, _: usize) -> Result<Self, Uncharged> {
        self.require(Mark::None)?;
        self.predicate_tag = name == "Predicate";
        Ok(self)
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Uncharged> {
        Err(self.reject())
    }
}

macro_rules! sequences {
    ($($trait:ident),+) => {
        $(
            impl $trait for Walk {
                type Ok = ();
                type Error = Uncharged;

                fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Uncharged> {
                    self.child("[]", value)
                }

                fn end(self) -> Result<(), Uncharged> { Ok(()) }
            }
        )+
    };
}

sequences!(SerializeSeq, SerializeTuple);

impl SerializeStruct for Walk {
    type Ok = ();
    type Error = Uncharged;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Uncharged> {
        if self.predicate_tag && key == "kind" {
            return match serde_json::to_value(value)
                .ok()
                .as_ref()
                .and_then(|v| v.as_str())
            {
                Some(
                    "in" | "not" | "and" | "or" | "comparison" | "between" | "contains"
                    | "startsWith" | "topN",
                ) => Ok(()),
                _ => Err(self.reject()),
            };
        }
        self.field(key, value)
    }

    fn end(self) -> Result<(), Uncharged> {
        Ok(())
    }
}

impl SerializeMap for Walk {
    type Ok = ();
    type Error = Uncharged;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, _: &T) -> Result<(), Uncharged> {
        Err(self.reject())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, _: &T) -> Result<(), Uncharged> {
        Err(self.reject())
    }

    fn serialize_entry<K: Serialize + ?Sized, V: Serialize + ?Sized>(
        &mut self,
        key: &K,
        value: &V,
    ) -> Result<(), Uncharged> {
        let Ok(serde_json::Value::String(key)) = serde_json::to_value(key) else {
            return Err(self.reject());
        };
        if self.path == "$.diagnosticCounts"
            && !REASONS.iter().any(|reason| reason.code().as_str() == key)
        {
            return Err(self.reject());
        }
        self.field(&key, value)
    }

    fn end(self) -> Result<(), Uncharged> {
        Ok(())
    }
}

fn read(root: &Path, limits: Limits) -> Result<(Inventory, (u64, u64)), Error> {
    let mut inspection = Inspection {
        reader: Reader::new(root, limits)?,
        scan: Scan::default(),
        collect_facts: false,
    };
    let out = inspection.read(Entry::Project)?;
    Ok((out, inspection.reader.budget.spent()))
}

#[test]
fn every_written_value_was_charged_and_the_budget_is_exact() {
    for &(id, build) in FIXTURES.iter().chain(MODEL_FIXTURES) {
        let fixture = build();
        let root = fixture.root();
        let (out, (kept, steps)) = read(root, Limits::default()).unwrap();
        out.serialize(Walk::root())
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        let exact = Limits {
            max_kept_bytes: kept,
            max_steps: steps,
            ..Limits::default()
        };
        let (repeated, _) = read(root, exact).unwrap();
        assert_eq!(
            serde_json::to_vec(&out).unwrap(),
            serde_json::to_vec(&repeated).unwrap(),
            "{id}: exact budget changed the output"
        );
        for (limits, bound, max) in [
            (
                Limits {
                    max_kept_bytes: kept - 1,
                    ..exact
                },
                Bound::KeptBytes,
                kept - 1,
            ),
            (
                Limits {
                    max_steps: steps - 1,
                    ..exact
                },
                Bound::Steps,
                steps - 1,
            ),
        ] {
            let error = read(root, limits).unwrap_err();
            assert_eq!(error.limit(), Some(Limit { bound, max }), "{id}");
        }
    }
}

#[test]
fn the_writing_gate_names_unmarked_values() {
    let walk = Walk::root();
    for (field, failure) in [
        ("text", walk.field("text", &"Example")),
        ("list", walk.field("list", &vec![1_u8])),
    ] {
        assert_eq!(
            failure.unwrap_err().0,
            format!("missing or misplaced retention tag at $.{field}")
        );
    }
}

fn identifier(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[test]
fn output_fields_use_only_audited_types() {
    const ALLOWED: &str = "\
        bool u64 i64 f64 Option Text List NodeId SourceLocation DiagnosticCode Diagnostics Counts \
        ContentKey ModelBinding Project Limit InventoryCounts DiagnosticCounts Coverage IgnoreCounts \
        Ignore ExcludedPart Disposition Report Page LimitRefusal Theme Resource Formatting \
        Filter PageBinding Interaction Visual BindingParameter Field Rectangle Query Content SyncGroup \
        QueryBinding BoundField FieldScope \
        Action Role Sort Projection FieldKind Predicate Boxed ComparisonKind TopDirection \
        SlicerSelection Scalar UndecidedValue AssetRef ActionKind \
        Raster RasterMediaType Bookmark BookmarkOptions BookmarkOrder Measure \
        FieldParameterReportSettings SlowDataSourceSettings ModelCatalog ModelDatabase \
        ModelDefinition ModelTableRef ModelTable ModelColumn ModelMeasure ModelHierarchy ModelLevel \
        ModelColumnRef ModelRelationship ModelPartition ModelContext ModelContextKind";
    for (source, only) in [
        (include_str!("../inventory.rs"), &[][..]),
        (include_str!("../inventory/model.rs"), &[][..]),
        (
            include_str!("../project.rs"),
            &["ModelBinding", "Project", "ContentKey"][..],
        ),
    ] {
        let mut owner = "";
        for (index, line) in source.lines().enumerate() {
            let line = line.trim();
            let line = line.strip_prefix("pub ").unwrap_or(line);
            let location = || format!("{owner}:{}", index + 1);
            if let Some(declaration) = line
                .strip_prefix("struct ")
                .or_else(|| line.strip_prefix("enum "))
            {
                let name = declaration.split([' ', '(']).next().unwrap();
                if only.is_empty() || only.contains(&name) {
                    match declaration.strip_prefix(name).unwrap() {
                        " {" => owner = name,
                        "([u8; 32]);" if name == "ContentKey" => {}
                        "(pub(crate) [u64; REASONS.len()]);" if name == "DiagnosticCounts" => {}
                        _ => panic!("{name}: unrecognized output declaration"),
                    }
                }
            } else if line == "}" {
                owner = "";
            } else if matches!(
                (owner, line),
                (
                    "Page" | "Report" | "Visual",
                    "pub(crate) filter_blocker: Option<DiagnosticCode>,"
                ) | ("Field", "pub(crate) at: At,")
                    | ("Field", "pub(crate) predicate_path: Option<Text>,")
                    | (
                        "SlicerSelection",
                        "pub(crate) binding_blocker: Option<DiagnosticCode>,"
                    )
                    | (
                        "Visual",
                        "pub(crate) advanced_slicer: Option<AdvancedSlicer>,"
                            | "pub(crate) is_group: bool,"
                            | "pub(crate) slicer_objects_read: bool,"
                            | "pub(crate) facts: crate::facts::VisualFacts,"
                    )
                    | ("ModelTable", "pub(crate) calculation_group: bool,")
                    | ("ModelContext", "pub(crate) qna_only: bool,")
                    | ("ModelMeasure", "pub(crate) has_dynamic_format: bool,")
                    | (
                        "ModelColumn",
                        "pub(crate) keep_unique_rows: bool," | "pub(crate) field_parameter: bool,"
                    )
            ) {
                assert_eq!(
                    source.lines().nth(index - 1).unwrap().trim(),
                    "#[serde(skip)]"
                );
            } else if !owner.is_empty()
                && !line.is_empty()
                && !line.starts_with("//")
                && !(line.starts_with("#[") && line.ends_with(']'))
                && line != "},"
                && !line.strip_suffix(" {").is_some_and(identifier)
                && !line.strip_suffix(',').is_some_and(identifier)
            {
                let (field, ty) = if let Some((variant, ty)) = line.split_once('(') {
                    (variant, ty.strip_suffix("),"))
                } else {
                    let (field, ty) = line.split_once(':').unwrap_or(("", ""));
                    (field, ty.trim().strip_suffix(','))
                };
                assert!(
                    identifier(field),
                    "{}: unrecognized output field",
                    location()
                );
                let ty = ty.unwrap_or_else(|| panic!("{}: unrecognized output type", location()));
                if matches!(
                    (owner, field, ty),
                    ("Theme", "versions", "[Text; 3]")
                        | ("Raster", "sha256", "[u8; 32]")
                        | ("Formatting", "object" | "property", "&'static str")
                ) {
                    continue;
                }
                for word in ty.split(['<', '>']).filter(|word| !word.is_empty()) {
                    assert!(
                        ALLOWED.split_whitespace().any(|known| known == word),
                        "{}: `{word}` is outside the retention allow-list",
                        location()
                    );
                }
            }
        }
    }
}

fn visit_production_sources(dir: &Path, visit: &impl Fn(&Path, &str)) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            visit_production_sources(&path, visit);
        } else if entry.file_name() != "budget_tests.rs"
            && path.extension().is_some_and(|ext| ext == "rs")
        {
            let source = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
            visit(
                &path,
                source.split("#[cfg(test)]\nmod tests").next().unwrap(),
            );
        }
    }
}

#[test]
fn shared_values_do_not_bypass_charged_construction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    visit_production_sources(&root, &|path, source| {
        if path != root.join("budget.rs") {
            let compact: String = source.split_whitespace().collect();
            for spelling in [
                "SourceLocation{",
                "SourceLocation::whole_document(",
                "DocumentPath::new(",
                "NodeId::new(",
                "Diagnostic::new(",
            ] {
                assert!(
                    !compact.contains(spelling),
                    "{} bypasses the budget at {spelling}",
                    path.display()
                );
            }
        }
    });
}

#[test]
fn parsing_library_versions_match_the_bounds_audit() {
    const EXPECTED: &[(&str, &str)] = &[
        ("itoa", "1.0.19"),
        ("memchr", "2.8.4"),
        ("serde", "1.0.230"),
        ("serde_core", "1.0.230"),
        ("serde_json", "1.0.157"),
        ("zmij", "1.0.23"),
    ];
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("Cargo.lock");
    let lock = fs::read_to_string(path).unwrap();
    let mut dependency = None;
    let mut locked = Vec::new();
    for line in lock.lines() {
        if line == "[[package]]" {
            dependency = None;
        } else if let Some(name) = line
            .strip_prefix("name = \"")
            .and_then(|value| value.strip_suffix('"'))
        {
            dependency = EXPECTED
                .iter()
                .any(|(expected, _)| name == *expected)
                .then_some(name);
        } else if let Some(version) = line
            .strip_prefix("version = \"")
            .and_then(|value| value.strip_suffix('"'))
            && let Some(name) = dependency.take()
        {
            locked.push((name, version));
        }
    }
    locked.sort_unstable();
    assert_eq!(
        locked.as_slice(),
        EXPECTED,
        "Recheck the bounded scalar decoding in budget.rs before updating these versions."
    );
}

#[test]
fn undecided_content_is_only_set_by_the_shape_vocabulary_rule() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let count = |source: &str| {
        let compact: String = source.split_whitespace().collect();
        [
            "Content::Undecided",
            "Content::{",
            "Content::*",
            "Contentas",
            "=Content;",
        ]
        .iter()
        .map(|spelling| compact.matches(spelling).count())
        .sum::<usize>()
    };
    visit_production_sources(&root, &|path, source| {
        let allowed = if path == root.join("visual.rs") {
            let shape_rule = source
                .split_once("fn tile_shape(")
                .unwrap()
                .1
                .split("\n}\n")
                .next()
                .unwrap();
            assert_eq!(count(shape_rule), 1);
            1
        } else if path == root.join("read.rs") {
            assert!(source.contains("matches!(v.content, Some(Content::Undecided(_)))"));
            1
        } else {
            0
        };
        assert_eq!(
            count(source),
            allowed,
            "{} uses undecided outside the shape rule or counting pass",
            path.display()
        );
    });
}
