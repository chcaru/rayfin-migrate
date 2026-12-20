#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The query modules over every synthetic fixture of every lane (`fixtures/*.twb`), with and
//! without the relationships experiment: planning modules changes no saved plan, each
//! module rendered in the saved state is the emitted query, and every state of the
//! conformance set renders the planner's own query for that state, or is unserved where the
//! planner blocks. The fixtures' own tests say what each form is; this says that wherever a
//! parameter's value reaches the text, it is a slot.

use std::io::Cursor;
use std::path::PathBuf;

use rfm_ir::plan::{DataPlan, InputValue, Literal, QueryVariant, WorksheetPlan};
use rfm_ir::semantic::SemanticModel;
use rfm_plan::dax::DaxError;
use rfm_plan::requests::StatementSource;
use rfm_plan::template::{self, Rendering};
use rfm_plan::{Clock, Experiments, NameMap, PlanOptions, plan_with, plan_without_modules};
use rfm_tableau::{Limits, extract, read};

/// Every `.twb` fixture, by file name, sorted.
fn fixtures() -> Vec<(String, SemanticModel, NameMap)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "twb"))
        .collect();
    paths.sort();
    assert!(paths.len() >= 13, "{paths:?}");
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let xml = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\r\n", "\n");
            let raw = read(Cursor::new(xml.as_bytes()), &name, &Limits::default()).unwrap();
            let workbook = extract(&raw).unwrap().workbook;
            let resolution = rfm_resolve::resolve(&workbook);
            (name, resolution.model, NameMap::synthetic(&workbook))
        })
        .collect()
}

fn experiments() -> [Experiments; 2] {
    [
        Experiments::default(),
        Experiments {
            relationships: false,
            ..Experiments::default()
        },
    ]
}

fn without_modules(plan: &DataPlan) -> Vec<WorksheetPlan> {
    plan.worksheets
        .iter()
        .cloned()
        .map(|mut w| {
            w.module = None;
            // A blocked worksheet's hand-off names the columns of the final model, to which
            // modules add derived columns.
            w.finishing = None;
            for c in &mut w.controls {
                c.module = None;
            }
            for t in &mut w.totals {
                t.module = None;
            }
            w
        })
        .collect()
}

#[test]
fn modules_change_no_saved_plan_and_render_it_in_every_fixture() {
    let options = PlanOptions::default();
    let mut planned = 0;
    let mut with_parameters = 0;
    let mut fused = 0;
    for (name, model, names) in fixtures() {
        for experiment in experiments() {
            let with = plan_with(&model, &names, &options, &experiment);
            let without = plan_without_modules(&model, &names, &options, &experiment);
            assert_eq!(
                without_modules(&with.plan),
                without_modules(&without.plan),
                "{name}"
            );
            assert_eq!(
                serde_json::to_string(&with.diagnostics).unwrap(),
                serde_json::to_string(&without.diagnostics).unwrap(),
                "{name}"
            );
            for w in &with.plan.worksheets {
                let (Some(q), Some(m)) = (&w.query, &w.module) else {
                    assert!(
                        w.query.is_none() && w.module.is_none(),
                        "{name}: {}",
                        w.name
                    );
                    continue;
                };
                planned += 1;
                if !m.inputs.is_empty() {
                    with_parameters += 1;
                }
                assert!(
                    matches!(m.variants.first(), Some(QueryVariant::Served { .. })),
                    "{name}: {}",
                    w.name
                );
                let saved = template::state_of(&model, &with.plan.inputs, m).unwrap();
                let Rendering::Query(text) =
                    template::render(&with.plan.inputs, m, &saved).unwrap()
                else {
                    panic!("{name}: {} unserved in its saved state", w.name);
                };
                assert_eq!(text, rfm_plan::dax::query(q).unwrap(), "{name}: {}", w.name);
            }
            // The saved state's fused queries are those of the plan without modules, and each
            // group's module renders its query for its members in the saved state.
            let strip = |plan: &DataPlan| {
                let mut fused = plan.fused.clone();
                for f in &mut fused {
                    f.module = None;
                }
                fused
            };
            assert_eq!(strip(&with.plan), without.plan.fused, "{name}");
            for f in &with.plan.fused {
                let m = f.module.as_ref().expect("a fused query has a module");
                let saved: template::State = m
                    .inputs
                    .iter()
                    .map(|i| {
                        let input = template::input(&with.plan.inputs, &i.input).unwrap();
                        let value: rfm_ir::plan::InputValue = match input {
                            rfm_ir::plan::PlanInput::Parameter { default, .. }
                            | rfm_ir::plan::PlanInput::Clock { default, .. } => {
                                default.clone().into()
                            }
                            rfm_ir::plan::PlanInput::Filter { default, .. } => {
                                default.clone().into()
                            }
                        };
                        (i.input.clone(), value)
                    })
                    .collect();
                let template::FusedRendering::Query { text, members } =
                    template::render_fused(&with.plan.inputs, m, &saved).unwrap()
                else {
                    panic!("{name}: {} unfused in its saved state", f.name);
                };
                assert_eq!(
                    text,
                    rfm_plan::dax::query(&f.query).unwrap(),
                    "{name}: {}",
                    f.name
                );
                assert_eq!(members, f.members.as_slice(), "{name}: {}", f.name);
                fused += 1;
            }
        }
    }
    assert!(fused >= 20, "{fused}");
    assert!(planned > 200, "{planned}");
    assert!(with_parameters > 40, "{with_parameters}");
}

