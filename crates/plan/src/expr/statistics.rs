//! The aggregates of two arguments: `PERCENTILE(n, p)`, `CORR(x, y)`, `COVAR(x, y)` and
//! `COVARP(x, y)`.
//!
//! `PERCENTILE` is the plan's median node with its fraction (`ExprNode::Aggregate::percentile`):
//! the fraction must be a numeric constant in [0, 1], as Tableau requires.
//!
//! The covariances and the correlation need no node of their own: each is a closed formula of
//! sums over the rows where both values are present, which is how both engines already
//! aggregate (a derived column per row-level product, a `SUM` or `COUNT` of it per cell or per
//! partition). With `x'` and `y'` the values of the rows where neither is null (as reals), and
//! `n` their count:
//!
//! - `COVARP = (Σx'y' − Σx'·Σy'/n) / n`
//! - `COVAR  = (Σx'y' − Σx'·Σy'/n) / (n − 1)`
//! - `CORR   = (nΣx'y' − Σx'Σy') / SQRT((nΣx'² − (Σx')²)(nΣy'² − (Σy')²))`
//!
//! No pair gives null (every sum is null); one pair gives 0 for `COVARP` and null for `COVAR`
//! and `CORR` (a zero divisor); a constant `x` or `y` gives null for `CORR`. The formula
//! subtracts sums, so it loses relative precision when the mean is large against the spread
//! (about machine epsilon times mean² / variance); the gate's tolerance absorbs it for ordinary
//! data, and the function table states it.

use rfm_ir::calc::{BinaryOp, Expr, UnaryOp};
use rfm_ir::plan::{ExprNode, Literal, ScalarFunction, ScalarType};
use rfm_ir::semantic::AggregateFunction;

use super::types::{aggregate_node, call_node, literal};
use super::{LiveEvidence, Lowered, Lowering, Mode, Scope};
use crate::blockers as b;
use crate::codes;

/// The aggregates of two arguments this module lowers.
pub(super) const PAIRS: &[&str] = &["CORR", "COVAR", "COVARP", "PERCENTILE"];

impl<'a> Lowering<'a> {
    /// An aggregate of two arguments, in aggregate mode.
    pub(super) fn pair_aggregate_call(
        &mut self,
        name: &str,
        args: &[Expr],
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let [first, second] = args else {
            return self.block(
                b::AGGREGATE.member(name),
                node,
                format!("{name} takes two arguments"),
            );
        };
        if !PAIRS.contains(&name) {
            return self.block(
                b::AGGREGATE.member(name),
                node,
                format!("{name} of two arguments has no verified mapping"),
            );
        }
        if !matches!(mode, Mode::Aggregate | Mode::TableCalc) {
            return self.block(
                b::AGGREGATE_IN_ROW_EXPRESSION
                    .raise()
                    .code(codes::UNSUPPORTED_AGGREGATE),
                node,
                format!("{name} is used where a row-level value is needed"),
            );
        }
        if name == "PERCENTILE" {
            return self.percentile(first, second, scope, mode);
        }
        self.covariance(name, first, second, scope)
    }

