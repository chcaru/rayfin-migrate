//! The measures a filter control on Measure Names lists: its database domain.
//!
//! [`SemanticModel::measure_names_domain`] derives, from the workbook alone, the list Tableau
//! offers in a filter control on Measure Names: every member's id, as Tableau writes it in a
//! member of the filter, its label and its place in the list. The list is the union of four
//! sets of the filter's data source:
//!
//! 1. **Columns** (the connection's metadata records): every column whose role is measure (the
//!    declared role, else measure when the record's type is real or integer), not hidden, whose
//!    record aggregates by `Sum`, as `sum:`. A column declared numeric over a record of the other
//!    numeric type is a `sum:` too.
//! 2. **Calculations**: every row-level calculation of the data source whose role is measure,
//!    not hidden, with a numeric data type, as `sum:`.
//! 3. **The object count**: the count of rows of the data source's logical table
//!    (`[__tableau_internal_object_id__]`) when that field is not hidden, as `cnt:`, labelled
//!    `Count of` and the table's caption. A hidden one is not listed. A data source with no
//!    logical tables and no object-id column (one saved before Tableau had logical tables) has
//!    the count all the same, of a table Tableau names `Migrated Data`: the id
//!    `[__tableau_internal_object_id__].[cnt:Migrated Data:qk]`, labelled
//!    `Count of Migrated Data`.
//! 4. **The filter's own members** that none of the above lists: an average (`avg:`, labelled
//!    `Avg.` and the field's caption) or an attribute (`attr:`, labelled with the caption) the
//!    saved filter names.
//!
//! A member's label is the Measure Names alias of its id when the data source sets one, else
//! the label above. The list is in the ordinal order of the labels.
//!
//! Established against the database domains Tableau reports for 36 filters on Measure Names in
//! five public workbooks: every id, every label and the order of every list but one, whose two
//! members share a label and whose order Tableau does not keep the same from one list to
//! another. Every branch of the derivation that no such list exercises refuses by name
//! ([`DomainRefusal`]), as do two members with one label and a label with a character outside
//! the Basic Multilingual Plane.
//!
//! The order is the ordinal one (by code point) of the labels, established by 47 more captured
//! lists of six other workbooks, every one in that order but one whose two members share a
//! label: capitals before every small letter, labels equal but for case ordered by the ordinal
//! order of the letters, runs of digits ordered as text and not as numbers, an accented letter
//! after every unaccented one, and characters outside ASCII by code point. A character outside
//! the Basic Multilingual Plane is the one case where the order by code point and the order by
//! UTF-16 code unit can differ; no captured list has one.
//!
//! The count of a data source with no logical tables is established by the 18 captured lists
//! of such data sources, in 14 workbooks, every one of which lists it; no captured list of a
//! data source with an object-id column lists it unless the logical table is itself named
//! `Migrated Data`. A data source with logical tables but no object-id column, or the reverse,
//! is refused.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::NodeId;
use crate::workbook::datasource::Column;
use crate::workbook::reference::unescape_member;
use crate::workbook::{Aggregation, DataSource, DataType, Role, Workbook};

use super::{
    AggregateFunction, CalcLevel, DrawingOrder, Field, FieldKind, FilterKind, SemanticModel,
    WorksheetSemantics,
};

/// The name of the column that identifies a row of a logical table; the field named
/// `[__tableau_internal_object_id__].[<table>]` counts the table's rows.
const OBJECT_ID: &str = "[__tableau_internal_object_id__]";

/// The name Tableau gives the one table of a data source with no logical tables, in the id
/// and the label of its count.
const IMPLIED_TABLE: &str = "Migrated Data";

/// The domain of a worksheet's filter on Measure Names, or why it could not be established.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureDomainEntry {
    /// The worksheet that owns the filter.
    pub worksheet: NodeId,
    /// The filter on Measure Names.
    pub filter: NodeId,
    /// The result of deriving its domain.
    pub domain: MeasureDomain,
    /// The drawing order of a listed domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<DrawingOrder>,
}