#[test]
fn every_conformance_state_of_every_fixture_renders_the_planners_query() {
    let options = PlanOptions::default();
    let mut states = 0;
    for (name, model, names) in fixtures() {
        for experiment in experiments() {
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            let cases =
                template::conformance(&model, &names, (&options, &experiment), &plan, &[]).cases;
            let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
            assert!(disagree.is_empty(), "{name}: {disagree:#?}");
            states += cases.len();
        }
    }
    assert!(states > 500, "{states}");
}

/// A variant carries its result's columns but not its grains: the app draws every variant of a
/// module with the panes of the saved state. So in every state the planner plans a worksheet
/// in, its query has the saved state's grains, each drawing the same panes; a state that moved
/// a pane to another grain would need the grains in the variant.
#[test]
fn every_state_of_a_module_draws_the_saved_states_panes() {
    let options = PlanOptions::default();
    let mut checked = 0;
    let mut with_grains = 0;
    for (name, model, names) in fixtures() {
        for experiment in experiments() {
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            for w in &plan.worksheets {
                let (Some(q), Some(m)) = (&w.query, &w.module) else {
                    continue;
                };
                if m.inputs.is_empty() {
                    continue;
                }
                let panes = |q: &rfm_ir::plan::QueryPlan| -> Vec<Vec<usize>> {
                    q.grains.iter().map(|g| g.panes.clone()).collect()
                };
                let saved = panes(q);
                for (label, state) in template::conformance_states(&plan.inputs, m) {
                    let Ok((model_in, options_in)) = template::in_state(&model, &options, &state)
                    else {
                        continue;
                    };
                    let Some(planned) = rfm_plan::plan_under(
                        &model_in,
                        &names,
                        &options_in,
                        &experiment,
                        &plan,
                        &w.worksheet,
                    ) else {
                        continue;
                    };
                    let Some(other) = &planned.query else {
                        continue;
                    };
                    checked += 1;
                    if !saved.is_empty() {
                        with_grains += 1;
                    }
                    assert_eq!(panes(other), saved, "{name}: {} [{label}]", w.name);
                }
            }
        }
    }
    assert!(checked > 400 && with_grains > 0, "{checked} {with_grains}");
}

