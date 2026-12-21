//! The names of derived columns, decided from the model rather than from the worksheet that
//! asks first (`docs/spikes/data-model.md`, "Names of shared derived columns").
//!
//! A derived column is shared by every worksheet whose plan computes the same definition, and
//! is named once. Named after its first asker, its name would change whenever a worksheet
//! before it starts or stops planning, and with it the text of every query reading it. So a
//! definition that some field of the data source gives by itself is named after the first
//! such field in one order over the fields, whatever the worksheets planned:
//!
//! 1. a field's row-level value: the field's name (`Profit Ratio`);
//! 2. a date part or truncation of a date field: as a shelf names it
//!    (`Order Date (Start of Month)`);
//! 3. the argument of an aggregate in a field's aggregate value, or in the body of a
//!    level-of-detail expression the field holds: `<field> (value)`, `<field> (value 2)`, ...
//!    numbered as the planner numbers them (`lod.rs`, `columnize`).
//!
//! Each is lowered as the worksheet lowers (its date settings, the state of its parameters and
//! the clock, any deliberate violation), so a definition asked in a state is named from the
//! fields lowered in that state, with the state in the name as the planner writes it. A field
//! that reads no parameter wins over one that does (its name is the same in every state); then
//! a kind wins over the kinds after it; within a kind, a field with a caption first, then by name
//! case-insensitively, then by name, then by id. Two definitions given the same name are told
//! apart in the order of their definitions' canonical text. A definition no field gives by
//! itself (a condition, an operand) keeps the name its asker offers; a constant is named by
//! its value (`True (constant)`, `Empty text (constant)`).
//!
//! A name is decided when a worksheet first adds a column with that definition, and only from
//! the fields that could change it: those reading every staged column the definition reads
//! (the others cannot give it), and those whose label, or the label of a field they depend
//! on, starts the name (the others cannot offer a name it is numbered against). Each field is
//! lowered once per settings in a planning pass, or once per values of the parameters it
//! is built from (or reads, when it may read any); debug builds check every decision against all the fields.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnDefinition, ExprNode, Literal, LodRealization, QueryPlan, ScalarType, TypedExpr,
};
use rfm_ir::semantic::{DatePart, Field, FieldKind, Grouping, SemanticModel};

use super::design::Design;
use super::grain::part_name;
use super::lod::holds_lod;
use super::measures::constant_aggregate;
use crate::expr::{Lowering, date_node, field_label};

/// Names defined by the planned queries sharing a design, reserved before late derived
/// columns take a name.
#[derive(Debug, Clone, Default)]
pub(super) struct ReservedNames(BTreeSet<String>);

impl<'a> FromIterator<&'a QueryPlan> for ReservedNames {
    fn from_iter<T: IntoIterator<Item = &'a QueryPlan>>(queries: T) -> Self {
        Self(
            queries
                .into_iter()
                .flat_map(|query| {
                    query.measures.iter().map(|m| m.name.as_str()).chain(
                        query
                            .lods
                            .iter()
                            .filter(|lod| matches!(lod.realization, LodRealization::Query { .. }))
                            .map(|lod| lod.name.as_str()),
                    )
                })
                .map(str::to_ascii_lowercase)
                .collect(),
        )
    }
}

impl ReservedNames {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.0.contains(&name.to_ascii_lowercase())
    }

    pub(super) fn include_columns(&mut self, design: &Design) {
        self.0
            .extend(design.columns.iter().map(|c| c.name.to_ascii_lowercase()));
    }
}

/// A workbook's preliminary pass gives its lookups throwaway names. In the real pass they
/// take names only after every worksheet's measures, query LODs and ordinary columns are known.
#[derive(Clone, Default)]
pub(super) enum LookupNames {
    #[default]
    None,
    Collect,
    Reserved(Rc<BTreeMap<(String, String), ReservedNames>>),
}

thread_local! {
    static LOOKUP_NAMES: RefCell<LookupNames> = const { RefCell::new(LookupNames::None) };
}

