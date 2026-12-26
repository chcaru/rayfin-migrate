//! Query fields: one per column instance a sheet uses, with a readable key, the column it is read
//! from, its type, role and title.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::app::{MemberAlias, QueryField, QueryFieldRole, QueryFieldType};
use rfm_ir::semantic::{
    AggregateFunction, DatePart, FieldKind, InstanceDerivation, SemanticModel, ViewRole,
};
use rfm_ir::visual::{AxisPlan, FieldUse, WorksheetPlan};
use rfm_ir::workbook::parameter::Parameter;
use rfm_ir::workbook::reference::unbracket;
use rfm_ir::workbook::{
    Aggregation, DataType, Derivation, FieldRef, OrderingType, TableCalcType, Workbook,
};

use crate::names::{Namespace, camel};

/// The prefix of a column instance truncated as a custom date bin truncates (`twk` for
/// `Week-Trunc`), for the bins the library has a date form for.
fn date_bin_prefix(bin: &Derivation) -> Option<&'static str> {
    Some(match bin {
        Derivation::YearTrunc => "tyr",
        Derivation::QuarterTrunc => "tqr",
        Derivation::MonthTrunc => "tmn",
        Derivation::WeekTrunc => "twk",
        Derivation::DayTrunc => "tdy",
        _ => return None,
    })
}

/// The reference Tableau reports a column instance by (`[datasource].[instance]`), which is also
/// the `fieldId` of a captured column.
#[must_use]
pub fn tableau_id(model: &SemanticModel, field: &FieldUse) -> String {
    instance_id(model, &field.instance)
}

/// The reference Tableau reports a column instance by, from the instance's id.
#[must_use]
pub fn instance_id(model: &SemanticModel, instance: &NodeId) -> String {
    model.instance(instance).map_or_else(
        || instance.as_str().to_owned(),
        |instance| FieldRef::new(Some(&instance.datasource), &instance.name).to_xml(),
    )
}

/// The field's name as the data pane shows it: its caption, else its name.
pub fn display_name(model: &SemanticModel, field: &FieldUse) -> String {
    match model.field(&field.field) {
        Some(f) if f.kind == FieldKind::MeasureNames => "Measure Names".to_owned(),
        Some(f) if f.kind == FieldKind::MeasureValues => "Measure Values".to_owned(),
        Some(f) => f.caption.clone().unwrap_or_else(|| unbracket(&f.name)),
        None => field
            .field
            .segments()
            .last()
            .map_or_else(String::new, |s| unbracket(&s)),
    }
}

/// The title Tableau derives for a field on an axis or a legend; the same rule as the visual
/// planner's default axis title.
fn default_title(model: &SemanticModel, field: &FieldUse) -> String {
    if model
        .field(&field.field)
        .is_some_and(|f| f.kind == FieldKind::MeasureValues)
    {
        return "Value".to_owned();
    }
    let name = display_name(model, field);
    let Some(instance) = model.instance(&field.instance) else {
        return name;
    };
    match &instance.derivation {
        InstanceDerivation::Aggregate { function } => aggregate_title(function, name),
        InstanceDerivation::DateTrunc { part } | InstanceDerivation::DatePart { part } => {
            format!("{} of {name}", part_title(part))
        }
        _ => name,
    }
}

/// The title for an aggregate axis, legend or filter control. Sum stays bare as on axes and
/// legends; the bare Sum title has not been verified for filter controls.
pub(crate) fn aggregate_title(function: &AggregateFunction, name: String) -> String {
    match function {
        AggregateFunction::Avg => format!("Avg. {name}"),
        AggregateFunction::Min => format!("Min. {name}"),
        AggregateFunction::Max => format!("Max. {name}"),
        AggregateFunction::Median => format!("Median {name}"),
        AggregateFunction::Count => format!("Count of {name}"),
        AggregateFunction::CountD => format!("Distinct count of {name}"),
        AggregateFunction::Stdev => format!("Std. dev. of {name}"),
        AggregateFunction::StdevP => format!("Std. dev. (pop.) of {name}"),
        AggregateFunction::Var => format!("Variance of {name}"),
        AggregateFunction::VarP => format!("Variance (pop.) of {name}"),
        _ => name,
    }
}

