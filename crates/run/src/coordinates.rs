//! Qualification for leaving unused generated coordinate numbers out of the live checks.

use std::collections::BTreeMap;

use rfm_ir::{
    app::{AppFusedVariant, AppInput, MapKind, QueryField, SheetModule},
    gates::GateOutcome,
    plan::{ColumnDefinition, DataPlan, ExprNode, QueryPlan, ResultSource},
};
use rfm_validate::gates::{
    g1::geo::GeoReport,
    g4::{CallStatus, GeneratedCoordinates, LiveCall, LiveTable, Render},
};
use serde_json::Value;

use crate::data::DataOutcome;

pub(crate) fn for_live(
    enabled: bool,
    data: Option<&DataOutcome>,
    input: &AppInput,
    render: &Render,
    calls: &[LiveCall],
    allowed: &BTreeMap<String, String>,
) -> BTreeMap<String, GeneratedCoordinates> {
    let Some(data) = data.filter(|_| enabled) else {
        return BTreeMap::new();
    };
    input
        .sheets
        .iter()
        .filter_map(|sheet| {
            let answer = data.geographic.get(&sheet.name)?;
            if !outline(&answer.report) || render.failure.is_some() {
                return None;
            }
            let proof = fields(&data.plan, input, sheet)?;
            let expected = crate::util::sha256(answer.dax.as_bytes());
            if allowed.get(&sheet.query)? != &expected
                || input.query(&sheet.query)?.dax.as_ref()? != &answer.dax
                || input.fused.iter().any(|f| {
                    f.members.contains(&sheet.query) && calls.iter().any(|c| c.query == f.name)
                })
            {
                return None;
            }
            let mut live = calls.iter().filter(|call| call.query == sheet.query);
            let table = answered(live.next()?)?;
            let canonical = |row: &[Value]| Value::Array(row.to_vec()).to_string();
            let judged = judged_rows(&answer.rows);
            let same_answer = |actual: &LiveTable| {
                if actual.columns != answer.columns || actual.rows.len() != answer.rows.len() {
                    return false;
                }
                let mut current: Vec<_> = actual.rows.iter().map(|row| canonical(row)).collect();
                current.sort_unstable();
                judged == current
            };
            if !same_answer(table) || !live.all(|call| answered(call).is_some_and(same_answer)) {
                return None;
            }
            let lookup = |field: &QueryField| {
                let mut matching = table
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| **c == field.column);
                let (at, _) = matching.next()?;
                matching.next().is_none().then_some(at)
            };
            let [lat, lon, area] = proof.map(lookup);
            let (lat, lon, area) = (lat?, lon?, area?);
            let mut known = 0;
            for row in &table.rows {
                match (row.get(lat)?, row.get(lon)?, row.get(area)?) {
                    (Value::Null, Value::Null, Value::Null) => (),
                    (a, b, Value::String(area))
                        if a.as_f64().is_some_and(f64::is_finite)
                            && b.as_f64().is_some_and(f64::is_finite)
                            && !area.is_empty() =>
                    {
                        known += 1
                    }
                    _ => return None,
                }
            }
            if known != answer.report.resolved
                || table.rows.len() != answer.report.members
                || !declares_only_fill(render, sheet)
            {
                return None;
            }
            let [lat, lon, _] = proof;
            Some((
                sheet.query.clone(),
                GeneratedCoordinates {
                    axes: [lat, lon].map(|f| (f.key.clone(), f.tableau_id.clone())),
                },
            ))
        })
        .collect()
}

fn answered(call: &LiveCall) -> Option<&LiveTable> {
    if call.status == CallStatus::Answered {
        call.result.as_ref().ok()
    } else {
        None
    }
}

fn outline(report: &GeoReport) -> bool {
    report.outcome == GateOutcome::Pass
        && report.resolved > 0
        && report.by_outline == report.resolved
        && report.within == report.resolved
        && report.parity_failures == 0
        && report.members == report.resolved + report.unknown
}

pub(crate) fn judged_rows(rows: &[Vec<rfm_fabric::dax::DaxValue>]) -> Vec<String> {
    let mut keys: Vec<_> = rows
        .iter()
        .map(|row| {
            Value::Array(row.iter().cloned().map(crate::runner::json_value).collect()).to_string()
        })
        .collect();
    keys.sort_unstable();
    keys
}

