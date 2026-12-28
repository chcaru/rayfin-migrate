//! Rule R2 of `docs/spikes/data-model.md` (enabled by default;
//! [`Experiments::relationships`](super::options::Experiments) can disable it): a worksheet that
//! reads several logical tables of one relationship tree, with every measure reading one of
//! them (the root), is planned across model relationships. R1, one relationship between two
//! tables, is its smallest case.
//!
//! The model keeps the source's tree: one model table per logical table, and for each edge of
//! the tree a many-to-one, single-direction relationship from the table nearer the root (the
//! many side) to the table further from it (the one side), on integer keys the derive step
//! computes from the one side's staged key values ([`ColumnDefinition::Key`]). A dimension
//! or filter of a related table filters the root through the chain of
//! relationships at query time, and the row-existence rule counts the root's rows.
//!
//! The worksheet is planned against the root's table with the fields of every other table of
//! the tree bound to it under staged names marked with the table's index ([`mark`]). The design
//! is then split: a column that reads only names of one mark moves to that table's design, with
//! the mark removed, and every reference of the query follows it ([`retarget`]). What R2 does
//! not cover includes the R3 lookup: a row-level calculation over the root and adjacent
//! one sides. A pre-filter left join adds the inputs to the staged row and the calculation
//! is null when any lookup did not match. A one-side FIXED input is computed over that
//! side's staged rows in the lookup's projection. Two many sides of a unique bridge can
//! contribute to a calculation when the other side's input is FIXED on its join key. A
//! grouped lookup then supplies one value and a join weight without multiplying the root's
//! rows. Other forms stay blocked (`multipleTables`):
//!
//! - a relationship that is not an equality, or an `AND` of equalities, of fields or of
//!   calculations of one table's fields (constants, inequalities), or two relationships
//!   between one pair of tables;
//! - a measure that reads a table other than the root, or no measure reading the root (a view
//!   of dimensions alone, which Tableau resolves as an inner join), except in a view of one
//!   pane whose related table, over one relationship of single fields, only filters it: its
//!   root is the end whose key repeats (`Across::root_is_many_side`);
//! - a calculation of several tables outside the lookup forms, or a level-of-detail value
//!   over a related table except for the one-side inputs of those forms;
//! - a data source filter on a related table;
//! - a one side whose key is not unique, keys of different types, or text keys whose declared
//!   collation or known counts cannot support exact matching. A live plan (a binding with a
//!   statistics command) also refuses when the counts it needs are absent; offline it assumes
//!   the missing count conditions hold. Keys with case variants are not related;
//! - for a key of several parts or of a calculation (rule R2.11, [`ColumnDefinition::
//!   ComputedKey`]): a calculation on the one side, a text part computed by a calculation, or a
//!   one side whose combinations are not unique. The staged copy's statistics count the
//!   combinations themselves ([`relationship_key_values`], [`crate::names::KeyCounts`]); where
//!   they do not, a part unique alone shows the combinations unique, and live, nothing else
//!   does.
//!
//! Not established against Tableau: how it treats unmatched rows on either side, null keys,
//! and a one side whose key is not unique (`docs/spikes/data-model.md`, "Relationships").

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use rfm_ir::plan::{
    BinaryOperator, Blocker, Branch, ColumnDefinition, ColumnRef, ExprNode, LodRealization, Lookup,
    LookupKey, ModelColumn, ParameterEffect, PlanWarning, QueryPlan, Relationship, ScalarFunction,
    ScalarType, SemiJoin, TypedExpr, WorksheetPlan,
};
use rfm_ir::semantic::{AggregateFunction, SemanticModel, WorksheetSemantics};
use sha2::{Digest, Sha256};

mod join_grain;

use super::collation::{column_case_rule, column_ignores_accents};
use super::design::Design;
use super::engines::lookup_fixed_nesting_blockers;
use super::measures::join_grain::join_has_native_measure;
use super::options::{Deviation, Experiments, PlanOptions};
use super::param_aggregates::lower_measure_defaults;
use super::worksheet::{Designs, Outcome, plan_sheet_with_defaults, restrict};
use crate::expr::{DateSettings, Fold, Lowering};
use crate::names::{
    BoundColumn, BoundRelationship, CaseRule, KeyCounts, KeyPart, LOOKUP_ALIAS_PREFIX, NameMap,
    RelationshipKey, SourceBinding,
};

/// The prefix of the mark of a related table's staged column while the worksheet is planned
/// against the root. Staged Delta names are slugs, which never start with an underscore.
const MARK: &str = "__rfm_t";

/// The mark of the related table numbered `index` (from 1; the root is 0 and is unmarked).
fn mark(index: usize) -> String {
    format!("{MARK}{index}__")
}

/// The index of the table a marked staged name belongs to, and the name without its mark.
fn split_mark(name: &str) -> Option<(usize, &str)> {
    let rest = name.strip_prefix(MARK)?;
    let (digits, own) = rest.split_once("__")?;
    Some((digits.parse().ok()?, own))
}

/// What planning across relationships needs of the worksheet's planning.
pub(super) struct Across<'a> {
    pub(super) model: &'a SemanticModel,
    pub(super) names: &'a NameMap,
    pub(super) options: &'a PlanOptions,
    pub(super) experiments: &'a Experiments,
    pub(super) ws: &'a WorksheetSemantics,
    pub(super) designs: &'a Designs,
    pub(super) datasource: &'a str,
    pub(super) binding: &'a SourceBinding,
}

/// One edge of the tree, oriented away from the root.
struct Edge<'b> {
    /// The key of the table nearer the root: the relationship's many side.
    many: &'b RelationshipKey,
    /// The key of the table further from it: the one side.
    one: &'b RelationshipKey,
    relationship: &'b BoundRelationship,
}

/// What an edge's integer keys number.
enum EdgeKeys {
    /// One field at each end (rule R2): the one side's values ([`ColumnDefinition::Key`]).
    Single,
    /// Several parts, or a calculation (rule R2.11): the one side's combinations
    /// ([`ColumnDefinition::ComputedKey`]).
    Computed {
        /// The many side's values, one per part, over its own staged columns.
        many: Vec<TypedExpr>,
        /// The one side's values, one per part: its staged key columns.
        one: Vec<TypedExpr>,
        /// The one side's staged key columns, one per part.
        keys: Vec<String>,
    },
}

/// A staged column as a row-level value.
fn source(value_type: ScalarType, nullable: bool, column: &str) -> TypedExpr {
    TypedExpr {
        value_type,
        nullable,
        node: ExprNode::Source {
            column: column.to_owned(),
        },
    }
}

/// A part of a relationship's key computed by `formula`, a calculation of the fields of the
/// table `relation` of the data source `datasource`, as a row-level value of its staged
/// columns. With `raw` (the deviation [`Deviation::ComputedKeyRawField`]), the first field it
/// reads instead.
fn lower_part(
    model: &SemanticModel,
    datasource: &str,
    binding: &SourceBinding,
    formula: &str,
    relation: &str,
    raw: bool,
) -> Result<TypedExpr, String> {
    use rfm_ir::calc::Expr;
    use rfm_ir::semantic::{
        Calc, CalcLevel, CalcStatus, FieldKind, ReferenceForm, ResolvedReference,
    };
    let refused = |why: &str| format!("the key {formula} {why} (R2.11)");
    let parsed = rfm_calc::parse(formula);
    let Some(expr) = parsed.expr.clone().filter(|_| !parsed.has_errors()) else {
        return Err(refused("does not parse"));
    };
    let mut uses = Vec::new();
    rfm_calc::visit::fold(&expr, &mut |e: &Expr, _: Vec<()>| {
        if let Expr::Field(f) = e {
            uses.push(f.clone());
        }
    });
    let mut references = Vec::new();
    let mut fields = Vec::new();
    for f in &uses {
        let name = format!("[{}]", f.name.replace(']', "]]"));
        let field = model.fields.iter().find(|x| {
            x.datasource == datasource && x.name == name && x.kind == FieldKind::Physical
        });
        let bound = binding.fields.get(&name);
        let (Some(field), Some(bound)) = (field, bound) else {
            return Err(refused("reads a field that is not a staged column"));
        };
        if bound.relation != relation {
            return Err(refused("reads another table"));
        }
        references.push(ResolvedReference {
            span: f.span,
            raw: f.raw.clone(),
            form: if f.bare {
                ReferenceForm::Bare
            } else {
                ReferenceForm::Bracketed
            },
            target: Some(field.id.clone()),
            by_caption: false,
        });
        fields.push(field);
    }
    let Some(first) = fields.first() else {
        return Err(refused("reads no field"));
    };
    let mut lowering = Lowering::new(model, binding);
    if let Some(info) = model.datasources.iter().find(|d| d.name == datasource) {
        lowering.dates = DateSettings::of(info);
    }
    if raw {
        return lowering
            .field_row(first)
            .ok_or_else(|| refused("reads a field that is not planned"));
    }
    let mut field = (*first).clone();
    field.kind = FieldKind::Calculated;
    field.name = format!("[{formula}]");
    field.calc = Some(Calc {
        formula: formula.to_owned(),
        expr: Some(expr),
        status: CalcStatus::Resolved,
        references,
        functions: Vec::new(),
        dependencies: Default::default(),
        level: Some(CalcLevel::RowLevel),
        lod: Default::default(),
        volatility: Default::default(),
        node_levels: Vec::new(),
        stage: None,
    });
    let Some(value) = lowering.field_row(&field) else {
        let why = lowering.blockers.first().map(|b| b.message.clone());
        return Err(refused(&format!(
            "is not planned: {}",
            why.unwrap_or_else(|| "it does not lower".to_owned())
        )));
    };
    let mut row = true;
    crate::functions::visit(&value, &mut |e| {
        row &= matches!(
            e.node,
            ExprNode::Source { .. }
                | ExprNode::Literal { .. }
                | ExprNode::Unary { .. }
                | ExprNode::Binary { .. }
                | ExprNode::If { .. }
                | ExprNode::Call { .. }
        );
    });
    if !row || sources(&value).is_empty() {
        return Err(refused("is not a value of the table's own row"));
    }
    Ok(value)
}

