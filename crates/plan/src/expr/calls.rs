//! Function calls: aggregates, and one rule per scalar function the translator lowers.
//!
//! A call is lowered in this order, and each step reports its own blocker:
//!
//! 1. an unknown function (`function:NAME`) blocks; a function the tool does not reproduce by
//!    design ([`residual`]: user, pass-through, spatial and data-source-specific functions)
//!    blocks as `function:NAME` with [`codes::RESIDUAL_FUNCTION`]; a table calculation blocks;
//!    `TODAY()` and `NOW()` become the reading of the clock the plan is made under
//!    ([`Lowering::clock`]), or block as `clock:asOf` without one;
//! 2. an aggregate with one argument becomes an [`ExprNode::Aggregate`] (or an aggregate of a
//!    level-of-detail value), in aggregate mode only; one with two (`PERCENTILE`, `CORR`,
//!    `COVAR`, `COVARP`) is lowered by [`super::statistics`];
//! 3. otherwise the arguments are lowered (all of them, so that every blocker inside is
//!    reported), and the function's [`Rule`] in [`RULES`] builds the node; a function without
//!    a rule, or called with an arity its rule does not accept, blocks as `function:NAME`.
//!
//! To support a function: add one [`Rule`] (kept sorted by name), naming the entries of the
//! function table ([`crate::functions::MAPPINGS`]) whose stated null, type and edge-case
//! behaviour its output relies on, and a test with a synthetic calculation for each arity and
//! for null arguments. The emitters must already produce the nodes the rule builds. A function
//! the parser knows and no rule lowers is listed in [`UNMAPPED`] with the reason.

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::calc::{CallExpr, Expr, FunctionCategory, ResolvedFunction};
use rfm_ir::plan::{
    BinaryOperator, Branch, DateLocale, DayOfWeek, ExprNode, Literal, ScalarFunction, ScalarType,
    TypedExpr,
};
use rfm_ir::semantic::{AggregateFunction, DatePart};

use super::types::{
    DateSettings, aggregate_node, call_node, coerce, date_node, literal, retype, type_name, typed,
};
use super::{LiveEvidence, Lowered, Lowering, Mark, Mode, Scope};
use crate::blockers as b;
use crate::codes;

/// A call being lowered: the function's name as Tableau's catalog spells it, its arguments as
/// written, and the field blockers are reported against.
pub(super) struct CallSite<'e> {
    name: &'e str,
    args: &'e [Expr],
    node: Option<&'e NodeId>,
    /// The parameter log's position before the arguments were lowered.
    mark: Mark,
    /// A date part given as an expression that is a constant string in this state (P2).
    part: Option<String>,
    /// For each argument, whether it names a field whose own fiscal year start differs from
    /// the one the calculation's date settings hold.
    fiscal_apart: Vec<bool>,
}

/// How one scalar function is lowered.
pub(super) struct Rule {
    /// The function's name in Tableau's catalog (upper case).
    pub name: &'static str,
    /// The argument counts the rule accepts.
    pub arities: &'static [usize],
    /// Whether the first argument is a date-part literal the rule reads itself (it is not
    /// lowered).
    pub part_first: bool,
    /// The function-table entries ([`crate::functions::MAPPINGS`]) the lowered form relies on.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "stated for review; checked by the tests")
    )]
    pub mappings: &'static [&'static str],
    /// Builds the node from the lowered arguments (without the date part when `part_first`).
    pub lower: for<'l, 'e> fn(&mut Lowering<'l>, &CallSite<'e>, Vec<Lowered>) -> Option<Lowered>,
}

/// The scalar function rules, sorted by name.
pub(super) const RULES: &[Rule] = &[
    Rule {
        name: "ABS",
        arities: &[1],
        part_first: false,
        mappings: &["ABS"],
        lower: abs,
    },
    Rule {
        name: "ACOS",
        arities: &[1],
        part_first: false,
        mappings: &["ACOS"],
        lower: real_function,
    },
    Rule {
        name: "ASCII",
        arities: &[1],
        part_first: false,
        mappings: &["ASCII"],
        lower: text_function,
    },
    Rule {
        name: "ASIN",
        arities: &[1],
        part_first: false,
        mappings: &["ASIN"],
        lower: real_function,
    },
    Rule {
        name: "ATAN",
        arities: &[1],
        part_first: false,
        mappings: &["ATAN"],
        lower: real_function,
    },
    Rule {
        name: "ATAN2",
        arities: &[2],
        part_first: false,
        mappings: &["ATAN2"],
        lower: two_numbers,
    },
    Rule {
        name: "CEILING",
        arities: &[1],
        part_first: false,
        mappings: &["CEILING"],
        lower: integer_function,
    },
    Rule {
        name: "CHAR",
        arities: &[1],
        part_first: false,
        mappings: &["CHAR"],
        lower: text_function,
    },
    Rule {
        name: "CONTAINS",
        arities: &[2],
        part_first: false,
        mappings: &["CONTAINS"],
        lower: text_function,
    },
    Rule {
        name: "COS",
        arities: &[1],
        part_first: false,
        mappings: &["COS"],
        lower: real_function,
    },
    Rule {
        name: "COT",
        arities: &[1],
        part_first: false,
        mappings: &["COT"],
        lower: real_function,
    },
    Rule {
        name: "DATE",
        arities: &[1],
        part_first: false,
        mappings: &["DATE"],
        lower: to_date,
    },
    Rule {
        name: "DATEADD",
        arities: &[3],
        part_first: true,
        mappings: &["DATEADD", "DATEADD (date-time)"],
        lower: date_add,
    },
    Rule {
        name: "DATEDIFF",
        arities: &[3, 4],
        part_first: true,
        mappings: &["DATEDIFF"],
        lower: date_diff,
    },
    Rule {
        name: "DATENAME",
        arities: &[2, 3],
        part_first: true,
        mappings: &[
            "DATENAME (month)",
            "DATENAME (weekday)",
            "DATEPART",
            "STR",
            "WEEK",
        ],
        lower: date_name,
    },
    Rule {
        name: "DATEPARSE",
        arities: &[2],
        part_first: false,
        mappings: &["DATEPARSE"],
        lower: date_parse,
    },
    Rule {
        name: "DATEPART",
        arities: &[2, 3],
        part_first: true,
        mappings: &[
            "DATEPART",
            "ISOQUARTER",
            "ISOWEEK",
            "ISOWEEKDAY",
            "ISOYEAR",
            "WEEK",
            "WEEKDAY",
        ],
        lower: date_part_or_trunc,
    },
    Rule {
        name: "DATETIME",
        arities: &[1],
        part_first: false,
        mappings: &["DATETIME"],
        lower: to_date_time,
    },
    Rule {
        name: "DATETRUNC",
        arities: &[2, 3],
        part_first: true,
        mappings: &["DATETRUNC", "WEEK START"],
        lower: date_part_or_trunc,
    },
    Rule {
        name: "DAY",
        arities: &[1],
        part_first: false,
        mappings: &["DATEPART"],
        lower: date_part_function,
    },
    Rule {
        name: "DEGREES",
        arities: &[1],
        part_first: false,
        mappings: &["DEGREES"],
        lower: real_function,
    },
    Rule {
        name: "DIV",
        arities: &[2],
        part_first: false,
        mappings: &["DIV"],
        lower: two_numbers,
    },
    Rule {
        name: "ENDSWITH",
        arities: &[2],
        part_first: false,
        mappings: &["ENDSWITH"],
        lower: text_function,
    },
    Rule {
        name: "EXP",
        arities: &[1],
        part_first: false,
        mappings: &["EXP"],
        lower: real_function,
    },
    Rule {
        name: "FIND",
        arities: &[2, 3],
        part_first: false,
        mappings: &["FIND"],
        lower: text_function,
    },
    Rule {
        name: "FINDNTH",
        arities: &[3],
        part_first: false,
        mappings: &["FINDNTH"],
        lower: text_function,
    },
    Rule {
        name: "FLOAT",
        arities: &[1],
        part_first: false,
        mappings: &["FLOAT", "FLOAT (text)", "IF"],
        lower: to_real,
    },
    Rule {
        name: "FLOOR",
        arities: &[1],
        part_first: false,
        mappings: &["FLOOR"],
        lower: integer_function,
    },
    Rule {
        name: "IFNULL",
        arities: &[2],
        part_first: false,
        mappings: &["IFNULL"],
        lower: if_null,
    },
    Rule {
        name: "IIF",
        arities: &[3, 4],
        part_first: false,
        mappings: &["IF", "ISNULL"],
        lower: iif,
    },
    Rule {
        name: "INT",
        arities: &[1],
        part_first: false,
        mappings: &["IF", "INT", "INT (text)"],
        lower: to_integer,
    },
    Rule {
        name: "ISNULL",
        arities: &[1],
        part_first: false,
        mappings: &["ISNULL"],
        lower: is_null,
    },
    Rule {
        name: "ISOQUARTER",
        arities: &[1],
        part_first: false,
        mappings: &["ISOQUARTER"],
        lower: iso_function,
    },
    Rule {
        name: "ISOWEEK",
        arities: &[1],
        part_first: false,
        mappings: &["ISOWEEK"],
        lower: iso_function,
    },
    Rule {
        name: "ISOWEEKDAY",
        arities: &[1],
        part_first: false,
        mappings: &["ISOWEEKDAY"],
        lower: iso_function,
    },
    Rule {
        name: "ISOYEAR",
        arities: &[1],
        part_first: false,
        mappings: &["ISOYEAR"],
        lower: iso_function,
    },
    Rule {
        name: "LEFT",
        arities: &[2],
        part_first: false,
        mappings: &["LEFT"],
        lower: text_function,
    },
    Rule {
        name: "LEN",
        arities: &[1],
        part_first: false,
        mappings: &["LEN"],
        lower: text_function,
    },
    Rule {
        name: "LN",
        arities: &[1],
        part_first: false,
        mappings: &["LN"],
        lower: real_function,
    },
    Rule {
        name: "LOG",
        arities: &[1, 2],
        part_first: false,
        mappings: &["LOG"],
        lower: two_numbers,
    },
    Rule {
        name: "LOWER",
        arities: &[1],
        part_first: false,
        mappings: &["LOWER"],
        lower: text_function,
    },
    Rule {
        name: "LTRIM",
        arities: &[1],
        part_first: false,
        mappings: &["LTRIM"],
        lower: text_function,
    },
    Rule {
        name: "MAKEDATE",
        arities: &[3],
        part_first: false,
        mappings: &["MAKEDATE"],
        lower: make_date_or_time,
    },
    Rule {
        name: "MAKETIME",
        arities: &[3],
        part_first: false,
        mappings: &["MAKETIME"],
        lower: make_date_or_time,
    },
    Rule {
        name: "MAX",
        arities: &[2],
        part_first: false,
        mappings: &["MAX (two values)"],
        lower: least_greatest,
    },
    Rule {
        name: "MID",
        arities: &[2, 3],
        part_first: false,
        mappings: &["MID"],
        lower: text_function,
    },
    Rule {
        name: "MIN",
        arities: &[2],
        part_first: false,
        mappings: &["MIN (two values)"],
        lower: least_greatest,
    },
    Rule {
        name: "MONTH",
        arities: &[1],
        part_first: false,
        mappings: &["DATEPART"],
        lower: date_part_function,
    },
    Rule {
        name: "PI",
        arities: &[0],
        part_first: false,
        mappings: &["PI"],
        lower: pi,
    },
    Rule {
        name: "POWER",
        arities: &[2],
        part_first: false,
        mappings: &["POWER"],
        lower: two_numbers,
    },
    Rule {
        name: "PROPER",
        arities: &[1],
        part_first: false,
        mappings: &["PROPER"],
        lower: text_function,
    },
    Rule {
        name: "QUARTER",
        arities: &[1],
        part_first: false,
        mappings: &["DATEPART"],
        lower: date_part_function,
    },
    Rule {
        name: "RADIANS",
        arities: &[1],
        part_first: false,
        mappings: &["RADIANS"],
        lower: real_function,
    },
    Rule {
        name: "REGEXP_EXTRACT",
        arities: &[2],
        part_first: false,
        mappings: &["REGEXP_EXTRACT"],
        lower: text_function,
    },
    Rule {
        name: "REGEXP_EXTRACT_NTH",
        arities: &[3],
        part_first: false,
        mappings: &["REGEXP_EXTRACT_NTH"],
        lower: text_function,
    },
    Rule {
        name: "REGEXP_MATCH",
        arities: &[2],
        part_first: false,
        mappings: &["REGEXP_MATCH"],
        lower: text_function,
    },
    Rule {
        name: "REGEXP_REPLACE",
        arities: &[3],
        part_first: false,
        mappings: &["REGEXP_REPLACE"],
        lower: text_function,
    },
    Rule {
        name: "REPLACE",
        arities: &[3],
        part_first: false,
        mappings: &["REPLACE"],
        lower: text_function,
    },
    Rule {
        name: "RIGHT",
        arities: &[2],
        part_first: false,
        mappings: &["RIGHT"],
        lower: text_function,
    },
    Rule {
        name: "ROUND",
        arities: &[1, 2],
        part_first: false,
        mappings: &["ROUND"],
        lower: round,
    },
    Rule {
        name: "RTRIM",
        arities: &[1],
        part_first: false,
        mappings: &["RTRIM"],
        lower: text_function,
    },
    Rule {
        name: "SIGN",
        arities: &[1],
        part_first: false,
        mappings: &["SIGN"],
        lower: integer_function,
    },
    Rule {
        name: "SIN",
        arities: &[1],
        part_first: false,
        mappings: &["SIN"],
        lower: real_function,
    },
    Rule {
        name: "SPACE",
        arities: &[1],
        part_first: false,
        mappings: &["SPACE"],
        lower: text_function,
    },
    Rule {
        name: "SPLIT",
        arities: &[3],
        part_first: false,
        mappings: &["SPLIT"],
        lower: text_function,
    },
    Rule {
        name: "SQRT",
        arities: &[1],
        part_first: false,
        mappings: &["SQRT"],
        lower: real_function,
    },
    Rule {
        name: "SQUARE",
        arities: &[1],
        part_first: false,
        mappings: &["SQUARE"],
        lower: real_function,
    },
    Rule {
        name: "STARTSWITH",
        arities: &[2],
        part_first: false,
        mappings: &["STARTSWITH"],
        lower: text_function,
    },
    Rule {
        name: "STR",
        arities: &[1],
        part_first: false,
        mappings: &[
            "STR",
            "STR (date)",
            "STR (real of few places)",
            "STR (rounded real)",
            "STR (whole real)",
        ],
        lower: to_string,
    },
    Rule {
        name: "TAN",
        arities: &[1],
        part_first: false,
        mappings: &["TAN"],
        lower: real_function,
    },
    Rule {
        name: "TRIM",
        arities: &[1],
        part_first: false,
        mappings: &["TRIM"],
        lower: text_function,
    },
    Rule {
        name: "UPPER",
        arities: &[1],
        part_first: false,
        mappings: &["UPPER"],
        lower: text_function,
    },
    Rule {
        name: "WEEK",
        arities: &[1],
        part_first: false,
        mappings: &["WEEK"],
        lower: date_part_function,
    },
    Rule {
        name: "YEAR",
        arities: &[1],
        part_first: false,
        mappings: &["DATEPART"],
        lower: date_part_function,
    },
    Rule {
        name: "ZN",
        arities: &[1],
        part_first: false,
        mappings: &["IFNULL"],
        lower: zn,
    },
];

