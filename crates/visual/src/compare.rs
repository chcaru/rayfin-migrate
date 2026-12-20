//! The plan compared with Tableau's report of the rendered views.

use std::collections::BTreeMap;

use rfm_ir::oracle::{OracleCapture, SpecField, VisualSpecification};
use rfm_ir::semantic::SemanticModel;
use rfm_ir::visual::{
    Comparison, ComparisonSummary, Disagreement, DisagreementKind, FieldUse, InferenceAccuracy,
    InferenceMiss, KindCount, MarkType, ReportStatus, ShelfPlan, VisualPlans, WorksheetComparison,
    WorksheetPlan,
};

use crate::context::report_key;
use crate::report::{self, channel_from_report, report_mark_name};

/// A field as compared: its reference and whether it is continuous.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    reference: String,
    continuous: bool,
}

fn reported_key(field: &SpecField) -> Key {
    Key {
        reference: field.field_id.clone().unwrap_or_else(|| field.name.clone()),
        continuous: field.column_type.as_deref() == Some("continuous"),
    }
}

fn planned_key(model: &SemanticModel, field: &FieldUse) -> Key {
    Key {
        reference: report_key(model, field),
        continuous: field.continuous,
    }
}

fn join(keys: &[Key]) -> String {
    keys.iter()
        .map(|k| {
            format!(
                "{}{}",
                k.reference,
                if k.continuous { "(c)" } else { "(d)" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Compares every plan with the report in the capture.
#[must_use]
pub fn compare(plans: &VisualPlans, model: &SemanticModel, capture: &OracleCapture) -> Comparison {
    let mut worksheets = Vec::with_capacity(plans.worksheets.len());
    let mut summary = ComparisonSummary::default();
    let mut kinds: BTreeMap<DisagreementKind, u32> = BTreeMap::new();
    let mut misses: BTreeMap<(MarkType, String), u32> = BTreeMap::new();
    for plan in &plans.worksheets {
        summary.planned += 1;
        let (status, spec) = report::find(Some(capture), &plan.name);
        let mut disagreements = Vec::new();
        if let Some(spec) = spec {
            summary.with_report += 1;
            compare_one(model, plan, spec, &mut disagreements);
            infer_accuracy(plan, spec, &mut summary.inference, &mut misses);
            if disagreements.is_empty() {
                summary.agreeing += 1;
            }
            for d in &disagreements {
                *kinds.entry(d.kind).or_default() += 1;
            }
        }
        worksheets.push(WorksheetComparison {
            worksheet: plan.id.clone(),
            report: status,
            disagreements,
        });
    }
    summary.disagreements = kinds
        .into_iter()
        .map(|(kind, count)| KindCount { kind, count })
        .collect();
    summary.inference.misses = misses
        .into_iter()
        .map(|((inferred, reported), count)| InferenceMiss {
            inferred,
            reported,
            count,
        })
        .collect();
    Comparison {
        worksheets,
        summary,
    }
}

fn infer_accuracy(
    plan: &WorksheetPlan,
    spec: &VisualSpecification,
    accuracy: &mut InferenceAccuracy,
    misses: &mut BTreeMap<(MarkType, String), u32>,
) {
    if spec.marks.len() != plan.layers.len() {
        return;
    }
    for (layer, card) in plan.layers.iter().zip(&spec.marks) {
        let Some(inferred) = layer.inferred_mark else {
            continue;
        };
        accuracy.cards += 1;
        if report_mark_name(inferred) == card.primitive_type {
            accuracy.agreeing += 1;
        } else {
            *misses
                .entry((inferred, card.primitive_type.clone()))
                .or_default() += 1;
        }
    }
}

fn compare_one(
    model: &SemanticModel,
    plan: &WorksheetPlan,
    spec: &VisualSpecification,
    out: &mut Vec<Disagreement>,
) {
    compare_shelf(
        model,
        &plan.table.rows,
        &spec.row_fields,
        DisagreementKind::RowFields,
        out,
    );
    compare_shelf(
        model,
        &plan.table.columns,
        &spec.column_fields,
        DisagreementKind::ColumnFields,
        out,
    );
    if spec.marks.len() != plan.layers.len() {
        out.push(Disagreement {
            kind: DisagreementKind::LayerCount,
            layer: None,
            channel: None,
            reported: Some(spec.marks.len().to_string()),
            planned: Some(plan.layers.len().to_string()),
        });
    }
    for (layer, card) in plan.layers.iter().zip(&spec.marks) {
        let planned_mark = report_mark_name(layer.mark);
        if planned_mark != card.primitive_type {
            out.push(Disagreement {
                kind: DisagreementKind::MarkType,
                layer: Some(layer.index),
                channel: None,
                reported: Some(card.primitive_type.clone()),
                planned: Some(planned_mark.to_owned()),
            });
        }
        let mut reported: BTreeMap<String, Vec<Key>> = BTreeMap::new();
        for encoding in &card.encodings {
            let Some(field) = &encoding.field else {
                continue;
            };
            let name = channel_from_report(&encoding.channel)
                .map_or_else(|| encoding.channel.clone(), |c| c.as_str().to_owned());
            reported.entry(name).or_default().push(reported_key(field));
        }
        let mut planned: BTreeMap<String, Vec<Key>> = BTreeMap::new();
        for binding in &layer.channels {
            planned
                .entry(binding.channel.as_str().to_owned())
                .or_default()
                .push(planned_key(model, &binding.field));
        }
        let names: std::collections::BTreeSet<&String> =
            reported.keys().chain(planned.keys()).collect();
        for name in names {
            let empty = Vec::new();
            let r = reported.get(name).unwrap_or(&empty);
            let p = planned.get(name).unwrap_or(&empty);
            for i in 0..r.len().max(p.len()) {
                let (kind, rk, pk) = match (r.get(i), p.get(i)) {
                    (Some(a), Some(b)) if a.reference != b.reference => {
                        (DisagreementKind::ChannelField, Some(a), Some(b))
                    }
                    (Some(a), Some(b)) if a.continuous != b.continuous => {
                        (DisagreementKind::Continuity, Some(a), Some(b))
                    }
                    (Some(a), None) => (DisagreementKind::MissingChannel, Some(a), None),
                    (None, Some(b)) => (DisagreementKind::ExtraChannel, None, Some(b)),
                    _ => continue,
                };
                out.push(Disagreement {
                    kind,
                    layer: Some(layer.index),
                    channel: Some(name.clone()),
                    reported: rk.map(|k| join(std::slice::from_ref(k))),
                    planned: pk.map(|k| join(std::slice::from_ref(k))),
                });
            }
        }
    }
}

fn compare_shelf(
    model: &SemanticModel,
    shelf: &ShelfPlan,
    reported: &[SpecField],
    kind: DisagreementKind,
    out: &mut Vec<Disagreement>,
) {
    let reported: Vec<Key> = reported.iter().map(reported_key).collect();
    let planned_discrete: Vec<Key> = shelf
        .headers
        .iter()
        .map(|h| planned_key(model, &h.field))
        .collect();
    let planned_continuous: Vec<Key> = shelf
        .slots
        .iter()
        .flat_map(|s| s.axes.iter())
        .map(|a| planned_key(model, &a.field))
        .collect();
    let reported_discrete: Vec<Key> = reported.iter().filter(|k| !k.continuous).cloned().collect();
    let reported_continuous: Vec<Key> = reported.iter().filter(|k| k.continuous).cloned().collect();
    if reported_discrete == planned_discrete && reported_continuous == planned_continuous {
        return;
    }
    let mut a: Vec<&str> = reported.iter().map(|k| k.reference.as_str()).collect();
    let mut b: Vec<&str> = planned_discrete
        .iter()
        .chain(&planned_continuous)
        .map(|k| k.reference.as_str())
        .collect();
    a.sort_unstable();
    b.sort_unstable();
    let planned: Vec<Key> = planned_discrete
        .iter()
        .chain(&planned_continuous)
        .cloned()
        .collect();
    if a == b {
        let before = out.len();
        for r in &reported {
            if let Some(p) = planned.iter().find(|p| p.reference == r.reference)
                && p.continuous != r.continuous
            {
                out.push(Disagreement {
                    kind: DisagreementKind::Continuity,
                    layer: None,
                    channel: None,
                    reported: Some(join(std::slice::from_ref(r))),
                    planned: Some(join(std::slice::from_ref(p))),
                });
            }
        }
        if out.len() > before {
            return;
        }
    }
    out.push(Disagreement {
        kind,
        layer: None,
        channel: None,
        reported: Some(join(&reported)),
        planned: Some(join(&planned)),
    });
}

/// Whether the report has the worksheet; see [`ReportStatus`].
#[must_use]
pub fn report_status(capture: Option<&OracleCapture>, worksheet: &str) -> ReportStatus {
    report::find(capture, worksheet).0
}