/// Whether the measures a control lists could be established.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MeasureDomain {
    /// An established list.
    Listed(MeasureNamesDomain),
    /// The reason the list could not be established.
    Unlisted(UnlistedDomain),
}

/// The measures a filter control on Measure Names lists, in the order it lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeasureNamesDomain {
    /// The filter on Measure Names.
    pub filter: NodeId,
    /// The data source whose measures the control lists.
    pub datasource: String,
    /// The members, in the control's order: the ordinal order of their labels.
    pub members: Vec<DomainMember>,
}

/// One measure a filter control on Measure Names lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DomainMember {
    /// The member as Tableau writes it in the filter, unquoted, for example
    /// `[federated.x].[sum:Sales:qk]`.
    pub id: String,
    /// The label the control shows.
    pub label: String,
    /// The field it aggregates; none for the implied count of a data source with no logical
    /// tables ([`DomainSource::ImpliedCount`]), which no field declares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<NodeId>,
    /// How it aggregates the field: `Sum`, `Avg`, `Attribute` or `Count`.
    pub aggregation: AggregateFunction,
    /// Which set lists it.
    pub source: DomainSource,
}

/// Which of the four sets lists a member of the domain.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DomainSource {
    /// A column of the connection's metadata records.
    Column,
    /// A row-level calculation.
    Calculation,
    /// The count of rows of the logical table.
    ObjectCount,
    /// The count of rows of a data source with no logical tables, which Tableau lists as the
    /// count of a table it names `Migrated Data`.
    ImpliedCount,
    /// A member the saved filter names that no other set lists.
    FilterMember,
}

/// Why the measures a filter control on Measure Names lists are not established.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnlistedDomain {
    /// What is not established.
    pub refusal: DomainRefusal,
    /// What it concerns, as written: a column, a calculation, a member or a data source.
    pub subject: String,
}

impl UnlistedDomain {
    fn new(refusal: DomainRefusal, subject: impl Into<String>) -> Self {
        Self {
            refusal,
            subject: subject.into(),
        }
    }
}

/// A branch of the derivation that no captured list exercises, or a domain it cannot order.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum DomainRefusal {
    /// The filter is not a filter on Measure Names, or its data source is not in the workbook.
    NotMeasureNames,
    /// The worksheet uses another data source, or the filter names another data source's
    /// member.
    Datasources,
    /// The data source has several logical tables.
    Objects,
    /// The data source declares logical tables but no object-id column, or an object-id column
    /// but no logical tables: whether Tableau lists a count is not established.
    ObjectModel,
    /// A column declared with no role over a numeric record.
    NoRole,
    /// A measure column whose data type is not numeric.
    MeasureType,
    /// A column whose declaration sets a default aggregation.
    DeclaredAggregation,
    /// A column declared numeric over a record that is not numeric: what the conversion gives
    /// is not established.
    TextSource,
    /// A column whose record aggregates by anything but `Sum`, or not at all.
    RecordAggregation,
    /// A declared measure column with no metadata record.
    NoRecord,
    /// A measure field that is neither a column, a calculation nor the object count.
    FieldKind,
    /// A calculation whose level is not established.
    CalcLevel,
    /// A calculation with a level-of-detail expression in its closure.
    LodCalc,
    /// A calculation that aggregates or is a table calculation.
    AggregateCalc,
    /// A calculation whose data type is not numeric.
    CalcType,
    /// A calculation whose declaration sets a default aggregation.
    CalcAggregation,
    /// A member the filter names that is neither an average nor an attribute of a field of
    /// the data source.
    SavedMember,
    /// A member the filter names whose field is hidden.
    HiddenMember,
    /// The filter is not a list of members.
    FilterForm,
    /// A name that contains a closing bracket.
    BracketName,
    /// Two sets give one id.
    DuplicateId,
    /// Two members have one label: Tableau's order of them is not established.
    LabelTie,
    /// A label with a character outside the Basic Multilingual Plane, where the order by code
    /// point and the order by UTF-16 code unit can differ: no captured list establishes which
    /// one Tableau's is.
    LabelCollation,
    /// A member's field does not resolve.
    UnresolvedField,
    /// A member does not resolve to the worksheet instance its domain id names.
    InstanceMismatch,
}

