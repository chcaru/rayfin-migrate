//! Requests: the queries of a dashboard sent as the statements of as few `executeDaxQueries`
//! requests as their definitions allow (`docs/spikes/fusion.md`, "Requests").
//!
//! A query the emitter writes is one statement: a `DEFINE` of measures and then variables, one
//! `EVALUATE` and an `ORDER BY`. Several are combined into one request text ([`combine`]) by
//! pooling their measures in one `DEFINE` (a request has one) and giving each statement its own
//! variables (`EVALUATE VAR … RETURN …`), so that one statement's variable, even one that raises
//! an error, is evaluated only by its own statement. Two statements whose measures share a name
//! but not a definition cannot share a request; the plan puts them in different ones
//! ([`plan_requests`], from the templates of every state), so a request renders in every state.
//!
//! A request is a module too: its text for a state is its statements' renderings combined
//! ([`render_request`]), each statement its issuer's rendering for the state. It needs no
//! template of its own. [`request_conformance`] checks it against the planner: the request
//! rendered for a state is the planner's statements for the state, combined.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{
    DashboardRequests, DataPlan, FusedMember, FusedQuery, FusedVariant, InputValue, ModuleInput,
    PlanInput, QueryModule, QueryPlan, QueryTemplate, QueryVariant, RequestIssuer, RequestPlan,
    TemplateSegment, TotalKind, TotalPlan, WorksheetPlan,
};
use rfm_ir::semantic::SemanticModel;
use serde::Serialize;

use crate::dax::{self, DaxError};
use crate::names::NameMap;
use crate::planner::{Experiments, PlanOptions, Replanner};
use crate::template::Checking;
use crate::template::{
    FusedRendering, GroupExcess, Rendering, State, StateBounds, bound, conformance_states,
    fused_as_module, render, render_fused,
};

/// Why statements cannot be combined into one request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CombineError {
    /// No statement.
    #[error("a request needs at least one statement")]
    Empty,
    /// A statement is not one query as the emitter writes it.
    #[error("statement {statement}: {reason}")]
    Shape {
        /// The statement, from 1.
        statement: usize,
        /// What is not as the emitter writes it.
        reason: String,
    },
    /// Two statements define one measure differently.
    #[error("two statements define the measure {measure} differently")]
    Conflict {
        /// The measure's definition line, up to its `=`.
        measure: String,
    },
}

/// A request's text and where each statement starts in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestText {
    /// The text sent.
    pub text: String,
    /// The line (from 1) of each statement's `EVALUATE`: what splits an error by statement
    /// (`rfm_fabric::dax_requests::split`).
    pub first_lines: Vec<usize>,
}

/// One request's text for `statements`, each a query as the emitter writes it. One statement is
/// its own text. Several share one `DEFINE` of their measures (each measure once, in the order
/// first defined) and each is `EVALUATE`, then its own variables and `RETURN` when it has
/// variables, then its table expression and its `ORDER BY`.
///
/// # Errors
///
/// [`CombineError`] when there is no statement, a statement is not one query as the emitter
/// writes it (one optional `DEFINE` of measures and then variables, one `EVALUATE`, an
/// optional `ORDER BY`), or two statements define a measure differently.
pub fn combine(statements: &[&str]) -> Result<RequestText, CombineError> {
    let parsed: Vec<Parts<'_>> = statements
        .iter()
        .enumerate()
        .map(|(i, text)| {
            parse(text).map_err(|reason| CombineError::Shape {
                statement: i + 1,
                reason,
            })
        })
        .collect::<Result<_, _>>()?;
    if let [only] = parsed.as_slice() {
        let text = statements.first().copied().unwrap_or_default();
        return Ok(RequestText {
            text: text.to_owned(),
            first_lines: vec![1 + lines_before(text, only.evaluate)],
        });
    }
    if parsed.is_empty() {
        return Err(CombineError::Empty);
    }
    let mut measures: Vec<&Item<'_>> = Vec::new();
    for parts in &parsed {
        for m in &parts.measures {
            let name = measure_name(m.key);
            match measures.iter().find(|p| measure_name(p.key) == name) {
                Some(p) if p.key == m.key && p.text == m.text => {}
                Some(_) => {
                    return Err(CombineError::Conflict {
                        measure: m.key.trim().to_owned(),
                    });
                }
                None => measures.push(m),
            }
        }
    }
    let mut text = String::new();
    if !measures.is_empty() {
        text.push_str("DEFINE\n");
        for m in &measures {
            push_line(&mut text, m.text);
        }
    }
    let mut first_lines = Vec::with_capacity(parsed.len());
    for parts in &parsed {
        first_lines.push(1 + text.matches('\n').count());
        text.push_str("EVALUATE");
        if !parts.vars.is_empty() {
            text.push('\n');
            for v in &parts.vars {
                push_line(&mut text, v);
            }
            text.push_str("    RETURN");
        }
        push_line(&mut text, parts.body);
        if !parts.order.is_empty() {
            push_line(&mut text, parts.order);
        }
    }
    Ok(RequestText { text, first_lines })
}

fn push_line(out: &mut String, text: &str) {
    out.push_str(text);
    if !text.ends_with('\n') {
        out.push('\n');
    }
}

fn lines_before(text: &str, at: usize) -> usize {
    text.get(..at).map_or(0, |t| t.matches('\n').count())
}

/// A measure of a statement's `DEFINE`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item<'a> {
    /// Its definition up to its `=`: `    MEASURE 'T'[name]`.
    key: &'a str,
    /// The whole definition.
    text: &'a str,
}

/// A statement as the emitter writes it.
#[derive(Debug)]
struct Parts<'a> {
    measures: Vec<Item<'a>>,
    vars: Vec<&'a str>,
    /// The offset of its `EVALUATE`.
    evaluate: usize,
    /// What follows `EVALUATE`, up to the `ORDER BY`.
    body: &'a str,
    /// The `ORDER BY` to the end; empty without one.
    order: &'a str,
}

/// What a line of a statement starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Define,
    Measure,
    Var,
    Evaluate,
    Order,
    Other,
}

fn line_kind(rest: &str) -> Line {
    let rest = &unmarked(rest);
    let keyword = |k: &str| {
        rest.strip_prefix(k)
            .is_some_and(|r| r.is_empty() || r.starts_with(['\n', ' ', '\r']))
    };
    if keyword("DEFINE") {
        Line::Define
    } else if rest.starts_with("    MEASURE ") {
        Line::Measure
    } else if rest.starts_with("    VAR ") {
        Line::Var
    } else if keyword("EVALUATE") {
        Line::Evaluate
    } else if rest.starts_with("ORDER BY ") {
        Line::Order
    } else {
        Line::Other
    }
}

/// Each byte offset of `text` outside a literal (a string `"…"`, a table name `'…'`, a column
/// or measure name `[…]`, each with its closing mark doubled inside), and its character.
fn outside(text: &str) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut close: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match close {
            Some(end) if c == end => {
                if chars.peek().is_some_and(|(_, n)| *n == end) {
                    chars.next();
                } else {
                    close = None;
                }
            }
            Some(_) => {}
            None => {
                out.push((i, c));
                close = match c {
                    '"' => Some('"'),
                    '\'' => Some('\''),
                    '[' => Some(']'),
                    _ => None,
                };
            }
        }
    }
    out
}

/// The offsets at which a line starts outside a literal, from 0.
fn line_starts(text: &str) -> Vec<usize> {
    let mut out = vec![0];
    out.extend(
        outside(text)
            .into_iter()
            .filter(|(_, c)| *c == '\n')
            .map(|(i, _)| i + 1)
            .filter(|i| *i < text.len()),
    );
    out
}

fn parse(text: &str) -> Result<Parts<'_>, String> {
    let starts = line_starts(text);
    let kinds: Vec<(usize, Line)> = starts
        .iter()
        .map(|s| (*s, line_kind(text.get(*s..).unwrap_or_default())))
        .filter(|(_, k)| *k != Line::Other)
        .collect();
    let slice = |from: usize, to: usize| text.get(from..to).unwrap_or_default();
    let mut measures = Vec::new();
    let mut vars = Vec::new();
    let mut evaluate = None;
    let mut order = None;
    match kinds.first() {
        Some((0, Line::Define | Line::Evaluate)) => {}
        _ => return Err("it does not start with DEFINE or EVALUATE".to_owned()),
    }
    for (n, (at, kind)) in kinds.iter().enumerate() {
        let end = kinds.get(n + 1).map_or(text.len(), |(next, _)| *next);
        match (kind, evaluate.is_some()) {
            (Line::Define, false) if n == 0 => {
                if slice(*at, end).trim() != "DEFINE" {
                    return Err("DEFINE is not on a line of its own".to_owned());
                }
            }
            (Line::Measure, false) if vars.is_empty() => {
                let item = slice(*at, end);
                let key = outside(item)
                    .into_iter()
                    .find(|(_, c)| *c == '=')
                    .and_then(|(i, _)| item.get(..i))
                    .ok_or("a measure has no =")?;
                measures.push(Item { key, text: item });
            }
            (Line::Measure, false) => {
                return Err("a measure follows a variable".to_owned());
            }
            (Line::Var, false) => vars.push(slice(*at, end)),
            (Line::Evaluate, false) => evaluate = Some(*at),
            (Line::Order, true) if order.is_none() => order = Some(*at),
            _ => return Err(format!("unexpected {kind:?} at offset {at}")),
        }
    }
    let evaluate = evaluate.ok_or("it has no EVALUATE")?;
    // Combining moves a statement's variables after the shared measures, into its EVALUATE.
    for name in vars.iter().filter_map(|v| var_name(&unmarked(v))) {
        if let Some(m) = measures.iter().find(|m| reads(m.text, &name)) {
            return Err(format!(
                "the measure {} reads the variable {name}",
                m.key.trim()
            ));
        }
    }
    let body_end = order.unwrap_or(text.len());
    Ok(Parts {
        measures,
        vars,
        evaluate,
        body: slice(evaluate + "EVALUATE".len(), body_end),
        order: order.map_or("", |o| slice(o, text.len())),
    })
}

/// The name a `    VAR name = …` line defines.
fn var_name(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("VAR ")?.trim_start();
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    rest.get(..end).filter(|n| !n.is_empty()).map(str::to_owned)
}

/// The first line of `rest` without the marks of the optional groups that open or close in it
/// ([`flatten`]): a flattened template's lines read as the rendered text's do in every state.
fn unmarked(rest: &str) -> String {
    let line = rest.split('\n').next().unwrap_or_default();
    let mut out = String::with_capacity(line.len());
    let mut in_mark = false;
    for c in line.chars() {
        match c {
            '\u{E001}' => in_mark = true,
            '\u{E003}' => in_mark = false,
            '\u{E004}' => {}
            _ if in_mark => {}
            _ => out.push(c),
        }
    }
    out
}

