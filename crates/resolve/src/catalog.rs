//! The field catalog: every field of every data source with a stable id.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::semantic::{
    BinDefinition, DataSourceInfo, FIELD, Field, FieldKind, FieldLevel, GroupDefinition, GroupForm,
    GroupMembers, Grouping, InstanceDerivation, MemberMode, ParameterInfo, SetDefinition,
};
use rfm_ir::workbook::datasource::{
    Calculation, Column, ColumnInstance, Connection, DataSource, Dependency, Group, GroupKind,
};
use rfm_ir::workbook::kind::DATASOURCE;
use rfm_ir::workbook::reference::{PARAMETERS_DATASOURCE, bracket, split_bracketed, unbracket};
use rfm_ir::workbook::worksheet::{GroupFilter, SortKind};
use rfm_ir::workbook::{
    Aggregation, CalculationClass, DataType, FieldRef, GroupFilterFunction, VirtualField, Workbook,
};

use crate::names::parse_instance_name;

/// The `forecast-column-type` of the instance naming the generated forecast indicator.
const FORECAST_INDICATOR: &str = "forecast-indicator";

/// The id of field `name` (as written, with brackets) of data source `datasource`.
pub(crate) fn field_id(datasource: &str, name: &str) -> NodeId {
    let segment = match split_bracketed(name) {
        Some(parts) if parts.len() == 1 => unbracket(name),
        _ => name.to_owned(),
    };
    NodeId::root(FIELD, datasource).child(FIELD, &segment)
}

/// Every parameter's value and domain, sorted by field id; the first of two parameters with
/// one name is kept, as the catalog keeps the first field.
pub(crate) fn parameters(workbook: &Workbook) -> Vec<ParameterInfo> {
    let mut out: Vec<ParameterInfo> = Vec::new();
    for parameter in &workbook.parameters {
        let field = field_id(PARAMETERS_DATASOURCE, &parameter.name);
        if out.iter().any(|p| p.field == field) {
            continue;
        }
        out.push(ParameterInfo {
            field,
            source: parameter.id.clone(),
            name: parameter.name.clone(),
            caption: parameter.caption.clone(),
            datatype: parameter.datatype.clone(),
            value: parameter.value.clone(),
            domain_type: parameter.domain_type.clone(),
            members: parameter.members.iter().map(|m| m.value.clone()).collect(),
            range: parameter.range.clone(),
            domain_field: parameter.domain_field.clone(),
            value_field: parameter.value_field.clone(),
        });
    }
    out.sort_by(|a, b| a.field.cmp(&b.field));
    out
}

/// What a bin, a group or a set refers to, as written; resolved once every field is known.
#[derive(Debug, Default)]
pub(crate) struct Structure {
    /// Field names (or column-instance names) of the owner's data source, possibly qualified.
    pub(crate) names: Vec<String>,
    /// Parameter references (`[Parameters].[x]`).
    pub(crate) parameters: Vec<String>,
    /// Formulas (set conditions, top-N orderings).
    pub(crate) expressions: Vec<String>,
}

/// The fields, indexed by id, plus the lookups the resolver needs.
pub(crate) struct Catalog {
    pub(crate) fields: BTreeMap<NodeId, Field>,
    pub(crate) datasources: Vec<DataSourceInfo>,
    /// The formula of every calculated field.
    pub(crate) formulas: BTreeMap<NodeId, String>,
    /// What bins, groups and sets refer to.
    pub(crate) structures: BTreeMap<NodeId, Structure>,
    /// How every group or set field is defined.
    pub(crate) group_forms: BTreeMap<NodeId, GroupForm>,
    /// The base column of every declared column instance, by data source and instance name.
    instance_columns: BTreeMap<(String, String), String>,
    /// (data source, column) named as the base of a forecast-indicator instance.
    forecast_indicators: BTreeSet<(String, String)>,
    captions: BTreeMap<(String, String), BTreeSet<NodeId>>,
    datasource_captions: BTreeMap<String, BTreeSet<String>>,
    /// The data sources whose member aliases are turned off (`aliases enabled='no'`).
    aliases_off: BTreeSet<String>,
}

