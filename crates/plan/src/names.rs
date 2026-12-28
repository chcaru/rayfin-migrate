//! The map from Tableau's names to the staged Delta tables and columns.
//!
//! Staging copies each extract table to a Delta table and records, per column, the Hyper name
//! and the Delta name and type. A data source's fields are tied to those columns through the
//! metadata records of the connection that reads the Hyper file (the extract's, or the data
//! source's own when it reads a packaged Hyper file): `local-name` is the field name,
//! `remote-name` the Hyper column and `parent-name` the relation (table) holding it.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::plan::ScalarType;
use rfm_ir::workbook::datasource::{Connection, Relation};
use rfm_ir::workbook::{DataSource, Workbook};
use serde::{Deserialize, Serialize};

pub(crate) const LOOKUP_ALIAS_PREFIX: &str = "__rfm_lookup_";

/// One staged table, as the staging result describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedTable {
    /// The extract's path inside the packaged workbook (`Data/Extracts/x.hyper`).
    pub asset: String,
    /// The Hyper schema.
    pub schema: String,
    /// The Hyper table.
    pub table: String,
    /// The Delta table it was copied to.
    pub delta_table: String,
    /// Its columns, in table order.
    pub columns: Vec<StagedColumn>,
    /// Its rows, as G0 counted them in the Delta table; absent when planning without a
    /// Lakehouse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<u64>,
}

/// One staged column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedColumn {
    /// The Hyper column name.
    pub name: String,
    /// The Delta column name.
    pub delta_name: String,
    /// The Delta (Spark SQL) type, such as `double` or `date`.
    pub delta_type: String,
    /// Whether the column may hold nulls.
    pub nullable: bool,
    /// Its distinct non-null values, as G0 counted them in the Delta table; absent when
    /// planning without a Lakehouse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distinct_count: Option<u64>,
    /// For text, its distinct non-null values after lower-casing, as the statistics program
    /// counted them in the Delta table; absent when not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_folded_distinct_count: Option<u64>,
    /// Its nulls, as G0 counted them in the Delta table; absent when planning without a
    /// Lakehouse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub null_count: Option<u64>,
    /// For text, its distinct non-null values that end in white space, as the statistics
    /// program counted them; absent when not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailing_space_count: Option<u64>,
    /// For text, its distinct non-null values holding a character other than printable ASCII,
    /// tab, line feed and carriage return, as the statistics program counted them; absent when
    /// not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_ascii_count: Option<u64>,
    /// For a time stamp, its non-null values whose microseconds since the epoch are not a
    /// multiple of 10,000, as the statistics program counted them; absent when not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_grid_count: Option<u64>,
    /// For a double, per number of decimal places k from 0 to 4, its non-null values that are
    /// not a decimal of at most k places with at most 15 - k digits before the point, as the
    /// statistics program counted them; absent when not counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_scale_counts: Option<Vec<u64>>,
}

/// The staged columns of every data source of a workbook.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NameMap {
    /// Per data source name.
    pub sources: BTreeMap<String, SourceBinding>,
}

/// The staged tables and columns of one data source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceBinding {
    /// The staged tables the data source reads, sorted by relation name.
    pub tables: Vec<BoundTable>,
    /// Per field name (`[Amount]`, as the metadata record's `local-name`).
    pub fields: BTreeMap<String, BoundColumn>,
    /// Why the binding is incomplete, when it is; sorted. Empty when every table and column of
    /// the extract was found.
    pub problems: Vec<String>,
    /// The relationships between the logical tables whose condition is one equality, or an
    /// `AND` of equalities, each between a bound field or a calculation of fields of one table
    /// and the same of the other, in document order. Others (constants, inequalities) are left
    /// out: nothing is planned across them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relationships: Vec<BoundRelationship>,
    /// The relation of the root logical table: the one logical table that is the second end
    /// point of no relationship of the object graph, counting every relationship, including
    /// those left out of `relationships`. Absent when the data source has no logical tables,
    /// or when no single bound logical table is such a table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The command that computes the statistics of the staged copy, when the binding is to a
    /// staged copy (see [`NameMap::on_staged_copy`]): a rule that needs a statistic the copy's
    /// statistics do not hold then blocks as `statistics:missing` and names it. Absent when
    /// planning without a Lakehouse, where no rule that needs statistics applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statistics_command: Option<String>,
    /// The member of the `unstagedSource` family to name when the data source stages no table
    /// (see [`unstaged_cause`]); absent for a binding not built from a workbook.
    #[serde(skip)]
    pub unstaged_cause: Option<&'static str>,
    /// Whether Tableau reads the data source's rows from a Hyper file: through an enabled Hyper
    /// extract, or a connection to a Hyper file (see [`hyper_connection`]). Always so for a
    /// staged data source; a bound one may be read through a live connection instead, where the
    /// connected database computes what Tableau asks of it. False for a binding not built from a
    /// workbook.
    #[serde(skip)]
    pub reads_hyper_file: bool,
}

/// A relationship between two logical tables: rows of the two tables are related when their
/// keys are equal, part by part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundRelationship {
    /// The first end point's key.
    pub first: RelationshipKey,
    /// The second end point's key.
    pub second: RelationshipKey,
    /// The settings written on this relationship and its two end points.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<rfm_ir::workbook::datasource::RelationshipSetting>,
}

/// One end of a relationship: a staged table and the values it relates on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationshipKey {
    /// The relation name of the table.
    pub relation: String,
    /// The staged Delta table.
    pub delta_table: String,
    /// One part per equality of the condition, in the condition's order: part `i` of one end
    /// is compared with part `i` of the other. Never empty.
    pub parts: Vec<KeyPart>,
    /// What the staged copy's statistics count of this end's key, all parts together, when
    /// they count the relationship ([`NameMap::set_key_counts`]). Absent when planning without
    /// a Lakehouse, and when the statistics do not count it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<KeyCounts>,
}

/// What the staged copy's statistics count of one end of a relationship, the key taken as all
/// its parts together and compared as the derive step compares it: equal when every part is
/// equal, never on a null part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCounts {
    /// The distinct keys with no null part.
    pub distinct: u64,
    /// The rows whose key has a null part.
    pub null_keys: u64,
    /// The rows whose key has no null part and equals no key of the other end.
    pub unmatched: u64,
}

/// One side of one equality of a relationship's condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum KeyPart {
    /// A bound field of the end's table.
    Field {
        /// The field (`[Region]`).
        field: String,
        /// The staged column's Delta name.
        delta_name: String,
    },
    /// A calculation that reads bound fields of the end's table only, as written in the
    /// relationship (`DATE([Order Date])`).
    Formula {
        /// The formula.
        formula: String,
    },
}

