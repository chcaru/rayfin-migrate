//! Generated coordinates and areas of a map, looked up in the staged gazetteer
//! ([`Experiments::maps`](super::options::Experiments), `docs/spikes/maps.md`, "The data path").
//!
//! Tableau places a mark of a map at the member of the finest geographic role of the view (a
//! city within its state within its country), from its own database. The plan reproduces that
//! with a model column per value ([`ColumnDefinition::Geocode`]): the gazetteer's latitude,
//! longitude or area id of the member, within the member of the role just coarser when the view
//! holds it. The query aggregates it as it aggregates any measure; every row of a mark names the
//! same member, so the aggregate is the member's value. A member the gazetteer does not resolve
//! is null, as Tableau leaves a member it cannot place unknown.

use std::collections::{BTreeMap, BTreeSet};

use rfm_geo::Role;
use rfm_geo::gazetteer::{Gazetteer, Resolution, TABLE, match_key, parent_level};
use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnDefinition, ColumnRef, ExistenceRule, ExprNode, Literal, Measure, QueryPlan,
    ResultColumn, ResultSource, ScalarType, TypedExpr,
};
use rfm_ir::semantic::{AggregateFunction, ColumnInstance, Field, FieldKind, InstanceDerivation};

use super::design::unique;
use super::measures::aggregate_name;
use super::options::Deviation;
use super::worksheet::{PendingMeasure, Sheet, oracle_field};
use crate::blockers as b;
use crate::expr::{aggregate_node, field_label, typed};
use crate::functions::{self, Engine};

/// A geographic dimension of the view.
struct Place<'a> {
    role: Role,
    field: &'a Field,
}

impl<'a> Sheet<'a> {
    /// Whether the view holds a geographic role a generated field is placed by; without one,
    /// a generated field blocks as it does without the experiment.
    pub(super) fn has_places(&self) -> bool {
        !self.places().is_empty()
    }

    /// The model column of a generated field: the gazetteer's latitude, longitude or area id of
    /// the member of the view's finest geographic role. `None` (with a blocker) when the role is
    /// one the gazetteer does not place.
    pub(super) fn geocode_column(
        &mut self,
        instance: &ColumnInstance,
        field: &Field,
    ) -> Option<(ColumnRef, ScalarType)> {
        self.geocode_column_of(instance, field, false)
    }

    /// [`Sheet::geocode_column`]; with `per_layer`, layers placed by different geographic roles
    /// do not block a coordinate: the column is the view's finest role's, and each coarser
    /// layer computes its own ([`Sheet::coordinates_per_layer`]).
    fn geocode_column_of(
        &mut self,
        instance: &ColumnInstance,
        field: &Field,
        per_layer: bool,
    ) -> Option<(ColumnRef, ScalarType)> {
        let value_type = match field.kind {
            FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude => ScalarType::Real,
            _ => ScalarType::String,
        };
        // Layers whose finest roles differ place their marks at different members (a state layer
        // under a city layer); one row-level column cannot hold both. A coordinate is computed
        // per layer; an area is its drawing layers' level when they share one; a coordinate
        // grouped by, an area drawn at several levels and a layer without a place block.
        let levels: BTreeSet<_> = self
            .layers()
            .iter()
            .map(|dimensions| self.finest_in(dimensions))
            .collect();
        if levels.len() > 1 {
            if value_type == ScalarType::String
                && let Some(places) = self.places_of_drawing(&instance.id)
            {
                return self.geocode_in(instance, field, &places);
            }
            let why = if levels.contains(&None) {
                Some("a layer is placed by no geographic role")
            } else if value_type != ScalarType::Real {
                Some("its layers draw an area (geometry) at different levels")
            } else if !per_layer {
                Some("the coordinate is grouped by, not aggregated")
            } else {
                None
            };
            if let Some(why) = why {
                self.block(
                    b::GENERATED.member("layersAtLevels"),
                    Some(&instance.id),
                    format!(
                        "{} is generated in layers placed by different geographic roles (for \
                         example states and cities); each layer needs its own value, which the \
                         plan expresses for a coordinate measure, and for an area its layers draw \
                         at one level: {why}",
                        instance.name
                    ),
                );
                return None;
            }
        }
        let places = self.places();
        self.geocode_in(instance, field, &places)
    }