impl Catalog {
    pub(crate) fn build(workbook: &Workbook) -> Self {
        let mut catalog = Self {
            fields: BTreeMap::new(),
            datasources: Vec::new(),
            formulas: BTreeMap::new(),
            structures: BTreeMap::new(),
            group_forms: BTreeMap::new(),
            instance_columns: BTreeMap::new(),
            forecast_indicators: BTreeSet::new(),
            captions: BTreeMap::new(),
            datasource_captions: BTreeMap::new(),
            aliases_off: BTreeSet::new(),
        };
        let mut parameters_id = None;
        for datasource in &workbook.datasources {
            if datasource.is_parameters || datasource.name == PARAMETERS_DATASOURCE {
                parameters_id.get_or_insert_with(|| datasource.id.clone());
                continue;
            }
            if catalog.has_datasource(&datasource.name) {
                continue;
            }
            catalog.datasources.push(DataSourceInfo {
                id: datasource.id.clone(),
                name: datasource.name.clone(),
                caption: datasource.caption.clone(),
                is_parameters: false,
                start_of_week: datasource.start_of_week.clone(),
                fiscal_year_start: datasource.fiscal_year_start.clone(),
                field_fiscal_year_starts: datasource
                    .columns
                    .iter()
                    .filter_map(|c| Some((c.name.clone(), c.fiscal_year_start.clone()?)))
                    .collect(),
                field_total_using: total_using(workbook, datasource),
                field_default_sorts: default_sorts(datasource),
                default_sorts: Vec::new(),
                default_country: datasource
                    .semantic_values
                    .iter()
                    .find(|v| v.key == "[Country].[Name]")
                    .and_then(|v| location_literal(&v.value)),
                default_state: datasource
                    .semantic_values
                    .iter()
                    .find(|v| v.key == "[State].[Name]")
                    .and_then(|v| location_literal(&v.value)),
            });
            if let Some(caption) = &datasource.caption {
                catalog
                    .datasource_captions
                    .entry(caption.clone())
                    .or_default()
                    .insert(datasource.name.clone());
            }
            let name = datasource.name.as_str();
            if datasource.aliases_enabled == Some(false) {
                catalog.aliases_off.insert(datasource.name.clone());
            }
            for column in &datasource.columns {
                catalog.add_column(name, column);
            }
            for group in &datasource.groups {
                catalog.add_group(name, group);
            }
            for instance in &datasource.column_instances {
                catalog.add_instance(name, instance);
            }
            let mut connections = Vec::new();
            collect_connections(datasource.connection.as_ref(), &mut connections);
            if let Some(extract) = &datasource.extract {
                collect_connections(extract.connection.as_ref(), &mut connections);
            }
            for connection in connections {
                catalog.add_metadata(name, connection);
            }
        }
        // Declarations that appear only in dependency blocks.
        let blocks = workbook
            .worksheets
            .iter()
            .flat_map(|sheet| &sheet.dependencies)
            .chain(workbook.dashboards.iter().flat_map(|d| &d.dependencies))
            .chain(workbook.stories.iter().flat_map(|s| &s.dependencies))
            .chain(&workbook.action_dependencies);
        for block in blocks {
            catalog.add_dependency_block(block);
        }
        catalog.datasources.push(DataSourceInfo {
            id: parameters_id.unwrap_or_else(|| NodeId::root(DATASOURCE, PARAMETERS_DATASOURCE)),
            name: PARAMETERS_DATASOURCE.to_owned(),
            caption: None,
            is_parameters: true,
            start_of_week: None,
            fiscal_year_start: None,
            field_fiscal_year_starts: BTreeMap::new(),
            field_total_using: BTreeMap::new(),
            field_default_sorts: BTreeMap::new(),
            default_sorts: Vec::new(),
            default_country: None,
            default_state: None,
        });
        for parameter in &workbook.parameters {
            catalog.insert(Field {
                id: field_id(PARAMETERS_DATASOURCE, &parameter.name),
                datasource: PARAMETERS_DATASOURCE.to_owned(),
                name: parameter.name.clone(),
                caption: parameter.caption.clone(),
                kind: FieldKind::Parameter,
                datatype: parameter.datatype.clone(),
                role: parameter.role.clone(),
                field_type: parameter.field_type.clone(),
                aggregation: None,
                hidden: false,
                source: Some(parameter.id.clone()),
                local: false,
                depends_on: Vec::new(),
                calc: None,
                set: None,
                grouping: None,
                reachable: false,
                reached_by: Vec::new(),
                geographic_role: None,
                location_matches: BTreeMap::new(),
                territory_from: None,
                aliases: BTreeMap::new(),
                levels: Vec::new(),
            });
        }
        catalog
    }