/// One end of a relationship's key as the derive step computes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValues {
    /// The staged Delta table of the end.
    pub delta_table: String,
    /// One Spark SQL expression per part of the key, over the table's staged columns.
    pub parts: Vec<String>,
}

/// The keys of a bound relationship ([`crate::names::SourceBinding::relationships`]) whose
/// counts the staged copy's statistics can hold ([`NameMap::set_key_counts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationshipKeyValues {
    /// The data source.
    pub datasource: String,
    /// The relationship's position in its binding's relationships.
    pub index: usize,
    /// The first end's key.
    pub first: KeyValues,
    /// The second end's key.
    pub second: KeyValues,
}

/// The keys of every bound relationship of `names` whose parts are each a staged column or a
/// calculation of its table's staged columns, with the same type at both ends: what rule
/// R2.11 relates on, for the statistics program to count. A relationship with any other part
/// is left out; no rule relates on it.
#[must_use]
pub fn relationship_key_values(
    model: &SemanticModel,
    names: &NameMap,
) -> Vec<RelationshipKeyValues> {
    let end = |datasource: &str,
               binding: &SourceBinding,
               key: &RelationshipKey|
     -> Option<(Vec<ScalarType>, KeyValues)> {
        let mut types = Vec::new();
        let mut parts = Vec::new();
        for part in &key.parts {
            let (value_type, sql) = match part {
                KeyPart::Field { field, delta_name } => (
                    binding.fields.get(field)?.value_type?,
                    crate::sql::ident(delta_name),
                ),
                KeyPart::Formula { formula } => {
                    let value =
                        lower_part(model, datasource, binding, formula, &key.relation, false)
                            .ok()?;
                    (value.value_type, crate::sql::row_sql(&value).ok()?)
                }
            };
            types.push(value_type);
            parts.push(sql);
        }
        Some((
            types,
            KeyValues {
                delta_table: key.delta_table.clone(),
                parts,
            },
        ))
    };
    let mut out = Vec::new();
    for (datasource, binding) in &names.sources {
        for (index, relationship) in binding.relationships.iter().enumerate() {
            let (Some((first_types, first)), Some((second_types, second))) = (
                end(datasource, binding, &relationship.first),
                end(datasource, binding, &relationship.second),
            ) else {
                continue;
            };
            if first_types.is_empty() || first_types != second_types {
                continue;
            }
            out.push(RelationshipKeyValues {
                datasource: datasource.clone(),
                index,
                first,
                second,
            });
        }
    }
    out
}

// CLDR's root table has no ASCII contractions or shared ASCII primaries except case pairs
// and ignorable controls. The standard tailorings, including CLDR's `common/collation/ja.xml`
// and `ko.xml`, add no equality between different ASCII strings. Node ICU 78.3 (CLDR 48)
// confirms no extra equalities on short ASCII strings at primary through tertiary strength.
// Japanese equates full-width forms with ASCII at tertiary strength, so both key ends must
// be counted as ASCII-only.
const KEY_EQUALITY_LANGUAGES: &[&str] =
    &["DE", "EN", "FR", "ID", "IT", "JA", "KO", "MS", "NL", "PT"];

#[derive(Clone, Copy)]
enum ExactKeyProof {
    Exact,
    NotExact,
    Unknown(&'static str),
}

/// Check the declared collation in either mode. A present count decides in either mode; an
/// absent count passes offline and refuses live, where the binding has a statistics command.
fn check_key_collation(
    field: &str,
    column: &BoundColumn,
    partner: (&str, &BoundColumn),
    proof: ExactKeyProof,
    live: bool,
) -> Result<(), Refusal> {
    let (other_field, other) = partner;
    let Some(collation) = column.collation.as_deref() else {
        return Err(Refusal::member(
            "keyCollation",
            format!(
                "the text key {field} declares no collation; the derive step matches it exactly"
            ),
        ));
    };
    if collation.eq_ignore_ascii_case("binary") {
        return Ok(());
    }
    let refuses = |reason| {
        Refusal::member(
            "keyCollation",
            format!(
                "the derive step matches the text key {field} exactly, but its declared \
                 collation {collation:?} {reason}"
            ),
        )
    };
    let uncounted = |count: &str| {
        Refusal::member(
            "keyCollation",
            format!(
                "the derive step matches the text key {field} exactly, but the count of {count} \
                 needed to check its declared collation {collation:?} is not known: the staged \
                 copy's statistics do not count it"
            ),
        )
    };
    let language = collation
        .split('_')
        .next()
        .and_then(|token| token.strip_prefix('L'));
    let rule = match (language, column_case_rule(column)) {
        (None, _) | (_, None) => return Err(refuses("cannot be interpreted")),
        (_, Some(_))
            if collation
                .split('_')
                .skip(1)
                .any(|token| token.starts_with('V')) =>
        {
            return Err(refuses(
                "uses a collation variant whose comparison has not been checked",
            ));
        }
        (Some(language), Some(_))
            if language != "ROOT" && !KEY_EQUALITY_LANGUAGES.contains(&language) =>
        {
            return Err(refuses("uses an unsupported language for key equality"));
        }
        (_, Some(rule)) => rule,
    };
    if other
        .collation
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case("binary"))
    {
        let counts = [column.non_ascii_count, other.non_ascii_count];
        if counts.into_iter().flatten().any(|count| count > 0) {
            return Err(Refusal::member(
                "keyCollation",
                format!(
                    "the derive step matches the text key {field} exactly, but its declared \
                     collation {collation:?} is paired with the binary key {other_field}; \
                     a mixed ICU/binary key requires ASCII-only counts at both ends"
                ),
            ));
        }
        if live && counts.contains(&None) {
            return Err(uncounted(&format!(
                "non-ASCII values at both ends ({field} and {other_field})"
            )));
        }
    }
    if matches!(proof, ExactKeyProof::Exact) {
        return Ok(());
    }
    let reason = match rule {
        CaseRule::Distinguishes if column_ignores_accents(column) => {
            "can match values that differ only in accents"
        }
        CaseRule::Distinguishes => {
            return match column.non_ascii_count {
                Some(0) => Ok(()),
                Some(_) => Err(refuses(
                    "may treat differently encoded forms of the same text as equal",
                )),
                None if live => Err(uncounted("non-ASCII values")),
                None => Ok(()),
            };
        }
        CaseRule::Ignores => "can match values that differ only in case",
    };
    match proof {
        ExactKeyProof::NotExact => Err(refuses(reason)),
        ExactKeyProof::Unknown(count) if live => Err(uncounted(count)),
        ExactKeyProof::Exact | ExactKeyProof::Unknown(_) => Ok(()),
    }
}

fn check_key_case_variants(key: &str, variants: Option<bool>, live: bool) -> Result<(), String> {
    match variants {
        Some(true) => Err(format!(
            "the text key {key} holds values that differ only in case, which the derive step's \
             binary match and Tableau's collation would relate differently"
        )),
        None if live => Err(format!(
            "whether the text key {key} holds values that differ only in case is not known: the \
             staged copy's statistics do not count it"
        )),
        _ => Ok(()),
    }
}

/// R2.6: the derive step's match is binary; whether Tableau's ignores trailing spaces is not
/// established, so a text key that has any is not related.
fn trailing_spaces(key: &str, column: &BoundColumn, live: bool) -> Result<(), String> {
    match column.trailing_space_count {
        Some(n) if n > 0 => Err(format!(
            "the text key {key} holds {n} values that end in white space, which Tableau may \
             relate to the same values without it (R2.6)"
        )),
        None if live => Err(format!(
            "whether the text key {key} holds values that end in white space is not known: the \
             staged copy's statistics do not count it (R2.6)"
        )),
        _ => Ok(()),
    }
}

/// The tables a worksheet reads, connected through the relationship tree from a root.
struct Tree<'b> {
    /// The root's relation: the table every measure reads.
    root: &'b str,
    /// The other tables, nearest first; table `i` of the tree is `tables[i - 1]`.
    tables: Vec<&'b str>,
    /// One edge per table of `tables`, in the same order: the edge to its parent.
    edges: Vec<Edge<'b>>,
}

impl Tree<'_> {
    fn index(&self, relation: &str) -> Option<usize> {
        if relation == self.root {
            return Some(0);
        }
        self.tables
            .iter()
            .position(|t| *t == relation)
            .map(|i| i + 1)
    }

    /// The edge indexes on the path from the given table to the root.
    fn path(&self, mut index: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::from_fn(move || {
            let edge = index.checked_sub(1)?;
            index = self.index(&self.edges[edge].many.relation)?;
            Some(edge)
        })
    }
}

/// A legacy refusal or a named member of `multipleTables`.
#[derive(Debug)]
pub(super) struct Refusal {
    pub(super) member: Option<&'static str>,
    pub(super) message: String,
}

impl Refusal {
    pub(super) fn member(member: &'static str, message: impl Into<String>) -> Self {
        Self {
            member: Some(member),
            message: message.into(),
        }
    }
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self {
            member: None,
            message,
        }
    }
}

