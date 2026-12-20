//! Table-calculation functions, in table-calculation mode.
//!
//! A table-calculation field is lowered to an expression over aggregates (each later a query
//! measure) and [`ExprNode::Cell`]s: each table-calculation function call becomes a
//! [`TableCalcRequest`], computed over the grouped result along the compute-using setting of
//! the field that holds the call, and the call's value is the request's cell. The planner
//! places the requests ([`crate::planner`]); here only their shape is decided.
//!
//! Window bounds, `LOOKUP` offsets and rank directions must be constants: the plan is made for
//! one state of the workbook.

use rfm_ir::NodeId;
use rfm_ir::calc::{BinaryOp, CallExpr, Expr, NumberKind, UnaryOp};
use rfm_ir::plan::{
    ExprNode, FrameBound, Literal, ScalarType, TableCalcFunction, TypedExpr, UnaryOperator,
    WindowFrame,
};

use super::types::typed;
use super::{Lowered, Lowering, Mode, Scope};
use crate::blockers as b;
use crate::codes;

/// A table-calculation function call met in table-calculation mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableCalcRequest {
    /// The table-calculation field holding the call: its compute-using setting applies.
    pub field: NodeId,
    /// The function's name, as Tableau's catalog spells it.
    pub name: &'static str,
    /// What it computes; `None` for `TOTAL`, which the planner computes in the query at the
    /// partition's grain.
    pub function: Option<TableCalcFunction>,
    /// The argument, in table-calculation mode (aggregates and cells).
    pub arg: Option<TypedExpr>,
    /// The frame of a window or running function.
    pub frame: Option<WindowFrame>,
    /// The offset of `LOOKUP`.
    pub offset: Option<i64>,
    /// The direction of a rank.
    pub descending: bool,
}

/// The placeholder cell name of the `i`th request; the planner renames it.
pub(crate) fn request_cell(i: usize) -> String {
    format!("~{i}")
}

/// How a function's arguments are read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// No argument.
    Position,
    /// One value, aggregated over the frame from the first row to the current one.
    Running,
    /// One value and an optional frame.
    Window,
    /// One value and a constant offset.
    Lookup,
    /// One value and an optional direction.
    Rank,
    /// One aggregate, recomputed at the partition's grain.
    Total,
}

/// The table-calculation functions with a planned form, by catalog name.
const FUNCTIONS: &[(&str, Option<TableCalcFunction>, Shape)] = {
    use TableCalcFunction as F;
    &[
        ("FIRST", Some(F::First), Shape::Position),
        ("INDEX", Some(F::Index), Shape::Position),
        ("LAST", Some(F::Last), Shape::Position),
        ("LOOKUP", Some(F::Lookup), Shape::Lookup),
        ("RANK", Some(F::Rank), Shape::Rank),
        ("RANK_DENSE", Some(F::RankDense), Shape::Rank),
        ("RANK_MODIFIED", Some(F::RankModified), Shape::Rank),
        ("RANK_UNIQUE", Some(F::RankUnique), Shape::Rank),
        ("RUNNING_AVG", Some(F::WindowAvg), Shape::Running),
        ("RUNNING_COUNT", Some(F::WindowCount), Shape::Running),
        ("RUNNING_MAX", Some(F::WindowMax), Shape::Running),
        ("RUNNING_MIN", Some(F::WindowMin), Shape::Running),
        ("RUNNING_SUM", Some(F::RunningSum), Shape::Running),
        ("SIZE", Some(F::Size), Shape::Position),
        ("TOTAL", None, Shape::Total),
        ("WINDOW_AVG", Some(F::WindowAvg), Shape::Window),
        ("WINDOW_COUNT", Some(F::WindowCount), Shape::Window),
        ("WINDOW_MAX", Some(F::WindowMax), Shape::Window),
        ("WINDOW_MEDIAN", Some(F::WindowMedian), Shape::Window),
        ("WINDOW_MIN", Some(F::WindowMin), Shape::Window),
        ("WINDOW_STDEV", Some(F::WindowStdev), Shape::Window),
        ("WINDOW_STDEVP", Some(F::WindowStdevp), Shape::Window),
        ("WINDOW_SUM", Some(F::WindowSum), Shape::Window),
        ("WINDOW_VAR", Some(F::WindowVar), Shape::Window),
        ("WINDOW_VARP", Some(F::WindowVarp), Shape::Window),
    ]
};

/// The function-table key of a table-calculation function ([`crate::functions::MAPPINGS`]).
pub(crate) fn mapping_key(name: &str) -> String {
    format!("TABLECALC {name}")
}