/// Functions the parser knows that are neither table calculations, residuals ([`residual`])
/// nor lowered by a rule or as an aggregate, sorted by name, with the reason.
pub const UNMAPPED: &[(&str, &str)] = &[
    (
        "ISDATE",
        "whether text reads as a date by the workbook's locale and Tableau's undocumented set \
         of accepted formats, which neither engine knows",
    ),
    (
        "MAKEDATETIME",
        "what it returns is not established (it occurs over extracts; no capture pairs its \
         arguments with its value); only the hour, minute or second of it on a shelf, with a \
         date first and a date-time second, is planned, as that part of the second argument",
    ),
];

/// Why a function is not reproduced by design, or `None` when it is not a residual.
pub fn residual(function: &ResolvedFunction) -> Option<&'static str> {
    Some(match (function.category, function.name.as_str()) {
        (FunctionCategory::User, _) => {
            "it reads the viewer's identity on Tableau Server; reproduce it with the semantic \
             model's row-level security instead"
        }
        (FunctionCategory::PassThrough, _) => {
            "it passes text to the source database or to an external script service; rewrite \
             it as a calculation or compute it as a staged column"
        }
        (FunctionCategory::Spatial, _) | (_, "COLLECT" | "HEXBINX" | "HEXBINY") => {
            "spatial values and map binning have no counterpart in the semantic model; keep \
             latitude and longitude as numbers and draw them with a map component"
        }
        (FunctionCategory::Other, _) => {
            "it exists only for some data sources (Hive, BigQuery); rewrite it with general \
             functions or compute it when staging"
        }
        _ => return None,
    })
}

/// How the planner treats a call of a function, by name and argument count, before looking at
/// the arguments: a lowered call may still block on its arguments (a part that is a parameter,
/// a pattern outside the mapped set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Support {
    /// A rule, an aggregate or the clock lowers it.
    Lowered,
    /// A table calculation, lowered by the table calculation stage, not by a rule.
    TableCalculation,
    /// Not reproduced by design; the reason.
    Residual(&'static str),
    /// Not mapped yet; the reason.
    Unmapped(&'static str),
    /// The parser knows the function but not with this many arguments.
    Arity,
    /// The parser does not know the function.
    Unknown,
}

/// How the planner treats a call with `args` arguments that the parser resolved to `function`.
/// The parser classifies a name it does not know, or an argument count no overload accepts;
/// those calls never reach this table.
#[must_use]
pub fn support(function: &ResolvedFunction, args: usize) -> Support {
    if let Some(reason) = residual(function) {
        return Support::Residual(reason);
    }
    if function.table_calculation {
        return Support::TableCalculation;
    }
    let name = function.name.as_str();
    if let Some((_, reason)) = UNMAPPED.iter().find(|(n, _)| *n == name) {
        return Support::Unmapped(reason);
    }
    let lowered = function.clock
        || (function.aggregate && args == 1 && aggregate_function(name).is_some())
        || (function.aggregate && args == 2 && super::statistics::PAIRS.contains(&name))
        || rule(name).is_some_and(|r| r.arities.contains(&args));
    if lowered {
        Support::Lowered
    } else {
        Support::Arity
    }
}

/// The rule for a function, by its catalog name.
pub(super) fn rule(name: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.name == name)
}