impl LookupNames {
    pub(super) fn reserved(names: BTreeMap<(String, String), ReservedNames>) -> Self {
        Self::Reserved(Rc::new(names))
    }

    pub(super) fn current() -> Self {
        LOOKUP_NAMES.with(|n| n.borrow().clone())
    }

    pub(super) fn for_design(&self, design: &Design) -> ReservedNames {
        match self {
            Self::Reserved(names) => names.get(&design.key()).cloned().unwrap_or_default(),
            Self::Collect | Self::None => ReservedNames::default(),
        }
    }

    pub(super) fn enter<R>(self, f: impl FnOnce() -> R) -> R {
        struct Restore(LookupNames);
        impl Drop for Restore {
            fn drop(&mut self) {
                LOOKUP_NAMES.with(|n| n.replace(std::mem::take(&mut self.0)));
            }
        }
        let _restore = Restore(LOOKUP_NAMES.with(|n| n.replace(self)));
        f()
    }
}

/// The names decided for one data source, in the lowering settings and parameters' state last
/// primed, sharing what is decided with every design cloned from this one and every design
/// made while the same [`Scope`] is entered.
#[derive(Clone)]
pub(super) struct Naming {
    cache: Rc<RefCell<Cache>>,
    /// The data source, settings and state primed, if any: a design never primed (a related
    /// table's) keeps the names its askers offer.
    primed: Option<Rc<Primed>>,
}

struct Primed {
    datasource: String,
    binding: usize,
    /// The data source, the binding's number and [`Lowering::settings_key`].
    settings: String,
    /// The settings and [`Lowering::state_key`].
    state: String,
}

impl Default for Naming {
    /// No names yet, sharing what is decided with the [`Scope`] entered, if any.
    fn default() -> Self {
        Self {
            cache: CURRENT.with(|c| c.borrow().clone()).unwrap_or_default(),
            primed: None,
        }
    }
}

/// What one planning pass over a workbook decides, shared by every design it makes. Deciding
/// a name lowers fields of a data source, so a design made afresh (for a worksheet whose data
/// source no earlier worksheet planned, or restored to replan one) must not lower them again.
#[derive(Clone, Default)]
pub(super) struct Scope(Rc<RefCell<Cache>>);

thread_local! {
    static CURRENT: RefCell<Option<Rc<RefCell<Cache>>>> = const { RefCell::new(None) };
}

impl Scope {
    /// The scope entered, if any (a replan in another state of the workbook being planned
    /// shares its decisions), else a new one.
    pub(super) fn current_or_new() -> Self {
        CURRENT
            .with(|c| c.borrow().clone())
            .map_or_else(Self::default, Self)
    }

    /// Runs `f` with `self` entered: every [`Naming`] made in it shares this scope's decisions.
    pub(super) fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<Rc<RefCell<Cache>>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let outer = self.0.take();
                CURRENT.with(|c| *c.borrow_mut() = outer);
            }
        }
        let outer = CURRENT.with(|c| c.borrow_mut().replace(Rc::clone(&self.0)));
        let _restore = Restore(outer);
        f()
    }
}

#[derive(Default)]
struct Cache {
    /// Each binding met, by its text, numbered in the order met: the binding's part of a key.
    bindings: BTreeMap<String, usize>,
    /// By data source and binding: what the fields of the data source read.
    graphs: BTreeMap<(String, usize), Rc<Graph>>,
    /// By settings and field: what the field offers from its parts that read no parameter (the
    /// same in every state), and whether a part read one.
    fields: BTreeMap<(String, usize), Rc<Parts>>,
    /// By settings and field: what the parts of a field that read parameters offered in the
    /// states met, each with the values of the parameters its lowering read. A lowering that
    /// does not block reads every parameter on the path it takes, so another state that agrees
    /// on those values lowers the field the same way and is not lowered again.
    offers: BTreeMap<(String, usize), Vec<InState>>,
    /// By settings, field and the values of the parameters the field is built from
    /// ([`Graph::parameters`]): what the parts of the field that read parameters offer, in
    /// every state agreeing on those values, whether or not the field blocks.
    by_values: BTreeMap<(String, usize, Vec<ParameterValue>), Rc<Vec<Offer>>>,
    /// By state and field: what the parts of a field that read parameters offer in the state.
    in_state: BTreeMap<(String, usize), Rc<Vec<Offer>>>,
    /// By state, whether the offer is of a part that reads parameters, and definition: the
    /// definition's best offer (its rank and the name offered).
    best: BTreeMap<(String, bool, String), Option<(Rank, String)>>,
    /// By state and definition: the name decided, if any field gives the definition.
    names: BTreeMap<(String, String), Option<String>>,
}