impl KeyPart {
    /// The fields the part reads (`[Region]`), sorted: the field, or the fields of the
    /// calculation.
    #[must_use]
    pub fn fields(&self) -> Vec<String> {
        match self {
            Self::Field { field, .. } => vec![field.clone()],
            Self::Formula { formula } => {
                use rfm_ir::calc::Expr;
                let parsed = rfm_calc::parse(formula);
                let mut fields = BTreeSet::new();
                if let Some(expr) = &parsed.expr {
                    rfm_calc::visit::fold(expr, &mut |e: &Expr, _: Vec<()>| {
                        if let Expr::Field(f) = e {
                            fields.insert(format!("[{}]", f.name.replace(']', "]]")));
                        }
                    });
                }
                fields.into_iter().collect()
            }
        }
    }
}

impl RelationshipKey {
    /// The field and its staged column, when the key is one field (rule R2's own case).
    #[must_use]
    pub fn single(&self) -> Option<(&str, &str)> {
        match self.parts.as_slice() {
            [KeyPart::Field { field, delta_name }] => Some((field, delta_name)),
            _ => None,
        }
    }

    /// The key as written, its parts joined by `, `.
    #[must_use]
    pub fn describe(&self) -> String {
        let parts: Vec<&str> = self
            .parts
            .iter()
            .map(|p| match p {
                KeyPart::Field { field, .. } => field.as_str(),
                KeyPart::Formula { formula } => formula.as_str(),
            })
            .collect();
        parts.join(", ")
    }
}

/// One staged table of a data source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundTable {
    /// The relation name in the extract connection (`Extract`).
    pub relation: String,
    /// The Hyper table as `[schema].[table]`.
    pub source_table: String,
    /// The staged Delta table.
    pub delta_table: String,
    /// The caption of the logical table it holds, when the data source's tables are the
    /// logical tables of Tableau's relationship model (a collection), not the inputs of a
    /// join. Absent for a data source of one table and for a table of a join.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_table: Option<String>,
    /// The object id of that logical table in the data source's object graph
    /// (`Orders_FC26…`), which names the table's count of rows
    /// (`[__tableau_internal_object_id__].[Orders_FC26…]`). Absent when `logical_table` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// Its rows, when staging counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<u64>,
    /// The name of the model table copying it, when the name [`table_label`] gives is also
    /// another data source's (model table names are one namespace, compared
    /// case-insensitively): decided once per workbook ([`NameMap::from_staged`]). Absent
    /// otherwise, and then the model table takes [`table_label`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_table: Option<String>,
    /// The Delta table of the model table copying it, when an earlier model table (of another
    /// data source, or another logical table of this one) copies the same staged table: each
    /// derive writes a table of its own (`<staged>_<model table>_model`), decided once per
    /// workbook ([`NameMap::from_staged`]). Absent otherwise, and then it is
    /// `<staged>_model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_delta_table: Option<String>,
}

impl BoundTable {
    /// The Delta table the model table copying this staged table is derived into.
    #[must_use]
    pub fn model_delta(&self) -> String {
        self.model_delta_table
            .clone()
            .unwrap_or_else(|| format!("{}_model", self.delta_table))
    }
}

/// The name a model table copying `bound` takes unless another data source's takes it too:
/// the caption of its logical table, as Tableau's data pane shows it; for a data source of
/// one table, the data source's `caption`; else its relation. Control characters removed and
/// spaces trimmed; `Data` when nothing remains.
#[must_use]
pub(crate) fn table_label(bound: &BoundTable, caption: Option<&str>) -> String {
    let caption = caption.filter(|c| !c.trim().is_empty());
    let label = bound
        .logical_table
        .as_deref()
        .or(caption)
        .unwrap_or(&bound.relation);
    clean_name(label, "Data")
}