/// The name Tableau gives a measure as a member of Measure Names: its display name, with its
/// aggregation in words only when it is not the field's default (a field declaring none sums).
#[must_use]
pub fn member_name(model: &SemanticModel, field: &FieldUse) -> String {
    let aggregate = model
        .instance(&field.instance)
        .and_then(|i| match &i.derivation {
            InstanceDerivation::Aggregate { function } => Some(*function),
            _ => None,
        });
    let Some(function) = aggregate else {
        return display_name(model, field);
    };
    let default = model
        .field(&field.field)
        .and_then(|f| f.aggregation.clone())
        .unwrap_or(Aggregation::Sum);
    let is_default = matches!(
        (function, default),
        (AggregateFunction::Sum, Aggregation::Sum)
            | (AggregateFunction::Avg, Aggregation::Avg)
            | (AggregateFunction::Min, Aggregation::Min)
            | (AggregateFunction::Max, Aggregation::Max)
            | (AggregateFunction::Count, Aggregation::Count)
            | (AggregateFunction::CountD, Aggregation::CountD)
            | (AggregateFunction::Median, Aggregation::Median)
            | (AggregateFunction::Attribute, Aggregation::Attribute)
    );
    if is_default {
        display_name(model, field)
    } else {
        default_title(model, field)
    }
}

/// The label Tableau's default tooltip gives a field: the alias the workbook gives the measure as
/// a member of Measure Names, else its display name, with its aggregation in words when it is
/// not the field's default (a measure declaring none sums; a dimension has none, so `Sum of` is
/// written out), and a date part or truncation as `Month of Order Date`. A table calculation
/// computed along other than its field's own addressing says along what
/// ([`addressing_label`]). The forecast indicator is `Forecast indicator`.
#[must_use]
pub fn tooltip_label(model: &SemanticModel, workbook: &Workbook, field: &FieldUse) -> String {
    let declared = model.field(&field.field);
    if declared.is_some_and(|f| f.kind == FieldKind::ForecastIndicator) {
        return "Forecast indicator".to_owned();
    }
    if let Some(alias) = measure_alias(model, workbook, field) {
        return alias;
    }
    let derivation = model.instance(&field.instance).map(|i| &i.derivation);
    if matches!(
        derivation,
        Some(InstanceDerivation::DateTrunc { .. } | InstanceDerivation::DatePart { .. })
    ) {
        return default_title(model, field);
    }
    let sum = matches!(
        derivation,
        Some(InstanceDerivation::Aggregate {
            function: AggregateFunction::Sum
        })
    );
    let sums_by_default = declared.is_some_and(|f| match &f.aggregation {
        Some(aggregation) => *aggregation == Aggregation::Sum,
        None => f.role == Some(rfm_ir::workbook::Role::Measure),
    });
    let label = if sum && !sums_by_default {
        quick_label(
            model,
            field,
            format!("Sum of {}", display_name(model, field)),
        )
    } else {
        quick_label(model, field, member_name(model, field))
    };
    match addressing_label(model, workbook, field) {
        Some(along) => format!("{label} along {along}"),
        None => label,
    }
}

/// The alias the workbook gives a column instance as a member of Measure Names, which Tableau
/// shows wherever it names the measure, on sheets without Measure Names too.
#[must_use]
pub fn measure_alias(
    model: &SemanticModel,
    workbook: &Workbook,
    field: &FieldUse,
) -> Option<String> {
    let instance = model.instance(&field.instance)?;
    let id = tableau_id(model, field);
    let unescape = |s: &str| s.replace('\\', "");
    workbook
        .datasources
        .iter()
        .find(|ds| ds.name == instance.datasource)?
        .columns
        .iter()
        .find(|c| c.name == "[:Measure Names]")?
        .aliases
        .iter()
        .find(|a| unescape(a.key.trim_matches('"')) == unescape(&id))
        .map(|a| a.value.clone())
}