    /// The dimensions of each layer of the view: its panes other than the marks card for all
    /// panes when there are several, the one pane otherwise.
    fn layers(&self) -> Vec<&'a [NodeId]> {
        let ws = self.ws;
        let several = ws.grain.panes.len() > 1;
        ws.grain
            .panes
            .iter()
            .filter(|p| !several || p.pane != 0)
            .map(|p| p.dimensions.as_slice())
            .collect()
    }

    /// The places of the layers that draw `instance` (a filled layer's geometry) when they are
    /// all placed by one finest geographic role: the area is that role's, grouped only on their
    /// grains, so the layers at other levels do not change it. `None` when no layer draws it or
    /// its layers' finest roles differ.
    fn places_of_drawing(&self, instance: &NodeId) -> Option<Vec<Place<'a>>> {
        let drawing: Vec<&[NodeId]> = self
            .layers()
            .into_iter()
            .filter(|dimensions| dimensions.contains(instance))
            .collect();
        let levels: BTreeSet<_> = drawing.iter().map(|d| self.finest_in(d)).collect();
        if levels.len() != 1 || levels.contains(&None) {
            return None;
        }
        let dimensions: Vec<NodeId> = drawing.concat();
        Some(self.places_in(&dimensions))
    }

    /// The fineness of the finest geographic role among `dimensions`.
    fn finest_in(&self, dimensions: &[NodeId]) -> Option<u8> {
        self.places_in(dimensions)
            .iter()
            .map(|p| p.role.fineness())
            .max()
    }

    /// The gazetteer column of a generated field for the finest role among `places`, within its
    /// parent among `places`, or the data source's default country when `places` hold no
    /// coarser place.
    fn geocode_in(
        &mut self,
        instance: &ColumnInstance,
        field: &Field,
        places: &[Place<'a>],
    ) -> Option<(ColumnRef, ScalarType)> {
        let swapped = self.options.deviation == Some(Deviation::GeocodeCoordinatesSwapped);
        let (value, value_type) = match field.kind {
            FieldKind::GeneratedLatitude if swapped => ("longitude", ScalarType::Real),
            FieldKind::GeneratedLongitude if swapped => ("latitude", ScalarType::Real),
            FieldKind::GeneratedLatitude => ("latitude", ScalarType::Real),
            FieldKind::GeneratedLongitude => ("longitude", ScalarType::Real),
            _ => ("area", ScalarType::String),
        };
        let finest = places.iter().max_by_key(|p| p.role.fineness())?;
        let Some(level) = finest.role.level() else {
            self.block(
                b::GENERATED.member(format_args!("role:{}", finest.role.label())),
                Some(&instance.id),
                format!(
                    "{} is generated from a {} member; the bundled gazetteer places countries, \
                     states, cities, US counties, metro areas and postal codes only",
                    instance.name,
                    finest.role.label()
                ),
            );
            return None;
        };
        if level == "postal" && value == "area" {
            self.block(
                b::GENERATED.member("role:postalOutline"),
                Some(&instance.id),
                format!(
                    "{} is a filled map of postal codes; postal-code outlines are not bundled \
                     (their points are)",
                    instance.name
                ),
            );
            return None;
        }
        let parent_level = parent_level(level);
        let parent = places
            .iter()
            .find(|p| p.role.level().is_some() && p.role.level() == parent_level);
        let (finest_field, parent_field) = (finest.field, parent.map(|p| p.field));
        let member = self.lowering.field_row(finest_field)?;
        let parent = match parent_field {
            Some(f) => Some(self.lowering.field_row(f)?),
            // A county or a city without its state in the view lies in the data source's
            // default state ("Edit Locations"), as Tableau places it.
            None if parent_level == Some("state") => {
                self.default_state(finest_field).map(|value| TypedExpr {
                    value_type: ScalarType::String,
                    nullable: false,
                    node: ExprNode::Literal {
                        value: Literal::String { value },
                    },
                })
            }
            None => None,
        };
        let mut represents = vec![&field.id, &finest_field.id];
        if let Some(p) = parent_field {
            represents.push(&p.id);
        }
        let country = if parent.is_none()
            && level != "country"
            && !places.iter().any(|p| p.role.level() == Some("country"))
        {
            self.default_country(finest_field)
        } else {
            None
        };
        let definition = ColumnDefinition::Geocode {
            table: TABLE.to_owned(),
            level: level.to_owned(),
            value: value.to_owned(),
            member,
            parent,
            country,
            matches: hand_matches(level, finest_field),
        };
        let column = self
            .design
            .add(definition, value_type, &field_label(field), &represents);
        Some((column, value_type))
    }

    /// The measure of a generated latitude, longitude or geometry: the aggregate of its
    /// gazetteer column. Every row of a mark names the same member, so the aggregate is the
    /// member's value.
    pub(super) fn geocode_measure(
        &mut self,
        instance: &'a ColumnInstance,
        field: &'a Field,
    ) -> Option<PendingMeasure> {
        let (column, value_type) = self.geocode_column_of(instance, field, true)?;
        let function = match instance.derivation {
            InstanceDerivation::Aggregate { function }
                if value_type == ScalarType::Real
                    && matches!(
                        function,
                        AggregateFunction::Avg
                            | AggregateFunction::Min
                            | AggregateFunction::Max
                            | AggregateFunction::Median
                    ) =>
            {
                function
            }
            _ if value_type == ScalarType::Real => AggregateFunction::Avg,
            _ => AggregateFunction::Max,
        };
        let arg = typed(value_type, true, ExprNode::Column { column });
        let expr: TypedExpr = aggregate_node(function, arg);
        let mark = self.lowering.params.mark();
        let state = self.measure_state(mark, &[&expr]);
        Some(PendingMeasure {
            instance: instance.id.clone(),
            oracle_field: oracle_field(instance),
            name: format!("{}({})", aggregate_name(function), field_label(field)),
            state,
            expr,
            running_sum: None,
            calc: None,
        })
    }

    /// A filled map's geometry as a value per mark, not a grouping column: the `ATTR` of its
    /// gazetteer column, so that the grain is the place fields alone (`docs/spikes/maps.md`,
    /// "Geometry per mark"). The area is a function of the member and its parent member, which
    /// the query groups by, so every group holds one area and the rows cannot change. The query
    /// keeps the area as a grouping column (today's form) unless that holds where it can be
    /// read from the plan: Tableau's existence rule; the member and parent grouped, and grouped
    /// on every grain the area is; and the area read by nothing else (a partition, a filter, a
    /// level of detail).
    pub(super) fn geometry_per_mark(&self, plan: &mut QueryPlan) {
        if !self.lowering.maps {
            return;
        }
        let areas: Vec<(ColumnRef, Vec<ColumnRef>)> = plan
            .group_by
            .iter()
            .filter_map(|c| Some((c.clone(), self.area_inputs(c)?)))
            .collect();
        for (area, inputs) in areas {
            area_per_mark(plan, &area, &inputs, |n| self.design.name_taken(n));
        }
    }

    /// A map at two levels (a layer of states over a layer of cities): each grain whose layers'
    /// finest geographic role is coarser than the view's computes each generated coordinate it
    /// draws as that role's own geocode ([`GrainSet::computed_by`](rfm_ir::plan::GrainSet)),
    /// the same aggregate of that level's gazetteer column, appended after the plan's measures.
    /// Tableau places a state's mark at the state's point, not at its cities' average
    /// (`docs/spikes/maps.md`, "A map at two levels").
    pub(super) fn coordinates_per_layer(&mut self, plan: &mut QueryPlan) {
        if !self.lowering.maps || plan.grains.len() < 2 {
            return;
        }
        let model = self.model;
        let view_level = self.places().iter().map(|p| p.role.fineness()).max();
        let mut appended: Vec<Measure> = Vec::new();
        let mut made: BTreeMap<(String, ColumnRef), String> = BTreeMap::new();
        for g in 0..plan.grains.len() {
            let panes = plan.grains[g].panes.clone();
            let mut dimensions: Vec<NodeId> = Vec::new();
            for p in self
                .ws
                .grain
                .panes
                .iter()
                .filter(|p| panes.contains(&p.pane))
            {
                dimensions.extend(p.dimensions.iter().cloned());
            }
            let places = self.places_in(&dimensions);
            // A layer at the view's own level is placed by the view's geocode: another parent
            // set at the same level (a state within its country, a state alone) names the same
            // places.
            if places.iter().map(|p| p.role.fineness()).max() == view_level {
                continue;
            }
            for m in &plan.measures {
                if !plan.grains[g].measures.contains(&m.name) {
                    continue;
                }
                let Some((instance, field)) = model
                    .instance(&m.instance)
                    .and_then(|i| Some((i, model.field(i.field.as_ref()?)?)))
                else {
                    continue;
                };
                if !matches!(
                    field.kind,
                    FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude
                ) {
                    continue;
                }
                let raised = self.blockers.len() + self.lowering.blockers.len();
                let level = places
                    .iter()
                    .max_by_key(|p| p.role.fineness())
                    .and_then(|p| p.role.level())
                    .unwrap_or_default();
                let (function, column, value_type) =
                    match layer_coordinate(&m.expr, !places.is_empty(), || {
                        self.geocode_in(instance, field, &places)
                    }) {
                        LayerCoordinate::Same => continue,
                        LayerCoordinate::Computed {
                            function,
                            column,
                            value_type,
                        } => (function, column, value_type),
                        LayerCoordinate::NotUnderstood(why) => {
                            // A coarser layer left with the view's value would draw each of its
                            // marks at the average of its finer members: block by name, unless
                            // the geocode already did.
                            if self.blockers.len() + self.lowering.blockers.len() == raised {
                                self.block(
                                    b::GENERATED.member("layersAtLevels"),
                                    Some(&instance.id),
                                    format!(
                                        "{} is drawn by a layer placed by a coarser geographic \
                                         role than the view's{}; the layer needs its own level's \
                                         value, and {why}",
                                        instance.name,
                                        if level.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" ({level})")
                                        }
                                    ),
                                );
                            }
                            return;
                        }
                    };
                let key = (m.name.clone(), column.clone());
                let name = if let Some(name) = made.get(&key) {
                    name.clone()
                } else {
                    let name = unique(
                        &format!("{} ({level})", m.name),
                        |n| {
                            plan.measures.iter().any(|x| x.name == n)
                                || appended.iter().any(|x| x.name == n)
                        },
                        " ",
                    );
                    let expr = aggregate_node(
                        function,
                        typed(value_type, true, ExprNode::Column { column }),
                    );
                    appended.push(Measure {
                        name: name.clone(),
                        instance: m.instance.clone(),
                        expr,
                    });
                    made.insert(key, name.clone());
                    name
                };
                plan.grains[g].computed_by.insert(m.name.clone(), name);
            }
        }
        plan.measures.extend(appended);
    }

    /// The model columns a geocoded area column is computed from (its member's, then its
    /// parent member's); `None` when `column` is no area or an input has no model column.
    fn area_inputs(&self, column: &ColumnRef) -> Option<Vec<ColumnRef>> {
        if column.table != self.design.table {
            return None;
        }
        let definition = &self
            .design
            .columns
            .iter()
            .find(|c| c.name == column.column)?
            .definition;
        let ColumnDefinition::Geocode {
            value,
            member,
            parent,
            ..
        } = definition
        else {
            return None;
        };
        if value != "area" {
            return None;
        }
        std::iter::once(member)
            .chain(parent)
            .map(|expr| {
                let definition = match &expr.node {
                    ExprNode::Source { column } => ColumnDefinition::Copy {
                        column: column.clone(),
                    },
                    _ => ColumnDefinition::Derived { expr: expr.clone() },
                };
                self.design
                    .columns
                    .iter()
                    .find(|c| c.definition == definition)
                    .map(|c| self.design.column_ref(&c.name))
            })
            .collect()
    }

    /// The gazetteer id of the country the field's data source places members in when the view
    /// holds no coarser place ("Edit Locations"); `None` when it names none, or one the
    /// gazetteer does not hold.
    fn default_country(&self, field: &Field) -> Option<String> {
        let name = self
            .model
            .datasources
            .iter()
            .find(|d| d.name == field.datasource)?
            .default_country
            .as_deref()?;
        Gazetteer::regions()?.country_id(name).map(str::to_owned)
    }

    /// The state the field's data source places counties and cities in when the view holds no
    /// state ("Edit Locations"), as written; `None` when it names none, or one the gazetteer does
    /// not resolve to one region (within the default country when it names one).
    fn default_state(&self, field: &Field) -> Option<String> {
        let source = self
            .model
            .datasources
            .iter()
            .find(|d| d.name == field.datasource)?;
        let name = source.default_state.as_deref()?;
        match Gazetteer::regions()?.resolve("state", name, source.default_country.as_deref()) {
            Resolution::Resolved(_) => Some(name.to_owned()),
            _ => None,
        }
    }

    /// The fields of the view's grain that have a geographic role a mark is placed by.
    fn places(&self) -> Vec<Place<'a>> {
        self.places_in(&self.ws.grain.dimensions)
    }

    /// The fields among `dimensions` that have a geographic role a mark is placed by.
    fn places_in(&self, dimensions: &[NodeId]) -> Vec<Place<'a>> {
        let model = self.model;
        let mut out: Vec<Place<'a>> = Vec::new();
        for id in dimensions {
            let Some(field) = model
                .instance(id)
                .and_then(|i| i.field.as_ref())
                .and_then(|f| model.field(f))
            else {
                continue;
            };
            let Some(role) = field
                .geographic_role
                .as_deref()
                .and_then(Role::from_semantic_role)
            else {
                continue;
            };
            if role.is_place() && !out.iter().any(|p| p.field.id == field.id) {
                out.push(Place { role, field });
            }
        }
        out
    }
}

