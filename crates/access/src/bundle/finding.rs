use std::num::NonZeroU32;

use serde::ser::SerializeMap as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::{ComplexKind, LinkKind, QueryId, TableId};

/// One versioned finding from the exporter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Version of the exporter that made the finding.
    pub exporter: String,
    /// The closed kind and its details.
    pub detail: FindingDetail,
}

impl Serialize for Finding {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.detail
            .serialize_ordered(Some(&self.exporter), serializer)
    }
}

/// The object holding a field whose engine value type is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ObjectId {
    /// A table.
    Table {
        /// Ordinal assigned to the table.
        table: TableId,
    },
    /// A query.
    Query {
        /// Ordinal assigned to the query.
        query: QueryId,
    },
}

/// What the engine could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFailureObject {
    /// Rows or complex counts for a table whose description is available.
    TableRows {
        /// Ordinal assigned to the listed table.
        table: TableId,
    },
    /// An object not listed in the oracle because its description was unreadable.
    Description {
        /// Engine name of the unlisted object.
        name: String,
        /// Whether the unlisted object is a table or query.
        object_kind: ObjectKind,
    },
}

/// Kinds of object whose description can fail to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    /// A table.
    Table,
    /// A saved query.
    Query,
}

/// Why an engine read could not supply a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailure {
    /// The engine raised an error.
    EngineError {
        /// Engine error number, not its text.
        error: i32,
    },
    /// The hand-over lost a cell rather than returning a database null.
    EmptyHandOver,
    /// The received null count did not match the engine's null count.
    NullCountDisagrees,
}

impl ReadFailure {
    fn fields<S: serde::ser::SerializeMap>(self, map: &mut S) -> Result<(), S::Error> {
        let (cause, error) = match self {
            Self::EngineError { error } => (Cause::EngineError, Some(error)),
            Self::EmptyHandOver => (Cause::EmptyHandOver, None),
            Self::NullCountDisagrees => (Cause::NullCountDisagrees, None),
        };
        map.serialize_entry("cause", &cause)?;
        map.serialize_entry("error", &error)
    }
}

impl Serialize for ReadFailure {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        self.fields(&mut map)?;
        map.end()
    }
}