/// What the fields of a data source read, through every field they depend on.
struct Graph {
    /// The fields of the data source (indices into the model's fields), in the model's order.
    fields: Vec<usize>,
    /// By field: the staged columns read; none when it may read any.
    columns: BTreeMap<usize, Option<BTreeSet<String>>>,
    /// By field: the labels, folded ([`fold`]), of the field and every field it depends on. A
    /// name a field offers starts with one of them; none when it may read any field.
    labels: BTreeMap<usize, Option<Vec<String>>>,
    /// By field: the parameters the field and every field it depends on are built from, the
    /// only parts of a state its lowering can read; none when it may read any.
    parameters: BTreeMap<usize, Option<BTreeSet<NodeId>>>,
}

/// A parameter read, with its value in the model's state (none for the clock, which is in the
/// settings).
type ParameterValue = (NodeId, Option<Option<String>>);

/// A definition's key, its rank, its name as a field offered it, and the staged columns it
/// reads.
type Offer = (String, Rank, String, Vec<String>);

/// What a field offers from its parts that read no parameter, and whether a part read one.
type Parts = (Vec<Offer>, bool);

/// What the parts of a field that read parameters offered, with the values of the parameters
/// its lowering read.
type InState = (Vec<ParameterValue>, Rc<Vec<Offer>>);

fn parameter_value(model: &SemanticModel, parameter: &NodeId) -> Option<Option<String>> {
    model
        .parameters
        .iter()
        .find(|p| &p.field == parameter)
        .map(|p| p.value.clone())
}

impl std::fmt::Debug for Naming {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.primed {
            Some(p) => write!(f, "Naming({})", p.state),
            None => write!(f, "Naming(unprimed)"),
        }
    }
}

impl Naming {
    /// Names definitions lowered like `lowering` from now on.
    pub(super) fn prime(&mut self, lowering: &Lowering, datasource: &str) {
        // A data source of several tables is planned through a binding per table and per
        // relationship tree, and a field lowers differently under each.
        let binding = format!("{:?}", lowering.binding());
        let binding = {
            let mut cache = self.cache.borrow_mut();
            let next = cache.bindings.len();
            *cache.bindings.entry(binding).or_insert(next)
        };
        let settings = format!("{datasource}|{binding}|{}", lowering.settings_key());
        let state = format!("{settings}|{}", lowering.state_key());
        self.primed = Some(Rc::new(Primed {
            datasource: datasource.to_owned(),
            binding,
            settings,
            state,
        }));
    }

    /// Whether a derived column computing `expr` is named from the model, so that its name
    /// must be decided ([`Naming::decide`]) before the column is added.
    pub(super) fn names(&self, expr: &TypedExpr) -> bool {
        self.primed.is_some()
            && !matches!(
                expr.node,
                ExprNode::Source { .. } | ExprNode::Literal { .. }
            )
    }