fn declares_only_fill(render: &Render, sheet: &SheetModule) -> bool {
    let mut found = false;
    for page in &render.dashboards {
        for chart in page.snapshot["charts"].as_array().into_iter().flatten() {
            if chart["id"] != sheet.dom_id {
                continue;
            }
            found = true;
            let mut marks = chart["grammar"]["panes"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|pane| pane["marks"].as_array().into_iter().flatten())
                .peekable();
            if !page.settled
                || chart["grammar"]["layers"].as_array().map(Vec::len) != Some(1)
                || marks.peek().is_none()
                || !marks.all(|m| m["mark"] == "map")
            {
                return false;
            }
        }
    }
    found
}

fn fields<'a>(
    plan: &DataPlan,
    input: &'a AppInput,
    sheet: &SheetModule,
) -> Option<[&'a QueryField; 3]> {
    let chart = sheet.chart.as_ref()?;
    let map = chart.map.as_ref()?;
    if map.kind != MapKind::Filled
        || map.dual_axis.is_some()
        || !map.layers.is_empty()
        || chart.layers.len() != 1
        || (map.areas.is_empty() && map.regions.is_empty())
        || !sheet.blockers.is_empty()
        || input
            .sheets
            .iter()
            .filter(|s| s.query == sheet.query)
            .count()
            != 1
    {
        return None;
    }
    // The fill follows the outline, but visible labels use the row's generated point.
    let layer = chart.layers.first()?;
    if !layer.labels_hidden && (!layer.label.is_empty() || layer.label_text.is_some()) {
        return None;
    }
    let worksheet = unique(plan.worksheets.iter().filter(|w| w.worksheet == sheet.id))?;
    if worksheet.name != sheet.name {
        return None;
    }
    let design = unique(
        plan.designs
            .iter()
            .filter(|d| Some(&d.datasource) == worksheet.datasource.as_ref()),
    )?;
    let query = worksheet.query.as_ref()?;
    let module = input.query(&sheet.query)?;
    if module.sheet != sheet.id || !query.grains.is_empty() {
        return None;
    }
    let field = |key: &str| unique(module.fields.iter().filter(|f| f.key == key));
    let lat = field(map.latitude.as_deref()?)?;
    let lon = field(map.longitude.as_deref()?)?;
    let area = field(map.area.as_deref()?)?;
    let [lat_geo, lon_geo, area_geo] = [lat, lon, area].map(|f| {
        let result = unique(query.result.iter().filter(|r| r.name == f.column))?;
        if result.instance != f.instance || result.oracle_field != f.tableau_id {
            return None;
        }
        let model_column = match &result.source {
            ResultSource::GroupBy { column } => Some(column),
            ResultSource::Measure { name } => measure_column(query, name, &f.instance),
            _ => None,
        }?;
        let table = unique(
            design
                .tables
                .iter()
                .filter(|t| t.name == model_column.table),
        )?;
        let column = unique(
            table
                .columns
                .iter()
                .filter(|c| c.name == model_column.column),
        )?;
        match &column.definition {
            ColumnDefinition::Geocode {
                table,
                level,
                value,
                member,
                parent,
                country,
                matches,
            } => Some((
                value.as_str(),
                (table, level, member, parent, country, matches),
            )),
            _ => None,
        }
    });
    let (("latitude", la), ("longitude", lo), ("area", ar)) = (lat_geo?, lon_geo?, area_geo?)
    else {
        return None;
    };
    if la != lo || la != ar || lat.tableau_id == lon.tableau_id {
        return None;
    }
    let ids = [lat, lon]
        .into_iter()
        .flat_map(|f| {
            [
                f.key.as_str(),
                f.column.as_str(),
                f.instance.as_str(),
                f.tableau_id.as_str(),
            ]
        })
        .collect::<Vec<_>>();
    // Whitelist the two map axes and their visual shelf positions, not other consumers.
    let used = |v: &Value| uses(v, &ids);
    let mut chart = serde_json::to_value(chart).ok()?;
    let map = chart["map"].as_object_mut()?;
    map.remove("latitude");
    map.remove("longitude");
    let mut visual = serde_json::to_value(sheet.plan.as_ref()?).ok()?;
    for side in ["rows", "columns"] {
        for slot in visual["table"][side]["slots"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            for axis in slot["axes"].as_array_mut().into_iter().flatten() {
                if let Some(axis) = axis.as_object_mut() {
                    axis.remove("field");
                }
            }
        }
    }
    let uses_coordinate = used(&chart)
        || used(&visual)
        || used(
            &serde_json::to_value((
                &sheet.totals,
                &worksheet.controls,
                &plan.actions,
                &input.actions,
                &input.domains,
                &input.inputs,
                &input.dashboards,
            ))
            .ok()?,
        )
        || shared_by_fusion(input, sheet, [lat, lon], &ids);
    (!uses_coordinate).then_some([lat, lon, area])
}