/// Where the kit's renderer is held to the planner without a corpus: every fixture's modules
/// that read an input, each with its conformance states and what the planner's renderer has for
/// each (a text, an unserved check, or an error), and the literal forms. `packages/kit` tests its
/// renderer against this file; `RFM_UPDATE_KIT_CONFORMANCE=1` rewrites it. Planned under a reading of
/// the clock, so that the modules that read it (`clock_variants.twb`) are held too: their states are
/// the readings `template::clock_values` checks (midnight, the last second of a day, 29 February,
/// a year's end). Every module as the planner wrote it, filter inputs included, in every one of
/// its conformance states; and the filter slot forms' table (`filterForms`, the states that test
/// normalisation and the size limit) with the limit itself (`maxFilterValues`), and the generator
/// `many` of each type with the planner's values at some indices (`manyForms`).
#[test]
fn kit_conformance_artifact_is_current() {
    use serde_json::{Value, json};
    let options = PlanOptions {
        clock: rfm_plan::Clock::parse_rfc3339("2024-03-15T10:20:30Z"),
        ..PlanOptions::default()
    };
    let mut workbooks = Vec::new();
    for (name, model, names) in fixtures() {
        let plan = plan_with(&model, &names, &options, &Experiments::default()).plan;
        let mut modules = Vec::new();
        for w in &plan.worksheets {
            let Some(module) = w.module.as_ref() else {
                continue;
            };
            if module.inputs.is_empty() {
                continue;
            }
            let mut states = template::conformance_states(&plan.inputs, module);
            // A value not of the first input's type: the renderer refuses the state.
            if let Some((_, saved)) = states.first().cloned() {
                let first = &module.inputs[0].input;
                let mut wrong = saved;
                let odd = match wrong.get(first) {
                    Some(InputValue::Value(Literal::String { .. })) => {
                        Literal::Integer { value: 1 }
                    }
                    _ => Literal::String {
                        value: "1".to_owned(),
                    },
                };
                wrong.insert(first.clone(), odd.into());
                states.push(("wrong type".to_owned(), wrong));
            }
            let mut texts: Vec<String> = Vec::new();
            let cases: Vec<Value> = states
                .into_iter()
                .map(|(label, state)| {
                    let outcome = match template::render(&plan.inputs, module, &state) {
                        Ok(Rendering::Query(text)) => {
                            let at = texts.iter().position(|t| *t == text).unwrap_or_else(|| {
                                texts.push(text);
                                texts.len() - 1
                            });
                            json!({ "rendered": at })
                        }
                        Ok(Rendering::Empty) => json!({ "empty": true }),
                        Ok(Rendering::Unserved(constructs))
                            if constructs == [template::FILTER_SIZE] =>
                        {
                            // Past the size limit, before any variant: the first such input.
                            let id = module
                                .inputs
                                .iter()
                                .filter_map(|m| plan.inputs.iter().find(|i| i.id() == m.input))
                                .find(|i| template::past_size(&[*i], &state).unwrap_or(false))
                                .unwrap()
                                .id();
                            json!({ "unserved": {
                                "check": format!("module:{id} size"),
                                "constructs": constructs,
                            } })
                        }
                        Ok(Rendering::Unserved(_)) => {
                            let check = template::unserved_check(module, &state).unwrap();
                            json!({ "unserved": check })
                        }
                        Err(e) => json!({ "error": e.to_string() }),
                    };
                    let mut case = json!({ "label": label, "state": state });
                    case.as_object_mut()
                        .unwrap()
                        .extend(outcome.as_object().unwrap().clone());
                    case
                })
                .collect();
            modules.push(json!({
                "worksheet": w.name,
                "module": module,
                "texts": texts,
                "cases": cases,
            }));
        }
        // The assembler's module test runs the generated fused and request modules over these
        // (packages/assembler/src/__tests__/module.test.ts). Every case agrees (the two tests
        // above), so a case records the module's answer alone.
        let rules = (&options, &Experiments::default());
        let index = |texts: &mut Vec<String>, text: Option<String>| {
            text.map(|text| {
                texts.iter().position(|t| *t == text).unwrap_or_else(|| {
                    texts.push(text);
                    texts.len() - 1
                })
            })
        };
        let (fused_cases, fused_excess) =
            template::fused_conformance(&model, &names, rules, &plan, &[]);
        assert!(fused_excess.is_empty(), "{name}: {fused_excess:?}");
        let mut fused = Vec::new();
        for f in &plan.fused {
            let Some(module) = &f.module else { continue };
            // Each text with the members it answers (`members[i]` for `texts[i]`), once;
            // `worksheets`: the group's members in the plan's order, which send their own
            // statements where it is unfused.
            let worksheets: Vec<_> = f.members.iter().map(|m| &m.worksheet).collect();
            let mut unit = json!({
                "fused": f.name,
                "worksheets": worksheets,
                "module": module,
                "texts": [],
                "members": [],
            });
            let mut cases: Vec<Value> = Vec::new();
            for c in fused_cases.iter().filter(|c| c.fused == f.name) {
                assert!(c.agrees(), "{name}: {c:#?}");
                let rendered = c
                    .rendered
                    .as_ref()
                    .map(|text| hold_text(&mut unit, text, Some(json!(c.rendered_members))));
                cases.push(json!({ "label": c.label, "state": c.state, "rendered": rendered }));
            }
            unit["cases"] = json!(cases);
            fused.push(unit);
        }
        // A request's text is its statements' texts joined by `combine`: each statement's text by
        // reference into its worksheet's or fused group's `texts` (appended there when no case
        // of its own renders it), or, for a statement of a unit that reads no input and so has no
        // entry or of a total, into `fixedTexts`; the joined text by its digest.
        let mut requests = Vec::new();
        let mut fixed_texts: Vec<String> = Vec::new();
        let (request_cases, request_excess) =
            rfm_plan::requests::request_conformance(&model, &names, rules, &plan, &[]);
        assert!(request_excess.is_empty(), "{name}: {request_excess:?}");
        for dashboard in &plan.requests {
            for request in &dashboard.requests {
                let cases: Vec<Value> = request_cases
                    .iter()
                    .filter(|c| c.dashboard == dashboard.dashboard && c.request == request.name)
                    .map(|c| {
                        assert!(c.agrees(), "{name}: {c:#?}");
                        let issued =
                            rfm_plan::requests::request_statements(&plan, request, &c.state)
                                .unwrap();
                        let texts: Vec<&str> = issued.iter().map(|(_, t)| t.as_str()).collect();
                        let joined = (!texts.is_empty())
                            .then(|| rfm_plan::requests::combine(&texts).unwrap().text);
                        assert_eq!(joined, c.rendered, "{name}: {}", c.label);
                        let statements: Vec<Value> = issued
                            .iter()
                            .map(|(source, text)| {
                                let unit = match source {
                                    StatementSource::Worksheet { worksheet } => {
                                        let sheet = plan
                                            .worksheets
                                            .iter()
                                            .find(|w| &w.worksheet == worksheet)
                                            .unwrap();
                                        modules
                                            .iter_mut()
                                            .find(|m| m["worksheet"] == json!(sheet.name))
                                    }
                                    StatementSource::Fused { fused: f, .. } => {
                                        fused.iter_mut().find(|g| g["fused"] == json!(f))
                                    }
                                    // A total's texts are held with the request.
                                    StatementSource::Total { .. } => None,
                                };
                                let mut s = serde_json::to_value(source).unwrap();
                                let fields = s.as_object_mut().unwrap();
                                // A fused statement's members are its text's (`members`).
                                let answered = fields.remove("members");
                                let (key, at) = match unit {
                                    Some(unit) => ("text", hold_text(unit, text, answered)),
                                    None => {
                                        assert!(answered.is_none(), "{name}: {source:?}");
                                        let at = index(&mut fixed_texts, Some(text.clone()));
                                        ("fixedText", at.unwrap())
                                    }
                                };
                                fields.insert(key.to_owned(), json!(at));
                                s
                            })
                            .collect();
                        json!({
                            "label": c.label,
                            "state": c.state,
                            "statements": statements,
                            "digest": joined.map(|t| sha256(&t)),
                        })
                    })
                    .collect();
                requests.push(json!({
                    "dashboard": dashboard.dashboard,
                    "request": request,
                    "cases": cases,
                }));
            }
        }
        if !modules.is_empty() || !fused.is_empty() || !requests.is_empty() {
            workbooks.push(json!({
                "fixture": name,
                "inputs": plan.inputs,
                "modules": modules,
                "fused": fused,
                "requests": requests,
                "fixedTexts": fixed_texts,
            }));
        }
    }
    let mut artifact = json!({
        "about": "Generated by crates/plan/tests/modules.rs (kit_conformance_artifact_is_current); RFM_UPDATE_KIT_CONFORMANCE=1 rewrites it. Do not edit. Each case's state is written as conformance.json writes it (rfm_plan::conformance, format 2): bases[case.base] with the inputs of case.state replaced, each value an index into values; readConformanceStates in packages/kit expands it.",
        "literalForms": template::literal_forms(),
        "filterForms": template::filter_forms(),
        "maxFilterValues": template::MAX_FILTER_VALUES,
        "manyForms": many_forms(),
        "requestJoin": "A request case's text is its statements' texts (each its worksheet's or fused group's texts[text], or the workbook's fixedTexts[fixedText] for one that reads no input or a total's, in order; a fused statement answers its group's members[text]) joined by rfm_plan::requests::combine: one statement is its own text; several share one DEFINE of their measures, each once in the order first defined, then each statement's EVALUATE in order, its own variables moved into it before a RETURN, and its ORDER BY; the text is not held, its SHA-256 (hex, of the UTF-8 text) is the case's digest, null when it issues no statement.",
        "workbooks": workbooks,
    });
    compact_states(&mut artifact);
    let text = rfm_plan::conformance::text(&artifact).unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/kit/src/dax/__fixtures__/conformance.json");
    if std::env::var_os("RFM_UPDATE_KIT_CONFORMANCE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == text,
        "{} is stale: rerun with RFM_UPDATE_KIT_CONFORMANCE=1",
        path.display()
    );
}