/// Whether `text` names `name` outside a literal, as a whole word.
fn reads(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    outside(text).into_iter().any(|(i, _)| {
        text.get(i..).is_some_and(|r| r.starts_with(name))
            && !text
                .get(..i)
                .and_then(|b| b.chars().next_back())
                .is_some_and(word)
            && !text
                .get(i + name.len()..)
                .and_then(|a| a.chars().next())
                .is_some_and(word)
    })
}

/// Whether a query can raise an error at query time: it calls `ERROR` (a runtime guard).
#[must_use]
pub fn may_raise(text: &str) -> bool {
    outside(text).into_iter().any(|(i, c)| {
        c == 'E'
            && text.get(i..).is_some_and(|r| r.starts_with("ERROR("))
            && !text
                .get(..i)
                .and_then(|b| b.chars().next_back())
                .is_some_and(|p| p.is_alphanumeric() || p == '_' || p == '.')
    })
}

/// A template as one text: each slot a mark of its input and form, each optional group a mark
/// of its tests around its own segments, all hex-encoded between private-use characters. Two
/// equal flattened texts render the same text in every state.
fn flatten(template: &QueryTemplate) -> Option<String> {
    let mut out = String::new();
    flatten_into(&template.segments, &mut out)?;
    Some(out)
}

fn flatten_into(segments: &[TemplateSegment], out: &mut String) -> Option<()> {
    let hex = |out: &mut String, text: &str| {
        for b in text.bytes() {
            out.push_str(&format!("{b:02x}"));
        }
    };
    for segment in segments {
        match segment {
            TemplateSegment::Text { text } => out.push_str(text),
            TemplateSegment::Slot { .. } => {
                out.push('\u{E000}');
                hex(out, &format!("{segment:?}"));
                out.push('\u{E002}');
            }
            TemplateSegment::Optional { when, segments } => {
                out.push('\u{E001}');
                hex(out, &format!("{when:?}"));
                out.push('\u{E003}');
                flatten_into(segments, out)?;
                out.push('\u{E004}');
            }
        }
    }
    Some(())
}

/// A statement's measures: each definition by its key (its first line up to `=`).
type Measures = BTreeMap<String, String>;

/// The measures of a template, a slot or an optional group standing for itself ([`flatten`]);
/// `None` when the template is not a query as the emitter writes it.
fn template_measures(template: &QueryTemplate) -> Option<(Measures, bool)> {
    let text = flatten(template)?;
    let parts = parse(&text).ok()?;
    let measures = parts
        .measures
        .iter()
        // Keyed as the rendered text keys it: a measure an optional group writes clashes with
        // another definition of its name.
        .map(|m| (unmarked(m.key), m.text.to_owned()))
        .collect();
    Some((measures, may_raise(&text)))
}

/// Adds `more` to `pool`; `false` when they define a measure name differently ([`measure_name`]).
fn pool_into(pool: &mut Measures, more: &Measures) -> bool {
    for (k, d) in more {
        match pool.get(k) {
            Some(p) if p != d => return false,
            Some(_) => {}
            None => {
                let name = measure_name(k);
                if pool.keys().any(|q| measure_name(q) == name) {
                    return false;
                }
                pool.insert(k.clone(), d.clone());
            }
        }
    }
    true
}

/// The name a measure's key (`    MEASURE 'T'[name] `) defines, as the engine compares the
/// measures of one `DEFINE`: one namespace for every table, without case. Two keys of one name
/// are one measure only when they are the same text; any other pair of them cannot share a
/// `DEFINE`.
fn measure_name(key: &str) -> String {
    let rest = key.trim();
    let rest = rest.strip_prefix("MEASURE").unwrap_or(rest).trim_start();
    let name = match rest.strip_prefix('\'') {
        Some(quoted) => {
            let mut chars = quoted.char_indices().peekable();
            let mut end = None;
            while let Some((i, c)) = chars.next() {
                if c == '\'' {
                    if chars.peek().is_some_and(|(_, n)| *n == '\'') {
                        chars.next();
                    } else {
                        end = Some(i + 1);
                        break;
                    }
                }
            }
            end.and_then(|e| quoted.get(e..))
        }
        None => rest.find('[').and_then(|i| rest.get(i..)),
    };
    name.unwrap_or(rest).trim().to_lowercase()
}

/// A worksheet's statement over every state: per variant of its module (in order), the
/// measures of its template, or `None` for an unserved variant; or its saved query's measures.
#[derive(Debug)]
struct SheetStatements<'p> {
    module: Option<&'p QueryModule>,
    variants: Vec<Option<Measures>>,
}

impl SheetStatements<'_> {
    /// Its measures in `state`; empty when it issues nothing there.
    fn measures(&self, state: &State) -> Measures {
        let index = match self.module {
            Some(module) => crate::template::select(module, state)
                .and_then(|v| module.variants.iter().position(|w| std::ptr::eq(v, w))),
            None => Some(0),
        };
        index
            .and_then(|i| self.variants.get(i).cloned().flatten())
            .unwrap_or_default()
    }
}

/// What an issuer issues over every state, as far as combining it with others goes.
#[derive(Debug)]
struct Issuing<'p> {
    issuer: RequestIssuer,
    /// The inputs that select its statements.
    inputs: BTreeSet<String>,
    kind: IssuingKind<'p>,
}

#[derive(Debug)]
enum IssuingKind<'p> {
    Sheet(SheetStatements<'p>),
    Fused {
        module: Option<&'p rfm_ir::plan::FusedModule>,
        /// Per variant of its module, the measures of a fused variant; its saved query's
        /// without a module.
        variants: Vec<Option<Measures>>,
        members: Vec<SheetStatements<'p>>,
    },
}

impl Issuing<'_> {
    /// The measures of every statement it issues in `state`; `None` when two of them define a
    /// measure differently.
    fn measures(&self, state: &State) -> Option<Measures> {
        match &self.kind {
            IssuingKind::Sheet(sheet) => Some(sheet.measures(state)),
            IssuingKind::Fused {
                module,
                variants,
                members,
            } => {
                let selected = match module {
                    Some(module) => crate::template::select_fused(module, state).map(|v| {
                        let i = module.variants.iter().position(|w| std::ptr::eq(v, w));
                        (matches!(v, FusedVariant::Fused { .. }), i)
                    }),
                    None => Some((true, Some(0))),
                };
                match selected {
                    Some((true, i)) => Some(
                        i.and_then(|i| variants.get(i).cloned().flatten())
                            .unwrap_or_default(),
                    ),
                    Some((false, _)) => {
                        let mut pool = Measures::new();
                        members
                            .iter()
                            .all(|m| pool_into(&mut pool, &m.measures(state)))
                            .then_some(pool)
                    }
                    None => Some(Measures::new()),
                }
            }
        }
    }
}

/// A worksheet's statements over every state; `None` when a template cannot be read as one
/// text. With whether one of them can raise an error, and the inputs that select it.
fn sheet_statements(
    sheet: &WorksheetPlan,
) -> Option<(SheetStatements<'_>, bool, BTreeSet<String>)> {
    module_statements(sheet.module.as_ref(), sheet.query.as_ref())
}

/// The statements of a module, or of its saved query without one: [sheet_statements] of a
/// worksheet or of one of its totals.
fn module_statements<'p>(
    module: Option<&'p QueryModule>,
    query: Option<&QueryPlan>,
) -> Option<(SheetStatements<'p>, bool, BTreeSet<String>)> {
    let mut raises = false;
    let mut variants = Vec::new();
    let mut inputs = BTreeSet::new();
    match module {
        Some(module) => {
            for v in &module.variants {
                match v {
                    QueryVariant::Served { template, .. } => {
                        let (m, r) = template_measures(template)?;
                        raises |= r;
                        variants.push(Some(m));
                    }
                    QueryVariant::Empty { .. } | QueryVariant::Unserved { .. } => {
                        variants.push(None)
                    }
                }
            }
            inputs.extend(module.inputs.iter().map(|i| i.input.clone()));
        }
        None => {
            let (template, _) = dax::query_template(query?).ok()?;
            let (m, r) = template_measures(&template)?;
            raises |= r;
            variants.push(Some(m));
        }
    }
    Some((SheetStatements { module, variants }, raises, inputs))
}

/// The totals of sheet that issue a statement: those with a query, whose module serves it in
/// some state (or that have none).
fn issued_totals(sheet: &WorksheetPlan) -> impl Iterator<Item = &TotalPlan> {
    sheet.totals.iter().filter(|t| {
        t.query.is_some()
            && t.module.as_ref().is_none_or(|m| {
                m.variants
                    .iter()
                    .any(|v| matches!(v, QueryVariant::Served { .. }))
            })
    })
}

/// A fused query's statements over every state: its fused variants', and its members' own in
/// a state it does not fuse. `None` when a template cannot be read as one text.
fn fused_issuing<'p>(plan: &'p DataPlan, fused: &'p FusedQuery) -> Option<Issuing<'p>> {
    let mut raises = false;
    let mut variants = Vec::new();
    let mut inputs = BTreeSet::new();
    let mut members = Vec::new();
    match &fused.module {
        Some(module) => {
            for v in &module.variants {
                match v {
                    FusedVariant::Fused { template, .. } => {
                        let (m, r) = template_measures(template)?;
                        raises |= r;
                        variants.push(Some(m));
                    }
                    FusedVariant::Unfused { .. } => variants.push(None),
                }
            }
            inputs.extend(module.inputs.iter().map(|i| i.input.clone()));
            if module
                .variants
                .iter()
                .any(|v| matches!(v, FusedVariant::Unfused { .. }))
            {
                for m in &fused.members {
                    let sheet = plan
                        .worksheets
                        .iter()
                        .find(|w| w.worksheet == m.worksheet)?;
                    let (statements, r, i) = sheet_statements(sheet)?;
                    raises |= r;
                    inputs.extend(i);
                    members.push(statements);
                }
            }
        }
        None => {
            let (template, _) = dax::query_template(&fused.query).ok()?;
            let (m, r) = template_measures(&template)?;
            raises |= r;
            variants.push(Some(m));
        }
    }
    Some(Issuing {
        issuer: RequestIssuer::Fused {
            fused: fused.name.clone(),
            may_raise: raises,
        },
        inputs,
        kind: IssuingKind::Fused {
            module: fused.module.as_ref(),
            variants,
            members,
        },
    })
}

fn issues(sheet: &WorksheetPlan) -> bool {
    sheet.query.is_some()
        || sheet.module.as_ref().is_some_and(|m| {
            m.variants
                .iter()
                .any(|v| matches!(v, QueryVariant::Served { .. }))
        })
}