/// A readable model name: control characters removed, spaces trimmed; `fallback` when nothing
/// remains.
pub(crate) fn clean_name(name: &str, fallback: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// Gives a model table name to each table of `sources` whose [`table_label`] an earlier data
/// source of `workbook` (in the workbook's order) already gives a table, compared
/// case-insensitively as the engine compares them: the label with the data source's caption, or
/// its name when it has none and the name is not generated (`Sheet1 (Budget)`), or a number when
/// that adds nothing (`Sheet1 (2)`), never a name
/// any table of the workbook takes. Only the tables that can be a model table of their own
/// count: a data source's one table, or a logical table. The first data source keeps the label,
/// so a workbook without such a clash keeps every name.
fn name_model_tables(workbook: &Workbook, sources: &mut BTreeMap<String, SourceBinding>) {
    let mut candidates: Vec<(String, usize, String, Option<String>)> = Vec::new();
    for datasource in &workbook.datasources {
        let Some(binding) = sources.get(&datasource.name) else {
            continue;
        };
        let caption = datasource.caption.clone().filter(|c| !c.trim().is_empty());
        // Tableau shows a data source without a caption by its name, unless the name is one
        // it generated (`federated.0a1b…`).
        let shown = caption.clone().or_else(|| {
            Some(datasource.name.clone())
                .filter(|n| !n.trim().is_empty() && !n.starts_with("federated."))
        });
        let single = binding.tables.len() == 1;
        for (i, table) in binding.tables.iter().enumerate() {
            if single || table.logical_table.is_some() {
                let label = table_label(table, caption.as_deref());
                candidates.push((datasource.name.clone(), i, label, shown.clone()));
            }
        }
    }
    let mut taken: BTreeSet<String> = candidates.iter().map(|c| c.2.to_lowercase()).collect();
    let mut kept: BTreeSet<String> = BTreeSet::new();
    for (datasource, i, label, caption) in candidates {
        if kept.insert(label.to_lowercase()) {
            continue;
        }
        let base = match caption {
            Some(c) if c.trim().to_lowercase() != label.to_lowercase() => {
                clean_name(&format!("{label} ({})", c.trim()), "Data")
            }
            _ => label,
        };
        let mut name = base.clone();
        let mut n = 2usize;
        while taken.contains(&name.to_lowercase()) {
            name = format!("{base} ({n})");
            n += 1;
        }
        taken.insert(name.to_lowercase());
        kept.insert(name.to_lowercase());
        if let Some(binding) = sources.get_mut(&datasource) {
            binding.tables[i].model_table = Some(name);
        }
    }
}

/// Gives a Delta table of its own to each model table that copies a staged table an earlier one
/// copies too (two data sources over one extract, or two logical tables over one table), in
/// the workbook's order: each model table is derived with its own columns and filters, so a
/// shared `<staged>_model` would be written by one derive over the other's, and the model
/// cannot have two tables on one Delta table. The first keeps `<staged>_model`; the others
/// take `<staged>_<slug of the model table's name>_model`, numbered when that is taken. Decided
/// from the workbook alone, never from which worksheets plan, so a name does not change when
/// another worksheet plans.
fn name_model_delta_tables(workbook: &Workbook, sources: &mut BTreeMap<String, SourceBinding>) {
    let mut candidates: Vec<(String, usize, String, String)> = Vec::new();
    for datasource in &workbook.datasources {
        let Some(binding) = sources.get(&datasource.name) else {
            continue;
        };
        let caption = datasource.caption.as_deref();
        let single = binding.tables.len() == 1;
        for (i, table) in binding.tables.iter().enumerate() {
            if single || table.logical_table.is_some() {
                let name = table
                    .model_table
                    .clone()
                    .unwrap_or_else(|| table_label(table, caption));
                candidates.push((datasource.name.clone(), i, table.delta_table.clone(), name));
            }
        }
    }
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for binding in sources.values() {
        for table in &binding.tables {
            taken.insert(table.delta_table.to_lowercase());
            taken.insert(format!("{}_model", table.delta_table).to_lowercase());
        }
    }
    let mut copied: BTreeSet<String> = BTreeSet::new();
    for (datasource, i, staged, name) in candidates {
        if copied.insert(staged.to_lowercase()) {
            continue;
        }
        let part = slug(&name);
        let part = if part.is_empty() {
            "table".to_owned()
        } else {
            part
        };
        let base = format!("{staged}_{part}");
        let mut delta = format!("{base}_model");
        let mut n = 2usize;
        while taken.contains(&delta.to_lowercase()) {
            delta = format!("{base}_{n}_model");
            n += 1;
        }
        taken.insert(delta.to_lowercase());
        if let Some(binding) = sources.get_mut(&datasource) {
            binding.tables[i].model_delta_table = Some(delta);
        }
    }
}

/// The staged column a field reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundColumn {
    /// The relation name of the table holding it.
    pub relation: String,
    /// The Hyper column name.
    pub column: String,
    /// The Delta column name.
    pub delta_name: String,
    /// The Delta type as staged.
    pub delta_type: String,
    /// The type the planner works with; absent when the Delta type is not mapped.
    pub value_type: Option<ScalarType>,
    /// Whether the column may hold nulls.
    pub nullable: bool,
    /// Its distinct non-null values, when staging counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distinct_count: Option<u64>,
    /// Tableau's saved estimate of them: it names a many side, and counts nothing.
    #[serde(skip)]
    pub(crate) approx_count: Option<u64>,
    /// For text, its distinct non-null values after lower-casing, when the statistics program
    /// counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_folded_distinct_count: Option<u64>,
    /// Its nulls, when staging counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub null_count: Option<u64>,
    /// For text, its distinct non-null values that end in white space, when the statistics
    /// program counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailing_space_count: Option<u64>,
    /// For text, its distinct non-null values holding a character other than printable ASCII,
    /// tab, line feed and carriage return, when the statistics program counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_ascii_count: Option<u64>,
    /// For a time stamp, its non-null values whose microseconds since the epoch are not a
    /// multiple of 10,000 (values the model's date-time type cannot hold), when the
    /// statistics program counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_grid_count: Option<u64>,
    /// For a double, per number of decimal places k from 0 to 4, its non-null values that are
    /// not a decimal of at most k places with at most 15 - k digits before the point (what
    /// `STR` of it writes is known where one count is 0), when the statistics program counted
    /// them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_scale_counts: Option<Vec<u64>>,
    /// The collation the workbook declares for the column (`<collation name='…'/>` in its
    /// metadata record), such as `LEN_RUS_S2`; absent when it declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collation: Option<String>,
    /// Whether the workbook's metadata record declares the column a time of day (a Hyper
    /// `TIME`, remote type 134). Tableau reads such a value as a date-time on 30 December 1899;
    /// staging stores it as its text, so no plan reads it (`columnType:time`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub time_of_day: bool,
}

impl SourceBinding {
    /// For the field of a logical table's count of rows
    /// (`[__tableau_internal_object_id__].[<object id>]`), the relation of the staged table it
    /// counts: `Some(None)` when no bound table is that logical table; `None` for any other
    /// field.
    #[must_use]
    pub fn counted_relation(&self, field: &str) -> Option<Option<&str>> {
        let object = field
            .strip_prefix("[__tableau_internal_object_id__].[")?
            .strip_suffix(']')?;
        Some(
            self.tables
                .iter()
                .find(|t| t.object.as_deref() == Some(object))
                .map(|t| t.relation.as_str()),
        )
    }
}

impl BoundColumn {
    /// Whether the column holds values that differ only in case, as the statistics program
    /// counted them; `None` when not counted.
    #[must_use]
    pub fn has_case_variants(&self) -> Option<bool> {
        Some(self.case_folded_distinct_count? < self.distinct_count?)
    }
}

/// How a Tableau collation compares letters that differ only in case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseRule {
    /// `Abc` and `abc` are one value (an ICU strength of 1 or 2 without case level).
    Ignores,
    /// `Abc` and `abc` are two values (ICU tertiary strength or more, or a binary collation).
    Distinguishes,
}

/// How the workbook collation `name` compares case, from its ICU short form: `L<language>`,
/// `R<region>`, `V<variant>`, `S<strength>` (`1`–`4`, `I` identical; default tertiary),
/// `E<case level>` (`O` on); for example `LEN_RUS_S2` ignores case and `LROOT` does not.
/// Binary comparisons distinguish case. Other unsupported names return `None`.
#[must_use]
pub fn case_rule(name: &str) -> Option<CaseRule> {
    if name
        .split('_')
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case("binary"))
    {
        return Some(CaseRule::Distinguishes);
    }
    let (strength, case_level) = icu_strength(name)?;
    Some(if matches!(strength, '1' | '2') && !case_level {
        CaseRule::Ignores
    } else {
        CaseRule::Distinguishes
    })
}