/// Turns the grouping column `area` into a per-mark `ATTR` measure when the guard of
/// [`Sheet::geometry_per_mark`] holds; leaves the plan as it is otherwise. Whether a name is a
/// model column's is `column_taken`.
fn area_per_mark(
    plan: &mut QueryPlan,
    area: &ColumnRef,
    inputs: &[ColumnRef],
    column_taken: impl Fn(&str) -> bool,
) -> bool {
    let grouped = |group_by: &[ColumnRef]| inputs.iter().all(|i| group_by.contains(i));
    if plan.row_existence.rule != ExistenceRule::Rows
        || !grouped(&plan.group_by)
        || plan
            .grains
            .iter()
            .any(|g| g.group_by.contains(area) && !grouped(&g.group_by))
    {
        return false;
    }
    let shows =
        |r: &ResultColumn| matches!(&r.source, ResultSource::GroupBy { column } if column == area);
    if !plan.result.iter().any(shows) || read_elsewhere(plan, area, &shows) {
        return false;
    }
    let arg = typed(
        ScalarType::String,
        true,
        ExprNode::Column {
            column: area.clone(),
        },
    );
    let expr = aggregate_node(AggregateFunction::Attribute, arg);
    if !functions::unsupported(&expr, Engine::Dax).is_empty()
        || functions::result_restriction(&expr, Engine::Dax).is_some()
    {
        return false;
    }
    let mut taken: BTreeSet<String> = plan
        .measures
        .iter()
        .map(|m| m.name.as_str())
        .chain(plan.lods.iter().map(|l| l.name.as_str()))
        .chain(plan.table_calcs.iter().map(|t| t.name.as_str()))
        .map(str::to_ascii_lowercase)
        .collect();
    let position = |plan: &QueryPlan, name: &str| {
        plan.result
            .iter()
            .position(|r| matches!(&r.source, ResultSource::Measure { name: n } if n == name))
            .unwrap_or(usize::MAX)
    };
    let mut added: Vec<(String, String)> = Vec::new();
    for k in 0..plan.result.len() {
        if !shows(&plan.result[k]) {
            continue;
        }
        let name = unique(
            &format!("ATTR({})", area.column),
            |n| taken.contains(&n.to_ascii_lowercase()) || column_taken(n),
            " ",
        );
        taken.insert(name.to_ascii_lowercase());
        let at = plan
            .measures
            .iter()
            .position(|m| position(plan, &m.name) > k)
            .unwrap_or(plan.measures.len());
        plan.measures.insert(
            at,
            Measure {
                name: name.clone(),
                instance: plan.result[k].instance.clone(),
                expr: expr.clone(),
            },
        );
        plan.result[k].source = ResultSource::Measure { name: name.clone() };
        added.push((plan.result[k].name.clone(), name));
    }
    plan.group_by.retain(|c| c != area);
    let order: Vec<String> = plan.measures.iter().map(|m| m.name.clone()).collect();
    for grain in &mut plan.grains {
        if !grain.group_by.contains(area) {
            continue;
        }
        grain.group_by.retain(|c| c != area);
        let mut mine: BTreeSet<&str> = grain.measures.iter().map(String::as_str).collect();
        for (result, measure) in &added {
            // A result column absent from a grain is null on its rows, as the measure is where
            // the grain does not compute it.
            if let Some(k) = grain.absent.iter().position(|a| a == result) {
                grain.absent.remove(k);
            } else {
                mine.insert(measure);
            }
        }
        grain.measures = order
            .iter()
            .filter(|m| mine.contains(m.as_str()))
            .cloned()
            .collect();
    }
    true
}