/// What a table-calculation field's instance computes along, as Tableau's default tooltip
/// appends it to the field's label (`Rank along Table (Down)`), when the instance sets an
/// addressing other than the one the field declares; `None` when they agree.
///
/// Read from public workbooks' tooltips: rows and columns are `Table (Across)` and
/// `Table (Down)`, a column in each pane `Pane (Down)`, a specific field its caption. The
/// wording of the other addressings, and the label when the field declares none, are not
/// established; those keep the bare label.
fn addressing_label(
    model: &SemanticModel,
    workbook: &Workbook,
    field: &FieldUse,
) -> Option<String> {
    let setting = model
        .instance(&field.instance)?
        .table_calcs
        .iter()
        .find(|t| t.quick.is_none() && t.field.is_none())?;
    let ordering = setting.ordering.as_ref()?;
    let declared = model.field(&field.field)?;
    let own = workbook
        .datasources
        .iter()
        .find(|ds| ds.name == declared.datasource)?
        .columns
        .iter()
        .find(|c| c.name == declared.name)?
        .calculation
        .as_ref()?
        .table_calc
        .as_ref()?;
    if own == ordering {
        return None;
    }
    Some(match ordering {
        OrderingType::Rows => "Table (Across)".to_owned(),
        OrderingType::Columns => "Table (Down)".to_owned(),
        OrderingType::Unknown(written) if written == "ColumnInPane" => "Pane (Down)".to_owned(),
        OrderingType::Field if setting.addressing.len() <= 1 => {
            let along = setting.ordering_field.as_ref()?.field.as_ref()?;
            let along = model.field(along)?;
            along
                .caption
                .clone()
                .unwrap_or_else(|| unbracket(&along.name))
        }
        _ => return None,
    })
}

/// The label of a quick table calculation as Tableau's default tooltip writes it, around the
/// label of the measure it computes on: a percent of total along the table is
/// `% of Total Sales along Table (Across)` (`(Down)` when it computes down). Other quick
/// calculations, and a percent of total along panes, cells or chosen fields, keep the measure's
/// label: their wording is not established from Tableau's rendered views.
fn quick_label(model: &SemanticModel, field: &FieldUse, label: String) -> String {
    let Some(setting) = model
        .instance(&field.instance)
        .and_then(|i| i.table_calcs.iter().find(|t| t.quick.is_some()))
    else {
        return label;
    };
    let along = match setting.ordering {
        None | Some(OrderingType::Rows) => "Table (Across)",
        Some(OrderingType::Columns) => "Table (Down)",
        _ => return label,
    };
    match setting.quick {
        Some(TableCalcType::PctTotal) => format!("% of Total {label} along {along}"),
        _ => label,
    }
}

pub(crate) const fn part_title(part: &DatePart) -> &'static str {
    match part {
        DatePart::Year => "Year",
        DatePart::Quarter => "Quarter",
        DatePart::Month => "Month",
        DatePart::My => "Month / Year",
        DatePart::Week => "Week",
        DatePart::Weekday => "Weekday",
        DatePart::Day | DatePart::Mdy => "Day",
        DatePart::Hour => "Hour",
        DatePart::Minute => "Minute",
        DatePart::Second => "Second",
    }
}

/// The phrase a field key is derived from: the display name without leading numbering
/// (`1. Sales` → `Sales`), with its aggregation, date part and quick table calculation in words.
fn key_phrase(model: &SemanticModel, field: &FieldUse) -> String {
    let name = strip_numbering(&display_name(model, field));
    let Some(instance) = model.instance(&field.instance) else {
        return name;
    };
    let mut phrase = match &instance.derivation {
        InstanceDerivation::Aggregate { function } => {
            let prefix = match function {
                AggregateFunction::Avg => "avg",
                AggregateFunction::Min => "min",
                AggregateFunction::Max => "max",
                AggregateFunction::Count => "count",
                AggregateFunction::CountD => "count distinct",
                AggregateFunction::Median => "median",
                AggregateFunction::Stdev => "stdev",
                AggregateFunction::StdevP => "stdevp",
                AggregateFunction::Var => "var",
                AggregateFunction::VarP => "varp",
                _ => "",
            };
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix} {name}")
            }
        }
        InstanceDerivation::DatePart { part } => {
            format!("{} of {name}", part_title(part))
        }
        InstanceDerivation::DateTrunc { part } => format!("{name} {}", part_title(part)),
        _ => name,
    };
    if let Some(quick) = instance.table_calcs.iter().find_map(|t| t.quick.as_ref()) {
        let prefix = match quick {
            TableCalcType::PctTotal => "percent of total",
            TableCalcType::CumTotal => "running",
            TableCalcType::Difference => "difference in",
            TableCalcType::PctDiff => "percent difference in",
            TableCalcType::PctValue => "percent of",
            TableCalcType::Rank => "rank of",
            TableCalcType::Pctile => "percentile of",
            TableCalcType::WindowTotal => "moving",
            _ => "calc",
        };
        phrase = format!("{prefix} {phrase}");
    }
    phrase
}

