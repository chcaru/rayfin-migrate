//! `fixtures/maps_makepoint.twb`: maps whose marks are placed by a point a calculation builds
//! with `MAKEPOINT(latitude, longitude)`. Behind the maps switch a point of two numbers (data
//! columns, literals, or a field that names such a point) plans its generated latitude and
//! longitude as the aggregate of its arguments; a point in a spatial reference system, chosen
//! by a condition, of a text, or of a spatial value is refused by name. Without the switch every
//! one stays blocked, as on main.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::io::Cursor;

use rfm_ir::plan::{DataPlan, ExprNode, Literal, QueryPlan, ScalarType, TypedExpr};
use rfm_ir::semantic::AggregateFunction;
use rfm_plan::{Deviation, Experiments, NameMap, PlanOptions, plan_with};
use rfm_tableau::{Limits, extract, read};

const MAKEPOINT: &str = include_str!("fixtures/maps_makepoint.twb");

fn plan(maps: bool, deviation: Option<Deviation>) -> DataPlan {
    plan_xml(MAKEPOINT, maps, deviation)
}

fn plan_xml(xml: &str, maps: bool, deviation: Option<Deviation>) -> DataPlan {
    let xml = xml.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Points.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan_with(
        &resolution.model,
        &names,
        &PlanOptions {
            deviation,
            ..PlanOptions::default()
        },
        &Experiments {
            maps,
            ..Experiments::default()
        },
    )
    .plan
}

fn blockers<'a>(plan: &'a DataPlan, sheet: &str) -> Vec<&'a str> {
    plan.worksheets
        .iter()
        .find(|w| w.name == sheet)
        .unwrap_or_else(|| panic!("no worksheet {sheet}"))
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect()
}

fn query<'a>(plan: &'a DataPlan, sheet: &str) -> &'a QueryPlan {
    let ws = plan
        .worksheets
        .iter()
        .find(|w| w.name == sheet)
        .unwrap_or_else(|| {
            let names: Vec<&str> = plan.worksheets.iter().map(|w| w.name.as_str()).collect();
            panic!("no worksheet {sheet} in {names:?}")
        });
    ws.query
        .as_ref()
        .unwrap_or_else(|| panic!("{sheet} is not planned: {:?}", ws.blockers))
}

/// The measure of the result column Tableau names `field`.
fn measure<'a>(query: &'a QueryPlan, field: &str) -> &'a TypedExpr {
    let column = query
        .result
        .iter()
        .find(|r| r.oracle_field.contains(field))
        .unwrap_or_else(|| panic!("no result column for {field}: {:?}", query.result));
    let rfm_ir::plan::ResultSource::Measure { name } = &column.source else {
        panic!("{field} is not a measure: {:?}", column.source);
    };
    &query
        .measures
        .iter()
        .find(|m| &m.name == name)
        .unwrap()
        .expr
}

/// The column an `AVG(column)` measure averages.
fn averaged(expr: &TypedExpr) -> &str {
    let ExprNode::Aggregate { function, arg, .. } = &expr.node else {
        panic!("not an aggregate: {expr:?}");
    };
    assert_eq!(*function, AggregateFunction::Avg);
    let ExprNode::Column { column } = &arg.node else {
        panic!("not a column: {arg:?}");
    };
    column.column.as_str()
}

#[test]
fn a_point_of_two_columns_places_each_mark_at_their_averages() {
    let plan = plan(true, None);
    for sheet in ["Point Map", "Reference Map"] {
        let q = query(&plan, sheet);
        assert_eq!(
            averaged(measure(q, "Latitude (generated)")),
            "Lat",
            "{sheet}"
        );
        assert_eq!(
            averaged(measure(q, "Longitude (generated)")),
            "Lon",
            "{sheet}"
        );
    }
    // The point itself is carried by its coordinates: its own value is a null text.
    let point = measure(query(&plan, "Point Map"), "Calc_Point");
    assert_eq!(point.value_type, ScalarType::String);
    assert!(matches!(
        point.node,
        ExprNode::Literal {
            value: Literal::Null
        }
    ));
}