/// The most states a combination of issuers is checked under; beyond it, two issuers share a
/// request only when no measure has two definitions among their statements.
const MAX_STATES: usize = 4096;

/// The states that decide which statements `issuers` issue: each input of theirs at every
/// value of a finite domain, or else its type's [`crate::template::edge_values`], the
/// [`crate::template::witnesses`] of the constants its tests compare it with and the values
/// they list (a clock: its [`crate::template::clock_values`] and those witnesses), in every
/// combination that reads one clock. `None` when there are more than [`MAX_STATES`].
fn deciding_states<'p>(plan: &'p DataPlan, issuers: &[&Issuing<'p>]) -> Option<Vec<State>> {
    use crate::template::{clock_values, edge_values, finite_values, input, product, witnesses};
    let ids: BTreeSet<&String> = issuers.iter().flat_map(|i| &i.inputs).collect();
    let mut tests: Vec<&rfm_ir::plan::InputTest> = Vec::new();
    // The tests of fused modules alone: what selects between fusing and not.
    let mut fused_tests: Vec<&rfm_ir::plan::InputTest> = Vec::new();
    for issuer in issuers {
        let mut modules: Vec<&QueryModule> = Vec::new();
        match &issuer.kind {
            IssuingKind::Sheet(s) => modules.extend(s.module),
            IssuingKind::Fused {
                module, members, ..
            } => {
                if let Some(m) = module {
                    fused_tests.extend(
                        m.variants
                            .iter()
                            .flat_map(FusedVariant::when)
                            .flat_map(|c| &c.tests),
                    );
                    tests.extend(
                        m.variants
                            .iter()
                            .flat_map(FusedVariant::when)
                            .flat_map(|c| &c.tests),
                    );
                }
                modules.extend(members.iter().filter_map(|s| s.module));
            }
        }
        tests.extend(
            modules
                .iter()
                .flat_map(|m| &m.variants)
                .flat_map(QueryVariant::when)
                .flat_map(|c| &c.tests),
        );
    }
    let mut saved = State::new();
    let mut values: Vec<(String, Vec<InputValue>)> = Vec::new();
    // Each action input that one selection sets alike with an earlier one, with that one.
    let mut coupled: Vec<(String, String)> = Vec::new();
    for id in &ids {
        let id = *id;
        let (value_type, domain, default) = match input(&plan.inputs, id)? {
            // A filter's slot writes any state of its input: only whether it keeps every row
            // can change what a statement defines. An action input's inputs that one selection
            // sets alike are one axis (`template::selection_partners`), and its selection holds
            // no null: one that does leaves unserved what reads it, which defines no measure.
            PlanInput::Filter {
                shape,
                default,
                source,
                ..
            } => {
                saved.insert(id.clone(), default.clone().into());
                let action = matches!(source, rfm_ir::plan::FilterSource::Action { .. });
                // An action input that only worksheets' null tests read selects what it selects
                // saved in every state without a null, and in one with a null only leaves
                // unserved what reads it: fewer measures, never one defined twice.
                let reads_id = |t: &rfm_ir::plan::InputTest| crate::template::test_input(t) == id;
                if action
                    && !crate::dax::has_null(default)
                    && !fused_tests.iter().any(|t| reads_id(t))
                    && tests
                        .iter()
                        .filter(|t| reads_id(t))
                        .all(|t| matches!(t, rfm_ir::plan::InputTest::HasNull { .. }))
                {
                    continue;
                }
                let first = crate::template::selection_partners(&plan.inputs, id)
                    .into_iter()
                    .filter(|p| ids.iter().any(|i| i.as_str() == *p))
                    .min()
                    .filter(|p| *p < id.as_str());
                if let Some(first) = first {
                    coupled.push((first.to_owned(), id.clone()));
                    continue;
                }
                let flip = filter_flip(*shape, default, action);
                values.push((id.clone(), vec![default.clone().into(), flip.into()]));
                continue;
            }
            PlanInput::Parameter {
                value_type,
                domain,
                default,
                ..
            } => (*value_type, Some(domain), default),
            PlanInput::Clock {
                value_type,
                default,
                ..
            } => (*value_type, None, default),
        };
        let constants: Vec<rfm_ir::plan::Literal> = tests
            .iter()
            .filter_map(|t| match t {
                rfm_ir::plan::InputTest::Compare { input, value, .. } if input == id => {
                    Some(value.clone())
                }
                _ => None,
            })
            .collect();
        let listed = tests.iter().filter_map(|t| match t {
            rfm_ir::plan::InputTest::OneOf { input, values } if input == id => Some(values),
            _ => None,
        });
        let open = rfm_ir::plan::ParameterDomain::Any;
        let mut all = match (domain, domain.and_then(|d| finite_values(d, value_type))) {
            (_, Some(finite)) => finite,
            (Some(d), None) => edge_values(value_type, d),
            (None, None) => clock_values(value_type, default),
        };
        let extra: Vec<rfm_ir::plan::Literal> =
            witnesses(&constants, value_type, domain.unwrap_or(&open))
                .into_iter()
                .chain(listed.flatten().cloned())
                .chain(std::iter::once(default.clone()))
                .collect();
        if domain.and_then(|d| finite_values(d, value_type)).is_none() {
            for v in extra {
                if !all.contains(&v) {
                    all.push(v);
                }
            }
        }
        saved.insert(id.clone(), default.clone().into());
        values.push((id.clone(), all.into_iter().map(InputValue::from).collect()));
    }
    let count = values
        .iter()
        .try_fold(1usize, |n, (_, v)| n.checked_mul(v.len().max(1)))?;
    if count > MAX_STATES {
        return None;
    }
    Some(
        product(&saved, &values)
            .into_iter()
            .filter(crate::template::one_clock)
            .map(|mut state| {
                for (first, id) in &coupled {
                    let selected = state.get(first) != saved.get(first);
                    if let (true, Some(PlanInput::Filter { shape, default, .. })) =
                        (selected, input(&plan.inputs, id))
                    {
                        state.insert(id.clone(), filter_flip(*shape, default, true).into());
                    }
                }
                state
            })
            .collect(),
    )
}

/// The other side of a filter input's saved state as far as what a statement defines goes:
/// a state that keeps fewer rows when it saved every row (for an action input, a selection
/// with no null), every row otherwise.
fn filter_flip(
    shape: rfm_ir::plan::FilterShape,
    default: &rfm_ir::plan::FilterPredicate,
    action: bool,
) -> rfm_ir::plan::FilterPredicate {
    if !crate::dax::keeps_all(default) {
        rfm_ir::plan::FilterPredicate::All
    } else if action {
        rfm_ir::plan::FilterPredicate::Empty
    } else {
        crate::template::keeps_fewer(shape, default)
    }
}

