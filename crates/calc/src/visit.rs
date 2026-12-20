//! Traversal of a syntax tree: a [`Visitor`] that later stages can override node by node, and
//! a bottom-up [`fold`].
//!
//! Children are visited in source order (see [`Expr::children`]). Recursion depth equals the
//! height of the tree, which the parser bounds by [`crate::MAX_DEPTH`].

use rfm_ir::calc::Expr;

/// A read-only walk over an expression tree.
///
/// Override [`Visitor::visit_expr`] and call [`walk_expr`] from it to continue into the
/// children; code placed before or after that call runs on the way down or up.
///
/// ```
/// use rfm_calc::visit::{Visitor, walk_expr};
/// use rfm_ir::calc::Expr;
///
/// struct CountCalls(usize);
/// impl Visitor for CountCalls {
///     fn visit_expr(&mut self, expr: &Expr) {
///         if matches!(expr, Expr::Call(_)) {
///             self.0 += 1;
///         }
///         walk_expr(self, expr);
///     }
/// }
///
/// let parsed = rfm_calc::parse("SUM([a]) / MAX(1, COUNT([b]))");
/// let mut counter = CountCalls(0);
/// counter.visit_expr(parsed.expr.as_ref().unwrap());
/// assert_eq!(counter.0, 3);
/// ```
pub trait Visitor {
    /// Visits one node. The default visits its children.
    fn visit_expr(&mut self, expr: &Expr) {
        walk_expr(self, expr);
    }
}

/// Visits the children of `expr`, in source order.
pub fn walk_expr<V: Visitor + ?Sized>(visitor: &mut V, expr: &Expr) {
    for child in expr.children() {
        visitor.visit_expr(child);
    }
}

/// Folds the tree bottom-up: `f` receives each node with the results for its children, in
/// source order.
///
/// ```
/// let parsed = rfm_calc::parse("IF [a] THEN 1 ELSE -2 END");
/// let height = rfm_calc::visit::fold(parsed.expr.as_ref().unwrap(), &mut |_, children: Vec<u32>| {
///     1 + children.into_iter().max().unwrap_or(0)
/// });
/// assert_eq!(height, 3);
/// ```
pub fn fold<T>(expr: &Expr, f: &mut impl FnMut(&Expr, Vec<T>) -> T) -> T {
    let children = expr.children().into_iter().map(|c| fold(c, f)).collect();
    f(expr, children)
}
