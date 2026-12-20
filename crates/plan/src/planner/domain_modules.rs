//! Each filter control's domain as a query module: a template over the worksheet's inputs but
//! the control's own (`docs/spikes/filters.md`, sixth pass, "Domain modules").
//!
//! A domain is planned from the worksheet's query in a state (rules D1 to D3,
//! [`super::controls`]), so its module follows the worksheet's: each served variant of the
//! worksheet's module serves a query plan, and the control's domain planned from that plan is
//! the domain module's variant for the same states. The domain module never reads its own
//! input: the tests on it are dropped, which is exact when the variants they told apart have the
//! same domain (rows and marks domains leave the control's own filter out). Where they do not,
//! the domain depends on what the control itself selects, and the module serves no state
//! (`filterControl:ownInput`). A database domain reads no worksheet filter: one fixed query.
//! A worksheet state the module leaves unserved leaves the domain unserved, for the same
//! constructs.

use std::collections::BTreeSet;

use rfm_ir::plan::{
    ControlPlan, DomainForm, FilterPredicate, InputTest, ModuleInput, ModuleStatus, QueryModule,
    QueryPlan, QueryTemplate, QueryVariant, TemplateSegment, VariantCase, WorksheetPlan,
};
use rfm_ir::semantic::SemanticModel;

use super::controls;
use super::design::Design;
use super::options::Deviation;
use crate::blockers as b;
use crate::dax;

/// What one variant of a domain module does.
#[derive(Clone, PartialEq, Eq)]
enum Outcome {
    Served(QueryTemplate, Vec<rfm_ir::plan::ResultColumn>),
    Empty,
    Unserved(Vec<String>),
}

/// Sets the domain module of every control of `plan` that has a domain query, `served` being
/// the query plans the served variants of the worksheet's module serve (the saved one among
/// them), planned against `designs`.
pub(super) fn add(
    model: &SemanticModel,
    deviation: Option<Deviation>,
    designs: &[Design],
    plan: &mut WorksheetPlan,
    served: &[QueryPlan],
) {
    let Some(module) = plan.module.clone() else {
        return;
    };
    // Each served plan, by its template.
    let planned: Vec<(QueryTemplate, &QueryPlan)> = served
        .iter()
        .filter_map(|query| {
            let (template, _) = dax::query_template_with(query, deviation).ok()?;
            Some((template, query))
        })
        .collect();
    let modules: Vec<Option<QueryModule>> = {
        let cx = Cx {
            model,
            deviation,
            designs,
            plan: &*plan,
        };
        plan.controls
            .iter()
            .map(|control| cx.domain_module(control, &module, &planned))
            .collect()
    };
    for (control, module) in plan.controls.iter_mut().zip(modules) {
        control.module = module;
    }
}

struct Cx<'a> {
    model: &'a SemanticModel,
    deviation: Option<Deviation>,
    designs: &'a [Design],
    plan: &'a WorksheetPlan,
}