/// Whether the workbook collation `name` is of ICU primary strength (`S1`), which counts
/// letters that differ only in accents (`é`, `e`) as one value, as it does case unless a case
/// level is on. For a name the planner cannot read, an `S1` token suffices: ICU's primary
/// strength ignores accents whatever the other options are; a later strength token overrides
/// it, and the rule then refuses on the safe side. Neither engine has such a comparison where
/// the plan relies on it: the model compares accents, and Spark compares exactly.
#[must_use]
pub fn ignores_accents(name: &str) -> bool {
    match icu_strength(name) {
        Some((strength, _)) => strength == '1',
        None => case_rule(name).is_none() && name.split('_').any(|token| token == "S1"),
    }
}

/// The ICU strength (`1`–`4`, `I`) and whether the case level is on, of a collation `name` in
/// the ICU short form [`case_rule`] reads; `None` for any other name, `binary` included.
/// See the [ICU short-string option table](https://github.com/unicode-org/icu/blob/3c0552eff408975ece08742a11899ff8970d12f1/icu4c/source/i18n/ucol_sit.cpp#L294-L314).
fn icu_strength(name: &str) -> Option<(char, bool)> {
    let mut tokens = name.split('_');
    let language = tokens.next()?.strip_prefix('L')?;
    if language != "ROOT"
        && (!(2..=3).contains(&language.len())
            || !language.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return None;
    }
    let mut strength = '3';
    let mut case_level = false;
    for token in tokens {
        let mut chars = token.chars();
        let (Some(key), Some(value)) = (chars.next(), chars.next()) else {
            return None;
        };
        match key {
            'R' | 'V' => {}
            'S' if chars.next().is_none() && "1234I".contains(value) => strength = value,
            'E' if chars.next().is_none() && matches!(value, 'O' | 'X' | 'D') => {
                case_level = value == 'O';
            }
            _ => return None,
        }
    }
    Some((strength, case_level))
}

/// The languages whose ICU collation is the root collation's order (CLDR tailors none of
/// them; a region does not either, except `fr` in Canada).
const ROOT_ORDER_LANGUAGES: &[&str] = &["DE", "EN", "FR", "ID", "IT", "MS", "NL", "PT"];

/// The Spark collation ordering text as the workbook collation `name` does, when the two
/// orders are the same: `binary` is `UTF8_BINARY`; `LROOT` and a language whose order is the
/// root's ([`ROOT_ORDER_LANGUAGES`]), with any region and a strength of 1, 2 or 3, are
/// `UNICODE` (ICU's root collation, tertiary), `UNICODE_CI` (secondary) or `UNICODE_CI_AI`
/// (primary). `None` for any other name: a tailored language, a case level, a quaternary or
/// identical strength, or another option, whose order Spark's named collations do not give.
#[must_use]
pub fn spark_collation(name: &str) -> Option<&'static str> {
    let mut tokens = name.split('_');
    let first = tokens.next()?;
    if first.eq_ignore_ascii_case("binary") {
        return tokens.next().is_none().then_some("UTF8_BINARY");
    }
    let language = first.strip_prefix('L')?;
    if language != "ROOT" && !ROOT_ORDER_LANGUAGES.contains(&language) {
        return None;
    }
    let mut strength = '3';
    for token in tokens {
        let mut chars = token.chars();
        match (chars.next(), chars.as_str()) {
            (Some('R'), region) if language != "ROOT" && region.len() == 2 => {
                if language == "FR" && region == "CA" {
                    return None;
                }
            }
            (Some('S'), s @ ("1" | "2" | "3")) => strength = s.chars().next()?,
            _ => return None,
        }
    }
    Some(match strength {
        '1' => "UNICODE_CI_AI",
        '2' => "UNICODE_CI",
        _ => "UNICODE",
    })
}

impl NameMap {
    /// Binds every data source of `workbook` that has a Hyper extract to the staged tables.
    #[must_use]
    pub fn from_staged(workbook: &Workbook, staged: &[StagedTable]) -> Self {
        Self::from_tables(workbook, staged, &BTreeSet::new())
    }

    /// Binds every data source of `workbook` to `tables`: those named in `bound` to the tables
    /// a source binding gives them (asset [`bound_asset`], each table under the schema and name
    /// [`relation_table`] reads from its live connection's relation, each column under the
    /// remote name of its live connection's metadata record), and every other one that has a
    /// Hyper extract to its staged tables. A bound data source is read through its live
    /// connection's relations and metadata records, never its extract's: the extract is a
    /// snapshot of that connection, and the bound table is the connection's source.
    #[must_use]
    pub fn from_tables(
        workbook: &Workbook,
        tables: &[StagedTable],
        bound: &BTreeSet<String>,
    ) -> Self {
        Self::build(workbook, bound, |is_bound, asset, schema, table| {
            tables
                .iter()
                .find(|candidate| {
                    // Whether the data source is bound decides, not the asset's text: an
                    // extract's `dbname` may begin like a bound asset.
                    let same = if is_bound {
                        candidate.asset == asset
                    } else {
                        same_asset(&candidate.asset, asset)
                    };
                    same && candidate.schema == schema && candidate.table == table
                })
                .cloned()
        })
    }

    /// Marks every binding as one to a staged copy whose statistics are computed by `command`:
    /// where a rule needs a statistic the copy's statistics do not hold, the worksheet is
    /// blocked as `statistics:missing` with `command` in the message, instead of the rule
    /// passing on an unknown.
    #[must_use]
    pub fn on_staged_copy(mut self, command: &str) -> Self {
        for binding in self.sources.values_mut() {
            binding.statistics_command = Some(command.to_owned());
        }
        self
    }

    /// Records the counts of the keys of the relationship numbered `index` (in the order of
    /// [`SourceBinding::relationships`]) of `datasource`: `first` of its first end, `second`
    /// of its second.
    ///
    /// # Panics
    ///
    /// In debug builds, panics when there is no such relationship.
    pub fn set_key_counts(
        &mut self,
        datasource: &str,
        index: usize,
        first: KeyCounts,
        second: KeyCounts,
    ) {
        let relationship = self
            .sources
            .get_mut(datasource)
            .and_then(|b| b.relationships.get_mut(index));
        debug_assert!(relationship.is_some(), "unknown relationship index {index}");
        if let Some(relationship) = relationship {
            relationship.first.counts = Some(first);
            relationship.second.counts = Some(second);
        }
    }