/// Whether anything in the plan but the grouping columns and the result columns showing the
/// area reads `area`: a partition or an order of a table calculation, a filter, a level of
/// detail, a measure, a full range. Read from the plan's serialized form, so a part added to
/// the plan later is covered.
fn read_elsewhere(
    plan: &QueryPlan,
    area: &ColumnRef,
    shows: &impl Fn(&ResultColumn) -> bool,
) -> bool {
    let mut rest = plan.clone();
    rest.group_by.clear();
    rest.result.retain(|r| !shows(r));
    for grain in &mut rest.grains {
        grain.group_by.clear();
    }
    let (Ok(rest), Ok(needle)) = (serde_json::to_value(&rest), serde_json::to_value(area)) else {
        return true;
    };
    fn holds(value: &serde_json::Value, needle: &serde_json::Value) -> bool {
        value == needle
            || match value {
                serde_json::Value::Array(items) => items.iter().any(|v| holds(v, needle)),
                serde_json::Value::Object(fields) => fields.values().any(|v| holds(v, needle)),
                _ => false,
            }
    }
    holds(&rest, &needle)
}

/// What a grain placed at a coarser level than the view does with a generated coordinate it
/// draws ([`Sheet::coordinates_per_layer`]).
#[derive(Debug, PartialEq)]
enum LayerCoordinate {
    /// The view's own geocode is the grain's level's: nothing to compute.
    Same,
    /// The same aggregate of the grain's level's gazetteer column.
    Computed {
        function: AggregateFunction,
        column: ColumnRef,
        value_type: ScalarType,
    },
    /// The grain's own value cannot be computed, for this reason: the map is blocked, never
    /// drawn at the finer members' average.
    NotUnderstood(&'static str),
}

/// [`LayerCoordinate`] of a coordinate measure `expr` on a grain whose layers hold a place
/// (`placed`); `geocode` plans the gazetteer column of the grain's finest place.
fn layer_coordinate(
    expr: &TypedExpr,
    placed: bool,
    geocode: impl FnOnce() -> Option<(ColumnRef, ScalarType)>,
) -> LayerCoordinate {
    let ExprNode::Aggregate { function, arg, .. } = &expr.node else {
        return LayerCoordinate::NotUnderstood(
            "the coordinate's value is not an aggregate of its gazetteer column",
        );
    };
    let ExprNode::Column { column: drawn } = &arg.node else {
        return LayerCoordinate::NotUnderstood(
            "the coordinate's value is not an aggregate of its gazetteer column",
        );
    };
    if !placed {
        return LayerCoordinate::NotUnderstood("the layer holds no geographic role to place it by");
    }
    let Some((column, value_type)) = geocode() else {
        return LayerCoordinate::NotUnderstood("the layer's own place could not be geocoded");
    };
    if &column == drawn {
        LayerCoordinate::Same
    } else {
        LayerCoordinate::Computed {
            function: *function,
            column,
            value_type,
        }
    }
}

/// The field's hand matches ("Edit Locations") as gazetteer keys, from member to place: those
/// whose place is a spelling of the gazetteer at the level. A match to coordinates (Tableau
/// saves a number) or to a place the gazetteer does not hold is left out, so its member is
/// looked up as written.
fn hand_matches(level: &str, field: &Field) -> BTreeMap<String, String> {
    if field.location_matches.is_empty() {
        return BTreeMap::new();
    }
    let Some(gazetteer) = (if matches!(level, "country" | "state") {
        Gazetteer::regions()
    } else {
        Gazetteer::shared()
    }) else {
        return BTreeMap::new();
    };
    field
        .location_matches
        .iter()
        .filter(|(_, place)| !gazetteer.spelled(level, place).is_empty())
        .map(|(member, place)| (match_key(member), match_key(place)))
        .filter(|(member, place)| member != place)
        .collect()
}

#[cfg(test)]
mod tests {
    use rfm_ir::NodeKind;
    use rfm_ir::plan::{FullRange, GrainSet, RowExistence, TableCalcFunction, TableCalcPlan};