impl<'a> Lowering<'a> {
    pub(super) fn call(
        &mut self,
        call: &CallExpr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let Some(function) = &call.function else {
            return self.block(
                b::FUNCTION.member(call.name.to_ascii_uppercase()),
                node,
                format!("{} is not a known function", call.name),
            );
        };
        let name = function.name.as_str();
        if let Some(reason) = residual(function) {
            return self.block(
                b::FUNCTION.member(name).code(codes::RESIDUAL_FUNCTION),
                node,
                format!("{name} is not reproduced: {reason}"),
            );
        }
        if function.table_calculation && mode == Mode::TableCalc {
            return self.table_calc_call(name, &call.args, scope);
        }
        if function.table_calculation {
            return self.block(
                b::FUNCTION.member(name).code(codes::TABLE_CALC_FIELD),
                node,
                format!("{name} is a table calculation"),
            );
        }
        if function.clock {
            return self.clock(name, node);
        }
        if function.user {
            return self.block(
                b::FUNCTION.member(name).code(codes::VOLATILE),
                node,
                format!("{name} depends on the viewer"),
            );
        }
        let args = &call.args;
        if function.aggregate && args.len() == 1 {
            return self.aggregate_call(name, &args[0], scope, mode);
        }
        if function.aggregate && args.len() == 2 {
            return self.pair_aggregate_call(name, args, scope, mode);
        }
        let rule = rule(name);
        let mut lowered = Vec::new();
        let mut ok = true;
        let part_first = rule.is_some_and(|r| r.part_first);
        let part = match args.first() {
            Some(Expr::String(_)) | None => None,
            Some(first) if part_first => self.constant_part(Some(first), scope, mode),
            Some(_) => None,
        };
        let mark = self.params.mark();
        for arg in args.iter().skip(usize::from(part_first)) {
            match self.expr(arg, scope, mode) {
                Some(a) => lowered.push(a),
                None => ok = false,
            }
        }
        if !ok {
            return None;
        }
        match rule {
            Some(rule) if rule.arities.contains(&args.len()) => {
                let fiscal_apart = args
                    .iter()
                    .map(|a| self.names_field_apart(a, scope))
                    .collect();
                let site = CallSite {
                    name,
                    args,
                    node,
                    mark,
                    part,
                    fiscal_apart,
                };
                let before = self.blockers.len();
                let result = (rule.lower)(self, &site, lowered);
                if result.is_none() && self.blockers.len() == before {
                    // A rule that gives up without saying why must still block the field.
                    return self.block(
                        b::FUNCTION.member(name),
                        node,
                        format!("{name} could not be lowered"),
                    );
                }
                result
            }
            _ => {
                let reason = UNMAPPED
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map_or("", |(_, r)| *r);
                let message = if reason.is_empty() {
                    format!(
                        "{name} with {} arguments has no verified mapping",
                        args.len()
                    )
                } else {
                    format!("{name} has no verified mapping: {reason}")
                };
                self.block(b::FUNCTION.member(name), node, message)
            }
        }
    }

    /// An aggregate of one argument, in aggregate mode.
    fn aggregate_call(
        &mut self,
        name: &str,
        arg: &Expr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let Some(aggregate) = aggregate_function(name) else {
            return self.block(
                b::AGGREGATE.member(name),
                node,
                format!("{name} has no verified mapping"),
            );
        };
        self.aggregate_of(name, aggregate, arg, scope, mode)
    }

    /// `aggregate` of `arg`, in aggregate mode; `name` is the function as written.
    pub(super) fn aggregate_of(
        &mut self,
        name: &str,
        aggregate: AggregateFunction,
        arg: &Expr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        if !matches!(mode, Mode::Aggregate | Mode::TableCalc) {
            return self.block(
                b::AGGREGATE_IN_ROW_EXPRESSION
                    .raise()
                    .code(codes::UNSUPPORTED_AGGREGATE),
                node,
                format!("{name} is used where a row-level value is needed"),
            );
        }
        if let Some(value) = self.lod_argument(arg, scope) {
            return value.map(|v| {
                let aggregate = self.boolean_order(aggregate, &v);
                Lowered::typed(aggregate_node(aggregate, v))
            });
        }
        let arg = self.expr(
            arg,
            scope,
            Mode::Row {
                under_aggregate: true,
            },
        )?;
        let arg = self.settle(arg, node)?;
        if let Some(value) = self.exclude_aggregate(aggregate, &arg, node) {
            return value.map(Lowered::typed);
        }
        let aggregate = self.boolean_order(aggregate, &arg);
        Some(Lowered::typed(aggregate_node(aggregate, arg)))
    }

    /// `aggregate`, with MIN and MAX of a boolean swapped under the deviation that reverses
    /// the order of booleans.
    fn boolean_order(&self, aggregate: AggregateFunction, arg: &TypedExpr) -> AggregateFunction {
        if !self.reverse_boolean_order || arg.value_type != ScalarType::Boolean {
            return aggregate;
        }
        match aggregate {
            AggregateFunction::Min => AggregateFunction::Max,
            AggregateFunction::Max => AggregateFunction::Min,
            other => other,
        }
    }

    fn if_null(&mut self, a: Lowered, b: Lowered, node: Option<&NodeId>) -> Option<Lowered> {
        let t = match (a.untyped_null, b.untyped_null) {
            (false, false) => {
                let (at, bt) = (a.expr.value_type, b.expr.value_type);
                if at == bt {
                    at
                } else if at.is_numeric() && bt.is_numeric() {
                    ScalarType::Real
                } else {
                    return self.block(
                        b::FUNCTION.member("IFNULL").code(codes::TYPE_MISMATCH),
                        node,
                        format!("IFNULL of {at:?} and {bt:?}"),
                    );
                }
            }
            (true, false) => b.expr.value_type,
            (false, true) => a.expr.value_type,
            (true, true) => {
                return self.block(b::UNTYPED_NULL.raise(), node, "IFNULL(NULL, NULL)");
            }
        };
        let a = coerce(a, t);
        let b = coerce(b, t);
        let nullable = a.nullable && b.nullable;
        Some(Lowered::typed(call_node(
            t,
            nullable,
            ScalarFunction::IfNull,
            vec![a, b],
        )))
    }

    /// A date part or truncation of `a`, under `settings`: the data source's, with the start
    /// of week a call names.
    fn date_function(
        &mut self,
        is_part: bool,
        part: DatePart,
        settings: DateSettings,
        a: Lowered,
        node: Option<&NodeId>,
    ) -> Option<Lowered> {
        if let Some(member) = settings.blocks(part) {
            return self.block(
                b::DATE_PART.member(member),
                node,
                format!("the {part:?} date part depends on the data source's {member} setting"),
            );
        }
        let a = arg(a, ScalarType::Date);
        match date_node(is_part, part, settings, a) {
            Some(expr) => Some(Lowered::typed(expr)),
            None => self.block(
                b::FUNCTION.member(format_args!(
                    "{}({part:?})",
                    if is_part { "DATEPART" } else { "DATETRUNC" }
                )),
                node,
                "the date part does not apply to this type",
            ),
        }
    }
}

/// The argument, an untyped null taking type `t`.
fn arg(a: Lowered, t: ScalarType) -> TypedExpr {
    if a.untyped_null { retype(a, t) } else { a.expr }
}

/// A call node as a lowered value.
fn lowered(
    value_type: ScalarType,
    nullable: bool,
    function: ScalarFunction,
    args: Vec<TypedExpr>,
) -> Option<Lowered> {
    Some(Lowered::typed(call_node(
        value_type, nullable, function, args,
    )))
}

/// Blocks a call to a function with argument types no mapping states.
fn mismatch(l: &mut Lowering<'_>, site: &CallSite<'_>, args: &[TypedExpr]) -> Option<Lowered> {
    let types: Vec<&str> = args.iter().map(|a| type_name(a.value_type)).collect();
    l.block(
        b::FUNCTION.member(site.name).code(codes::TYPE_MISMATCH),
        site.node,
        format!(
            "{}({}) has no verified mapping for these types",
            site.name,
            types.join(", ")
        ),
    )
}

/// Blocks a call whose argument must be a literal of a stated kind.
fn not_literal(l: &mut Lowering<'_>, site: &CallSite<'_>, what: &str) -> Option<Lowered> {
    l.block(
        b::FUNCTION.member(format_args!("{}({what})", site.name)),
        site.node,
        format!("{} needs {what}", site.name),
    )
}

/// The value of an integer literal, possibly negated.
pub(crate) fn integer_literal(e: &TypedExpr) -> Option<i64> {
    match &e.node {
        ExprNode::Literal {
            value: Literal::Integer { value },
        } => Some(*value),
        ExprNode::Unary {
            op: rfm_ir::plan::UnaryOperator::Neg,
            operand,
        } => integer_literal(operand).and_then(i64::checked_neg),
        _ => None,
    }
}

/// The value of a text literal.
fn string_literal(e: &TypedExpr) -> Option<&str> {
    match &e.node {
        ExprNode::Literal {
            value: Literal::String { value },
        } => Some(value),
        _ => None,
    }
}

/// The number of capturing groups of a regular expression: opening parentheses that are not
/// escaped, not in a character class and not followed by `?`.
fn capturing_groups(pattern: &str) -> usize {
    let mut escaped = false;
    let mut class = false;
    let mut groups = 0;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match (escaped, class, c) {
            (true, _, _) => escaped = false,
            (false, _, '\\') => escaped = true,
            (false, false, '[') => class = true,
            (false, true, ']') => class = false,
            (false, false, '(') if chars.peek() != Some(&'?') => groups += 1,
            _ => {}
        }
    }
    groups
}

fn abs(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Real);
    if !a.value_type.is_numeric() {
        return mismatch(l, site, &[a]);
    }
    lowered(a.value_type, a.nullable, ScalarFunction::Abs, vec![a])
}

/// One-argument functions of a number with a real result. Those with a domain (SQRT, LN,
/// ACOS, ASIN, COT, EXP) are null outside it, so their result is nullable.
fn real_function(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Real);
    if !a.value_type.is_numeric() {
        return mismatch(l, site, &[a]);
    }
    let (function, domain) = match site.name {
        "ACOS" => (ScalarFunction::Acos, true),
        "ASIN" => (ScalarFunction::Asin, true),
        "ATAN" => (ScalarFunction::Atan, false),
        "COS" => (ScalarFunction::Cos, false),
        "COT" => (ScalarFunction::Cot, true),
        "DEGREES" => (ScalarFunction::Degrees, false),
        "EXP" => (ScalarFunction::Exp, true),
        "LN" => (ScalarFunction::Ln, true),
        "RADIANS" => (ScalarFunction::Radians, false),
        "SIN" => (ScalarFunction::Sin, false),
        "SQRT" => (ScalarFunction::Sqrt, true),
        "SQUARE" => (ScalarFunction::Square, false),
        _ => (ScalarFunction::Tan, false),
    };
    lowered(ScalarType::Real, a.nullable || domain, function, vec![a])
}

