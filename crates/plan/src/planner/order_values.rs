//! The value that orders a header's members by a field (`view-shape.md`, "The order of a
//! header's members by a field").
//!
//! Tableau orders the members of a header sorted by a field (a computed sort, or a shelf sort
//! from the toolbar) by the field's aggregate over each member's rows, under the worksheet's
//! filters; a nested shelf sort, within each combination of the headers enclosing it on its
//! shelf. The app orders a header from the query's rows, which give that value per member only
//! where the query returns the field and either each member is one row or the field's
//! aggregate combines over finer rows (a sum, a count, a minimum or a maximum). Elsewhere the
//! worksheet returns the value itself, as a column of its own repeated on every row of the
//! member: the field's aggregate with the view's other dimensions removed, which is a total of
//! a table calculation partitioned by the member. The column stands for nothing in Tableau's
//! summary data, and no comparison with it reads it ([`OrderValue`]).
//!
//! Only a view of one grain without measure filters, hidden members or a top-N filter, and
//! with Measure Names only as one fold of Measure Values (Measure Names selects measures, not
//! rows, so the value over a member's rows is the same on each of its folded rows): elsewhere
//! which rows the value is over is not established, and the header keeps the rows' order. The
//! value never blocks the worksheet: one that does not plan is left out, and a worksheet that
//! blocks with one is planned again without ([`super::worksheet::plan_sheet`]). Every header
//! that needs a value and gets none is named, with why (`orderValue:<reason>`,
//! [`OrderValueLeftOut`]); a header the query's rows order needs none.

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ExprNode, FilterPredicate, OrderValue, OrderValueLeftOut, ParameterSite, QueryFilter,
};
use rfm_ir::semantic::FieldKind::{GeneratedLatitude, GeneratedLongitude};
use rfm_ir::semantic::{
    AggregateFunction, ColumnInstance, INSTANCE, InstanceDerivation, Place, Stage, Usage, ViewRole,
    ViewSortKind,
};

use super::design::unbracket;
use super::options::Deviation;
use super::table_calcs::{PendingCalc, PendingTotal, total_name};
use super::worksheet::{Dimension, PendingMeasure, Sheet};
use crate::blockers as b;
use crate::expr::typed;

/// What of the view decides whether a header's value per member can be returned.
pub(super) struct OrderView<'v> {
    /// Whether the view's panes are at several grains.
    pub(super) panes: bool,
    /// Under one fold of Measure Values at one grain, the members folded (which return no
    /// column of their own); `None` without such a fold.
    pub(super) folded: Option<&'v [NodeId]>,
    /// Whether the view has a measure filter.
    pub(super) measure_filtered: bool,
    /// Whether the view hides members.
    pub(super) hidden: bool,
}