    use super::*;

    fn col(name: &str) -> ColumnRef {
        ColumnRef {
            table: "T".to_owned(),
            column: name.to_owned(),
        }
    }

    fn id(name: &str) -> NodeId {
        NodeId::root(NodeKind::new("ci"), name)
    }

    fn shown(name: &str, value_type: ScalarType, source: ResultSource) -> ResultColumn {
        ResultColumn {
            name: name.to_owned(),
            instance: id(name),
            oracle_field: format!("[ds].[{name}]"),
            value_type,
            source,
        }
    }

    fn by(column: &str) -> ResultSource {
        ResultSource::GroupBy {
            column: col(column),
        }
    }

    /// A filled map by state within country: the area grouped beside its two inputs, and a sum.
    fn filled() -> QueryPlan {
        let sales = Measure {
            name: "SUM(Sales)".to_owned(),
            instance: id("SUM(Sales)"),
            expr: aggregate_node(
                AggregateFunction::Sum,
                typed(
                    ScalarType::Real,
                    true,
                    ExprNode::Column {
                        column: col("Sales"),
                    },
                ),
            ),
        };
        QueryPlan {
            table: "T".to_owned(),
            group_by: vec![col("Country"), col("State"), col("Area")],
            computed_dimensions: Vec::new(),
            filters: Vec::new(),
            computed_filters: Vec::new(),
            measure_filters: Vec::new(),
            measure_names: None,
            lods: Vec::new(),
            measures: vec![sales],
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
            result: vec![
                shown("Country", ScalarType::String, by("Country")),
                shown("State", ScalarType::String, by("State")),
                shown("Geometry (generated)", ScalarType::String, by("Area")),
                shown(
                    "SUM(Sales)",
                    ScalarType::Real,
                    ResultSource::Measure {
                        name: "SUM(Sales)".to_owned(),
                    },
                ),
            ],
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        }
    }

