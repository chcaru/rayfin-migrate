//! The blocker registry: one entry per construct the planner does not support yet.
//!
//! Every blocker the planner reports ([`rfm_ir::plan::Blocker`]) names a construct of this
//! table, either exactly (`contextFilter`) or as a member of a family (`function:LEFT` is a
//! member of the `function` family). `migrate plan` tallies worksheets by that name, so the
//! names are stable: a name, once published, keeps its meaning.
//!
//! Adding support for a construct means removing its entry here (the compiler then points at
//! every place that raised it) and adding a rule, with its tests, in the module the entry's
//! [`Construct::support`] names. Each entry also says which diagnostic codes it may carry
//! ([`crate::codes`]); the first is the usual one.

use std::fmt;

use rfm_ir::app::Construct as Omission;
use rfm_ir::plan::{Blocker, PlanWarning, Remedy};
use rfm_ir::{DiagnosticCode, NodeId};

use crate::codes;

/// One construct the planner does not support.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Construct {
    /// The stable name; for a family, the part before `:`.
    pub name: &'static str,
    /// Whether the construct is a family whose members are named `name:detail`.
    pub family: bool,
    /// The diagnostic codes its blockers may carry; the first is the usual one.
    pub codes: &'static [DiagnosticCode],
    /// What the construct is.
    pub description: &'static str,
    /// Where support would be implemented (a path under `crates/plan/src/`).
    pub support: &'static str,
    /// What a person can do about it meanwhile, as `docs/user/blockers.md` marks it (a test
    /// keeps the two in agreement). Empty when there is nothing to do (nothing to query).
    pub remedies: &'static [Remedy],
}

impl Construct {
    /// Whether `construct`, as a blocker names it, is this entry or a member of this family.
    #[must_use]
    pub fn matches(&self, construct: &str) -> bool {
        if self.family {
            (self.keeps_bare_name() && construct == self.name)
                || construct
                    .split_once(':')
                    .is_some_and(|(family, _)| family == self.name)
        } else {
            construct == self.name
        }
    }

    fn keeps_bare_name(&self) -> bool {
        self.name == MULTIPLE_TABLES.name
    }

    /// A blocker using the construct's bare name, with its usual code.
    pub(crate) fn raise(&self) -> Raise {
        debug_assert!(
            !self.family || self.keeps_bare_name(),
            "{} is a family",
            self.name
        );
        Raise {
            construct: self.name.to_owned(),
            code: self.usual_code(),
        }
    }

    /// A blocker for the member `detail` of this family, with the family's usual code.
    pub(crate) fn member(&self, detail: impl fmt::Display) -> Raise {
        debug_assert!(self.family, "{} is not a family", self.name);
        Raise {
            construct: format!("{}:{detail}", self.name),
            code: self.usual_code(),
        }
    }

    fn usual_code(&self) -> DiagnosticCode {
        self.codes
            .first()
            .cloned()
            .unwrap_or_else(|| codes::BLOCKED.clone())
    }
}

/// A blocker about to be raised: its construct name and code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Raise {
    construct: String,
    code: DiagnosticCode,
}

impl Raise {
    /// The same blocker with another of the entry's codes.
    pub(crate) fn code(mut self, code: DiagnosticCode) -> Self {
        debug_assert!(
            lookup(&self.construct).is_some_and(|c| c.codes.contains(&code)),
            "{} does not list {code}",
            self.construct
        );
        self.code = code;
        self
    }

    /// The construct's name.
    pub(crate) fn name(&self) -> &str {
        &self.construct
    }

    /// The blocker.
    pub(crate) fn at(self, node: Option<&NodeId>, message: impl Into<String>) -> Blocker {
        Blocker {
            code: self.code,
            construct: self.construct,
            node: node.cloned(),
            message: message.into(),
        }
    }

    /// The same construct as a warning on a plan that stays planned.
    pub(crate) fn warn(self, node: Option<&NodeId>, message: impl Into<String>) -> PlanWarning {
        PlanWarning {
            code: self.code,
            construct: self.construct,
            node: node.cloned(),
            message: message.into(),
        }
    }
}

/// What a person can do about an app omission (a placeholder, or a part of a sheet the app draws
/// without), as `docs/user/blockers.md` marks it.
#[must_use]
pub const fn omission_remedies(omission: Omission) -> &'static [Remedy] {
    use Remedy::{ByHand, Input, NotSupported, Wait};
    match omission {
        Omission::Mark => &[ByHand, Input],
        Omission::Layout
        | Omission::MeasureValues
        | Omission::FilterControl
        | Omission::FilterControlDomain
        | Omission::ParameterControl
        | Omission::Actions
        | Omission::ZoneVisibility => &[Wait, ByHand],
        Omission::Shelves
        | Omission::Channel
        | Omission::Scheme
        | Omission::ColorCombination
        | Omission::ReferenceLine
        | Omission::Legend
        | Omission::Totals
        | Omission::MarkBudget => &[ByHand],
        // A sheet the plan leaves unsupported: its worksheet's planner blocker says what to do.
        Omission::Sheet => &[],
        Omission::DashboardObject => &[ByHand, NotSupported],
        Omission::Image => &[Input, ByHand],
        Omission::MapLayer => &[Wait],
    }
}

/// The entry `construct` (a blocker's construct name) belongs to.
#[must_use]
pub fn lookup(construct: &str) -> Option<&'static Construct> {
    REGISTRY.iter().copied().find(|c| c.matches(construct))
}