/// `CEILING`, `FLOOR` and `SIGN`: an integer of a number.
fn integer_function(
    l: &mut Lowering<'_>,
    site: &CallSite<'_>,
    args: Vec<Lowered>,
) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Real);
    if !a.value_type.is_numeric() {
        return mismatch(l, site, &[a]);
    }
    let function = match site.name {
        "CEILING" => ScalarFunction::Ceiling,
        "FLOOR" => ScalarFunction::Floor,
        _ => ScalarFunction::Sign,
    };
    lowered(ScalarType::Integer, a.nullable, function, vec![a])
}

/// `ATAN2(y, x)`, `DIV(a, b)` (integers), `POWER(a, b)` and `LOG(x[, base])`.
fn two_numbers(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let integers = site.name == "DIV";
    let t = if integers {
        ScalarType::Integer
    } else {
        ScalarType::Real
    };
    let args: Vec<TypedExpr> = args.into_iter().map(|a| arg(a, t)).collect();
    let ok = args.iter().all(|a| {
        if integers {
            a.value_type == ScalarType::Integer
        } else {
            a.value_type.is_numeric()
        }
    });
    if !ok {
        return mismatch(l, site, &args);
    }
    let nullable = args.iter().any(|a| a.nullable);
    match site.name {
        "ATAN2" => lowered(ScalarType::Real, nullable, ScalarFunction::Atan2, args),
        "DIV" => lowered(ScalarType::Integer, true, ScalarFunction::IntDiv, args),
        "LOG" => lowered(ScalarType::Real, true, ScalarFunction::Log, args),
        _ => lowered(ScalarType::Real, true, ScalarFunction::Power, args),
    }
}

/// `ROUND(x[, digits])` with a literal number of digits; the type is kept.
fn round(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let mut args = args.into_iter();
    let x = arg(args.next()?, ScalarType::Real);
    let digits = args.next().map(|d| arg(d, ScalarType::Integer));
    if !x.value_type.is_numeric() {
        return mismatch(l, site, &[x]);
    }
    let mut call_args = vec![x];
    if let Some(digits) = digits {
        match integer_literal(&digits) {
            Some(value) if (-15..=15).contains(&value) => call_args.push(typed(
                ScalarType::Integer,
                false,
                ExprNode::Literal {
                    value: Literal::Integer { value },
                },
            )),
            _ => return not_literal(l, site, "a literal number of digits from -15 to 15"),
        }
    }
    let (t, nullable) = (call_args[0].value_type, call_args[0].nullable);
    lowered(t, nullable, ScalarFunction::Round, call_args)
}

fn pi(_: &mut Lowering<'_>, _: &CallSite<'_>, _: Vec<Lowered>) -> Option<Lowered> {
    lowered(ScalarType::Real, false, ScalarFunction::Pi, Vec::new())
}

/// `MIN(a, b)` and `MAX(a, b)` of numbers or of dates of one type; null when either is null.
/// Text is refused: its order follows the column's collation.
fn least_greatest(
    l: &mut Lowering<'_>,
    site: &CallSite<'_>,
    args: Vec<Lowered>,
) -> Option<Lowered> {
    let [a, b] = take::<2>(args)?;
    let t = match (a.untyped_null, b.untyped_null) {
        (true, true) => return l.block(b::UNTYPED_NULL.raise(), site.node, "both are NULL"),
        (true, false) => b.expr.value_type,
        (false, true) => a.expr.value_type,
        (false, false) => {
            let (at, bt) = (a.expr.value_type, b.expr.value_type);
            if at.is_numeric() && bt.is_numeric() && at != bt {
                ScalarType::Real
            } else {
                at
            }
        }
    };
    let (a, b) = (coerce(a, t), coerce(b, t));
    let ok = a.value_type == b.value_type
        && (t.is_numeric() || matches!(t, ScalarType::Date | ScalarType::DateTime));
    if !ok {
        return mismatch(l, site, &[a, b]);
    }
    let function = if site.name == "MIN" {
        ScalarFunction::Least
    } else {
        ScalarFunction::Greatest
    };
    let nullable = a.nullable || b.nullable;
    lowered(t, nullable, function, vec![a, b])
}

/// The string functions: each takes text and integers in a fixed order; some arguments must
/// be literals. The `REGEXP_` functions assume ICU's regular expressions, as Tableau documents
/// for its extracts, and are planned only on a data source Tableau reads from a Hyper file
/// (`REGEXP_MATCH(live)` and its siblings).
#[allow(clippy::too_many_lines, reason = "one signature per function")]
fn text_function(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    use ScalarType::{Boolean as B, Integer as I, String as S};
    let (function, params, result): (ScalarFunction, &[ScalarType], ScalarType) = match site.name {
        "ASCII" => (ScalarFunction::Ascii, &[S], I),
        "CHAR" => (ScalarFunction::Char, &[I], S),
        "CONTAINS" => (ScalarFunction::Contains, &[S, S], B),
        "ENDSWITH" => (ScalarFunction::EndsWith, &[S, S], B),
        "FIND" => (ScalarFunction::Find, &[S, S, I], I),
        "FINDNTH" => (ScalarFunction::FindNth, &[S, S, I], I),
        "LEFT" => (ScalarFunction::Left, &[S, I], S),
        "LEN" => (ScalarFunction::Len, &[S], I),
        "LOWER" => (ScalarFunction::Lower, &[S], S),
        "LTRIM" => (ScalarFunction::LTrim, &[S], S),
        "MID" => (ScalarFunction::Mid, &[S, I, I], S),
        "PROPER" => (ScalarFunction::Proper, &[S], S),
        "REGEXP_EXTRACT" => (ScalarFunction::RegexpExtract, &[S, S], S),
        "REGEXP_EXTRACT_NTH" => (ScalarFunction::RegexpExtractNth, &[S, S, I], S),
        "REGEXP_MATCH" => (ScalarFunction::RegexpMatch, &[S, S], B),
        "REGEXP_REPLACE" => (ScalarFunction::RegexpReplace, &[S, S, S], S),
        "REPLACE" => (ScalarFunction::Replace, &[S, S, S], S),
        "RIGHT" => (ScalarFunction::Right, &[S, I], S),
        "RTRIM" => (ScalarFunction::RTrim, &[S], S),
        "SPACE" => (ScalarFunction::Space, &[I], S),
        "SPLIT" => (ScalarFunction::Split, &[S, S, I], S),
        "STARTSWITH" => (ScalarFunction::StartsWith, &[S, S], B),
        "TRIM" => (ScalarFunction::Trim, &[S], S),
        _ => (ScalarFunction::Upper, &[S], S),
    };
    let args: Vec<TypedExpr> = args
        .into_iter()
        .zip(params)
        .map(|(a, t)| arg(a, *t))
        .collect();
    if args.iter().zip(params).any(|(a, t)| a.value_type != *t) {
        return mismatch(l, site, &args);
    }
    let mut nullable = args.iter().any(|a| a.nullable);
    match function {
        ScalarFunction::Find => {
            if let Some(start) = args.get(2)
                && !integer_literal(start).is_some_and(|v| v >= 1)
            {
                return not_literal(l, site, "a literal start of 1 or more");
            }
        }
        // A start before the first character is null in Tableau.
        ScalarFunction::Mid => {
            nullable |= !args
                .get(1)
                .and_then(integer_literal)
                .is_some_and(|v| v >= 1);
        }
        ScalarFunction::Split => {
            if !args
                .get(2)
                .and_then(integer_literal)
                .is_some_and(|v| v != 0)
            {
                return not_literal(l, site, "a literal, non-zero part number");
            }
        }
        ScalarFunction::RegexpMatch
        | ScalarFunction::RegexpExtract
        | ScalarFunction::RegexpReplace => match args.get(1).and_then(string_literal) {
            None => return not_literal(l, site, "a literal pattern"),
            Some(p) if function == ScalarFunction::RegexpExtract && capturing_groups(p) == 0 => {
                return not_literal(l, site, "a pattern with a capturing group");
            }
            Some(_) => nullable |= function == ScalarFunction::RegexpExtract,
        },
        ScalarFunction::RegexpExtractNth => {
            let Some(p) = args.get(1).and_then(string_literal) else {
                return not_literal(l, site, "a literal pattern");
            };
            let groups = i64::try_from(capturing_groups(p)).unwrap_or(i64::MAX);
            if !args
                .get(2)
                .and_then(integer_literal)
                .is_some_and(|n| (1..=groups).contains(&n))
            {
                // Index 0 is documented as "the entire string", which is ambiguous.
                return not_literal(l, site, "a literal group from 1 to the pattern's groups");
            }
            nullable = true;
        }
        ScalarFunction::FindNth => {
            if !args
                .get(2)
                .and_then(integer_literal)
                .is_some_and(|n| (1..=MAX_OCCURRENCE).contains(&n))
            {
                return not_literal(l, site, "a literal occurrence from 1 to 1000");
            }
        }
        ScalarFunction::Ascii | ScalarFunction::Char => nullable = true,
        _ => {}
    }
    let regexp = matches!(
        function,
        ScalarFunction::RegexpMatch
            | ScalarFunction::RegexpExtract
            | ScalarFunction::RegexpExtractNth
            | ScalarFunction::RegexpReplace
    );
    if regexp && !l.binding.reads_hyper_file {
        return l.off_hyper(
            &format!("{}(live)", site.name),
            site.node,
            site.name,
            LiveEvidence::IcuDocumented,
        );
    }
    lowered(result, nullable, function, args)
}