impl Cx<'_> {
    /// The domain module of `control`, from the worksheet's `module` and the plan each of its
    /// served variants' templates serves; `None` when the control has no domain query.
    fn domain_module(
        &self,
        control: &ControlPlan,
        module: &QueryModule,
        planned: &[(QueryTemplate, &QueryPlan)],
    ) -> Option<QueryModule> {
        let saved = control.query.as_ref()?;
        if saved.form == DomainForm::Database {
            let (template, _) = dax::query_template_with(&saved.plan, self.deviation).ok()?;
            return Some(finish(
                module,
                vec![(
                    Outcome::Served(template, saved.plan.result.clone()),
                    Vec::new(),
                )],
            ));
        }
        let own = control.input.as_deref();
        let mut entries: Vec<(Outcome, Vec<VariantCase>, bool)> = Vec::new();
        for variant in &module.variants {
            let reads_own = own.is_some_and(|own| {
                variant
                    .when()
                    .iter()
                    .any(|c| c.tests.iter().any(|t| test_input(t) == own))
            });
            let when: Vec<VariantCase> = variant
                .when()
                .iter()
                .map(|c| VariantCase {
                    tests: c
                        .tests
                        .iter()
                        .filter(|t| Some(test_input(t)) != own)
                        .cloned()
                        .collect(),
                })
                .collect();
            let query = match variant {
                QueryVariant::Empty { .. } => {
                    entries.push((Outcome::Empty, when, reads_own));
                    continue;
                }
                QueryVariant::Served { template, .. } => {
                    planned.iter().find(|(t, _)| t == template).map(|(_, q)| *q)
                }
                QueryVariant::Unserved { constructs, .. } => {
                    entries.push((Outcome::Unserved(constructs.clone()), when, reads_own));
                    continue;
                }
            };
            let Some(query) = query else {
                let construct = b::FILTER_CONTROL.member("variants").name().to_owned();
                entries.push((Outcome::Unserved(vec![construct]), when, reads_own));
                continue;
            };
            // Rule D2 reads a relevant domain from the marks when a measure filter removes
            // groups: where a measure filter's input decides that, the domain differs between
            // the states in which every such input keeps all and the others.
            let measured: BTreeSet<String> = query
                .measure_filters
                .iter()
                .filter_map(|m| m.input.as_ref())
                .map(|u| u.id.clone())
                .filter(|id| Some(id.as_str()) != own)
                .collect();
            let fewer = self.outcome(control, &with_measure_inputs(query, &measured, false));
            if !measured.is_empty() {
                let all = self.outcome(control, &with_measure_inputs(query, &measured, true));
                if all != fewer {
                    let keep: Vec<InputTest> = measured
                        .iter()
                        .map(|input| InputTest::KeepsAll {
                            input: input.clone(),
                            outcome: true,
                        })
                        .collect();
                    let cases = if when.is_empty() {
                        vec![VariantCase { tests: keep }]
                    } else {
                        when.iter()
                            .map(|c| VariantCase {
                                tests: c.tests.iter().chain(&keep).cloned().collect(),
                            })
                            .collect()
                    };
                    entries.push((all, cases, reads_own));
                }
            }
            entries.push((fewer, when, reads_own));
        }
        if depends_on_own(&entries) {
            return Some(QueryModule {
                status: ModuleStatus::Partial,
                inputs: Vec::new(),
                variants: vec![QueryVariant::Unserved {
                    when: Vec::new(),
                    constructs: vec![b::FILTER_CONTROL.member("ownInput").name().to_owned()],
                }],
            });
        }
        let entries = entries.into_iter().map(|(o, w, _)| (o, w)).collect();
        Some(finish(module, entries))
    }

    /// The domain of `control` planned from the worksheet's `query`.
    fn outcome(&self, control: &ControlPlan, query: &QueryPlan) -> Outcome {
        let mut state = self.plan.clone();
        state.query = Some(query.clone());
        let controls = controls::controls(self.model, &state, self.designs, self.deviation);
        match controls.into_iter().find(|c| c.filter == control.filter) {
            Some(ControlPlan {
                query: Some(domain),
                ..
            }) => match dax::query_template_with(&domain.plan, self.deviation) {
                Ok((t, _)) => Outcome::Served(t, domain.plan.result),
                Err(_) => {
                    Outcome::Unserved(vec![b::FILTER_CONTROL.member("emit").name().to_owned()])
                }
            },
            Some(blocked) => {
                let constructs: BTreeSet<String> = blocked
                    .blockers
                    .iter()
                    .map(|b| b.construct.clone())
                    .collect();
                Outcome::Unserved(constructs.into_iter().collect())
            }
            None => Outcome::Unserved(vec![b::FILTER_CONTROL.member("variants").name().to_owned()]),
        }
    }
}

/// `query` with each measure filter that one of `inputs` sets keeping every mark (`all`), or
/// keeping fewer where it keeps every mark (otherwise). Its template is the same in every
/// state of the inputs; only which domain rule applies changes.
fn with_measure_inputs(query: &QueryPlan, inputs: &BTreeSet<String>, all: bool) -> QueryPlan {
    let mut out = query.clone();
    for m in &mut out.measure_filters {
        let Some(u) = m.input.as_ref().filter(|u| inputs.contains(&u.id)) else {
            continue;
        };
        if all {
            m.predicate = FilterPredicate::All;
        } else if m.predicate == FilterPredicate::All {
            m.predicate = crate::template::keeps_fewer(u.shape, &m.predicate);
        }
    }
    out
}
/// Whether dropping the tests on the control's own input changes which outcome a state gets:
/// two variants with different outcomes, one of them told apart by the own input, whose cases
/// without those tests can hold together.
fn depends_on_own(entries: &[(Outcome, Vec<VariantCase>, bool)]) -> bool {
    entries.iter().enumerate().any(|(i, (a, wa, ra))| {
        entries[i + 1..]
            .iter()
            .any(|(b, wb, rb)| (*ra || *rb) && a != b && overlap(wa, wb))
    })
}

