//! Points a calculation builds with `MAKEPOINT(latitude, longitude)`
//! ([`Experiments::maps`](super::options::Experiments), `docs/spikes/maps.md`, "MAKEPOINT").
//!
//! Tableau places each mark of a view whose marks card holds such a point at the point: its
//! generated latitude is the aggregate of the first argument over the mark's rows, its generated
//! longitude the aggregate of the second. The plan computes them so, from the data or the
//! literals the arguments are, not from the gazetteer. A point built of aggregates is each mark's
//! own: its coordinates are the arguments themselves. The point itself is carried by the two
//! coordinates; its own measure is a null text the app does not read for a point.
//!
//! The average is the point only when the mark's rows share one point (a mark of several
//! points is a multipoint Tableau draws at each of them); the value gate compares the
//! coordinates with Tableau's, so a mark that is not one point fails there rather than
//! drawing at the average unnoticed.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::calc::{CallExpr, Expr, FunctionCategory};
use rfm_ir::plan::{ExprNode, Literal, Measure, QueryPlan, ScalarType};
use rfm_ir::semantic::{
    AggregateFunction, Calc, CalcLevel, ColumnInstance, Field, FieldKind, InstanceDerivation,
    Place, SemanticModel, ViewRole,
};
use rfm_ir::workbook::DataType;

use super::design::unique;
use super::measures::aggregate_name;
use super::options::Deviation;
use super::worksheet::{PendingMeasure, Sheet, oracle_field};
use crate::blockers as b;
use crate::expr::{field_label, typed};

/// How many single-field references are followed to the calculation that builds a point.
const MAX_HOPS: usize = 16;

/// A point built by `MAKEPOINT(latitude, longitude)` in `field`'s calculation.
#[derive(Clone, Copy)]
pub(super) struct Point<'a> {
    field: &'a Field,
    latitude: &'a Expr,
    longitude: &'a Expr,
}

/// A `MAKEPOINT` the plan does not lower: the refusal's member and why.
pub(super) struct Refusal {
    member: &'static str,
    why: String,
}

impl Refusal {
    fn new(member: &'static str, why: impl Into<String>) -> Self {
        Self {
            member,
            why: why.into(),
        }
    }
}

/// What a spatial field is, as far as a point goes.
enum Spatial<'a> {
    /// A `MAKEPOINT` of two values.
    Point(Point<'a>),
    /// A `MAKEPOINT` in a form the plan refuses by name.
    Refused(Refusal),
}

fn is_spatial(field: &Field) -> bool {
    field.datatype == Some(DataType::Spatial)
}

fn unparen(mut e: &Expr) -> &Expr {
    while let Expr::Paren(p) = e {
        e = &p.inner;
    }
    e
}

fn is_makepoint(call: &CallExpr) -> bool {
    call.function
        .as_ref()
        .map_or(call.name.as_str(), |f| f.name.as_str())
        .eq_ignore_ascii_case("MAKEPOINT")
}

/// The field a reference node of `calc` names.
fn target<'a>(model: &'a SemanticModel, calc: &Calc, e: &Expr) -> Option<&'a Field> {
    if !matches!(e, Expr::Field(_) | Expr::Qualified(_)) {
        return None;
    }
    let span = e.span();
    calc.references
        .iter()
        .find(|r| r.span == span)
        .and_then(|r| r.target.as_ref())
        .and_then(|id| model.field(id))
}

/// Whether `e` (in `calc`) calls `MAKEPOINT`, directly or through the fields it names.
fn reaches_makepoint(model: &SemanticModel, calc: &Calc, e: &Expr, hops: usize) -> bool {
    if hops > MAX_HOPS {
        return false;
    }
    if let Expr::Call(c) = e
        && is_makepoint(c)
    {
        return true;
    }
    if let Some(field) = target(model, calc, e) {
        return field.calc.as_ref().is_some_and(|inner| {
            inner
                .expr
                .as_ref()
                .is_some_and(|x| reaches_makepoint(model, inner, x, hops + 1))
        });
    }
    e.children()
        .into_iter()
        .any(|c| reaches_makepoint(model, calc, c, hops))
}

/// Whether `e` (in `calc`) holds a spatial value: a spatial function's call or a spatial field.
fn holds_spatial(model: &SemanticModel, calc: &Calc, e: &Expr) -> bool {
    if let Expr::Call(c) = e
        && c.function
            .as_ref()
            .is_some_and(|f| f.category == FunctionCategory::Spatial)
    {
        return true;
    }
    if target(model, calc, e).is_some_and(is_spatial) {
        return true;
    }
    e.children()
        .into_iter()
        .any(|c| holds_spatial(model, calc, c))
}

