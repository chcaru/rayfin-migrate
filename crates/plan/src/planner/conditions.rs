//! Condition filters (rule 11 of `filters.rs`): "Filter > Condition > By formula" on a
//! dimension.
//!
//! Tableau evaluates the condition once per member of the filtered field, at the filter's own
//! stage (stage 3 beside top-N filters and FIXED values, stage 2 when the filter is marked as
//! context, stage 1 in a data source filter), and keeps the members for which it is true: a
//! condition that is false or null drops the member. A condition that reads only the filtered
//! field's own value and parameters is a pure function of the member, so it keeps exactly the
//! rows where it holds on the row's value of the field: a row filter. Its stage then matters
//! only for what sees it, as for a set on the Filters shelf (rule 10): at stage 3 neither top-N
//! filters nor FIXED values do, and neither sees a dimension filter either, so it is planned as
//! one, at [`Stage::DimensionFilter`]; marked as context it is a context filter; in a data
//! source filter it is a [`RowFilter`] of the model table.
//!
//! The condition is lowered in the state planned, so a parameter it reads is its value in that
//! state, and the filter's parameter site records the read; a conjunct that compares the field
//! with exactly a parameter's value names it ([`QueryFilter::parameter`]). Each conjunct is a
//! filter of its own ([`Sheet::conjunct_filters`]): a comparison of a number or a date with a
//! constant is a range (`<` and `>` on an integer or a date as the inclusive bound one step
//! in; null fails the bound as it fails the comparison), `=` and `<>` of a number, a date or a
//! boolean with one a member list, anything else (text included) a boolean column kept at
//! `true`. A condition constant in this state keeps
//! every row or none ([`Sheet::constant_filter`]).
//!
//! Everything else blocks under `conditionFilter:<form>`: set by an action (`action`), tested
//! on a selection that is not every member (`members`), not resolved (`unresolved`), reading an
//! aggregate, a level-of-detail value or a table calculation (`aggregate`: computed per member
//! over the rows, which no rule plans yet), reading another field (`field`), on a derivation of
//! the field (`derivation`), not a boolean (`type`), and a data source filter whose condition
//! reads a parameter (`dataSourceParameter`: the staged table would hold its value in one state).
//!
//! Two forms are planned only under [`Experiments::conditions`](super::options::Experiments):
//! no capture has judged them, so they block by name until one does. A condition that reads a
//! parameter (`parameter`) needs a scenario that changes it; one that reads text (`text`),
//! planned as a staged boolean column for a literal (compared in Spark, binary) and as `EXACT`
//! against a parameter, needs a field whose values differ only by case.

use rfm_ir::plan::{FilterPredicate, Literal, QueryFilter, RowFilter, ScalarType};
use rfm_ir::semantic::{
    CalcLevel, CalcStatus, FieldKind, FilterInfo, FilterKind, FilterScope, InstanceDerivation,
    Stage,
};

use super::options::Deviation;
use super::param_filters::Conjuncts;
use super::worksheet::Sheet;
use crate::blockers as b;
use crate::expr::{eval_const, field_label, parameters_in};