/// The largest occurrence `FINDNTH` is planned for: its Spark form searches once per occurrence.
const MAX_OCCURRENCE: i64 = 1000;

/// `STR(x)`: integers, text, a real rounded by `ROUND` to 0 or 1 digits, which is planned as
/// `Str(x, digits)`, a real whole by construction or by the staged copy's statistics
/// (`STR (whole real)`), a real column of at most four decimal places by its statistics
/// (`StrPlaces`), and a date column in a workbook of the locale en_US (`STR (date)`). Tableau's
/// text for other reals, for a constant or computed date and for a date-time is not established.
/// A real or a date is planned only on a data source Tableau reads from a Hyper file, whose text
/// these mappings follow; elsewhere it blocks (`STR(real, live)`, `STR(date, live)`).
fn to_string(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::String);
    match a.value_type {
        ScalarType::String => Some(Lowered::typed(a)),
        ScalarType::Integer => {
            let nullable = a.nullable;
            lowered(ScalarType::String, nullable, ScalarFunction::Str, vec![a])
        }
        ScalarType::Real if is_round_call(&a) => match rounded_digits(&a) {
            Some(0 | 1) if !l.binding.reads_hyper_file => l.off_hyper(
                "STR(real, live)",
                site.node,
                "STR of a real",
                LiveEvidence::HyperObserved,
            ),
            Some(digits @ (0 | 1)) => {
                let nullable = a.nullable;
                let digits = typed(
                    ScalarType::Integer,
                    false,
                    ExprNode::Literal {
                        value: Literal::Integer { value: digits },
                    },
                );
                lowered(
                    ScalarType::String,
                    nullable,
                    ScalarFunction::Str,
                    vec![a, digits],
                )
            }
            // Whether Tableau keeps trailing zeros past the first digit is not observed.
            _ => not_literal(l, site, "a real rounded to 0 or 1 digits"),
        },
        ScalarType::Real => {
            let mut relied = BTreeSet::new();
            if whole_valued(&a, &mut relied) {
                if !l.binding.reads_hyper_file {
                    return l.off_hyper(
                        "STR(real, live)",
                        site.node,
                        "STR of a real",
                        LiveEvidence::HyperObserved,
                    );
                }
                // Another value of a real parameter may be fractional, which this plan does
                // not serve: the module serves the saved state alone and names the others.
                l.record_opaque(relied);
                let nullable = a.nullable;
                return lowered(ScalarType::String, nullable, ScalarFunction::Str, vec![a]);
            }
            let ExprNode::Source { column } = &a.node else {
                return l.block(
                    b::FUNCTION.member("STR(real)"),
                    site.node,
                    "STR of a real that is neither a column, rounded to 0 or 1 digits, nor whole \
                     by its form: Tableau writes the shortest decimal of the double, which \
                     neither engine writes for every double",
                );
            };
            match column_places(l, column) {
                Places::Known(_) if !l.binding.reads_hyper_file => l.off_hyper(
                    "STR(real, live)",
                    site.node,
                    "STR of a real",
                    LiveEvidence::HyperObserved,
                ),
                Places::Known(0) => {
                    let nullable = a.nullable;
                    lowered(ScalarType::String, nullable, ScalarFunction::Str, vec![a])
                }
                Places::Known(places) => {
                    let nullable = a.nullable;
                    lowered(
                        ScalarType::String,
                        nullable,
                        ScalarFunction::StrPlaces { places },
                        vec![a],
                    )
                }
                Places::Many(count) => l.block(
                    b::FUNCTION.member("STR(real)"),
                    site.node,
                    format!(
                        "STR of the real column {column}, which holds {count} values with more \
                         than {MAX_STR_PLACES} decimal places or too many digits: Tableau writes \
                         the shortest decimal of the double, which neither engine writes for \
                         every double"
                    ),
                ),
                Places::Unknown(Some(command)) => l.block(
                    b::STATISTICS.member("missing"),
                    site.node,
                    format!(
                        "how many decimal places the real column {column} holds, which STR \
                         writes, is not known: the staged copy's statistics do not count them \
                         (run `{command}`)"
                    ),
                ),
                Places::NotDouble(delta_type) => l.block(
                    b::FUNCTION.member("STR(real)"),
                    site.node,
                    format!(
                        "STR of the real column {column}, staged as {delta_type}: its decimal \
                         places are counted for doubles alone"
                    ),
                ),
                Places::Unknown(None) => l.block(
                    b::FUNCTION.member("STR(real)"),
                    site.node,
                    format!(
                        "STR of the real column {column}: without the staged copy's statistics \
                         nothing says how many decimal places its values have"
                    ),
                ),
            }
        }
        ScalarType::Date => {
            match date_kind(&a) {
                DateKind::Column => {}
                DateKind::Constant => {
                    return l.block(
                        b::FUNCTION.member("STR(constant date)"),
                        site.node,
                        "STR of a constant date (TODAY() or a literal): Tableau computes it \
                         before the query and writes it in a format that is not its extract \
                         engine's (\"12/16/2026\" in one capture) and whose rule is not \
                         established",
                    );
                }
                DateKind::Computed => {
                    return l.block(
                        b::FUNCTION.member("STR(computed date)"),
                        site.node,
                        "STR of a date Tableau computes: Tableau may type it a date-time, \
                         whose text is not observed",
                    );
                }
            }
            if !l.binding.reads_hyper_file {
                return l.off_hyper(
                    "STR(date, live)",
                    site.node,
                    "STR of a date",
                    LiveEvidence::HyperObserved,
                );
            }
            if crate::dateparse::locale(l.model.locale.as_deref()) != Some(DateLocale::EnUs) {
                return l.block(
                    b::FUNCTION.member("STR(date, locale)"),
                    site.node,
                    format!(
                        "STR writes a date in this workbook's locale ({}), whose text was not \
                         observed",
                        l.model.locale.as_deref().unwrap_or_default()
                    ),
                );
            }
            let nullable = a.nullable;
            lowered(ScalarType::String, nullable, ScalarFunction::Str, vec![a])
        }
        ScalarType::DateTime => l.block(
            b::FUNCTION.member("STR(datetime)"),
            site.node,
            "STR of a date-time: Tableau's text for one is not observed",
        ),
        _ => mismatch(l, site, &[a]),
    }
}

/// The most decimal places the statistics count for a real column (`offScaleCounts`).
pub(crate) const MAX_STR_PLACES: u8 = 4;

/// What the staged copy's statistics say of a real column's decimal places.
enum Places {
    /// Every value has at most this many places, and at most 15 minus them digits before
    /// the point.
    Known(u8),
    /// This many values have more than [`MAX_STR_PLACES`] places or too many digits.
    Many(u64),
    /// Not counted; the command that counts them, on a live run.
    Unknown(Option<String>),
    /// Staged as this type, not a double: the statistics count doubles alone, and a 32-bit
    /// float or a decimal has its own text in Spark.
    NotDouble(String),
}

/// The fewest decimal places that hold every value of the staged column `column` (its delta
/// name), by each staged copy of it the binding names.
fn column_places(l: &Lowering<'_>, column: &str) -> Places {
    let mut fields = l
        .binding
        .fields
        .values()
        .filter(|f| f.delta_name == column)
        .peekable();
    if fields.peek().is_none() {
        return Places::Unknown(None);
    }
    let mut most = 0;
    for f in fields {
        if !f.delta_type.trim().eq_ignore_ascii_case("double") {
            return Places::NotDouble(f.delta_type.clone());
        }
        let Some(counts) = &f.off_scale_counts else {
            return Places::Unknown(l.binding.statistics_command.clone());
        };
        match counts.iter().position(|c| *c == 0) {
            Some(places) => most = most.max(places),
            None => return Places::Many(counts.last().copied().unwrap_or_default()),
        }
    }
    Places::Known(u8::try_from(most).unwrap_or(u8::MAX))
}

/// What a date `STR` writes is: its text is observed only for a date column, which Tableau's
/// extract engine writes as yyyy-MM-dd.
enum DateKind {
    /// A staged date column.
    Column,
    /// `TODAY()` or a date literal, which Tableau computes before the query and formats
    /// itself.
    Constant,
    /// Any other date, which Tableau may type a date-time.
    Computed,
}

fn date_kind(e: &TypedExpr) -> DateKind {
    match &e.node {
        ExprNode::Source { .. } => DateKind::Column,
        ExprNode::Literal { .. } => DateKind::Constant,
        ExprNode::Parameter { parameter, .. } if parameter == &super::params::clock_id("TODAY") => {
            DateKind::Constant
        }
        _ => DateKind::Computed,
    }
}

/// Whether a real holds a whole number in the state planned, by construction: integers, whole
/// literals and parameter values, `ROUND` to 0 digits or fewer, `FLOAT` of an integer, and sums,
/// differences, products and negations of these. Adds to `relied` each real parameter whose
/// value in this state it relies on, since another state may give it a fractional value.
fn whole_valued(e: &TypedExpr, relied: &mut BTreeSet<NodeId>) -> bool {
    let whole = |value: &Literal| match value {
        Literal::Integer { .. } | Literal::Null => true,
        Literal::Real { value } => value
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && v.fract() == 0.0),
        _ => false,
    };
    match e.value_type {
        ScalarType::Integer => true,
        ScalarType::Real => match &e.node {
            ExprNode::Literal { value } => whole(value),
            ExprNode::Parameter { parameter, value } => {
                relied.insert(parameter.clone());
                whole(value)
            }
            ExprNode::Binary {
                op: BinaryOperator::Add | BinaryOperator::Sub | BinaryOperator::Mul,
                left,
                right,
            } => whole_valued(left, relied) && whole_valued(right, relied),
            ExprNode::Unary {
                op: rfm_ir::plan::UnaryOperator::Neg,
                operand,
            } => whole_valued(operand, relied),
            // Every result whole or null: a condition only chooses among them.
            ExprNode::If {
                branches,
                otherwise,
            } => {
                let mut whole = branches.iter().all(|b| whole_valued(&b.then, relied));
                if let Some(otherwise) = otherwise {
                    whole = whole && whole_valued(otherwise, relied);
                }
                whole
            }
            ExprNode::Call {
                function: ScalarFunction::ToReal,
                args,
            } => matches!(args.as_slice(), [x] if x.value_type == ScalarType::Integer),
            _ => rounded_digits(e).is_some_and(|d| d <= 0),
        },
        _ => false,
    }
}