fn shared_by_fusion(
    input: &AppInput,
    sheet: &SheetModule,
    axes: [&QueryField; 2],
    ids: &[&str],
) -> bool {
    input
        .fused
        .iter()
        .filter(|f| f.members.contains(&sheet.query))
        .any(|f| {
            f.members.iter().filter(|m| **m != sheet.query).any(|name| {
                input.query(name).is_none_or(|q| {
                    q.fields.iter().any(|field| {
                        ids.contains(&field.instance.as_str())
                            || ids.contains(&field.tableau_id.as_str())
                    })
                })
            }) || f.variants.iter().any(|variant| {
                let AppFusedVariant::Fused { members, .. } = variant else {
                    return false;
                };
                let Some(map) = members.iter().find(|m| m.query == sheet.query) else {
                    return false;
                };
                axes.iter().any(|axis| {
                    unique(map.columns.iter().filter(|c| c.member == axis.column)).is_none_or(
                        |coordinate| {
                            members
                                .iter()
                                .filter(|m| m.query != sheet.query)
                                .any(|m| m.columns.iter().any(|c| c.fused == coordinate.fused))
                        },
                    )
                })
            })
        })
}

fn measure_column<'q>(
    query: &'q QueryPlan,
    name: &str,
    instance: &rfm_ir::NodeId,
) -> Option<&'q rfm_ir::plan::ColumnRef> {
    let measure = unique(
        query
            .measures
            .iter()
            .filter(|m| m.name == name && m.instance == *instance),
    )?;
    let ExprNode::Aggregate { arg, .. } = &measure.expr.node else {
        return None;
    };
    let ExprNode::Column { column } = &arg.node else {
        return None;
    };
    Some(column)
}

fn unique<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