/// The generator `many` of every type that has one, as the writer folds a list one past the
/// limit (`rfm_plan::conformance::fold_many`), with the planner's own values at a few indices:
/// the kit's reader must expand each to exactly these. For values and for tuples.
fn many_forms() -> serde_json::Value {
    use rfm_ir::plan::ScalarType;
    let n = template::MAX_FILTER_VALUES + 1;
    let mut forms = Vec::new();
    for t in [
        ScalarType::Integer,
        ScalarType::Real,
        ScalarType::String,
        ScalarType::Date,
        ScalarType::DateTime,
    ] {
        let from = template::many_origin(t).unwrap();
        let values: Vec<Literal> = (0..n)
            .map(|i| template::many_value(&from, i).unwrap())
            .collect();
        let at: Vec<usize> = vec![0, 1, 59, 365, n - 1];
        let expected: Vec<serde_json::Value> = at
            .iter()
            .map(|&i| serde_json::json!([i, values[i]]))
            .collect();
        let rest = serde_json::json!({"kind": "integer", "value": 7});
        let folded = rfm_plan::conformance::fold_many(
            serde_json::json!({"kind": "in", "values": values}),
            n - 1,
        );
        let rows: Vec<serde_json::Value> = values
            .iter()
            .map(|v| serde_json::json!([v, rest]))
            .collect();
        let tuples = rfm_plan::conformance::fold_many(
            serde_json::json!({"kind": "tuples", "rows": rows}),
            n - 1,
        );
        assert_eq!(folded["values"]["kind"], "many", "{t:?}");
        assert_eq!(tuples["rows"]["kind"], "many", "{t:?}");
        forms.push(serde_json::json!({
            "type": t,
            "values": folded,
            "tuples": tuples,
            "at": expected,
        }));
    }
    serde_json::Value::Array(forms)
}

/// Two renderings agree: the same text, unserved by the same constructs, or both refused.
fn assert_same(
    whole: &Result<Rendering, DaxError>,
    specialised: &Result<Rendering, DaxError>,
    at: &str,
) {
    match (whole, specialised) {
        (Ok(Rendering::Query(a)), Ok(Rendering::Query(b))) => assert_eq!(a, b, "{at}"),
        (Ok(Rendering::Unserved(a)), Ok(Rendering::Unserved(b))) => assert_eq!(a, b, "{at}"),
        (Err(_), Err(_)) => {}
        (a, b) => panic!("{at}: the module renders {a:?}, specialised {b:?}"),
    }
}