/// Whether a table calculation's value depends on the order of the addressing (not only on
/// the partition).
pub(crate) const fn order_dependent(request: &TableCalcRequest) -> bool {
    use TableCalcFunction as F;
    match request.function {
        None => false,
        Some(F::WindowSum | F::WindowAvg | F::WindowMin | F::WindowMax | F::WindowCount)
        | Some(F::WindowMedian | F::WindowStdev | F::WindowStdevp | F::WindowVar)
        | Some(F::WindowVarp) => request.frame.is_some(),
        Some(F::Size | F::Rank | F::RankDense | F::RankModified | F::Expression) => false,
        Some(F::RunningSum | F::Index | F::First | F::Last | F::Lookup | F::RankUnique) => true,
    }
}

/// Whether a table calculation's value depends on the positions of the marks in its
/// partition, so that rows Tableau adds by domain completion (which hold no data) change it:
/// a position, an offset, the partition's size or a framed window. A running sum, a rank and
/// a window over the whole partition skip a row with no data.
pub(crate) const fn position_dependent(request: &TableCalcRequest) -> bool {
    use TableCalcFunction as F;
    match request.function {
        None => false,
        Some(F::WindowSum | F::WindowAvg | F::WindowMin | F::WindowMax | F::WindowCount)
        | Some(F::WindowMedian | F::WindowStdev | F::WindowStdevp | F::WindowVar)
        | Some(F::WindowVarp) => request.frame.is_some(),
        Some(F::Index | F::First | F::Last | F::Lookup | F::Size) => true,
        Some(F::RunningSum | F::Rank | F::RankDense | F::RankModified | F::RankUnique)
        | Some(F::Expression) => false,
    }
}

impl<'a> Lowering<'a> {
    /// Along the field's own compute-using setting, `PREVIOUS_VALUE(e) + f` gives
    /// `v1 = e1 + f1` and `vn = vn-1 + fn`, so `vn = e1 + RUNNING_SUM(f)` when both
    /// operands are numeric and `f` cannot be null.
    pub(super) fn previous_value(
        &mut self,
        expr: &Expr,
        scope: Scope<'a>,
    ) -> Option<Option<Lowered>> {
        let Expr::Binary(bin) = strip_parens(expr) else {
            return None;
        };
        if bin.op != BinaryOp::Add {
            return None;
        }
        let (pv, f_src) = match (
            previous_value_call(&bin.left),
            previous_value_call(&bin.right),
        ) {
            (Some(pv), None) => (pv, &bin.right),
            (None, Some(pv)) => (pv, &bin.left),
            _ => return None,
        };
        let node = Some(&scope.field.id);
        let construct = b::FUNCTION.member("PREVIOUS_VALUE");
        if !crate::functions::supported(
            &mapping_key("PREVIOUS_VALUE"),
            crate::functions::Engine::Dax,
        ) {
            return Some(self.block(
                construct.code(codes::TABLE_CALC_FIELD),
                node,
                "PREVIOUS_VALUE has no verified DAX form",
            ));
        }
        if pv.args.len() != 1 {
            return Some(self.block(
                construct.code(codes::TABLE_CALC_FIELD),
                node,
                format!(
                    "PREVIOUS_VALUE with {} arguments has no planned form",
                    pv.args.len()
                ),
            ));
        }
        let e = self
            .expr(&pv.args[0], scope, Mode::TableCalc)
            .and_then(|e| self.settle(e, node));
        let f = self
            .expr(f_src, scope, Mode::TableCalc)
            .and_then(|f| self.settle(f, node));
        let (Some(e), Some(f)) = (e, f) else {
            return Some(None);
        };
        if let Some(t) = [e.value_type, f.value_type]
            .into_iter()
            .find(|t| !t.is_numeric())
        {
            return Some(self.block(
                construct.code(codes::TYPE_MISMATCH),
                node,
                format!("PREVIOUS_VALUE(e) + f of a {t:?} value has no planned form"),
            ));
        }
        if f.nullable {
            return Some(self.block(
                construct.code(codes::TABLE_CALC_FIELD),
                node,
                "PREVIOUS_VALUE(e) + f where f can be null: Tableau's value stays null from \
                 that row on, and a running sum skips the null",
            ));
        }
        let e_type = e.value_type;
        let f_type = f.value_type;
        let first = self.push_request(
            TableCalcRequest {
                field: scope.field.id.clone(),
                name: "PREVIOUS_VALUE",
                function: Some(TableCalcFunction::WindowMax),
                arg: Some(e),
                frame: Some(WindowFrame {
                    start: FrameBound::First,
                    end: FrameBound::First,
                }),
                offset: None,
                descending: false,
            },
            e_type,
            true,
        );
        let running = self.push_request(
            TableCalcRequest {
                field: scope.field.id.clone(),
                name: "PREVIOUS_VALUE",
                function: Some(TableCalcFunction::RunningSum),
                arg: Some(f),
                frame: None,
                offset: None,
                descending: false,
            },
            f_type,
            false,
        );
        Some(self.binary(BinaryOp::Add, first, running, node))
    }

