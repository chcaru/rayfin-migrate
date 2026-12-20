//! Diagnostics: one per blocker, naming its construct, one per worksheet saying whether it
//! was planned, one per reason a total of a planned worksheet is left out, one per sorted
//! header of a planned worksheet whose value per member is left out, and one per filter action
//! whose selection the plan does not apply to some planned targets.

use std::collections::BTreeSet;

use rfm_ir::plan::{PlanInput, UnservedAction, WorksheetPlan};
use rfm_ir::{Diagnostic, Diagnostics, SupportLevel};

use crate::codes;

/// One warning for an on-select filter action whose selection the plan does not apply to some
/// planned targets: every selection there is unserved.
pub(super) fn report_unserved_action(unserved: &UnservedAction, diagnostics: &mut Diagnostics) {
    let blocker = crate::blockers::UNSERVED_ACTION
        .member(unserved.reason.as_str())
        .at(Some(&unserved.action), unserved.detail.clone());
    diagnostics.push(
        Diagnostic::warning(
            blocker.code,
            format!(
                "{}: a selection is not applied to {} planned target(s), which leave it \
                 unserved: {} ({})",
                unserved.caption,
                unserved.targets.len(),
                blocker.message,
                blocker.construct
            ),
        )
        .with_support(SupportLevel::Unsupported)
        .with_node(unserved.action.clone()),
    );
}

pub(super) fn report(plan: &WorksheetPlan, diagnostics: &mut Diagnostics) {
    for b in &plan.blockers {
        let node = b.node.clone().unwrap_or_else(|| plan.worksheet.clone());
        diagnostics.push(
            Diagnostic::warning(
                b.code.clone(),
                format!("{}: {} ({})", plan.name, b.message, b.construct),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(node),
        );
    }
    if plan.query.is_some() {
        diagnostics.push(
            Diagnostic::info(codes::PLANNED, format!("{}: planned", plan.name))
                .with_node(plan.worksheet.clone()),
        );
        for w in &plan.warnings {
            diagnostics.push(
                Diagnostic::warning(
                    w.code.clone(),
                    format!(
                        "{}: planned, over budget: {} ({})",
                        plan.name, w.message, w.construct
                    ),
                )
                .with_support(SupportLevel::Exact)
                .with_node(w.node.clone().unwrap_or_else(|| plan.worksheet.clone())),
            );
        }
        for (_, b) in super::totals::left_out(plan) {
            diagnostics.push(
                Diagnostic::warning(
                    b.code.clone(),
                    format!(
                        "{}: a total is left out and not drawn: {} ({})",
                        plan.name, b.message, b.construct
                    ),
                )
                .with_support(SupportLevel::Unsupported)
                .with_node(b.node.clone().unwrap_or_else(|| plan.worksheet.clone())),
            );
        }
        for left_out in &plan.order_values_left_out {
            let b = &left_out.reason;
            diagnostics.push(
                Diagnostic::warning(
                    b.code.clone(),
                    format!(
                        "{}: a header sorted by a field gets no value per member, and the app \
                         orders it by the query's rows where their values do not give the \
                         order: {} ({})",
                        plan.name, b.message, b.construct
                    ),
                )
                .with_support(SupportLevel::Unsupported)
                .with_node(left_out.header.clone()),
            );
        }
    } else if let Some(nothing) = &plan.nothing {
        diagnostics.push(
            Diagnostic::info(
                codes::PLANNED,
                format!(
                    "{}: planned; shows nothing in this state, no request ({})",
                    plan.name,
                    nothing.reason.as_str()
                ),
            )
            .with_node(plan.worksheet.clone()),
        );
    } else {
        let constructs: BTreeSet<&str> =
            plan.blockers.iter().map(|b| b.construct.as_str()).collect();
        diagnostics.push(
            Diagnostic::warning(
                codes::BLOCKED,
                format!(
                    "{}: not planned; blocked by {}",
                    plan.name,
                    constructs.into_iter().collect::<Vec<_>>().join(", ")
                ),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(plan.worksheet.clone()),
        );
    }
}

/// One warning per note of what a parameter input's saved document does not hold.
pub(super) fn report_inputs(inputs: &[PlanInput], diagnostics: &mut Diagnostics) {
    for input in inputs {
        let PlanInput::Parameter {
            parameter,
            caption,
            unread,
            ..
        } = input
        else {
            continue;
        };
        for u in unread {
            diagnostics.push(
                Diagnostic::warning(
                    codes::UNREAD_PARAMETER,
                    format!("{caption}: {} ({})", u.message, u.construct),
                )
                .with_support(SupportLevel::Approximate)
                .with_node(parameter.clone()),
            );
        }
    }
}