/// The format Tableau gives a field the worksheet does not format, where it is not the type's
/// automatic one: a percent quick table calculation (of total, difference, value or percentile)
/// is a percentage with two decimals (`55.56%`). Tableau's summary data writes such a field with
/// more digits (`55.5556%`), so it is the view's format, not the data's (G2 leaves it unchecked).
fn automatic_format(model: &SemanticModel, instance: &NodeId) -> Option<String> {
    percent_quick(model, instance).then(|| "p0.00%".to_owned())
}

/// Whether a column instance is a percent quick table calculation (of total, difference, value or
/// percentile): its values are ratios, never in its column's units.
fn percent_quick(model: &SemanticModel, instance: &NodeId) -> bool {
    model.instance(instance).is_some_and(|instance| {
        instance
            .table_calcs
            .iter()
            .filter_map(|t| t.quick.as_ref())
            .any(|q| {
                matches!(
                    q,
                    TableCalcType::PctTotal
                        | TableCalcType::PctDiff
                        | TableCalcType::PctValue
                        | TableCalcType::Pctile
                )
            })
    })
}

/// Whether a column instance shows its column's members as they are (a dimension, or `ATTR` of
/// one), so that the column's aliases are what Tableau writes for them.
fn shows_members(model: &SemanticModel, instance: &NodeId) -> bool {
    model.instance(instance).is_some_and(|i| {
        i.table_calcs.is_empty()
            && matches!(
                i.derivation,
                InstanceDerivation::None
                    | InstanceDerivation::Aggregate {
                        function: AggregateFunction::Attribute
                    }
            )
    })
}

/// A column's member aliases where they differ from the member, by the library's member key.
/// Measure Names has none here: its members are measures, labelled by their captions (aliased or
/// not) where the measures are drawn, not by a format of the raw member.
fn member_aliases(column: &rfm_ir::workbook::datasource::Column) -> Vec<MemberAlias> {
    if column.name.trim_matches(['[', ']']) == ":Measure Names" {
        return Vec::new();
    }
    column
        .aliases
        .iter()
        .filter_map(|a| {
            let member = crate::literal::member(&a.key)?.member_key();
            (member != a.value).then(|| MemberAlias {
                member,
                label: a.value.clone(),
            })
        })
        .collect()
}

/// Labels on the parameter's list, not the control's picker or the saved value's alias.
fn parameter_labels(parameter: &Parameter) -> Vec<MemberAlias> {
    let members = parameter
        .members
        .iter()
        .filter_map(|m| Some((&m.value, m.alias.as_ref()?)));
    let aliases = parameter.aliases.iter().map(|a| (&a.key, &a.value));
    let mut labels = BTreeMap::<_, BTreeSet<_>>::new();
    for (value, label) in members.chain(aliases) {
        if let Some(value) = crate::literal::member(value) {
            labels.entry(value.member_key()).or_default().insert(label);
        }
    }
    // A value saved with different labels keeps its own text.
    labels
        .into_iter()
        .filter(|(_, labels)| labels.len() == 1)
        .filter_map(|(member, labels)| {
            Some(MemberAlias {
                member,
                label: (*labels.first()?).clone(),
            })
        })
        .collect()
}

fn strip_numbering(name: &str) -> String {
    let trimmed = name.trim_start();
    let digits = trimmed.len()
        - trimmed
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if let Some(rest) = rest.strip_prefix(['.', ')']) {
            let rest = rest.trim_start();
            if !rest.is_empty() {
                return rest.to_owned();
            }
        }
    }
    name.to_owned()
}