fn is_round_call(e: &TypedExpr) -> bool {
    matches!(
        &e.node,
        ExprNode::Call {
            function: ScalarFunction::Round,
            ..
        }
    )
}

/// The digits of a `ROUND` call: 0 when it has none.
pub(super) fn rounded_digits(e: &TypedExpr) -> Option<i64> {
    match &e.node {
        ExprNode::Call {
            function: ScalarFunction::Round,
            args,
        } => match args.as_slice() {
            [_] => Some(0),
            [_, digits] => integer_literal(digits),
            _ => None,
        },
        _ => None,
    }
}

/// `DATEPARSE(pattern, s)`: a literal pattern read as Hyper reads it ([`crate::dateparse`]);
/// every other pattern blocks by the name of what it holds, and a pattern with names or `am`
/// and `pm` by `locale` when the workbook's locale is not one whose names were measured. It is
/// planned only on a data source Tableau reads from a Hyper file (`DATEPARSE(live)`).
fn date_parse(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let args: Vec<TypedExpr> = args
        .into_iter()
        .map(|a| arg(a, ScalarType::String))
        .collect();
    if args.iter().any(|a| a.value_type != ScalarType::String) {
        return mismatch(l, site, &args);
    }
    let Some(pattern) = args.first().and_then(string_literal) else {
        return not_literal(l, site, "a literal pattern");
    };
    let reader = match crate::dateparse::reader(pattern) {
        Ok(reader) => reader,
        Err(what) => {
            return l.block(
                b::FUNCTION.member(format_args!("DATEPARSE({what})")),
                site.node,
                format!("DATEPARSE has no mapping for this pattern ({what})"),
            );
        }
    };
    let locale = if reader.names() {
        let Some(locale) = crate::dateparse::locale(l.model.locale.as_deref()) else {
            return l.block(
                b::FUNCTION.member("DATEPARSE(locale)"),
                site.node,
                format!(
                    "DATEPARSE reads names in this workbook's locale ({}), whose names were not \
                     measured",
                    l.model.locale.as_deref().unwrap_or_default()
                ),
            );
        };
        locale
    } else {
        DateLocale::EnUs
    };
    if !l.binding.reads_hyper_file {
        return l.off_hyper(
            "DATEPARSE(live)",
            site.node,
            "DATEPARSE",
            LiveEvidence::HyperObserved,
        );
    }
    lowered(
        ScalarType::DateTime,
        true,
        ScalarFunction::DateParse { locale },
        args,
    )
}

/// `MAKEDATE(y, m, d)` and `MAKETIME(h, m, s)`: integers only; null out of range.
fn make_date_or_time(
    l: &mut Lowering<'_>,
    site: &CallSite<'_>,
    args: Vec<Lowered>,
) -> Option<Lowered> {
    let args: Vec<TypedExpr> = args
        .into_iter()
        .map(|a| arg(a, ScalarType::Integer))
        .collect();
    if args.iter().any(|a| a.value_type != ScalarType::Integer) {
        return mismatch(l, site, &args);
    }
    let (function, t) = if site.name == "MAKEDATE" {
        (ScalarFunction::MakeDate, ScalarType::Date)
    } else {
        (ScalarFunction::MakeTime, ScalarType::DateTime)
    };
    lowered(t, true, function, args)
}

/// `IF b THEN one ELSE zero END` for a boolean, null when `b` is null.
fn from_boolean(b: TypedExpr, t: ScalarType, one: Literal, zero: Literal) -> Lowered {
    let nullable = b.nullable;
    let not_b = typed(
        ScalarType::Boolean,
        nullable,
        ExprNode::Unary {
            op: rfm_ir::plan::UnaryOperator::Not,
            operand: Box::new(b.clone()),
        },
    );
    let value = |v: Literal| typed(t, false, ExprNode::Literal { value: v });
    Lowered::typed(typed(
        t,
        nullable,
        ExprNode::If {
            branches: vec![
                Branch {
                    when: b,
                    then: value(one),
                },
                Branch {
                    when: not_b,
                    then: value(zero),
                },
            ],
            otherwise: None,
        },
    ))
}

/// `INT(x)`: a real truncated toward zero, a boolean as 1 or 0, and text read as a numeral as
/// Hyper reads it, only on a data source Tableau reads from a Hyper file (`INT(text, live)`).
fn to_integer(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Integer);
    match a.value_type {
        ScalarType::Integer => Some(Lowered::typed(a)),
        ScalarType::Real => {
            let nullable = a.nullable;
            lowered(
                ScalarType::Integer,
                nullable,
                ScalarFunction::ToInteger,
                vec![a],
            )
        }
        ScalarType::Boolean => Some(from_boolean(
            a,
            ScalarType::Integer,
            Literal::Integer { value: 1 },
            Literal::Integer { value: 0 },
        )),
        ScalarType::String if !l.binding.reads_hyper_file => l.off_hyper(
            "INT(text, live)",
            site.node,
            "INT of text",
            LiveEvidence::HyperObserved,
        ),
        // Text that is not a numeral is null, so the result can be null whatever `a` is.
        ScalarType::String => lowered(
            ScalarType::Integer,
            true,
            ScalarFunction::ToInteger,
            vec![a],
        ),
        _ => mismatch(l, site, &[a]),
    }
}

/// `FLOAT(x)`: an integer as a real, a boolean as 1.0 or 0.0, and text read as a numeral as
/// `INT` of text reads it, only on a data source Tableau reads from a Hyper file
/// (`FLOAT(text, live)`).
fn to_real(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Real);
    match a.value_type {
        ScalarType::Real => Some(Lowered::typed(a)),
        ScalarType::Integer => {
            let nullable = a.nullable;
            lowered(ScalarType::Real, nullable, ScalarFunction::ToReal, vec![a])
        }
        ScalarType::Boolean => Some(from_boolean(
            a,
            ScalarType::Real,
            Literal::Real {
                value: "1".to_owned(),
            },
            Literal::Real {
                value: "0".to_owned(),
            },
        )),
        ScalarType::String if !l.binding.reads_hyper_file => l.off_hyper(
            "FLOAT(text, live)",
            site.node,
            "FLOAT of text",
            LiveEvidence::HyperAssumed,
        ),
        // Text that is not a numeral is null, so the result can be null whatever `a` is.
        ScalarType::String => lowered(ScalarType::Real, true, ScalarFunction::ToReal, vec![a]),
        _ => mismatch(l, site, &[a]),
    }
}

/// `DATE(x)`: the date of a date-time; a date is kept.
fn to_date(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Date);
    match a.value_type {
        ScalarType::Date => Some(Lowered::typed(a)),
        ScalarType::DateTime => {
            let nullable = a.nullable;
            lowered(ScalarType::Date, nullable, ScalarFunction::ToDate, vec![a])
        }
        _ => mismatch(l, site, &[a]),
    }
}

/// `DATETIME(x)`: a date at midnight; a date-time is kept.
fn to_date_time(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::DateTime);
    match a.value_type {
        ScalarType::DateTime => Some(Lowered::typed(a)),
        ScalarType::Date => {
            let nullable = a.nullable;
            lowered(
                ScalarType::DateTime,
                nullable,
                ScalarFunction::ToDateTime,
                vec![a],
            )
        }
        _ => mismatch(l, site, &[a]),
    }
}

fn is_null(_: &mut Lowering<'_>, _: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Real);
    lowered(ScalarType::Boolean, false, ScalarFunction::IsNull, vec![a])
}

fn if_null(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a, b] = take::<2>(args)?;
    l.if_null(a, b, site.node)
}

fn zn(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let zero = literal(ScalarType::Integer, Literal::Integer { value: 0 });
    if !a.untyped_null && !a.expr.value_type.is_numeric() {
        return mismatch(l, site, &[a.expr]);
    }
    l.if_null(a, zero, site.node)
}

/// `IIF(c, t, e[, u])`: `t` when `c` is true, `u` (null by default) when `c` is null, else `e`.
fn iif(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let mut it = args.into_iter();
    let (Some(c), Some(t), Some(e)) = (it.next(), it.next(), it.next()) else {
        return None;
    };
    let unknown = it.next();
    let cond = arg(c, ScalarType::Boolean);
    let is_null = Lowered::typed(call_node(
        ScalarType::Boolean,
        false,
        ScalarFunction::IsNull,
        vec![cond.clone()],
    ));
    let unknown = unknown.unwrap_or_else(|| Lowered {
        expr: typed(
            ScalarType::Real,
            true,
            ExprNode::Literal {
                value: Literal::Null,
            },
        ),
        untyped_null: true,
    });
    let chosen = [t.clone(), e.clone(), unknown.clone()];
    let full = l.conditional(
        vec![(Lowered::typed(cond.clone()), t), (is_null, unknown)],
        Some(e),
        site.node,
    )?;
    let typed_as = full.expr.value_type;
    Some(
        l.iif_in_state(site.mark, &cond, chosen, typed_as)
            .unwrap_or(full),
    )
}