#[test]
fn a_point_of_aggregates_is_each_marks_own_coordinates() {
    let plan = plan(true, None);
    let q = query(&plan, "Aggregate Map");
    // The coordinate is the argument itself, not an average of it over the mark's rows.
    let lat = measure(q, "Latitude (generated)");
    let ExprNode::Binary { left, .. } = &lat.node else {
        panic!("not the argument AVG([Lat]) * 2: {lat:?}");
    };
    assert!(averaged(left).contains("Lat"), "{lat:?}");
    let lon = measure(q, "Longitude (generated)");
    let ExprNode::Aggregate { function, .. } = &lon.node else {
        panic!("not MIN([Lon]): {lon:?}");
    };
    assert_eq!(*function, AggregateFunction::Min);
}

#[test]
fn a_point_of_constants_plans_at_the_constants() {
    let plan = plan(true, None);
    let q = query(&plan, "Constant Map");
    let latitude = rfm_plan::dax::query(q).unwrap();
    assert!(latitude.contains("1.5"), "{latitude}");
    assert!(latitude.contains("-2.25"), "{latitude}");
}

#[test]
fn each_form_the_plan_does_not_lower_is_refused_by_name() {
    let plan = plan(true, None);
    for (sheet, refusal) in [
        ("Srid Map", "generated:makepoint:srid"),
        ("Branch Map", "generated:makepoint:branch"),
        ("Text Map", "generated:makepoint:argument"),
        ("Spatial Map", "generated:makepoint:spatial"),
    ] {
        let found = blockers(&plan, sheet);
        assert!(found.contains(&refusal), "{sheet}: {found:?}");
        assert!(
            plan.worksheets
                .iter()
                .find(|w| w.name == sheet)
                .unwrap()
                .query
                .is_none(),
            "{sheet}"
        );
    }
}

#[test]
fn without_the_switch_every_point_stays_blocked() {
    let plan = plan(false, None);
    for ws in &plan.worksheets {
        assert!(ws.query.is_none(), "{} plans without the switch", ws.name);
    }
}

/// The swapped-coordinates violation reads each coordinate from the other argument.
#[test]
fn the_swapped_coordinates_violation_reads_the_other_argument() {
    let plan = plan(true, Some(Deviation::GeocodeCoordinatesSwapped));
    let q = query(&plan, "Point Map");
    assert_eq!(averaged(measure(q, "Latitude (generated)")), "Lon");
    assert_eq!(averaged(measure(q, "Longitude (generated)")), "Lat");
}

/// The coordinates' measures on each grain of a layered view: the view's own, or those the
/// grain computes them by.
fn coordinates_by_grain(q: &QueryPlan) -> Vec<Vec<String>> {
    let names: Vec<&str> = ["Latitude (generated)", "Longitude (generated)"]
        .into_iter()
        .map(|field| {
            let column = q
                .result
                .iter()
                .find(|r| r.oracle_field.contains(field))
                .unwrap();
            let rfm_ir::plan::ResultSource::Measure { name } = &column.source else {
                panic!("{field} is not a measure");
            };
            name.as_str()
        })
        .collect();
    q.grains
        .iter()
        .map(|g| {
            names
                .iter()
                .map(|n| g.computed_by.get(*n).map_or(*n, String::as_str).to_owned())
                .collect()
        })
        .collect()
}

/// Layers whose marks are placed by different points are not copies of one grain, whatever they
/// group by: each lists its own marks, its coordinates computed from its own point. A layer with
/// no dimension is one mark.
#[test]
fn layers_at_different_points_are_listed_apart_each_at_its_own_point() {
    let plan = plan(true, None);
    for sheet in ["Layer Points", "Grouped Layer Points"] {
        let found = blockers(&plan, sheet);
        assert!(found.is_empty(), "{sheet}: {found:?}");
        let q = query(&plan, sheet);
        assert_eq!(q.grains.len(), 2, "{sheet}: {:?}", q.grains);
        assert_eq!(q.grains[0].group_by, q.grains[1].group_by, "{sheet}");
        let by = coordinates_by_grain(q);
        assert_ne!(by[0], by[1], "{sheet}: one computation on both grains");
    }
    let q = query(&plan, "Layer Points");
    assert!(q.grains.iter().all(|g| g.group_by.is_empty()));
    let dax = rfm_plan::dax::query(q).unwrap();
    for value in ["1.5", "-2.25", "-3.5", "4.75"] {
        assert!(dax.contains(value), "{value} in {dax}");
    }
    // The layer of a point of columns averages them; the other is placed at its literals.
    let q = query(&plan, "Grouped Layer Points");
    let by = coordinates_by_grain(q);
    let expr = |name: &str| &q.measures.iter().find(|m| m.name == name).unwrap().expr;
    let averaged_on: Vec<bool> = by
        .iter()
        .map(|names| {
            matches!(&expr(&names[0]).node, ExprNode::Aggregate { arg, .. }
                if matches!(&arg.node, ExprNode::Column { column } if column.column == "Lat"))
        })
        .collect();
    assert_eq!(averaged_on.iter().filter(|a| **a).count(), 1, "{by:?}");
    let dax = rfm_plan::dax::query(q).unwrap();
    assert!(dax.contains("1.5") && dax.contains("-2.25"), "{dax}");
}