    /// Binds every data source with a Hyper extract to synthetic staged tables named the way
    /// staging would name them (slugs) and typed from the metadata records. For planning
    /// without a Lakehouse.
    #[must_use]
    pub fn synthetic(workbook: &Workbook) -> Self {
        let mut tables: BTreeMap<(String, String, String), StagedTable> = BTreeMap::new();
        for datasource in &workbook.datasources {
            let Some(source) = hyper_connection(datasource) else {
                continue;
            };
            let connection = source.connection;
            let asset = normalize_asset(source.dbname.unwrap_or_default());
            let relations = relations(connection);
            for record in column_records(connection) {
                let Some(relation) = relations.get(&record.parent) else {
                    continue;
                };
                let (schema, table) = relation.clone();
                let entry = tables
                    .entry((asset.clone(), schema.clone(), table.clone()))
                    .or_insert_with(|| StagedTable {
                        asset: asset.clone(),
                        schema,
                        table: table.clone(),
                        delta_table: slug(&table),
                        columns: Vec::new(),
                        row_count: None,
                    });
                if entry.columns.iter().any(|c| c.name == record.remote) {
                    continue;
                }
                let mut delta_name = slug(&record.remote);
                if delta_name.starts_with(|c: char| c.is_ascii_digit()) || delta_name.is_empty() {
                    delta_name = format!("c_{delta_name}");
                }
                entry.columns.push(StagedColumn {
                    name: record.remote.clone(),
                    delta_name,
                    delta_type: synthetic_delta_type(&record.local_type).to_owned(),
                    nullable: true,
                    distinct_count: None,
                    case_folded_distinct_count: None,
                    null_count: None,
                    trailing_space_count: None,
                    non_ascii_count: None,
                    off_grid_count: None,
                    off_scale_counts: None,
                });
            }
        }
        let mut staged: Vec<StagedTable> = tables.into_values().collect();
        // Staging names a Delta table after its extract too; where two extracts hold a table
        // of the same name, so does this.
        let slugs: Vec<String> = staged.iter().map(|t| t.delta_table.clone()).collect();
        for table in &mut staged {
            if slugs.iter().filter(|s| **s == table.delta_table).count() > 1 {
                let stem = table
                    .asset
                    .rsplit('/')
                    .next()
                    .unwrap_or(&table.asset)
                    .trim_end_matches(".hyper");
                table.delta_table = format!("{}_{}", slug(stem), table.delta_table);
            }
        }
        Self::from_staged(workbook, &staged)
    }

    fn build(
        workbook: &Workbook,
        bound: &BTreeSet<String>,
        find: impl Fn(bool, &str, &str, &str) -> Option<StagedTable>,
    ) -> Self {
        let mut sources = BTreeMap::new();
        for datasource in &workbook.datasources {
            if datasource.is_parameters {
                continue;
            }
            let mut binding = SourceBinding {
                unstaged_cause: Some(unstaged_cause(datasource)),
                reads_hyper_file: hyper_connection(datasource).is_some(),
                ..SourceBinding::default()
            };
            let is_bound = bound.contains(&datasource.name);
            let (connection, asset) = if is_bound {
                let Some(live) = datasource.connection.as_ref() else {
                    binding
                        .problems
                        .push("the data source has no connection to bind".to_owned());
                    sources.insert(datasource.name.clone(), binding);
                    continue;
                };
                (live, bound_asset(&datasource.name))
            } else {
                let Some(source) = hyper_connection(datasource) else {
                    binding
                        .problems
                        .push("the data source reads no single Hyper file".to_owned());
                    sources.insert(datasource.name.clone(), binding);
                    continue;
                };
                (
                    source.connection,
                    normalize_asset(source.dbname.unwrap_or_default()),
                )
            };
            let copied = if is_bound { "bound" } else { "staged" };
            if is_bound && column_records(connection).is_empty() {
                binding.problems.push(
                    "the data source's connection holds no metadata records naming its columns"
                        .to_owned(),
                );
            }
            let relations = relations(connection);
            let logical = logical_tables(datasource, connection);
            let mut problems = BTreeSet::new();
            let mut found: BTreeMap<String, StagedTable> = BTreeMap::new();
            for (relation, (schema, table)) in &relations {
                match find(is_bound, &asset, schema, table) {
                    Some(staged) => {
                        binding.tables.push(BoundTable {
                            relation: relation.clone(),
                            source_table: format!("[{schema}].[{table}]"),
                            delta_table: staged.delta_table.clone(),
                            logical_table: logical.get(relation).map(|(c, _)| c.clone()),
                            object: logical.get(relation).map(|(_, o)| o.clone()),
                            row_count: staged.row_count,
                            model_table: None,
                            model_delta_table: None,
                        });
                        found.insert(relation.clone(), staged);
                    }
                    None => {
                        problems.insert(format!("table [{schema}].[{table}] was not {copied}"));
                    }
                }
            }
            for record in column_records(connection) {
                let Some(staged) = found.get(&record.parent) else {
                    continue;
                };
                match staged.columns.iter().find(|c| c.name == record.remote) {
                    Some(column) => {
                        binding.fields.insert(
                            record.local.clone(),
                            BoundColumn {
                                relation: record.parent.clone(),
                                column: column.name.clone(),
                                delta_name: column.delta_name.clone(),
                                delta_type: column.delta_type.clone(),
                                value_type: scalar_type(&column.delta_type),
                                nullable: column.nullable,
                                distinct_count: column.distinct_count,
                                approx_count: record.approx_count,
                                case_folded_distinct_count: column.case_folded_distinct_count,
                                null_count: column.null_count,
                                trailing_space_count: column.trailing_space_count,
                                non_ascii_count: column.non_ascii_count,
                                off_grid_count: column.off_grid_count,
                                off_scale_counts: column.off_scale_counts.clone(),
                                collation: record.collation.clone(),
                                time_of_day: record.remote_type.as_deref() == Some("134"),
                            },
                        );
                    }
                    None => {
                        problems.insert(format!("column {} was not {copied}", record.local));
                    }
                }
            }
            problems.extend(binding.problems.drain(..));
            binding.problems = problems.into_iter().collect();
            binding.relationships = relationships(datasource, connection, &binding);
            binding.root = root(datasource, connection, &binding);
            sources.insert(datasource.name.clone(), binding);
        }
        name_model_tables(workbook, &mut sources);
        name_model_delta_tables(workbook, &mut sources);
        Self { sources }
    }
}

/// Maps a Delta (Spark SQL) type name to the planner's scalar type.
#[must_use]
pub fn scalar_type(delta_type: &str) -> Option<ScalarType> {
    let t = delta_type.trim().to_ascii_lowercase();
    match t.as_str() {
        "boolean" => Some(ScalarType::Boolean),
        "byte" | "tinyint" | "short" | "smallint" | "int" | "integer" | "long" | "bigint" => {
            Some(ScalarType::Integer)
        }
        "float" | "real" | "double" => Some(ScalarType::Real),
        "string" => Some(ScalarType::String),
        "date" => Some(ScalarType::Date),
        "timestamp" | "timestamp_ntz" => Some(ScalarType::DateTime),
        _ if t.starts_with("decimal") => Some(ScalarType::Real),
        _ => None,
    }
}