impl From<&str> for Refusal {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl Across<'_> {
    /// The worksheet planned across the relationships that connect the logical tables
    /// `relations`, with one design per table of the tree.
    ///
    /// # Errors
    ///
    /// Why R2 does not apply, for the `multipleTables` blocker's message.
    pub(super) fn plan(
        &self,
        relations: &[&str],
        counted: &BTreeSet<&str>,
        mut plan: WorksheetPlan,
        reads: BTreeSet<String>,
    ) -> Result<Outcome, Refusal> {
        // The root is the table the measures read; try each. A count of a logical table's rows
        // (rule R2.10) is a count of the root's rows, so only the counted table can be the root.
        if counted.len() > 1 {
            let captions: Vec<&str> = counted.iter().map(|r| self.caption(r)).collect();
            return Err(format!(
                "the worksheet counts the rows of several tables ({})",
                captions.join(", ")
            )
            .into());
        }
        let mut reasons = Vec::new();
        let mut named = None;
        for root in relations {
            if let Some(table) = counted.first()
                && table != root
            {
                reasons.push(format!(
                    "the count of `{}`'s rows is planned only with `{}` as the root",
                    self.caption(table),
                    self.caption(table)
                ));
                continue;
            }
            match self
                .tree(root, relations)
                .map_err(Refusal::from)
                .and_then(|tree| self.orient(&tree))
            {
                Ok(Oriented {
                    query,
                    designs,
                    folds,
                    parameters,
                    warnings,
                    blockers,
                }) => {
                    if !blockers.is_empty() {
                        plan.blockers = blockers;
                        return Ok(Outcome {
                            plan,
                            designs: Vec::new(),
                            reads,
                            folds: Vec::new(),
                        });
                    }
                    // The record of what the worksheet's parameters change, as plan_sheet
                    // keeps it: the query module's inputs are read from it.
                    plan.parameters = parameters;
                    plan.warnings = warnings;
                    plan.guards = crate::dax::runtime_guards(&query);
                    plan.query = Some(query);
                    plan.blockers.clear();
                    return Ok(Outcome {
                        plan,
                        designs,
                        reads,
                        folds,
                    });
                }
                Err(reason) => {
                    named = named.or(reason.member);
                    reasons.push(reason.message);
                }
            }
        }
        reasons.sort();
        reasons.dedup();
        Err(Refusal {
            member: named,
            message: reasons.join("; "),
        })
    }

    fn caption<'s>(&'s self, relation: &'s str) -> &'s str {
        self.binding
            .tables
            .iter()
            .find(|t| t.relation == relation)
            .and_then(|t| t.logical_table.as_deref())
            .unwrap_or(relation)
    }

