//! Calculations: parsing, reference resolution, the dependency graph and classification.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::calc::{Expr, LodKind, source_location};
use rfm_ir::semantic::{
    Calc, CalcLevel, CalcStatus, Dependencies, DependencySet, ExprLevel, FieldKind, LodSummary,
    NodeLevel, ReferenceForm, ResolvedReference, Stage, Volatility,
};
use rfm_ir::workbook::FieldRef;
use rfm_ir::workbook::reference::bracket;
use rfm_ir::{Diagnostic, Diagnostics, NodeId, Severity, Span};

use crate::catalog::Catalog;
use crate::codes;

/// What the classification of a field's closure yields, for every field.
#[derive(Debug, Clone, Default)]
pub(crate) struct Info {
    /// Everything the field depends on, transitively (itself only when it is on a cycle).
    pub(crate) closure: BTreeSet<NodeId>,
    /// Depends on the clock, transitively.
    pub(crate) clock: bool,
    /// Depends on the viewer, transitively.
    pub(crate) user: bool,
    /// Kinds of level-of-detail expressions in the closure.
    pub(crate) lod_kinds: BTreeSet<LodKind>,
    /// Deepest nesting of level-of-detail expressions, through references.
    pub(crate) lod_depth: u32,
    /// The level of a reference to the field; `None` when unresolved.
    pub(crate) level: Option<ExprLevel>,
    /// The calculation's level as a whole.
    pub(crate) calc_level: Option<CalcLevel>,
    /// The calculation's stage.
    pub(crate) stage: Option<Stage>,
    /// Whether the field is usable (always true for fields that are not calculations).
    pub(crate) ok: bool,
    /// Resolved, but Tableau would reject the formula's levels.
    pub(crate) invalid: bool,
}

/// A calculation after parsing and reference resolution, before classification.
struct Draft {
    expr: Option<Expr>,
    references: Vec<ResolvedReference>,
    functions: Vec<String>,
    clock: bool,
    user: bool,
    own_lod: BTreeSet<LodKind>,
    failed: bool,
}

/// Own (not transitive) volatility of a group or set's expressions.
#[derive(Default)]
struct Own {
    clock: bool,
    user: bool,
}

/// Resolves a reference node of a formula of `datasource`; `None` for other nodes.
pub(crate) fn resolve_reference(
    catalog: &mut Catalog,
    datasource: &str,
    expr: &Expr,
) -> Option<ResolvedReference> {
    let (span, raw, form, target, by_caption) = match expr {
        Expr::Field(field) => {
            let form = if field.bare {
                ReferenceForm::Bare
            } else {
                ReferenceForm::Bracketed
            };
            match catalog.lookup(datasource, &bracket(&field.name)) {
                Some(id) => (field.span, &field.raw, form, Some(id), false),
                None => {
                    let id = catalog.by_caption(datasource, &field.name);
                    let by_caption = id.is_some();
                    (field.span, &field.raw, form, id, by_caption)
                }
            }
        }
        Expr::Qualified(field) => {
            let form = ReferenceForm::Qualified;
            // A two-part name of the calculation's own data source (an object id column).
            if let Some(id) = catalog.lookup(datasource, &field.raw) {
                (field.span, &field.raw, form, Some(id), false)
            } else if let Some(owner) = catalog.datasource_named(&field.qualifier) {
                match catalog.lookup(&owner, &bracket(&field.name)) {
                    Some(id) => (field.span, &field.raw, form, Some(id), false),
                    None => {
                        let id = catalog.by_caption(&owner, &field.name);
                        let by_caption = id.is_some();
                        (field.span, &field.raw, form, id, by_caption)
                    }
                }
            } else {
                (field.span, &field.raw, form, None, false)
            }
        }
        Expr::Parameter(parameter) => {
            let name = bracket(&parameter.name);
            let by_name = catalog.fields.contains_key(&crate::catalog::field_id(
                rfm_ir::workbook::reference::PARAMETERS_DATASOURCE,
                &name,
            ));
            let id = catalog.parameter(&name);
            let by_caption = id.is_some() && !by_name;
            (
                parameter.span,
                &parameter.raw,
                ReferenceForm::Parameter,
                id,
                by_caption,
            )
        }
        _ => return None,
    };
    Some(ResolvedReference {
        span,
        raw: raw.clone(),
        form,
        target,
        by_caption,
    })
}