macro_rules! registry {
    ($(
        $(#[$doc:meta])*
        $id:ident = $name:literal $(, family = $family:literal)?, [$($code:ident),+ $(,)?],
            $description:literal, $support:literal, [$($remedy:ident),* $(,)?];
    )+) => {
        $(
            $(#[$doc])*
            pub const $id: Construct = Construct {
                name: $name,
                family: registry!(@family $($family)?),
                codes: &[$(codes::$code),+],
                description: $description,
                support: $support,
                remedies: &[$(Remedy::$remedy),*],
            };
        )+

        /// Every entry, sorted by name.
        pub const REGISTRY: &[&Construct] = &[$(&$id),+];
    };
    (@family) => { false };
    (@family $family:literal) => { $family };
}

registry! {
    /// `actionFilter`.
    ACTION_FILTER = "actionFilter", [OTHER_FILTER],
        "a filter set by an action whose state is not read: a saved selection, an unknown or \
         conflicting clearing option, a field built from several fields, or a selected mark \
         with a null value",
        "planner/filters.rs", [Wait];
    /// `actionFilterField`.
    ACTION_FILTER_FIELD = "actionFilterField", [GROUPING_FIELD],
        "the generated field of an action filter is used", "expr/mod.rs (field)", [Wait];
    /// `aggregate:<function>`.
    AGGREGATE = "aggregate", family = true, [UNSUPPORTED_AGGREGATE],
        "an aggregation with no verified mapping", "expr/calls.rs and functions.rs", [Wait, ByHand];
    /// `aggregateDimension`.
    AGGREGATE_DIMENSION = "aggregateDimension", [AGGREGATE_DIMENSION],
        "an aggregated instance splits the marks (a dimension)", "planner/grain.rs", [Wait, ByHand];
    /// `aggregateInRowExpression`.
    AGGREGATE_IN_ROW_EXPRESSION = "aggregateInRowExpression",
        [AGGREGATE_DIMENSION, UNSUPPORTED_AGGREGATE],
        "an aggregate is used where a row-level value is needed", "expr/mod.rs", [Wait, ByHand];
    /// `aliasOrderNeeded`. Found by a run, not by the planner: the query of a planned
    /// worksheet refused at query time because two marks of different members of a table
    /// calculation's text dimension show the same text, which the alias rank cannot order
    /// (guard `AliasOrder`).
    ALIAS_ORDER_NEEDED = "aliasOrderNeeded", [TABLE_CALC_SORT],
        "a table calculation along text whose members have aliases, where two marks of \
         different members show the same text, so that the rank of the alias text does not \
         order them; the query refuses at query time; found by the run",
        "dax.rs (the guard) and planner/table_calcs.rs", [Wait, ByHand];
    /// `areaPadding`.
    AREA_PADDING = "areaPadding", [DENSIFICATION],
        "an area chart whose series Tableau pads along its continuous axis, in a view whose \
         padding is not planned and cannot be checked: a header on a shelf, two continuous \
         axes, a continuous dimension on the marks card, Measure Names or panes at different \
         grains",
        "planner/grain.rs", [Wait, ByHand];
    /// `areaPaddingNeeded`. Found by a run, not by the planner: the query of a planned line or
    /// area chart, not padded because it also computes something the padding is not planned
    /// beside or its marks card holds anything but one colour dimension, refused at query time
    /// because the staged data lacks a pairing of an axis value or header member and a series
    /// that Tableau pads with a null mark (guard `AreaPadding`).
    AREA_PADDING_NEEDED = "areaPaddingNeeded", [DENSIFICATION],
        "a line or area chart whose series lack a value of the axis or header in the staged \
         data, which Tableau pads with a null mark, in a view whose padding is not planned: \
         beside a table calculation, a measure filter, a computed dimension or missing values \
         shown, or over headers with anything on the marks card but one colour \
         dimension; the query refuses at query time; found by the run",
        "dax.rs (the guard) and planner/grain.rs", [Wait, ByHand];
    /// `bin`.
    BIN = "bin", [GROUPING_FIELD],
        "a bin the derive step cannot write exactly: of a value that is not a number, with a peg \
         other than 0, or of a size that is not a whole number above zero in the state planned",
        "expr/groups.rs (bin)", [Wait, ByHand];
    /// `booleanAcrossGrains`.
    BOOLEAN_ACROSS_GRAINS = "booleanAcrossGrains", [PANE_GRAINS],
        "a true-or-false column or measure that some grain of a view whose panes are at \
         different grains does not have, in a view with Measure Values: the union carries it \
         as its integer code, and Measure Values unions the decoded value again",
        "planner/grain.rs", [Wait, ByHand];
    /// `calcDepth`.
    CALC_DEPTH = "calcDepth", [UNRESOLVED_CALC],
        "calculations nest more deeply than the planner follows", "expr/mod.rs", [Wait, ByHand];
    /// `caseVariants`.
    CASE_VARIANTS = "caseVariants", [UNSUPPORTED_COLUMN_TYPE],
        "a text column holds values that differ only in case, and an engine would compare \
         them unlike the column's collation in Tableau: the model merges what a \
         case-sensitive collation keeps apart, the derive step keeps apart what a \
         case-insensitive one merges, and where the worksheet shows the text the model shows \
         one spelling of a member that Tableau shows with each mark's own", "planner/collation.rs", [Ask];
    /// `clock:<use>`: `asOf` (the plan is made without a reading of the clock: no instant, or no
    /// time zone of the Tableau site to read it in), and
    /// `computedDimension`, `rowExpressionInAggregate` and `filter` (a row-level expression
    /// over the clock in a place where the query-time forms do not apply: a staged column
    /// cannot hold the clock, rule D5).
    CLOCK = "clock", family = true, [VOLATILE],
        "a use of TODAY() or NOW() the planner has no rule for",
        "expr/params.rs and planner/params.rs", [Input, Wait];
    /// `collation:<what>`: `accentInsensitive` (a text column under a collation of ICU primary
    /// strength, which counts letters that differ only in accents as one value; the model and
    /// the derive step keep them apart, so the worksheet is blocked unless the statistics show
    /// the staged copy holds no value outside printable ASCII, and offline always).
    COLLATION = "collation", family = true, [UNSUPPORTED_COLUMN_TYPE],
        "a text column's collation compares values in a way neither engine can match without \
         knowing the data", "planner/collation.rs", [Ask];
    /// `columnType:<delta type>`. Open form of `columnType:time`, not built (one worksheet asked):
    /// stage the TIME as a timestamp on 30 December 1899, which the model's date range starts at;
    /// STR of it is `HH:MM:SS` as in Tableau; refuse fractional seconds through `offGridCount`.
    COLUMN_TYPE = "columnType", family = true, [UNSUPPORTED_COLUMN_TYPE],
        "a staged column has a type the planner does not map, or is a time of day \
         (`columnType:time`: Tableau reads a Hyper TIME as a date-time on 30 December 1899, \
         staging stores its text, see fabric's notebook/stage.py)",
        "names.rs (scalar_type)", [Ask];
    /// `combinedField`.
    COMBINED_FIELD = "combinedField", [GROUPING_FIELD], "a combined field",
        "expr/mod.rs (field)", [Wait, ByHand];
    /// `computedDimensionCombinations`.
    COMPUTED_DIMENSION_COMBINATIONS = "computedDimensionCombinations", [PARAMETER],
        "a computed dimension (rule P7) over columns with more distinct combinations than the \
         form is measured within the query memory limit at",
        "planner/bounds.rs (check_computed_combinations)", [ByHand];
    /// `conditionFilter:<form>`: a condition filter outside rule 11 of `planner/filters.rs`:
    /// `action` (set by an action), `members` (tested on a selection other than every member),
    /// `unresolved` (the condition does not resolve, or its data source is not known),
    /// `aggregate` (the condition reads an aggregate, a level-of-detail value or a table
    /// calculation: it is computed per member over the rows), `field` (it reads a field other
    /// than the filtered one), `derivation` (the filtered field is a date part, a bin or
    /// another derivation), `type` (the condition is not a boolean), `dataSourceParameter` (a
    /// data source filter whose condition reads a parameter, which the staged table would
    /// hold as its value in one state), `parameter` and `text` (a condition that reads a
    /// parameter, or text: no capture has judged the form; planned under
    /// `Experiments::conditions`), `form` (a condition filter that reaches the member
    /// rules of `filters.rs`, which should not happen).
    CONDITION_FILTER = "conditionFilter", family = true, [CONDITION_FILTER],
        "a condition filter in a form the planner has no rule for",
        "planner/conditions.rs", [Wait, ByHand];
    /// `constantAggregate`.
    CONSTANT_AGGREGATE = "constantAggregate", [MULTIPLE_TABLES],
        "an aggregation that depends on the number of rows (SUM, COUNT, COUNTD, a deviation or \
         variance) of a value that reads no field, in a data source of several logical tables: \
         Tableau takes such a value once per mark, not once per row of a table (rule M3)",
        "planner/worksheet.rs (counted_constants) and planner/measures.rs (constant_aggregate)",
        [Wait, ByHand];
    /// `contextFilter`.
    CONTEXT_FILTER = "contextFilter", [CONTEXT_FILTER],
        "a context filter (stage 2) on an aggregate",
        "planner/filters.rs", [Wait, ByHand];
    /// `crossEngineComparison`.
    CROSS_ENGINE_COMPARISON = "crossEngineComparison", [LOD_IN_EXPRESSION],
        "a comparison of a real sum, mean, deviation or variance the query computes with one \
         the derive step stages (a FIXED value): the two engines add in another order and can \
         differ in the last bits where Tableau shows the two equal; whether Tableau compares \
         exactly or within a tolerance is not observed",
        "planner/worksheet.rs (cross_engine_comparisons)", [Wait];
    /// `datasourceFilter`.
    DATASOURCE_FILTER = "datasourceFilter", [DATASOURCE_FILTER],
        "a data source filter (stage 1) on an aggregate or a FIXED value, or a text range",
        "planner/filters.rs", [Wait, ByHand];
    /// `datePart:<part>`.
    DATE_PART = "datePart", family = true, [WEEK_DATE_PART],
        "a date part that depends on date settings the planner cannot honour (an unrecognised \
         start of week or fiscal year start, DATEDIFF or DATENAME of a fiscal part, a \
         calculation's fiscal part when a field sets its own start, ISO quarters, a weekday \
         number under a start of week named in the call, DATENAME of the week under a start \
         other than Sunday)",
        "planner/grain.rs, expr/calls.rs and functions.rs", [Wait, ByHand];
    /// `dax:<key>`.
    DAX = "dax", family = true, [UNSUPPORTED_FUNCTION],
        "a planned node without a verified DAX form, or a query the DAX emitter refuses",
        "functions.rs and dax.rs", [Wait, ByHand];
    /// `derivation:<family>`.
    DERIVATION = "derivation", family = true, [DERIVATION],
        "a column instance's derivation that does not apply or is unknown", "planner/grain.rs",
        [Wait, ByHand];
    /// `disaggregatedMeasure`.
    DISAGGREGATED_MEASURE = "disaggregatedMeasure", [DERIVATION],
        "a measure shown without aggregation (aggregate measures off)",
        "planner/measures.rs", [Wait, ByHand];
    /// `disaggregatedView`.
    DISAGGREGATED_VIEW = "disaggregatedView", [DISAGGREGATED_VIEW],
        "a worksheet with aggregation switched off (Aggregate Measures unticked): Tableau shows \
         one mark per row of the data, which a grouped query does not return",
        "planner/worksheet.rs", [Wait, ByHand];
    /// `domainCompletion`.
    DOMAIN_COMPLETION = "domainCompletion", [DENSIFICATION],
        "a table calculation that depends on positions, over dimensions whose domain Tableau \
         completes with rows that hold no data, in a view where the query cannot check that \
         the completion adds no row: panes at different grains",
        "planner/table_calcs.rs and planner/worksheet.rs", [Wait, ByHand];
    /// `domainCompletionNeeded`. Found by a run, not by the planner: the query of a planned
    /// worksheet refused at query time because a table calculation that depends on positions
    /// runs over a domain Tableau completes, and the staged data lacks a combination of its
    /// members, which Tableau adds as a row with no data (guard `DomainCompletion`).
    DOMAIN_COMPLETION_NEEDED = "domainCompletionNeeded", [DENSIFICATION],
        "a table calculation that depends on positions, over dimensions whose domain Tableau \
         completes, where the staged data lacks a combination of their members, which Tableau \
         adds as a row with no data; the query refuses at query time; found by the run",
        "dax.rs (the guard) and planner/table_calcs.rs", [Wait, ByHand];
    /// `domainMember:<reason>`: leaves a Measure Names control unwired, not its worksheet.
    DOMAIN_MEMBER = "domainMember", family = true, [OTHER_FILTER],
        "a Measure Names domain or its wiring is not established; the worksheet keeps its \
         saved members and sends the same query",
        "planner/measures.rs", [Wait, ByHand];
    /// `dynamicFixed`.
    DYNAMIC_FIXED = "dynamicFixed", [DYNAMIC_FIXED],
        "a FIXED value that a context filter changes, in a form rule L5 does not cover (a \
         dimension or filter of the view, a row-level use other than the condition of a \
         conditional SUM, AVG, MIN, MAX or COUNT, or a FIXED nested in one)",
        "planner/lod.rs (rule L5) and expr/lod.rs", [Wait, ByHand];
    /// `excludeDerivedDimension`.
    EXCLUDE_DERIVED_DIMENSION = "excludeDerivedDimension", [LOD_DERIVED_DIMENSION],
        "an EXCLUDE names a field the view uses only through a date part or truncation",
        "planner/lod.rs", [Wait, ByHand];
    /// `filterControl:<what>`.
    FILTER_CONTROL = "filterControl", family = true, [OTHER_FILTER],
        "a filter control whose domain (the members or bounds it lists) has no established \
         query: a listing the workbook names that is not modelled (`cascading`, `all`), all \
         values in context, a range of a \
         dimension, a relevant domain read from marks that the query does not group by, or \
         beside a top-N or table-calculation filter; or a control shared through a filter \
         group whose filters cannot share one input (`groupShape`). Blocks the control's \
         domain query and input, not the worksheet. Also names a state of a Measure Names \
         control that ticks no measure (`nothingTicked`): the worksheet shows nothing there \
         and its module has no variant that sends nothing yet, so the state is unserved",
        "planner/controls.rs", [Wait, ByHand];
    /// `filterMember`.
    FILTER_MEMBER = "filterMember", [FILTER_MEMBER],
        "a filter member that cannot be read as a value of the column's type",
        "planner/filters.rs (member_literal)", [ByHand];
    /// `fixedGrainAggregate`.
    FIXED_GRAIN_AGGREGATE = "fixedGrainAggregate", [LOD_IN_EXPRESSION],
        "an aggregation that depends on the number of rows of a row-level value that reads \
         fields only through FIXED values, such as a ratio of two, where no form over the \
         combinations of their dimensions is proven: MEDIAN, a deviation or variance, an \
         argument that is not one model column, and any such aggregate in a table \
         calculation or a value computed at query time. Tableau takes such a value once per \
         combination of their dimensions, not once per row; SUM, COUNT and AVG of one model \
         column in a measure take it so (rule L9), and AVG keeps the row-level form when \
         every dimension is grouped or held to one member (rule L8). In another FIXED body, \
         a value read only through FIXED values over nested dimensions is taken once per \
         combination (rule L6w). Unrelated partitions, no dimension at all, a parameter beside \
         FIXED values, and other unsupported FIXED-only arguments are refused (L6w and L10), \
         as is a third level of FIXED values (L6/L6w)",
        "planner/worksheet.rs (fixed_grain_values, fixed_grain_aggregates) and dax.rs \
         (lod_aggregate) and planner/engines.rs (check_engines)",
        [Wait, ByHand];
    /// `forecast`.
    FORECAST = "forecast", [FORECAST], "the view shows a forecast", "planner/grain.rs",
    [NotSupported];
    /// `function:<name>`.
    FUNCTION = "function", family = true,
        [UNSUPPORTED_FUNCTION, TABLE_CALC_FIELD, VOLATILE, TYPE_MISMATCH, RESIDUAL_FUNCTION],
        "a function with no verified mapping, a table-calculation or volatile function, a \
         function applied to the wrong types, or one not reproduced by design",
        "functions.rs, expr/calls.rs, sql.rs and dax.rs", [Wait, ByHand];
    /// `generated:<kind>`.
    GENERATED = "generated", family = true, [GENERATED_FIELD],
        "a generated field (latitude, longitude, geometry, forecast indicator, row count)",
        "expr/mod.rs (field)", [Input, NotSupported, Wait];
    /// `geocode:<what>`: `unplacedMembers` (with Tableau's own points, the two sides place
    /// different sets of the map's members, either way; without them, any mark names a place
    /// the gazetteer does not place). Found by a run in the planned
    /// query's result, not by the planner: the worksheet is planned and drawn, and not ready.
    GEOCODE = "geocode", family = true, [GENERATED_FIELD],
        "a map whose result the run found places different members from Tableau's, either way \
         (or, without Tableau's points, leaves places unplaced that Tableau may place) \
         (`geocode:unplacedMembers`); found after the query, by the run",
        "planner/geocode.rs (the gazetteer's tiers)", [Wait];
    /// `group`.
    GROUP = "group", [GROUPING_FIELD],
        "a group the derive step cannot write exactly: a value, member or \"Other\" that cannot \
         be read as its type, or a group of another type than its field's without \"Other\" \
         whose field is not an integer (the text of an unlisted value is not stated)",
        "expr/groups.rs (group)", [Wait, ByHand];
    /// `groupingMembers`: refused at [`GroupingLimits::refuse`](crate::GroupingLimits::refuse); the
    /// same construct is a plan warning from [`GroupingLimits::warn`](crate::GroupingLimits::warn).
    GROUPING_MEMBERS = "groupingMembers", [GROUPING_MEMBERS],
        "a query that groups by more members (the view's grain, a top-N filter's column, a level of \
         detail computed in the query) than the capacity is measured to answer within its \
         per-query memory", "planner/bounds.rs (check_grouping_members)", [ByHand];
    /// `ifBranchTypes`.
    IF_BRANCH_TYPES = "ifBranchTypes", [TYPE_MISMATCH],
        "IF or CASE branches return values of different types", "expr/operators.rs", [Wait, ByHand];
    /// `ifCondition`.
    IF_CONDITION = "ifCondition", [TYPE_MISMATCH], "an IF condition is not boolean",
        "expr/operators.rs", [Wait, ByHand];
    /// `inSet`.
    IN_SET = "inSet", [IN_SET],
        "IN against a set whose value is not the set's own level, against a combined field, or \
         in a CASE",
        "expr/sets.rs", [Wait, ByHand];
    /// `incompleteGrain`.
    INCOMPLETE_GRAIN = "incompleteGrain", [INCOMPLETE_GRAIN],
        "the resolver could not decide the worksheet's grain", "planner/grain.rs", [Wait, ByHand];
    /// `invalidExpression`.
    INVALID_EXPRESSION = "invalidExpression", [UNRESOLVED_CALC],
        "a calculation has a syntax error", "expr/mod.rs", [Ask];
    /// `layerCopies`.
    LAYER_COPIES = "layerCopies", [PANE_GRAINS],
        "several layers at one grain, in an arrangement where whether Tableau lists each mark \
         once or once per layer is not established",
        "planner/grain.rs", [Wait, ByHand];
    /// `literal:<kind>`.
    LITERAL = "literal", family = true, [UNSUPPORTED_LITERAL],
        "a literal with no exact, locale-independent reading", "literal.rs", [Wait, ByHand];
    /// `lodDimensionExpression`.
    LOD_DIMENSION_EXPRESSION = "lodDimensionExpression", [LOD_DIMENSION_EXPRESSION],
        "an INCLUDE or EXCLUDE dimension that is an expression (a FIXED dimension may be one)",
        "expr/lod.rs", [Wait, ByHand];
    /// `lodInExpression:<kind>`.
    LOD_IN_EXPRESSION = "lodInExpression", family = true, [LOD_IN_EXPRESSION],
        "an INCLUDE or EXCLUDE expression inside a larger expression, or a FIXED one inside an \
         aggregate expression other than as an aggregate's whole argument",
        "expr/lod.rs", [Wait, ByHand];
    /// `lostField:<role>`.
    LOST_FIELD = "lostField", family = true, [LOST_FIELD],
        "a field instance on rows, columns or the marks card that the plan would neither return \
         as a column of the result nor name in another blocker: the guard against a construct \
         falling through the planner",
        "planner/guard.rs", [Ask];
    /// `measureDerivation:<family>`.
    MEASURE_DERIVATION = "measureDerivation", family = true, [DERIVATION],
        "a measure instance with a derivation other than an aggregation",
        "planner/measures.rs", [Wait, ByHand];
    /// `measureFilter`.
    MEASURE_FILTER = "measureFilter", [MEASURE_FILTER],
        "a measure filter (stage 6) that lists members, or on a running sum",
        "planner/filters.rs", [Wait, ByHand];
    /// `measureFilterAcrossGrains`.
    MEASURE_FILTER_ACROSS_GRAINS = "measureFilterAcrossGrains", [PANE_GRAINS, MEASURE_FILTER],
        "a measure filter in a view whose panes are at different grains: the grain Tableau \
         evaluates it at is not established",
        "planner/grain.rs", [Wait, ByHand];
    /// `measureNames`.
    MEASURE_NAMES = "measureNames", [MEASURE_NAMES_VALUES], "Measure Names is used",
        "expr/mod.rs (field) and planner/result.rs", [Wait, ByHand];
    /// `measureNamesSameAxis`.
    MEASURE_NAMES_SAME_AXIS = "measureNamesSameAxis", [MEASURE_NAMES_VALUES],
        "Measure Names on layers that draw the same axis measure: what tells their rows apart \
         is not established",
        "planner/grain.rs (mixed_layers)", [Wait, ByHand];
    /// `measureRole:<role>`.
    MEASURE_ROLE = "measureRole", family = true, [DERIVATION],
        "a measure instance that does not act as a measure", "planner/measures.rs", [Wait, ByHand];
    /// `measureValues`.
    MEASURE_VALUES = "measureValues", [MEASURE_NAMES_VALUES], "Measure Values is used",
        "expr/mod.rs (field) and planner/result.rs", [Wait, ByHand];
    /// `measureValuesBesideUnnamed`.
    MEASURE_VALUES_BESIDE_UNNAMED = "measureValuesBesideUnnamed", [MEASURE_NAMES_VALUES],
        "a layer that Measure Names does not name and that does not draw every measure, beside a \
         layer of Measure Values: whether its rows hold the measures it does not draw is not \
         established",
        "planner/grain.rs (mixed_layers)", [Wait, ByHand];
    /// `measureValuesMemberNamed`.
    MEASURE_VALUES_MEMBER_NAMED = "measureValuesMemberNamed", [MEASURE_NAMES_VALUES],
        "a layer that Measure Names names by a member of Measure Values, beside the layer of \
         Measure Values and drawn alike: whether its rows are listed apart or merged onto the \
         member's is not established",
        "planner/grain.rs (mixed_layers)", [Wait, ByHand];
    /// `memberFilterStage:<stage>`.
    MEMBER_FILTER_STAGE = "memberFilterStage", family = true, [UNDECIDED_FILTER],
        "a member filter at a stage other than the dimension filters", "planner/filters.rs",
        [Wait, ByHand];
    /// `memberRangeFilter:<what>`: `bounds` (a run of members without both ends), `order` (a
    /// run on a field shown in an order other than its values' own: a manual sort, a sort by
    /// another field, or ends out of order), `type` (a run on a column type without an order:
    /// a boolean); for a run of text, which compares by a rank column under a binary collation
    /// and as the model compares text under a case-insensitive or ICU tertiary one,
    /// `calculation` (a computed text, unless every value it can take is a literal each order
    /// places alike, or one not staged in the worksheet's table), `undeclared` (no collation
    /// declared), `collation` (no Spark equivalent), `unmeasured` (an accent-insensitive
    /// collation, whose comparison of a run no capture has measured) and `hidden` (hidden
    /// members of a binary column, compared after the query).
    MEMBER_RANGE_FILTER = "memberRangeFilter", family = true, [RANGE_FILTER],
        "a run of members (a member range) that is not planned",
        "planner/filters.rs (member_spans, text_order)", [Wait, ByHand];
    /// `multipleDatasources`.
    MULTIPLE_DATASOURCES = "multipleDatasources", [MULTIPLE_DATASOURCES],
        "the worksheet uses several data sources (blending)", "planner/worksheet.rs",
        [Wait, ByHand];
    /// `multipleTables`.
    MULTIPLE_TABLES = "multipleTables", family = true, [MULTIPLE_TABLES],
        "the worksheet reads related logical tables outside the supported relationship, \
         lookup and join-grain rules, or its data source joins several physical tables into one logical table",
        "planner/worksheet.rs (plan_logical_table), planner/relationships.rs and \
         planner/design.rs", [Wait, ByHand];
    /// `nameCollision`.
    NAME_COLLISION = "nameCollision", [NAME_COLLISION],
        "a measure or query-time value would share its name with a model column",
        "planner/result.rs", [Ask];
    /// `nestedLod`.
    NESTED_LOD = "nestedLod", [NESTED_LOD],
        "nested level-of-detail expressions other than a FIXED aggregated directly in the body \
         of another FIXED (rule L6) or a FIXED inside a row expression in the body of another \
         level-of-detail expression (rule L10): an INCLUDE or EXCLUDE inside, a FIXED in another's \
         dimensions, a FIXED under a context filter a viewer controls",
        "expr/lod.rs (nested_fixed, lod_in_expression) and sql.rs", [Wait, ByHand];
    /// `noDatasource`.
    NO_DATASOURCE = "noDatasource", [NO_DATASOURCE], "the worksheet uses no data source",
        "planner/worksheet.rs", [];
    /// `nothingToQuery`.
    NOTHING_TO_QUERY = "nothingToQuery", [NOTHING_TO_QUERY],
        "the worksheet has neither dimensions nor measures", "planner/worksheet.rs", [];
    /// `nullMember`.
    NULL_MEMBER = "nullMember", [FILTER_MEMBER],
        "a saved selection of marks with a null value in a mark: what Tableau keeps for it is \
         not established",
        "planner/filters.rs (selection)", [Ask];
    /// `operator:<operator>`.
    OPERATOR = "operator", family = true, [UNSUPPORTED_OPERATOR, TYPE_MISMATCH],
        "an operator with no verified mapping for its operand types",
        "expr/operators.rs and functions.rs", [Wait, ByHand];
    /// `orderValue:<reason>`: a header sorted by a field whose value per member the query does
    /// not return and its rows may not give, left out of a planned worksheet (never a blocker):
    /// `paneGrains` (rows of several grains), `measureFilter`, `topFilter` or
    /// `hiddenMembers` (the view keeps fewer rows than the sort's aggregate reads),
    /// `measureNamesOnView` (the sort's field is a member of Measure Names on the view),
    /// `dimension` (sorted by a dimension), `tableCalc` (by a table calculation), `blocks`
    /// (the value's own lowering blocks) and `worksheet` (the plan with the values blocks,
    /// and the worksheet plans without them).
    ORDER_VALUE = "orderValue", family = true, [ORDER_VALUE],
        "a header sorted by a field gets no value per member of its own, and the app orders it \
         by the query's rows where their values do not give the order",
        "planner/order_values.rs", [Wait, ByHand];
    /// `paneGrains`.
    PANE_GRAINS = "paneGrains", [PANE_GRAINS], "panes at different grains",
        "planner/grain.rs", [Wait, ByHand];
    /// `parameter:<use>`: `value` (unreadable value), `type` (no plan type), `domain`
    /// (unreadable domain), `default` (a value outside its readable list or range, so no state
    /// of the app's control holds it), `computedDimension` (a row-level value over a parameter
    /// whose domain is too large for a column per value), `lodPlacement` (such an expression in
    /// an aggregate's argument that is computed in a FIXED window or reads a level-of-detail
    /// value, so it waits for level-of-detail placement), `rowIterator` (such an argument no
    /// query-time form covers, which needs an iterator over the table's rows, not built by
    /// decision on its cost), `shown` (a parameter on the view whose
    /// value is not a literal), `fieldDefault` (a value Tableau reads from a field when the
    /// workbook opens, which the document does not hold, and no opening query reads it
    /// (`planner/opening.rs`): every worksheet that reads it is blocked, and the app's control
    /// is a placeholder) and `variants`
    /// (states of a query module left unserved because they cannot be enumerated, or because
    /// the module would need more than 16 query texts; never a blocker of a worksheet).
    /// `fieldDomain` and `emptyList` name what a parameter's saved document does not hold
    /// (`rfm_ir::plan::Unread`); notes on the plan's input, never blockers. `default` and
    /// `fieldDefault` are notes there too.
    PARAMETER = "parameter", family = true, [PARAMETER],
        "a use of a parameter the planner has no rule for", "expr/params.rs", [Wait, ByHand];
    /// `parameterFilter:<form>`.
    PARAMETER_FILTER = "parameterFilter", family = true, [PARAMETER],
        "a filter driven by a parameter, in a form the planner has no rule for",
        "planner/param_filters.rs", [Wait, ByHand];
    /// `quickTableCalc:<type>`.
    QUICK_TABLE_CALC = "quickTableCalc", family = true, [QUICK_TABLE_CALC],
        "a quick table calculation other than a running sum of a sum or a percent of total",
        "planner/table_calcs.rs", [Wait, ByHand];
    /// `quotedMember`.
    QUOTED_MEMBER = "quotedMember", [FILTER_MEMBER],
        "a string filter member whose double quote or backslash is not escaped the way Tableau \
         escapes it (a backslash before `\"`, `#`, `%` or `\\`)",
        "planner/filters.rs (member_literal)", [Ask];
    /// `rangeFilter`.
    RANGE_FILTER = "rangeFilter", [RANGE_FILTER],
        "a quantitative range filter whose included values are not recognized",
        "planner/filters.rs", [Wait, ByHand];
    /// `relativeDateFilter:<what>`: `period` (hours, minutes, or no unit), `window` (periods
    /// missing or out of order, an end at the anchor after a later period, an anchor that is
    /// not a date), `bounds` (outside years 1 to 9999), `type` (not a date), `dataSource`,
    /// `stage`, `action`, `contextClock` (a context filter relative to today), `form`.
    RELATIVE_DATE_FILTER = "relativeDateFilter", family = true, [RANGE_FILTER],
        "a relative-date filter in a form the planner has no rule for",
        "planner/relative_date.rs", [Wait, ByHand];
    /// `rowValueInAggregate`.
    ROW_VALUE_IN_AGGREGATE = "rowValueInAggregate", [TYPE_MISMATCH],
        "a row-level value is used unaggregated in an aggregate expression", "expr/mod.rs",
        [Wait, ByHand];
    /// `selectionFieldAbsent`.
    SELECTION_FIELD_ABSENT = "selectionFieldAbsent", [OTHER_FILTER],
        "a selected mark from a pane of an action's source that does not carry a field the \
         action filters on (`rfm_ir::plan::SourceGrain::absent`, the hole of a donut): what \
         Tableau filters the targets to is not shown, and it is not a null value",
        "planner/actions.rs (the source's grains) and the scenario", [Wait];
    /// `selectionFilter:<function>`: a selection whose root function the resolver does not
    /// interpret; with no selection, a set or group on the Filters shelf the planner does not
    /// plan (rule 10 of `planner/filters.rs`): `topNSet`, `conditionSet`, `set` (any other set
    /// that is not a list of members of one field), `markGroup` (marks selected in a view),
    /// `actionGroup` (a filter action's group), `group`, `setControl` (shown as an In/Out
    /// control), `dataSource` (a data source filter). An empty `<function>` is a filter with
    /// no selection on a field that is not a group.
    SELECTION_FILTER = "selectionFilter", family = true, [OTHER_FILTER],
        "a filter selection the resolver does not interpret", "planner/filters.rs", [Ask];
    /// `set`.
    SET = "set", [GROUPING_FIELD],
        "a set used other than as a boolean in a calculation (on a shelf or as a filter), a \
         computed (condition, top) set, a set of several fields or of a date part, or a set's \
         IN/OUT combination",
        "expr/sets.rs, and set_definition in the resolver' catalog", [Wait, ByHand];
    /// `setMembership`.
    SET_MEMBERSHIP = "setMembership", [GROUPING_FIELD], "set membership (in/out) on a shelf",
        "planner/grain.rs", [Wait, ByHand];
    /// `showEmpty`.
    SHOW_EMPTY = "showEmpty", [DENSIFICATION],
        "the view shows empty rows or columns with headers crossed (on both rows and columns, or \
         `a * b` on one shelf), so Tableau adds a mark for every combination of their members, \
         data or not",
        "planner/grain.rs", [Wait, ByHand];
    /// `showFullRange`.
    SHOW_FULL_RANGE = "showFullRange", [DENSIFICATION],
        "a field shows its full range (missing values), so Tableau adds rows with no data",
        "planner/grain.rs", [Wait, ByHand];
    /// `spark:<key>`.
    SPARK = "spark", family = true, [UNSUPPORTED_FUNCTION],
        "a derived column node without a verified Spark SQL form, or a design the Spark \
         emitter refuses",
        "functions.rs and sql.rs", [Wait, ByHand];
    /// `stackedTableCalcs`.
    STACKED_TABLE_CALCS = "stackedTableCalcs", [QUICK_TABLE_CALC],
        "several quick table calculations on one instance", "planner/table_calcs.rs",
        [Wait, ByHand];
    /// `staleActionField`.
    STALE_ACTION_FIELD = "staleActionField", [OTHER_FILTER],
        "a selection through a filter action whose target holds a generated action field \
         built from other fields than the action's: what the action then filters is not shown",
        "planner/actions.rs", [Wait];
    /// `statistics:<what>`.
    STATISTICS = "statistics", family = true, [UNSUPPORTED_COLUMN_TYPE],
        "a rule needs a statistic of the staged copy that its statistics document does not \
         hold (`statistics:missing`); the message names the command that computes it",
        "planner/collation.rs (the rule that needs it) and the statistics program", [Input];
    /// `tableCalcAfterMeasureFilter`.
    TABLE_CALC_AFTER_MEASURE_FILTER = "tableCalcAfterMeasureFilter", [QUICK_TABLE_CALC],
        "a total (TOTAL, percent of total) in a view with a measure filter: whether the total \
         sees the filter is not established", "planner/result.rs", [Wait];
    /// `tableCalcField`.
    TABLE_CALC_FIELD = "tableCalcField", [TABLE_CALC_FIELD],
        "a calculated field that is a table calculation", "expr/mod.rs and planner/table_calcs.rs",
        [Wait, ByHand];
    /// `tableCalcFilter`.
    TABLE_CALC_FILTER = "tableCalcFilter", [TABLE_CALC_FILTER],
        "a table-calculation filter (stage 8)", "planner/filters.rs", [Wait, ByHand];
    /// `tableCalcOrdering:<ordering>`.
    TABLE_CALC_ORDERING = "tableCalcOrdering", family = true, [QUICK_TABLE_CALC],
        "a table calculation whose addressing order is not total: no setting, pane or cell \
         addressing, a field outside the grain, a field that is itself a table calculation, \
         a marks-card dimension that may partition or be addressed, or a dimension inside the \
         headers of a discrete aggregate where the calculation is partitioned, sorted or runs \
         along several dimensions",
        "planner/table_calcs.rs", [Wait, ByHand];
    /// `tableCalcQuadraticWindow`.
    TABLE_CALC_QUADRATIC_WINDOW = "tableCalcQuadraticWindow", [QUICK_TABLE_CALC],
        "a window from one end of the partition to the current row that the emitter computes \
         row by row (a median, a deviation, an offset end, or a running aggregate whose order \
         does not cover the grain), over more rows per partition than it is measured within \
         budget at", "planner/table_calcs.rs (check_quadratic_windows) and dax/running.rs",
         [ByHand];
    /// `tableCalcSort`.
    TABLE_CALC_SORT = "tableCalcSort", [TABLE_CALC_SORT],
        "a table calculation's addressing has an unestablished view or default sort: \
         descending data source order, alphabetic order, conflicting sorts, or a measure \
         or manual list whose order the planner cannot reproduce. The planner supports \
         measure sorts over the whole grain, proven nested shelf sorts at the mark, supported \
         EXCLUDE sort keys across partitions, and manual ranks of listed members",
        "planner/table_calcs.rs",
        [Wait, ByHand];
    /// `tableCalcTextOrder:<reason>`.
    TABLE_CALC_TEXT_ORDER = "tableCalcTextOrder", family = true, [TABLE_CALC_SORT],
        "a table calculation needs an order by text that no collation rank can give: \
         calculated text, a collation with no Spark equivalent or none declared, aliases on \
         members that are not text or two members sharing an alias, or panes at several grains. \
         A manual sort orders by list position instead",
        "planner/table_calcs.rs", [Wait, ByHand];
    /// `tableCalcTotalTuple`.
    TABLE_CALC_TOTAL_TUPLE = "tableCalcTotalTuple", [QUICK_TABLE_CALC],
        "a total (TOTAL, percent of total) that removes one column of a filter on several \
         columns in a view with other filters: the query keeps those filters only on the values \
         that occur with the cell's removed member, so the total misses rows",
        "planner/result.rs", [Wait];
    /// `textExtremeUndecided`. Found by a run, not by the planner: the query of a planned
    /// worksheet refused at query time because a FIXED MIN or MAX of text holds more than one
    /// text in some partition of the staged data (guard `TextExtremeUndecided`).
    TEXT_EXTREME_UNDECIDED = "textExtremeUndecided", [UNSUPPORTED_FUNCTION],
        "a FIXED MIN or MAX of text whose partition holds more than one text in the staged data, \
        so that its extreme depends on an order the derive step does not reproduce; the query \
        refuses at query time; found by the run", "dax.rs (the guard) and planner/engines.rs", [Ask];
    /// `timeOffGrid`.
    TIME_OFF_GRID = "timeOffGrid", [UNSUPPORTED_COLUMN_TYPE],
        "a query reads a staged time stamp holding values the model's date-time type cannot \
         hold (it keeps time in steps of 1/300 s, Tableau's extract in microseconds) where the \
         rounding could change a value, a group or a comparison",
        "planner/time_grid.rs", [Wait];
    /// `topNFilter:<what>`.
    TOP_N_FILTER = "topNFilter", family = true, [TOP_N_FILTER],
        "a top-N or bottom-N filter in a form the planner has no rule for (the bottom end, an \
         order that is not descending, a count that is not a positive whole number, a ranking \
         without a measure instance, a field whose members have aliases, beside a \
         level-of-detail value computed in the query)",
        "planner/filters.rs (top_n)", [Wait, ByHand];
    /// `totals:<reason>`: leaves a total out, never the worksheet.
    TOTALS = "totals", family = true, [TOTALS],
        "a grand total or subtotal the view shows in a form the planner has no rule for (a \
         table calculation, a measure filter, panes, a level-of-detail value computed in the \
         query, Measure Names or a continuous field on the totalled shelf, subtotals); the \
         total is left out and not drawn",
        "planner/totals.rs", [Wait, ByHand];
    /// `undecidedFilter`.
    UNDECIDED_FILTER = "undecidedFilter", [UNDECIDED_FILTER],
        "the resolver could not decide a filter's stage", "planner/filters.rs", [Wait, ByHand];
    /// `unresolvedCalc`.
    UNRESOLVED_CALC = "unresolvedCalc", [UNRESOLVED_CALC],
        "a calculation is unresolved or invalid", "expr/mod.rs", [Ask];
    /// `unresolvedField`.
    UNRESOLVED_FIELD = "unresolvedField", [UNRESOLVED_FIELD],
        "a column instance does not resolve to a field", "planner/grain.rs", [Ask];
    /// `unresolvedFilterField`.
    UNRESOLVED_FILTER_FIELD = "unresolvedFilterField", [UNRESOLVED_FIELD],
        "a filtered field has no column instance", "planner/filters.rs", [Ask];
    /// `unresolvedInstance`.
    UNRESOLVED_INSTANCE = "unresolvedInstance", [UNRESOLVED_FIELD],
        "a grain dimension or measure has no column instance", "planner/grain.rs", [Ask];
    /// `unresolvedReference`.
    UNRESOLVED_REFERENCE = "unresolvedReference", [UNRESOLVED_FIELD],
        "a reference in a calculation does not resolve", "expr/mod.rs", [Ask];
    /// `unservedAction:<reason>`.
    UNSERVED_ACTION = "unservedAction", family = true, [OTHER_FILTER],
        "a selection of an on-select filter action on a planned target whose filter for it the \
         plan does not apply (the reason, as `rfm_ir::plan::UnservedActionReason` names it): \
         the target's module leaves every selection unserved",
        "planner/actions.rs", [Wait, ByHand];
    /// `unstagedColumn`.
    UNSTAGED_COLUMN = "unstagedColumn", [UNSTAGED_COLUMN], "a field has no staged column",
        "names.rs", [Ask];
    /// `unstagedSource:<cause>`: `tde` (an extract in the older Data Engine format, or under a
    /// temporary name), `noMetadata` (a Hyper extract the workbook holds no metadata records
    /// for), `notExtract` (no extract: a live connection or a published data source), `other`.
    /// See [`crate::names::unstaged_cause`].
    UNSTAGED_SOURCE = "unstagedSource", family = true, [UNSTAGED_SOURCE],
        "the data source has no staged table", "names.rs and planner/worksheet.rs", [Input, Wait, NotSupported, Ask];
    /// `untypedNull`.
    UNTYPED_NULL = "untypedNull", [TYPE_MISMATCH],
        "a bare NULL whose type cannot be inferred", "expr/types.rs", [Wait, ByHand];
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    #[test]
    fn registry_is_sorted_unique_and_coded() {
        for pair in REGISTRY.windows(2) {
            if let [a, b] = pair {
                assert!(a.name < b.name, "{} before {}", a.name, b.name);
            }
        }
        for entry in REGISTRY {
            assert!(!entry.codes.is_empty(), "{}", entry.name);
            assert!(!entry.name.contains(':'), "{}", entry.name);
            for code in entry.codes {
                assert!(
                    codes::CODES.iter().any(|c| &c.code == code),
                    "{} uses an unlisted code {code}",
                    entry.name
                );
            }
        }
    }

    #[test]
    fn names_resolve_exactly_or_by_family() {
        assert_eq!(lookup("contextFilter"), Some(&CONTEXT_FILTER));
        assert_eq!(lookup("function:LEFT"), Some(&FUNCTION));
        assert_eq!(lookup("function"), None);
        assert_eq!(lookup("contextFilter:x"), None);
        assert_eq!(lookup("function:DATETRUNC(dynamic part)"), Some(&FUNCTION));
        assert_eq!(lookup("dax:AGG ATTR (text)"), Some(&DAX));
    }

    #[test]
    fn raised_blockers_carry_the_entry_name_and_code() {
        let b = FUNCTION
            .member("ABS")
            .code(codes::TYPE_MISMATCH)
            .at(None, "m");
        assert_eq!(b.construct, "function:ABS");
        assert_eq!(b.code, codes::TYPE_MISMATCH);
        let b = PARAMETER.member("value").at(None, "m");
        assert_eq!(
            (b.construct.as_str(), b.code),
            ("parameter:value", codes::PARAMETER)
        );
    }

    /// Every omission, with a match that stops compiling when one is added.
    fn omissions() -> Vec<Omission> {
        use Omission as O;
        let all = vec![
            O::Mark,
            O::Layout,
            O::MeasureValues,
            O::Shelves,
            O::Channel,
            O::Scheme,
            O::ColorCombination,
            O::ReferenceLine,
            O::Sheet,
            O::FilterControl,
            O::FilterControlDomain,
            O::ParameterControl,
            O::Legend,
            O::DashboardObject,
            O::Image,
            O::Totals,
            O::MarkBudget,
            O::MapLayer,
            O::Actions,
            O::ZoneVisibility,
        ];
        for o in &all {
            match o {
                O::Mark
                | O::Layout
                | O::MeasureValues
                | O::Shelves
                | O::Channel
                | O::Scheme
                | O::ColorCombination
                | O::ReferenceLine
                | O::Sheet
                | O::FilterControl
                | O::FilterControlDomain
                | O::ParameterControl
                | O::Legend
                | O::DashboardObject
                | O::Image
                | O::Totals
                | O::MarkBudget
                | O::MapLayer
                | O::Actions
                | O::ZoneVisibility => {}
            }
        }
        all
    }

    /// The rows of `docs/user/blockers.md`'s tables, by section: `(section, name, marks)`, where
    /// the section is `blocker`, `omission` or `reach` and the marks are the bold words of the
    /// last cell. Each name must carry its anchor.
    fn page_rows() -> Vec<(&'static str, String, BTreeSet<String>)> {
        let page =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user/blockers.md");
        let text = std::fs::read_to_string(page).unwrap_or_default();
        let mut section = "";
        let mut rows = Vec::new();
        for line in text.lines() {
            if let Some(heading) = line.strip_prefix("## ") {
                section = if heading.starts_with("Planner blockers") {
                    "blocker"
                } else if heading.contains("(app omissions)") {
                    "omission"
                } else if heading.contains("(reach causes)") {
                    "reach"
                } else {
                    ""
                };
                continue;
            }
            if section.is_empty() || !line.starts_with("| <a id=") {
                continue;
            }
            let cells: Vec<&str> = line.trim_matches('|').split(" | ").collect();
            let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
                continue;
            };
            let marks: BTreeSet<String> = last
                .split("**")
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect();
            for (i, name) in first.split('`').enumerate() {
                if i % 2 == 1 {
                    let prefix = if section == "blocker" {
                        String::new()
                    } else {
                        format!("{section}-")
                    };
                    let anchor = format!("<a id=\"{prefix}{name}\"></a>`{name}`");
                    assert!(
                        first.contains(&anchor),
                        "{name} has no anchor {prefix}{name}"
                    );
                    rows.push((section, name.to_owned(), marks.clone()));
                }
            }
        }
        rows
    }

    fn marks(remedies: &[Remedy]) -> BTreeSet<String> {
        remedies.iter().map(|r| r.mark().to_owned()).collect()
    }

    #[test]
    fn multiple_tables_matches_the_bare_construct_and_its_members() {
        assert_eq!(lookup("multipleTables"), Some(&MULTIPLE_TABLES));
        assert_eq!(lookup("multipleTables:manyToMany"), Some(&MULTIPLE_TABLES));
        assert_eq!(MULTIPLE_TABLES.raise().name(), "multipleTables");
        assert_eq!(
            MULTIPLE_TABLES.member("manyToMany").name(),
            "multipleTables:manyToMany"
        );
    }

    #[test]
    fn the_user_page_and_the_registry_agree_row_by_row() {
        let rows = page_rows();
        assert!(rows.len() > REGISTRY.len(), "the page was not read");
        let mut blockers = BTreeMap::new();
        let mut omitted = BTreeMap::new();
        let mut members: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (section, name, page_marks) in rows {
            // A family's members (`family:member`) each have a row; the registry's entry for
            // the family carries the remedies of all of them.
            if let Some((family, _)) = name.split_once(':')
                && section == "blocker"
                && lookup(&name).is_some_and(|e| e.family)
            {
                members
                    .entry(family.to_owned())
                    .or_default()
                    .extend(page_marks);
                continue;
            }
            let seen = match section {
                "blocker" => blockers.insert(name.clone(), page_marks),
                "omission" => omitted.insert(name.clone(), page_marks),
                _ => None,
            };
            assert!(
                seen.is_none(),
                "{name} is listed twice in the {section} tables"
            );
        }
        // A parameter control is an app omission the planner's table names beside the
        // parameter blockers it shares a remedy with.
        let shared = blockers.remove("parameterControl");
        assert_eq!(shared.as_ref(), omitted.get("parameterControl"));
        for (family, union) in members {
            if lookup(&family).is_some_and(Construct::keeps_bare_name) {
                blockers.entry(family).or_default().extend(union);
                continue;
            }
            let seen = blockers.insert(family.clone(), union);
            assert!(seen.is_none(), "{family} has a row and member rows");
        }
        // The repair brief links each entry by its name.
        let page = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user/blockers.md"),
        )
        .unwrap_or_default();
        for entry in REGISTRY {
            let page_marks = blockers.remove(entry.name);
            assert_eq!(page_marks, Some(marks(entry.remedies)), "{}", entry.name);
            assert!(
                page.contains(&format!("<a id=\"{}\"></a>", entry.name)),
                "{} has no anchor",
                entry.name
            );
        }
        assert!(
            blockers.is_empty(),
            "on the page, not in the registry: {blockers:?}"
        );
        for omission in omissions() {
            let page_marks = omitted.remove(omission.as_str());
            assert_eq!(
                page_marks,
                Some(marks(omission_remedies(omission))),
                "{}",
                omission.as_str()
            );
        }
        assert!(
            omitted.is_empty(),
            "on the page, not an omission: {omitted:?}"
        );
    }

    #[test]
    fn support_names_files_that_exist() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in REGISTRY {
            let files: Vec<&str> = entry
                .support
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|w| w.ends_with(".rs"))
                .collect();
            assert!(!files.is_empty(), "{} names no file", entry.name);
            for file in files {
                assert!(src.join(file).is_file(), "{}: {file}", entry.name);
            }
        }
    }
}