impl<'a> Sheet<'a> {
    /// Rule 11: the query filters of a condition filter; `None`, with nothing recorded, for
    /// any other filter. A data source filter's row filter goes to the design and leaves no
    /// query filter.
    pub(super) fn condition_filter(&mut self, filter: &'a FilterInfo) -> Option<Vec<QueryFilter>> {
        let FilterKind::Condition { tested, .. } = &filter.kind else {
            return None;
        };
        let node = Some(&filter.id);
        if let FilterScope::Extract { .. } = filter.scope {
            return Some(Vec::new());
        }
        let Some(stage) = filter.stage else {
            self.block(
                b::UNDECIDED_FILTER.raise(),
                node,
                "the filter's stage is undecided",
            );
            return Some(Vec::new());
        };
        let model = self.model;
        let own = filter.field.field.as_ref();
        let refusal = if !filter.drivers.actions.is_empty() {
            Some(("action", "a condition filter set by an action".to_owned()))
        } else if tested.as_deref() != Some("level-members") {
            Some((
                "members",
                format!(
                    "the condition is tested on a '{}' selection, not on every member",
                    tested.as_deref().unwrap_or("(absent)")
                ),
            ))
        } else {
            None
        };
        if let Some((member, message)) = refusal {
            self.block(b::CONDITION_FILTER.member(member), node, message);
            return Some(Vec::new());
        }
        let Some(calc) = filter
            .condition
            .as_deref()
            .filter(|c| c.status == CalcStatus::Resolved && c.expr.is_some())
        else {
            self.block(
                b::CONDITION_FILTER.member("unresolved"),
                node,
                "the condition does not resolve",
            );
            return Some(Vec::new());
        };
        if calc.level != Some(CalcLevel::RowLevel) || calc.lod.in_closure {
            self.block(
                b::CONDITION_FILTER.member("aggregate"),
                node,
                "the condition reads an aggregate, a level-of-detail value or a table \
                 calculation, computed per member over its rows",
            );
            return Some(Vec::new());
        }
        let other = calc.references.iter().any(|r| {
            r.target.as_ref().is_none_or(|id| {
                Some(id) != own
                    && model
                        .field(id)
                        .is_none_or(|f| f.kind != FieldKind::Parameter)
            })
        });
        if other {
            self.block(
                b::CONDITION_FILTER.member("field"),
                node,
                "the condition reads a field other than the filtered one",
            );
            return Some(Vec::new());
        }
        let Some(instance) = filter
            .field
            .instance
            .as_ref()
            .and_then(|id| model.instance(id))
        else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                "the filtered field has no column instance",
            );
            return Some(Vec::new());
        };
        if instance.derivation != InstanceDerivation::None {
            self.block(
                b::CONDITION_FILTER.member("derivation"),
                node,
                format!(
                    "a condition on a {} of the field",
                    instance.derivation.family()
                ),
            );
            return Some(Vec::new());
        }
        let Some(field) = own.and_then(|id| model.field(id)) else {
            self.block(
                b::UNRESOLVED_FILTER_FIELD.raise(),
                node,
                "the filtered field does not resolve",
            );
            return Some(Vec::new());
        };
        let stage = match (&filter.scope, stage) {
            (FilterScope::DataSource { .. }, _) => Stage::DataSourceFilter,
            (_, Stage::ContextFilter) => Stage::ContextFilter,
            (_, Stage::FixedAndTopN | Stage::DimensionFilter) => Stage::DimensionFilter,
            (_, other) => {
                self.block(
                    b::MEMBER_FILTER_STAGE.member(format_args!("{other:?}")),
                    node,
                    format!("a condition filter at stage {other:?} is not planned"),
                );
                return Some(Vec::new());
            }
        };
        let mark = self.lowering.params.mark();
        let Some(row) = self.lowering.calc_row(field, calc) else {
            return Some(Vec::new());
        };
        if row.value_type != ScalarType::Boolean {
            self.block(
                b::CONDITION_FILTER.member("type"),
                node,
                format!(
                    "the condition is a {:?} value, not a boolean",
                    row.value_type
                ),
            );
            return Some(Vec::new());
        }
        let reads_parameter =
            !parameters_in(&row).is_empty() || !self.lowering.read_since(mark).is_empty();
        if stage == Stage::DataSourceFilter && reads_parameter {
            self.block(
                b::CONDITION_FILTER.member("dataSourceParameter"),
                node,
                "a data source filter whose condition reads a parameter: the staged table \
                 would hold the condition at the parameter's value in one state",
            );
            return Some(Vec::new());
        }
        if !self.conditions {
            let refusal = if reads_parameter {
                Some((
                    "parameter",
                    "a condition that reads a parameter: no capture has judged the form yet",
                ))
            } else if reads_text(&row) {
                Some((
                    "text",
                    "a condition that reads text: no capture has judged how it compares case",
                ))
            } else {
                None
            };
            if let Some((member, message)) = refusal {
                self.block(b::CONDITION_FILTER.member(member), node, message);
                return Some(Vec::new());
            }
        }
        let ignored = match stage {
            Stage::DataSourceFilter => Deviation::DatasourceFilterIgnored,
            Stage::ContextFilter => Deviation::ContextFilterIgnored,
            _ => Deviation::ConditionFilterIgnored,
        };
        if matches!(
            self.options.deviation,
            Some(d) if d == ignored || d == Deviation::ConditionFilterIgnored
        ) {
            return Some(Vec::new());
        }
        let base = field_label(field);
        let label = format!("{base} (condition)");
        let represents = [&instance.id, &field.id];
        if stage == Stage::DataSourceFilter {
            self.condition_rows(filter, row, &label, &base, &represents, mark);
            return Some(Vec::new());
        }
        let how = Conjuncts {
            label: &label,
            tested_label: Some(&base),
            represents: &represents,
            stage,
            mark,
            literals: true,
        };
        let mut out = if let Some(constant) = eval_const(&row) {
            self.constant_filter(filter, &row, &constant, &how)
                .unwrap_or_default()
        } else {
            self.conjunct_filters(filter, row, &how)
        };
        if self.options.deviation == Some(Deviation::ConditionKeepsNull) {
            for f in out.iter_mut().filter(|f| f.computed.is_none()) {
                f.predicate =
                    keeping_null(std::mem::replace(&mut f.predicate, FilterPredicate::All));
            }
        }
        Some(out)
    }

    /// Rule 11 in a data source filter: each query filter the condition would be, as a row
    /// filter of the model table (rule 1). No part is a text range: a range is planned only on
    /// a number or a date.
    fn condition_rows(
        &mut self,
        filter: &'a FilterInfo,
        row: rfm_ir::plan::TypedExpr,
        label: &str,
        base: &str,
        represents: &[&rfm_ir::NodeId],
        mark: crate::expr::Mark,
    ) {
        let parts = if let Some(constant) = eval_const(&row) {
            if matches!(constant, rfm_ir::plan::Literal::Boolean { value: true }) {
                return;
            }
            vec![QueryFilter {
                filter: filter.id.clone(),
                stage: Stage::DataSourceFilter,
                column: self.column(&row, label, represents),
                predicate: FilterPredicate::Empty,
                interactive: false,
                origin: super::filters::origin(self.model, filter),
                parameter: None,
                computed: None,
                input: None,
                order: None,
            }]
        } else {
            let how = Conjuncts {
                label,
                tested_label: Some(base),
                represents,
                stage: Stage::DataSourceFilter,
                mark,
                literals: true,
            };
            self.conjunct_filters(filter, row, &how)
        };
        let rows = &mut self.design.row_filters;
        if rows.iter().any(|r| r.filter == filter.id) {
            return;
        }
        let keeps_null = self.options.deviation == Some(Deviation::ConditionKeepsNull);
        for part in parts {
            let predicate = if keeps_null && part.computed.is_none() {
                keeping_null(part.predicate)
            } else {
                part.predicate
            };
            rows.push(RowFilter {
                filter: filter.id.clone(),
                column: part.column.column,
                predicate,
            });
        }
        rows.sort_by(|a, b| a.filter.cmp(&b.filter));
    }
}

/// Whether any part of `e` is text: the field, a parameter, a literal or a function's value.
fn reads_text(e: &rfm_ir::plan::TypedExpr) -> bool {
    let mut text = false;
    crate::functions::visit(e, &mut |x| text |= x.value_type == ScalarType::String);
    text
}

/// The deviation `condition-keeps-null`: the predicate also keeps the rows where the condition
/// is null. A range keeps null; a boolean column kept at `true` keeps everything but `false`.
fn keeping_null(predicate: FilterPredicate) -> FilterPredicate {
    match predicate {
        FilterPredicate::Range { min, max, .. } => FilterPredicate::Range {
            min,
            max,
            keep_null: true,
        },
        FilterPredicate::In { values, ranges }
            if ranges.is_empty() && values == [Literal::Boolean { value: true }] =>
        {
            FilterPredicate::NotIn {
                values: vec![Literal::Boolean { value: false }],
                ranges,
            }
        }
        p => p,
    }
}