/// Every reference node of `expr`, in source order.
fn reference_nodes(expr: &Expr) -> Vec<&Expr> {
    let mut out = Vec::new();
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            Expr::Field(_) | Expr::Qualified(_) | Expr::Parameter(_) => out.push(node),
            _ => stack.extend(node.children().into_iter().rev()),
        }
    }
    out
}

/// Parses a formula of `datasource` and resolves its references.
fn draft(
    catalog: &mut Catalog,
    id: &NodeId,
    datasource: &str,
    formula: &str,
    diagnostics: &mut Diagnostics,
) -> Draft {
    let parsed = rfm_calc::parse(formula);
    let mut failed = false;
    if parsed.has_errors() {
        failed = true;
        let errors: Vec<&Diagnostic> = parsed
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        let first = errors
            .first()
            .map(|d| format!("{} {}", d.code.as_str(), d.message))
            .unwrap_or_default();
        diagnostics.push(
            Diagnostic::error(
                codes::CALC_SYNTAX,
                format!(
                    "the formula has {} syntax error(s); first: {first}",
                    errors.len()
                ),
            )
            .with_node(id.clone()),
        );
    }
    for diagnostic in parsed.diagnostics.iter() {
        if diagnostic.code == rfm_calc::codes::UNKNOWN_FUNCTION
            || diagnostic.code == rfm_calc::codes::WRONG_ARGUMENT_COUNT
        {
            failed = true;
            diagnostics.push(
                Diagnostic::error(codes::UNKNOWN_FUNCTION, diagnostic.message.clone())
                    .with_node(id.clone()),
            );
        }
    }
    let Some(expr) = parsed.expr else {
        return Draft {
            expr: None,
            references: Vec::new(),
            functions: Vec::new(),
            clock: false,
            user: false,
            own_lod: BTreeSet::new(),
            failed: true,
        };
    };
    let mut references = Vec::new();
    for node in reference_nodes(&expr) {
        let Some(reference) = resolve_reference(catalog, datasource, node) else {
            continue;
        };
        if reference.target.is_none() {
            failed = true;
            let at = source_location(formula, reference.span);
            diagnostics.push(
                Diagnostic::error(
                    codes::UNRESOLVED_REFERENCE,
                    format!(
                        "reference {} at {}:{} does not resolve",
                        reference.raw, at.line, at.column
                    ),
                )
                .with_node(id.clone()),
            );
        } else if reference.by_caption {
            diagnostics.push(
                Diagnostic::info(
                    codes::CAPTION_REFERENCE,
                    format!("reference {} resolves by caption", reference.raw),
                )
                .with_node(id.clone()),
            );
        }
        references.push(reference);
    }
    references.sort_by_key(|reference| (reference.span.start, reference.span.end));
    let features = rfm_calc::features(&expr);
    Draft {
        functions: features.functions.iter().cloned().collect(),
        clock: features.clock,
        user: features.user,
        own_lod: features.lod_kinds.clone(),
        references,
        expr: Some(expr),
        failed,
    }
}