/// Whether `issuers` issue statements that define no measure differently in any state.
fn combinable(plan: &DataPlan, issuers: &[&Issuing<'_>]) -> bool {
    match deciding_states(plan, issuers) {
        Some(states) => states.iter().all(|state| {
            let mut pool = Measures::new();
            issuers
                .iter()
                .all(|i| i.measures(state).is_some_and(|m| pool_into(&mut pool, &m)))
        }),
        None => {
            // Too many states to read: no measure may have two definitions that can be issued
            // together. Each definition by where it comes from: its issuer, and in a fused
            // query, 0 for its fused variants and 1 + i for its member i. One issuer issues one
            // variant of each statement at a time, and a fused query its fused variant or its
            // members, never both. Definitions are grouped by the name the engine compares
            // ([`measure_name`]), so two keys of one name are two definitions.
            type Source = (usize, usize);
            // A definition: its key and its text.
            type Definition = (String, String);
            let mut every: BTreeMap<String, Vec<(Source, Definition)>> = BTreeMap::new();
            let mut add = |from: Source, m: &Option<Measures>| {
                for (k, d) in m.iter().flatten() {
                    every
                        .entry(measure_name(k))
                        .or_default()
                        .push((from, (k.clone(), d.clone())));
                }
            };
            for (i, issuer) in issuers.iter().enumerate() {
                match &issuer.kind {
                    IssuingKind::Sheet(s) => s.variants.iter().for_each(|m| add((i, 0), m)),
                    IssuingKind::Fused {
                        variants, members, ..
                    } => {
                        variants.iter().for_each(|m| add((i, 0), m));
                        for (j, member) in members.iter().enumerate() {
                            member.variants.iter().for_each(|m| add((i, 1 + j), m));
                        }
                    }
                }
            }
            let together = |a: Source, b: Source| a.0 != b.0 || (a.1 != b.1 && a.1 > 0 && b.1 > 0);
            every.values().all(|defs| {
                defs.iter()
                    .all(|(a, da)| defs.iter().all(|(b, db)| da == db || !together(*a, *b)))
            })
        }
    }
}

/// The requests of each dashboard of `plan`: `dashboards` gives each dashboard's worksheets.
///
/// A dashboard's issuers are its fused queries in plan order, then its planned worksheets no
/// fused query of it answers, in plan order; those that can raise an error at query time go
/// last, so that a refusal loses no other statement's rows, and a request holds at most one of
/// them. Each goes into the first request with whose issuers it defines no measure differently
/// in any state ([`deciding_states`]: the
/// states that decide which statement each issues, a slot or a filter's optional group standing
/// for itself), or a new one. An issuer whose template is not a query as the emitter writes it
/// goes in a request of its own. A fused query whose members define a measure differently in a state it
/// does not fuse contributes its members as worksheets instead. The planner then splits each
/// request the combiner refuses in the saved state ([`split_refused`]).
#[must_use]
pub fn plan_requests(
    plan: &DataPlan,
    dashboards: &[(NodeId, Vec<NodeId>)],
) -> Vec<DashboardRequests> {
    let mut out = Vec::new();
    let mut count = 0usize;
    for (dashboard, sheets) in dashboards {
        // Each issuer, `None` for one that goes alone.
        let mut issuers: Vec<(RequestIssuer, Option<Issuing<'_>>)> = Vec::new();
        let mut covered: BTreeSet<&NodeId> = BTreeSet::new();
        for fused in plan.fused.iter().filter(|f| &f.dashboard == dashboard) {
            let issuing = fused_issuing(plan, fused);
            if issuing.as_ref().is_some_and(|i| !combinable(plan, &[i])) {
                continue;
            }
            covered.extend(fused.members.iter().map(|m| &m.worksheet));
            let issuer = match &issuing {
                Some(i) => i.issuer.clone(),
                None => RequestIssuer::Fused {
                    fused: fused.name.clone(),
                    may_raise: dax::query(&fused.query).is_ok_and(|t| may_raise(&t)),
                },
            };
            issuers.push((issuer, issuing));
        }
        for sheet in &plan.worksheets {
            if !sheets.contains(&sheet.worksheet) || covered.contains(&sheet.worksheet) {
                continue;
            }
            if !issues(sheet) {
                continue;
            }
            match sheet_statements(sheet) {
                Some((statements, raises, inputs)) => {
                    let issuer = RequestIssuer::Worksheet {
                        worksheet: sheet.worksheet.clone(),
                        may_raise: raises,
                    };
                    issuers.push((
                        issuer.clone(),
                        Some(Issuing {
                            issuer,
                            inputs,
                            kind: IssuingKind::Sheet(statements),
                        }),
                    ));
                }
                None => issuers.push((
                    RequestIssuer::Worksheet {
                        worksheet: sheet.worksheet.clone(),
                        may_raise: true,
                    },
                    None,
                )),
            }
        }
        // Each total after the issuers of its worksheet; one that could raise goes alone.
        for sheet in &plan.worksheets {
            if !sheets.contains(&sheet.worksheet) || !issues(sheet) {
                continue;
            }
            for total in issued_totals(sheet) {
                let issuer = RequestIssuer::Total {
                    worksheet: sheet.worksheet.clone(),
                    total: total.kind,
                };
                let issuing = module_statements(total.module.as_ref(), total.query.as_ref())
                    .filter(|(_, raises, _)| !raises)
                    .map(|(statements, _, inputs)| Issuing {
                        issuer: issuer.clone(),
                        inputs,
                        kind: IssuingKind::Sheet(statements),
                    });
                issuers.push((issuer, issuing));
            }
        }
        if issuers.is_empty() {
            continue;
        }
        issuers.sort_by_key(|(i, _)| i.may_raise());
        let mut requests: Vec<(Vec<RequestIssuer>, Option<Vec<Issuing<'_>>>)> = Vec::new();
        for (issuer, issuing) in issuers {
            let Some(issuing) = issuing else {
                requests.push((vec![issuer], None));
                continue;
            };
            let fits = |pool: &Vec<Issuing<'_>>| {
                let together: Vec<&Issuing<'_>> = pool.iter().chain([&issuing]).collect();
                combinable(plan, &together)
            };
            // At most one statement that can raise per request: a refusal then costs its own
            // sheet alone, and no statement waits on another's to be issued again.
            let raises = issuer.may_raise();
            match requests.iter().position(|(members, pool)| {
                !(raises && members.iter().any(RequestIssuer::may_raise))
                    && pool.as_ref().is_some_and(fits)
            }) {
                Some(i) => {
                    if let Some((members, Some(pool))) = requests.get_mut(i) {
                        members.push(issuer);
                        pool.push(issuing);
                    }
                }
                None => requests.push((vec![issuer], Some(vec![issuing]))),
            }
        }
        out.push(DashboardRequests {
            dashboard: dashboard.clone(),
            requests: requests
                .into_iter()
                .map(|(issuers, _)| {
                    count += 1;
                    RequestPlan {
                        name: format!("request-{count}"),
                        issuers,
                    }
                })
                .collect(),
        });
    }
    out
}

/// `requests` (planned for `plan` by [`plan_requests`]) with each request of several issuers
/// that does not render in the saved state of `model` ([`saved_request`]: the combiner refuses
/// its statements there) split into one request per issuer, in place and in order, every
/// request then named again in order (`request-1`, …). The grouping's check can pass a request
/// the combiner refuses (past [`MAX_STATES`] it reads definitions, not states); a refused
/// request would fail the plan's emission, a split one costs only its sharing. An issuer that
/// does not render alone stays as it is. Requests that all render are returned unchanged.
#[must_use]
pub fn split_refused(
    model: &SemanticModel,
    plan: &DataPlan,
    requests: Vec<DashboardRequests>,
) -> Vec<DashboardRequests> {
    split_where(requests, |r| saved_request(model, plan, r).is_err())
}

/// `requests` with each request of several issuers that `refused` holds for split into one
/// request per issuer, every request then named again in order.
fn split_where(
    requests: Vec<DashboardRequests>,
    refused: impl Fn(&RequestPlan) -> bool,
) -> Vec<DashboardRequests> {
    let mut count = 0usize;
    let mut name = || {
        count += 1;
        format!("request-{count}")
    };
    requests
        .into_iter()
        .map(|d| {
            let mut out = Vec::with_capacity(d.requests.len());
            for request in d.requests {
                if request.issuers.len() > 1 && refused(&request) {
                    for issuer in request.issuers {
                        out.push(RequestPlan {
                            name: name(),
                            issuers: vec![issuer],
                        });
                    }
                } else {
                    out.push(RequestPlan {
                        name: name(),
                        issuers: request.issuers,
                    });
                }
            }
            DashboardRequests {
                dashboard: d.dashboard,
                requests: out,
            }
        })
        .collect()
}

/// Each dashboard of `model` showing a worksheet of `plan`, by dashboard id, with those
/// worksheets in plan order: what [`plan_requests`] plans the requests of.
#[must_use]
pub fn dashboards_of(model: &SemanticModel, plan: &DataPlan) -> Vec<(NodeId, Vec<NodeId>)> {
    let mut out: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for sheet in &plan.worksheets {
        let Some(ws) = model.worksheets.iter().find(|w| w.id == sheet.worksheet) else {
            continue;
        };
        for d in &ws.visibility.dashboards {
            out.entry(d.clone())
                .or_default()
                .push(sheet.worksheet.clone());
        }
    }
    out.into_iter().collect()
}

/// The dashboards of a plan's requests and the worksheets on each, in plan order: what
/// [`plan_requests`] plans them again from.
#[must_use]
pub fn request_dashboards(plan: &DataPlan) -> Vec<(NodeId, Vec<NodeId>)> {
    plan.requests
        .iter()
        .map(|d| {
            let mut sheets: BTreeSet<&NodeId> = BTreeSet::new();
            for r in &d.requests {
                for issuer in &r.issuers {
                    match issuer {
                        RequestIssuer::Worksheet { worksheet, .. }
                        | RequestIssuer::Total { worksheet, .. } => {
                            sheets.insert(worksheet);
                        }
                        RequestIssuer::Fused { fused, .. } => {
                            if let Some(f) = plan.fused.iter().find(|f| &f.name == fused) {
                                sheets.extend(f.members.iter().map(|m| &m.worksheet));
                            }
                        }
                    }
                }
            }
            let ordered = plan
                .worksheets
                .iter()
                .filter(|w| sheets.contains(&w.worksheet))
                .map(|w| w.worksheet.clone())
                .collect();
            (d.dashboard.clone(), ordered)
        })
        .collect()
}

/// Where a statement of a rendered request comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum StatementSource {
    /// A fused query, answering these members.
    Fused {
        /// The fused query.
        fused: String,
        /// Its members in the state, each with its grain and columns.
        members: Vec<FusedMember>,
    },
    /// A worksheet's own query.
    Worksheet {
        /// The worksheet.
        worksheet: NodeId,
    },
    /// A total of a worksheet ([TotalPlan]): its rows are the total's, not marks.
    Total {
        /// The worksheet.
        worksheet: NodeId,
        /// Which of its totals.
        total: TotalKind,
    },
}

/// A request rendered for a state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRendering {
    /// The request's text and statements' lines.
    pub request: RequestText,
    /// Each statement, in order: where it comes from and its own text.
    pub statements: Vec<(StatementSource, String)>,
}