    /// Decides the name of a derived column computing `expr`, `lowering` being the lowering
    /// primed: only the fields that could give the definition, or a definition the same name
    /// would number before it, are lowered, each once per settings (its parts that read no
    /// parameter) or per values of the parameters it reads.
    pub(super) fn decide(&self, expr: &TypedExpr, lowering: &Lowering, model: &SemanticModel) {
        let Some(primed) = &self.primed else {
            return;
        };
        let Some(key) = key(expr) else {
            return;
        };
        let at = (primed.state.clone(), key);
        if self.cache.borrow().names.contains_key(&at) {
            return;
        }
        let decider = Decider {
            cache: &self.cache,
            primed,
            lowering,
            model,
            context: lowering
                .context_rows
                .as_ref()
                .map(sources)
                .unwrap_or_default()
                .into_iter()
                .collect(),
        };
        let name = decider.name(&at.1, &sources(expr), false);
        // Every field lowered gives the same name as the fields that could give it.
        #[cfg(debug_assertions)]
        assert_eq!(
            name,
            decider.name(&at.1, &sources(expr), true),
            "a derived column's name decided from too few fields"
        );
        self.cache.borrow_mut().names.insert(at, name);
    }

    /// The decided name of a derived column's definition: a constant's value, or the name of
    /// the first field that gives it.
    pub(super) fn name(&self, definition: &ColumnDefinition) -> Option<String> {
        let ColumnDefinition::Derived { expr } = definition else {
            return None;
        };
        if let ExprNode::Literal { value } = &expr.node {
            return Some(format!("{} (constant)", constant_text(value)));
        }
        let primed = self.primed.as_ref()?;
        let key = key(expr)?;
        let decided = self
            .cache
            .borrow()
            .names
            .get(&(primed.state.clone(), key))
            .cloned();
        debug_assert!(
            decided.is_some(),
            "a derived column named before its name was decided"
        );
        decided.flatten()
    }
}

/// A definition's canonical text.
fn key(expr: &TypedExpr) -> Option<String> {
    serde_json::to_string(&ColumnDefinition::Derived { expr: expr.clone() }).ok()
}

/// The staged columns an expression reads.
fn sources(expr: &TypedExpr) -> Vec<String> {
    let mut out = BTreeSet::new();
    crate::functions::visit(expr, &mut |e| {
        if let ExprNode::Source { column } = &e.node {
            out.insert(column.clone());
        }
    });
    out.into_iter().collect()
}

/// A label case-folded character by character, final sigma as sigma: when a name's lowercase
/// equals another's, so does its folding, and a label that starts a name folds to a prefix of
/// the name's folding.
fn fold(label: &str) -> String {
    label
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .collect()
}

/// One decision, in the settings and state primed.
struct Decider<'c, 'l, 'a> {
    cache: &'c RefCell<Cache>,
    primed: &'c Primed,
    lowering: &'l Lowering<'a>,
    model: &'a SemanticModel,
    /// The staged columns of the rows the context filters keep, which the lowering adds to
    /// what a field reads.
    context: BTreeSet<String>,
}