    /// A table-calculation function call, in table-calculation mode: the request's cell.
    pub(super) fn table_calc_call(
        &mut self,
        name: &str,
        args: &[Expr],
        scope: Scope<'a>,
    ) -> Option<Lowered> {
        use TableCalcFunction as F;
        let node = Some(&scope.field.id);
        let Some(&(name, function, shape)) = FUNCTIONS.iter().find(|(n, _, _)| *n == name) else {
            let reason = if name.eq_ignore_ascii_case("PREVIOUS_VALUE") {
                "PREVIOUS_VALUE is planned only as a whole calculation `PREVIOUS_VALUE(e) + f`, \
                 with f a number that cannot be null"
                    .to_owned()
            } else {
                format!("{name} is a table calculation without a planned form")
            };
            return self.block(
                b::FUNCTION.member(name).code(codes::TABLE_CALC_FIELD),
                node,
                reason,
            );
        };
        if !crate::functions::supported(&mapping_key(name), crate::functions::Engine::Dax) {
            return self.block(
                b::FUNCTION.member(name).code(codes::TABLE_CALC_FIELD),
                node,
                format!("{name} has no verified DAX form"),
            );
        }
        let arity_ok = match shape {
            Shape::Position => args.is_empty(),
            Shape::Running | Shape::Total => args.len() == 1,
            Shape::Window => args.len() == 1 || args.len() == 3,
            Shape::Lookup => args.len() == 2,
            Shape::Rank => args.len() == 1 || args.len() == 2,
        };
        if !arity_ok {
            return self.block(
                b::FUNCTION.member(name),
                node,
                format!("{name} with {} arguments has no planned form", args.len()),
            );
        }
        let mut request = TableCalcRequest {
            field: scope.field.id.clone(),
            name,
            function,
            arg: None,
            frame: None,
            offset: None,
            descending: false,
        };
        let value_type;
        let mut nullable = true;
        if shape == Shape::Position {
            value_type = ScalarType::Integer;
            nullable = false;
        } else {
            let arg = self.expr(&args[0], scope, Mode::TableCalc)?;
            let arg = self.settle(arg, node)?;
            let t = arg.value_type;
            let numeric = t.is_numeric();
            let ordered = numeric || matches!(t, ScalarType::Date | ScalarType::DateTime);
            let (ok, out) = match function {
                Some(F::RunningSum | F::WindowSum) => (numeric, t),
                Some(F::WindowAvg | F::WindowMedian | F::WindowStdev | F::WindowStdevp) => {
                    (numeric, ScalarType::Real)
                }
                Some(F::WindowVar | F::WindowVarp) => (numeric, ScalarType::Real),
                Some(F::WindowMin | F::WindowMax) => (ordered, t),
                Some(F::WindowCount) => (true, ScalarType::Integer),
                Some(F::Rank | F::RankDense | F::RankModified | F::RankUnique) => {
                    (ordered, ScalarType::Integer)
                }
                // LOOKUP reads a neighbour through MAXX, which refuses a true-or-false value;
                // TOTAL's value is read back as the SUM of a column at the partition's grain.
                Some(F::Lookup) | None => (t != ScalarType::Boolean, t),
                _ => (true, t),
            };
            if !ok {
                return self.block(
                    b::FUNCTION.member(name).code(codes::TYPE_MISMATCH),
                    node,
                    format!("{name} of a {t:?} value has no planned form"),
                );
            }
            value_type = out;
            if function == Some(F::WindowCount) {
                nullable = false;
            }
            if shape == Shape::Total {
                nullable = arg.nullable;
                let mut has_cell = false;
                crate::functions::visit(&arg, &mut |e| {
                    has_cell |= matches!(e.node, ExprNode::Cell { .. });
                });
                if has_cell {
                    return self.block(
                        b::FUNCTION.member(name).code(codes::TABLE_CALC_FIELD),
                        node,
                        "TOTAL of a table calculation",
                    );
                }
            }
            request.arg = Some(arg);
        }
        match shape {
            Shape::Running => {
                if function != Some(F::RunningSum) {
                    request.frame = Some(WindowFrame {
                        start: FrameBound::First,
                        end: FrameBound::Current { offset: 0 },
                    });
                }
            }
            Shape::Window if args.len() == 3 => {
                let before = self.blockers.len();
                let start = self.frame_bound(&args[1], scope);
                let end = self.frame_bound(&args[2], scope);
                let (Some(start), Some(end)) = (start, end) else {
                    if self.blockers.len() > before {
                        return None;
                    }
                    return self.block(
                        b::FUNCTION.member(name),
                        node,
                        format!("{name} with bounds that are not constant offsets"),
                    );
                };
                if !(start == FrameBound::First && end == FrameBound::Last) {
                    request.frame = Some(WindowFrame { start, end });
                }
            }
            Shape::Lookup => {
                let before = self.blockers.len();
                let Some(offset) = self.constant_integer(&args[1], scope) else {
                    if self.blockers.len() > before {
                        return None;
                    }
                    return self.block(
                        b::FUNCTION.member(name),
                        node,
                        "LOOKUP with an offset that is not a constant integer",
                    );
                };
                request.offset = Some(offset);
            }
            Shape::Rank => {
                request.descending = match args.get(1) {
                    None => true,
                    Some(Expr::String(s)) if s.value.eq_ignore_ascii_case("desc") => true,
                    Some(Expr::String(s)) if s.value.eq_ignore_ascii_case("asc") => false,
                    Some(_) => {
                        return self.block(
                            b::FUNCTION.member(name),
                            node,
                            format!("{name} with a direction that is not 'asc' or 'desc'"),
                        );
                    }
                };
            }
            _ => {}
        }
        Some(self.push_request(request, value_type, nullable))
    }