    /// Adds a field unless one with the same id exists; returns whether it was added.
    fn insert(&mut self, field: Field) -> bool {
        if self.fields.contains_key(&field.id) {
            return false;
        }
        if let Some(caption) = &field.caption {
            self.captions
                .entry((field.datasource.clone(), caption.clone()))
                .or_default()
                .insert(field.id.clone());
        }
        self.fields.insert(field.id.clone(), field);
        true
    }

    fn add_column(&mut self, datasource: &str, column: &Column) {
        let kind = if let Some(generated) = VirtualField::from_name(&column.name) {
            virtual_kind(generated)
        } else if let Some(calculation) = &column.calculation {
            match calculation.class {
                CalculationClass::Bin => FieldKind::Bin,
                CalculationClass::CategoricalBin => FieldKind::Group,
                CalculationClass::Tableau | CalculationClass::Unknown(_) => FieldKind::Calculated,
            }
        } else if column.datatype == Some(DataType::Table) {
            FieldKind::TableCount
        } else {
            FieldKind::Physical
        };
        let id = field_id(datasource, &column.name);
        let grouping = column
            .calculation
            .as_ref()
            .and_then(|calculation| match kind {
                FieldKind::Group => group_definition(datasource, calculation).map(Grouping::Group),
                FieldKind::Bin => bin_definition(datasource, calculation).map(Grouping::Bin),
                _ => None,
            });
        let added = self.insert(Field {
            id: id.clone(),
            datasource: datasource.to_owned(),
            name: column.name.clone(),
            caption: column.caption.clone(),
            kind,
            datatype: column.datatype.clone(),
            role: column.role.clone(),
            field_type: column.field_type.clone(),
            aggregation: column.aggregation.clone(),
            hidden: column.hidden,
            source: Some(column.id.clone()),
            local: false,
            depends_on: Vec::new(),
            calc: None,
            set: None,
            grouping,
            reachable: false,
            reached_by: Vec::new(),
            geographic_role: column.semantic_role.clone(),
            location_matches: column
                .semantic_values
                .iter()
                .filter_map(|v| Some((location_literal(&v.key)?, location_literal(&v.value)?)))
                .collect(),
            territory_from: column.aggregate_role_from.clone(),
            aliases: if self.aliases_off.contains(datasource) {
                BTreeMap::new()
            } else {
                column
                    .aliases
                    .iter()
                    .filter_map(|a| {
                        let member = alias_member(&a.key);
                        (member != a.value).then(|| (member, a.value.clone()))
                    })
                    .collect()
            },
            levels: Vec::new(),
        });
        if !added {
            return;
        }
        let Some(calculation) = &column.calculation else {
            return;
        };
        match kind {
            FieldKind::Calculated => {
                self.formulas
                    .insert(id, calculation.formula.clone().unwrap_or_default());
            }
            FieldKind::Bin | FieldKind::Group => {
                let structure = self.structures.entry(id).or_default();
                structure.names.extend(calculation.column.iter().cloned());
                structure
                    .parameters
                    .extend(calculation.size_parameter.iter().cloned());
            }
            _ => {}
        }
    }