/// The slug staging uses for Delta names: ASCII lower case, runs of other characters as `_`.
#[must_use]
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut pending = false;
    for c in text.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending && !out.is_empty() {
                out.push('_');
            }
            pending = false;
            out.push(c);
        } else if c.is_ascii() {
            pending = true;
        }
    }
    out
}

/// The Delta type staging writes for a Hyper column of the metadata record's `local-type`.
fn synthetic_delta_type(local_type: &str) -> &'static str {
    match local_type {
        "boolean" => "boolean",
        "date" => "date",
        "datetime" => "timestamp",
        "integer" => "long",
        "real" => "double",
        "string" => "string",
        _ => "unknown",
    }
}

fn same_asset(staged: &str, wanted: &str) -> bool {
    let staged = normalize_asset(staged);
    staged == wanted
        || staged.ends_with(&format!("/{wanted}"))
        || wanted.ends_with(&format!("/{staged}"))
}

fn normalize_asset(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

/// Where a data source's rows come from when they live in a packaged Hyper file: the file and
/// the connection that holds the table relations and the column metadata records.
pub(crate) struct HyperSource<'a> {
    /// The Hyper file's path inside the package (`dbname`).
    pub(crate) dbname: Option<&'a str>,
    /// The connection whose relations and metadata records describe the tables.
    pub(crate) connection: &'a Connection,
}

/// The Hyper source of a data source: its enabled extract, or else its own connection when
/// that reads a single Hyper file (directly, or through one federated named connection).
pub(crate) fn hyper_connection(datasource: &DataSource) -> Option<HyperSource<'_>> {
    let extract = datasource
        .extract
        .as_ref()
        .filter(|e| e.enabled != Some(false))
        .and_then(|e| e.connection.as_ref());
    extract
        .and_then(hyper_source)
        .or_else(|| datasource.connection.as_ref().and_then(hyper_source))
}

fn hyper_source(connection: &Connection) -> Option<HyperSource<'_>> {
    if is_hyper_file(connection) {
        return Some(HyperSource {
            dbname: connection.dbname.as_deref(),
            connection,
        });
    }
    let mut hyper = connection
        .named_connections
        .iter()
        .filter(|named| is_hyper_file(&named.connection));
    let named = hyper.next()?;
    if hyper.next().is_some() || connection.named_connections.len() > 1 {
        return None;
    }
    Some(HyperSource {
        dbname: named.connection.dbname.as_deref(),
        connection,
    })
}

/// Why a data source has no staged table, as the member of the `unstagedSource` family:
///
/// - `tde`: its rows are in a Data Engine file that is not a `.hyper` file: one in the older
///   `.tde` format, or one stored under a temporary name (`*.tmp`), which in every packaged
///   workbook examined held the same older format. Staging reads Hyper files only; Tableau
///   rewrites the extract as a `.hyper` file when the workbook is saved in a current version or
///   the extract is refreshed;
/// - `noMetadata`: it reads a Hyper file, but the workbook holds no metadata records mapping its
///   fields to the file's columns (workbooks of older versions whose extract was upgraded);
/// - `notExtract`: it has no extract (a live connection or a published data source);
/// - `other`: anything else (for example several Hyper files, or a table the extract lacks).
pub(crate) fn unstaged_cause(datasource: &DataSource) -> &'static str {
    if let Some(source) = hyper_connection(datasource) {
        return if column_records(source.connection).is_empty() {
            "noMetadata"
        } else {
            "other"
        };
    }
    let extract = datasource
        .extract
        .as_ref()
        .filter(|e| e.enabled != Some(false))
        .and_then(|e| e.connection.as_ref());
    let connections = extract
        .into_iter()
        .chain(datasource.connection.as_ref())
        .flat_map(|c| std::iter::once(c).chain(c.named_connections.iter().map(|n| &n.connection)))
        .collect::<Vec<_>>();
    let older_format = connections.iter().any(|c| {
        c.class.as_xml() == "dataengine"
            && c.dbname.as_deref().is_some_and(|db| {
                let db = db.to_ascii_lowercase();
                db.ends_with(".tde") || db.ends_with(".tmp")
            })
    });
    let any_extract = extract.is_some()
        || connections
            .iter()
            .any(|c| matches!(c.class.as_xml(), "hyper" | "dataengine"));
    if older_format {
        "tde"
    } else if !any_extract {
        "notExtract"
    } else {
        "other"
    }
}

/// Whether the connection reads a Hyper file: class `hyper`, or class `dataengine` (the class
/// older versions of Tableau wrote for any extract, kept when a workbook is saved again) on a
/// `.hyper` file. A `dataengine` extract in the older `.tde` format, or under a temporary name,
/// is not one.
fn is_hyper_file(connection: &Connection) -> bool {
    match connection.class.as_xml() {
        "hyper" => true,
        "dataengine" => connection
            .dbname
            .as_deref()
            .is_some_and(|db| db.to_ascii_lowercase().ends_with(".hyper")),
        _ => false,
    }
}
/// The prefix of the asset of a table a source binding gives a data source, in place of the
/// extract's path: `bound:<data source name>`.
pub const BOUND_ASSET_PREFIX: &str = "bound:";

/// The asset under which the tables a source binding gives the data source `datasource` (its
/// name) are listed.
#[must_use]
pub fn bound_asset(datasource: &str) -> String {
    format!("{BOUND_ASSET_PREFIX}{datasource}")
}

/// The (schema, table) a table relation's `table` attribute names: `[a].[b]` is `a`, `b`, and a
/// single part `[b]` is in the schema `Extract` (as a Hyper extract's tables are). `None` for
/// any other number of parts.
#[must_use]
pub fn relation_table(table: &str) -> Option<(String, String)> {
    let parts = bracketed_parts(table);
    match parts.as_slice() {
        [schema, table] => Some((schema.clone(), table.clone())),
        [table] => Some(("Extract".to_owned(), table.clone())),
        _ => None,
    }
}

/// Relation name (unbracketed) → (schema, table), for every table relation of the connection.
fn relations(connection: &Connection) -> BTreeMap<String, (String, String)> {
    fn walk(relation: &Relation, out: &mut BTreeMap<String, (String, String)>) {
        if relation.kind.as_xml() == "table"
            && let (Some(name), Some(table)) = (&relation.name, &relation.table)
            && let Some(pair) = relation_table(table)
        {
            out.insert(unbracket(name), pair);
        }
        for child in &relation.children {
            walk(child, out);
        }
    }
    let mut out = BTreeMap::new();
    for relation in &connection.relations {
        walk(relation, &mut out);
    }
    out
}