/// Parses and resolves every calculation, resolves the definitions of bins, groups and sets,
/// and classifies every field through its dependencies. Fills [`rfm_ir::semantic::Field::calc`]
/// and `depends_on` in the catalog and returns the classification of every field.
pub(crate) fn analyze(
    catalog: &mut Catalog,
    diagnostics: &mut Diagnostics,
) -> BTreeMap<NodeId, Info> {
    let mut drafts: BTreeMap<NodeId, Draft> = BTreeMap::new();
    let formulas: Vec<(NodeId, String)> = catalog
        .formulas
        .iter()
        .map(|(id, formula)| (id.clone(), formula.clone()))
        .collect();
    for (id, formula) in &formulas {
        let Some(datasource) = catalog.fields.get(id).map(|f| f.datasource.clone()) else {
            continue;
        };
        let draft = draft(catalog, id, &datasource, formula, diagnostics);
        let depends: BTreeSet<NodeId> = draft
            .references
            .iter()
            .filter_map(|reference| reference.target.clone())
            .collect();
        if let Some(field) = catalog.fields.get_mut(id) {
            field.depends_on = depends.into_iter().collect();
        }
        drafts.insert(id.clone(), draft);
    }
    let own = structures(catalog, diagnostics);

    let graph: BTreeMap<NodeId, Vec<NodeId>> = catalog
        .fields
        .iter()
        .map(|(id, field)| (id.clone(), field.depends_on.clone()))
        .collect();
    let mut infos: BTreeMap<NodeId, Info> = BTreeMap::new();
    for component in strongly_connected(&graph) {
        let members: BTreeSet<NodeId> = component.iter().cloned().collect();
        let cyclic = component.len() > 1
            || component
                .first()
                .is_some_and(|id| graph.get(id).is_some_and(|deps| deps.contains(id)));
        if cyclic {
            let list: Vec<&str> = members.iter().map(NodeId::as_str).collect();
            if let Some(first) = members.first() {
                diagnostics.push(
                    Diagnostic::error(
                        codes::DEPENDENCY_CYCLE,
                        format!(
                            "fields depend on each other in a cycle: {}",
                            list.join(", ")
                        ),
                    )
                    .with_node(first.clone()),
                );
            }
        }
        // Closure and flags shared by the component.
        let mut closure = BTreeSet::new();
        let mut clock = false;
        let mut user = false;
        let mut lod_kinds = BTreeSet::new();
        for id in &members {
            if let Some(draft) = drafts.get(id) {
                clock |= draft.clock;
                user |= draft.user;
                lod_kinds.extend(draft.own_lod.iter().copied());
            }
            if let Some(flags) = own.get(id) {
                clock |= flags.clock;
                user |= flags.user;
            }
            for dep in graph.get(id).into_iter().flatten() {
                closure.insert(dep.clone());
                if let Some(info) = infos.get(dep) {
                    closure.extend(info.closure.iter().cloned());
                    clock |= info.clock;
                    user |= info.user;
                    lod_kinds.extend(info.lod_kinds.iter().copied());
                }
            }
        }
        for id in &members {
            let kind = catalog.kind(id);
            let mut info = Info {
                closure: closure.clone(),
                clock,
                user,
                lod_kinds: lod_kinds.clone(),
                lod_depth: 0,
                level: None,
                calc_level: None,
                stage: None,
                ok: true,
                invalid: false,
            };
            let deps = graph.get(id).map(Vec::as_slice).unwrap_or_default();
            info.lod_depth = deps
                .iter()
                .filter_map(|dep| infos.get(dep))
                .map(|dep| dep.lod_depth)
                .max()
                .unwrap_or(0);
            let Some(draft) = drafts.get(id) else {
                info.level = Some(if kind == Some(FieldKind::Parameter) {
                    ExprLevel::Constant
                } else {
                    ExprLevel::Row
                });
                infos.insert(id.clone(), info);
                continue;
            };
            let mut ok = !draft.failed && !cyclic;
            if ok {
                let broken: Vec<&str> = deps
                    .iter()
                    .filter(|dep| infos.get(*dep).is_some_and(|info| !info.ok))
                    .map(NodeId::as_str)
                    .collect();
                if !broken.is_empty() {
                    ok = false;
                    diagnostics.push(
                        Diagnostic::error(
                            codes::UNRESOLVED_DEPENDENCY,
                            format!("depends on unresolved calculation(s) {}", broken.join(", ")),
                        )
                        .with_node(id.clone()),
                    );
                }
            }
            let mut node_levels = Vec::new();
            if let Some(expr) = &draft.expr {
                let formula = catalog.formulas.get(id).map(String::as_str).unwrap_or("");
                let mut walker = Walker {
                    references: draft
                        .references
                        .iter()
                        .map(|r| ((r.span.start, r.span.end), r.target.clone()))
                        .collect(),
                    infos: &infos,
                    node_levels: Vec::new(),
                    errors: Vec::new(),
                    resolved: ok,
                };
                let (level, depth) = walker.walk(expr);
                info.lod_depth = depth;
                if ok {
                    for (code, message, span) in &walker.errors {
                        let at = source_location(formula, *span);
                        diagnostics.push(
                            Diagnostic::error(
                                code.clone(),
                                format!("{message} at {}:{}", at.line, at.column),
                            )
                            .with_node(id.clone()),
                        );
                    }
                    if level.is_none() || !walker.errors.is_empty() {
                        ok = false;
                        info.invalid = true;
                    }
                    info.level = if ok { level } else { None };
                }
                node_levels = walker.node_levels;
            }
            info.ok = ok;
            if ok {
                info.calc_level = info.level.map(|level| match level {
                    ExprLevel::Constant | ExprLevel::Row => CalcLevel::RowLevel,
                    ExprLevel::Aggregate if info.lod_kinds.is_empty() => CalcLevel::Aggregate,
                    ExprLevel::Aggregate => CalcLevel::AggregateWithLod,
                    ExprLevel::TableCalc => CalcLevel::TableCalc,
                });
                info.stage = info.calc_level.map(|level| stage(level, &info.lod_kinds));
            } else {
                node_levels.clear();
            }
            let formula = catalog.formulas.get(id).cloned().unwrap_or_default();
            let calc = build_calc(catalog, formula, draft, &info, node_levels, deps);
            if let Some(field) = catalog.fields.get_mut(id) {
                field.calc = Some(calc);
            }
            infos.insert(id.clone(), info);
        }
    }
    infos
}