    fn add_group(&mut self, datasource: &str, group: &Group) {
        let kind = match group.kind {
            GroupKind::Set => FieldKind::Set,
            GroupKind::ActionFilter => FieldKind::ActionFilter,
            GroupKind::Inclusions => FieldKind::Inclusions,
            GroupKind::Exclusions => FieldKind::Exclusions,
            GroupKind::CombinedField => FieldKind::CombinedField,
            GroupKind::Other => FieldKind::OtherGroup,
        };
        let id = field_id(datasource, &group.name);
        let set = match (&group.kind, &group.filter) {
            (GroupKind::Set, Some(filter)) => set_definition(datasource, filter),
            _ => None,
        };
        let added = self.insert(Field {
            id: id.clone(),
            datasource: datasource.to_owned(),
            name: group.name.clone(),
            caption: group.caption.clone(),
            kind,
            datatype: None,
            role: None,
            field_type: None,
            aggregation: None,
            hidden: group.hidden,
            source: Some(group.id.clone()),
            local: false,
            depends_on: Vec::new(),
            calc: None,
            set,
            grouping: None,
            reachable: false,
            reached_by: Vec::new(),
            geographic_role: None,
            location_matches: BTreeMap::new(),
            territory_from: None,
            aliases: BTreeMap::new(),
            levels: Vec::new(),
        });
        if added {
            self.group_forms.insert(
                id.clone(),
                GroupForm {
                    function: group
                        .filter
                        .as_ref()
                        .map(|f| f.function.as_xml().to_owned()),
                    builder: group.user.get("ui-builder").cloned(),
                },
            );
        }
        if added && let Some(filter) = &group.filter {
            let structure = self.structures.entry(id).or_default();
            collect_structure(filter, structure);
        }
    }

    fn add_metadata(&mut self, datasource: &str, connection: &Connection) {
        for record in &connection.metadata_records {
            if record.class != "column" {
                continue;
            }
            let Some(local) = record.values.get("local-name") else {
                continue;
            };
            let name = if local.starts_with('[') {
                local.clone()
            } else {
                bracket(local)
            };
            self.insert(Field {
                id: field_id(datasource, &name),
                datasource: datasource.to_owned(),
                name,
                caption: None,
                kind: FieldKind::Physical,
                datatype: record
                    .values
                    .get("local-type")
                    .map(|value| DataType::from_xml(value)),
                role: None,
                field_type: None,
                aggregation: record
                    .values
                    .get("aggregation")
                    .map(|value| Aggregation::from_xml(value)),
                hidden: false,
                source: Some(connection.id.clone()),
                local: false,
                depends_on: Vec::new(),
                calc: None,
                set: None,
                grouping: None,
                reachable: false,
                reached_by: Vec::new(),
                geographic_role: None,
                location_matches: BTreeMap::new(),
                territory_from: None,
                aliases: BTreeMap::new(),
                levels: Vec::new(),
            });
        }
    }

    fn add_dependency_block(&mut self, block: &Dependency) {
        let datasource = block.datasource.as_str();
        if datasource == PARAMETERS_DATASOURCE || !self.has_datasource(datasource) {
            return;
        }
        for column in &block.columns {
            let id = field_id(datasource, &column.name);
            let known = self.fields.contains_key(&id);
            self.add_column(datasource, column);
            self.mark_local(&id, known);
        }
        for group in &block.groups {
            let id = field_id(datasource, &group.name);
            let known = self.fields.contains_key(&id);
            self.add_group(datasource, group);
            self.mark_local(&id, known);
        }
        for instance in &block.column_instances {
            self.add_instance(datasource, instance);
        }
    }

    fn add_instance(&mut self, datasource: &str, instance: &ColumnInstance) {
        self.instance_columns
            .entry((datasource.to_owned(), instance.name.clone()))
            .or_insert_with(|| instance.column.clone());
        if instance.forecast_column_type.as_deref() == Some(FORECAST_INDICATOR) {
            self.forecast_indicators
                .insert((datasource.to_owned(), instance.column.clone()));
        }
    }

    fn mark_local(&mut self, id: &NodeId, known: bool) {
        if !known && let Some(field) = self.fields.get_mut(id) {
            field.local = true;
        }
    }

    /// Whether a data source (not `Parameters`) of this name exists.
    pub(crate) fn has_datasource(&self, name: &str) -> bool {
        self.datasources
            .iter()
            .any(|info| !info.is_parameters && info.name == name)
    }

    /// The data source a qualifier names, by name or by unique caption.
    pub(crate) fn datasource_named(&self, qualifier: &str) -> Option<String> {
        if self.has_datasource(qualifier) {
            return Some(qualifier.to_owned());
        }
        match self.datasource_captions.get(qualifier) {
            Some(names) if names.len() == 1 => names.iter().next().cloned(),
            _ => None,
        }
    }