impl DomainRefusal {
    /// The refusal's name, as reports write it after `domainMember:`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::NotMeasureNames => "notMeasureNames",
            Self::Datasources => "datasources",
            Self::Objects => "objects",
            Self::ObjectModel => "objectModel",
            Self::NoRole => "noRole",
            Self::MeasureType => "measureType",
            Self::DeclaredAggregation => "declaredAggregation",
            Self::TextSource => "textSource",
            Self::RecordAggregation => "recordAggregation",
            Self::NoRecord => "noRecord",
            Self::FieldKind => "fieldKind",
            Self::CalcLevel => "calcLevel",
            Self::LodCalc => "lodCalc",
            Self::AggregateCalc => "aggregateCalc",
            Self::CalcType => "calcType",
            Self::CalcAggregation => "calcAggregation",
            Self::SavedMember => "savedMember",
            Self::HiddenMember => "hiddenMember",
            Self::FilterForm => "filterForm",
            Self::BracketName => "bracketName",
            Self::DuplicateId => "duplicateId",
            Self::LabelTie => "labelTie",
            Self::LabelCollation => "labelCollation",
            Self::UnresolvedField => "unresolvedField",
            Self::InstanceMismatch => "instanceMismatch",
        }
    }
}

impl SemanticModel {
    /// The measures a filter control on Measure Names lists for filter `filter` of `ws`, in its
    /// order (the module's rule). `workbook` is the source IR, which keeps what the semantic
    /// model does not: each column's metadata record.
    ///
    /// # Errors
    /// [`UnlistedDomain`] when the filter is not on Measure Names, or a branch of the rule that
    /// no capture established would decide a member.
    pub fn measure_names_domain(
        &self,
        ws: &WorksheetSemantics,
        filter: &NodeId,
        workbook: &Workbook,
    ) -> Result<MeasureNamesDomain, UnlistedDomain> {
        let info = self
            .filter(filter)
            .ok_or_else(|| UnlistedDomain::new(DomainRefusal::NotMeasureNames, filter.as_str()))?;
        let names = info
            .field
            .field
            .as_ref()
            .and_then(|id| self.field(id))
            .filter(|field| field.kind == FieldKind::MeasureNames)
            .ok_or_else(|| UnlistedDomain::new(DomainRefusal::NotMeasureNames, filter.as_str()))?;
        let datasource = workbook
            .datasources
            .iter()
            .find(|ds| ds.name == names.datasource)
            .ok_or_else(|| {
                UnlistedDomain::new(DomainRefusal::NotMeasureNames, names.datasource.as_str())
            })?;
        if let Some(other) = ws.datasources.iter().find(|ds| **ds != datasource.name) {
            return Err(UnlistedDomain::new(
                DomainRefusal::Datasources,
                other.as_str(),
            ));
        }
        let mut domain = Derivation::new(self, datasource);
        domain.columns()?;
        domain.calculations_and_objects()?;
        let kind = info.saved.as_ref().unwrap_or(&info.kind);
        domain.filter_members(kind)?;
        Ok(MeasureNamesDomain {
            filter: filter.clone(),
            datasource: datasource.name.clone(),
            members: domain.into_members()?,
        })
    }
}

/// The derivation of one data source's list.
struct Derivation<'a> {
    datasource: &'a DataSource,
    /// The declared columns, by name; the last of two with one name, as a lookup by name.
    declared: BTreeMap<&'a str, &'a Column>,
    /// The semantic fields of the data source, by name.
    fields: BTreeMap<&'a str, &'a Field>,
    /// The Measure Names aliases, by member id.
    aliases: BTreeMap<String, &'a str>,
    /// The names the metadata records list.
    recorded: BTreeSet<&'a str>,
    members: Vec<DomainMember>,
}