fn stage(level: CalcLevel, kinds: &BTreeSet<LodKind>) -> Stage {
    match level {
        CalcLevel::TableCalc => Stage::TableCalc,
        CalcLevel::Aggregate | CalcLevel::AggregateWithLod => Stage::Aggregate,
        CalcLevel::RowLevel => kinds
            .iter()
            .map(|kind| match kind {
                LodKind::Fixed | LodKind::Table => Stage::FixedAndTopN,
                LodKind::Include | LodKind::Exclude => Stage::IncludeExclude,
            })
            .max()
            .unwrap_or(Stage::Row),
    }
}

/// The condition `formula` of a condition filter on `datasource` (the filter `id`), parsed,
/// resolved and classified as a calculated field's formula is, over the classification of
/// every field (`infos`). Nothing is reported: a condition that does not resolve has the
/// status that says so, and blocks where it is planned.
pub(crate) fn condition_calc(
    catalog: &mut Catalog,
    infos: &BTreeMap<NodeId, Info>,
    id: &NodeId,
    datasource: &str,
    formula: &str,
) -> Calc {
    let mut scratch = Diagnostics::default();
    let draft = draft(catalog, id, datasource, formula, &mut scratch);
    let direct: Vec<NodeId> = draft
        .references
        .iter()
        .filter_map(|reference| reference.target.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut info = Info {
        clock: draft.clock,
        user: draft.user,
        lod_kinds: draft.own_lod.clone(),
        ok: !draft.failed,
        ..Info::default()
    };
    for dep in &direct {
        info.closure.insert(dep.clone());
        if let Some(dep) = infos.get(dep) {
            info.closure.extend(dep.closure.iter().cloned());
            info.clock |= dep.clock;
            info.user |= dep.user;
            info.lod_kinds.extend(dep.lod_kinds.iter().copied());
            info.ok &= dep.ok;
        }
    }
    let mut node_levels = Vec::new();
    if let Some(expr) = &draft.expr {
        let mut walker = Walker {
            references: draft
                .references
                .iter()
                .map(|r| ((r.span.start, r.span.end), r.target.clone()))
                .collect(),
            infos,
            node_levels: Vec::new(),
            errors: Vec::new(),
            resolved: info.ok,
        };
        let (level, depth) = walker.walk(expr);
        info.lod_depth = depth;
        if info.ok {
            if level.is_none() || !walker.errors.is_empty() {
                info.ok = false;
                info.invalid = true;
            } else {
                info.level = level;
            }
        }
        node_levels = walker.node_levels;
    }
    if info.ok {
        info.calc_level = info.level.map(|level| match level {
            ExprLevel::Constant | ExprLevel::Row => CalcLevel::RowLevel,
            ExprLevel::Aggregate if info.lod_kinds.is_empty() => CalcLevel::Aggregate,
            ExprLevel::Aggregate => CalcLevel::AggregateWithLod,
            ExprLevel::TableCalc => CalcLevel::TableCalc,
        });
        info.stage = info.calc_level.map(|level| stage(level, &info.lod_kinds));
    } else {
        node_levels.clear();
    }
    build_calc(
        catalog,
        formula.to_owned(),
        &draft,
        &info,
        node_levels,
        &direct,
    )
}

/// The [`Calc`] of `formula`, from its draft and classification; `direct` is what it refers to.
fn build_calc(
    catalog: &Catalog,
    formula: String,
    draft: &Draft,
    info: &Info,
    mut node_levels: Vec<NodeLevel>,
    direct: &[NodeId],
) -> Calc {
    let split = |ids: &mut dyn Iterator<Item = &NodeId>| {
        let mut set = DependencySet::default();
        for dep in ids {
            match catalog.kind(dep) {
                Some(FieldKind::Calculated) => set.calcs.push(dep.clone()),
                Some(FieldKind::Parameter) => set.parameters.push(dep.clone()),
                _ => set.fields.push(dep.clone()),
            }
        }
        set
    };
    let direct = split(&mut direct.iter());
    let transitive = split(&mut info.closure.iter());
    node_levels.sort_by(|a, b| {
        a.span
            .start
            .cmp(&b.span.start)
            .then(b.span.end.cmp(&a.span.end))
    });
    let own = !draft.own_lod.is_empty();
    Calc {
        formula,
        expr: draft.expr.clone(),
        status: if info.ok {
            CalcStatus::Resolved
        } else if info.invalid {
            CalcStatus::Invalid
        } else {
            CalcStatus::Unresolved
        },
        references: draft.references.clone(),
        functions: draft.functions.clone(),
        volatility: Volatility {
            parameters: transitive.parameters.clone(),
            clock: info.clock,
            user: info.user,
        },
        dependencies: Dependencies { direct, transitive },
        level: info.calc_level,
        lod: LodSummary {
            in_closure: !info.lod_kinds.is_empty(),
            own,
            kinds: info.lod_kinds.iter().copied().collect(),
            depth: info.lod_depth,
        },
        node_levels,
        stage: info.stage,
    }
}

/// Resolves what bins, groups and sets refer to; fills their `depends_on` and returns the
/// volatility of their own expressions.
fn structures(catalog: &mut Catalog, diagnostics: &mut Diagnostics) -> BTreeMap<NodeId, Own> {
    let mut own = BTreeMap::new();
    let structures = std::mem::take(&mut catalog.structures);
    for (id, structure) in &structures {
        let Some(datasource) = catalog.fields.get(id).map(|f| f.datasource.clone()) else {
            continue;
        };
        let mut depends = BTreeSet::new();
        let mut flags = Own::default();
        let action_filter = structure.expressions.is_empty()
            && structure.parameters.is_empty()
            && catalog
                .fields
                .get(id)
                .is_some_and(|f| f.kind == FieldKind::ActionFilter);
        let mut levels = Vec::new();
        for name in &structure.names {
            if action_filter {
                levels.push(catalog.resolve_level(&datasource, name));
            }
            match catalog.resolve_qualified(&datasource, name) {
                Some(target) => {
                    depends.insert(target);
                }
                None => diagnostics.push(
                    Diagnostic::warning(
                        codes::UNRESOLVED_FIELD,
                        format!("{name} in the definition does not resolve"),
                    )
                    .with_node(id.clone()),
                ),
            }
        }
        for name in &structure.parameters {
            let target = FieldRef::parse(name)
                .filter(FieldRef::is_parameter)
                .and_then(|reference| catalog.parameter(&reference.name));
            match target {
                Some(target) => {
                    depends.insert(target);
                }
                None => diagnostics.push(
                    Diagnostic::warning(
                        codes::UNRESOLVED_FIELD,
                        format!("parameter {name} in the definition does not resolve"),
                    )
                    .with_node(id.clone()),
                ),
            }
        }
        for expression in &structure.expressions {
            let parsed = rfm_calc::parse(expression);
            let Some(expr) = parsed.expr else {
                continue;
            };
            let features = rfm_calc::features(&expr);
            flags.clock |= features.clock;
            flags.user |= features.user;
            for node in reference_nodes(&expr) {
                match resolve_reference(catalog, &datasource, node).and_then(|r| r.target) {
                    Some(target) => {
                        depends.insert(target);
                    }
                    None => diagnostics.push(
                        Diagnostic::warning(
                            codes::UNRESOLVED_FIELD,
                            "a reference in the definition's expression does not resolve",
                        )
                        .with_node(id.clone()),
                    ),
                }
            }
        }
        depends.remove(id);
        if let Some(field) = catalog.fields.get_mut(id) {
            field.depends_on = depends.into_iter().collect();
            field.levels = levels
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default();
        }
        own.insert(id.clone(), flags);
    }
    catalog.structures = structures;
    own
}

/// Computes levels bottom-up, recording every node's level and the errors Tableau would report.
struct Walker<'a> {
    references: BTreeMap<(u64, u64), Option<NodeId>>,
    infos: &'a BTreeMap<NodeId, Info>,
    node_levels: Vec<NodeLevel>,
    errors: Vec<(rfm_ir::DiagnosticCode, String, Span)>,
    /// Whether the calculation resolved; levels are only meaningful then.
    resolved: bool,
}