/// Relation name (unbracketed) → the caption of its logical table, for the table relations
/// that are direct members of a collection (the logical tables of a relationship model, each
/// staged as its own table) and are the extract or live relation of an object of the data
/// source's object graph. A table under a join is never a logical table on its own.
/// The relationships of `datasource` whose condition is one equality of two fields bound to the
/// tables of its two end points.
fn relationships(
    datasource: &DataSource,
    connection: &Connection,
    binding: &SourceBinding,
) -> Vec<BoundRelationship> {
    let Some(graph) = &datasource.object_graph else {
        return Vec::new();
    };
    let logical = logical_tables(datasource, connection);
    let mut objects: BTreeMap<&str, String> = BTreeMap::new();
    for object in &graph.objects {
        for properties in &object.properties {
            if let Some(relation) = &properties.relation
                && relation.kind.as_xml() == "table"
                && let Some(name) = &relation.name
                && logical.contains_key(&unbracket(name))
            {
                objects.insert(object.object_id.as_str(), unbracket(name));
            }
        }
    }
    let end = |relation: &str, parts: Vec<KeyPart>| -> Option<RelationshipKey> {
        let table = binding.tables.iter().find(|t| t.relation == relation)?;
        Some(RelationshipKey {
            relation: relation.to_owned(),
            delta_table: table.delta_table.clone(),
            parts,
            counts: None,
        })
    };
    let mut out = Vec::new();
    'relationships: for relationship in &graph.relationships {
        let (Some(first), Some(second), Some(expression)) = (
            relationship.first.as_deref().and_then(|o| objects.get(o)),
            relationship.second.as_deref().and_then(|o| objects.get(o)),
            &relationship.expression,
        ) else {
            continue;
        };
        let equalities: Vec<&_> = if expression.op == "AND" {
            expression.operands.iter().collect()
        } else {
            vec![expression]
        };
        let (mut firsts, mut seconds) = (Vec::new(), Vec::new());
        for equality in equalities {
            let [a, b] = equality.operands.as_slice() else {
                continue 'relationships;
            };
            if equality.op != "=" || !a.operands.is_empty() || !b.operands.is_empty() {
                continue 'relationships;
            }
            let (Some((ra, pa)), Some((rb, pb))) =
                (key_part(&a.op, binding), key_part(&b.op, binding))
            else {
                continue 'relationships;
            };
            if ra == *first && rb == *second {
                firsts.push(pa);
                seconds.push(pb);
            } else if rb == *first && ra == *second {
                firsts.push(pb);
                seconds.push(pa);
            } else {
                continue 'relationships;
            }
        }
        if firsts.is_empty() {
            continue;
        }
        if let (Some(first), Some(second)) = (end(first, firsts), end(second, seconds)) {
            out.push(BoundRelationship {
                first,
                second,
                settings: relationship.settings.clone(),
            });
        }
    }
    out
}

/// The relation of the root logical table of `datasource` (see [`SourceBinding::root`]).
/// Every relationship of the object graph counts, whatever its condition: one whose condition
/// is not bound still says which of its two tables is nearer the root.
fn root(
    datasource: &DataSource,
    connection: &Connection,
    binding: &SourceBinding,
) -> Option<String> {
    let graph = datasource.object_graph.as_ref()?;
    let seconds: BTreeSet<&str> = graph
        .relationships
        .iter()
        .filter_map(|r| r.second.as_deref())
        .collect();
    let logical = logical_tables(datasource, connection);
    let roots: Vec<&String> = logical
        .iter()
        .filter(|(_, (_, object))| !seconds.contains(object.as_str()))
        .map(|(relation, _)| relation)
        .collect();
    let [root] = roots.as_slice() else {
        return None;
    };
    binding
        .tables
        .iter()
        .any(|t| t.relation == **root && t.logical_table.is_some())
        .then(|| (*root).clone())
}

/// One side of an equality of a relationship's condition, written as `text`, and the relation
/// of the table it reads: a bound field, or a calculation whose every reference is a bound
/// field of one table. `None` for anything else (a constant, a field that is not bound, a
/// calculation over two tables or that does not parse).
fn key_part(text: &str, binding: &SourceBinding) -> Option<(String, KeyPart)> {
    use rfm_ir::calc::Expr;
    let bracketed = |name: &str| format!("[{}]", name.replace(']', "]]"));
    let parsed = rfm_calc::parse(text);
    let expr = parsed.expr.as_ref().filter(|_| !parsed.has_errors())?;
    if let Expr::Field(f) = expr {
        let field = bracketed(&f.name);
        let column = binding.fields.get(&field)?;
        return Some((
            column.relation.clone(),
            KeyPart::Field {
                field,
                delta_name: column.delta_name.clone(),
            },
        ));
    }
    let mut relations = BTreeSet::new();
    let mut other = false;
    rfm_calc::visit::fold(expr, &mut |e: &Expr, _: Vec<()>| match e {
        Expr::Field(f) => match binding.fields.get(&bracketed(&f.name)) {
            Some(column) => {
                relations.insert(column.relation.clone());
            }
            None => other = true,
        },
        Expr::Qualified(_) | Expr::Parameter(_) | Expr::Lod(_) | Expr::Invalid(_) => other = true,
        _ => {}
    });
    let relation = relations
        .pop_first()
        .filter(|_| relations.is_empty() && !other)?;
    Some((
        relation,
        KeyPart::Formula {
            formula: text.to_owned(),
        },
    ))
}