impl Decider<'_, '_, '_> {
    /// The name of the definition `key` reading `columns`: of its best offer among the offers
    /// of parts that read no parameter, else of parts that do, numbered after the definitions
    /// given the same name whose canonical text comes first. With `every`, lowering every field
    /// rather than only those that could give the definition.
    fn name(&self, key: &str, columns: &[String], every: bool) -> Option<String> {
        for stateful in [false, true] {
            let Some((_, name)) = self.best(key, columns, stateful, every) else {
                continue;
            };
            let lower = name.to_lowercase();
            let folded = fold(&name);
            let graph = self.graph();
            let mut before: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for &field in &graph.fields {
                if !every
                    && graph.labels[&field]
                        .as_ref()
                        .is_some_and(|ls| !ls.iter().any(|l| folded.starts_with(l)))
                {
                    continue;
                }
                for (other, _, offered, read) in self.offers(field, stateful).iter() {
                    if other.as_str() < key && offered.to_lowercase() == lower {
                        before.entry(other.clone()).or_insert_with(|| read.clone());
                    }
                }
            }
            let earlier = before
                .iter()
                .filter(|(other, read)| {
                    self.best(other, read, stateful, every)
                        .is_some_and(|(_, n)| n.to_lowercase() == lower)
                })
                .count();
            return Some(if earlier == 0 {
                name
            } else {
                format!("{name} ({})", earlier + 1)
            });
        }
        None
    }

    /// The best offer of the definition `key` reading `columns` among the offers of parts that
    /// read parameters (`stateful`) or of parts that read none.
    fn best(
        &self,
        key: &str,
        columns: &[String],
        stateful: bool,
        every: bool,
    ) -> Option<(Rank, String)> {
        let at = (self.primed.state.clone(), stateful, key.to_owned());
        if !every && let Some(known) = self.cache.borrow().best.get(&at) {
            return known.clone();
        }
        let graph = self.graph();
        // A field gives a definition only by lowering what it reads (and the context rows).
        let needed: Vec<&String> = columns
            .iter()
            .filter(|c| !self.context.contains(*c))
            .collect();
        let mut best: Option<(Rank, String)> = None;
        for &field in &graph.fields {
            if !every
                && !needed.is_empty()
                && graph.columns[&field]
                    .as_ref()
                    .is_some_and(|read| !needed.iter().all(|c| read.contains(*c)))
            {
                continue;
            }
            for (other, rank, name, _) in self.offers(field, stateful).iter() {
                if other == key && best.as_ref().is_none_or(|(r, _)| rank < r) {
                    best = Some((rank.clone(), name.clone()));
                }
            }
        }
        if !every {
            self.cache.borrow_mut().best.insert(at, best.clone());
        }
        best
    }

    fn graph(&self) -> Rc<Graph> {
        let at = (self.primed.datasource.clone(), self.primed.binding);
        if let Some(known) = self.cache.borrow().graphs.get(&at) {
            return Rc::clone(known);
        }
        let graph = Rc::new(graph(self.model, self.lowering, &self.primed.datasource));
        self.cache.borrow_mut().graphs.insert(at, Rc::clone(&graph));
        graph
    }

    /// What `field` offers from its parts that read parameters (`stateful`) or from those that
    /// read none.
    fn offers(&self, field: usize, stateful: bool) -> Rc<Vec<Offer>> {
        let settings = &self.primed.settings;
        let at = (settings.clone(), field);
        let known = self.cache.borrow().fields.get(&at).cloned();
        let parts = match known {
            Some(parts) => parts,
            None => {
                let (offers, read, lowered) = lower_field(self.lowering, self.model, field);
                let (with, without): (Vec<Offer>, Vec<Offer>) =
                    offers.into_iter().partition(|o| o.1.0);
                let parts = Rc::new((without, !read.is_empty()));
                let mut cache = self.cache.borrow_mut();
                cache.fields.insert(at.clone(), Rc::clone(&parts));
                self.keep(&mut cache, field, &read, lowered, with);
                parts
            }
        };
        if !stateful {
            return Rc::new(parts.0.clone());
        }
        if !parts.1 {
            return Rc::new(Vec::new());
        }
        let in_state = (self.primed.state.clone(), field);
        if let Some(known) = self.cache.borrow().in_state.get(&in_state) {
            return Rc::clone(known);
        }
        let values: Option<Vec<ParameterValue>> =
            self.graph().parameters[&field].as_ref().map(|ps| {
                ps.iter()
                    .map(|p| (p.clone(), parameter_value(self.model, p)))
                    .collect()
            });
        let by_values = values.map(|v| (settings.clone(), field, v));
        let known = by_values
            .as_ref()
            .and_then(|k| self.cache.borrow().by_values.get(k).cloned());
        let known = known.or_else(|| {
            self.cache.borrow().offers.get(&at).and_then(|states| {
                states
                    .iter()
                    .find(|(values, _)| {
                        values
                            .iter()
                            .all(|(p, v)| parameter_value(self.model, p) == *v)
                    })
                    .map(|(_, o)| Rc::clone(o))
            })
        });
        let offers = known.unwrap_or_else(|| {
            let (offers, read, lowered) = lower_field(self.lowering, self.model, field);
            let with: Vec<Offer> = offers.into_iter().filter(|o| o.1.0).collect();
            let mut cache = self.cache.borrow_mut();
            self.keep(&mut cache, field, &read, lowered, with)
        });
        // A field lowers the same in every state agreeing on the parameters it is built from.
        #[cfg(debug_assertions)]
        {
            let (fresh, _, _) = lower_field(self.lowering, self.model, field);
            crate::work::count(|w| w.namings -= 1);
            let fresh: Vec<Offer> = fresh.into_iter().filter(|o| o.1.0).collect();
            assert_eq!(
                *offers, fresh,
                "a field's offers reused in a state that lowers it otherwise"
            );
        }
        let mut cache = self.cache.borrow_mut();
        cache.in_state.insert(in_state, Rc::clone(&offers));
        if let Some(k) = by_values {
            cache
                .by_values
                .entry(k)
                .or_insert_with(|| Rc::clone(&offers));
        }
        offers
    }

    /// Keeps what the parts of `field` that read parameters offer in this state, for this
    /// state and, when the field did not block, for every state agreeing on what it read.
    fn keep(
        &self,
        cache: &mut Cache,
        field: usize,
        read: &BTreeSet<NodeId>,
        lowered: bool,
        offers: Vec<Offer>,
    ) -> Rc<Vec<Offer>> {
        let offers = Rc::new(offers);
        cache
            .in_state
            .insert((self.primed.state.clone(), field), Rc::clone(&offers));
        if lowered && !read.is_empty() {
            let values = read
                .iter()
                .map(|p| (p.clone(), parameter_value(self.model, p)))
                .collect();
            cache
                .offers
                .entry((self.primed.settings.clone(), field))
                .or_default()
                .push((values, Rc::clone(&offers)));
        }
        offers
    }
}