/// What the spatial `field` builds: `None` when it is no `MAKEPOINT` (another spatial value,
/// which the plan blocks as it does without the experiment).
fn spatial_of<'a>(model: &'a SemanticModel, mut field: &'a Field) -> Option<Spatial<'a>> {
    for _ in 0..MAX_HOPS {
        let calc = field.calc.as_ref()?;
        let expr = unparen(calc.expr.as_ref()?);
        if let Some(next) = target(model, calc, expr) {
            if !is_spatial(next) {
                return None;
            }
            field = next;
            continue;
        }
        let Expr::Call(call) = expr else {
            return reaches_makepoint(model, calc, expr, 0).then(|| {
                Spatial::Refused(Refusal::new(
                    "makepoint:branch",
                    "the point is chosen by a condition or built inside another expression; \
                     which point each row has is not planned",
                ))
            });
        };
        if !is_makepoint(call) {
            return reaches_makepoint(model, calc, expr, 0).then(|| {
                Spatial::Refused(Refusal::new(
                    "makepoint:branch",
                    format!(
                        "the point is built inside {}; only a MAKEPOINT of two values is planned",
                        call.name
                    ),
                ))
            });
        }
        if call.args.len() == 3 {
            return Some(Spatial::Refused(Refusal::new(
                "makepoint:srid",
                "the point is built in a spatial reference system (an SRID argument); only \
                 latitude and longitude are planned",
            )));
        }
        let [latitude, longitude] = call.args.as_slice() else {
            return Some(Spatial::Refused(Refusal::new(
                "makepoint:argument",
                format!("MAKEPOINT has {} arguments", call.args.len()),
            )));
        };
        if holds_spatial(model, calc, latitude) || holds_spatial(model, calc, longitude) {
            return Some(Spatial::Refused(Refusal::new(
                "makepoint:spatial",
                "a coordinate of the point is itself spatial",
            )));
        }
        return Some(Spatial::Point(Point {
            field,
            latitude,
            longitude,
        }));
    }
    None
}