/// Closed set of exporter findings in version 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingDetail {
    /// Floating point values that are NaN or infinite.
    NotFinite {
        /// Affected table.
        table: TableId,
        /// Affected field.
        field: String,
        /// Number of non-finite values.
        count: u64,
    },
    /// Date values that the engine handed over rounded to the millisecond.
    FinerThanMillisecond {
        /// Affected table.
        table: TableId,
        /// Affected field.
        field: String,
        /// Number of rounded values.
        count: u64,
    },
    /// The table was not exported because it exceeded the configured row limit.
    TableTooLarge {
        /// Affected table.
        table: TableId,
        /// Number of rows.
        count: u64,
        /// Configured limit.
        limit: u64,
    },
    /// The result exceeded the allowed number of rows and was not exported.
    ResultTooLarge {
        /// Affected query.
        query: QueryId,
        /// Exact count if already known; otherwise only that it exceeded the limit is known.
        count: Option<u64>,
        /// Allowed number of rows.
        limit: u64,
    },
    /// Rows or results were omitted because a cell exceeded the byte limit.
    ValueTooLarge {
        /// Object holding the column.
        object: ObjectId,
        /// One-based schema column ordinal.
        column: NonZeroU32,
        /// Number of rows with an oversized cell in this column.
        count: u64,
        /// Largest encoded cell size.
        bytes: u64,
        /// Allowed encoded cell size.
        limit: u64,
    },
    /// Rows or results were omitted because a row exceeded the byte limit.
    RowTooLarge {
        /// Object whose rows were omitted.
        object: ObjectId,
        /// Number of oversized rows.
        count: u64,
        /// Largest encoded row size.
        bytes: u64,
        /// Allowed encoded row size.
        limit: u64,
    },
    /// The table was not exported because a value field has no canonical form.
    NoCanonicalForm {
        /// Affected table.
        table: TableId,
        /// Affected field.
        field: String,
        /// Unsupported engine type code.
        type_code: i32,
    },
    /// A field points to a hidden child table whose values are not in the bundle.
    ComplexField {
        /// Parent table.
        table: TableId,
        /// Name of the field referring to the child.
        field: String,
        /// Kind of child table.
        complex_kind: ComplexKind,
        /// Number of parent rows with an entry.
        parent_rows: u64,
        /// Number of child entries.
        entries: u64,
    },
    /// The engine found a startup macro or form.
    StartsWith {
        /// Whether an AutoExec macro exists.
        r#macro: bool,
        /// Whether a startup form is named.
        form: bool,
    },
    /// The engine stated an unknown field, parameter or result column type.
    UnknownType {
        /// Object holding the field.
        object: ObjectId,
        /// Affected field, parameter or result column.
        field: String,
        /// Unknown engine type code.
        type_code: i32,
    },
    /// The engine's code for the saved query does not describe a known kind.
    UnknownQueryKind {
        /// Affected query.
        query: QueryId,
        /// Unknown query kind code.
        type_code: i32,
    },
    /// A table link was recorded but never followed.
    Link {
        /// Name of the link.
        name: String,
        /// Kind of connection.
        link_kind: LinkKind,
    },
    /// A query has no exported result.
    QueryNotRun {
        /// Affected query.
        query: QueryId,
        /// Why the result is absent; includes an engine number only if the query failed.
        reason: QueryNotRunReason,
    },
    /// The engine could not read table rows or describe an object at all.
    ReadFailed {
        /// Affected object.
        object: ReadFailureObject,
        /// What prevented the read.
        failure: ReadFailure,
    },
    /// The exporter replaced external sources in a query's SQL.
    SourceRedacted {
        /// Affected query.
        query: QueryId,
        /// Number of source literals replaced.
        count: u64,
    },
    /// Access could not provide hidden flags for all relevant objects.
    HiddenNotRead,
    /// The exporter skipped objects that belong to Access itself.
    SystemObjectsSkipped {
        /// Number skipped.
        count: u64,
    },
    /// Forms and reports open at startup on the private copy; zero counts show that none opened.
    OpenedAtStart {
        /// Forms closed without saving.
        forms: u64,
        /// Reports closed without saving.
        reports: u64,
    },
    /// The exporter removed startup properties before Access opened the private copy.
    StartupRemoved {
        /// Removed properties in name order.
        properties: Vec<StartupProperty>,
    },
    /// The exporter removed incidental or connection data from the package.
    PackageCleaned {
        /// Kind of data replaced.
        what: CleaningKind,
        /// Number of replacements.
        count: u64,
    },
}

impl Serialize for FindingDetail {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize_ordered(None, serializer)
    }
}

impl FindingDetail {
    pub(super) fn order_key(&self) -> (FindingTag, Subject<'_>) {
        use FindingTag as K;
        use Subject::{Name, NoObject, Object};
        let table = |table| Object(ObjectId::Table { table });
        let query = |query| Object(ObjectId::Query { query });
        match self {
            Self::NotFinite { table: id, .. } => (K::NotFinite, table(*id)),
            Self::FinerThanMillisecond { table: id, .. } => (K::FinerThanMillisecond, table(*id)),
            Self::TableTooLarge { table: id, .. } => (K::TableTooLarge, table(*id)),
            Self::ResultTooLarge { query: id, .. } => (K::ResultTooLarge, query(*id)),
            Self::ValueTooLarge { object, .. } => (K::ValueTooLarge, Object(*object)),
            Self::RowTooLarge { object, .. } => (K::RowTooLarge, Object(*object)),
            Self::NoCanonicalForm { table: id, .. } => (K::NoCanonicalForm, table(*id)),
            Self::ComplexField { table: id, .. } => (K::ComplexField, table(*id)),
            Self::StartsWith { .. } => (K::StartsWith, NoObject),
            Self::UnknownType { object, .. } => (K::UnknownType, Object(*object)),
            Self::UnknownQueryKind { query: id, .. } => (K::UnknownQueryKind, query(*id)),
            Self::Link { name, .. } => (K::Link, Name(name)),
            Self::QueryNotRun { query: id, .. } => (K::QueryNotRun, query(*id)),
            Self::ReadFailed { object, .. } => match object {
                ReadFailureObject::TableRows { table: id } => (K::ReadFailed, table(*id)),
                ReadFailureObject::Description { name, .. } => (K::ReadFailed, Name(name)),
            },
            Self::SourceRedacted { query: id, .. } => (K::SourceRedacted, query(*id)),
            Self::HiddenNotRead => (K::HiddenNotRead, NoObject),
            Self::SystemObjectsSkipped { .. } => (K::SystemObjectsSkipped, NoObject),
            Self::OpenedAtStart { .. } => (K::OpenedAtStart, NoObject),
            Self::StartupRemoved { .. } => (K::StartupRemoved, NoObject),
            Self::PackageCleaned { .. } => (K::PackageCleaned, NoObject),
        }
    }