    /// The smallest subtree of the relationship tree, rooted at `root`, that holds every table
    /// of `relations`.
    fn tree<'s>(&'s self, root: &'s str, relations: &[&'s str]) -> Result<Tree<'s>, String> {
        let mut pairs: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for r in &self.binding.relationships {
            let (a, b) = (r.first.relation.as_str(), r.second.relation.as_str());
            *pairs.entry((a.min(b), a.max(b))).or_default() += 1;
        }
        if let Some(((a, b), n)) = pairs.iter().find(|(_, n)| **n > 1) {
            return Err(format!(
                "{n} relationships join `{}` and `{}`",
                self.caption(a),
                self.caption(b)
            ));
        }
        // Breadth first from the root: each reached table's edge to its parent.
        let mut parent: BTreeMap<&str, Edge<'s>> = BTreeMap::new();
        let mut order = Vec::new();
        let mut queue = VecDeque::from([root]);
        let mut seen = BTreeSet::from([root]);
        while let Some(at) = queue.pop_front() {
            for r in &self.binding.relationships {
                let BoundRelationship { first, second, .. } = r;
                let (near, far) = if first.relation == at {
                    (first, second)
                } else if second.relation == at {
                    (second, first)
                } else {
                    continue;
                };
                if seen.insert(far.relation.as_str()) {
                    parent.insert(
                        far.relation.as_str(),
                        Edge {
                            many: near,
                            one: far,
                            relationship: r,
                        },
                    );
                    order.push(far.relation.as_str());
                    queue.push_back(far.relation.as_str());
                }
            }
        }
        let mut needed = BTreeSet::new();
        for relation in relations {
            if *relation == root {
                continue;
            }
            if !seen.contains(relation) {
                return Err(format!(
                    "no relationship of equalities connects `{}` to `{}`",
                    self.caption(relation),
                    self.caption(root)
                ));
            }
            let mut at = *relation;
            while at != root && needed.insert(at) {
                at = parent[at].many.relation.as_str();
            }
        }
        let mut tables = Vec::new();
        let mut edges = Vec::new();
        for table in order.into_iter().filter(|t| needed.contains(t)) {
            if let Some(edge) = parent.remove(table) {
                tables.push(table);
                edges.push(edge);
            }
        }
        Ok(Tree {
            root,
            tables,
            edges,
        })
    }

    /// What an edge relates on, once its keys are found to carry a many-to-one relationship.
    fn check_keys(&self, edge: &Edge, lookup: bool) -> Result<EdgeKeys, Refusal> {
        match (edge.many.single(), edge.one.single()) {
            (Some(many), Some(one)) => self.check_single(edge, many.0, one.0, lookup),
            _ => self.check_computed(edge, lookup),
        }
    }

    /// If every key at one end already matches, a new match from case folding would need two
    /// variants at the other end. Count both ends and exclude accents, encoding differences
    /// and trailing spaces as well. A computed text part is still refused by `check_computed`.
    fn keys_proven_exact(&self, edge: &Edge) -> ExactKeyProof {
        let mut missing = match (edge.many.counts, edge.one.counts) {
            (Some(many), Some(one)) if many.unmatched != 0 && one.unmatched != 0 => {
                return ExactKeyProof::NotExact;
            }
            (Some(_), Some(_)) => None,
            _ => Some("unmatched keys at both ends"),
        };
        for part in [edge.many, edge.one].into_iter().flat_map(|key| &key.parts) {
            let KeyPart::Field { field, .. } = part else {
                continue;
            };
            let Some(column) = self.binding.fields.get(field) else {
                missing.get_or_insert("values of an unstaged key part");
                continue;
            };
            if column.value_type != Some(ScalarType::String) {
                continue;
            }
            match (column.distinct_count, column.case_folded_distinct_count) {
                (Some(raw), Some(folded)) if raw != folded => return ExactKeyProof::NotExact,
                (Some(_), Some(_)) => {}
                (None, _) => {
                    missing.get_or_insert("distinct values");
                }
                (_, None) => {
                    missing.get_or_insert("case-folded distinct values");
                }
            }
            for (count, label) in [
                (column.non_ascii_count, "non-ASCII values"),
                (
                    column.trailing_space_count,
                    "values that end in white space",
                ),
            ] {
                match count {
                    Some(0) => {}
                    Some(_) => return ExactKeyProof::NotExact,
                    None => {
                        missing.get_or_insert(label);
                    }
                }
            }
        }
        missing.map_or(ExactKeyProof::Exact, ExactKeyProof::Unknown)
    }

    /// Why an edge's keys of one field cannot carry a many-to-one relationship, when the
    /// staged copy's statistics show it.
    fn check_single(
        &self,
        edge: &Edge,
        many_field: &str,
        one_field: &str,
        lookup: bool,
    ) -> Result<EdgeKeys, Refusal> {
        let field = |f: &str| self.binding.fields.get(f);
        let (Some(many), Some(one)) = (field(many_field), field(one_field)) else {
            return Err("a relationship's key is not staged".into());
        };
        if many.value_type != one.value_type || many.value_type.is_none() {
            return Err(
                format!("the keys {many_field} and {one_field} have different types").into(),
            );
        }
        let live = self.binding.statistics_command.is_some();
        if many.value_type == Some(ScalarType::String) {
            let proof = self.keys_proven_exact(edge);
            check_key_collation(many_field, many, (one_field, one), proof, live)?;
            check_key_collation(one_field, one, (many_field, many), proof, live)?;
        }
        let many_variants = many.has_case_variants();
        let one_variants = one.has_case_variants();
        if many_variants == Some(true) || one_variants == Some(true) {
            return Err(format!(
                "the text key {many_field} or {one_field} holds values that differ only in \
                 case, which the derive step's binary match and Tableau's collation would \
                 relate differently"
            )
            .into());
        }
        // R2.6: the derive step's match is binary; whether Tableau's ignores trailing spaces is
        // not established, so a text key that has any is not related.
        if many.value_type == Some(ScalarType::String) {
            for (key, column, variants) in [
                (many_field, many, many_variants),
                (one_field, one, one_variants),
            ] {
                check_key_case_variants(key, variants, live)?;
                trailing_spaces(key, column, live)?;
            }
        }
        if lookup {
            // R3 checks the complete key and both ends with P2 rather than these counts.
            return Ok(EdgeKeys::Single);
        }
        // R2.5: a null key on the one side would be a real member that the many side's null and
        // unmatched keys (null integer keys) relate to; Tableau relates no null key.
        self.one_side_nulls(edge, one_field, one)?;
        let rows = self.one_side_rows(edge);
        match (one.distinct_count, rows) {
            (Some(distinct), Some(rows)) if distinct != rows => Err(format!(
                "the key {one_field} of `{}` is not unique ({distinct} distinct values on {rows} \
                 rows, nulls not counted): a many-to-many relationship is not planned",
                self.caption(&edge.one.relation)
            )
            .into()),
            (None, _) | (_, None) if live => Err(format!(
                "whether the key {one_field} of `{}` is unique is not known: the staged copy's \
                 statistics do not count it",
                self.caption(&edge.one.relation)
            )
            .into()),
            _ => Ok(EdgeKeys::Single),
        }
    }

    /// R2.5 for one staged column of the one side's key.
    fn one_side_nulls(&self, edge: &Edge, field: &str, one: &BoundColumn) -> Result<(), String> {
        if let Some(nulls) = one.null_count.filter(|n| *n > 0) {
            return Err(format!(
                "the key {field} of `{}` holds {nulls} nulls, which the model would relate to the \
                 rows of `{}` whose key is null or matches nothing (R2.5)",
                self.caption(&edge.one.relation),
                self.caption(&edge.many.relation)
            ));
        }
        Ok(())
    }

    fn one_side_rows(&self, edge: &Edge) -> Option<u64> {
        self.rows(edge.one)
    }

    fn rows(&self, key: &RelationshipKey) -> Option<u64> {
        self.binding
            .tables
            .iter()
            .find(|t| t.relation == key.relation)
            .and_then(|t| t.row_count)
    }

    fn not_counted(&self, key: &RelationshipKey) -> Refusal {
        Refusal::member(
            "keyNotCounted",
            format!(
                "the staged copy's statistics do not count the key {} of `{}`",
                key.describe(),
                self.caption(&key.relation)
            ),
        )
    }

    fn counts(&self, key: &RelationshipKey) -> Result<Option<KeyCounts>, Refusal> {
        if self.binding.statistics_command.is_none() {
            return Ok(None);
        }
        key.counts.map(Some).ok_or_else(|| self.not_counted(key))
    }

    /// Whether only the key of `edge`'s near end repeats: by the staged copy's exact counts,
    /// or without a copy by the saved estimates, below half of the table's largest.
    fn root_is_many_side(&self, edge: &Edge) -> Result<(), &'static str> {
        let live = self.binding.statistics_command.is_some();
        let repeats = |key: &RelationshipKey| {
            let column = self.binding.fields.get(key.single()?.0)?;
            if live {
                let filled = column.distinct_count?.saturating_add(column.null_count?);
                return Some(filled < self.rows(key)?);
            }
            let fields = self.binding.fields.values();
            let own = fields.filter(|c| c.relation == key.relation);
            let largest = own.filter_map(|c| c.approx_count).max()?;
            Some(column.approx_count?.saturating_mul(2) < largest)
        };
        match (repeats(edge.many), repeats(edge.one)) {
            (Some(true), Some(false)) => match edge.many.counts {
                None if live => Err("missing staged key counts"),
                Some(c) if c.unmatched > 0 || c.null_keys > 0 => {
                    Err("root rows have no related row")
                }
                _ => Ok(()),
            },
            (Some(false), Some(true)) => Err("the root is not the many side"),
            (Some(_), Some(_)) => Err("no single many side"),
            _ if live => Err("missing staged key counts"),
            _ => Err("missing saved key counts"),
        }
    }

    fn check_settings(&self, edge: &Edge) -> Result<(), Refusal> {
        let r = edge.relationship;
        for setting in &r.settings {
            let end = match (
                setting.element.as_str(),
                setting.attribute.as_deref(),
                setting.value.as_deref(),
            ) {
                ("first-end-point", Some("unique-key"), Some("true")) => &r.first,
                ("second-end-point", Some("unique-key"), Some("true")) => &r.second,
                _ => {
                    let name = match (&setting.attribute, &setting.value) {
                        (Some(attribute), Some(value)) => {
                            format!("{}@{attribute}={value:?}", setting.element)
                        }
                        _ => setting.element.clone(),
                    };
                    return Err(Refusal::member(
                        "relationshipSettings",
                        format!("the relationship has the non-default setting {name}"),
                    ));
                }
            };
            if let Some(counts) = self.counts(end)? {
                let rows = self.rows(end).ok_or_else(|| self.not_counted(end))?;
                if counts.distinct != rows || counts.null_keys > 0 {
                    return Err(Refusal::member(
                        "relationshipSettings",
                        format!(
                            "the key {} of `{}` is marked unique, but has {} distinct, {} \
                             nullKeys, {rows} rows",
                            end.describe(),
                            self.caption(&end.relation),
                            counts.distinct,
                            counts.null_keys
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Rule R2.11: an edge whose key has several parts, or a part computed by a calculation of
    /// the many side's fields. The one side's parts are staged columns, whose nulls, case
    /// variants, trailing spaces and distinct values the staged copy's statistics count; its
    /// combinations are unique when one part is, and not unique when the parts' distinct
    /// values cannot make one combination per row.
    fn check_one_side_parts<'a, T>(
        &self,
        edge: &Edge<'a>,
        mut field: impl FnMut(&'a str) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        if edge.many.parts.len() != edge.one.parts.len() {
            return Err("a relationship's ends have different numbers of parts".to_owned());
        }
        edge.one
            .parts
            .iter()
            .map(|part| match part {
                KeyPart::Field { field: name, .. } => field(name),
                KeyPart::Formula { .. } => {
                    let one_key = edge.one.describe();
                    let one_caption = self.caption(&edge.one.relation);
                    Err(format!(
                        "the key {one_key} of `{one_caption}` is computed by a calculation: rule \
                         R2.11 relates a computed key only on the many side's end, and the worksheet \
                         reaches `{one_caption}` as the one side"
                    ))
                }
            })
            .collect()
    }

    fn check_computed(&self, edge: &Edge, lookup: bool) -> Result<EdgeKeys, Refusal> {
        let (many_key, one_key) = (edge.many.describe(), edge.one.describe());
        let one_caption = self.caption(&edge.one.relation);
        if self.options.deviation == Some(Deviation::RelationshipAsInnerJoin) {
            return Err(format!(
                "the relationship on {many_key} and {one_key} is not one field at each end, \
                 which the inner join's semi join does not cover"
            )
            .into());
        }
        let live = self.binding.statistics_command.is_some();
        let proof = self.keys_proven_exact(edge);
        let ones = self.check_one_side_parts(edge, |field| {
            let Some(column) = self.binding.fields.get(field) else {
                return Err("a relationship's key is not staged".to_owned());
            };
            Ok((field, column))
        })?;
        let mut many_parts = Vec::new();
        let mut one_parts = Vec::new();
        for (part, (one_field, one)) in edge.many.parts.iter().zip(&ones) {
            let Some(one_type) = one.value_type else {
                return Err(format!("the key {one_field} has a type that is not planned").into());
            };
            let text = one_type == ScalarType::String;
            let value = match part {
                KeyPart::Field { field, delta_name } => {
                    let Some(many) = self.binding.fields.get(field) else {
                        return Err("a relationship's key is not staged".into());
                    };
                    if many.value_type != Some(one_type) {
                        return Err(format!(
                            "the keys {field} and {one_field} have different types"
                        )
                        .into());
                    }
                    if text {
                        check_key_collation(field, many, (one_field, one), proof, live)?;
                        check_key_collation(one_field, one, (field, many), proof, live)?;
                        check_key_case_variants(field, many.has_case_variants(), live)?;
                        trailing_spaces(field, many, live)?;
                    }
                    source(one_type, many.nullable, delta_name)
                }
                KeyPart::Formula { formula } => {
                    let raw = self.options.deviation == Some(Deviation::ComputedKeyRawField);
                    let value = self.lower_part(formula, &edge.many.relation, raw)?;
                    if value.value_type != one_type && !raw {
                        return Err(format!(
                            "the key {formula} and {one_field} have different types"
                        )
                        .into());
                    }
                    if text {
                        return Err(format!(
                            "the text key {formula} is computed by a calculation: whether its \
                             values differ only in case or end in white space is not counted \
                             (R2.11)"
                        )
                        .into());
                    }
                    value
                }
            };
            if text {
                check_key_case_variants(one_field, one.has_case_variants(), live)?;
                trailing_spaces(one_field, one, live)?;
            }
            if !lookup {
                self.one_side_nulls(edge, one_field, one)?;
            }
            many_parts.push(value);
            one_parts.push(source(one_type, one.nullable, &one.delta_name));
        }
        let rows = self.one_side_rows(edge);
        let keys = ones.iter().map(|(_, c)| c.delta_name.clone()).collect();
        let computed = EdgeKeys::Computed {
            many: many_parts,
            one: one_parts,
            keys,
        };
        if lookup {
            return Ok(computed);
        }
        // The relationship statistics count the combinations themselves: unique exactly when
        // every row with no null part has its own (rows with a null part are refused above).
        if let (Some(counts), Some(rows)) = (edge.one.counts, rows) {
            if counts.distinct + counts.null_keys == rows {
                return Ok(computed);
            }
            return Err(format!(
                "the key {one_key} of `{one_caption}` is not unique ({} distinct combinations \
                 on {} rows with no null part): a many-to-many relationship is not planned",
                counts.distinct,
                rows - counts.null_keys.min(rows)
            )
            .into());
        }
        let distinct: Option<Vec<u64>> = ones.iter().map(|(_, c)| c.distinct_count).collect();
        let no_nulls = ones.iter().all(|(_, c)| c.null_count == Some(0));
        let unknown = || {
            Err(format!(
                "whether the key {one_key} of `{one_caption}` is unique is not known: the staged \
                 copy's statistics do not count its combinations (R2.11)"
            )
            .into())
        };
        match (distinct, rows) {
            (Some(distinct), Some(rows)) if !distinct.contains(&rows) => {
                // At most the product of the parts' distinct values, when no part is null.
                let most = distinct.iter().try_fold(1u64, |acc, n| acc.checked_mul(*n));
                if ones.len() == 1 || (no_nulls && most.is_some_and(|m| m < rows)) {
                    return Err(format!(
                        "the key {one_key} of `{one_caption}` is not unique (at most {} \
                         distinct values on {rows} rows): a many-to-many relationship is not \
                         planned",
                        most.unwrap_or(u64::MAX)
                    )
                    .into());
                }
                if live {
                    return unknown();
                }
            }
            (None, _) | (_, None) if live => return unknown(),
            _ => {}
        }
        Ok(computed)
    }

    /// A part of the many side's key computed by `formula` ([`lower_part`]).
    fn lower_part(&self, formula: &str, relation: &str, raw: bool) -> Result<TypedExpr, String> {
        lower_part(
            self.model,
            self.datasource,
            self.binding,
            formula,
            relation,
            raw,
        )
    }

    fn lookup_edges(
        &self,
        tree: &Tree,
        columns: &[ModelColumn],
        join: Option<&join_grain::JoinGrain>,
    ) -> Result<(BTreeSet<usize>, BTreeSet<usize>), Refusal> {
        let mut edges = BTreeSet::new();
        let mut fixed_sides = BTreeSet::new();
        for column in columns {
            if join.is_some_and(|j| j.values.contains_key(&column.name)) {
                continue;
            }
            let ColumnDefinition::Derived { expr } = &column.definition else {
                continue;
            };
            let marks = table_marks(expr);
            if marks.len() < 2 {
                continue;
            }
            if self.reversed_join(tree, expr, &marks) {
                continue;
            }
            if marks.iter().flatten().any(|i| {
                tree.path(*i)
                    .filter(|&j| {
                        let end = tree.edges[j].one;
                        end.counts
                            .zip(self.rows(end))
                            .is_some_and(|(counts, rows)| {
                                counts.distinct < rows.saturating_sub(counts.null_keys)
                            })
                    })
                    .take(2)
                    .count()
                    == 2
            }) {
                return Err(Refusal::member(
                    "fanOutChain",
                    format!(
                        "the column `{}` crosses two or more steps toward a many side",
                        column.name
                    ),
                ));
            }
            if let Some(form) = self.checked_lookup_form(tree, expr, &marks, &column.name)? {
                if let LookupForm::OneSideFixed(sides) = form {
                    fixed_sides.extend(sides);
                }
                edges.extend(marks.into_iter().flatten().map(|i| i - 1));
            }
        }
        Ok((edges, fixed_sides))
    }

    fn checked_lookup_form(
        &self,
        tree: &Tree,
        expr: &TypedExpr,
        marks: &BTreeSet<Option<usize>>,
        column: &str,
    ) -> Result<Option<LookupForm>, Refusal> {
        let form = lookup_form(tree, expr, marks, column);
        if matches!(&form, Err(reason) if reason.member == Some("lookupOfMixedLod")) {
            for edge in &tree.edges {
                self.check_one_side_parts(edge, |_| Ok(()))?;
            }
        }
        form
    }

    fn check_lookup_uniqueness(&self, edge: &Edge) -> Result<(), Refusal> {
        if let Some(counts) = self.counts(edge.one)? {
            let rows = self
                .one_side_rows(edge)
                .ok_or_else(|| self.not_counted(edge.one))?;
            if counts.distinct != rows || counts.null_keys != 0 {
                return Err(Refusal::member(
                    "manyToMany",
                    format!(
                        "the lookup key {} of `{}` is not unique ({} distinct, {} nullKeys, \
                         {rows} rows)",
                        edge.one.describe(),
                        self.caption(&edge.one.relation),
                        counts.distinct,
                        counts.null_keys
                    ),
                ));
            }
        }
        Ok(())
    }

    fn lookup(
        &self,
        edge: &Edge,
        keys: &EdgeKeys,
        columns: Vec<String>,
    ) -> Result<Lookup, Refusal> {
        let Some(index) = self
            .binding
            .tables
            .iter()
            .position(|t| t.relation == edge.one.relation)
        else {
            return Err("a lookup reads a table that is not staged".into());
        };
        let keys = match keys {
            EdgeKeys::Single => {
                let (Some((field, column)), Some((_, key))) =
                    (edge.many.single(), edge.one.single())
                else {
                    return Err("a lookup key is not one field".into());
                };
                let bound = &self.binding.fields[field];
                let Some(value_type) = bound.value_type else {
                    return Err("a lookup key's type is not planned".into());
                };
                vec![LookupKey {
                    column: source(value_type, bound.nullable, column),
                    key: key.to_owned(),
                }]
            }
            EdgeKeys::Computed { many, keys, .. } => many
                .iter()
                .cloned()
                .zip(keys.iter().cloned())
                .map(|(column, key)| LookupKey { column, key })
                .collect(),
        };
        Ok(Lookup {
            table: edge.one.delta_table.clone(),
            name: format!("{LOOKUP_ALIAS_PREFIX}{index}"),
            keys,
            columns,
            fixed: BTreeMap::new(),
            grouped: None,
            shift_keys: self.options.deviation == Some(Deviation::LookupIgnoresKey),
        })
    }

    fn check_lookup_use(
        &self,
        tree: &Tree,
        root: &Design,
        query: &QueryPlan,
        column: &ModelColumn,
        expr: &TypedExpr,
        marks: &BTreeSet<Option<usize>>,
    ) -> Result<(), Refusal> {
        let is_column = |c: &ColumnRef| c.table == root.table && c.column == column.name;
        let reads_column = |expr: &TypedExpr| {
            let mut found = false;
            crate::functions::visit(expr, &mut |e| {
                found |= match &e.node {
                    ExprNode::Column { column } => is_column(column),
                    ExprNode::Lod { name } => query.lods.iter().any(|lod| {
                        &lod.name == name
                            && matches!(&lod.realization, LodRealization::Column { column }
                                if is_column(column))
                    }),
                    _ => false,
                };
            });
            found
        };
        let mut bad_aggregate = None;
        let mut check = |expr| {
            crate::functions::visit(expr, &mut |value| {
                if let ExprNode::Aggregate { function, arg, .. } = &value.node
                    && !lookup_aggregate(*function)
                    && reads_column(arg)
                {
                    bad_aggregate = Some(*function);
                }
            });
        };
        for m in &query.measures {
            check(&m.expr);
        }
        for lod in &query.lods {
            if let LodRealization::Query { body, .. } = &lod.realization {
                check(body);
            }
        }
        if let Some(function) = bad_aggregate {
            return Err(Refusal::member(
                "lookupAggregate",
                format!(
                    "{} of the lookup column `{}` is not planned",
                    super::measures::aggregate_name(function),
                    column.name
                ),
            ));
        }

        let mut unmatched = BTreeSet::new();
        for i in marks.iter().flatten() {
            if self
                .counts(tree.edges[*i - 1].many)?
                .is_some_and(|c| c.unmatched > 0 || c.null_keys > 0)
            {
                unmatched.insert(*i);
            }
        }
        if unmatched.is_empty() {
            return Ok(());
        }
        let mut tests_null = false;
        crate::functions::visit(expr, &mut |e| {
            if let ExprNode::Call {
                function: ScalarFunction::IsNull | ScalarFunction::IfNull,
                args,
            } = &e.node
            {
                tests_null |= args.first().is_some_and(|x| {
                    table_marks(x)
                        .iter()
                        .flatten()
                        .any(|i| unmatched.contains(i))
                });
            }
        });
        if tests_null {
            return Err(Refusal::member(
                "nullTest",
                format!(
                    "the lookup column `{}` tests a one-side value for null with unmatched rows",
                    column.name
                ),
            ));
        }

        let sorted = self.ws.sorts.iter().filter_map(|s| s.using.as_ref());
        let derived_measure = |name| {
            query
                .measures
                .iter()
                .any(|m| m.name == name && reads_column(&m.expr))
        };
        if query.group_by.iter().any(is_column)
            || query
                .filters
                .iter()
                .any(|f| is_column(&f.column) || f.order.as_ref().is_some_and(is_column))
            || query
                .computed_dimensions
                .iter()
                .any(|d| d.reads.iter().any(is_column))
            || query
                .computed_filters
                .iter()
                .any(|f| f.reads.iter().any(is_column))
            || query
                .lods
                .iter()
                .any(|l| l.dimensions.iter().any(is_column))
            || root.row_filters.iter().any(|f| f.column == column.name)
            || query
                .measure_filters
                .iter()
                .any(|f| derived_measure(f.measure.as_str()))
            || query.table_calc_filters.iter().any(|f| {
                f.column.as_ref().is_some_and(is_column) || derived_measure(f.calc.as_str())
            })
            || sorted.into_iter().any(|id| {
                query
                    .measures
                    .iter()
                    .any(|m| &m.instance == id && reads_column(&m.expr))
                    || self
                        .model
                        .instance(id)
                        .and_then(|i| i.field.as_ref())
                        .is_some_and(|f| column.represents.contains(f))
            })
        {
            return Err(Refusal::member(
                "unmatchedDimension",
                format!(
                    "the lookup column `{}` is used as a dimension, filter or sort with \
                     unmatched rows",
                    column.name
                ),
            ));
        }
        Ok(())
    }

    fn lookup_value(
        &self,
        tree: &Tree,
        root: &mut Design,
        keys: &[Option<EdgeKeys>],
        expr: &TypedExpr,
        mut fixed: BTreeMap<usize, BTreeMap<String, TypedExpr>>,
    ) -> Result<TypedExpr, Refusal> {
        let mut by_side: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for column in sources(expr) {
            if let Some((i, own)) = split_mark(&column) {
                by_side.entry(i).or_default().push(own.to_owned());
            }
        }
        for &side in fixed.keys() {
            by_side.entry(side).or_default();
        }
        let mut lookups = BTreeMap::new();
        let mut matched = None;
        for (i, mut columns) in by_side {
            columns.sort();
            columns.dedup();
            let key = keys[i - 1]
                .as_ref()
                .ok_or("a lookup must have a checked key")?;
            let mut lookup = self.lookup(&tree.edges[i - 1], key, columns)?;
            lookup.fixed = fixed.remove(&i).unwrap_or_default();
            let flag = source(ScalarType::Boolean, false, &lookup.match_name());
            matched = Some(matched.map_or_else(
                || flag.clone(),
                |left| TypedExpr {
                    value_type: ScalarType::Boolean,
                    nullable: false,
                    node: ExprNode::Binary {
                        op: BinaryOperator::And,
                        left: Box::new(left),
                        right: Box::new(flag.clone()),
                    },
                },
            ));
            if let Some(prior) = root.lookups.iter_mut().find(|l| l.name == lookup.name) {
                if !prior.merge_columns(&lookup) {
                    return Err("a lookup has different keys in two worksheets".into());
                }
            } else {
                root.lookups.push(lookup.clone());
            }
            lookups.insert(i, lookup);
        }
        root.lookups.sort_by(|a, b| a.name.cmp(&b.name));
        let mut value = expr.clone();
        remap_sources(&mut value, &|column| {
            split_mark(column).and_then(|(i, own)| lookups.get(&i).map(|l| l.value_name(own)))
        });
        let Some(when) = matched else {
            return Err("a lookup calculation reads no related table".into());
        };
        if self.options.deviation == Some(Deviation::LookupOnUnmatched) {
            return Ok(value);
        }
        Ok(TypedExpr {
            value_type: value.value_type,
            nullable: true,
            node: ExprNode::If {
                branches: vec![Branch { when, then: value }],
                otherwise: None,
            },
        })
    }

    fn lower_lookup(
        &self,
        tree: &Tree,
        root: &mut Design,
        keys: &[Option<EdgeKeys>],
        expr: &TypedExpr,
        form: LookupForm,
    ) -> Result<TypedExpr, Refusal> {
        if matches!(form, LookupForm::Row) {
            return self.lookup_value(tree, root, keys, expr, BTreeMap::new());
        }
        let mut value = expr.clone();
        if let LookupForm::OneSideFixed(sides) = form {
            let lookups: BTreeMap<_, _> = sides
                .into_iter()
                .map(|i| {
                    let key = keys[i - 1]
                        .as_ref()
                        .ok_or("a lookup must have a checked key")?;
                    self.lookup(&tree.edges[i - 1], key, Vec::new())
                        .map(|l| (i, l))
                })
                .collect::<Result<_, _>>()?;
            let mut fixed: BTreeMap<usize, BTreeMap<String, TypedExpr>> = BTreeMap::new();
            visit_mut::<Refusal>(&mut value, &mut |e| {
                if let Some(i) = one_side_window(e) {
                    let mut definition = e.clone();
                    unmark(&mut definition);
                    let name = definition_digest(&definition)?;
                    e.node = ExprNode::Source {
                        column: lookups[&i].fixed_name(&name),
                    };
                    let prior = fixed.entry(i).or_default().insert(name, definition.clone());
                    if prior.is_some_and(|p| p != definition) {
                        return Err("a lookup has different keys in two worksheets".into());
                    }
                }
                Ok(())
            })?;
            return self.lookup_value(tree, root, keys, &value, fixed);
        }
        // Guard the row value, not the FIXED result that every row in the partition shares.
        visit_mut::<Refusal>(&mut value, &mut |e| {
            if let ExprNode::Window { arg, .. } = &mut e.node
                && lookup_shape(tree, arg, &table_marks(arg))
            {
                **arg = self.lookup_value(tree, root, keys, arg, BTreeMap::new())?;
            }
            Ok(())
        })?;
        Ok(value)
    }

    /// The worksheet planned with `tree.root` as the root, with the conditions on parameters
    /// its plan depends on.
    fn orient(&self, tree: &Tree) -> Result<Oriented, Refusal> {
        for edge in &tree.edges {
            self.check_settings(edge)?;
        }
        let legacy_keys = || {
            tree.edges
                .iter()
                .map(|edge| self.check_keys(edge, false).map(Some))
                .collect::<Result<Vec<_>, _>>()
        };
        let names = marked(self.names, self.datasource, self.binding, tree);
        let outcome = plan_sheet_with_defaults(
            self.model,
            &names,
            self.options,
            &Experiments {
                relationships: false,
                ..*self.experiments
            },
            self.ws,
            self.designs,
            true,
        );
        let (Some(mut query), [design]) = (outcome.plan.query, outcome.designs.as_slice()) else {
            let first = outcome.plan.blockers.first().map(|b| b.message.clone());
            legacy_keys()?;
            return Err(first
                .unwrap_or_else(|| "it does not plan".to_owned())
                .into());
        };
        let join = if query.measures.is_empty() {
            None
        } else {
            self.join_grain(tree, &design.columns)?
        };
        let native = if let Some(join) = &join {
            join.check_lod_dimensions(&query, &design.columns)?;
            let columns = join.values.keys().cloned().collect();
            let native = join_has_native_measure(self.model, design, &query, &columns)?;
            if native {
                self.check_native_join_view(design, &query, &columns)?;
            }
            native
        } else {
            false
        };
        let (lookup_edges, fixed_sides) = if query.measures.is_empty() {
            (BTreeSet::new(), BTreeSet::new())
        } else {
            self.lookup_edges(tree, &design.columns, join.as_ref())?
        };
        let keys = if lookup_edges.is_empty() && join.is_none() {
            legacy_keys()?
        } else {
            for (i, edge) in tree.edges.iter().enumerate() {
                if join.as_ref().is_some_and(|j| j.other_edge() == i) {
                    continue;
                }
                if let Err(uncounted) = self.counts(edge.many).and_then(|_| self.counts(edge.one)) {
                    let lookup = lookup_edges.contains(&i)
                        || join.as_ref().is_some_and(|j| j.bridge_edge() == i);
                    // Missing counts cannot establish that the text comparison agrees.
                    if let Err(refusal) = self.check_keys(edge, lookup)
                        && refusal.member == Some("keyCollation")
                    {
                        return Err(refusal);
                    }
                    return Err(uncounted);
                }
            }
            let mut keys = Vec::new();
            for (i, edge) in tree.edges.iter().enumerate() {
                if join.as_ref().is_some_and(|j| j.other_edge() == i) {
                    keys.push(None);
                    continue;
                }
                let lookup = lookup_edges.contains(&i)
                    || join.as_ref().is_some_and(|j| j.bridge_edge() == i);
                if lookup {
                    self.check_lookup_uniqueness(edge)?;
                }
                keys.push(Some(self.check_keys(edge, lookup)?));
            }
            keys
        };
        let mut root = design.clone();
        let mut related: Vec<Design> = Vec::new();
        for relation in &tree.tables {
            let existing = self
                .designs
                .get(&(self.datasource.to_owned(), (*relation).to_owned()))
                .cloned();
            let design = match existing {
                Some(d) => d,
                None => Design::new(
                    self.model,
                    self.datasource,
                    &restrict(self.names, self.datasource, self.binding, relation).sources
                        [self.datasource],
                )
                .ok_or_else(|| {
                    format!(
                        "the related table `{}` is not staged",
                        self.caption(relation)
                    )
                })?,
            };
            related.push(design);
        }
        if fixed_sides.iter().any(|&i| {
            let side = &related[i - 1];
            !side.row_filters.is_empty() || !side.semi_joins.is_empty()
        }) {
            return Err("a data source filter reads a related table".into());
        }
        if let Some(join) = &join {
            join.check_staged_rows(&related)?;
            join.register(&mut root)?;
        }

        // Move every column that reads only one related table to that table's design.
        let mut moved: BTreeMap<String, ColumnRef> = BTreeMap::new();
        let mut kept = Vec::new();
        let mut late = Vec::new();
        for column in std::mem::take(&mut root.columns) {
            if let Some(join) = &join
                && let Some(expr) = join.values.get(&column.name)
            {
                let name = root
                    .naming
                    .name(&column.definition)
                    .unwrap_or_else(|| column.name.clone());
                late.push((
                    column,
                    name,
                    join_grain::guarded(join.joined(), expr.clone()),
                ));
                continue;
            }
            let target = match &column.definition {
                ColumnDefinition::Copy { column: source } => split_mark(source).map(|(i, own)| {
                    (
                        i,
                        ColumnDefinition::Copy {
                            column: own.to_owned(),
                        },
                    )
                }),
                ColumnDefinition::Microseconds { column: source } => {
                    split_mark(source).map(|(i, own)| {
                        (
                            i,
                            ColumnDefinition::Microseconds {
                                column: own.to_owned(),
                            },
                        )
                    })
                }
                ColumnDefinition::Derived { expr } => {
                    let marks = table_marks(expr);
                    match marks.iter().copied().collect::<Vec<_>>().as_slice() {
                        [Some(i)] => {
                            if has_window(expr) && !fixed_sides.contains(i) {
                                return Err(format!(
                                    "the column `{}` aggregates the related table `{}`",
                                    column.name,
                                    related[i - 1].table
                                )
                                .into());
                            }
                            let mut expr = expr.clone();
                            unmark(&mut expr);
                            Some((*i, ColumnDefinition::Derived { expr }))
                        }
                        [] | [None] => None,
                        _ if !lookup_edges.is_empty() => {
                            let Some(form) =
                                self.checked_lookup_form(tree, expr, &marks, &column.name)?
                            else {
                                return Err(format!(
                                    "the column `{}` reads several tables",
                                    column.name
                                )
                                .into());
                            };
                            self.check_lookup_use(tree, design, &query, &column, expr, &marks)?;
                            let name = root
                                .naming
                                .name(&column.definition)
                                .unwrap_or_else(|| column.name.clone());
                            let expr = self.lower_lookup(tree, &mut root, &keys, expr, form)?;
                            late.push((column, name, expr));
                            continue;
                        }
                        _ => {
                            return Err(format!(
                                "the column `{}` reads several tables",
                                column.name
                            )
                            .into());
                        }
                    }
                }
                ColumnDefinition::Rank { column: source, .. } if split_mark(source).is_some() => {
                    // The rank is computed over the staged rows of the root, which do not hold
                    // the related table's column; ordering by it there is not established.
                    return Err(format!(
                        "the column `{}` ranks the text of a related table",
                        column.name
                    )
                    .into());
                }
                ColumnDefinition::Key { .. }
                | ColumnDefinition::ComputedKey { .. }
                | ColumnDefinition::Rank { .. }
                | ColumnDefinition::Geocode { .. } => None,
            };
            match target {
                Some((i, definition)) => {
                    let represents: Vec<&rfm_ir::NodeId> = column.represents.iter().collect();
                    let to = related[i - 1].adopt(
                        definition,
                        column.value_type,
                        &column.name,
                        &represents,
                    );
                    moved.insert(column.name.clone(), to);
                }
                None => kept.push(column),
            }
        }
        root.columns = kept;
        if root
            .row_filters
            .iter()
            .any(|f| moved.contains_key(&f.column))
        {
            return Err("a data source filter reads a related table".into());
        }
        if !root.semi_joins.is_empty()
            && self.options.deviation != Some(Deviation::RelationshipAsInnerJoin)
        {
            return Err("a semi join is planned on the root".into());
        }

        // A materialized lookup FIXED is read by its LOD name, not a direct column reference.
        let lookup_lods: BTreeSet<_> = query
            .lods
            .iter()
            .filter(|lod| {
                matches!(&lod.realization, LodRealization::Column { column }
                    if column.table == root.table
                        && late.iter().any(|(c, _, expr)| c.name == column.column && has_window(expr)))
            })
            .map(|lod| lod.name.as_str())
            .collect();
        // Every measure reads the root, and none reads a related table.
        let mut reads_root = join.is_some();
        for measure in &query.measures {
            let mut reads_related = false;
            crate::functions::visit(&measure.expr, &mut |e| {
                if let ExprNode::Column { column } = &e.node
                    && column.table == root.table
                {
                    if moved.contains_key(&column.column) {
                        reads_related = true;
                    } else {
                        reads_root = true;
                    }
                }
                if let ExprNode::Lod { name } = &e.node {
                    reads_root |= lookup_lods.contains(name.as_str());
                }
            });
            if reads_related {
                return Err(format!(
                    "the measure `{}` reads a table related to `{}`",
                    measure.name, root.table
                )
                .into());
            }
        }
        let dimensions_only = query.measures.is_empty()
            && query.grains.is_empty()
            && self.ws.grain.panes.len() < 2
            && matches!(tree.edges.as_slice(), [edge] if edge.many.single().is_some());
        if !reads_root && !dimensions_only {
            return Err(format!("no measure reads `{}`", root.table).into());
        }
        let reads_moved = |value: &serde_json::Value| {
            let mut found = false;
            visit_refs(value, &mut |c| {
                found |= c.table == root.table && moved.contains_key(&c.column);
            });
            found
        };
        if !reads_root {
            let refused = |why: &str| format!("no measure reads `{}`: {why}", root.table);
            let mut unfiltered = query.clone();
            unfiltered.filters.clear();
            unfiltered.computed_filters.clear();
            if reads_moved(&serde_json::to_value(&unfiltered).map_err(|e| e.to_string())?) {
                return Err(refused("a related table is read outside the filters").into());
            }
            self.root_is_many_side(&tree.edges[0]).map_err(refused)?;
        }
        for lod in &query.lods {
            if reads_moved(&serde_json::to_value(lod).map_err(|e| e.to_string())?) {
                return Err(format!(
                    "the level-of-detail value `{}` reads a related table",
                    lod.name
                )
                .into());
            }
        }
        for d in &query.computed_dimensions {
            if reads_moved(&serde_json::to_value(d).map_err(|e| e.to_string())?) {
                return Err(format!(
                    "the computed dimension `{}` reads a related table",
                    d.column.column
                )
                .into());
            }
        }
        if !late.is_empty() {
            for group in &query.group_by {
                if group.table != root.table {
                    continue;
                }
                let Some(to) = moved.get(&group.column) else {
                    continue;
                };
                let Some(index) = related.iter().position(|d| d.table == to.table) else {
                    continue;
                };
                for j in tree.path(index + 1) {
                    let one = tree.edges[j].one;
                    if let Some(counts) = self.counts(one)?
                        && counts.unmatched > 0
                    {
                        return Err(Refusal::member(
                            "unmatchedMembers",
                            format!(
                                "the worksheet groups by `{}` of `{}`, with {} unmatched \
                                 one-side rows",
                                to.column, to.table, counts.unmatched
                            ),
                        ));
                    }
                }
            }
        }

        // One relationship per edge, on integer keys numbered from the one side's values.
        let mut staged_only = BTreeSet::new();
        if let Some(join) = &join {
            staged_only.insert(join.other_edge());
            let i = join.bridge_edge();
            if !moved.values().any(|c| c.table == related[i].table)
                && !tree.edges.iter().enumerate().any(|(j, edge)| {
                    j != join.other_edge() && edge.many.relation == tree.edges[i].one.relation
                })
            {
                staged_only.insert(i);
            }
        }
        for ((i, edge), keys) in tree.edges.iter().enumerate().zip(keys) {
            let Some(keys) = keys.filter(|_| !staged_only.contains(&i)) else {
                continue;
            };
            let label = format!("{} Key", related[i].table);
            let (Some(many_index), single) = (tree.index(&edge.many.relation), edge.many.single())
            else {
                return Err("a relationship leaves the tree".into());
            };
            let (to, from) = match (keys, single, edge.one.single()) {
                (EdgeKeys::Single, Some((_, many_name)), Some((_, one_name))) => {
                    let to =
                        related[i].key_column(one_name, &edge.one.delta_table, one_name, &label);
                    // Breadth-first order puts a parent before its children, so its index is
                    // known.
                    let many = if many_index == 0 {
                        &mut root
                    } else {
                        &mut related[many_index - 1]
                    };
                    let from = many.key_column(many_name, &edge.one.delta_table, one_name, &label);
                    (to, from)
                }
                (EdgeKeys::Computed { many, one, keys }, ..) => {
                    let to = related[i].computed_key_column(
                        one,
                        &edge.one.delta_table,
                        keys.clone(),
                        &label,
                    );
                    let design = if many_index == 0 {
                        &mut root
                    } else {
                        &mut related[many_index - 1]
                    };
                    let from =
                        design.computed_key_column(many, &edge.one.delta_table, keys, &label);
                    (to, from)
                }
                (EdgeKeys::Single, ..) => {
                    return Err("a relationship's key is not one field".into());
                }
            };
            let many = if many_index == 0 {
                &mut root
            } else {
                &mut related[many_index - 1]
            };
            many.relationships.push(Relationship { from, to });
            many.relationships.sort();
            many.relationships.dedup();
            if self.options.deviation == Some(Deviation::RelationshipAsInnerJoin)
                && let (Some((_, many_name)), Some((_, one_name))) = (single, edge.one.single())
            {
                // What an inner join does to the many side: its rows with no match go.
                let join = SemiJoin {
                    column: many_name.to_owned(),
                    table: edge.one.delta_table.clone(),
                    key: one_name.to_owned(),
                };
                if !many.semi_joins.contains(&join) {
                    many.semi_joins.push(join);
                    many.semi_joins.sort();
                }
            }
        }

        for (mut column, name, expr) in late {
            column.definition = ColumnDefinition::Derived { expr };
            let from = column.name.clone();
            let to = root.adopt_lookup(column, &name);
            for filter in &mut root.row_filters {
                if filter.column == from {
                    filter.column.clone_from(&to.column);
                }
            }
            moved.insert(from, to);
        }
        query = retarget(&query, &root.table, &moved)?;
        if let Some(join) = &join {
            self.lower_join_query(&mut root, &mut query, join, &moved, native)?;
        }
        lower_measure_defaults(&mut query);
        let blockers = lookup_fixed_nesting_blockers(&root);
        let mut designs = vec![root];
        designs.extend(
            related
                .into_iter()
                .enumerate()
                .filter_map(|(i, design)| (!staged_only.contains(&i)).then_some(design)),
        );
        if blockers.is_empty() {
            crate::dax::query(&query).map_err(|e| e.to_string())?;
            for d in &designs {
                crate::sql::derive_sql_with(&d.clone().finish(), self.options.deviation)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(Oriented {
            query,
            designs,
            folds: outcome.folds,
            parameters: outcome.plan.parameters,
            warnings: outcome.plan.warnings,
            blockers,
        })
    }
}

fn definition_digest(value: &impl serde::Serialize) -> Result<String, Refusal> {
    let data = serde_json::to_vec(value).map_err(|why| why.to_string())?;
    let mut name = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        let _ = write!(name, "{byte:02x}");
    }
    Ok(name)
}

/// A worksheet planned across a relationship tree.
struct Oriented {
    query: QueryPlan,
    /// The root's design first, then each related table's.
    designs: Vec<Design>,
    folds: Vec<Fold>,
    parameters: Vec<ParameterEffect>,
    /// What the plan answers over budget (`groupingMembers`), bounded while the worksheet is
    /// planned against the root, where every table's columns hold their staged counts.
    warnings: Vec<PlanWarning>,
    /// Refusals only visible in the lowered columns of an otherwise valid orientation.
    blockers: Vec<Blocker>,
}

/// The name map with `datasource` bound to the root's staged table, holding its own fields and
/// those of the tree's other tables under marked staged names.
fn marked(names: &NameMap, datasource: &str, binding: &SourceBinding, tree: &Tree) -> NameMap {
    let mut binding = binding.clone();
    binding.tables.retain(|t| t.relation == tree.root);
    binding
        .fields
        .retain(|_, c| tree.index(&c.relation).is_some());
    for column in binding.fields.values_mut() {
        if let Some(i) = tree.index(&column.relation).filter(|i| *i > 0) {
            column.relation = tree.root.to_owned();
            column.delta_name = format!("{}{}", mark(i), column.delta_name);
        }
    }
    binding.relationships.clear();
    let mut names = names.clone();
    names.sources.insert(datasource.to_owned(), binding);
    names
}

/// Every column reference in a serialised plan part: an object of exactly the two fields of a
/// [`ColumnRef`].
pub(super) fn visit_refs(value: &serde_json::Value, f: &mut impl FnMut(&ColumnRef)) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(c) = as_ref(map) {
                f(&c);
                return;
            }
            map.values().for_each(|v| visit_refs(v, f));
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| visit_refs(v, f)),
        _ => {}
    }
}

fn as_ref(map: &serde_json::Map<String, serde_json::Value>) -> Option<ColumnRef> {
    if map.len() != 2 {
        return None;
    }
    Some(ColumnRef {
        table: map.get("table")?.as_str()?.to_owned(),
        column: map.get("column")?.as_str()?.to_owned(),
    })
}

/// The query with every reference to a moved column of `table` replaced by the column it moved
/// to. The rewrite goes through the plan's serialised form so that it reaches every
/// [`ColumnRef`] the query holds, in whatever part of the plan another rule adds one.
fn retarget(
    query: &QueryPlan,
    table: &str,
    moved: &BTreeMap<String, ColumnRef>,
) -> Result<QueryPlan, String> {
    fn walk(value: &mut serde_json::Value, table: &str, moved: &BTreeMap<String, ColumnRef>) {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(c) = as_ref(map) {
                    if c.table == table
                        && let Some(to) = moved.get(&c.column)
                    {
                        map.insert("table".to_owned(), to.table.clone().into());
                        map.insert("column".to_owned(), to.column.clone().into());
                    }
                    return;
                }
                map.values_mut().for_each(|v| walk(v, table, moved));
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(|v| walk(v, table, moved)),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(query).map_err(|e| e.to_string())?;
    walk(&mut value, table, moved);
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// The staged columns a row-level expression reads.
fn sources(expr: &TypedExpr) -> Vec<String> {
    let mut out = Vec::new();
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Source { column } = &e.node {
            out.push(column.clone());
        }
    });
    out
}

fn table_marks(expr: &TypedExpr) -> BTreeSet<Option<usize>> {
    sources(expr)
        .iter()
        .map(|s| split_mark(s).map(|(i, _)| i))
        .collect()
}

fn lookup_neighbours(tree: &Tree, marks: &BTreeSet<Option<usize>>) -> bool {
    marks.len() > 1
        && marks.contains(&None)
        && marks
            .iter()
            .flatten()
            .all(|i| tree.edges[*i - 1].many.relation == tree.root)
}

fn lookup_shape(tree: &Tree, expr: &TypedExpr, marks: &BTreeSet<Option<usize>>) -> bool {
    lookup_neighbours(tree, marks) && !has_window(expr)
}

enum LookupForm {
    Row,
    Fixed,
    OneSideFixed(BTreeSet<usize>),
}

fn lookup_aggregate(function: AggregateFunction) -> bool {
    matches!(
        function,
        AggregateFunction::Sum
            | AggregateFunction::Avg
            | AggregateFunction::Min
            | AggregateFunction::Max
            | AggregateFunction::Count
            | AggregateFunction::CountD
    )
}

fn lookup_form(
    tree: &Tree,
    expr: &TypedExpr,
    marks: &BTreeSet<Option<usize>>,
    column: &str,
) -> Result<Option<LookupForm>, Refusal> {
    if lookup_shape(tree, expr, marks) {
        return Ok(Some(LookupForm::Row));
    }
    if !has_window(expr) {
        return Ok(None);
    }
    let related_reads = |e: &TypedExpr| {
        sources(e)
            .iter()
            .filter(|s| split_mark(s).is_some())
            .count()
    };
    let reads = related_reads(expr);
    let mut body_reads = 0;
    let mut partition_reads = 0;
    let mut bad_aggregate = None;
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Window {
            function,
            arg,
            partition_by,
            ..
        } = &e.node
            && lookup_shape(tree, arg, &table_marks(arg))
        {
            body_reads += related_reads(arg);
            partition_reads += partition_by.iter().map(related_reads).sum::<usize>();
            if !lookup_aggregate(*function) {
                bad_aggregate = Some(*function);
            }
        }
    });
    // The row arguments are disjoint (none holds a window); do not broaden a lookup
    // to other related row values elsewhere in the calculation.
    if body_reads == 0 || body_reads + partition_reads != reads {
        return lookup_of_fixed(tree, expr, marks, column);
    }
    if partition_reads > 0 {
        return Err(Refusal::member(
            "unmatchedDimension",
            format!("the FIXED value `{column}` uses a dimension of a related table"),
        ));
    }
    if let Some(function) = bad_aggregate {
        return Err(Refusal::member(
            "lookupAggregate",
            format!(
                "{} of the lookup in `{column}` is not planned",
                super::measures::aggregate_name(function)
            ),
        ));
    }
    Ok(Some(LookupForm::Fixed))
}

fn one_side_window(expr: &TypedExpr) -> Option<usize> {
    if matches!(expr.node, ExprNode::Window { .. }) {
        let marks = table_marks(expr);
        if marks.len() == 1 {
            return marks.first().copied().flatten();
        }
    }
    None
}

fn lookup_of_fixed(
    tree: &Tree,
    expr: &TypedExpr,
    marks: &BTreeSet<Option<usize>>,
    column: &str,
) -> Result<Option<LookupForm>, Refusal> {
    if !lookup_neighbours(tree, marks) {
        return Ok(None);
    }
    let mut sides = BTreeSet::new();
    let mut mixed = false;
    let mut other = false;
    crate::functions::visit(expr, &mut |e| {
        if matches!(e.node, ExprNode::Window { .. }) {
            if let Some(i) = one_side_window(e) {
                sides.insert(i);
            } else {
                let marks = table_marks(e);
                mixed |= marks.len() > 1 && marks.contains(&None);
                other = true;
            }
        }
    });
    if mixed {
        return Err(Refusal::member(
            "lookupOfMixedLod",
            format!("a FIXED input of the lookup column `{column}` reads the many side"),
        ));
    }
    Ok((!sides.is_empty() && !other).then_some(LookupForm::OneSideFixed(sides)))
}

fn has_window(expr: &TypedExpr) -> bool {
    let mut found = false;
    crate::functions::visit(expr, &mut |e| {
        found |= matches!(e.node, ExprNode::Window { .. });
    });
    found
}

/// Removes the marks from the staged columns an expression reads.
fn unmark(expr: &mut TypedExpr) {
    remap_sources(expr, &|column| {
        split_mark(column).map(|(_, own)| own.to_owned())
    });
}

fn remap_sources(expr: &mut TypedExpr, map: &impl Fn(&str) -> Option<String>) {
    let Ok(()) = visit_mut::<std::convert::Infallible>(expr, &mut |e| {
        if let ExprNode::Source { column } = &mut e.node
            && let Some(new) = map(column)
        {
            *column = new;
        }
        Ok(())
    });
}

pub(super) fn visit_mut<E>(
    expr: &mut TypedExpr,
    visit: &mut impl FnMut(&mut TypedExpr) -> Result<(), E>,
) -> Result<(), E> {
    visit(expr)?;
    match &mut expr.node {
        ExprNode::Source { .. }
        | ExprNode::Column { .. }
        | ExprNode::Literal { .. }
        | ExprNode::Lod { .. }
        | ExprNode::Parameter { .. }
        | ExprNode::Cell { .. } => {}
        ExprNode::Unary { operand, .. } => visit_mut(operand, visit)?,
        ExprNode::Binary { left, right, .. } => {
            visit_mut(left, visit)?;
            visit_mut(right, visit)?;
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                visit_mut(&mut branch.when, visit)?;
                visit_mut(&mut branch.then, visit)?;
            }
            if let Some(otherwise) = otherwise {
                visit_mut(otherwise, visit)?;
            }
        }
        ExprNode::Call { args, .. } => {
            for arg in args {
                visit_mut(arg, visit)?;
            }
        }
        ExprNode::Aggregate { arg, .. } => visit_mut(arg, visit)?,
        ExprNode::Window {
            arg, partition_by, ..
        } => {
            visit_mut(arg, visit)?;
            for part in partition_by {
                visit_mut(part, visit)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_round_trip() {
        assert_eq!(
            split_mark(&format!("{}amount", mark(12))),
            Some((12, "amount"))
        );
        assert_eq!(split_mark("amount"), None);
        assert_eq!(split_mark("__rfm_tx__amount"), None);
    }
}