impl Walker<'_> {
    fn walk(&mut self, expr: &Expr) -> (Option<ExprLevel>, u32) {
        let (level, depth) = self.level(expr);
        self.node_levels.push(NodeLevel {
            span: expr.span(),
            level,
        });
        (level, depth)
    }

    fn level(&mut self, expr: &Expr) -> (Option<ExprLevel>, u32) {
        match expr {
            Expr::Number(_)
            | Expr::String(_)
            | Expr::Boolean(_)
            | Expr::Null(_)
            | Expr::Date(_) => (Some(ExprLevel::Constant), 0),
            Expr::Field(_) | Expr::Qualified(_) | Expr::Parameter(_) => {
                let span = expr.span();
                let target = self
                    .references
                    .get(&(span.start, span.end))
                    .cloned()
                    .flatten();
                match target.and_then(|id| self.infos.get(&id)) {
                    Some(info) => (info.level, info.lod_depth),
                    None => (None, 0),
                }
            }
            Expr::Invalid(_) => (None, 0),
            Expr::Call(call) => {
                let children: Vec<(Option<ExprLevel>, u32)> =
                    call.args.iter().map(|arg| self.walk(arg)).collect();
                let depth = children.iter().map(|c| c.1).max().unwrap_or(0);
                let Some(function) = &call.function else {
                    return (None, depth);
                };
                let Some(levels) = all(&children) else {
                    return (None, depth);
                };
                if function.aggregate {
                    if levels
                        .iter()
                        .any(|l| matches!(l, ExprLevel::Aggregate | ExprLevel::TableCalc))
                    {
                        self.error(
                            codes::NESTED_AGGREGATE,
                            format!("{} aggregates an aggregate", function.name),
                            call.span,
                        );
                        return (None, depth);
                    }
                    (Some(ExprLevel::Aggregate), depth)
                } else if function.table_calculation {
                    if levels.contains(&ExprLevel::Row) {
                        self.error(
                            codes::TABLE_CALC_ARGUMENT,
                            format!("{} has a non-aggregate argument", function.name),
                            call.span,
                        );
                        return (None, depth);
                    }
                    (Some(ExprLevel::TableCalc), depth)
                } else {
                    (self.combine(&levels, call.span), depth)
                }
            }
            Expr::Lod(lod) => {
                let dimensions: Vec<(Option<ExprLevel>, u32)> =
                    lod.dimensions.iter().map(|d| self.walk(d)).collect();
                let body = self.walk(&lod.body);
                let depth = 1 + dimensions
                    .iter()
                    .chain(std::iter::once(&body))
                    .map(|c| c.1)
                    .max()
                    .unwrap_or(0);
                let (Some(dimension_levels), Some(body_level)) = (all(&dimensions), body.0) else {
                    return (None, depth);
                };
                if dimension_levels
                    .iter()
                    .any(|l| matches!(l, ExprLevel::Aggregate | ExprLevel::TableCalc))
                {
                    self.error(
                        codes::MIXED_LEVELS,
                        "a level-of-detail dimension is an aggregate".to_owned(),
                        lod.span,
                    );
                    return (None, depth);
                }
                if matches!(body_level, ExprLevel::Row | ExprLevel::TableCalc) {
                    self.error(
                        codes::MIXED_LEVELS,
                        "a level-of-detail expression's body is not an aggregate".to_owned(),
                        lod.span,
                    );
                    return (None, depth);
                }
                (Some(ExprLevel::Row), depth)
            }
            _ => {
                let children: Vec<(Option<ExprLevel>, u32)> =
                    expr.children().into_iter().map(|c| self.walk(c)).collect();
                let depth = children.iter().map(|c| c.1).max().unwrap_or(0);
                match all(&children) {
                    Some(levels) => (self.combine(&levels, expr.span()), depth),
                    None => (None, depth),
                }
            }
        }
    }

    fn combine(&mut self, levels: &[ExprLevel], span: Span) -> Option<ExprLevel> {
        let row = levels.contains(&ExprLevel::Row);
        let aggregate = levels
            .iter()
            .any(|l| matches!(l, ExprLevel::Aggregate | ExprLevel::TableCalc));
        if row && aggregate {
            self.error(
                codes::MIXED_LEVELS,
                "aggregate and non-aggregate operands are mixed".to_owned(),
                span,
            );
            return None;
        }
        Some(levels.iter().copied().max().unwrap_or(ExprLevel::Constant))
    }

    fn error(&mut self, code: rfm_ir::DiagnosticCode, message: String, span: Span) {
        if self.resolved {
            self.errors.push((code, message, span));
        }
    }
}