    fn serialize_ordered<S: Serializer>(
        &self,
        exporter: Option<&str>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        macro_rules! fields {
            ($kind:ident $(, $key:literal => $value:expr)* $(,)?) => {
                map.serialize_entry("kind", &FindingTag::$kind)?;
                if let Some(exporter) = exporter {
                    map.serialize_entry("exporter", exporter)?;
                }
                $(map.serialize_entry($key, $value)?;)*
            };
        }
        match self {
            Self::NotFinite {
                table,
                field,
                count,
            } => {
                fields!(NotFinite, "table" => table, "field" => field, "count" => count);
            }
            Self::FinerThanMillisecond {
                table,
                field,
                count,
            } => {
                fields!(FinerThanMillisecond, "table" => table, "field" => field, "count" => count);
            }
            Self::TableTooLarge {
                table,
                count,
                limit,
            } => {
                fields!(TableTooLarge, "table" => table, "count" => count, "limit" => limit);
            }
            Self::ResultTooLarge {
                query,
                count,
                limit,
            } => {
                fields!(ResultTooLarge, "query" => query, "count" => count, "limit" => limit);
            }
            Self::ValueTooLarge {
                object,
                column,
                count,
                bytes,
                limit,
            } => {
                fields!(ValueTooLarge);
                object.fields(&mut map)?;
                map.serialize_entry("column", column)?;
                map.serialize_entry("count", count)?;
                map.serialize_entry("bytes", bytes)?;
                map.serialize_entry("limit", limit)?;
            }
            Self::RowTooLarge {
                object,
                count,
                bytes,
                limit,
            } => {
                fields!(RowTooLarge);
                object.fields(&mut map)?;
                map.serialize_entry("count", count)?;
                map.serialize_entry("bytes", bytes)?;
                map.serialize_entry("limit", limit)?;
            }
            Self::NoCanonicalForm {
                table,
                field,
                type_code,
            } => {
                fields!(NoCanonicalForm, "table" => table, "field" => field, "typeCode" => type_code);
            }
            Self::ComplexField {
                table,
                field,
                complex_kind,
                parent_rows,
                entries,
            } => {
                fields!(ComplexField, "table" => table, "field" => field, "complexKind" => complex_kind,
                    "parentRows" => parent_rows, "entries" => entries);
            }
            Self::StartsWith { r#macro, form } => {
                fields!(StartsWith, "macro" => r#macro, "form" => form);
            }
            Self::UnknownType {
                object,
                field,
                type_code,
            } => {
                fields!(UnknownType);
                object.fields(&mut map)?;
                map.serialize_entry("field", field)?;
                map.serialize_entry("typeCode", type_code)?;
            }
            Self::UnknownQueryKind { query, type_code } => {
                fields!(UnknownQueryKind, "query" => query, "typeCode" => type_code);
            }
            Self::Link { name, link_kind } => {
                fields!(Link, "name" => name, "linkKind" => link_kind);
            }
            Self::QueryNotRun { query, reason } => {
                fields!(QueryNotRun, "query" => query, "reason" => &reason.tag());
                if let QueryNotRunReason::Failed { failure } = reason {
                    failure.fields(&mut map)?;
                }
            }
            Self::ReadFailed { object, failure } => {
                fields!(ReadFailed);
                match object {
                    ReadFailureObject::TableRows { table } => {
                        map.serialize_entry("table", table)?
                    }
                    ReadFailureObject::Description { name, object_kind } => {
                        map.serialize_entry("name", name)?;
                        map.serialize_entry("objectKind", object_kind)?;
                    }
                }
                failure.fields(&mut map)?;
            }
            Self::SourceRedacted { query, count } => {
                fields!(SourceRedacted, "query" => query, "count" => count);
            }
            Self::HiddenNotRead => {
                fields!(HiddenNotRead);
            }
            Self::SystemObjectsSkipped { count } => {
                fields!(SystemObjectsSkipped, "count" => count);
            }
            Self::OpenedAtStart { forms, reports } => {
                fields!(OpenedAtStart, "forms" => forms, "reports" => reports);
            }
            Self::StartupRemoved { properties } => {
                fields!(StartupRemoved, "properties" => properties);
            }
            Self::PackageCleaned { what, count } => {
                fields!(PackageCleaned, "what" => what, "count" => count);
            }
        }
        map.end()
    }
}

impl ObjectId {
    fn fields<S: serde::ser::SerializeMap>(self, map: &mut S) -> Result<(), S::Error> {
        match self {
            Self::Table { table } => map.serialize_entry("table", &table),
            Self::Query { query } => map.serialize_entry("query", &query),
        }
    }
}

/// Reasons a saved query did not yield an exported result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum QueryNotRunReason {
    /// A parameter needs an input value.
    Parameters,
    /// An action could change the database.
    Action,
    /// Data-definition statements are not run.
    DataDefinition,
    /// A pass-through query could contact an external service.
    PassThrough,
    /// The crosstab has no fixed headings.
    Crosstab,
    /// A result column has no canonical form.
    ColumnType,
    /// The query kind is not known.
    UnknownKind,
    /// The query names or could reach an external source.
    ExternalSource,
    /// The engine did not demonstrate that unsafe expressions are refused.
    EngineNotSandboxed,
    /// The parameter metadata or the result could not be read.
    Failed {
        /// What prevented the read.
        #[serde(flatten)]
        failure: ReadFailure,
    },
}