/// Whether some state can pass a case of `a` and a case of `b` (empty: every state).
fn overlap(a: &[VariantCase], b: &[VariantCase]) -> bool {
    let all = [VariantCase { tests: Vec::new() }];
    let a = if a.is_empty() { &all[..] } else { a };
    let b = if b.is_empty() { &all[..] } else { b };
    a.iter().any(|ca| {
        b.iter().any(|cb| {
            !ca.tests
                .iter()
                .any(|x| cb.tests.iter().any(|y| contradicts(x, y)))
        })
    })
}

/// Whether no state passes both tests (`false` when it cannot tell).
fn contradicts(x: &InputTest, y: &InputTest) -> bool {
    match (x, y) {
        (
            InputTest::KeepsAll {
                input: i,
                outcome: a,
            },
            InputTest::KeepsAll {
                input: j,
                outcome: b,
            },
        )
        | (
            InputTest::HasNull {
                input: i,
                outcome: a,
            },
            InputTest::HasNull {
                input: j,
                outcome: b,
            },
        ) => i == j && a != b,
        (
            InputTest::OneOf {
                input: i,
                values: a,
            },
            InputTest::OneOf {
                input: j,
                values: b,
            },
        ) => i == j && !a.iter().any(|v| b.contains(v)),
        (
            InputTest::Compare {
                input: i,
                op: oa,
                value: va,
                outcome: a,
            },
            InputTest::Compare {
                input: j,
                op: ob,
                value: vb,
                outcome: b,
            },
        ) => i == j && oa == ob && va == vb && a != b,
        _ => false,
    }
}

fn test_input(test: &InputTest) -> &str {
    match test {
        InputTest::OneOf { input, .. }
        | InputTest::Compare { input, .. }
        | InputTest::KeepsAll { input, .. }
        | InputTest::HasNull { input, .. }
        | InputTest::IsEmpty { input, .. } => input,
    }
}

/// The module of `entries`: one served variant serving every state when every variant serves
/// the same query; otherwise the variants in order. Its inputs are those its variants read
/// (slots and tests), each with the worksheet's module's effect.
fn finish(worksheet: &QueryModule, entries: Vec<(Outcome, Vec<VariantCase>)>) -> QueryModule {
    let first = entries.first().map(|(o, _)| o.clone());
    let variants: Vec<QueryVariant> = match first {
        Some(Outcome::Served(template, result))
            if entries.iter().all(|(o, _)| Some(o) == first.as_ref()) =>
        {
            vec![QueryVariant::Served {
                when: Vec::new(),
                template,
                result,
            }]
        }
        _ => entries
            .into_iter()
            .map(|(outcome, when)| match outcome {
                Outcome::Served(template, result) => QueryVariant::Served {
                    when,
                    template,
                    result,
                },
                Outcome::Empty => QueryVariant::Empty { when },
                Outcome::Unserved(constructs) => {
                    debug_assert!(!constructs.is_empty(), "an unserved domain names nothing");
                    QueryVariant::Unserved { when, constructs }
                }
            })
            .collect(),
    };
    let mut read = BTreeSet::new();
    for variant in &variants {
        for case in variant.when() {
            read.extend(case.tests.iter().map(|t| test_input(t).to_owned()));
        }
        if let QueryVariant::Served { template, .. } = variant {
            slots(&template.segments, &mut read);
        }
    }
    let inputs = read
        .into_iter()
        .map(|input| {
            let effect = worksheet
                .inputs
                .iter()
                .find(|m| m.input == input)
                .map_or(rfm_ir::plan::ParameterEffectKind::Literal, |m| m.effect);
            ModuleInput { input, effect }
        })
        .collect();
    let status = if variants
        .iter()
        .any(|v| matches!(v, QueryVariant::Unserved { .. }))
    {
        ModuleStatus::Partial
    } else {
        ModuleStatus::Complete
    };
    QueryModule {
        status,
        inputs,
        variants,
    }
}

/// The inputs `segments` read: slots and optional groups' tests.
fn slots(segments: &[TemplateSegment], out: &mut BTreeSet<String>) {
    for segment in segments {
        match segment {
            TemplateSegment::Text { .. } => {}
            TemplateSegment::Slot { input, .. } => {
                out.insert(input.clone());
            }
            TemplateSegment::Optional { when, segments } => {
                out.extend(when.iter().map(|t| test_input(t).to_owned()));
                slots(segments, out);
            }
        }
    }
}