fn all(children: &[(Option<ExprLevel>, u32)]) -> Option<Vec<ExprLevel>> {
    children.iter().map(|c| c.0).collect()
}

/// Tarjan's algorithm, iteratively. Components come out dependencies first; members of a
/// component are sorted.
fn strongly_connected(graph: &BTreeMap<NodeId, Vec<NodeId>>) -> Vec<Vec<NodeId>> {
    let ids: Vec<&NodeId> = graph.keys().collect();
    let index_of: BTreeMap<&NodeId, usize> =
        ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let edges: Vec<Vec<usize>> = ids
        .iter()
        .map(|id| {
            graph
                .get(*id)
                .into_iter()
                .flatten()
                .filter_map(|dep| index_of.get(dep).copied())
                .collect()
        })
        .collect();
    let n = ids.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut next = 0;
    let mut out = Vec::new();
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut frames: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (v, ref mut edge)) = frames.last_mut() {
            if let Some(&w) = edges[v].get(*edge) {
                *edge += 1;
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    frames.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            frames.pop();
            if let Some(&(parent, _)) = frames.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let mut component = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    component.push(ids[w].clone());
                    if w == v {
                        break;
                    }
                }
                component.sort();
                out.push(component);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> NodeId {
        NodeId::root(rfm_ir::semantic::FIELD, name)
    }

    #[test]
    fn components_come_out_dependencies_first() {
        let graph: BTreeMap<NodeId, Vec<NodeId>> = [
            (id("a"), vec![id("b")]),
            (id("b"), vec![id("c")]),
            (id("c"), vec![id("b"), id("d")]),
            (id("d"), vec![]),
        ]
        .into_iter()
        .collect();
        let components = strongly_connected(&graph);
        assert_eq!(
            components,
            vec![vec![id("d")], vec![id("b"), id("c")], vec![id("a")]]
        );
    }
}