/// `YEAR(d)`, `QUARTER(d)`, `MONTH(d)`, `DAY(d)`, `WEEK(d)`: `DATEPART` of that part, under the
/// data source's date settings, except that `WEEK(d)` counts weeks from Sunday whatever start
/// of week the data source saves (observed: `docs/spikes/functions.md`, "Weeks and weekdays").
fn date_part_function(
    l: &mut Lowering<'_>,
    site: &CallSite<'_>,
    args: Vec<Lowered>,
) -> Option<Lowered> {
    let part = match site.name {
        "YEAR" => DatePart::Year,
        "QUARTER" => DatePart::Quarter,
        "MONTH" => DatePart::Month,
        "WEEK" => DatePart::Week,
        _ => DatePart::Day,
    };
    let [a] = take::<1>(args)?;
    let mut settings = fiscal_settings(site, l.dates, &[0]);
    if part == DatePart::Week {
        settings.week_start = Some(DayOfWeek::Sunday);
    }
    l.date_function(true, part, settings, a, site.node)
}

/// `ISOWEEK(d)`, `ISOWEEKDAY(d)`, `ISOYEAR(d)`, `ISOQUARTER(d)`: independent of the data
/// source's settings.
fn iso_function(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let [a] = take::<1>(args)?;
    let a = arg(a, ScalarType::Date);
    if !a.value_type.is_temporal() {
        return mismatch(l, site, &[a]);
    }
    let function = match site.name {
        "ISOQUARTER" => ScalarFunction::IsoQuarter,
        "ISOWEEK" => ScalarFunction::IsoWeek,
        "ISOWEEKDAY" => ScalarFunction::IsoWeekday,
        _ => ScalarFunction::IsoYear,
    };
    let nullable = a.nullable;
    lowered(ScalarType::Integer, nullable, function, vec![a])
}

/// A date part as `DATEPART`, `DATETRUNC`, `DATENAME`, `DATEDIFF` and `DATEADD` name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartName {
    Part(DatePart),
    IsoWeek,
    IsoWeekday,
    IsoYear,
    IsoQuarter,
    /// A part no rule maps (`dayofyear`, anything else).
    Other,
}

/// The date part names Tableau accepts.
const KNOWN_PARTS: &[&str] = &[
    "year",
    "quarter",
    "month",
    "dayofyear",
    "day",
    "weekday",
    "week",
    "iso-year",
    "iso-quarter",
    "iso-week",
    "iso-weekday",
    "hour",
    "minute",
    "second",
];

/// The date part of a call: its literal, or the value in this state of the parameter that
/// supplies it. A blocker when it is neither, or when the parameter's value is not a date part.
fn part_name(l: &mut Lowering<'_>, site: &CallSite<'_>) -> Option<(PartName, String)> {
    let text = match (site.args.first(), &site.part) {
        (Some(Expr::String(s)), _) => s.value.to_ascii_lowercase(),
        (_, Some(part)) => {
            let part = part.to_ascii_lowercase();
            if !KNOWN_PARTS.contains(&part.as_str()) {
                // The value is untrusted text; it is not put in the blocker's name.
                let _ = l.block(
                    b::FUNCTION.member(format_args!("{}(dynamic part)", site.name)),
                    site.node,
                    "the parameter's value in this state is not a date part",
                );
                return None;
            }
            part
        }
        _ => {
            let _ = l.block(
                b::FUNCTION.member(format_args!("{}(dynamic part)", site.name)),
                site.node,
                "the date part is not a literal",
            );
            return None;
        }
    };
    let part = match text.as_str() {
        "year" => PartName::Part(DatePart::Year),
        "quarter" => PartName::Part(DatePart::Quarter),
        "month" => PartName::Part(DatePart::Month),
        "week" => PartName::Part(DatePart::Week),
        "weekday" => PartName::Part(DatePart::Weekday),
        "day" => PartName::Part(DatePart::Day),
        "hour" => PartName::Part(DatePart::Hour),
        "minute" => PartName::Part(DatePart::Minute),
        "second" => PartName::Part(DatePart::Second),
        "iso-week" => PartName::IsoWeek,
        "iso-weekday" => PartName::IsoWeekday,
        "iso-year" => PartName::IsoYear,
        "iso-quarter" => PartName::IsoQuarter,
        _ => PartName::Other,
    };
    Some((part, text))
}

/// `settings` for a date part of the call's arguments `dates`: a field's own fiscal year start
/// leaves the part undecided only when an argument names that field. A date part of any other
/// value (another field, or an expression such as `DATEADD` of the field) reads the data
/// source's start (stated: `docs/spikes/functions.md`, "Fiscal calendars").
fn fiscal_settings(
    site: &CallSite<'_>,
    mut settings: DateSettings,
    dates: &[usize],
) -> DateSettings {
    settings.fiscal_per_field = dates
        .iter()
        .any(|&i| site.fiscal_apart.get(i).copied().unwrap_or(false));
    settings
}

/// The date settings of a call: the data source's, with the start of week the call names in
/// its argument `index` (a literal day name), if any, and the fiscal year start undecided when
/// an argument in `dates` names a field that sets its own ([`fiscal_settings`]).
fn call_settings(
    l: &mut Lowering<'_>,
    site: &CallSite<'_>,
    index: usize,
    dates: &[usize],
) -> Option<DateSettings> {
    let mut settings = fiscal_settings(site, l.dates, dates);
    match site.args.get(index) {
        None => {}
        Some(Expr::String(s)) => match DayOfWeek::from_name(&s.value) {
            Some(day) => settings.week_start = Some(day),
            None => {
                let _ = l.block(
                    b::DATE_PART.member("StartOfWeek"),
                    site.node,
                    format!("'{}' is not a day of the week", s.value),
                );
                return None;
            }
        },
        Some(_) => {
            let _ = l.block(
                b::FUNCTION.member(format_args!("{}(dynamic start of week)", site.name)),
                site.node,
                "the start of the week is not a literal",
            );
            return None;
        }
    }
    Some(settings)
}

/// Blocks a date part no rule maps for the function.
fn unmapped_part(l: &mut Lowering<'_>, site: &CallSite<'_>, text: &str) -> Option<Lowered> {
    if text == "iso-quarter" {
        return l.block(
            b::DATE_PART.member("IsoQuarter"),
            site.node,
            "the start of an ISO quarter has no stated mapping",
        );
    }
    l.block(
        b::FUNCTION.member(format_args!("{}({text})", site.name)),
        site.node,
        format!(
            "date part '{text}' has no verified mapping in {}",
            site.name
        ),
    )
}

/// `DATEPART(part, d[, start of week])` and `DATETRUNC(part, d[, start of week])` with a literal
/// part and start of week.
fn date_part_or_trunc(
    l: &mut Lowering<'_>,
    site: &CallSite<'_>,
    args: Vec<Lowered>,
) -> Option<Lowered> {
    let is_part = site.name == "DATEPART";
    let (part, text) = part_name(l, site)?;
    let settings = call_settings(l, site, 2, &[1])?;
    let a = args.into_iter().next()?;
    let iso = |l: &mut Lowering<'_>, function: ScalarFunction, a: Lowered| {
        let a = arg(a, ScalarType::Date);
        if !a.value_type.is_temporal() {
            return mismatch(l, site, &[a]);
        }
        let nullable = a.nullable;
        lowered(ScalarType::Integer, nullable, function, vec![a])
    };
    match (part, is_part) {
        // Tableau numbers weekdays from Sunday whatever the data source's start of week; what
        // a start named in the call does to the number is not observed, and no census workbook
        // names one other than Sunday.
        (PartName::Part(DatePart::Weekday), true)
            if site.args.len() > 2 && settings.week_start != Some(DayOfWeek::Sunday) =>
        {
            l.block(
                b::DATE_PART.member("WeekdayStartArgument"),
                site.node,
                "DATEPART('weekday') with a start of week other than Sunday in the call has no \
                 observed numbering",
            )
        }
        (PartName::Part(part), _) => l.date_function(is_part, part, settings, a, site.node),
        (PartName::IsoWeek, true) => iso(l, ScalarFunction::IsoWeek, a),
        (PartName::IsoWeekday, true) => iso(l, ScalarFunction::IsoWeekday, a),
        (PartName::IsoYear, true) => iso(l, ScalarFunction::IsoYear, a),
        (PartName::IsoQuarter, true) => iso(l, ScalarFunction::IsoQuarter, a),
        // ISO weeks start on Monday whatever the data source says.
        (PartName::IsoWeek, false) => {
            let monday = DateSettings {
                week_start: Some(DayOfWeek::Monday),
                ..DateSettings::DEFAULT
            };
            l.date_function(false, DatePart::Week, monday, a, site.node)
        }
        (PartName::Other, true) if text == "dayofyear" => day_of_year(l, site, a),
        _ => unmapped_part(l, site, &text),
    }
}

/// `DATEPART('dayofyear', d)`: `DATEDIFF('day', DATETRUNC('year', d), d) + 1`, of the calendar
/// year whatever the fiscal year start (assumed).
fn day_of_year(l: &mut Lowering<'_>, site: &CallSite<'_>, a: Lowered) -> Option<Lowered> {
    let a = arg(a, ScalarType::Date);
    if !a.value_type.is_temporal() {
        return mismatch(l, site, &[a]);
    }
    let nullable = a.nullable;
    let calendar = DateSettings::DEFAULT;
    let start = l
        .date_function(
            false,
            DatePart::Year,
            calendar,
            Lowered::typed(a.clone()),
            site.node,
        )?
        .expr;
    let days = call_node(
        ScalarType::Integer,
        nullable,
        ScalarFunction::DateDiff {
            part: DatePart::Day,
            start: calendar.start(),
        },
        vec![start, a],
    );
    let one = typed(
        ScalarType::Integer,
        false,
        ExprNode::Literal {
            value: Literal::Integer { value: 1 },
        },
    );
    Some(Lowered::typed(typed(
        ScalarType::Integer,
        nullable,
        ExprNode::Binary {
            op: rfm_ir::plan::BinaryOperator::Add,
            left: Box::new(days),
            right: Box::new(one),
        },
    )))
}