    /// The field `name` (with brackets) of `datasource`, creating it when it is a field Tableau
    /// generates.
    pub(crate) fn lookup(&mut self, datasource: &str, name: &str) -> Option<NodeId> {
        let id = field_id(datasource, name);
        if self.fields.contains_key(&id) {
            return Some(id);
        }
        let kind = match VirtualField::from_name(name) {
            Some(generated) => virtual_kind(generated),
            None if self
                .forecast_indicators
                .contains(&(datasource.to_owned(), name.to_owned())) =>
            {
                FieldKind::ForecastIndicator
            }
            None => return None,
        };
        if datasource == PARAMETERS_DATASOURCE || !self.has_datasource(datasource) {
            return None;
        }
        self.insert(Field {
            id: id.clone(),
            datasource: datasource.to_owned(),
            name: name.to_owned(),
            caption: None,
            kind,
            datatype: None,
            role: None,
            field_type: None,
            aggregation: None,
            hidden: false,
            source: None,
            local: false,
            depends_on: Vec::new(),
            calc: None,
            set: None,
            grouping: None,
            reachable: false,
            reached_by: Vec::new(),
            geographic_role: None,
            location_matches: BTreeMap::new(),
            territory_from: None,
            aliases: BTreeMap::new(),
            levels: Vec::new(),
        });
        Some(id)
    }

    /// The base column of a declared column instance.
    pub(crate) fn instance_column(&self, datasource: &str, name: &str) -> Option<&str> {
        self.instance_columns
            .get(&(datasource.to_owned(), name.to_owned()))
            .map(String::as_str)
    }

    /// The field a name used outside formulas stands for in `datasource`: a field, or the base
    /// field of a column instance (declared, or by the form of its name).
    pub(crate) fn resolve_name(&mut self, datasource: &str, name: &str) -> Option<NodeId> {
        if let Some(id) = self.lookup(datasource, name) {
            return Some(id);
        }
        if let Some(column) = self.instance_column(datasource, name).map(str::to_owned)
            && let Some(id) = self.lookup(datasource, &column)
        {
            return Some(id);
        }
        let parsed = parse_instance_name(name)?;
        self.lookup(datasource, &parsed.base)
    }

    /// Resolves a possibly qualified name (`[x]` or `[ds].[x]`) relative to `datasource`.
    pub(crate) fn resolve_qualified(&mut self, datasource: &str, name: &str) -> Option<NodeId> {
        if let Some(id) = self.resolve_name(datasource, name) {
            return Some(id);
        }
        let reference = FieldRef::parse(name)?;
        let qualifier = reference.datasource?;
        if qualifier == PARAMETERS_DATASOURCE {
            return self.parameter(&reference.name);
        }
        let owner = self.datasource_named(&qualifier)?;
        self.resolve_name(&owner, &reference.name)
    }

    /// A level of a generated action field's definition (`[qr:Date:ok]`, `[ds].[Region]`):
    /// the field it resolves to and the derivation its name gives. A name that is the field's
    /// own is the field as it is; an instance name the derivation of its prefix (an unknown
    /// prefix kept verbatim); any other name that resolves (a declared instance) is unknown.
    pub(crate) fn resolve_level(&mut self, datasource: &str, name: &str) -> Option<FieldLevel> {
        let field = self.resolve_qualified(datasource, name)?;
        let local = FieldRef::parse(name).map_or_else(|| name.to_owned(), |r| r.name);
        let own = self.fields.get(&field).is_some_and(|f| f.name == local);
        let derivation = if own {
            InstanceDerivation::None
        } else {
            match parse_instance_name(&local) {
                Some(parsed) => crate::names::prefix_derivation(&parsed.prefix).unwrap_or(
                    InstanceDerivation::Unknown {
                        value: parsed.prefix,
                    },
                ),
                None => InstanceDerivation::Unknown { value: local },
            }
        };
        Some(FieldLevel { field, derivation })
    }