/// The type of the values of a column instance.
#[must_use]
pub fn value_type(model: &SemanticModel, field: &FieldUse) -> QueryFieldType {
    let base = model.field(&field.field);
    match base.map(|f| &f.kind) {
        Some(FieldKind::MeasureValues) => return QueryFieldType::Number,
        Some(FieldKind::MeasureNames) => return QueryFieldType::String,
        // A workbook need not declare Tableau's generated coordinates; they are always numbers.
        Some(FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude) => {
            return QueryFieldType::Number;
        }
        _ => {}
    }
    if let Some(instance) = model.instance(&field.instance) {
        if instance.table_calcs.iter().any(|t| t.quick.is_some()) {
            return QueryFieldType::Number;
        }
        match &instance.derivation {
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Count | AggregateFunction::CountD,
            } => return QueryFieldType::Number,
            InstanceDerivation::DatePart {
                part: DatePart::Mdy,
            }
            | InstanceDerivation::DateTrunc { .. } => return QueryFieldType::Date,
            InstanceDerivation::DatePart { .. } => return QueryFieldType::Number,
            _ => {}
        }
    }
    match base.and_then(|f| f.datatype.as_ref()) {
        Some(DataType::Integer | DataType::Real) => QueryFieldType::Number,
        Some(DataType::Date | DataType::DateTime) => QueryFieldType::Date,
        _ => QueryFieldType::String,
    }
}

/// Whether a number field's values are real rather than integers, as Tableau types them: an
/// average, median, deviation or variance is real, a count or a date part an integer, and
/// otherwise the column's or calculation's own type decides, a calculation with table functions
/// included. A quick table calculation is left undecided (false), as is Measure Values, whose
/// members decide for themselves.
#[must_use]
pub fn is_real(model: &SemanticModel, field: &FieldUse) -> bool {
    if value_type(model, field) != QueryFieldType::Number {
        return false;
    }
    let base = model.field(&field.field);
    if matches!(base.map(|f| &f.kind), Some(FieldKind::MeasureValues)) {
        return false;
    }
    if matches!(
        base.map(|f| &f.kind),
        Some(FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude)
    ) {
        return true;
    }
    if let Some(instance) = model.instance(&field.instance) {
        if instance.has_quick_table_calc() {
            return false;
        }
        match &instance.derivation {
            InstanceDerivation::Aggregate {
                function:
                    AggregateFunction::Avg
                    | AggregateFunction::Median
                    | AggregateFunction::Stdev
                    | AggregateFunction::StdevP
                    | AggregateFunction::Var
                    | AggregateFunction::VarP,
            } => return true,
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Count | AggregateFunction::CountD,
            }
            | InstanceDerivation::DatePart { .. } => return false,
            _ => {}
        }
    }
    matches!(base.and_then(|f| f.datatype.as_ref()), Some(DataType::Real))
}

/// Whether a date field's values carry a time of day: its column or calculation is a `datetime`.
#[must_use]
pub fn is_date_time(model: &SemanticModel, field: &FieldUse) -> bool {
    value_type(model, field) == QueryFieldType::Date
        && matches!(
            model.field(&field.field).and_then(|f| f.datatype.as_ref()),
            Some(DataType::DateTime)
        )
}

/// The type of a captured column (`dataType` of Tableau's summary data).
#[must_use]
pub fn captured_type(data_type: &str) -> Option<QueryFieldType> {
    match data_type {
        "string" | "bool" | "boolean" => Some(QueryFieldType::String),
        "int" | "float" | "real" | "integer" => Some(QueryFieldType::Number),
        "date" | "date-time" | "datetime" => Some(QueryFieldType::Date),
        _ => None,
    }
}

/// The fields of one sheet's query, keyed by column instance.
#[derive(Debug, Clone, Default)]
pub struct QueryFields {
    fields: Vec<QueryField>,
    index: BTreeMap<NodeId, usize>,
    keys: Namespace,
}