impl<'a> Sheet<'a> {
    /// Appends to `measures` the value of each header sorted by a field whose value per member
    /// the query's rows would not give, and records it in [`Sheet::order_values`]; records each
    /// such header that gets no value, and why, in [`Sheet::order_values_left_out`].
    pub(super) fn order_values(
        &mut self,
        dimensions: &[Dimension],
        measures: &mut Vec<PendingMeasure>,
        filters: &[QueryFilter],
        view: &OrderView<'_>,
    ) {
        let whole_view = self.whole_view_reason(filters, view);
        let model = self.model;
        let ws = self.ws;
        let unpartitioned = self.options.deviation == Some(Deviation::OrderValueUnpartitioned);
        let mut headers: BTreeSet<&NodeId> = BTreeSet::new();
        for sort in &ws.sorts {
            if !matches!(sort.kind, ViewSortKind::Computed | ViewSortKind::Shelf) {
                continue;
            }
            let (Some(header), Some(using)) = (&sort.field, &sort.using) else {
                continue;
            };
            // The app orders a header by the first sort that names it.
            if !headers.insert(header) || !dimensions.iter().any(|d| &d.instance == header) {
                continue;
            }
            // A header sorted by itself is in the order of its own values, which the app draws
            // from the members alone.
            if using == header {
                continue;
            }
            let (Some(header_instance), Some(instance)) =
                (model.instance(header), model.instance(using))
            else {
                continue;
            };
            let enclosing = if sort.kind == ViewSortKind::Shelf && sort.innermost == Some(true) {
                self.enclosing(header, dimensions)
            } else {
                Vec::new()
            };
            let mut member = enclosing.clone();
            member.push(header.clone());
            let finer = view.panes || dimensions.iter().any(|d| !member.contains(&d.instance));
            let folded = |id: &NodeId| view.folded.is_some_and(|f| f.contains(id));
            let returned = measures.iter().any(|m| {
                m.calc.is_none()
                    && m.running_sum.is_none()
                    && same_instance(&m.instance, using)
                    && !folded(&m.instance)
            }) || dimensions.iter().any(|d| &d.instance == using);
            let shelf = |u: &&Usage| matches!(u.place, Place::Rows | Place::Columns);
            let header_on_table = || {
                let uses = ws.usages.iter().filter(shelf);
                uses.clone()
                    .any(|u| u.field.instance.as_ref() == Some(header))
                    && !uses
                        .filter_map(|u| model.field(u.field.field.as_ref()?))
                        .any(|f| matches!(f.kind, GeneratedLatitude | GeneratedLongitude))
            };
            if returned && (!finer || combines(instance)) && (!view.panes || header_on_table()) {
                continue;
            }
            let left_out = |reason: &str, message: String| OrderValueLeftOut {
                header: header.clone(),
                using: using.clone(),
                reason: b::ORDER_VALUE.member(reason).at(Some(header), message),
            };
            if let Some((reason, message)) = whole_view {
                self.order_values_left_out
                    .push(left_out(reason, message.to_owned()));
                continue;
            }
            if instance.role != ViewRole::Measure {
                self.order_values_left_out.push(left_out(
                    "dimension",
                    "the header is sorted by a dimension, whose value per member is not a \
                     measure the rule computes"
                        .to_owned(),
                ));
                continue;
            }
            if !instance.table_calcs.is_empty() {
                self.order_values_left_out.push(left_out(
                    "tableCalc",
                    "the header is sorted by a table calculation, whose value per member is not \
                     established"
                        .to_owned(),
                ));
                continue;
            }
            let Ok(id) = NodeId::new(
                INSTANCE,
                [
                    ws.name.as_str(),
                    instance.datasource.as_str(),
                    &format!(
                        "order:{}:{}",
                        unbracket(&header_instance.name),
                        unbracket(&instance.name)
                    ),
                ],
            ) else {
                continue;
            };
            if model.instance(&id).is_some() || measures.iter().any(|m| m.instance == id) {
                continue;
            }
            if let Some(constructs) = &self.order_values_blocked {
                let message = format!(
                    "with the value the worksheet blocks ({constructs}), and it is planned without"
                );
                self.order_values_left_out
                    .push(left_out("worksheet", message));
                continue;
            }
            let m = match kept(self, |sheet| {
                sheet.lowering.params.at(ParameterSite::Measure {
                    instance: instance.id.clone(),
                });
                sheet.measure(instance)
            }) {
                Ok(m) => m,
                Err(why) => {
                    self.order_values_left_out
                        .push(left_out("blocks", format!("the value's own plan {why}")));
                    continue;
                }
            };
            let addressing: Vec<NodeId> = dimensions
                .iter()
                .filter(|d| unpartitioned || !member.contains(&d.instance))
                .map(|d| d.instance.clone())
                .collect();
            let (expr, calc) = if addressing.is_empty() {
                (m.expr, None)
            } else {
                let total = typed(
                    m.expr.value_type,
                    true,
                    ExprNode::Aggregate {
                        function: AggregateFunction::Sum,
                        arg: Box::new(typed(
                            m.expr.value_type,
                            true,
                            ExprNode::Lod {
                                name: total_name(0),
                            },
                        )),
                        percentile: None,
                    },
                );
                let partition = if unpartitioned { Vec::new() } else { member };
                let calc = PendingCalc {
                    totals: vec![PendingTotal {
                        body: m.expr,
                        addressing,
                        partition,
                    }],
                    value_type: Some(total.value_type),
                    ..PendingCalc::default()
                };
                (total, Some(calc))
            };
            measures.push(PendingMeasure {
                instance: id.clone(),
                oracle_field: String::new(),
                name: format!("{} (order)", m.name),
                state: m.state,
                expr,
                running_sum: None,
                calc,
            });
            self.order_values.push(OrderValue {
                instance: id,
                header: header.clone(),
                using: using.clone(),
                enclosing,
            });
        }
        self.order_values.sort();
    }