/// Specialising a module for some of its inputs, then rendering it for the others, is rendering
/// the module for the whole state: over every conformance state of every fixture, fixing the
/// filter inputs (what the app reads today) and, separately, every other input.
#[test]
fn a_specialised_module_renders_as_the_module_in_every_conformance_state() {
    let options = PlanOptions {
        clock: rfm_plan::Clock::parse_rfc3339("2024-03-15T10:20:30Z"),
        ..PlanOptions::default()
    };
    let mut checked = 0;
    for (name, model, names) in fixtures() {
        for experiment in experiments() {
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            let filters = template::filter_defaults(&plan.inputs);
            for w in &plan.worksheets {
                let Some(module) = &w.module else { continue };
                for (label, full) in template::conformance_states(&plan.inputs, module) {
                    let whole = template::render(&plan.inputs, module, &full);
                    for fix_filters in [true, false] {
                        let (fixed, rest): (template::State, template::State) = full
                            .clone()
                            .into_iter()
                            .partition(|(id, _)| filters.contains_key(id) == fix_filters);
                        let specialised = match template::specialise(&plan.inputs, module, &fixed) {
                            Ok(m) => m,
                            Err(e) => {
                                assert!(whole.is_err(), "{name}: {} {label}: {e}", w.name);
                                checked += 1;
                                continue;
                            }
                        };
                        let part = template::render(&plan.inputs, &specialised, &rest);
                        assert_same(&whole, &part, &format!("{name}: {} {label}", w.name));
                        checked += 1;
                    }
                }
            }
        }
    }
    eprintln!("specialisation: {checked} cases");
    assert!(checked > 1000, "{checked}");
}

/// Without a clock and with one (under which the worksheets that read it plan, and a group
/// whose members read it has the clock among its inputs).
#[test]
fn every_conformance_state_of_every_fused_module_renders_the_planners_fused_query() {
    let clocked = PlanOptions {
        clock: Clock::parse_rfc3339("2024-03-15T10:20:30Z"),
        ..PlanOptions::default()
    };
    let (mut states, mut unfused, mut fewer, mut clock_states) = (0, 0, 0, 0);
    for (name, model, names) in fixtures() {
        for (options, experiment) in [PlanOptions::default(), clocked]
            .into_iter()
            .flat_map(|o| experiments().map(|e| (o, e)))
        {
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            let (cases, _) =
                template::fused_conformance(&model, &names, (&options, &experiment), &plan, &[]);
            let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
            assert!(disagree.is_empty(), "{name}: {disagree:#?}");
            states += cases.len();
            clock_states += cases
                .iter()
                .filter(|c| {
                    c.label != "saved"
                        && c.state.keys().any(|k| k.starts_with("clock:"))
                        && c.members.is_some()
                })
                .count();
            for c in &cases {
                let all = plan
                    .fused
                    .iter()
                    .find(|f| f.name == c.fused)
                    .unwrap()
                    .members
                    .len();
                match &c.members {
                    None => unfused += 1,
                    Some(m) if m.len() < all => fewer += 1,
                    Some(_) => {}
                }
            }
        }
    }
    eprintln!(
        "fused conformance: {states} states, {unfused} unfused, {fewer} fewer, {clock_states} at a clock reading"
    );
    // Some states are unfused, and some fuse fewer members than the saved state.
    assert!(states >= 40, "{states}");
    assert!(unfused > 0 && fewer > 0, "{unfused} {fewer}");
    // A group reads the clock, and fuses at readings other than the saved one.
    assert!(clock_states > 1, "{clock_states}");
}

/// Every fixture's requests render in their saved state as the grouping's check planned them:
/// the planner splits none ([`rfm_plan::requests::split_refused`]).
#[test]
fn no_fixtures_request_is_split_in_its_saved_state() {
    for (name, model, names) in fixtures() {
        let plan = plan_with(
            &model,
            &names,
            &PlanOptions::default(),
            &Experiments::default(),
        )
        .plan;
        let grouped = rfm_plan::requests::plan_requests(
            &plan,
            &rfm_plan::requests::dashboards_of(&model, &plan),
        );
        assert_eq!(plan.requests, grouped, "{name}");
        for request in plan.requests.iter().flat_map(|d| &d.requests) {
            assert!(
                rfm_plan::requests::saved_request(&model, &plan, request).is_ok(),
                "{name}: {}",
                request.name
            );
        }
    }
}