/// Layers placed by one point are one grain listed as before: nothing is computed per layer.
#[test]
fn layers_at_one_point_are_not_computed_apart() {
    let plan = plan(true, None);
    let found = blockers(&plan, "Layer Copies");
    assert!(
        !found.iter().any(|b| b.starts_with("generated:makepoint")),
        "{found:?}"
    );
    if let Some(q) = &plan
        .worksheets
        .iter()
        .find(|w| w.name == "Layer Copies")
        .unwrap()
        .query
    {
        assert!(
            q.grains.iter().all(|g| g.computed_by.is_empty()),
            "{:?}",
            q.grains
        );
    }
}

/// The deviation `layer-points-shared` takes layers at different points as copies of one grain at
/// the view's point: the plan changes, every mark placed by one point, nothing computed per layer.
#[test]
fn the_deviation_places_every_layer_at_the_views_point() {
    let plan = plan(true, Some(Deviation::LayerPointsShared));
    for sheet in ["Layer Points", "Grouped Layer Points"] {
        let found = blockers(&plan, sheet);
        assert!(found.is_empty(), "{sheet}: {found:?}");
        let q = query(&plan, sheet);
        assert!(
            q.grains.iter().all(|g| g.computed_by.is_empty()),
            "{sheet}: {:?}",
            q.grains
        );
    }
    let dax = rfm_plan::dax::query(query(&plan, "Layer Points")).unwrap();
    let points = [["1.5", "-2.25"], ["-3.5", "4.75"]]
        .iter()
        .filter(|p| p.iter().all(|v| dax.contains(v)))
        .count();
    assert_eq!(points, 1, "one point places every layer: {dax}");
}

/// A finer layer's point is left empty on the rows of a coarser layer at another point: Tableau
/// lists each layer's own `COLLECT` on its own rows only (two captured public workbooks, nine
/// layered sheets). So a finer layer's point on a coarser grain is no measure the coarser rows
/// must hold, and the view plans each layer at its own grain and point. Where the finer layer
/// adds a dimension that reads a column the coarser layer does not (`Nested`), the pane-grains
/// rule (R-ND) already leaves every finer measure empty, with the switch on as off. Where what
/// it adds reads no column (`Tagged`, a constant, as the captured total tiles' keys are), only
/// the point's own rule does: without the switch the coarser-pane rule refuses it (`paneGrains`).
#[test]
fn a_finer_layers_point_is_left_empty_on_a_coarser_layers_rows() {
    let plan_on = plan(true, None);
    let plan_off = plan(false, None);
    for (sheet, refused_off) in [
        ("Nested Layer Points", false),
        ("Tagged Layer Points", true),
    ] {
        let found = blockers(&plan_on, sheet);
        assert!(found.is_empty(), "{sheet}: {found:?}");
        let q = query(&plan_on, sheet);
        assert_eq!(q.grains.len(), 2, "{sheet}: {:?}", q.grains);
        assert_ne!(q.grains[0].group_by, q.grains[1].group_by, "{sheet}");
        let by = coordinates_by_grain(q);
        assert_ne!(by[0], by[1], "{sheet}: one computation on both grains");
        let found = blockers(&plan_off, sheet);
        assert!(found.contains(&"function:MAKEPOINT"), "{sheet}: {found:?}");
        assert_eq!(
            found.contains(&"paneGrains"),
            refused_off,
            "{sheet}: {found:?}"
        );
    }
}