/// `DATENAME(part, d[, start of week])`: the month and weekday names (English), and the year,
/// day and week numbers as text. The week counts from Sunday only: whether `DATENAME('week')`
/// follows another start of week (as `DATEPART('week')` does) or counts from Sunday (as
/// `WEEK()` does) is not observed, so another start blocks. A name is planned only on a data
/// source Tableau reads from a Hyper file (`DATENAME(live)`).
fn date_name(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let (part, text) = part_name(l, site)?;
    let settings = call_settings(l, site, 2, &[1])?;
    let a = args.into_iter().next()?;
    let name = |l: &mut Lowering<'_>, function: ScalarFunction, a: Lowered| {
        let a = arg(a, ScalarType::Date);
        if !a.value_type.is_temporal() {
            return mismatch(l, site, &[a]);
        }
        if !l.binding.reads_hyper_file {
            return l.off_hyper(
                "DATENAME(live)",
                site.node,
                "DATENAME of a month or weekday",
                LiveEvidence::HyperAssumed,
            );
        }
        let nullable = a.nullable;
        lowered(ScalarType::String, nullable, function, vec![a])
    };
    match part {
        PartName::Part(DatePart::Month) => name(l, ScalarFunction::MonthName, a),
        PartName::Part(DatePart::Weekday) => name(l, ScalarFunction::WeekdayName, a),
        PartName::Part(part @ (DatePart::Year | DatePart::Day | DatePart::Week)) => {
            if part == DatePart::Week
                && settings
                    .week_start
                    .is_some_and(|day| day != DayOfWeek::Sunday)
            {
                return l.block(
                    b::DATE_PART.member("WeekStartUndecided"),
                    site.node,
                    "DATENAME('week') under a start of week other than Sunday: no capture shows \
                     whether it counts from that day or from Sunday",
                );
            }
            // The name of a fiscal year ("FY 2005" in a header) has no stated text form.
            if let Some(member) = settings.blocks_fiscal(part) {
                return l.block(
                    b::DATE_PART.member(member),
                    site.node,
                    format!("DATENAME of {part:?} depends on the data source's {member} setting"),
                );
            }
            let number = l.date_function(true, part, settings, a, site.node)?.expr;
            let nullable = number.nullable;
            lowered(
                ScalarType::String,
                nullable,
                ScalarFunction::Str,
                vec![number],
            )
        }
        _ => unmapped_part(l, site, &text),
    }
}

/// `DATEDIFF(part, a, b[, start of week])`: the number of part boundaries from `a` to `b`.
fn date_diff(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let (part, text) = part_name(l, site)?;
    let settings = call_settings(l, site, 3, &[1, 2])?;
    let PartName::Part(
        part @ (DatePart::Year
        | DatePart::Quarter
        | DatePart::Month
        | DatePart::Week
        | DatePart::Day
        | DatePart::Hour
        | DatePart::Minute
        | DatePart::Second),
    ) = part
    else {
        return unmapped_part(l, site, &text);
    };
    if let Some(member) = settings.blocks_fiscal(part) {
        return l.block(
            b::DATE_PART.member(member),
            site.node,
            format!("DATEDIFF by {part:?} depends on the data source's {member} setting"),
        );
    }
    let mut args = args;
    // The start of week, when given, was read by `call_settings`.
    args.truncate(2);
    let [a, b] = take::<2>(args)?;
    let (a, b) = (arg(a, ScalarType::Date), arg(b, ScalarType::Date));
    if !a.value_type.is_temporal() || !b.value_type.is_temporal() {
        return mismatch(l, site, &[a, b]);
    }
    let nullable = a.nullable || b.nullable;
    let function = ScalarFunction::DateDiff {
        part,
        start: settings.start(),
    };
    lowered(ScalarType::Integer, nullable, function, vec![a, b])
}

/// `DATEADD(part, n, d)`: an integer number of parts added to a date or date-time; the type
/// is kept. Time parts of a date are refused (Tableau returns a date-time).
fn date_add(l: &mut Lowering<'_>, site: &CallSite<'_>, args: Vec<Lowered>) -> Option<Lowered> {
    let (part, text) = part_name(l, site)?;
    let PartName::Part(
        part @ (DatePart::Year
        | DatePart::Quarter
        | DatePart::Month
        | DatePart::Week
        | DatePart::Day
        | DatePart::Hour
        | DatePart::Minute
        | DatePart::Second),
    ) = part
    else {
        return unmapped_part(l, site, &text);
    };
    let [n, d] = take::<2>(args)?;
    let (n, d) = (arg(n, ScalarType::Integer), arg(d, ScalarType::Date));
    let time = matches!(part, DatePart::Hour | DatePart::Minute | DatePart::Second);
    let ok = n.value_type == ScalarType::Integer
        && (d.value_type == ScalarType::DateTime || (d.value_type == ScalarType::Date && !time));
    if !ok {
        return mismatch(l, site, &[n, d]);
    }
    let (t, nullable) = (d.value_type, n.nullable || d.nullable);
    lowered(t, nullable, ScalarFunction::DateAdd { part }, vec![n, d])
}

pub(super) fn aggregate_function(name: &str) -> Option<AggregateFunction> {
    Some(match name {
        "SUM" => AggregateFunction::Sum,
        "AVG" => AggregateFunction::Avg,
        "MIN" => AggregateFunction::Min,
        "MAX" => AggregateFunction::Max,
        "COUNT" => AggregateFunction::Count,
        "COUNTD" => AggregateFunction::CountD,
        "ATTR" => AggregateFunction::Attribute,
        "MEDIAN" => AggregateFunction::Median,
        "STDEV" => AggregateFunction::Stdev,
        "STDEVP" => AggregateFunction::StdevP,
        "VAR" => AggregateFunction::Var,
        "VARP" => AggregateFunction::VarP,
        "COLLECT" => AggregateFunction::Collect,
        _ => return None,
    })
}

pub(super) fn take<const N: usize>(values: Vec<Lowered>) -> Option<[Lowered; N]> {
    values.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::{RULES, UNMAPPED, aggregate_function, capturing_groups, residual, rule};
    use crate::functions::MAPPINGS;

    #[test]
    fn rules_are_sorted_and_name_stated_mappings() {
        for pair in RULES.windows(2) {
            if let [a, b] = pair {
                assert!(a.name < b.name, "{} before {}", a.name, b.name);
            }
        }
        for rule in RULES {
            assert!(!rule.arities.is_empty(), "{}", rule.name);
            assert!(!rule.mappings.is_empty(), "{}", rule.name);
            for key in rule.mappings {
                let mapping = MAPPINGS.iter().find(|m| m.key == *key);
                assert!(
                    mapping.is_some_and(|m| m.spark.is_some() || m.dax.is_some()),
                    "{} relies on {key}, which no engine follows",
                    rule.name
                );
            }
        }
    }

    #[test]
    fn unmapped_functions_are_sorted_and_have_no_rule() {
        for pair in UNMAPPED.windows(2) {
            if let [a, b] = pair {
                assert!(a.0 < b.0, "{} before {}", a.0, b.0);
            }
        }
        for (name, _) in UNMAPPED {
            assert!(RULES.iter().all(|r| r.name != *name), "{name}");
        }
    }

    /// Every call of a non-table-calculation function the parser accepts is lowered by a rule
    /// or as an aggregate, is a residual, or is listed as unmapped with a reason.
    #[test]
    fn every_function_the_parser_knows_is_classified() {
        let mut missing = Vec::new();
        for spec in rfm_calc::functions::FUNCTIONS {
            if spec.table_calculation {
                continue;
            }
            let min = usize::from(spec.min_args);
            let max = spec.max_args.map_or(min + 3, usize::from);
            for count in min..=max {
                let covered = residual(&spec.resolved()).is_some()
                    || spec.clock
                    || UNMAPPED.iter().any(|(n, _)| *n == spec.name)
                    || (spec.aggregate && count == 1 && aggregate_function(spec.name).is_some())
                    || (spec.aggregate
                        && count == 2
                        && super::super::statistics::PAIRS.contains(&spec.name))
                    || rule(spec.name).is_some_and(|r| r.arities.contains(&count));
                if !covered {
                    missing.push(format!("{}/{count}", spec.name));
                }
            }
        }
        assert!(missing.is_empty(), "unclassified calls: {missing:?}");
    }

    #[test]
    fn a_call_is_classified_by_name_and_argument_count() {
        use super::{Support, support};
        use rfm_calc::functions::{Resolution, resolve};
        let of = |name: &str, args: usize| match resolve(name, args) {
            Resolution::Exact(spec) => support(&spec.resolved(), args),
            _ => Support::Unknown,
        };
        assert_eq!(of("left", 2), Support::Lowered);
        assert_eq!(of("SUM", 1), Support::Lowered);
        assert_eq!(of("CORR", 2), Support::Lowered);
        assert_eq!(of("TODAY", 0), Support::Lowered);
        assert_eq!(of("WINDOW_SUM", 1), Support::TableCalculation);
        assert!(matches!(of("ISDATE", 1), Support::Unmapped(_)));
        assert!(matches!(of("USERNAME", 0), Support::Residual(_)));
    }

    #[test]
    fn capturing_groups_are_found() {
        assert_eq!(capturing_groups("a(b)"), 1);
        assert_eq!(capturing_groups("a(?:b)"), 0);
        assert_eq!(capturing_groups("a\\(b"), 0);
        assert_eq!(capturing_groups("[(]b"), 0);
        assert_eq!(capturing_groups("[(](b)(c)"), 2);
    }
}