/// The requests as an app may send them keep every issuer in order, the statements of totals
/// among them (an app leaves out those its sheets do not draw), and they conform as the plan's do.
#[test]
fn the_apps_requests_keep_the_totals_and_conform() {
    let mut totals = 0;
    for (name, model, names) in fixtures() {
        let options = PlanOptions::default();
        let plan = plan_with(&model, &names, &options, &Experiments::default()).plan;
        let app = rfm_plan::requests::app_requests(&plan);
        let issuers = |p: &DataPlan| -> Vec<(String, rfm_ir::plan::RequestIssuer)> {
            p.requests
                .iter()
                .flat_map(|d| &d.requests)
                .flat_map(|r| r.issuers.iter().map(|i| (r.name.clone(), i.clone())))
                .collect()
        };
        assert_eq!(issuers(&app), issuers(&plan), "{name}");
        let (cases, _) = rfm_plan::requests::request_conformance(
            &model,
            &names,
            (&options, &Experiments::default()),
            &app,
            &[],
        );
        for c in &cases {
            assert!(c.agrees(), "{name}: {c:#?}");
            totals += c
                .statements
                .iter()
                .filter(|s| matches!(s, StatementSource::Total { .. }))
                .count();
        }
    }
    assert!(totals > 0, "no fixture's request has a total");
}

/// Each request of every fixture's plan, without a clock and with one, rendered in its states
/// equals the planner's statements for the state combined: in states where a fused group is
/// unfused (its members' own statements), and at clock readings other than the saved one.
#[test]
fn every_conformance_state_of_every_request_renders_the_planners_statements() {
    let clocked = PlanOptions {
        clock: Clock::parse_rfc3339("2024-03-15T10:20:30Z"),
        ..PlanOptions::default()
    };
    let (mut states, mut several, mut unfused, mut clock_states) = (0, 0, 0, 0);
    let mut fused_parts = 0;
    for (name, model, names) in fixtures() {
        for (options, experiment) in [PlanOptions::default(), clocked]
            .into_iter()
            .flat_map(|o| experiments().map(|e| (o, e)))
        {
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            let (cases, _) = rfm_plan::requests::request_conformance(
                &model,
                &names,
                (&options, &experiment),
                &plan,
                &[],
            );
            let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
            assert!(disagree.is_empty(), "{name}: {disagree:#?}");
            states += cases.len();
            for c in &cases {
                if c.statements.len() > 1 {
                    several += 1;
                }
                // The parts are the rendered request's statements, and a fused one's members are
                // the group's: what an app that leaves a sheet out combines in their place.
                assert_eq!(c.parts.len(), c.statements.len(), "{name}: {c:#?}");
                if let Some(rendered) = &c.rendered {
                    let texts: Vec<&str> = c.parts.iter().map(|p| p.text.as_str()).collect();
                    let combined = rfm_plan::requests::combine(&texts).unwrap().text;
                    assert_eq!(&combined, rendered, "{name}: {}", c.label);
                }
                for (part, statement) in c.parts.iter().zip(&c.statements) {
                    if let rfm_plan::requests::StatementSource::Fused { fused, .. } = statement {
                        let group = plan.fused.iter().find(|f| &f.name == fused).unwrap();
                        let members: Vec<_> = part.members.iter().map(|m| &m.worksheet).collect();
                        let planned: Vec<_> = group.members.iter().map(|m| &m.worksheet).collect();
                        assert_eq!(members, planned, "{name}: {fused}");
                        fused_parts += 1;
                    } else {
                        assert!(part.members.is_empty(), "{name}: {part:#?}");
                    }
                }
                let request = plan
                    .requests
                    .iter()
                    .flat_map(|d| &d.requests)
                    .find(|r| r.name == c.request)
                    .unwrap();
                // A fused issuer whose group the state does not fuse.
                let unfused_here = request.issuers.iter().any(|i| match i {
                    rfm_ir::plan::RequestIssuer::Fused { fused, .. } => !c.statements.iter().any(
                        |s| matches!(s, rfm_plan::requests::StatementSource::Fused { fused: f, .. } if f == fused),
                    ),
                    rfm_ir::plan::RequestIssuer::Worksheet { .. }
                    | rfm_ir::plan::RequestIssuer::Total { .. } => false,
                });
                if unfused_here {
                    unfused += 1;
                }
                if c.label != "saved" && c.state.keys().any(|k| k.starts_with("clock:")) {
                    clock_states += 1;
                }
            }
        }
    }
    eprintln!(
        "request conformance: {states} states, {several} several, {unfused} unfused, {clock_states} at a clock reading"
    );
    assert!(states >= 40, "{states}");
    assert!(
        several > 0 && unfused > 0 && clock_states > 1 && fused_parts > 0,
        "{several} {unfused} {clock_states} {fused_parts}"
    );
}