/// What the fields of `datasource` read under `lowering`'s binding.
fn graph(model: &SemanticModel, lowering: &Lowering, datasource: &str) -> Graph {
    let index: BTreeMap<&NodeId, usize> = model
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| (&f.id, i))
        .collect();
    let binding = lowering.binding();
    let fields: Vec<usize> = (0..model.fields.len())
        .filter(|i| model.fields[*i].datasource == datasource)
        .collect();
    let mut columns = BTreeMap::new();
    let mut labels = BTreeMap::new();
    let mut parameters = BTreeMap::new();
    for &field in &fields {
        let mut seen = BTreeSet::from([field]);
        let mut stack = vec![field];
        let mut read = Some(BTreeSet::new());
        let mut params = Some(BTreeSet::new());
        let mut folded = Vec::new();
        while let Some(i) = stack.pop() {
            let f = &model.fields[i];
            folded.push(fold(&field_label(f)));
            let Some(built) = built_from(f) else {
                read = None;
                params = None;
                continue;
            };
            if let (Some(read), Some(bound)) = (read.as_mut(), binding.fields.get(&f.name)) {
                read.insert(bound.delta_name.clone());
            }
            if let Some(params) = params.as_mut()
                && f.kind == FieldKind::Parameter
            {
                params.insert(f.id.clone());
            }
            for dep in built {
                match index.get(dep) {
                    Some(&d) => {
                        if seen.insert(d) {
                            stack.push(d);
                        }
                    }
                    // A field not in the model may stand for a parameter.
                    None => params = None,
                }
            }
        }
        parameters.insert(field, params);
        folded.sort();
        folded.dedup();
        labels.insert(field, read.is_some().then_some(folded));
        columns.insert(field, read);
    }
    Graph {
        fields,
        columns,
        labels,
        parameters,
    }
}