/// Measure Names over layers at different points takes the Measure Names paths of the grain rule,
/// which do not see points. On a map they never list the layers as copies at one point: its layers
/// draw no axis measure to name their rows by, so the view is refused there (`measureNames`), with
/// no query planned, and with the switch on as off.
#[test]
fn measure_names_over_layers_at_different_points_is_refused() {
    for maps in [true, false] {
        let plan = plan(maps, None);
        let found = blockers(&plan, "Named Layer Points");
        assert!(found.contains(&"measureNames"), "{found:?}");
        let ws = plan
            .worksheets
            .iter()
            .find(|w| w.name == "Named Layer Points")
            .unwrap();
        assert!(ws.query.is_none(), "{:?}", ws.query);
    }
}

/// A dual axis of one generated coordinate under a header, pane 0's card empty and coarser than
/// its two layers, which are at one grain and at different points, takes the listing per layer of
/// layers across grains (a coarser empty card, before the point's own rule is asked): each layer
/// is still listed with its own coordinates, and the deviation that merges layer copies is refused
/// by the point's rule rather than placing both layers at one point.
#[test]
fn a_dual_axis_listed_per_layer_keeps_each_layers_point() {
    let sheet = "Folded Layer Points";
    let plan_on = plan(true, None);
    let found = blockers(&plan_on, sheet);
    assert!(found.is_empty(), "{found:?}");
    let q = query(&plan_on, sheet);
    let panes: Vec<&[usize]> = q.grains.iter().map(|g| g.panes.as_slice()).collect();
    assert_eq!(panes, [&[1][..], &[2][..]], "{:?}", q.grains);
    assert_eq!(q.grains[0].group_by, q.grains[1].group_by);
    let by = coordinates_by_grain(q);
    assert_ne!(by[0], by[1], "one computation on both grains");
    let dax = rfm_plan::dax::query(q).unwrap();
    for part in ["1.5", "-2.25", "AVERAGE('Stops'[Lat])"] {
        assert!(dax.contains(part), "{part} in {dax}");
    }
    let merged = plan(true, Some(Deviation::MergeLayerCopies));
    let found = blockers(&merged, sheet);
    assert!(found.contains(&"generated:makepoint:layers"), "{found:?}");
}

/// A map's rows and columns carry its generated coordinates: a header beside them, sorted by a sum
/// the query returns on both layers, keeps the note that its order is left out.
#[test]
fn a_sorted_header_beside_a_maps_coordinates_keeps_its_note() {
    let (before, sheet) = MAKEPOINT
        .split_once("<worksheet name='Grouped Layer Points'>")
        .unwrap();
    let (sheet, after) = sheet.split_once("</worksheet>").unwrap();
    let sheet = sheet
        .replace(
            "</datasource-dependencies>",
            "<column-instance column='[Lat]' derivation='Sum' name='[sum:Lat:qk]' pivot='key' type='quantitative' /></datasource-dependencies>\
             <computed-sort column='[federated.stops].[none:Name:nk]' direction='DESC' using='[federated.stops].[sum:Lat:qk]' />",
        )
        .replace(
            "<lod column='[federated.stops].[none:Name:nk]' />",
            "<lod column='[federated.stops].[none:Name:nk]' /><tooltip column='[federated.stops].[sum:Lat:qk]' />",
        )
        .replace(
            "<rows>[federated.stops].[Latitude (generated)]</rows>",
            "<rows>([federated.stops].[none:Name:nk] / [federated.stops].[Latitude (generated)])</rows>",
        );
    let plan = plan_xml(
        &format!("{before}<worksheet name='Grouped Layer Points'>{sheet}</worksheet>{after}"),
        true,
        None,
    );
    let q = query(&plan, "Grouped Layer Points");
    assert_eq!(q.grains.len(), 2);
    assert!(
        q.result
            .iter()
            .any(|r| r.oracle_field.ends_with("[sum:Lat:qk]"))
    );
    let sheet = plan
        .worksheets
        .iter()
        .find(|w| w.name == "Grouped Layer Points")
        .unwrap();
    let [note] = sheet.order_values_left_out.as_slice() else {
        panic!("{:?}", sheet.order_values_left_out);
    };
    assert_eq!(note.reason.construct, "orderValue:paneGrains");
}
