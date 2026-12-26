use rfm_bounded::budget::{Budget, Spent};
use rfm_ir::data_app::{AccessType, OrderTerm, RegionalSettings};
use rfm_ir::{Diagnostic, Diagnostics};
use serde::{Deserialize, Deserializer};

use crate::codes;
use crate::working::{BTreeMap, String, Vec};

/// Engine metadata for views and table fields, and optional plan metadata for tables.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// Name of the template without its extension.
    pub package: String,
    /// Regional settings for display formatting.
    pub regional: Option<RegionalSettings>,
    /// Saved queries and SQL list sources, indexed by their source IDs.
    pub views: BTreeMap<String, ViewSource>,
    /// Engine types indexed by exact table and field name. Used only for untyped inventory fields.
    pub table_types_from_engine: BTreeMap<String, BTreeMap<String, AccessType>>,
    /// A table's row-version column, when specified.
    pub row_versions: BTreeMap<String, String>,
    package_sha256: Option<String>,
    skipped_metadata: Vec<String>,
}

/// The captured metadata of a view.
#[derive(Debug, Clone)]
pub enum ViewSource {
    /// The engine read the view.
    Read {
        /// Fields in engine order.
        columns: Vec<SourceColumn>,
        /// Stated ordering when not available from a design.
        order: Vec<OrderTerm>,
    },
    /// The engine could not read the view: safe reason and optional engine error.
    NotJudged(&'static str, Option<i32>),
}

/// An engine-reported field, with its read representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceColumn {
    /// Field name.
    pub name: String,
    /// Field type.
    pub access_type: AccessType,
    /// The reader preserves its decimal digits.
    pub exact: bool,
    /// Added for an aggregate, not authored in the source.
    pub generated_for_aggregate: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineSources {
    version: u32,
    package_sha256: Option<String>,
    entities: BTreeMap<String, EngineEntity>,
    complete: bool,
    regional: Option<RegionalSettings>,
    #[serde(default)]
    row_versions: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineEntity {
    columns: Option<Vec<EngineColumn>>,
    #[serde(default)]
    order: Vec<OrderTerm>,
    not_judged: Option<String>,
    engine_error_number: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineColumn {
    name: String,
    #[serde(rename = "type")]
    code: u32,
    size: i32,
    precision: Option<u8>,
    scale: Option<u8>,
    #[serde(default)]
    generated_for_aggregate: bool,
}

impl<'de> Deserialize<'de> for Sources {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_engine(EngineSources::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

impl Sources {
    #[expect(
        clippy::disallowed_methods,
        reason = "budgeted forms diagnostics for the engine record"
    )]
    pub(super) fn diagnostics_in(&self, budget: &Budget) -> Result<Diagnostics, Spent> {
        let mut diagnostics = Diagnostics::new();
        for message in budget.visits(&self.skipped_metadata) {
            budget.output_records::<Diagnostic>(1)?;
            diagnostics.push(Diagnostic::warning(
                codes::SKIPPED_ENGINE_METADATA,
                budget.own(message?)?,
            ));
        }
        Ok(diagnostics)
    }

    pub(super) fn regional_in(&self, budget: &Budget) -> Result<Option<RegionalSettings>, Spent> {
        let Some(settings) = &self.regional else {
            return Ok(None);
        };
        for text in [
            &settings.locale_name,
            &settings.decimal,
            &settings.grouping_symbol,
            &settings.grouping,
            &settings.negative_sign,
            &settings.currency_symbol,
            &settings.currency_decimal,
            &settings.currency_grouping_symbol,
            &settings.currency_grouping,
            &settings.date_separator,
            &settings.short_date,
            &settings.long_date,
            &settings.time_separator,
            &settings.long_time,
            &settings.short_time,
            &settings.am,
            &settings.pm,
        ] {
            budget.charge_text(text.len())?;
        }
        for list in [
            &settings.months,
            &settings.months_short,
            &settings.days,
            &settings.days_short,
        ] {
            for text in list {
                budget.record::<String>()?;
                budget.charge_text(text.len())?;
            }
        }
        Ok(Some(settings.clone()))
    }

    /// Associate the engine record with a template's file stem.
    #[must_use]
    pub fn with_package(mut self, stem: &str) -> Self {
        self.package = stem.to_owned();
        self
    }

    /// The package digest of a complete version 2 record; version 1 is unbound.
    #[must_use]
    pub fn package_sha256(&self) -> Option<&str> {
        self.package_sha256.as_deref()
    }

    fn from_engine(engine: EngineSources) -> Result<Self, String> {
        let package_sha256 = match (engine.version, engine.complete) {
            (1, true) => None,
            (2, true) if engine.regional.is_some() && engine.package_sha256.is_some() => {
                engine.package_sha256
            }
            _ => return Err("Expected a complete version 1 or 2 engine file.".into()),
        };
        let mut views = BTreeMap::new();
        let mut table_types_from_engine = BTreeMap::new();
        let mut skipped_metadata = Vec::new();
        for (id, entity) in engine.entities {
            if let Some(table) = id.strip_prefix("table:") {
                if let (Some(columns), None) = (entity.columns, entity.not_judged) {
                    let mut types = BTreeMap::new();
                    for column in columns {
                        let access_type = match engine_type(&column) {
                            Ok(access_type) => access_type,
                            Err(error) => {
                                skipped_metadata.push(format!(
                                    "{id:?}, field {:?}, property `type`: {error}",
                                    column.name
                                ));
                                continue;
                            }
                        };
                        if types.insert(column.name, access_type).is_some() {
                            return Err("Duplicate engine column in a table.".into());
                        }
                    }
                    table_types_from_engine.insert(table.to_owned(), types);
                }
                continue;
            }
            if !(id.starts_with("query:") || id.starts_with("rowsource:")) {
                skipped_metadata.push(format!(
                    "Engine property `entities` skips {id:?}: unrecognised entity prefix."
                ));
                continue;
            }
            let view = match (entity.columns, entity.not_judged) {
                (Some(columns), None) if !columns.is_empty() => {
                    let order = entity.order;
                    match columns
                        .into_iter()
                        .map(SourceColumn::from_engine)
                        .collect::<Result<_, _>>()
                    {
                        Ok(columns) => ViewSource::Read { columns, order },
                        Err(_) => ViewSource::NotJudged("Unsupported field type", None),
                    }
                }
                (Some(_), None) => ViewSource::NotJudged("The engine gave no fields", None),
                (None, Some(reason)) => ViewSource::NotJudged(
                    match (reason.as_str(), entity.engine_error_number) {
                        ("failed", Some(3085)) => {
                            "The query calls a function that the engine does not have outside Access"
                        }
                        ("parameters", _) => "The query needs parameters",
                        _ => "The engine did not read this source",
                    },
                    entity.engine_error_number,
                ),
                _ => {
                    return Err(
                        "Expected columns or a reason the engine could not read them.".into(),
                    );
                }
            };
            views.insert(id, view);
        }
        Ok(Self {
            package: String::new(),
            regional: engine.regional,
            views,
            table_types_from_engine,
            row_versions: engine.row_versions,
            package_sha256,
            skipped_metadata,
        })
    }
}

impl SourceColumn {
    fn from_engine(column: EngineColumn) -> Result<Self, String> {
        let access_type = engine_type(&column)?;
        let exact = matches!(
            access_type,
            AccessType::Currency | AccessType::LargeNumber | AccessType::Decimal { .. }
        );
        Ok(Self {
            name: column.name,
            access_type,
            exact,
            generated_for_aggregate: column.generated_for_aggregate,
        })
    }
}

fn engine_type(column: &EngineColumn) -> Result<AccessType, String> {
    Ok(match column.code {
        1 => AccessType::YesNo,
        2 => AccessType::Byte,
        3 => AccessType::Integer,
        4 => AccessType::LongInteger,
        5 => AccessType::Currency,
        6 => AccessType::Single,
        7 => AccessType::Double,
        8 => AccessType::DateTime,
        10 | 18 => AccessType::ShortText {
            size: text_width(column.size)?,
        },
        11 => AccessType::OleObject,
        12 => AccessType::LongText { rich: false },
        15 => AccessType::ReplicationId,
        16 => AccessType::LargeNumber,
        20 => AccessType::Decimal {
            precision: column
                .precision
                .ok_or("Missing engine decimal precision.")?,
            scale: column.scale.ok_or("Missing engine decimal scale.")?,
        },
        26 => AccessType::DateTimeExtended,
        101 => AccessType::Attachment,
        102..=109 => AccessType::MultiValued,
        code => return Err(format!("Unsupported engine field type {code}.")),
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "checked conversion of a field width"
)]
fn text_width(size: i32) -> Result<u16, &'static str> {
    u16::try_from(size).map_err(|_| "Invalid engine text width.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_codes_keep_types_and_exact_digits() {
        let map = |code| {
            SourceColumn::from_engine(EngineColumn {
                name: "value".into(),
                code,
                size: 20,
                precision: Some(28),
                scale: Some(10),
                generated_for_aggregate: false,
            })
        };
        for (code, expected, exact) in [
            (1, AccessType::YesNo, false),
            (2, AccessType::Byte, false),
            (3, AccessType::Integer, false),
            (4, AccessType::LongInteger, false),
            (5, AccessType::Currency, true),
            (6, AccessType::Single, false),
            (7, AccessType::Double, false),
            (8, AccessType::DateTime, false),
            (10, AccessType::ShortText { size: 20 }, false),
            (11, AccessType::OleObject, false),
            (12, AccessType::LongText { rich: false }, false),
            (15, AccessType::ReplicationId, false),
            (16, AccessType::LargeNumber, true),
            (18, AccessType::ShortText { size: 20 }, false),
            (
                20,
                AccessType::Decimal {
                    precision: 28,
                    scale: 10,
                },
                true,
            ),
            (26, AccessType::DateTimeExtended, false),
            (101, AccessType::Attachment, false),
        ] {
            let actual = map(code).unwrap();
            assert_eq!((actual.access_type, actual.exact), (expected, exact));
        }
        for code in 102..=109 {
            assert_eq!(map(code).unwrap().access_type, AccessType::MultiValued);
        }
        assert!(map(0).is_err());
    }

    #[test]
    fn the_engine_file_supplies_view_columns_not_table_fields() {
        const ENGINE: &str = include_str!("../../../testkit/fixtures/access/forms/engine.json");
        let sources: Sources = serde_json::from_str(ENGINE).unwrap();
        let ViewSource::Read { columns, .. } = &sources.views["query:qParts"] else {
            panic!("expected a read view");
        };
        assert!(columns.iter().any(|column| {
            column.name == "PartNumber"
                && column.access_type == AccessType::LargeNumber
                && column.exact
        }));
        let ViewSource::Read { order, .. } = &sources.views["rowsource:F1.FindPart"] else {
            panic!("expected a read list source");
        };
        assert_eq!(
            order,
            &[OrderTerm {
                field: "PartName".into(),
                descending: false
            }]
        );
        assert!(!sources.views.contains_key("table:Parts"));
    }

    #[test]
    fn the_reference_and_engine_use_the_same_regional_settings() {
        const ENGINE: &str = include_str!("../../../testkit/fixtures/access/forms/engine.json");
        const REFERENCE: &str = include_str!("../../../testkit/fixtures/access/forms/access.json");
        let sources: Sources = serde_json::from_str(ENGINE).unwrap();
        let reference: rfm_ir::reference::Reference = serde_json::from_str(REFERENCE).unwrap();
        assert!(sources.regional.is_some());
        assert_eq!(sources.regional, reference.regional);
    }

    #[test]
    fn regional_metadata_counts_toward_the_projection_budget() {
        const ENGINE: &str = include_str!("../../../testkit/fixtures/access/forms/engine.json");
        let mut sources: Sources = serde_json::from_str(ENGINE).unwrap();
        let budget = Budget::new(8192, u64::MAX);
        assert_eq!(sources.regional_in(&budget).unwrap(), sources.regional);

        sources.regional.as_mut().unwrap().months[0] = "invented".repeat(8192);
        assert!(matches!(
            sources.regional_in(&Budget::new(8192, u64::MAX)),
            Err(Spent::Bytes { limit: 8192 })
        ));
    }

    #[test]
    fn an_unavailable_view_never_supplies_substitute_columns() {
        let sources: Sources = serde_json::from_str(r#"{
            "version": 1, "complete": true, "entities": {
                "query:Example": {"notJudged": "engine entity unavailable", "engineError": "unreadable"}
            }
        }"#).unwrap();
        assert!(matches!(
            sources.views["query:Example"],
            ViewSource::NotJudged(..)
        ));
    }
}