/// Per relation that is a logical table: its caption and its object id.
fn logical_tables(
    datasource: &DataSource,
    connection: &Connection,
) -> BTreeMap<String, (String, String)> {
    let mut members = BTreeSet::new();
    for relation in &connection.relations {
        if relation.kind.as_xml() == "collection" {
            for child in &relation.children {
                if child.kind.as_xml() == "table"
                    && let Some(name) = &child.name
                {
                    members.insert(unbracket(name));
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    let Some(graph) = &datasource.object_graph else {
        return out;
    };
    for object in &graph.objects {
        let caption = object
            .caption
            .clone()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or_else(|| object.object_id.clone());
        for properties in &object.properties {
            if let Some(relation) = &properties.relation
                && relation.kind.as_xml() == "table"
                && let Some(name) = &relation.name
                && members.contains(&unbracket(name))
            {
                out.insert(unbracket(name), (caption.clone(), object.object_id.clone()));
            }
        }
    }
    out
}

/// One column a data source's connection reads, as its metadata record names it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SourceColumn {
    /// The schema of the table holding it ([`relation_table`]).
    pub schema: String,
    /// The table holding it.
    pub table: String,
    /// The column's name in the source (`remote-name`).
    pub remote: String,
    /// The field it is (`local-name`, such as `[Sales]`).
    pub local: String,
    /// Tableau's type of it (`local-type`: `string`, `integer`, `real`, `date`, `datetime`,
    /// `boolean`).
    pub local_type: String,
}

/// The columns the live connection of `datasource` reads (its own connection, not its
/// extract's), each in the table its relation names, in record order; empty when it has no
/// connection or no metadata records. What a source binding must give the data source.
#[must_use]
pub fn connection_columns(datasource: &DataSource) -> Vec<SourceColumn> {
    let Some(connection) = datasource.connection.as_ref() else {
        return Vec::new();
    };
    let relations = relations(connection);
    column_records(connection)
        .into_iter()
        .filter_map(|record| {
            let (schema, table) = relations.get(&record.parent)?.clone();
            Some(SourceColumn {
                schema,
                table,
                remote: record.remote,
                local: record.local,
                local_type: record.local_type,
            })
        })
        .collect()
}

struct ColumnRecord {
    local: String,
    remote: String,
    parent: String,
    local_type: String,
    approx_count: Option<u64>,
    /// The OLE DB type number of the column in the source (134 is `DBTYPE_DBTIME`).
    remote_type: Option<String>,
    collation: Option<String>,
}

fn column_records(connection: &Connection) -> Vec<ColumnRecord> {
    connection
        .metadata_records
        .iter()
        .filter(|record| record.class == "column")
        .filter_map(|record| {
            let get = |key: &str| record.values.get(key).cloned();
            Some(ColumnRecord {
                local: get("local-name")?,
                remote: get("remote-name")?,
                parent: unbracket(&get("parent-name")?),
                local_type: get("local-type").unwrap_or_default(),
                approx_count: get("approx-count").and_then(|n| n.parse().ok()),
                remote_type: get("remote-type"),
                collation: record
                    .elements
                    .iter()
                    .find(|e| e.tag == "collation")
                    .and_then(|e| e.attributes.get("name").cloned()),
            })
        })
        .collect()
}

fn unbracket(name: &str) -> String {
    let inner = name
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(name);
    inner.replace("]]", "]")
}

/// Splits `[a].[b]` into `a`, `b` (`]]` is an escaped `]`).
fn bracketed_parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '[' {
            continue;
        }
        let mut part = String::new();
        while let Some(c) = chars.next() {
            if c == ']' {
                if chars.peek() == Some(&']') {
                    chars.next();
                    part.push(']');
                } else {
                    break;
                }
            } else {
                part.push(c);
            }
        }
        parts.push(part);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spark_reproduces_only_the_root_order_and_binary() {
        for (name, spark) in [
            ("binary", Some("UTF8_BINARY")),
            ("LROOT", Some("UNICODE")),
            ("LEN_RUS", Some("UNICODE")),
            ("LEN_RUS_S2", Some("UNICODE_CI")),
            ("LEN_RGB_S1", Some("UNICODE_CI_AI")),
            ("LDE_RCH_S2", Some("UNICODE_CI")),
            ("LFR_RFR_S2", Some("UNICODE_CI")),
            ("LPT_RBR", Some("UNICODE")),
            // Tailored: Canadian French (accents from the end), Spanish, Swedish.
            ("LFR_RCA_S2", None),
            ("LES_RES_S2", None),
            ("LSV_RSE", None),
            // A keyword, a case level, a quaternary strength or a script has no match here.
            ("LEN_RUS_S2_KO", None),
            ("LEN_RUS_S2_EO", None),
            ("LEN_RUS_S4", None),
            ("LZH_HANS_RCN", None),
            ("binary_S2", None),
            ("", None),
        ] {
            assert_eq!(spark_collation(name), spark, "{name}");
        }
    }

    #[test]
    fn slug_matches_staging() {
        assert_eq!(slug("Sold On"), "sold_on");
        assert_eq!(slug("  Sub-Group (x) "), "sub_group_x");
        assert_eq!(slug("Extract"), "extract");
    }

    #[test]
    fn parts_and_types() {
        assert_eq!(bracketed_parts("[Extract].[A]]b]"), vec!["Extract", "A]b"]);
        assert_eq!(scalar_type("decimal(10,2)"), Some(ScalarType::Real));
        assert_eq!(scalar_type("timestamp_ntz"), Some(ScalarType::DateTime));
        assert_eq!(scalar_type("binary"), None);
    }

    #[test]
    fn collation_case_rule() {
        assert_eq!(case_rule("LEN_RUS_S2"), Some(CaseRule::Ignores));
        assert_eq!(case_rule("LEN_RGB_S1"), Some(CaseRule::Ignores));
        assert_eq!(case_rule("LEN_RUS"), Some(CaseRule::Distinguishes));
        assert_eq!(case_rule("LROOT"), Some(CaseRule::Distinguishes));
        assert_eq!(case_rule("LEN_RUS_S3"), Some(CaseRule::Distinguishes));
        assert_eq!(case_rule("LEN_KO_S2"), None);
        assert_eq!(case_rule("LEN_EO_S2"), Some(CaseRule::Distinguishes));
        assert_eq!(case_rule("binary"), Some(CaseRule::Distinguishes));
        assert_eq!(case_rule("Latin1_General_CI_AS"), None);
        assert_eq!(case_rule(""), None);
    }

    #[test]
    fn collation_rejects_database_names_and_unsupported_options() {
        let changed = ["Lithuanian_CI_AS", "Latvian_CI_AI", "LEN_RUS_S2_AS"];
        assert_eq!(changed.map(case_rule), [None; 3], "{changed:?}");
        assert_eq!(case_rule("LEN_RUS_S2"), Some(CaseRule::Ignores));
    }

    #[test]
    fn collation_accent_rule() {
        assert!(ignores_accents("LES_RES_S1"));
        assert!(ignores_accents("LEN_S1_EO"));
        for name in [
            "LEN_RUS_S2",
            "LEN_RUS",
            "LROOT",
            "binary",
            "binary_S1",
            "Latin1_General_CI_AI",
        ] {
            assert!(!ignores_accents(name), "{name}");
        }
    }
}