impl QueryFields {
    /// One field per column instance the plan uses, in order of first use: rows, columns, then
    /// each layer's channels. Measure Names and Measure Values are fields like any other: the
    /// query returns the members Measure Values holds unpivoted, as Tableau's data has them.
    #[must_use]
    pub fn build(model: &SemanticModel, plan: &WorksheetPlan) -> Self {
        let mut uses: Vec<(&FieldUse, Option<&AxisPlan>, Option<&str>)> = Vec::new();
        for shelf in [&plan.table.rows, &plan.table.columns] {
            for header in &shelf.headers {
                uses.push((&header.field, None, header.format.as_deref()));
            }
            for slot in &shelf.slots {
                for axis in &slot.axes {
                    uses.push((&axis.field, Some(axis), axis.tick_format.as_deref()));
                }
            }
        }

        for layer in &plan.layers {
            let format = |instance: &NodeId| {
                layer
                    .value_formats
                    .iter()
                    .find(|f| &f.instance == instance)
                    .map(|f| f.format.as_str())
            };
            for binding in &layer.channels {
                uses.push((&binding.field, None, format(&binding.field.instance)));
            }
        }

        let mut out = Self {
            keys: Namespace::new(),
            ..Self::default()
        };
        let mut columns = Namespace::open();
        for (field, axis, format) in uses {
            if let Some(&i) = out.index.get(&field.instance) {
                let existing = &mut out.fields[i];
                if existing.tableau_format.is_none() {
                    existing.tableau_format = format.map(str::to_owned);
                }
                continue;
            }
            let title =
                axis.map_or_else(|| default_title(model, field), |a| a.title.default.clone());
            let key = out
                .keys
                .claim(&camel(&key_phrase(model, field), "field"), "Field", "");
            let column = columns.claim(&title, "", " ");
            out.index.insert(field.instance.clone(), out.fields.len());
            out.fields.push(QueryField {
                key,
                instance: field.instance.clone(),
                tableau_id: tableau_id(model, field),
                column: format!("[{}]", column.replace(']', "]]")),
                value_type: value_type(model, field),
                real: is_real(model, field),
                date_time: is_date_time(model, field),
                role: match field.role {
                    ViewRole::Measure => QueryFieldRole::Measure,
                    _ => QueryFieldRole::Dimension,
                },
                title,
                tableau_format: format.map(str::to_owned),
                tableau_format_precision: None,
                column_format: None,
                date_bin: None,
                aliases: Vec::new(),
                automatic_format: false,
            });
        }
        for field in &mut out.fields {
            if field.tableau_format.is_none() {
                field.tableau_format = automatic_format(model, &field.instance);
                field.automatic_format = field.tableau_format.is_some();
            }
        }
        out
    }

    /// Records each field's column default format (see [`QueryField::column_format`]).
    pub fn add_column_formats(&mut self, model: &SemanticModel, workbook: &Workbook, id: &NodeId) {
        for field in &mut self.fields {
            let Some(base) = model
                .instance(&field.instance)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
            else {
                continue;
            };
            let column = workbook
                .datasources
                .iter()
                .find(|ds| ds.name == base.datasource)
                .and_then(|ds| ds.columns.iter().find(|c| c.name == base.name));
            // Tableau's summary data writes a percent quick calculation as a percent whatever its
            // column's format (a currency in millions gives a percentage with three decimals, not a currency amount).
            field.column_format = column
                .filter(|_| !percent_quick(model, &field.instance))
                .and_then(|c| c.default_format.clone());
            let enabled = workbook
                .datasources
                .iter()
                .find(|ds| ds.name == base.datasource)
                .is_none_or(|ds| ds.aliases_enabled != Some(false));
            if enabled && shows_members(model, &field.instance) {
                field.aliases = if base.kind == FieldKind::Parameter {
                    workbook
                        .parameters
                        .iter()
                        .find(|p| p.name == base.name)
                        .map(parameter_labels)
                        .unwrap_or_default()
                } else {
                    // A column only this worksheet defines keeps its aliases in the worksheet.
                    let local = || {
                        let sheet = workbook.worksheets.iter().find(|w| w.id == *id)?;
                        let dep = sheet
                            .dependencies
                            .iter()
                            .find(|d| d.datasource == base.datasource)?;
                        dep.columns.iter().find(|c| c.name == base.name)
                    };
                    column
                        .or_else(local)
                        .map(member_aliases)
                        .unwrap_or_default()
                };
            }
            field.date_bin = column
                .and_then(|c| c.date_bin.as_ref())
                .and_then(date_bin_prefix)
                .map(str::to_owned);
        }
    }