/// The work of checking a plan's modules, fused modules and requests by state is linear in the
/// states checked: each check restores the plan's designs once and puts the model in each of
/// its states once, whatever the number of worksheets, statements or states. A workbook of 110
/// planned worksheets took 209 s in its request check when each statement of each state
/// restored the designs and entered the state again.
#[test]
fn checking_modules_by_state_restores_the_designs_once_and_enters_each_state_once() {
    let (mut cases, mut replanned) = (0, 0);
    for (name, model, names) in fixtures() {
        for experiment in experiments() {
            let options = PlanOptions::default();
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            let rules = (&options, &experiment);

            rfm_plan::work::reset();
            let module_cases = template::conformance(&model, &names, rules, &plan, &[]).cases;
            let work = rfm_plan::work::get();
            assert_eq!(work.designs_restored, 1, "{name}: modules: {work:?}");
            assert!(
                work.states_entered <= module_cases.len() as u64,
                "{name}: modules: {work:?}"
            );

            rfm_plan::work::reset();
            let (fused_cases, _) = template::fused_conformance(&model, &names, rules, &plan, &[]);
            let work = rfm_plan::work::get();
            assert_eq!(work.designs_restored, 1, "{name}: fused: {work:?}");
            assert!(
                work.states_entered <= fused_cases.len() as u64,
                "{name}: fused: {work:?}"
            );

            rfm_plan::work::reset();
            let (request_cases, _) =
                rfm_plan::requests::request_conformance(&model, &names, rules, &plan, &[]);
            let work = rfm_plan::work::get();
            assert_eq!(work.designs_restored, 1, "{name}: requests: {work:?}");
            // A case's worksheet statements share one entry into its state; a fused statement
            // enters it for its group.
            let statements: usize = request_cases.iter().map(|c| c.statements.len()).sum();
            assert!(
                work.states_entered <= statements as u64,
                "{name}: requests: {work:?}"
            );
            cases += module_cases.len() + fused_cases.len() + request_cases.len();
            replanned += work.sheets_replanned;
        }
    }
    assert!(cases > 100 && replanned > 40, "{cases} {replanned}");
}

/// The fused and the request checks taken together, as `migrate plan` takes them, give what
/// each gives alone, make each fused query's planner once (it builds the whole module to read
/// the bounds), and plan a statement that several requests issue in one state once. A
/// workbook of 110 planned worksheets spent 54 s in its fused check and 200 s in its request
/// check when each made every fused planner again and planned each request's statements anew.
#[test]
fn checking_fused_queries_and_requests_together_makes_each_fused_planner_once() {
    let (mut planners, mut statements) = (0, 0);
    for (name, model, names) in fixtures() {
        for experiment in experiments() {
            let options = PlanOptions::default();
            let plan = plan_with(&model, &names, &options, &experiment).plan;
            let rules = (&options, &experiment);
            let fused = template::fused_conformance(&model, &names, rules, &plan, &[]);
            let requests =
                rfm_plan::requests::request_conformance(&model, &names, rules, &plan, &[]);

            rfm_plan::work::reset();
            let both = rfm_plan::requests::fused_and_request_conformance(
                &model,
                &names,
                rules,
                &plan,
                &[],
            );
            let work = rfm_plan::work::get();
            assert_eq!(both, (fused, requests), "{name}");
            assert_eq!(work.designs_restored, 1, "{name}: {work:?}");
            let modules = plan.fused.iter().filter(|f| f.module.is_some()).count();
            assert!(work.fused_planners <= modules as u64, "{name}: {work:?}");
            let distinct: std::collections::BTreeSet<(String, String)> = both
                .1
                .0
                .iter()
                .flat_map(|c| {
                    let state = serde_json::to_string(&c.state).unwrap();
                    c.statements
                        .iter()
                        .map(move |s| (state.clone(), serde_json::to_string(s).unwrap()))
                })
                .collect();
            assert!(
                work.statements_planned <= distinct.len() as u64,
                "{name}: {work:?} {}",
                distinct.len()
            );
            planners += work.fused_planners;
            statements += work.statements_planned;
        }
    }
    // No fixture has a statement that two requests issue in one state: the bound on statements
    // holds here as an equality, and the saving is measured on the census's workbooks.
    assert!(planners > 10 && statements > 40, "{planners} {statements}");
}

/// Entering a state of a filter input asks only the filters that input could set which input
/// sets them, so its cost does not grow with the model's other filters. A workbook of 136
/// worksheets spent about 350 ms in each of its 2,800 states asking every filter of the model,
/// each answer looking through every filter for its group: 400 s to plan.
#[test]
fn entering_a_filter_state_does_not_ask_the_model_s_other_filters() {
    let mut checked = 0;
    for (name, model, names) in fixtures() {
        let options = PlanOptions::default();
        let plan = plan_with(&model, &names, &options, &Experiments::default()).plan;
        let Some(first) = model.filters.first() else {
            continue;
        };
        let mut wider = model.clone();
        for i in 0..50 {
            let mut unrelated = first.clone();
            unrelated.id =
                rfm_ir::NodeId::parse(&format!("{}~unrelated{i}", first.id)).expect("a filter id");
            unrelated.group = None;
            wider.filters.push(unrelated);
        }
        for input in &plan.inputs {
            let rfm_ir::plan::PlanInput::Filter { id, .. } = input else {
                continue;
            };
            let state: template::State = [(
                id.clone(),
                InputValue::Filter(rfm_ir::plan::FilterPredicate::All),
            )]
            .into();
            let asked = |m: &SemanticModel| {
                rfm_plan::work::reset();
                let entered = template::in_state(m, &options, &state).is_ok();
                (entered, rfm_plan::work::get().filters_tested)
            };
            let (narrow, wide) = (asked(&model), asked(&wider));
            assert!(narrow.0, "{name}: {id}");
            assert_eq!(narrow, wide, "{name}: {id}");
            checked += 1;
        }
    }
    assert!(checked >= 5, "{checked}");
}