impl QueryNotRunReason {
    const fn tag(self) -> Reason {
        match self {
            Self::Parameters => Reason::Parameters,
            Self::Action => Reason::Action,
            Self::DataDefinition => Reason::DataDefinition,
            Self::PassThrough => Reason::PassThrough,
            Self::Crosstab => Reason::Crosstab,
            Self::ColumnType => Reason::ColumnType,
            Self::UnknownKind => Reason::UnknownKind,
            Self::ExternalSource => Reason::ExternalSource,
            Self::EngineNotSandboxed => Reason::EngineNotSandboxed,
            Self::Failed { .. } => Reason::Failed,
        }
    }
}

/// Incidental information replaced in the template package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CleaningKind {
    /// Time of saving.
    SavedAt,
    /// Printer information.
    Printer,
    /// Linked table connection.
    DataSource,
    /// Query connection.
    Connection,
}

/// Startup properties the exporter removes from its private Access copy, in name order.
/// Serialised as Access's own property names (`CustomRibbonID`), not camelCase, because the wire mirrors Access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StartupProperty {
    /// Application icon path.
    AppIcon,
    /// Name of the startup ribbon.
    #[serde(rename = "CustomRibbonID")]
    CustomRibbonId,
    /// Name of the startup form.
    StartupForm,
    /// Name of the startup menu bar.
    StartupMenuBar,
    /// Name of the startup shortcut menu bar.
    StartupShortcutMenuBar,
}

#[derive(Clone, Copy)]
pub(super) enum Subject<'a> {
    NoObject,
    Object(ObjectId),
    Name(&'a str),
}