    /// Adds the column saying which grain a row is at; its instance is the worksheet, as the
    /// data path's result names it. Returns its key.
    pub fn add_grain(&mut self, worksheet: &NodeId, column: String) -> String {
        let key = self.keys.claim("grain", "Field", "");
        self.index.insert(worksheet.clone(), self.fields.len());
        self.fields.push(QueryField {
            key: key.clone(),
            instance: worksheet.clone(),
            tableau_id: String::new(),
            column,
            value_type: QueryFieldType::Number,
            role: QueryFieldRole::Dimension,
            title: "Grain".to_owned(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        });
        key
    }

    /// Adds the field a header is sorted by where the view draws it nowhere, read from the
    /// query's result column `column`: the app reads it to order the header. Returns its key.
    pub fn add_sort_field(
        &mut self,
        model: &SemanticModel,
        field: &FieldUse,
        column: String,
    ) -> String {
        let key = self
            .keys
            .claim(&camel(&key_phrase(model, field), "field"), "Field", "");
        let tableau_format = automatic_format(model, &field.instance);
        self.index.insert(field.instance.clone(), self.fields.len());
        self.fields.push(QueryField {
            key: key.clone(),
            instance: field.instance.clone(),
            tableau_id: tableau_id(model, field),
            column,
            value_type: value_type(model, field),
            real: is_real(model, field),
            date_time: is_date_time(model, field),
            role: QueryFieldRole::Measure,
            title: default_title(model, field),
            automatic_format: tableau_format.is_some(),
            tableau_format,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            aliases: Vec::new(),
        });
        key
    }

    /// Adds the column of a value that orders a header's members
    /// ([`rfm_ir::plan::OrderValue`]): the app reads it to order the header and draws it nowhere;
    /// Tableau's data has no such column. Returns its key.
    pub fn add_order_value(&mut self, instance: &NodeId, column: String) -> String {
        let key = self.keys.claim("order", "Field", "");
        self.index.insert(instance.clone(), self.fields.len());
        self.fields.push(QueryField {
            key: key.clone(),
            instance: instance.clone(),
            tableau_id: String::new(),
            column,
            value_type: QueryFieldType::Number,
            role: QueryFieldRole::Measure,
            title: "Order".to_owned(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: true,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        });
        key
    }

    /// The field standing for a column instance.
    #[must_use]
    pub fn get(&self, instance: &NodeId) -> Option<&QueryField> {
        self.index.get(instance).map(|&i| &self.fields[i])
    }

    /// The key of the field standing for a column instance.
    #[must_use]
    pub fn key(&self, instance: &NodeId) -> Option<&str> {
        self.get(instance).map(|f| f.key.as_str())
    }

    /// Renames the result column a field is read from.
    pub fn set_column(&mut self, instance: &NodeId, column: String) {
        if let Some(&i) = self.index.get(instance) {
            self.fields[i].column = column;
        }
    }

    /// Sets the value type of the field standing for a column instance.
    pub fn set_type(&mut self, instance: &NodeId, value_type: QueryFieldType) {
        if let Some(&i) = self.index.get(instance) {
            self.fields[i].value_type = value_type;
        }
    }

    /// The fields, in order.
    #[must_use]
    pub fn into_vec(self) -> Vec<QueryField> {
        self.fields
    }

    /// The fields, in order.
    #[must_use]
    pub fn as_slice(&self) -> &[QueryField] {
        &self.fields
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FieldKind, FieldUse, QueryFieldType, ViewRole, is_real, strip_numbering, value_type,
    };

    /// The map fixture declares no column for Tableau's generated coordinates, as many
    /// workbooks do not: they are still real numbers, which is what the query returns for them.
    #[test]
    fn undeclared_generated_coordinates_are_real_numbers() {
        let twb =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/maps/Maps.twb");
        let model = crate::stages::prepare(&twb, None)
            .expect("the map fixture prepares")
            .model;
        let mut checked = 0;
        for instance in &model.instances {
            let Some(field) = instance.field.as_ref().and_then(|f| model.field(f)) else {
                continue;
            };
            if !matches!(
                field.kind,
                FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude
            ) {
                continue;
            }
            assert!(field.datatype.is_none(), "{field:?}");
            let used = FieldUse {
                instance: instance.id.clone(),
                field: field.id.clone(),
                continuous: true,
                role: ViewRole::Measure,
            };
            assert_eq!(value_type(&model, &used), QueryFieldType::Number);
            assert!(is_real(&model, &used));
            checked += 1;
        }
        assert!(checked >= 2, "the fixture uses both generated coordinates");
    }

    #[test]
    fn strips_leading_numbering_only() {
        assert_eq!(strip_numbering("1. Sales"), "Sales");
        assert_eq!(strip_numbering("2) Profit"), "Profit");
        assert_eq!(strip_numbering("2024 Sales"), "2024 Sales");
        assert_eq!(strip_numbering("3."), "3.");
    }
}