/// Entering a state of a filter control shared by a filter group looks the group up once, however
/// many worksheets share it: each member asked which input sets it looked again through the
/// model's filters for its control and for every other member's, a cost in the square of the
/// members. A workbook whose filters are shared by 136 worksheets (one holding each control, the
/// others sharing it) spent 300 ms in each state.
#[test]
fn entering_a_shared_control_s_state_looks_its_group_up_once() {
    let mut checked = 0;
    for (name, model, names) in fixtures() {
        let options = PlanOptions::default();
        let plan = plan_with(&model, &names, &options, &Experiments::default()).plan;
        for input in &plan.inputs {
            let rfm_ir::plan::PlanInput::Filter {
                id,
                source: rfm_ir::plan::FilterSource::Control { filters, .. },
                ..
            } = input
            else {
                continue;
            };
            let Some(member) = filters
                .iter()
                .filter_map(|f| model.filter(f))
                .find(|f| f.group.is_some())
            else {
                continue;
            };
            let state: template::State = [(
                id.clone(),
                InputValue::Filter(rfm_ir::plan::FilterPredicate::All),
            )]
            .into();
            let scans = |copies: usize| {
                let mut wider = model.clone();
                for i in 0..copies {
                    let mut copy = member.clone();
                    copy.id = rfm_ir::NodeId::parse(&format!("{}~copy{i}", member.id))
                        .expect("a filter id");
                    copy.drivers.control = false;
                    wider.filters.push(copy);
                }
                wider.filters.sort_by(|a, b| a.id.cmp(&b.id));
                rfm_plan::work::reset();
                let entered = template::in_state(&wider, &options, &state);
                assert!(entered.is_ok(), "{name}: {id}: {:?}", entered.err());
                rfm_plan::work::get().filter_scans
            };
            let (s0, s40) = (scans(0), scans(40));
            assert!(
                s0 <= 2 && s40 == s0,
                "{name}: {id}: {s0} and {s40} passes over the filters with 0 and 40 more members"
            );
            checked += 1;
        }
    }
    assert!(checked >= 1, "{checked}");
}

/// The worksheets of a workbook share their inputs' states, and checking their modules enters
/// each state once, not once per worksheet: a workbook of 110 modules over the same eight shared
/// controls copied its model about 3,500 times in its check.
#[test]
fn checking_modules_enters_a_state_shared_by_worksheets_once() {
    let mut shared = 0;
    for (name, model, names) in fixtures() {
        let options = PlanOptions::default();
        let experiment = Experiments::default();
        let plan = plan_with(&model, &names, &options, &experiment).plan;
        rfm_plan::work::reset();
        let cases =
            template::conformance(&model, &names, (&options, &experiment), &plan, &[]).cases;
        let entered = rfm_plan::work::get().states_entered;
        let distinct: std::collections::BTreeSet<String> =
            cases.iter().map(|c| format!("{:?}", c.state)).collect();
        if distinct.len() > template::Entered::KEPT {
            continue;
        }
        assert!(
            entered <= distinct.len() as u64,
            "{name}: {entered} entries into {} states",
            distinct.len()
        );
        if distinct.len() < cases.len() {
            shared += 1;
        }
    }
    assert!(shared >= 1, "{shared}");
}

/// The SHA-256 of a text, as lowercase hexadecimal.
fn sha256(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The index of `text` in `unit`'s `texts`, appended when absent; for a fused group's, with
/// the members it answers at the same index of its `members`, which must agree when held.
/// The artifact's states written by index, as `conformance.json` writes them
/// ([`rfm_plan::conformance::Compactor`]): one base per module, fused group and request.
fn compact_states(artifact: &mut serde_json::Value) {
    let mut compactor = rfm_plan::conformance::Compactor::new(template::MAX_FILTER_VALUES);
    for workbook in artifact["workbooks"].as_array_mut().unwrap() {
        for list in ["modules", "fused", "requests"] {
            for unit in workbook[list].as_array_mut().unwrap() {
                let mut base = serde_json::Map::new();
                for case in unit["cases"].as_array_mut().unwrap() {
                    compactor.case(case.as_object_mut().unwrap(), &mut base);
                }
            }
        }
    }
    compactor.finish(artifact);
}

fn hold_text(
    unit: &mut serde_json::Value,
    text: &str,
    members: Option<serde_json::Value>,
) -> usize {
    let texts = unit["texts"].as_array_mut().unwrap();
    let at = texts.iter().position(|t| t == text).unwrap_or_else(|| {
        texts.push(serde_json::json!(text));
        texts.len() - 1
    });
    if let Some(members) = members {
        let held = unit["members"].as_array_mut().unwrap();
        match held.get(at) {
            Some(h) => assert_eq!(h, &members, "{text}"),
            None => held.push(members),
        }
    }
    at
}
