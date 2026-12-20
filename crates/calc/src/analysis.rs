//! Purely syntactic analysis of a syntax tree: what it references and which features it uses.
//! Nothing here looks at a workbook; resolving names and types is the next stage's job.

use std::collections::{BTreeSet, HashSet};

use rfm_ir::Span;
use rfm_ir::calc::{Expr, FunctionCategory, LodKind};
use schemars::JsonSchema;
use serde::Serialize;

use crate::visit::{Visitor, walk_expr};

/// A field or parameter that an expression refers to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Reference {
    /// `[Name]`, or a bare identifier.
    Field {
        /// The name with brackets removed and `]]` decoded.
        name: String,
        /// The first occurrence.
        span: Span,
    },
    /// `[Qualifier].[Name]`, where the qualifier is not `Parameters`.
    Qualified {
        /// The qualifier (usually a data source).
        qualifier: String,
        /// The field name.
        name: String,
        /// The first occurrence.
        span: Span,
    },
    /// `[Parameters].[Name]`.
    Parameter {
        /// The parameter name.
        name: String,
        /// The first occurrence.
        span: Span,
    },
}

impl Reference {
    /// The identity used for deduplication: the kind, qualifier and name, compared exactly.
    fn key(&self) -> (u8, &str, &str) {
        match self {
            Self::Field { name, .. } => (0, "", name),
            Self::Qualified {
                qualifier, name, ..
            } => (1, qualifier, name),
            Self::Parameter { name, .. } => (2, "", name),
        }
    }
}

/// The fields and parameters referenced by `expr`, in order of first appearance, each once.
/// Names are compared exactly, as written; whether Tableau would treat two spellings as the
/// same field is decided by name resolution, not here.
#[must_use]
pub fn references(expr: &Expr) -> Vec<Reference> {
    struct Collect(Vec<Reference>);
    impl Visitor for Collect {
        fn visit_expr(&mut self, expr: &Expr) {
            let reference = match expr {
                Expr::Field(f) => Reference::Field {
                    name: f.name.clone(),
                    span: f.span,
                },
                Expr::Qualified(q) => Reference::Qualified {
                    qualifier: q.qualifier.clone(),
                    name: q.name.clone(),
                    span: q.span,
                },
                Expr::Parameter(p) => Reference::Parameter {
                    name: p.name.clone(),
                    span: p.span,
                },
                _ => return walk_expr(self, expr),
            };
            self.0.push(reference);
        }
    }
    let mut collect = Collect(Vec::new());
    collect.visit_expr(expr);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for reference in &collect.0 {
        if seen.insert(reference.key()) {
            out.push(reference.clone());
        }
    }
    out
}

/// The language features an expression uses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Features {
    /// Some call aggregates rows (anywhere, including inside a level-of-detail expression).
    pub aggregate: bool,
    /// Some aggregate call is not inside a level-of-detail expression, so the expression as a
    /// whole is an aggregate (unless the calls are mixed with row-level values, which is a type
    /// error the next stage reports).
    pub aggregate_outside_lod: bool,
    /// Some call is a table calculation.
    pub table_calculation: bool,
    /// The kinds of level-of-detail expressions used.
    pub lod_kinds: BTreeSet<LodKind>,
    /// The deepest nesting of level-of-detail expressions: 0 when there are none, 2 when one
    /// contains another.
    pub lod_depth: u32,
    /// Some call depends on the clock (`TODAY`, `NOW`).
    pub clock: bool,
    /// Some call depends on the signed-in user (`USERNAME`, `ISMEMBEROF`, …).
    pub user: bool,
    /// Some call is passed to the database or an external service (`RAWSQL_*`, `SCRIPT_*`, …).
    pub pass_through: bool,
    /// The canonical (upper-case) names of all functions called, known or not.
    pub functions: BTreeSet<String>,
    /// The upper-case names of called functions that are not in the function table.
    pub unknown_functions: BTreeSet<String>,
}

/// The features `expr` uses.
#[must_use]
pub fn features(expr: &Expr) -> Features {
    struct Collect {
        features: Features,
        lod_depth: u32,
    }
    impl Visitor for Collect {
        fn visit_expr(&mut self, expr: &Expr) {
            match expr {
                Expr::Call(call) => {
                    let f = &mut self.features;
                    if let Some(function) = &call.function {
                        f.aggregate |= function.aggregate;
                        f.aggregate_outside_lod |= function.aggregate && self.lod_depth == 0;
                        f.table_calculation |= function.table_calculation;
                        f.clock |= function.clock;
                        f.user |= function.user;
                        f.pass_through |= function.category == FunctionCategory::PassThrough;
                        f.functions.insert(function.name.clone());
                    } else {
                        let name = call.name.to_ascii_uppercase();
                        f.functions.insert(name.clone());
                        f.unknown_functions.insert(name);
                    }
                }
                Expr::Lod(lod) => {
                    self.features.lod_kinds.insert(lod.kind);
                    self.lod_depth += 1;
                    self.features.lod_depth = self.features.lod_depth.max(self.lod_depth);
                    walk_expr(self, expr);
                    self.lod_depth -= 1;
                    return;
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut collect = Collect {
        features: Features::default(),
        lod_depth: 0,
    };
    collect.visit_expr(expr);
    collect.features
}

/// The height of the tree: 1 for a single literal.
#[must_use]
pub fn height(expr: &Expr) -> usize {
    crate::visit::fold(expr, &mut |_, children: Vec<usize>| {
        1 + children.into_iter().max().unwrap_or(0)
    })
}