/// The statements `request` (of `plan`) issues in `state`, each with its own text, in order.
///
/// # Errors
///
/// As [`render`] and [`render_fused`]; [`DaxError::Template`] when the request names a fused
/// query or worksheet the plan does not have.
pub fn request_statements(
    plan: &DataPlan,
    request: &RequestPlan,
    state: &State,
) -> Result<Vec<(StatementSource, String)>, DaxError> {
    let missing = |what: String| DaxError::Template {
        reason: format!("{}: {what} is not in the plan", request.name),
    };
    let own = |worksheet: &NodeId| -> Result<Option<(StatementSource, String)>, DaxError> {
        let sheet = plan
            .worksheets
            .iter()
            .find(|w| &w.worksheet == worksheet)
            .ok_or_else(|| missing(worksheet.to_string()))?;
        let text = own_text(plan, sheet, state)?;
        Ok(text.map(|t| {
            (
                StatementSource::Worksheet {
                    worksheet: worksheet.clone(),
                },
                t,
            )
        }))
    };
    let total_of = |worksheet: &NodeId,
                    kind: TotalKind|
     -> Result<Option<(StatementSource, String)>, DaxError> {
        let total = plan
            .worksheets
            .iter()
            .find(|w| &w.worksheet == worksheet)
            .and_then(|w| w.totals.iter().find(|t| t.kind == kind))
            .ok_or_else(|| missing(format!("{worksheet}'s {}", kind.as_str())))?;
        let text = match (&total.module, &total.query) {
            (Some(module), _) => match render(&plan.inputs, module, state)? {
                Rendering::Query(text) => Some(text),
                Rendering::Empty | Rendering::Unserved(_) => None,
            },
            (None, Some(query)) => Some(dax::query(query)?),
            (None, None) => None,
        };
        Ok(text.map(|t| {
            (
                StatementSource::Total {
                    worksheet: worksheet.clone(),
                    total: kind,
                },
                t,
            )
        }))
    };
    let mut out = Vec::new();
    for issuer in &request.issuers {
        match issuer {
            RequestIssuer::Worksheet { worksheet, .. } => out.extend(own(worksheet)?),
            RequestIssuer::Total { worksheet, total } => out.extend(total_of(worksheet, *total)?),
            RequestIssuer::Fused { fused: name, .. } => {
                let fused = plan
                    .fused
                    .iter()
                    .find(|f| &f.name == name)
                    .ok_or_else(|| missing(name.clone()))?;
                let rendered = match &fused.module {
                    Some(module) => match render_fused(&plan.inputs, module, state)? {
                        FusedRendering::Query { text, members } => Some((text, members.to_vec())),
                        FusedRendering::Unfused => None,
                    },
                    None => Some((dax::query(&fused.query)?, fused.members.clone())),
                };
                match rendered {
                    Some((text, members)) => out.push((
                        StatementSource::Fused {
                            fused: name.clone(),
                            members,
                        },
                        text,
                    )),
                    None => {
                        for m in &fused.members {
                            out.extend(own(&m.worksheet)?);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// A worksheet's own query in `state`: its module rendered, or its fixed query; `None` where its
/// module leaves the state unserved or it has no query.
fn own_text(
    plan: &DataPlan,
    sheet: &WorksheetPlan,
    state: &State,
) -> Result<Option<String>, DaxError> {
    Ok(match (&sheet.module, &sheet.query) {
        (Some(module), _) => match render(&plan.inputs, module, state)? {
            Rendering::Query(text) => Some(text),
            Rendering::Empty | Rendering::Unserved(_) => None,
        },
        (None, Some(query)) => Some(dax::query(query)?),
        (None, None) => None,
    })
}

/// A statement of a request in a state with its own text and, for a fused query, its members'
/// own texts ([`RequestConformanceCase::parts`]): what an app that leaves a sheet out (one it
/// does not draw, or draws as a placeholder) sends in the statement's place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementPart {
    /// The statement's text.
    pub text: String,
    /// For a fused query, each of its members in the plan's order with its own text in the
    /// state: what an app that leaves the group out sends for it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<MemberPart>,
}

/// A member of a fused query with its own text in a state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberPart {
    /// The member.
    pub worksheet: NodeId,
    /// Its own query in the state; `None` where its module leaves the state unserved.
    pub text: Option<String>,
}

/// The parts of `statements` ([`request_statements`] of a request of `plan` in `state`), in
/// order: each statement's text, and a fused query's members' own texts.
///
/// # Errors
///
/// As [`render`]; [`DaxError::Template`] when a fused query or a member is not in the plan.
pub fn statement_parts(
    plan: &DataPlan,
    statements: &[(StatementSource, String)],
    state: &State,
) -> Result<Vec<StatementPart>, DaxError> {
    let missing = |what: String| DaxError::Template {
        reason: format!("{what} is not in the plan"),
    };
    statements
        .iter()
        .map(|(source, text)| {
            let members = match source {
                StatementSource::Fused { fused, .. } => plan
                    .fused
                    .iter()
                    .find(|f| &f.name == fused)
                    .ok_or_else(|| missing(fused.clone()))?
                    .members
                    .iter()
                    .map(|m| {
                        let sheet = plan
                            .worksheets
                            .iter()
                            .find(|w| w.worksheet == m.worksheet)
                            .ok_or_else(|| missing(m.worksheet.to_string()))?;
                        Ok(MemberPart {
                            worksheet: m.worksheet.clone(),
                            text: own_text(plan, sheet, state)?,
                        })
                    })
                    .collect::<Result<_, DaxError>>()?,
                StatementSource::Worksheet { .. } | StatementSource::Total { .. } => Vec::new(),
            };
            Ok(StatementPart {
                text: text.clone(),
                members,
            })
        })
        .collect()
}

/// `request` rendered for `state`: its statements ([`request_statements`]) combined; `None`
/// when it issues none there.
///
/// # Errors
///
/// As [`request_statements`]; [`DaxError::Template`] when the statements do not combine.
pub fn render_request(
    plan: &DataPlan,
    request: &RequestPlan,
    state: &State,
) -> Result<Option<RequestRendering>, DaxError> {
    let statements = request_statements(plan, request, state)?;
    if statements.is_empty() {
        return Ok(None);
    }
    let texts: Vec<&str> = statements.iter().map(|(_, t)| t.as_str()).collect();
    let request_text = combine(&texts).map_err(|e| DaxError::Template {
        reason: format!("{}: {e}", request.name),
    })?;
    Ok(Some(RequestRendering {
        request: request_text,
        statements,
    }))
}

/// The inputs and variants of every issuer of `request`, as one module: what its states are
/// read from ([`conformance_states`]).
#[must_use]
pub fn request_module(plan: &DataPlan, request: &RequestPlan) -> QueryModule {
    let mut inputs: BTreeMap<String, ModuleInput> = BTreeMap::new();
    let mut variants = Vec::new();
    let mut add = |module: QueryModule| {
        for i in module.inputs {
            let entry = inputs.entry(i.input.clone()).or_insert_with(|| i.clone());
            entry.effect = entry.effect.max(i.effect);
        }
        variants.extend(module.variants);
    };
    for issuer in &request.issuers {
        match issuer {
            RequestIssuer::Worksheet { worksheet, .. } => {
                if let Some(m) = plan
                    .worksheets
                    .iter()
                    .find(|w| &w.worksheet == worksheet)
                    .and_then(|w| w.module.clone())
                {
                    add(m);
                }
            }
            RequestIssuer::Total { worksheet, total } => {
                if let Some(m) = plan
                    .worksheets
                    .iter()
                    .find(|w| &w.worksheet == worksheet)
                    .and_then(|w| w.totals.iter().find(|t| t.kind == *total))
                    .and_then(|t| t.module.clone())
                {
                    add(m);
                }
            }
            RequestIssuer::Fused { fused, .. } => {
                if let Some(f) = plan.fused.iter().find(|f| &f.name == fused) {
                    if let Some(m) = &f.module {
                        add(fused_as_module(m));
                    }
                    for member in &f.members {
                        if let Some(m) = plan
                            .worksheets
                            .iter()
                            .find(|w| w.worksheet == member.worksheet)
                            .and_then(|w| w.module.clone())
                        {
                            add(m);
                        }
                    }
                }
            }
        }
    }
    QueryModule {
        status: rfm_ir::plan::ModuleStatus::Partial,
        inputs: inputs.into_values().collect(),
        variants,
    }
}

/// `request` rendered for the saved state of `model` (each input's recorded value, the clock's
/// reading the plan was made under: [`crate::template::state_of`]).
///
/// # Errors
///
/// When the state cannot be read, or as [`render_request`].
pub fn saved_request(
    model: &SemanticModel,
    plan: &DataPlan,
    request: &RequestPlan,
) -> Result<Option<RequestRendering>, String> {
    let state = crate::template::state_of(model, &plan.inputs, &request_module(plan, request))?;
    render_request(plan, request, &state).map_err(|e| e.to_string())
}

/// One state of a request checked against the planner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestConformanceCase {
    /// The dashboard.
    pub dashboard: NodeId,
    /// The request ([`RequestPlan::name`]).
    pub request: String,
    /// What the state is, or the scenario it was captured in.
    pub label: String,
    /// The state.
    pub state: State,
    /// The statements' sources, in order.
    pub statements: Vec<StatementSource>,
    /// The planner's statements for the state, combined; `None` when there are none.
    pub query: Option<String>,
    /// The request rendered for the state ([`render_request`]); `None` when it issues nothing.
    pub rendered: Option<String>,
    /// Each statement of `statements` with its own text, and a fused query's with its members'
    /// ([`statement_parts`]): what the request issues when an app leaves out a sheet it does not
    /// draw, or draws as a placeholder (the app's modules gate combines what remains).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<StatementPart>,
    /// Why the planner or the request could not be read for the state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl RequestConformanceCase {
    /// Whether the request agrees with the planner: the same text.
    #[must_use]
    pub fn agrees(&self) -> bool {
        self.problem.is_none() && self.query == self.rendered
    }
}

/// The requests as an app sends them ([`sendable_requests`]): what the app's modules are
/// checked against.
#[must_use]
pub fn app_requests(plan: &DataPlan) -> DataPlan {
    DataPlan {
        requests: sendable_requests(&plan.requests),
        ..plan.clone()
    }
}

/// The one rule for what an app may send of a data plan's requests: each request with its
/// issuers, the totals' statements ([`RequestIssuer::Total`]) among them (an app that does not
/// draw a total leaves its statement out, as it leaves out a sheet it draws as a placeholder),
/// a request left with no issuer dropped, and a dashboard left with no request. The
/// assembler's `DataQueries::requests` and the conformance cases ([`app_requests`]) both read
/// it.
#[must_use]
pub fn sendable_requests(requests: &[DashboardRequests]) -> Vec<DashboardRequests> {
    requests
        .iter()
        .filter_map(|dashboard| {
            let requests: Vec<RequestPlan> = dashboard
                .requests
                .iter()
                .filter(|request| !request.issuers.is_empty())
                .cloned()
                .collect();
            (!requests.is_empty()).then(|| DashboardRequests {
                dashboard: dashboard.dashboard.clone(),
                requests,
            })
        })
        .collect()
}

/// Each request of `plan` checked in the states of its issuers' modules taken together
/// ([`conformance_states`] of their inputs and variants) and in each of `extra`: the request
/// rendered from its issuers' templates next to the planner's queries for the same statements,
/// combined (a fused query's [`crate::fused_under`], a worksheet's [`crate::plan_under`]). Bounded
/// as the worksheets' modules are ([`crate::template::bounded_states`]), the requests of the
/// workbook taken together: the states past the bounds are not checked, and are returned beside
/// the cases.
#[must_use]
pub fn request_conformance(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    extra: &[(String, State)],
) -> (Vec<RequestConformanceCase>, Vec<GroupExcess>) {
    let replanner = Replanner::new(model, names, plan);
    let entered = crate::template::Entered::new(model, rules.0);
    request_conformance_with(
        &Checking::new(names, rules, plan, &replanner, &entered),
        extra,
    )
}

/// The cases of [`crate::template::fused_conformance`] and the states it leaves out.
pub type FusedChecked = (Vec<crate::template::FusedConformanceCase>, Vec<GroupExcess>);
/// The cases of [`request_conformance`] and the states it leaves out.
pub type RequestsChecked = (Vec<RequestConformanceCase>, Vec<GroupExcess>);

/// [`crate::template::fused_conformance`] and [`request_conformance`] of `plan`, each in its
/// states and in each of `extra`, as the two give them: the designs restored, each state
/// entered and each fused query's bounds read once for both checks.
#[must_use]
pub fn fused_and_request_conformance(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    extra: &[(String, State)],
) -> (FusedChecked, RequestsChecked) {
    let replanner = Replanner::new(model, names, plan);
    let entered = crate::template::Entered::new(model, rules.0);
    let checking = Checking::new(names, rules, plan, &replanner, &entered);
    (
        crate::template::fused_conformance_with(&checking, extra),
        request_conformance_with(&checking, extra),
    )
}

/// [`request_conformance`] with what it shares with the fused check.
fn request_conformance_with(
    checking: &Checking<'_>,
    extra: &[(String, State)],
) -> (Vec<RequestConformanceCase>, Vec<GroupExcess>) {
    let (names, rules, plan) = (checking.names, checking.rules, checking.plan);
    let (replanner, entered) = (checking.replanner, checking.entered);
    let (options, experiments) = rules;
    let requests: Vec<(&DashboardRequests, &RequestPlan)> = plan
        .requests
        .iter()
        .flat_map(|d| d.requests.iter().map(move |r| (d, r)))
        .collect();
    let lists = requests
        .iter()
        .map(|(_, r)| {
            let module = request_module(plan, r);
            let mut states = conformance_states(&plan.inputs, &module);
            crate::template::with_selection_pairs(&plan.inputs, &module.inputs, &mut states);
            states
        })
        .collect();
    let (lists, left) = bound(
        lists,
        extra,
        StateBounds::default(),
        ("request", "a request"),
    );
    let excess = left
        .into_iter()
        .map(|(i, states, reason)| GroupExcess {
            name: requests[i].1.name.clone(),
            states,
            reason,
        })
        .collect();
    // The designs are restored once, and the model is put in each state once, for every
    // statement of every request, the requests' cases checked state by state: the work is linear
    // in the states and statements, not their product times the model's size. A statement that
    // several requests issue in the same state is planned once in it.
    let mut memo: (Option<State>, BTreeMap<String, Result<String, String>>) = Default::default();
    let mut cases: Vec<_> = requests
        .into_iter()
        .zip(lists)
        .flat_map(|((dashboard, request), states)| {
            states
                .into_iter()
                .map(move |(label, state)| Some((dashboard, request, label, state)))
        })
        .collect();
    let order = crate::template::state_order(cases.iter().flatten().map(|c| &c.3));
    let mut out: Vec<Option<RequestConformanceCase>> = cases.iter().map(|_| None).collect();
    for i in order {
        let Some((dashboard, request, label, state)) = cases[i].take() else {
            continue;
        };
        let mut problem = None;
        let statements = request_statements(plan, request, &state)
            .map_err(|e| problem = Some(e.to_string()))
            .unwrap_or_default();
        let rendered = match render_request(plan, request, &state) {
            Ok(r) => r.map(|r| r.request.text),
            Err(e) => {
                problem.get_or_insert(e.to_string());
                None
            }
        };
        if memo.0.as_ref() != Some(&state) {
            memo = (Some(state.clone()), BTreeMap::new());
        }
        let mut planned: Vec<String> = Vec::new();
        for (source, _) in &statements {
            let key = format!("{source:?}");
            if let Some(text) = memo.1.get(&key) {
                match text {
                    Ok(t) => planned.push(t.clone()),
                    Err(e) => {
                        problem.get_or_insert_with(|| e.clone());
                    }
                }
                continue;
            }
            crate::work::count(|w| w.statements_planned += 1);
            let text = match source {
                StatementSource::Fused { fused, members } => plan
                    .fused
                    .iter()
                    .find(|f| &f.name == fused)
                    .ok_or_else(|| format!("{fused} is not in the plan"))
                    .and_then(|f| checking.fused(f).query_in(entered, &state))
                    .and_then(|q| {
                        let q = q.ok_or("the planner does not fuse the state")?;
                        if &q.members != members {
                            return Err("the planner's members differ".to_owned());
                        }
                        dax::query_with(&q.query, options.deviation).map_err(|e| e.to_string())
                    }),
                StatementSource::Worksheet { worksheet } => entered
                    .get(&state)
                    .as_ref()
                    .as_ref()
                    .map_err(Clone::clone)
                    .and_then(|(m, o)| {
                        replanner
                            .plan(m, names, o, experiments, worksheet)
                            .and_then(|p| p.query)
                            .ok_or_else(|| "the planner does not plan the state".to_owned())
                    })
                    .and_then(|q| {
                        dax::query_with(&q, options.deviation).map_err(|e| e.to_string())
                    }),
                StatementSource::Total { worksheet, total } => entered
                    .get(&state)
                    .as_ref()
                    .as_ref()
                    .map_err(Clone::clone)
                    .and_then(|(m, o)| {
                        let query = replanner
                            .plan(m, names, o, experiments, worksheet)
                            .and_then(|p| p.query);
                        crate::planner::total_of(m, worksheet, query.as_ref(), *total)
                            .map_err(|c| {
                                format!("the planner leaves the total out: {}", c.join(", "))
                            })?
                            .ok_or_else(|| "the planner does not plan the state".to_owned())
                    })
                    .and_then(|q| {
                        dax::query_with(&q, options.deviation).map_err(|e| e.to_string())
                    }),
            };
            memo.1.insert(key, text.clone());
            match text {
                Ok(t) => planned.push(t),
                Err(e) => {
                    problem.get_or_insert(e);
                }
            }
        }
        let texts: Vec<&str> = planned.iter().map(String::as_str).collect();
        let query = if texts.is_empty() {
            None
        } else {
            match combine(&texts) {
                Ok(r) => Some(r.text),
                Err(e) => {
                    problem.get_or_insert(e.to_string());
                    None
                }
            }
        };
        let parts = statement_parts(plan, &statements, &state)
            .map_err(|e| {
                problem.get_or_insert(e.to_string());
            })
            .unwrap_or_default();
        out[i] = Some(RequestConformanceCase {
            dashboard: dashboard.dashboard.clone(),
            request: request.name.clone(),
            label,
            state,
            statements: statements.into_iter().map(|(s, _)| s).collect(),
            query,
            rendered,
            parts,
            problem,
        });
    }
    (out.into_iter().flatten().collect(), excess)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "DEFINE\n    MEASURE 'T'[s] =\n        SUM('T'[x])\n    VAR __result =\n        SUMMARIZECOLUMNS('T'[k], \"@m1\", [s])\nEVALUATE\n    SELECTCOLUMNS(\n        __result,\n        \"k\", 'T'[k]\n    )\nORDER BY [k]\n";
    const B: &str = "DEFINE\n    MEASURE 'T'[s] =\n        SUM('T'[x])\n    MEASURE 'T'[n] =\n        COUNTROWS('T')\n    VAR __result =\n        SUMMARIZECOLUMNS('T'[j], \"@m1\", [s], \"@m2\", [n])\n    VAR __guarded =\n        FILTER(__result, IF(TRUE(), TRUE(), ERROR(\"x\")))\nEVALUATE\n    SELECTCOLUMNS(__guarded, \"j\", 'T'[j])\n";

    #[test]
    fn one_statement_is_its_own_text() {
        let r = combine(&[A]).unwrap();
        assert_eq!(r.text, A);
        assert_eq!(r.first_lines, [6]);
    }

    #[test]
    fn statements_share_measures_and_keep_their_variables() {
        let r = combine(&[A, B, "EVALUATE ROW(\"a\", 1)\n"]).unwrap();
        let expected = "DEFINE\n    MEASURE 'T'[s] =\n        SUM('T'[x])\n    MEASURE 'T'[n] =\n        COUNTROWS('T')\nEVALUATE\n    VAR __result =\n        SUMMARIZECOLUMNS('T'[k], \"@m1\", [s])\n    RETURN\n    SELECTCOLUMNS(\n        __result,\n        \"k\", 'T'[k]\n    )\nORDER BY [k]\nEVALUATE\n    VAR __result =\n        SUMMARIZECOLUMNS('T'[j], \"@m1\", [s], \"@m2\", [n])\n    VAR __guarded =\n        FILTER(__result, IF(TRUE(), TRUE(), ERROR(\"x\")))\n    RETURN\n    SELECTCOLUMNS(__guarded, \"j\", 'T'[j])\nEVALUATE ROW(\"a\", 1)\n";
        assert_eq!(r.text, expected);
        assert_eq!(r.first_lines, [6, 15, 22]);
        let lines: Vec<&str> = r.text.lines().collect();
        for l in &r.first_lines {
            assert!(lines[l - 1].starts_with("EVALUATE"), "{l}");
        }
    }

    #[test]
    fn a_measure_defined_differently_does_not_combine() {
        let other = A.replace("SUM('T'[x])", "MAX('T'[x])");
        assert_eq!(
            combine(&[A, &other]),
            Err(CombineError::Conflict {
                measure: "MEASURE 'T'[s]".to_owned()
            })
        );
    }

    #[test]
    fn a_measure_name_in_another_case_or_table_does_not_combine() {
        // The engine refuses a `DEFINE` holding two measures of one name, compared without case
        // and whatever their tables, even when they are defined alike.
        for other in [
            A.replace("[s]", "[S]"),
            A.replace("MEASURE 'T'[s]", "MEASURE 'U'[s]"),
            A.replace("SUM('T'[x])", "MAX('T'[x])")
                .replace("[s]", "[S]"),
        ] {
            assert_eq!(
                combine(&[A, &other]),
                Err(CombineError::Conflict {
                    measure: other
                        .lines()
                        .nth(1)
                        .unwrap()
                        .trim_end_matches(" =")
                        .trim()
                        .to_owned()
                }),
                "{other}"
            );
        }
        let pool_of = |text: &str| -> Measures {
            parse(text)
                .unwrap()
                .measures
                .iter()
                .map(|m| (m.key.to_owned(), m.text.to_owned()))
                .collect()
        };
        let mut pool = pool_of(A);
        assert!(!pool_into(&mut pool, &pool_of(&A.replace("[s]", "[S]"))));
        assert!(pool_into(&mut pool, &pool_of(B)));
        assert_eq!(measure_name("    MEASURE 'a''[b'[N ]]x] "), "[n ]]x]");
        assert_eq!(measure_name("    MEASURE T[N] "), "[n]");
    }

    #[test]
    fn literals_hide_keywords() {
        // A string holding a line that looks like a variable, and a name holding an `=`.
        let tricky = "DEFINE\n    MEASURE 'a = b'[s ]] = c] =\n        \"x\n    VAR y\"\n    VAR __result =\n        ROW(\"v\", [s ]] = c])\nEVALUATE\n    __result\n";
        let parts = parse(tricky).unwrap();
        assert_eq!(parts.measures.len(), 1);
        assert_eq!(parts.measures[0].key, "    MEASURE 'a = b'[s ]] = c] ");
        assert_eq!(parts.vars.len(), 1);
        let r = combine(&[tricky, A]).unwrap();
        assert!(r.text.contains("        \"x\n    VAR y\"\n"), "{}", r.text);
    }

    #[test]
    fn a_measure_that_reads_a_variable_does_not_combine() {
        let reads_var = "DEFINE\n    MEASURE 'T'[m] =\n        COUNTROWS(__keys)\n    VAR __keys =\n        VALUES('T'[k])\nEVALUATE\n    ROW(\"m\", [m])\n";
        assert_eq!(
            combine(&[reads_var, A]),
            Err(CombineError::Shape {
                statement: 1,
                reason: "the measure MEASURE 'T'[m] reads the variable __keys".to_owned(),
            })
        );
        // A longer name, a string and a column that contain the name are not reads of it.
        let near = "DEFINE\n    MEASURE 'T'[m] =\n        COUNTROWS(__keys2) + LEN(\"__keys\") + SUM('T'[__keys])\n    VAR __keys =\n        VALUES('T'[k])\nEVALUATE\n    ROW(\"m\", [m])\n";
        assert!(combine(&[near, A]).is_ok());
    }

    #[test]
    fn what_is_not_a_query_does_not_combine() {
        assert_eq!(combine(&[]), Err(CombineError::Empty));
        for bad in [
            "VAR x = 1\nEVALUATE x\n",
            "DEFINE\n    VAR x =\n        1\n    MEASURE 'T'[m] =\n        1\nEVALUATE x\n",
            "EVALUATE x\nEVALUATE y\n",
            "DEFINE\n    MEASURE 'T'[m] =\n        1\n",
        ] {
            assert!(
                matches!(combine(&[bad, A]), Err(CombineError::Shape { .. })),
                "{bad}"
            );
        }
    }

    mod planning {
        use rfm_ir::NodeKind;
        use rfm_ir::plan::{
            ExistenceRule, FusedModule, FusedStatus, InputTest, Literal, ModuleStatus,
            ParameterDomain, ParameterEffectKind, RowExistence, ScalarType, VariantCase,
        };

        use super::*;

        fn text(t: &str) -> Literal {
            Literal::String {
                value: t.to_owned(),
            }
        }

        fn sheet_id(name: &str) -> NodeId {
            NodeId::root(NodeKind::new("ws"), name)
        }

        fn query(measure: &str, body: &str) -> String {
            format!(
                "DEFINE\n    MEASURE 'T'[s] =\n        {measure}('T'[x])\nEVALUATE\n    {body}\n"
            )
        }

        fn template(segments: Vec<TemplateSegment>) -> QueryTemplate {
            QueryTemplate { segments }
        }

        /// A worksheet whose measure `s` is `a` when `p` is "a" and `b` when it is "b".
        fn sheet(name: &str, a: &str, b: &str, body: &str) -> WorksheetPlan {
            let variant = |value: &str, measure: &str| QueryVariant::Served {
                when: vec![VariantCase {
                    tests: vec![InputTest::OneOf {
                        input: "p".to_owned(),
                        values: vec![text(value)],
                    }],
                }],
                template: template(vec![TemplateSegment::Text {
                    text: query(measure, body),
                }]),
                result: Vec::new(),
            };
            WorksheetPlan {
                worksheet: sheet_id(name),
                finishing: None,
                name: name.to_owned(),
                datasource: None,
                query: None,
                nothing: None,
                blockers: Vec::new(),
                parameters: Vec::new(),
                module: Some(QueryModule {
                    status: ModuleStatus::Complete,
                    inputs: vec![ModuleInput {
                        input: "p".to_owned(),
                        effect: ParameterEffectKind::Shape,
                    }],
                    variants: vec![variant("a", a), variant("b", b)],
                }),
                controls: Vec::new(),
                guards: Vec::new(),
                totals: Vec::new(),
                warnings: Vec::new(),
                order_values_left_out: Vec::new(),
            }
        }

        fn plan(sheets: Vec<WorksheetPlan>) -> DataPlan {
            DataPlan {
                workbook: NodeId::root(NodeKind::new("wb"), "w"),
                designs: Vec::new(),
                inputs: vec![PlanInput::Parameter {
                    id: "p".to_owned(),
                    parameter: NodeId::root(NodeKind::new("field"), "p"),
                    caption: "P".to_owned(),
                    value_type: ScalarType::String,
                    domain: ParameterDomain::List {
                        values: vec![text("a"), text("b")],
                    },
                    default: text("a"),
                    opening: None,
                    unread: Vec::new(),
                }],
                worksheets: sheets,
                fused: Vec::new(),
                requests: Vec::new(),
                unserved_actions: Vec::new(),
                actions: Vec::new(),
                highlights: Vec::new(),
                highlighters: Vec::new(),
            }
        }

        /// Each request's worksheets, by name.
        fn requests(plan: &DataPlan) -> Vec<Vec<String>> {
            let all: Vec<NodeId> = plan
                .worksheets
                .iter()
                .map(|w| w.worksheet.clone())
                .collect();
            let dashboards = [(NodeId::root(NodeKind::new("db"), "d"), all)];
            plan_requests(plan, &dashboards)
                .into_iter()
                .flat_map(|d| d.requests)
                .map(|r| {
                    r.issuers
                        .iter()
                        .map(|i| match i {
                            RequestIssuer::Worksheet { worksheet, .. } => plan
                                .worksheets
                                .iter()
                                .find(|w| &w.worksheet == worksheet)
                                .map(|w| w.name.clone())
                                .unwrap_or_default(),
                            RequestIssuer::Fused { fused, .. } => fused.clone(),
                            RequestIssuer::Total { worksheet, total } => {
                                format!("{worksheet} {}", total.as_str())
                            }
                        })
                        .collect()
                })
                .collect()
        }

        #[test]
        fn a_measure_that_varies_by_state_pools_where_it_agrees_in_every_state() {
            let p = plan(vec![
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                sheet("z", "MAX", "SUM", "ROW(\"c\", [s])"),
                sheet("y", "SUM", "MAX", "ROW(\"b\", [s])"),
            ]);
            assert_eq!(requests(&p), [vec!["x", "y"], vec!["z"]]);
        }

        #[test]
        fn past_the_bound_only_definitions_issued_together_must_agree() {
            let mut p = plan(vec![
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                sheet("y", "MIN", "MIN", "ROW(\"b\", [s])"),
                sheet("z", "SUM", "SUM", "ROW(\"c\", [s])"),
            ]);
            // `y` defines a measure of its own; `x` defines `s` two ways, one at a time.
            if let Some(QueryModule { variants, .. }) = p.worksheets[1].module.as_mut() {
                for v in variants {
                    if let QueryVariant::Served { template, .. } = v {
                        for s in &mut template.segments {
                            if let TemplateSegment::Text { text } = s {
                                *text = text.replace("[s]", "[t]");
                            }
                        }
                    }
                }
            }
            past_the_bound(&mut p);
            assert_eq!(requests(&p), [vec!["x", "y"], vec!["z"]]);
        }

        /// `p` past the bound: its input and a second, `q`, of 102 values each, which every
        /// module reads; asserts that each issuer alone has more deciding states than are read.
        fn past_the_bound(p: &mut DataPlan) {
            if let PlanInput::Parameter { domain, .. } = &mut p.inputs[0] {
                *domain = ParameterDomain::List {
                    values: ["a", "b"]
                        .into_iter()
                        .map(str::to_owned)
                        .chain((0..100).map(|i| format!("v{i}")))
                        .map(|v| text(&v))
                        .collect(),
                };
            }
            let mut q = p.inputs[0].clone();
            if let PlanInput::Parameter { id, .. } = &mut q {
                "q".clone_into(id);
            }
            p.inputs.push(q);
            let reads_q = ModuleInput {
                input: "q".to_owned(),
                effect: ParameterEffectKind::Shape,
            };
            for m in p.worksheets.iter_mut().filter_map(|s| s.module.as_mut()) {
                m.inputs.push(reads_q.clone());
            }
            for m in p.fused.iter_mut().filter_map(|f| f.module.as_mut()) {
                m.inputs.push(reads_q.clone());
            }
            let p: &DataPlan = p;
            let issuing: Vec<Issuing<'_>> = p
                .worksheets
                .iter()
                .map(|s| {
                    let (statements, _, inputs) = sheet_statements(s).unwrap();
                    Issuing {
                        issuer: RequestIssuer::Worksheet {
                            worksheet: s.worksheet.clone(),
                            may_raise: false,
                        },
                        inputs,
                        kind: IssuingKind::Sheet(statements),
                    }
                })
                .chain(p.fused.iter().map(|f| fused_issuing(p, f).unwrap()))
                .collect();
            for i in &issuing {
                assert!(deciding_states(p, &[i]).is_none(), "{:?}", i.issuer);
            }
        }

        #[test]
        fn past_the_bound_a_measure_name_on_another_table_does_not_pool() {
            let mut p = plan(vec![
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                sheet("y", "SUM", "MAX", "ROW(\"b\", [s])"),
            ]);
            // `y` defines `s` on another table, in another case: one name to the engine.
            if let Some(QueryModule { variants, .. }) = p.worksheets[1].module.as_mut() {
                for v in variants {
                    if let QueryVariant::Served { template, .. } = v {
                        for s in &mut template.segments {
                            if let TemplateSegment::Text { text } = s {
                                *text = text.replace("MEASURE 'T'[s]", "MEASURE 'U'[S]");
                            }
                        }
                    }
                }
            }
            past_the_bound(&mut p);
            assert_eq!(requests(&p), [vec!["x"], vec!["y"]]);
        }

        /// A query plan that no test reads: a fused query's own, which its module stands for.
        fn unread_query() -> QueryPlan {
            QueryPlan {
                table: "T".to_owned(),
                group_by: Vec::new(),
                computed_dimensions: Vec::new(),
                filters: Vec::new(),
                computed_filters: Vec::new(),
                measure_filters: Vec::new(),
                measure_names: None,
                lods: Vec::new(),
                measures: Vec::new(),
                table_calcs: Vec::new(),
                table_calc_filters: Vec::new(),
                full_ranges: Vec::new(),
                padded_along: Vec::new(),
                dense_along: Vec::new(),
                row_existence: RowExistence {
                    rule: ExistenceRule::Rows,
                    column: "@rows".to_owned(),
                },
                grains: Vec::new(),
                result: Vec::new(),
                sets: Vec::new(),
                text_ranks: Vec::new(),
                manual_ranks: Vec::new(),
                undecided_extremes: Vec::new(),
                order_values: Vec::new(),
            }
        }

        /// A fused query of `members` on the dashboard [`requests`] plans, whose measure `s` is
        /// `measure` where `p` is "a", and which is unfused elsewhere.
        fn fused(members: &[&str], measure: &str) -> FusedQuery {
            let members: Vec<FusedMember> = members
                .iter()
                .map(|m| FusedMember {
                    worksheet: sheet_id(m),
                    grain: None,
                    columns: Vec::new(),
                })
                .collect();
            FusedQuery {
                name: "fused-1".to_owned(),
                dashboard: NodeId::root(NodeKind::new("db"), "d"),
                query: unread_query(),
                members: members.clone(),
                module: Some(FusedModule {
                    status: FusedStatus::Partial,
                    inputs: vec![ModuleInput {
                        input: "p".to_owned(),
                        effect: ParameterEffectKind::Shape,
                    }],
                    variants: vec![
                        FusedVariant::Fused {
                            when: vec![VariantCase {
                                tests: vec![InputTest::OneOf {
                                    input: "p".to_owned(),
                                    values: vec![text("a")],
                                }],
                            }],
                            template: template(vec![TemplateSegment::Text {
                                text: query(measure, "ROW(\"f\", [s])"),
                            }]),
                            result: Vec::new(),
                            members,
                        },
                        FusedVariant::Unfused { when: Vec::new() },
                    ],
                }),
            }
        }

        /// Past the bound, a fused query's fused variant is never issued with its members' own
        /// statements, so they may define a measure differently; another issuer's definition
        /// must agree with both.
        #[test]
        fn past_the_bound_a_fused_variant_is_not_issued_with_its_members() {
            let mut p = plan(vec![
                sheet("m1", "MAX", "MAX", "ROW(\"m1\", [s])"),
                sheet("m2", "MAX", "MAX", "ROW(\"m2\", [s])"),
                sheet("z", "MAX", "MAX", "ROW(\"z\", [s])"),
            ]);
            p.fused.push(fused(&["m1", "m2"], "SUM"));
            past_the_bound(&mut p);
            assert_eq!(requests(&p), [vec!["fused-1"], vec!["z"]]);
        }

        /// Past the bound, a fused query's members are issued together where it is unfused: two
        /// that define a measure differently make it contribute them as worksheets.
        #[test]
        fn past_the_bound_the_members_of_a_fused_query_are_issued_together() {
            let mut p = plan(vec![
                sheet("m1", "SUM", "SUM", "ROW(\"m1\", [s])"),
                sheet("m2", "MAX", "MAX", "ROW(\"m2\", [s])"),
            ]);
            p.fused.push(fused(&["m1", "m2"], "SUM"));
            past_the_bound(&mut p);
            assert_eq!(requests(&p), [vec!["m1"], vec!["m2"]]);
        }

        /// So many states that their count overflows is past the bound too.
        #[test]
        fn past_the_bound_a_count_of_states_that_overflows() {
            let mut p = plan(vec![
                sheet("x", "SUM", "SUM", "ROW(\"a\", [s])"),
                sheet("y", "SUM", "SUM", "ROW(\"b\", [s])"),
                sheet("z", "MAX", "MAX", "ROW(\"c\", [s])"),
            ]);
            // Nine inputs of 256 values: 2^72 states.
            let values: Vec<Literal> = ["a", "b"]
                .into_iter()
                .map(str::to_owned)
                .chain((0..254).map(|i| format!("v{i}")))
                .map(|v| text(&v))
                .collect();
            if let PlanInput::Parameter { domain, .. } = &mut p.inputs[0] {
                *domain = ParameterDomain::List { values };
            }
            for i in 1..9 {
                let mut input = p.inputs[0].clone();
                if let PlanInput::Parameter { id, .. } = &mut input {
                    *id = format!("p{i}");
                }
                p.inputs.push(input);
            }
            for m in p.worksheets.iter_mut().filter_map(|s| s.module.as_mut()) {
                m.inputs.extend((1..9).map(|i| ModuleInput {
                    input: format!("p{i}"),
                    effect: ParameterEffectKind::Shape,
                }));
            }
            let (statements, _, inputs) = sheet_statements(&p.worksheets[0]).unwrap();
            let x = Issuing {
                issuer: RequestIssuer::Worksheet {
                    worksheet: p.worksheets[0].worksheet.clone(),
                    may_raise: false,
                },
                inputs,
                kind: IssuingKind::Sheet(statements),
            };
            assert!(deciding_states(&p, &[&x]).is_none());
            assert_eq!(requests(&p), [vec!["x", "y"], vec!["z"]]);
        }

        /// A saved state where `p` is `value`.
        fn model(value: &str) -> SemanticModel {
            SemanticModel {
                workbook: NodeId::root(NodeKind::new("wb"), "w"),
                datasources: Vec::new(),
                fields: Vec::new(),
                instances: Vec::new(),
                filters: Vec::new(),
                worksheets: Vec::new(),
                actions: Vec::new(),
                highlighters: Vec::new(),
                parameters: vec![rfm_ir::semantic::ParameterInfo {
                    field: NodeId::root(NodeKind::new("field"), "p"),
                    source: NodeId::root(NodeKind::new("param"), "p"),
                    name: "[p]".to_owned(),
                    caption: None,
                    datatype: None,
                    value: Some(format!("\"{value}\"")),
                    domain_type: None,
                    members: Vec::new(),
                    range: None,
                    domain_field: None,
                    value_field: None,
                }],
                locale: None,
                measure_domains: Vec::new(),
            }
        }

        /// A request of `p`'s worksheets named `names`.
        fn request(p: &DataPlan, name: &str, names: &[&str]) -> RequestPlan {
            RequestPlan {
                name: name.to_owned(),
                issuers: names
                    .iter()
                    .map(|n| RequestIssuer::Worksheet {
                        worksheet: p
                            .worksheets
                            .iter()
                            .find(|w| w.name == *n)
                            .map(|w| w.worksheet.clone())
                            .unwrap(),
                        may_raise: false,
                    })
                    .collect(),
            }
        }

        /// A request the grouping's check passed but the combiner refuses in the saved state is
        /// split into one request per issuer; the others keep their issuers, and every request
        /// is named again in order.
        #[test]
        fn a_request_the_combiner_refuses_in_the_saved_state_is_split() {
            let p = plan(vec![
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                sheet("z", "MAX", "SUM", "ROW(\"c\", [s])"),
                sheet("y", "SUM", "MAX", "ROW(\"b\", [s])"),
            ]);
            let saved = model("a");
            let d = |name: &str| NodeId::root(NodeKind::new("db"), name);
            // `x` and `z` define `s` differently where `p` is "a".
            let forced = vec![
                DashboardRequests {
                    dashboard: d("d1"),
                    requests: vec![request(&p, "request-1", &["x", "z"])],
                },
                DashboardRequests {
                    dashboard: d("d2"),
                    requests: vec![request(&p, "request-2", &["x", "y"])],
                },
            ];
            assert!(saved_request(&saved, &p, &forced[0].requests[0]).is_err());
            let split = split_refused(&saved, &p, forced);
            let expected = vec![
                DashboardRequests {
                    dashboard: d("d1"),
                    requests: vec![
                        request(&p, "request-1", &["x"]),
                        request(&p, "request-2", &["z"]),
                    ],
                },
                DashboardRequests {
                    dashboard: d("d2"),
                    requests: vec![request(&p, "request-3", &["x", "y"])],
                },
            ];
            assert_eq!(split, expected);
            for r in split.iter().flat_map(|d| &d.requests) {
                assert!(saved_request(&saved, &p, r).is_ok(), "{}", r.name);
            }
        }

        /// Requests the grouping's check planned render in every saved state and are kept as
        /// they are.
        #[test]
        fn requests_the_combiner_accepts_are_unchanged() {
            let p = plan(vec![
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                sheet("z", "MAX", "SUM", "ROW(\"c\", [s])"),
                sheet("y", "SUM", "MAX", "ROW(\"b\", [s])"),
            ]);
            let dashboards = [(
                NodeId::root(NodeKind::new("db"), "d"),
                p.worksheets.iter().map(|w| w.worksheet.clone()).collect(),
            )];
            let planned = plan_requests(&p, &dashboards);
            for value in ["a", "b"] {
                assert_eq!(
                    split_refused(&model(value), &p, planned.clone()),
                    planned,
                    "{value}"
                );
            }
        }

        #[test]
        fn a_raising_statement_goes_last_and_an_optional_group_pools_by_its_text() {
            let mut optional = sheet("o", "SUM", "MAX", "ROW(\"o\", [s])");
            if let Some(QueryVariant::Served { template, .. }) = optional
                .module
                .as_mut()
                .and_then(|m| m.variants.first_mut())
            {
                template.segments.push(TemplateSegment::Optional {
                    when: Vec::new(),
                    segments: Vec::new(),
                });
            }
            let p = plan(vec![
                sheet(
                    "r",
                    "SUM",
                    "MAX",
                    "ROW(\"r\", IF([s] > 0, 1, ERROR(\"no\")))",
                ),
                optional,
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
            ]);
            assert_eq!(requests(&p), [vec!["o", "x", "r"]]);
            let issuers = plan_requests(
                &p,
                &[(
                    NodeId::root(NodeKind::new("db"), "d"),
                    p.worksheets.iter().map(|w| w.worksheet.clone()).collect(),
                )],
            );
            let first = &issuers[0].requests[0].issuers;
            assert!(!first[0].may_raise() && !first[1].may_raise() && first[2].may_raise());
        }

        /// A filter's optional group around a variable pools; around a measure, its measure
        /// clashes with another definition of the name, which some state writes.
        #[test]
        fn an_optional_group_pools_as_the_text_it_writes() {
            let grouped = |name: &str, around_measure: bool| {
                let mut s = sheet(name, "SUM", "MAX", "ROW(\"g\", [s])");
                for v in s.module.iter_mut().flat_map(|m| &mut m.variants) {
                    let QueryVariant::Served { template: t, .. } = v else {
                        continue;
                    };
                    let [TemplateSegment::Text { text }] = t.segments.as_slice() else {
                        continue;
                    };
                    let (define, evaluate) = text.split_at(text.find("EVALUATE").unwrap());
                    let optional = |text: &str| TemplateSegment::Optional {
                        when: Vec::new(),
                        segments: vec![TemplateSegment::Text {
                            text: text.to_owned(),
                        }],
                    };
                    let rest = TemplateSegment::Text {
                        text: evaluate.to_owned(),
                    };
                    t.segments = if around_measure {
                        let measure = define.strip_prefix("DEFINE\n").unwrap();
                        vec![
                            TemplateSegment::Text {
                                text: "DEFINE\n".to_owned(),
                            },
                            optional(measure),
                            rest,
                        ]
                    } else {
                        vec![
                            TemplateSegment::Text {
                                text: define.to_owned(),
                            },
                            optional("    VAR __f =\n        1\n"),
                            rest,
                        ]
                    };
                }
                s
            };
            let p = plan(vec![
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                grouped("v", false),
                grouped("m", true),
            ]);
            assert_eq!(requests(&p), [vec!["x", "v"], vec!["m"]]);
        }

        #[test]
        fn a_request_holds_at_most_one_raising_statement() {
            let raising = |name: &str| {
                sheet(
                    name,
                    "SUM",
                    "MAX",
                    "ROW(\"r\", IF([s] > 0, 1, ERROR(\"no\")))",
                )
            };
            let p = plan(vec![
                raising("r1"),
                sheet("x", "SUM", "MAX", "ROW(\"a\", [s])"),
                raising("r2"),
                sheet("y", "SUM", "MAX", "ROW(\"b\", [s])"),
            ]);
            assert_eq!(requests(&p), [vec!["x", "y", "r1"], vec!["r2"]]);
        }
    }
    #[test]
    fn may_raise_reads_calls_of_error() {
        assert!(may_raise(B));
        assert!(!may_raise(A));
        assert!(!may_raise(
            "EVALUATE ROW(\"ERROR(\", IFERROR(1, 2), [ERROR(x)], 'ERROR('[a])"
        ));
    }
}