// This declaration order matches the ordinal order of the serialized tags.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum FindingTag {
    ComplexField,
    FinerThanMillisecond,
    HiddenNotRead,
    Link,
    NoCanonicalForm,
    NotFinite,
    OpenedAtStart,
    PackageCleaned,
    QueryNotRun,
    ReadFailed,
    ResultTooLarge,
    RowTooLarge,
    SourceRedacted,
    StartsWith,
    StartupRemoved,
    SystemObjectsSkipped,
    TableTooLarge,
    UnknownQueryKind,
    UnknownType,
    ValueTooLarge,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Cause {
    EngineError,
    EmptyHandOver,
    NullCountDisagrees,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Reason {
    Parameters,
    Action,
    DataDefinition,
    PassThrough,
    Crosstab,
    ColumnType,
    UnknownKind,
    ExternalSource,
    EngineNotSandboxed,
    Failed,
}

// Track which fields actually appeared so that a finding cannot carry another kind's details.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Wire {
    kind: FindingTag,
    exporter: String,
    #[serde(default, deserialize_with = "present")]
    table: Option<TableId>,
    #[serde(default, deserialize_with = "present")]
    query: Option<QueryId>,
    #[serde(default, deserialize_with = "present")]
    field: Option<String>,
    #[serde(default, deserialize_with = "present")]
    count: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    limit: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    column: Option<NonZeroU32>,
    #[serde(default, deserialize_with = "present")]
    bytes: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    type_code: Option<i32>,
    #[serde(default, deserialize_with = "present")]
    complex_kind: Option<ComplexKind>,
    #[serde(default, deserialize_with = "present")]
    parent_rows: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    entries: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    r#macro: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    form: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    object_kind: Option<ObjectKind>,
    #[serde(default, deserialize_with = "present")]
    link_kind: Option<LinkKind>,
    #[serde(default, deserialize_with = "present")]
    reason: Option<Reason>,
    #[serde(default, deserialize_with = "present")]
    cause: Option<Cause>,
    #[serde(default, deserialize_with = "present")]
    error: Option<Option<i32>>,
    #[serde(default, deserialize_with = "present")]
    forms: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    reports: Option<u64>,
    #[serde(default, deserialize_with = "startup_properties")]
    properties: Option<Vec<StartupProperty>>,
    #[serde(default, deserialize_with = "present")]
    what: Option<CleaningKind>,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn startup_properties<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<StartupProperty>>, D::Error> {
    let names = Vec::<StartupProperty>::deserialize(d)?;
    if names.is_empty() || names.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(de::Error::custom(
            "startup properties must be nonempty, distinct and sorted",
        ));
    }
    Ok(Some(names))
}

impl<'de> Deserialize<'de> for Finding {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut wire = Wire::deserialize(deserializer)?;
        let detail = wire
            .take_detail()
            .ok_or_else(|| de::Error::custom("finding lacks a required member"))?;
        if wire.has_remaining_members() {
            return Err(de::Error::custom("finding has unexpected members"));
        }
        Ok(Self {
            exporter: wire.exporter,
            detail,
        })
    }
}