fn uses(value: &Value, ids: &[&str]) -> bool {
    match value {
        Value::String(s) => ids.contains(&s.as_str()),
        Value::Array(items) => items.iter().any(|v| uses(v, ids)),
        Value::Object(object) => object
            .iter()
            .any(|(k, v)| ids.contains(&k.as_str()) || uses(v, ids)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_fabric::dax::DaxValue;
    use rfm_ir::app::QueryFieldType;
    use rfm_pipeline::run::GeographicAnswer;
    use rfm_validate::gates::g4::DashboardRender;
    use serde_json::json;

    fn setup() -> (
        AppInput,
        DataOutcome,
        Render,
        LiveCall,
        BTreeMap<String, String>,
    ) {
        let mut input: AppInput =
            serde_json::from_str(include_str!("../../assemble/tests/golden/app-input.json"))
                .unwrap();
        let mut sheet = input
            .sheets
            .iter()
            .find(|s| s.name == "Sales by Region")
            .unwrap()
            .clone();
        let chart = sheet.chart.as_mut().unwrap();
        chart.layers.truncate(1);
        chart.map = Some(
            serde_json::from_value(json!({
                "kind": "filled", "latitude": "lat", "longitude": "lon", "area": "area",
                "areas": ["countries.json"]
            }))
            .unwrap(),
        );
        input.fused.clear();
        input.sheets = vec![sheet.clone()];
        let query = input
            .queries
            .iter_mut()
            .find(|q| q.name == sheet.query)
            .unwrap();
        query.dax = Some("EVALUATE Map".into());
        let mut columns = Vec::new();
        let mut results = Vec::new();
        for (key, value, ty, kind) in [
            ("lat", "latitude", "real", QueryFieldType::Number),
            ("lon", "longitude", "real", QueryFieldType::Number),
            ("area", "area", "string", QueryFieldType::String),
        ] {
            let mut field = query.fields[0].clone();
            field.key = key.into();
            field.column = key.into();
            field.instance = format!("field:{key}").parse().unwrap();
            field.tableau_id = format!("[source].[{key} (generated)]");
            field.value_type = kind;
            columns.push(json!({
                    "name":key, "deltaName":key, "valueType":ty,
                    "definition": {"kind":"geocode","table":"lookup","level":"country","value":value,
                        "member":{"valueType":"string","nullable":true,"node":{"kind":"source","column":"country"}}}
                }));
            results.push(json!({
                    "name":key, "instance":field.instance, "oracleField":field.tableau_id, "valueType":ty,
                    "source":{"kind":"groupBy","column":{"table":"Map","column":key}}
                }));
            query.fields.push(field);
        }
        let plan = serde_json::from_value(json!({
                "workbook":"workbook:map",
                "designs":[{"datasource":"test", "tables":[
                    {"name":"Map", "sourceTable":"Source", "deltaTable":"Derived", "columns":columns}
                ]}],
                "worksheets":[{"worksheet":sheet.id, "name":sheet.name, "datasource":"test",
                    "query":{"table":"Map", "result":results, "rowExistence":{"rule":"rows","column":"n"}}
                }]
            })).unwrap();
        let answer = GeographicAnswer {
            report: GeoReport {
                outcome: GateOutcome::Pass,
                rule: Default::default(),
                members: 2,
                resolved: 2,
                within: 2,
                parity_failures: 0,
                unknown: 0,
                by_outline: 2,
                sources: BTreeMap::new(),
                findings: Vec::new(),
            },
            dax: query.dax.clone().unwrap(),
            columns: vec!["lat".into(), "lon".into(), "area".into()],
            rows: vec![
                vec![
                    DaxValue::Int64(8),
                    DaxValue::Int64(13),
                    DaxValue::String("a".into()),
                ],
                vec![
                    DaxValue::Int64(21),
                    DaxValue::Int64(34),
                    DaxValue::String("b".into()),
                ],
            ],
        };
        let call = LiveCall {
            query: sheet.query,
            elapsed: Default::default(),
            result: Ok(LiveTable {
                columns: answer.columns.clone(),
                rows: answer
                    .rows
                    .iter()
                    .cloned()
                    .map(|r| r.into_iter().map(crate::runner::json_value).collect())
                    .collect(),
            }),
            status: CallStatus::Answered,
            cost: Default::default(),
        };
        let allowed = BTreeMap::from([(
            call.query.clone(),
            crate::util::sha256(answer.dax.as_bytes()),
        )]);
        let data = DataOutcome {
            model: String::new(),
            model_id: None,
            steps: Vec::new(),
            sheets: Vec::new(),
            g0: None,
            queries: Default::default(),
            plan,
            geographic: BTreeMap::from([(sheet.name, answer)]),
            capture: Default::default(),
            key: String::new(),
            artifacts: BTreeMap::new(),
            unheld_dates: Vec::new(),
            items: Default::default(),
            prints: Default::default(),
        };
        let render = Render {
            dashboards: vec![DashboardRender {
                settled: true,
                snapshot: json!({"charts":[{"id":sheet.dom_id,
                    "grammar":{"layers":[{}],"panes":[{"marks":[{"mark":"map"}]}]}
                }]}),
                ..DashboardRender::default()
            }],
            ..Render::default()
        };
        (input, data, render, call, allowed)
    }

    #[test]
    fn only_a_current_positive_outline_judgment_can_exclude_coordinate_numbers() {
        let (input, data, render, call, allowed) = setup();
        let compare = |enabled,
                       data: &DataOutcome,
                       render: &Render,
                       calls: &[LiveCall],
                       allowed: &BTreeMap<String, String>| {
            for_live(enabled, Some(data), &input, render, calls, allowed)
        };
        let one = std::slice::from_ref(&call);
        let axes = &compare(true, &data, &render, one, &allowed)[&call.query].axes;
        assert_eq!([axes[0].0.as_str(), axes[1].0.as_str()], ["lat", "lon"]);
        assert!(compare(false, &data, &render, one, &allowed).is_empty());
        let mut missing = data.clone();
        missing.geographic.clear();
        assert!(compare(true, &missing, &render, one, &allowed).is_empty());
        for (outcome, resolved, outline) in [
            (GateOutcome::Fail, 2, 2),
            (GateOutcome::Pass, 2, 0),
            (GateOutcome::Pass, 2, 1),
            (GateOutcome::Pass, 0, 0),
        ] {
            let mut unproven = data.clone();
            let report = &mut unproven.geographic.values_mut().next().unwrap().report;
            report.outcome = outcome;
            report.resolved = resolved;
            report.by_outline = outline;
            assert!(compare(true, &unproven, &render, one, &allowed).is_empty());
        }
        let mut wrong_state = allowed.clone();
        wrong_state.insert(call.query.clone(), crate::util::sha256(b"another state"));
        assert!(compare(true, &data, &render, one, &wrong_state).is_empty());
        let mut fallback = render.clone();
        fallback.dashboards[0].snapshot["charts"][0]["grammar"]["panes"][0]["marks"][0]["mark"] =
            json!("circle");
        assert!(compare(true, &data, &fallback, one, &allowed).is_empty());
        let mut again = call.clone();
        again.result.as_mut().unwrap().rows.reverse();
        assert_eq!(
            compare(
                true,
                &data,
                &render,
                &[call.clone(), again.clone()],
                &allowed
            )
            .len(),
            1
        );
        again.result.as_mut().unwrap().rows[0][0] = json!(55);
        assert!(compare(true, &data, &render, &[call.clone(), again], &allowed).is_empty());
        let mut absent_id = data.clone();
        absent_id.geographic.values_mut().next().unwrap().rows[0][2] = DaxValue::Blank;
        let mut no_id = call;
        no_id.result.as_mut().unwrap().rows[0][2] = Value::Null;
        assert!(compare(true, &absent_id, &render, &[no_id], &allowed).is_empty());
    }

    #[test]
    fn only_the_outline_and_its_unused_typed_coordinates_qualify() {
        let (input, data, _, _, _) = setup();
        let with = |app: &AppInput, plan: &DataPlan| fields(plan, app, &app.sheets[0]).is_some();
        assert!(with(&input, &data.plan));
        let mut renamed = data.plan.clone();
        renamed.designs[0].tables[0].columns[0].definition = ColumnDefinition::Copy {
            column: "Latitude (generated)".into(),
        };
        assert!(!with(&input, &renamed), "a same-named authored value");
        let mut ambiguous = data.plan.clone();
        let table = &mut ambiguous.designs[0].tables[0];
        table.columns.push(table.columns[0].clone());
        assert!(!with(&input, &ambiguous), "ambiguous result provenance");
        let mut symbol = input.clone();
        symbol.sheets[0]
            .chart
            .as_mut()
            .unwrap()
            .map
            .as_mut()
            .unwrap()
            .kind = MapKind::Symbol;
        assert!(!with(&symbol, &data.plan), "symbol map");
        let mut layered = input.clone();
        let layers = &mut layered.sheets[0].chart.as_mut().unwrap().layers;
        layers.push(layers[0].clone());
        assert!(!with(&layered, &data.plan), "second layer");
    }

    #[test]
    fn a_held_coordinate_report_is_not_reused_with_different_geography() {
        let (_, data, _, _, _) = setup();
        let mut changed = data.clone();
        changed
            .geographic
            .values_mut()
            .next()
            .unwrap()
            .report
            .by_outline = 0;
        let key = |maps, data| {
            crate::live_report_key("tree", b"capture", b"evidence", None, Some(data), maps).unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let steps = crate::steps::Steps::new(dir.path(), false, vec![]);
        let label = "live-gates";
        let held = || Some("generatedCoordinateNotCompared");
        let original = key(true, &data);
        steps.settle(label, &original, true).unwrap();
        assert_eq!(steps.reuse(label, &original, held).unwrap(), held());
        assert_eq!(
            steps.reuse(label, &key(true, &changed), held).unwrap(),
            None,
            "changed geography must not reuse a held report"
        );
        assert_ne!(original, key(false, &data));
        assert_eq!(key(false, &data), key(false, &changed));
    }

    #[test]
    fn a_map_label_on_a_business_field_uses_the_generated_coordinate() {
        let (mut input, data, render, call, allowed) = setup();
        let field = input.query(&call.query).unwrap().fields[0].key.clone();
        let layer = &mut input.sheets[0].chart.as_mut().unwrap().layers[0];
        layer.label.push(rfm_ir::app::FieldUseSpec {
            field,
            continuous: false,
        });
        let calls = std::slice::from_ref(&call);
        assert!(
            for_live(true, Some(&data), &input, &render, calls, &allowed).is_empty(),
            "a visible field label is drawn at the generated point"
        );
        input.sheets[0].chart.as_mut().unwrap().layers[0].labels_hidden = true;
        assert!(!for_live(true, Some(&data), &input, &render, calls, &allowed).is_empty());
    }

    #[test]
    fn a_map_label_with_literal_text_uses_the_generated_coordinate() {
        let (mut input, data, render, call, allowed) = setup();
        input.sheets[0].chart.as_mut().unwrap().layers[0].label_text =
            Some(vec![rfm_ir::app::MarkTextPart::Text {
                text: "Place".into(),
                style: None,
            }]);
        let calls = std::slice::from_ref(&call);
        assert!(
            for_live(true, Some(&data), &input, &render, calls, &allowed).is_empty(),
            "visible literal label text is drawn at the generated point"
        );
        input.sheets[0].chart.as_mut().unwrap().layers[0].labels_hidden = true;
        assert!(!for_live(true, Some(&data), &input, &render, calls, &allowed).is_empty());
    }

    #[test]
    fn a_coordinate_consumer_prevents_the_hold() {
        use rfm_ir::app::FieldUseSpec;
        let (input, data, _, call, _) = setup();
        let qualifies =
            |app: &AppInput, plan: &DataPlan| fields(plan, app, &app.sheets[0]).is_some();
        let axis = || FieldUseSpec {
            field: "lat".into(),
            continuous: true,
        };
        let mut tooltip = input.clone();
        tooltip.sheets[0].chart.as_mut().unwrap().layers[0]
            .tooltip
            .push(axis());
        assert!(!qualifies(&tooltip, &data.plan), "tooltip");
        let mut label = input.clone();
        label.sheets[0].chart.as_mut().unwrap().layers[0]
            .label
            .push(axis());
        assert!(!qualifies(&label, &data.plan), "label");
        let mut reference = input.clone();
        reference.sheets[0].chart.as_mut().unwrap().references.push(
            serde_json::from_value(json!({"kind":"line","axis":"lat","scope":"table",
            "value":{"kind":"constant","value":8.0},"plan":"reference:axis"}))
            .unwrap(),
        );
        assert!(!qualifies(&reference, &data.plan), "reference line");
        let mut sorted = input.clone();
        sorted.sheets[0].chart.as_mut().unwrap().headers.push(
            serde_json::from_value(json!({
                "field":"area", "sort":{"by":"field", "field":"lat", "direction":"ascending"}
            }))
            .unwrap(),
        );
        assert!(!qualifies(&sorted, &data.plan), "sort reads latitude");
        let mut action = input.clone();
        action.actions.push(
            serde_json::from_value(json!({
                "kind":"filter","id":"action:select","caption":"Select","export":"select",
                "sources":[{"sheet":input.sheets[0].id,"panes":[{"pane":0,"fields":["lat"]}]}],
                "targets":[]
            }))
            .unwrap(),
        );
        assert!(!qualifies(&action, &data.plan), "action");
        let mut control = data.plan.clone();
        control.worksheets[0].controls.push(serde_json::from_value(json!({
        "filter":"filter:latitude","oracleField":"[source].[lat (generated)]","listing":"range"
    })).unwrap());
        assert!(!qualifies(&input, &control), "control");
        let mut fused = input.clone();
        let other = input.queries.iter().find(|q| q.name != call.query).unwrap();
        let projected =
            |column| json!({"query":other.name,"columns":[{"member":"other", "fused":column}]});
        let join = |column| {
            serde_json::from_value(json!({
        "name":"fused-1", "export":"fused1", "dashboard":"dashboard:d",
        "members":[call.query, other.name], "variants":[{"status":"fused","template":{"segments":[]},"members":[
            {"query":call.query,"columns":[{"member":"lat","fused":"col1"},{"member":"lon","fused":"col2"}]},
            projected(column)
        ]}]
    })).unwrap()
        };
        fused.fused = vec![join("col3")];
        assert!(
            qualifies(&fused, &data.plan),
            "grouped with an unrelated query"
        );
        fused.fused = vec![join("col1")];
        assert!(
            !qualifies(&fused, &data.plan),
            "another consumer of a fused coordinate"
        );
    }
}