/// The fields `field` is built from, as its lowering reads them; none when its kind is read
/// otherwise (it may read any column).
fn built_from(field: &Field) -> Option<Vec<&NodeId>> {
    let mut out: Vec<&NodeId> = field.depends_on.iter().collect();
    match field.kind {
        FieldKind::Physical | FieldKind::Parameter => {}
        FieldKind::Calculated => {
            let calc = field.calc.as_ref()?;
            out.extend(calc.references.iter().filter_map(|r| r.target.as_ref()));
        }
        FieldKind::Bin | FieldKind::Group => match field.grouping.as_ref()? {
            Grouping::Group(group) => out.push(&group.level),
            Grouping::Bin(bin) => {
                out.push(&bin.level);
                out.extend(bin.size_parameter.as_ref());
            }
        },
        FieldKind::Set => out.push(&field.set.as_ref()?.level),
        _ => return None,
    }
    Some(out)
}

/// A field's place in the order: a caption first, then the name case-insensitively, the name
/// and the id.
type FieldRank = (bool, String, String, String);

/// Whether the definition depends on the parameters' state, the kind (see the module's
/// documentation), the field and the place within the field.
type Rank = (bool, u8, FieldRank, usize);

const DATE_LEVELS: [(bool, DatePart); 19] = [
    (true, DatePart::Year),
    (true, DatePart::Quarter),
    (true, DatePart::Month),
    (true, DatePart::Week),
    (true, DatePart::Weekday),
    (true, DatePart::Day),
    (true, DatePart::Hour),
    (true, DatePart::Minute),
    (true, DatePart::Second),
    (false, DatePart::Year),
    (false, DatePart::Quarter),
    (false, DatePart::Month),
    (false, DatePart::Week),
    (false, DatePart::Weekday),
    (false, DatePart::Day),
    (false, DatePart::Hour),
    (false, DatePart::Minute),
    (false, DatePart::Second),
    (true, DatePart::My),
];

struct Offers {
    /// Every offer, in order.
    log: Vec<Offer>,
    /// Whether the part being offered read a parameter or the clock.
    stateful: bool,
}

impl Offers {
    fn offer(&mut self, expr: &TypedExpr, rank: Rank, label: String) {
        if matches!(
            expr.node,
            ExprNode::Source { .. }
                | ExprNode::Literal { .. }
                | ExprNode::Column { .. }
                | ExprNode::Lod { .. }
        ) {
            return;
        }
        let Some(key) = key(expr) else {
            return;
        };
        self.log.push((key, rank, label, sources(expr)));
    }

    /// Every body of a level-of-detail expression `lowering` met, with its aggregates'
    /// arguments.
    fn lods(&mut self, lowering: &Lowering, field: &FieldRank) {
        for request in &lowering.lods {
            let mut counter = 0;
            self.arguments(
                &request.body,
                &request.label,
                lowering.constants_per_mark,
                field,
                &mut counter,
            );
        }
    }

    /// The arguments of the aggregates of `expr` that the planner makes columns of, named and
    /// numbered as `columnize` does.
    fn arguments(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        per_mark: bool,
        field: &FieldRank,
        counter: &mut usize,
    ) {
        match &expr.node {
            ExprNode::Aggregate { function, arg, .. } => {
                if constant_aggregate(*function, arg, per_mark).is_some()
                    || matches!(arg.node, ExprNode::Lod { .. } | ExprNode::Column { .. })
                    || crate::expr::query_time_aggregate(*function, arg)
                {
                    return;
                }
                *counter += 1;
                if holds_lod(arg) {
                    return;
                }
                let name = if *counter == 1 {
                    format!("{label} (value)")
                } else {
                    format!("{label} (value {counter})")
                };
                self.offer(arg, (self.stateful, 2, field.clone(), *counter), name);
            }
            ExprNode::Unary { operand, .. } => {
                self.arguments(operand, label, per_mark, field, counter);
            }
            ExprNode::Binary { left, right, .. } => {
                self.arguments(left, label, per_mark, field, counter);
                self.arguments(right, label, per_mark, field, counter);
            }
            ExprNode::If {
                branches,
                otherwise,
            } => {
                for b in branches {
                    self.arguments(&b.when, label, per_mark, field, counter);
                    self.arguments(&b.then, label, per_mark, field, counter);
                }
                if let Some(o) = otherwise {
                    self.arguments(o, label, per_mark, field, counter);
                }
            }
            ExprNode::Call { args, .. } => {
                for a in args {
                    self.arguments(a, label, per_mark, field, counter);
                }
            }
            _ => {}
        }
    }
}