impl<'a> Sheet<'a> {
    /// The point the view's marks are placed at: `None` when no field of the view builds one
    /// with `MAKEPOINT`; the refusal when the view builds one the plan does not lower.
    pub(super) fn sheet_point(&self) -> Option<Result<Point<'a>, Refusal>> {
        let model = self.model;
        let mut points: Vec<(&'a ColumnInstance, Point<'a>)> = Vec::new();
        for instance in self.view_instances() {
            let Some(field) = instance.field.as_ref().and_then(|id| model.field(id)) else {
                continue;
            };
            if !is_spatial(field) {
                continue;
            }
            match spatial_of(model, field) {
                None => {}
                Some(Spatial::Refused(r)) => return Some(Err(r)),
                Some(Spatial::Point(p)) => {
                    if instance.role != ViewRole::Measure {
                        return Some(Err(Refusal::new(
                            "makepoint:grouped",
                            format!(
                                "{} is a point the view groups by; a point is planned as the \
                                 value of each mark",
                                instance.name
                            ),
                        )));
                    }
                    points.push((instance, p));
                }
            }
        }
        let (_, first) = *points.first()?;
        let ws = self.ws;
        if ws.grain.panes.len() > 1 {
            // Each layer is placed by its own point; layers at different points are listed
            // apart, each grain computing the coordinates of its own (`points_per_layer`).
            for pane in ws.grain.panes.iter().filter(|p| p.pane != 0) {
                match self.layer_points(&[pane.pane]).len() {
                    0 => {
                        return Some(Err(Refusal::new(
                            "makepoint:layers",
                            "a layer of the view draws no point; where its marks are is not \
                             planned",
                        )));
                    }
                    1 => {}
                    _ => {
                        return Some(Err(Refusal::new(
                            "makepoint:layers",
                            "a layer of the view draws several points; which one places its \
                             marks is not planned",
                        )));
                    }
                }
            }
        } else if points.iter().any(|(_, p)| p.field.id != first.field.id) {
            return Some(Err(Refusal::new(
                "makepoint:layers",
                "the view draws several points; which one places its marks is not planned",
            )));
        }
        Some(Ok(first))
    }

    /// The fields whose `MAKEPOINT` places the marks of `panes` (by index; the marks card for
    /// all panes places every pane's), behind the maps switch; empty otherwise. Two layers of
    /// one grouping whose points differ are not copies: each lists its own marks, at its own
    /// point.
    pub(super) fn layer_points(&self, panes: &[usize]) -> BTreeSet<NodeId> {
        let mut out = BTreeSet::new();
        if !self.lowering.maps {
            return out;
        }
        let model = self.model;
        for u in &self.ws.usages {
            let Place::Encoding { pane, .. } = &u.place else {
                continue;
            };
            if *pane != 0 && !panes.contains(pane) {
                continue;
            }
            let Some(field) = u
                .field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
                .and_then(|i| i.field.as_ref())
                .and_then(|id| model.field(id))
            else {
                continue;
            };
            if is_spatial(field)
                && let Some(Spatial::Point(p)) = spatial_of(model, field)
            {
                out.insert(p.field.id.clone());
            }
        }
        out
    }

    /// A view whose layers place their marks at different points: each grain whose point is
    /// not the one the view's generated coordinates are computed from computes them from its
    /// own ([`GrainSet::computed_by`](rfm_ir::plan::GrainSet)), appended after the plan's
    /// measures. Tableau lists each layer's marks at its own point. The deviation
    /// `layer-points-shared` places every layer at the view's point, its layers copies of one
    /// grain.
    pub(super) fn points_per_layer(&mut self, plan: &mut QueryPlan) {
        if !self.lowering.maps
            || self.ws.grain.panes.len() < 2
            || self.options.deviation == Some(Deviation::LayerPointsShared)
        {
            return;
        }
        let Some(Ok(base)) = self.sheet_point() else {
            return;
        };
        let all: Vec<usize> = self.ws.grain.panes.iter().map(|p| p.pane).collect();
        if self.layer_points(&all).len() < 2 {
            return;
        }
        let model = self.model;
        let coordinates: Vec<(String, &'a ColumnInstance, &'a Field)> = plan
            .measures
            .iter()
            .filter_map(|m| {
                let instance = model.instance(&m.instance)?;
                let field = model.field(instance.field.as_ref()?)?;
                matches!(
                    field.kind,
                    FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude
                )
                .then(|| (m.name.clone(), instance, field))
            })
            .collect();
        let refuse = |this: &mut Self, why: &str| {
            if let Some((_, instance, _)) = coordinates.first() {
                this.refuse_point(&Refusal::new("makepoint:layers", why), instance);
            }
        };
        if plan.grains.is_empty() {
            // Unless the view is blocked already, its layers would all be placed by one point.
            if self.blockers.is_empty() && self.lowering.blockers.is_empty() {
                refuse(
                    self,
                    "the view's layers place their marks at different points, and its layers \
                     are not listed apart",
                );
            }
            return;
        }
        let mut appended: Vec<Measure> = Vec::new();
        let mut made: BTreeMap<(String, NodeId), String> = BTreeMap::new();
        for g in 0..plan.grains.len() {
            let points = self.layer_points(&plan.grains[g].panes);
            let (Some(point), 1) = (points.first(), points.len()) else {
                refuse(
                    self,
                    "a grain of the view draws layers at different points; which point places \
                     its marks is not planned",
                );
                return;
            };
            if *point == base.field.id {
                continue;
            }
            let Some(own) = self.point_of(point) else {
                return;
            };
            for &(ref name, instance, field) in &coordinates {
                if !plan.grains[g].measures.contains(name) {
                    continue;
                }
                let key = (name.clone(), point.clone());
                let by = if let Some(by) = made.get(&key) {
                    by.clone()
                } else {
                    let lods = self.lowering.lods.len();
                    let computed = self.lowering.params.computed.len();
                    let blockers = self.blockers.len() + self.lowering.blockers.len();
                    let Some(pending) = self.point_measure(instance, field, own) else {
                        return;
                    };
                    if self.lowering.lods.len() != lods
                        || self.lowering.params.computed.len() != computed
                        || self.blockers.len() + self.lowering.blockers.len() != blockers
                    {
                        refuse(
                            self,
                            "a layer's point needs a value computed in the query beside the \
                             view's own, which is not planned per layer",
                        );
                        return;
                    }
                    let Some(key_expr) = plan.measures.iter().find(|m| &m.name == name) else {
                        return;
                    };
                    let (key_type, key_nullable) =
                        (key_expr.expr.value_type, key_expr.expr.nullable);
                    let by = unique(
                        &format!("{name} ({})", field_label(own.field)),
                        |n| {
                            plan.measures.iter().any(|x| x.name == n)
                                || appended.iter().any(|x| x.name == n)
                        },
                        " ",
                    );
                    let mut expr = self.columnize(
                        pending.expr,
                        &format!("{by}{}", pending.state),
                        self.lowering.constants_per_mark,
                    );
                    if !matches!(expr.value_type, ScalarType::Integer | ScalarType::Real) {
                        refuse(self, "a layer's coordinate is not a number");
                        return;
                    }
                    // Both are numbers: the layer's coordinate is listed in the view's column.
                    expr.value_type = key_type;
                    expr.nullable = key_nullable;
                    appended.push(Measure {
                        name: by.clone(),
                        instance: instance.id.clone(),
                        expr,
                    });
                    made.insert(key, by.clone());
                    by
                };
                plan.grains[g].computed_by.insert(name.clone(), by);
            }
        }
        plan.measures.extend(appended);
    }

    /// The point `field` (by id) builds.
    fn point_of(&self, field: &NodeId) -> Option<Point<'a>> {
        match spatial_of(self.model, self.model.field(field)?)? {
            Spatial::Point(p) => Some(p),
            Spatial::Refused(_) => None,
        }
    }

    /// Raises `refusal` on `node` once per view.
    pub(super) fn refuse_point(&mut self, refusal: &Refusal, node: &ColumnInstance) {
        let construct = b::GENERATED.member(refusal.member);
        if self
            .blockers
            .iter()
            .any(|x| x.construct == construct.name())
        {
            return;
        }
        self.block(
            construct,
            Some(&node.id),
            format!(
                "{} is placed by a point the view builds with MAKEPOINT: {}",
                node.name, refusal.why
            ),
        );
    }

    /// The measure of a generated latitude or longitude placed by `point`: the instance's
    /// aggregate (`AVG` unless it is `MIN`, `MAX` or `MEDIAN`) of the point's first or second
    /// argument.
    pub(super) fn point_measure(
        &mut self,
        instance: &'a ColumnInstance,
        field: &'a Field,
        point: Point<'a>,
    ) -> Option<PendingMeasure> {
        let swapped = self.options.deviation == Some(Deviation::GeocodeCoordinatesSwapped);
        let latitude = (field.kind == FieldKind::GeneratedLatitude) != swapped;
        let (arg, axis) = if latitude {
            (point.latitude, "latitude")
        } else {
            (point.longitude, "longitude")
        };
        // A point built of aggregates is each mark's own: its coordinates are the arguments.
        let aggregate = matches!(
            point.field.calc.as_ref().and_then(|c| c.level),
            Some(CalcLevel::Aggregate | CalcLevel::AggregateWithLod)
        );
        let lods_from = self.lowering.lods.len();
        let value = if aggregate {
            self.lowering.argument_aggregate(point.field, arg)?
        } else {
            self.lowering.argument_under_aggregate(point.field, arg)?
        };
        if !matches!(value.value_type, ScalarType::Integer | ScalarType::Real) {
            self.refuse_point(
                &Refusal::new(
                    "makepoint:argument",
                    format!("its {axis} is not a number ({:?})", value.value_type),
                ),
                instance,
            );
            return None;
        }
        let function = match instance.derivation {
            InstanceDerivation::Aggregate { function }
                if matches!(
                    function,
                    AggregateFunction::Avg
                        | AggregateFunction::Min
                        | AggregateFunction::Max
                        | AggregateFunction::Median
                ) =>
            {
                function
            }
            _ => AggregateFunction::Avg,
        };
        let mark = self.lowering.params.mark();
        let column_label = format!("{} ({axis})", field_label(point.field));
        let expr = if aggregate {
            let e = self.query_time_measure(value, &column_label, &[&field.id, &point.field.id]);
            if !self.per_value_measure(&e, lods_from, Some(&instance.id)) {
                return None;
            }
            e
        } else {
            self.aggregate_of_row_value(
                function,
                value,
                &column_label,
                &[&field.id, &point.field.id],
                Some(&instance.id),
                mark,
            )?
        };
        let state = self.measure_state(mark, &[&expr]);
        let name = if aggregate {
            format!("AGG({})", field_label(field))
        } else {
            format!("{}({})", aggregate_name(function), field_label(field))
        };
        Some(PendingMeasure {
            instance: instance.id.clone(),
            oracle_field: oracle_field(instance),
            name,
            state,
            expr,
            running_sum: None,
            calc: None,
        })
    }

    /// The measure of the point itself: a null text. The marks are placed by the generated
    /// coordinates ([`Sheet::point_measure`]); the app reads a point's value for nothing.
    pub(super) fn point_value(
        &mut self,
        instance: &'a ColumnInstance,
        field: &'a Field,
    ) -> Option<PendingMeasure> {
        let expr = typed(
            ScalarType::String,
            true,
            ExprNode::Literal {
                value: Literal::Null,
            },
        );
        let mark = self.lowering.params.mark();
        let state = self.measure_state(mark, &[&expr]);
        Some(PendingMeasure {
            instance: instance.id.clone(),
            oracle_field: oracle_field(instance),
            name: field_label(field),
            state,
            expr,
            running_sum: None,
            calc: None,
        })
    }
}

/// Whether `field` builds a point with `MAKEPOINT` (in any form, refused or not).
pub(super) fn builds_point(model: &SemanticModel, field: &Field) -> bool {
    is_spatial(field) && spatial_of(model, field).is_some()
}