    fn per_mark(plan: &mut QueryPlan, inputs: &[&str]) -> bool {
        let inputs: Vec<ColumnRef> = inputs.iter().map(|c| col(c)).collect();
        area_per_mark(plan, &col("Area"), &inputs, |n| n == "Area")
    }

    #[test]
    fn a_filled_maps_area_is_a_value_per_mark_and_not_a_grouping_column() {
        let mut plan = filled();
        assert!(per_mark(&mut plan, &["State", "Country"]));
        assert_eq!(plan.group_by, [col("Country"), col("State")]);
        let names: Vec<&str> = plan.measures.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["ATTR(Area)", "SUM(Sales)"]);
        assert_eq!(plan.measures[0].instance, id("Geometry (generated)"));
        assert_eq!(
            plan.result[2].source,
            ResultSource::Measure {
                name: "ATTR(Area)".to_owned()
            }
        );
        assert_eq!(plan.result[2].name, "Geometry (generated)");
        let dax = crate::dax::query(&plan).unwrap();
        assert!(
            dax.contains("IF(MIN('T'[Area]) = MAX('T'[Area]), MIN('T'[Area]))"),
            "{dax}"
        );
        assert!(!dax.contains("'T'[Area],"), "{dax}");
    }

    #[test]
    fn the_area_stays_grouped_when_the_plan_cannot_show_it_is_one_per_mark() {
        // An input the query does not group by: a mark can hold several areas.
        let mut plan = filled();
        let before = plan.clone();
        assert!(!per_mark(&mut plan, &["State", "County"]));
        assert_eq!(plan, before);
        // The area read elsewhere (here a full range; a table calculation's partition alike).
        let mut plan = filled();
        plan.full_ranges.push(FullRange {
            column: col("Area"),
            first: 0,
            last: 1,
        });
        let before = plan.clone();
        assert!(!per_mark(&mut plan, &["State", "Country"]));
        assert_eq!(plan, before);
        // The area in a table calculation's partition.
        let mut plan = filled();
        plan.table_calcs.push(TableCalcPlan {
            name: "Running".to_owned(),
            instance: id("Running"),
            function: TableCalcFunction::RunningSum,
            measure: "SUM(Sales)".to_owned(),
            order_by: vec![col("State")],
            ranks: Vec::new(),
            aliased: Vec::new(),
            partition_by: vec![col("Country"), col("Area")],
            frame: None,
            offset: None,
            descending: false,
            sort: None,
            expr: None,
            completed: Vec::new(),
        });
        let before = plan.clone();
        assert!(!per_mark(&mut plan, &["State", "Country"]));
        assert_eq!(plan, before);
        // Groups that exist without rows.
        let mut plan = filled();
        plan.row_existence.rule = ExistenceRule::Measures;
        let before = plan.clone();
        assert!(!per_mark(&mut plan, &["State", "Country"]));
        assert_eq!(plan, before);
    }