impl Wire {
    fn take_detail(&mut self) -> Option<FindingDetail> {
        use FindingDetail as F;
        use FindingTag as Kind;

        Some(match self.kind {
            Kind::NotFinite => F::NotFinite {
                table: self.table.take()?,
                field: self.field.take()?,
                count: self.count.take()??,
            },
            Kind::FinerThanMillisecond => F::FinerThanMillisecond {
                table: self.table.take()?,
                field: self.field.take()?,
                count: self.count.take()??,
            },
            Kind::TableTooLarge => F::TableTooLarge {
                table: self.table.take()?,
                count: self.count.take()??,
                limit: self.limit.take()?,
            },
            Kind::ResultTooLarge => F::ResultTooLarge {
                query: self.query.take()?,
                count: self.count.take()?,
                limit: self.limit.take()?,
            },
            Kind::ValueTooLarge => F::ValueTooLarge {
                object: self.object()?,
                column: self.column.take()?,
                count: self.count.take()??,
                bytes: self.bytes.take()?,
                limit: self.limit.take()?,
            },
            Kind::RowTooLarge => F::RowTooLarge {
                object: self.object()?,
                count: self.count.take()??,
                bytes: self.bytes.take()?,
                limit: self.limit.take()?,
            },
            Kind::NoCanonicalForm => F::NoCanonicalForm {
                table: self.table.take()?,
                field: self.field.take()?,
                type_code: self.type_code.take()?,
            },
            Kind::ComplexField => F::ComplexField {
                table: self.table.take()?,
                field: self.field.take()?,
                complex_kind: self.complex_kind.take()?,
                parent_rows: self.parent_rows.take()?,
                entries: self.entries.take()?,
            },
            Kind::StartsWith => F::StartsWith {
                r#macro: self.r#macro.take()?,
                form: self.form.take()?,
            },
            Kind::UnknownType => F::UnknownType {
                object: self.object()?,
                field: self.field.take()?,
                type_code: self.type_code.take()?,
            },
            Kind::UnknownQueryKind => F::UnknownQueryKind {
                query: self.query.take()?,
                type_code: self.type_code.take()?,
            },
            Kind::Link => F::Link {
                name: self.name.take()?,
                link_kind: self.link_kind.take()?,
            },
            Kind::QueryNotRun => F::QueryNotRun {
                query: self.query.take()?,
                reason: self.reason()?,
            },
            Kind::ReadFailed => F::ReadFailed {
                object: self.read_failure_object()?,
                failure: self.failure()?,
            },
            Kind::SourceRedacted => F::SourceRedacted {
                query: self.query.take()?,
                count: self.count.take()??,
            },
            Kind::HiddenNotRead => F::HiddenNotRead,
            Kind::SystemObjectsSkipped => F::SystemObjectsSkipped {
                count: self.count.take()??,
            },
            Kind::OpenedAtStart => F::OpenedAtStart {
                forms: self.forms.take()?,
                reports: self.reports.take()?,
            },
            Kind::StartupRemoved => F::StartupRemoved {
                properties: self.properties.take()?,
            },
            Kind::PackageCleaned => F::PackageCleaned {
                what: self.what.take()?,
                count: self.count.take()??,
            },
        })
    }

    fn has_remaining_members(&self) -> bool {
        !matches!(
            self,
            Self {
                kind: _,
                exporter: _,
                table: None,
                query: None,
                field: None,
                count: None,
                limit: None,
                column: None,
                bytes: None,
                type_code: None,
                complex_kind: None,
                parent_rows: None,
                entries: None,
                r#macro: None,
                form: None,
                name: None,
                object_kind: None,
                link_kind: None,
                reason: None,
                cause: None,
                error: None,
                forms: None,
                reports: None,
                properties: None,
                what: None,
            }
        )
    }

    fn object(&mut self) -> Option<ObjectId> {
        match (self.table.take(), self.query.take()) {
            (Some(table), None) => Some(ObjectId::Table { table }),
            (None, Some(query)) => Some(ObjectId::Query { query }),
            _ => None,
        }
    }

    fn read_failure_object(&mut self) -> Option<ReadFailureObject> {
        if let Some(table) = self.table.take() {
            Some(ReadFailureObject::TableRows { table })
        } else {
            Some(ReadFailureObject::Description {
                name: self.name.take()?,
                object_kind: self.object_kind.take()?,
            })
        }
    }

    fn reason(&mut self) -> Option<QueryNotRunReason> {
        use QueryNotRunReason as R;

        Some(match self.reason.take()? {
            Reason::Parameters => R::Parameters,
            Reason::Action => R::Action,
            Reason::DataDefinition => R::DataDefinition,
            Reason::PassThrough => R::PassThrough,
            Reason::Crosstab => R::Crosstab,
            Reason::ColumnType => R::ColumnType,
            Reason::UnknownKind => R::UnknownKind,
            Reason::ExternalSource => R::ExternalSource,
            Reason::EngineNotSandboxed => R::EngineNotSandboxed,
            Reason::Failed => R::Failed {
                failure: self.failure()?,
            },
        })
    }

    fn failure(&mut self) -> Option<ReadFailure> {
        match (self.cause.take()?, self.error.take()?) {
            (Cause::EngineError, Some(error)) => Some(ReadFailure::EngineError { error }),
            (Cause::EmptyHandOver, None) => Some(ReadFailure::EmptyHandOver),
            (Cause::NullCountDisagrees, None) => Some(ReadFailure::NullCountDisagrees),
            _ => None,
        }
    }
}