/// A constant's value as a name shows it.
fn constant_text(value: &Literal) -> String {
    match value {
        Literal::Null => "Null".to_owned(),
        Literal::Boolean { value } => if *value { "True" } else { "False" }.to_owned(),
        Literal::Integer { value } => value.to_string(),
        Literal::String { value } if value.trim().is_empty() => "Empty text".to_owned(),
        Literal::Real { value }
        | Literal::String { value }
        | Literal::Date { value }
        | Literal::DateTime { value } => value.clone(),
    }
}

fn field_rank(field: &Field) -> FieldRank {
    let label = field_label(field);
    (
        field.caption.as_deref().is_none_or(|c| c.trim().is_empty()),
        label.to_lowercase(),
        label,
        field.id.to_string(),
    )
}

/// What the field `index` (into the model's fields) offers when lowered like `base`, in order,
/// each offer's rank telling whether its part read a parameter; the parameters its lowering
/// read; and whether it lowered without blocking.
fn lower_field(
    base: &Lowering,
    model: &SemanticModel,
    index: usize,
) -> (Vec<Offer>, BTreeSet<NodeId>, bool) {
    crate::work::count(|w| w.namings += 1);
    let mut offers = Offers {
        log: Vec::new(),
        stateful: false,
    };
    let field = &model.fields[index];
    let mut read: BTreeSet<NodeId> = BTreeSet::new();
    let mut lowered = true;
    let rank = field_rank(field);
    let label = field_label(field);

    let mut lowering = base.sibling();
    let mark = lowering.params.mark();
    'row: {
        let row = lowering.field_row(field);
        read.extend(lowering.params.since(mark).into_keys());
        if !lowering.blockers.is_empty() {
            lowered = false;
            break 'row;
        }
        let Some(row) = row else {
            break 'row;
        };
        offers.stateful = !lowering.params.since(mark).is_empty();
        let named = lowering.state_label(mark, &label, &[&row]);
        offers.offer(&row, (offers.stateful, 0, rank.clone(), 0), named);
        if matches!(row.value_type, ScalarType::Date | ScalarType::DateTime) {
            let dates = lowering.dates_of(field);
            for (k, (is_part, part)) in DATE_LEVELS.into_iter().enumerate() {
                if dates.blocks(part).is_some() {
                    continue;
                }
                let Some(expr) = date_node(is_part, part, dates, row.clone()) else {
                    continue;
                };
                let shelf = if is_part {
                    format!("{label} ({})", part_name(part))
                } else if part == DatePart::Day {
                    format!("{label} (Date)")
                } else {
                    format!("{label} (Start of {})", part_name(part))
                };
                let named = lowering.state_label(mark, &shelf, &[&expr]);
                offers.offer(&expr, (offers.stateful, 1, rank.clone(), k), named);
            }
        }
        offers.lods(&lowering, &rank);
    }

    let mut lowering = base.sibling();
    let mark = lowering.params.mark();
    'aggregate: {
        let value = lowering.field_aggregate(field);
        read.extend(lowering.params.since(mark).into_keys());
        if !lowering.blockers.is_empty() {
            lowered = false;
            break 'aggregate;
        }
        let Some(value) = value else {
            break 'aggregate;
        };
        offers.stateful = !lowering.params.since(mark).is_empty();
        let named = lowering.state_label(mark, &label, &[&value]);
        let mut counter = 0;
        offers.arguments(
            &value,
            &named,
            lowering.constants_per_mark,
            &rank,
            &mut counter,
        );
        offers.lods(&lowering, &rank);
    }
    (offers.log, read, lowered)
}