    #[test]
    fn a_grain_that_groups_by_the_area_computes_it_and_one_that_shows_it_absent_does_not() {
        let grain = |group_by: Vec<ColumnRef>, absent: Vec<&str>| GrainSet {
            group_by,
            measures: vec!["SUM(Sales)".to_owned()],
            panes: Vec::new(),
            measure_names: None,
            measure_values: false,
            absent: absent.into_iter().map(str::to_owned).collect(),
            computed_by: BTreeMap::new(),
        };
        let mut plan = filled();
        plan.grains = vec![
            grain(vec![col("Country"), col("State"), col("Area")], Vec::new()),
            grain(
                vec![col("Country"), col("State"), col("Area")],
                vec!["Geometry (generated)"],
            ),
            grain(vec![col("Country")], Vec::new()),
        ];
        assert!(per_mark(&mut plan, &["State", "Country"]));
        let measures: Vec<Vec<&str>> = plan
            .grains
            .iter()
            .map(|g| g.measures.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(
            measures,
            [
                vec!["ATTR(Area)", "SUM(Sales)"],
                vec!["SUM(Sales)"],
                vec!["SUM(Sales)"]
            ]
        );
        assert!(
            plan.grains
                .iter()
                .all(|g| !g.group_by.contains(&col("Area")))
        );
        assert!(plan.grains.iter().all(|g| g.absent.is_empty()));
        // A grain lacking an input the area depends on keeps the area grouped.
        let mut plan = filled();
        plan.grains = vec![grain(vec![col("Country"), col("Area")], Vec::new())];
        assert!(!per_mark(&mut plan, &["State", "Country"]));
    }

    fn latitude(node: ExprNode) -> TypedExpr {
        typed(ScalarType::Real, true, node)
    }

    fn average(column: &str) -> TypedExpr {
        aggregate_node(
            AggregateFunction::Avg,
            latitude(ExprNode::Column {
                column: col(column),
            }),
        )
    }

    fn not_understood(outcome: &LayerCoordinate) -> bool {
        matches!(outcome, LayerCoordinate::NotUnderstood(_))
    }

    /// A coarser layer computes its coordinate at its own level, or the view's value would put
    /// each of its marks at the average of its finer members.
    #[test]
    fn a_coarser_layers_coordinate_is_computed_at_its_own_level() {
        let geocoded = || Some((col("State latitude"), ScalarType::Real));
        assert_eq!(
            layer_coordinate(&average("City latitude"), true, geocoded),
            LayerCoordinate::Computed {
                function: AggregateFunction::Avg,
                column: col("State latitude"),
                value_type: ScalarType::Real,
            }
        );
        assert_eq!(
            layer_coordinate(&average("State latitude"), true, geocoded),
            LayerCoordinate::Same
        );
    }

    /// A coordinate whose value is not the aggregate of a column cannot be recomputed at the
    /// layer's level: the map blocks, never drawn at the finer level's average.
    #[test]
    fn a_coarser_layers_coordinate_not_an_aggregate_of_a_column_blocks() {
        let geocoded = || Some((col("State latitude"), ScalarType::Real));
        let bare = latitude(ExprNode::Column {
            column: col("City latitude"),
        });
        assert!(not_understood(&layer_coordinate(&bare, true, geocoded)));
        let of_an_expression = aggregate_node(
            AggregateFunction::Avg,
            latitude(ExprNode::Literal {
                value: rfm_ir::plan::Literal::Real {
                    value: "1".to_owned(),
                },
            }),
        );
        assert!(not_understood(&layer_coordinate(
            &of_an_expression,
            true,
            geocoded
        )));
    }

    /// A grain that holds no place has no level to compute the coordinate at: the map blocks,
    /// and the gazetteer is not asked.
    #[test]
    fn a_coarser_layer_without_a_place_blocks() {
        let outcome = layer_coordinate(&average("City latitude"), false, || {
            panic!("geocoded a grain without a place")
        });
        assert!(not_understood(&outcome), "{outcome:?}");
    }

    /// A layer whose own place the gazetteer column cannot be planned for blocks.
    #[test]
    fn a_coarser_layer_that_cannot_be_geocoded_blocks() {
        let outcome = layer_coordinate(&average("City latitude"), true, || None);
        assert!(not_understood(&outcome), "{outcome:?}");
    }
}