    /// Why no header of the view gets a value per member, when one of the view's conditions
    /// says: `(reason, message)`.
    fn whole_view_reason(
        &self,
        filters: &[QueryFilter],
        view: &OrderView<'_>,
    ) -> Option<(&'static str, &'static str)> {
        if view.panes {
            return Some((
                "paneGrains",
                "the view's rows are of several grains, and over which of them Tableau takes the \
                 value is not established",
            ));
        }
        if view.measure_filtered || filters.iter().any(|f| f.stage == Stage::MeasureFilter) {
            return Some((
                "measureFilter",
                "the view has a measure filter, and whether Tableau takes the value over the \
                 rows it removes is not established",
            ));
        }
        if filters
            .iter()
            .any(|f| matches!(f.predicate, FilterPredicate::Top { .. }))
        {
            return Some((
                "topFilter",
                "the view has a top-N filter, and whether Tableau takes the value over the rows \
                 it removes is not established",
            ));
        }
        if view.hidden {
            return Some((
                "hiddenMembers",
                "the view hides members, and whether Tableau takes the value over their rows is \
                 not established",
            ));
        }
        if view.folded.is_none() && self.names_on_view() {
            return Some((
                "measureNamesOnView",
                "Measure Names or Measure Values is on the view other than as one fold of \
                 Measure Values at one grain",
            ));
        }
        None
    }

    /// The discrete dimensions before `header` on its shelf, outermost first: the headers a
    /// nested sort orders it within.
    fn enclosing(&self, header: &NodeId, dimensions: &[Dimension]) -> Vec<NodeId> {
        let model = self.model;
        let usages = &self.ws.usages;
        let Some(place) = usages
            .iter()
            .find(|u| {
                matches!(u.place, Place::Rows | Place::Columns)
                    && u.field.instance.as_ref() == Some(header)
            })
            .map(|u| &u.place)
        else {
            return Vec::new();
        };
        let mut out: Vec<NodeId> = Vec::new();
        for usage in usages.iter().filter(|u| &u.place == place) {
            let Some(id) = &usage.field.instance else {
                continue;
            };
            if id == header {
                break;
            }
            let discrete = model
                .instance(id)
                .is_some_and(|i| i.continuous != Some(true));
            if discrete && dimensions.iter().any(|d| &d.instance == id) && !out.contains(id) {
                out.push(id.clone());
            }
        }
        out
    }
}

/// Whether the measure instance's values over finer rows combine into its value over a member
/// (a sum, a count, a minimum or a maximum), as the app combines them.
fn combines(instance: &ColumnInstance) -> bool {
    matches!(
        instance.derivation,
        InstanceDerivation::Aggregate {
            function: AggregateFunction::Sum
                | AggregateFunction::Count
                | AggregateFunction::Min
                | AggregateFunction::Max,
        }
    )
}

/// Whether two instances are the same aggregate, one a discrete pill (`:ok`) and the other
/// continuous (`:qk`) or both the same.
fn same_instance(a: &NodeId, b: &NodeId) -> bool {
    let swapped = |id: &str| {
        [(":ok", ":qk"), (":qk", ":ok")]
            .iter()
            .find_map(|(from, to)| {
                let at = id.rfind(from)?;
                Some(format!("{}{to}{}", &id[..at], &id[at + from.len()..]))
            })
    };
    a == b || swapped(a.as_str()).as_deref() == Some(b.as_str())
}

/// `plan`, kept only when it plans an aggregate and blocks nothing; else what it recorded is
/// undone, and the error says why: the view does not draw the value, so it never blocks the
/// worksheet.
fn kept<'a>(
    sheet: &mut Sheet<'a>,
    plan: impl FnOnce(&mut Sheet<'a>) -> Option<PendingMeasure>,
) -> Result<PendingMeasure, String> {
    let blockers = sheet.blockers.len();
    let lowered = sheet.lowering.blockers.len();
    let warnings = sheet.warnings.len();
    let lods = sheet.lowering.lods.len();
    let calcs = sheet.lowering.table_calcs.len();
    let measure = plan(sheet);
    let constructs: BTreeSet<&str> = sheet
        .blockers
        .get(blockers..)
        .unwrap_or_default()
        .iter()
        .chain(sheet.lowering.blockers.get(lowered..).unwrap_or_default())
        .map(|b| b.construct.as_str())
        .collect();
    let why = if !constructs.is_empty() {
        format!(
            "blocks ({})",
            constructs.into_iter().collect::<Vec<_>>().join(", ")
        )
    } else if sheet.lowering.lods.len() != lods {
        // A level-of-detail value of its own would leave the view's totals out.
        "needs a level-of-detail value of its own, which would leave the view's totals out"
            .to_owned()
    } else if sheet.lowering.table_calcs.len() != calcs {
        "needs a table calculation of its own".to_owned()
    } else {
        match measure {
            Some(m) if m.calc.is_none() && m.running_sum.is_none() => return Ok(m),
            Some(_) => "is a table calculation".to_owned(),
            None => "gives no measure".to_owned(),
        }
    };
    sheet.blockers.truncate(blockers);
    sheet.lowering.blockers.truncate(lowered);
    sheet.warnings.truncate(warnings);
    sheet.lowering.lods.truncate(lods);
    sheet.lowering.table_calcs.truncate(calcs);
    Err(why)
}