impl<'a> Derivation<'a> {
    fn new(model: &'a SemanticModel, datasource: &'a DataSource) -> Self {
        let declared: BTreeMap<&str, &Column> = datasource
            .columns
            .iter()
            .map(|column| (column.name.as_str(), column))
            .collect();
        let fields = model
            .fields
            .iter()
            .filter(|field| field.datasource == datasource.name)
            .map(|field| (field.name.as_str(), field))
            .collect();
        let aliases = declared
            .get("[:Measure Names]")
            .map(|column| {
                column
                    .aliases
                    .iter()
                    .map(|alias| (unescape_member(&alias.key), alias.value.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            datasource,
            declared,
            fields,
            aliases,
            recorded: BTreeSet::new(),
            members: Vec::new(),
        }
    }

    fn field(&self, name: &str) -> Result<NodeId, UnlistedDomain> {
        self.fields
            .get(name)
            .map(|field| field.id.clone())
            .ok_or_else(|| UnlistedDomain::new(DomainRefusal::UnresolvedField, name))
    }

    fn push(
        &mut self,
        id: String,
        label: String,
        field: Option<NodeId>,
        aggregation: AggregateFunction,
        source: DomainSource,
    ) -> Result<(), UnlistedDomain> {
        if self.members.iter().any(|member| member.id == id) {
            return Err(UnlistedDomain::new(DomainRefusal::DuplicateId, id));
        }
        let label = self
            .aliases
            .get(&id)
            .map_or(label, |alias| (*alias).to_owned());
        self.members.push(DomainMember {
            id,
            label,
            field,
            aggregation,
            source,
        });
        Ok(())
    }

    /// Set 1: the columns of the metadata records.
    fn columns(&mut self) -> Result<(), UnlistedDomain> {
        let mut connections = Vec::new();
        collect_connections(self.datasource.connection.as_ref(), &mut connections);
        if let Some(extract) = &self.datasource.extract {
            collect_connections(extract.connection.as_ref(), &mut connections);
        }
        let records: Vec<_> = connections
            .iter()
            .flat_map(|connection| &connection.metadata_records)
            .filter(|record| record.class == "column")
            .collect();
        for record in records {
            let Some(name) = record.values.get("local-name") else {
                continue;
            };
            if !self.recorded.insert(name.as_str()) {
                continue;
            }
            let local_type = record.values.get("local-type").map(String::as_str);
            let declared = self.declared.get(name.as_str()).copied();
            if declared.is_some_and(|column| column.calculation.is_some()) {
                continue;
            }
            let numeric_record = local_type.is_some_and(is_numeric_name);
            let role = match declared {
                Some(column) => match &column.role {
                    Some(role) => role.clone(),
                    None if numeric_record => {
                        return Err(UnlistedDomain::new(DomainRefusal::NoRole, name.as_str()));
                    }
                    None => Role::Dimension,
                },
                None if numeric_record => Role::Measure,
                None => Role::Dimension,
            };
            if role != Role::Measure || declared.is_some_and(|column| column.hidden) {
                continue;
            }
            let declared_type = declared.and_then(|column| column.datatype.as_ref());
            let numeric = declared_type.map_or(numeric_record, is_numeric);
            if !numeric {
                return Err(UnlistedDomain::new(
                    DomainRefusal::MeasureType,
                    name.as_str(),
                ));
            }
            if declared.is_some_and(|column| column.aggregation.is_some()) {
                return Err(UnlistedDomain::new(
                    DomainRefusal::DeclaredAggregation,
                    name.as_str(),
                ));
            }
            let overrides =
                declared_type.is_some_and(|datatype| Some(datatype.as_xml()) != local_type);
            if overrides && !numeric_record {
                return Err(UnlistedDomain::new(
                    DomainRefusal::TextSource,
                    name.as_str(),
                ));
            }
            if record.values.get("aggregation").map(String::as_str)
                != Some(Aggregation::Sum.as_xml())
            {
                return Err(UnlistedDomain::new(
                    DomainRefusal::RecordAggregation,
                    name.as_str(),
                ));
            }
            let inner = inner_name(name)?;
            let label = declared
                .and_then(|column| column.caption.clone())
                .unwrap_or_else(|| inner.to_owned());
            let id = format!("[{}].[sum:{inner}:qk]", self.datasource.name);
            let field = self.field(name)?;
            self.push(
                id,
                label,
                Some(field),
                AggregateFunction::Sum,
                DomainSource::Column,
            )?;
        }
        Ok(())
    }

    /// Sets 2 and 3: the calculations and the object count, from the declared columns.
    fn calculations_and_objects(&mut self) -> Result<(), UnlistedDomain> {
        let objects = self
            .datasource
            .columns
            .iter()
            .filter(|column| column.name.starts_with(OBJECT_ID))
            .count();
        if objects > 1 {
            return Err(UnlistedDomain::new(
                DomainRefusal::Objects,
                self.datasource.name.as_str(),
            ));
        }
        let logical = self
            .datasource
            .object_graph
            .as_ref()
            .is_some_and(|graph| !graph.objects.is_empty());
        if logical != (objects == 1) {
            return Err(UnlistedDomain::new(
                DomainRefusal::ObjectModel,
                self.datasource.name.as_str(),
            ));
        }
        if !logical {
            let id = format!(
                "[{}].{OBJECT_ID}.[cnt:{IMPLIED_TABLE}:qk]",
                self.datasource.name
            );
            self.push(
                id,
                format!("Count of {IMPLIED_TABLE}"),
                None,
                AggregateFunction::Count,
                DomainSource::ImpliedCount,
            )?;
        }
        let datasource = self.datasource;
        for column in &datasource.columns {
            if column.role != Some(Role::Measure) {
                continue;
            }
            let name = column.name.as_str();
            if let Some(table) = name.strip_prefix(OBJECT_ID) {
                if column.hidden {
                    continue;
                }
                let table = table
                    .strip_prefix('.')
                    .ok_or_else(|| UnlistedDomain::new(DomainRefusal::FieldKind, name))?;
                let table = inner_name(table)?;
                let label = format!("Count of {}", column.caption.as_deref().unwrap_or(table));
                let id = format!("[{}].{OBJECT_ID}.[cnt:{table}:qk]", datasource.name);
                let field = self.field(name)?;
                self.push(
                    id,
                    label,
                    Some(field),
                    AggregateFunction::Count,
                    DomainSource::ObjectCount,
                )?;
                continue;
            }
            if column.hidden {
                continue;
            }
            let Some(field) = self.fields.get(name).copied() else {
                return Err(UnlistedDomain::new(DomainRefusal::UnresolvedField, name));
            };
            match field.kind {
                FieldKind::Physical if self.recorded.contains(name) => continue,
                FieldKind::Physical => {
                    return Err(UnlistedDomain::new(DomainRefusal::NoRecord, name));
                }
                FieldKind::Calculated => {}
                _ => return Err(UnlistedDomain::new(DomainRefusal::FieldKind, name)),
            }
            let calc = field
                .calc
                .as_ref()
                .ok_or_else(|| UnlistedDomain::new(DomainRefusal::CalcLevel, name))?;
            match calc.level {
                Some(CalcLevel::RowLevel) if calc.lod.in_closure => {
                    return Err(UnlistedDomain::new(DomainRefusal::LodCalc, name));
                }
                Some(CalcLevel::RowLevel) => {}
                Some(_) => return Err(UnlistedDomain::new(DomainRefusal::AggregateCalc, name)),
                None => return Err(UnlistedDomain::new(DomainRefusal::CalcLevel, name)),
            }
            if column.aggregation.is_some() {
                return Err(UnlistedDomain::new(DomainRefusal::CalcAggregation, name));
            }
            if !column.datatype.as_ref().is_some_and(is_numeric) {
                return Err(UnlistedDomain::new(DomainRefusal::CalcType, name));
            }
            let inner = inner_name(name)?;
            let label = column.caption.clone().unwrap_or_else(|| inner.to_owned());
            let id = format!("[{}].[sum:{inner}:qk]", datasource.name);
            let field = field.id.clone();
            self.push(
                id,
                label,
                Some(field),
                AggregateFunction::Sum,
                DomainSource::Calculation,
            )?;
        }
        Ok(())
    }

    /// Set 4: the members the saved filter names that no other set lists.
    fn filter_members(&mut self, kind: &FilterKind) -> Result<(), UnlistedDomain> {
        let members = match kind {
            FilterKind::Members {
                members, ranges, ..
            } if ranges.is_empty() => members,
            _ => {
                return Err(UnlistedDomain::new(
                    DomainRefusal::FilterForm,
                    self.datasource.name.as_str(),
                ));
            }
        };
        let prefix = format!("[{}].", self.datasource.name);
        for member in members {
            let id = unescape_member(member);
            if self.members.iter().any(|known| known.id == id) {
                continue;
            }
            let Some(rest) = id.strip_prefix(&prefix) else {
                return Err(UnlistedDomain::new(DomainRefusal::Datasources, id));
            };
            let Some((derivation, inner)) = rest
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(":qk]"))
                .and_then(|rest| rest.split_once(':'))
            else {
                return Err(UnlistedDomain::new(DomainRefusal::SavedMember, id));
            };
            let aggregation = match derivation {
                "avg" => AggregateFunction::Avg,
                "attr" => AggregateFunction::Attribute,
                _ => return Err(UnlistedDomain::new(DomainRefusal::SavedMember, id)),
            };
            if inner.contains(']') {
                return Err(UnlistedDomain::new(DomainRefusal::BracketName, id));
            }
            let name = format!("[{inner}]");
            let declared = self.declared.get(name.as_str()).copied();
            if declared.is_some_and(|column| column.hidden) {
                return Err(UnlistedDomain::new(DomainRefusal::HiddenMember, id));
            }
            if aggregation == AggregateFunction::Avg
                && declared.is_some_and(|column| column.calculation.is_some())
            {
                return Err(UnlistedDomain::new(DomainRefusal::SavedMember, id));
            }
            let caption = declared
                .and_then(|column| column.caption.clone())
                .unwrap_or_else(|| inner.to_owned());
            let label = match aggregation {
                AggregateFunction::Avg => format!("Avg. {caption}"),
                _ => caption,
            };
            let field = self.field(&name)?;
            self.push(
                id,
                label,
                Some(field),
                aggregation,
                DomainSource::FilterMember,
            )?;
        }
        Ok(())
    }

    /// The members in the ordinal order of their labels.
    fn into_members(self) -> Result<Vec<DomainMember>, UnlistedDomain> {
        let mut members = self.members;
        members.sort_by(|a, b| a.label.cmp(&b.label));
        if let Some(tie) = members
            .windows(2)
            .find(|pair| pair[0].label == pair[1].label)
        {
            return Err(UnlistedDomain::new(
                DomainRefusal::LabelTie,
                tie[0].label.as_str(),
            ));
        }
        if let Some(member) = members
            .iter()
            .find(|member| member.label.chars().any(|c| u32::from(c) > 0xFFFF))
        {
            return Err(UnlistedDomain::new(
                DomainRefusal::LabelCollation,
                member.label.as_str(),
            ));
        }
        Ok(members)
    }
}

fn collect_connections<'w>(
    connection: Option<&'w crate::workbook::datasource::Connection>,
    out: &mut Vec<&'w crate::workbook::datasource::Connection>,
) {
    let Some(connection) = connection else {
        return;
    };
    out.push(connection);
    for named in &connection.named_connections {
        collect_connections(Some(&named.connection), out);
    }
}

/// A bracketed name without its brackets; a name with a closing bracket inside refuses.
fn inner_name(name: &str) -> Result<&str, UnlistedDomain> {
    let inner = name
        .strip_prefix('[')
        .and_then(|name| name.strip_suffix(']'))
        .unwrap_or(name);
    if inner.contains(']') {
        return Err(UnlistedDomain::new(DomainRefusal::BracketName, name));
    }
    Ok(inner)
}

fn is_numeric(datatype: &DataType) -> bool {
    matches!(datatype, DataType::Real | DataType::Integer)
}

fn is_numeric_name(datatype: &str) -> bool {
    is_numeric(&DataType::from_xml(datatype))
}