    /// `PERCENTILE(value, fraction)`: the median node with the fraction, only on a data source
    /// Tableau reads from a Hyper file (`PERCENTILE(live)`).
    fn percentile(
        &mut self,
        value: &Expr,
        fraction: &Expr,
        scope: Scope<'a>,
        mode: Mode,
    ) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let p = self.expr(
            fraction,
            scope,
            Mode::Row {
                under_aggregate: false,
            },
        )?;
        let p = match &p.expr.node {
            ExprNode::Literal {
                value: Literal::Integer { value: v @ (0 | 1) },
            } => Some(v.to_string()),
            ExprNode::Literal {
                value: Literal::Real { value: text },
            } => crate::literal::real(text)
                .filter(|v| (0.0..=1.0).contains(v) && !text.contains(['e', 'E']))
                .map(|_| text.clone()),
            _ => None,
        };
        let Some(p) = p else {
            return self.block(
                b::AGGREGATE.member("PERCENTILE (fraction)"),
                node,
                "PERCENTILE's second argument must be a number from 0 to 1 written as a \
                 constant, as Tableau requires",
            );
        };
        let mut lowered =
            self.aggregate_of("PERCENTILE", AggregateFunction::Median, value, scope, mode)?;
        if !self.binding.reads_hyper_file {
            return self.off_hyper(
                "PERCENTILE(live)",
                node,
                "PERCENTILE",
                LiveEvidence::HyperAssumed,
            );
        }
        if let ExprNode::Aggregate { percentile, .. } = &mut lowered.expr.node {
            *percentile = Some(p);
        }
        Some(lowered)
    }

    /// `CORR`, `COVAR` or `COVARP` of `x` and `y`, as the formula of sums in the module's
    /// documentation.
    fn covariance(&mut self, name: &str, x: &Expr, y: &Expr, scope: Scope<'a>) -> Option<Lowered> {
        let node = Some(&scope.field.id);
        let row = Mode::Row {
            under_aggregate: true,
        };
        let x = self.expr(x, scope, row);
        let y = self.expr(y, scope, row);
        let (x, y) = (x?, y?);
        let x = self.settle(x, node)?;
        let y = self.settle(y, node)?;
        if self.exclude_inside(&x) || self.exclude_inside(&y) {
            self.refuse_exclude(node);
            return None;
        }
        if !x.value_type.is_numeric() || !y.value_type.is_numeric() {
            return self.block(
                b::AGGREGATE.member(format_args!("{name} (not a number)")),
                node,
                format!(
                    "{name} of {:?} and {:?}: Tableau's covariances are of numbers",
                    x.value_type, y.value_type
                ),
            );
        }
        let mut computed = false;
        for e in [&x, &y] {
            crate::functions::visit(e, &mut |n| {
                computed |= matches!(n.node, ExprNode::Lod { .. } | ExprNode::Window { .. });
            });
        }
        if computed {
            return self.block(
                b::AGGREGATE.member(format_args!("{name} (level of detail)")),
                node,
                format!("{name} of a level-of-detail value has no stated form"),
            );
        }
        // x' and y': each value as a real, on the rows where the other is present.
        let paired =
            |this: &mut Self, value: &rfm_ir::plan::TypedExpr, other: &rfm_ir::plan::TypedExpr| {
                let real = if value.value_type == ScalarType::Real {
                    Lowered::typed(value.clone())
                } else {
                    Lowered::typed(call_node(
                        ScalarType::Real,
                        value.nullable,
                        ScalarFunction::ToReal,
                        vec![value.clone()],
                    ))
                };
                if !other.nullable {
                    return Some(real);
                }
                let missing = Lowered::typed(call_node(
                    ScalarType::Boolean,
                    false,
                    ScalarFunction::IsNull,
                    vec![other.clone()],
                ));
                let present = this.unary(UnaryOp::Not, missing, node)?;
                this.conditional(vec![(present, real)], None, node)
            };
        let xp = paired(self, &x, &y)?;
        let yp = paired(self, &y, &x)?;
        let sum =
            |e: &Lowered| Lowered::typed(aggregate_node(AggregateFunction::Sum, e.expr.clone()));
        let count = Lowered::typed(aggregate_node(AggregateFunction::Count, xp.expr.clone()));
        let one = || literal(ScalarType::Integer, Literal::Integer { value: 1 });
        let xy = self.binary(BinaryOp::Mul, xp.clone(), yp.clone(), node)?;
        let (sx, sy, sxy) = (sum(&xp), sum(&yp), sum(&xy));
        if name == "CORR" {
            let xx = self.binary(BinaryOp::Mul, xp.clone(), xp.clone(), node)?;
            let yy = self.binary(BinaryOp::Mul, yp.clone(), yp.clone(), node)?;
            let (sxx, syy) = (sum(&xx), sum(&yy));
            // n·Σab − Σa·Σb
            let spread = |this: &mut Self, ab: Lowered, a: &Lowered, b: &Lowered| {
                let left = this.binary(BinaryOp::Mul, count.clone(), ab, node)?;
                let right = this.binary(BinaryOp::Mul, a.clone(), b.clone(), node)?;
                this.binary(BinaryOp::Sub, left, right, node)
            };
            let numerator = spread(self, sxy, &sx, &sy)?;
            let vx = spread(self, sxx, &sx, &sx)?;
            let vy = spread(self, syy, &sy, &sy)?;
            let product = self.binary(BinaryOp::Mul, vx, vy, node)?;
            let root = Lowered::typed(call_node(
                ScalarType::Real,
                true,
                ScalarFunction::Sqrt,
                vec![product.expr],
            ));
            return self.binary(BinaryOp::Div, numerator, root, node);
        }
        // Σx'y' − Σx'·Σy'/n
        let products = self.binary(BinaryOp::Mul, sx, sy, node)?;
        let mean_product = self.binary(BinaryOp::Div, products, count.clone(), node)?;
        let comoment = self.binary(BinaryOp::Sub, sxy, mean_product, node)?;
        let divisor = if name == "COVAR" {
            self.binary(BinaryOp::Sub, count, one(), node)?
        } else {
            count
        };
        self.binary(BinaryOp::Div, comoment, divisor, node)
    }
}