    fn push_request(
        &mut self,
        request: TableCalcRequest,
        value_type: ScalarType,
        nullable: bool,
    ) -> Lowered {
        let i = self.table_calcs.len();
        self.table_calcs.push(request);
        Lowered::typed(typed(
            value_type,
            nullable,
            ExprNode::Cell {
                name: request_cell(i),
            },
        ))
    }

    /// A window bound: `FIRST()`, `LAST()` or a constant offset from the current row.
    fn frame_bound(&mut self, e: &Expr, scope: Scope<'a>) -> Option<FrameBound> {
        let inner = strip_parens(e);
        if let Expr::Call(call) = inner
            && call.args.is_empty()
        {
            let name = call
                .function
                .as_ref()
                .map_or_else(|| call.name.to_ascii_uppercase(), |f| f.name.clone());
            match name.as_str() {
                "FIRST" => return Some(FrameBound::First),
                "LAST" => return Some(FrameBound::Last),
                _ => {}
            }
        }
        self.constant_integer(e, scope)
            .map(|offset| FrameBound::Current { offset })
    }

    /// An integer constant: a literal, a negated literal, or anything that lowers to one.
    fn constant_integer(&mut self, e: &Expr, scope: Scope<'a>) -> Option<i64> {
        match strip_parens(e) {
            Expr::Number(n) if n.kind == NumberKind::Integer => return n.as_i64(),
            Expr::Unary(u) if u.op == UnaryOp::Neg => {
                if let Expr::Number(n) = strip_parens(&u.operand)
                    && n.kind == NumberKind::Integer
                {
                    return n.as_i64().and_then(i64::checked_neg);
                }
            }
            _ => {}
        }
        let lowered = self.expr(
            e,
            scope,
            Mode::Row {
                under_aggregate: false,
            },
        )?;
        literal_integer(&lowered.expr)
    }
}

fn previous_value_call(e: &Expr) -> Option<&CallExpr> {
    match strip_parens(e) {
        Expr::Call(call)
            if call.function.as_ref().map_or_else(
                || call.name.eq_ignore_ascii_case("PREVIOUS_VALUE"),
                |f| f.name == "PREVIOUS_VALUE",
            ) =>
        {
            Some(call)
        }
        _ => None,
    }
}

fn strip_parens(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(p) => strip_parens(&p.inner),
        other => other,
    }
}

fn literal_integer(e: &TypedExpr) -> Option<i64> {
    match &e.node {
        ExprNode::Literal {
            value: Literal::Integer { value },
        } => Some(*value),
        ExprNode::Unary {
            op: UnaryOperator::Neg,
            operand,
        } => literal_integer(operand).and_then(i64::checked_neg),
        _ => None,
    }
}