    /// The parameter `name` (with brackets), by name or by unique caption.
    pub(crate) fn parameter(&self, name: &str) -> Option<NodeId> {
        let id = field_id(PARAMETERS_DATASOURCE, name);
        if self.fields.contains_key(&id) {
            return Some(id);
        }
        self.by_caption(PARAMETERS_DATASOURCE, &unbracket(name))
    }

    /// The unique field of `datasource` with this caption.
    pub(crate) fn by_caption(&self, datasource: &str, caption: &str) -> Option<NodeId> {
        match self
            .captions
            .get(&(datasource.to_owned(), caption.to_owned()))
        {
            Some(ids) if ids.len() == 1 => ids.iter().next().cloned(),
            _ => None,
        }
    }

    /// The kind of a field.
    pub(crate) fn kind(&self, id: &NodeId) -> Option<FieldKind> {
        self.fields.get(id).map(|field| field.kind)
    }
}

/// The definition of a group of members of one field: `None` when it names several fields or a
/// field instance, or a group has no value.
fn group_definition(datasource: &str, calculation: &Calculation) -> Option<GroupDefinition> {
    let level = one_field(calculation.column.as_deref()?)?;
    let groups = calculation
        .bins
        .iter()
        .map(|bin| {
            Some(GroupMembers {
                value: bin.value.clone()?,
                members: bin.members.clone(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(GroupDefinition {
        level: field_id(datasource, level),
        groups,
        other: calculation.default.clone(),
    })
}

/// The definition of a numeric bin of one field: `None` when its formula is not one field of
/// the data source, or its size parameter is not a parameter.
fn bin_definition(datasource: &str, calculation: &Calculation) -> Option<BinDefinition> {
    let level = one_field(calculation.formula.as_deref()?.trim())?;
    let size_parameter = match calculation.size_parameter.as_deref() {
        None => None,
        Some(name) => {
            let reference = FieldRef::parse(name)?;
            if reference.datasource.as_deref() != Some(PARAMETERS_DATASOURCE) {
                return None;
            }
            Some(field_id(PARAMETERS_DATASOURCE, &reference.name))
        }
    };
    Some(BinDefinition {
        level: field_id(datasource, level),
        size: calculation.size.clone(),
        size_parameter,
        peg: calculation.peg.clone(),
    })
}

/// The name when it is one bracketed field name, not a field instance.
fn one_field(name: &str) -> Option<&str> {
    (split_bracketed(name)?.len() == 1 && !name.contains(':')).then_some(name)
}

/// The member an alias is keyed by, as its text shows without an alias: a string unquoted
/// (doubled quotes undone), anything else as written (`%null%` for the null member).
fn alias_member(key: &str) -> String {
    let key = key.trim();
    key.strip_prefix('"')
        .and_then(|k| k.strip_suffix('"'))
        .map_or_else(|| key.to_owned(), |k| k.replace("\"\"", "\""))
}

/// A member or place of "Edit Locations" (for example, a country member), unquoted; `None` for `%null%`.
fn location_literal(value: &str) -> Option<String> {
    (value != "%null%").then(|| value.trim_matches('"').to_owned())
}

/// The definition of a set saved as a list of members of one field: the members listed (a
/// `member` or a `union` of them), every member but those listed (`except` of `level-members`
/// and a list), every member (`level-members`), or none (`empty-level`, which names its field
/// in `member` or `level`). `None` for any other definition, and for one naming several fields
/// or a field instance.
fn set_definition(datasource: &str, filter: &GroupFilter) -> Option<SetDefinition> {
    let mut levels = BTreeSet::new();
    let (mode, members) = match filter.function {
        GroupFilterFunction::Member | GroupFilterFunction::Union => {
            let members = set_members(filter, &mut levels)?;
            let mode = if members.is_empty() {
                MemberMode::None
            } else {
                MemberMode::Include
            };
            (mode, members)
        }
        GroupFilterFunction::LevelMembers => {
            levels.insert(filter.level.clone()?);
            (MemberMode::All, Vec::new())
        }
        GroupFilterFunction::EmptyLevel => {
            levels.insert(filter.level.clone().or_else(|| filter.member.clone())?);
            (MemberMode::None, Vec::new())
        }
        GroupFilterFunction::Except => {
            let (first, rest) = filter.children.split_first()?;
            if first.function != GroupFilterFunction::LevelMembers {
                return None;
            }
            levels.insert(first.level.clone()?);
            let mut members = Vec::new();
            for child in rest {
                members.extend(set_members(child, &mut levels)?);
            }
            (MemberMode::Exclude, members)
        }
        _ => return None,
    };
    let mut levels = levels.into_iter();
    let level = levels.next()?;
    if levels.next().is_some() || split_bracketed(&level)?.len() != 1 || level.contains(':') {
        return None;
    }
    Some(SetDefinition {
        level: field_id(datasource, &level),
        mode,
        members,
    })
}

/// The members of a `member` or a `union` of them, with the fields they belong to.
fn set_members(filter: &GroupFilter, levels: &mut BTreeSet<String>) -> Option<Vec<String>> {
    match filter.function {
        GroupFilterFunction::Member => {
            levels.insert(filter.level.clone()?);
            Some(vec![filter.member.clone()?])
        }
        GroupFilterFunction::Union => {
            let mut out = Vec::new();
            for child in &filter.children {
                out.extend(set_members(child, levels)?);
            }
            Some(out)
        }
        _ => None,
    }
}

fn collect_structure(filter: &GroupFilter, structure: &mut Structure) {
    if let Some(level) = &filter.level {
        structure.names.push(level.clone());
    }
    if let Some(count) = &filter.count
        && FieldRef::parse(count).is_some_and(|reference| reference.is_parameter())
    {
        structure.parameters.push(count.clone());
    }
    if let Some(expression) = &filter.expression {
        structure.expressions.push(expression.clone());
    }
    for child in &filter.children {
        collect_structure(child, structure);
    }
}

const fn virtual_kind(field: VirtualField) -> FieldKind {
    match field {
        VirtualField::MeasureNames => FieldKind::MeasureNames,
        VirtualField::MeasureValues | VirtualField::MeasureValuesAlias => FieldKind::MeasureValues,
        VirtualField::Latitude => FieldKind::GeneratedLatitude,
        VirtualField::Longitude => FieldKind::GeneratedLongitude,
        VirtualField::Geometry => FieldKind::GeneratedGeometry,
    }
}

fn collect_connections<'w>(connection: Option<&'w Connection>, out: &mut Vec<&'w Connection>) {
    let Some(connection) = connection else {
        return;
    };
    out.push(connection);
    for named in &connection.named_connections {
        collect_connections(Some(&named.connection), out);
    }
}

/// The fields a data source's default sorts order other than by their own value
/// ([`DataSourceInfo::field_default_sorts`]); a sort by the field itself, or naming no field to
/// sort by, is its natural order and left out.
fn default_sorts(datasource: &DataSource) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for sort in &datasource.default_sorts {
        let (field, kind) = match &sort.kind {
            SortKind::Manual { field, .. } => (field, "manual"),
            SortKind::Alphabetic { .. } | SortKind::Natural { .. } => continue,
            SortKind::Computed { field, using, .. } | SortKind::Shelf { field, using, .. } => {
                match using {
                    Some(using) if using.name != field.name => (field, "computed"),
                    _ => continue,
                }
            }
        };
        out.entry(field.name.clone())
            .or_insert_with(|| kind.to_owned());
    }
    out
}

/// The fields of `datasource` whose totals are not automatic (`column@visual-totals`), by
/// name: as the data source declares them, or as any sheet's copy of the column does.
fn total_using(workbook: &Workbook, datasource: &DataSource) -> BTreeMap<String, String> {
    let copies = workbook
        .worksheets
        .iter()
        .flat_map(|sheet| &sheet.dependencies)
        .chain(workbook.dashboards.iter().flat_map(|d| &d.dependencies))
        .chain(workbook.stories.iter().flat_map(|s| &s.dependencies))
        .filter(|d| d.datasource == datasource.name)
        .flat_map(|d| &d.columns);
    let mut out = BTreeMap::new();
    for column in datasource.columns.iter().chain(copies) {
        if let Some(using) = &column.visual_totals {
            out.entry(column.name.clone())
                .or_insert_with(|| using.clone());
        }
    }
    out
}
