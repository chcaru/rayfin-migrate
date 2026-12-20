//! The text Tableau draws on the marks, read from its scene by the evidence reader
//! (`labelSection` in `assets/evidence.js`): decoded here, zone by zone, failing a zone closed
//! when what the reader found does not hold together.
//!
//! The reader places each mark's text and lists its runs and, per pane that holds the mark's
//! tuple, the mark's dimension cells in the forms the highlight reader uses. This module groups
//! the runs into drawn lines and decodes the cells into native values (or, where Tableau's model
//! holds only the displayed text, that text: the evidence run reads no summary data to map it
//! back). A zone fails `inconsistent` when a mark's tuple is in none of the zone's panes, a cell
//! does not decode, two panes disagree on a value, or a run names a style that is not there.

use std::collections::BTreeMap;

use rfm_ir::oracle::{
    Column, Evidence, Failure, FailureReason, LabelLayer, LabelLine, LabelRun, LabelSet,
    LabelStyle, LabelValue, MarkLabel, NativeValue, Point, Rect, ZoneLabels,
};
use serde::Deserialize;
use serde_json::Value;

use super::highlights::{api_type, displayed, native};

/// The reader's `labels` section, when captured.
#[derive(Debug, Deserialize)]
pub(super) struct WireLabels {
    zones: Vec<WireZone>,
    /// How long the reading took, in milliseconds.
    #[serde(default)]
    ms: u64,
}

#[derive(Debug, Deserialize)]
struct WireZone {
    zone: i64,
    status: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    columns: Vec<WireColumn>,
    #[serde(default)]
    styles: Vec<LabelStyle>,
    #[serde(default)]
    marks: Vec<WireMark>,
}

#[derive(Debug, Deserialize)]
struct WireColumn {
    #[serde(rename = "fn")]
    field_id: String,
    #[serde(default)]
    caption: Option<String>,
    #[serde(rename = "dataType")]
    data_type: String,
}

#[derive(Debug, Deserialize)]
struct WireMark {
    layer: LabelLayer,
    tuple: u64,
    pane: [u32; 2],
    rect: Rect,
    runs: Vec<WireRun>,
    /// Per pane holding the tuple, its dimension cells; `null` when the zone has no pane data.
    #[serde(default)]
    cells: Option<Vec<WireCells>>,
}

#[derive(Debug, Deserialize)]
struct WireRun {
    text: String,
    x: f64,
    y: f64,
    style: u32,
}

#[derive(Debug, Deserialize)]
struct WireCells {
    /// Indices into the zone's columns.
    columns: Vec<usize>,
    cells: Vec<Value>,
}

/// Decodes the section: the zones, and how long the reader took.
pub(super) fn decode(wire: WireLabels) -> (Vec<ZoneLabels>, u64) {
    let zones = wire
        .zones
        .into_iter()
        .map(|zone| ZoneLabels {
            zone: zone.zone,
            labels: decode_zone(zone).map_or_else(Evidence::Failed, Evidence::Captured),
        })
        .collect();
    (zones, wire.ms)
}

fn decode_zone(zone: WireZone) -> Result<LabelSet, Failure> {
    let reason = match zone.status.as_str() {
        "captured" => None,
        "notFound" => Some(FailureReason::NotFound),
        "serverRendered" => Some(FailureReason::ServerRendered),
        "tooMany" => Some(FailureReason::TooMany),
        "inconsistent" => Some(FailureReason::Inconsistent),
        other => {
            return Err(Failure::new(
                FailureReason::InvalidResult,
                format!("the label reader returned status {other}"),
            ));
        }
    };
    if let Some(reason) = reason {
        let message = zone.message.unwrap_or_default();
        return Err(Failure::new(reason, message));
    }
    let columns: Vec<Column> = zone
        .columns
        .iter()
        .map(|c| Column {
            field_name: c.caption.clone().unwrap_or_else(|| c.field_id.clone()),
            field_id: Some(c.field_id.clone()),
            data_type: api_type(&c.data_type).unwrap_or(&c.data_type).to_owned(),
        })
        .collect();
    let marks = zone
        .marks
        .into_iter()
        .map(|mark| decode_mark(mark, &columns, zone.styles.len()))
        .collect::<Result<_, String>>()
        .map_err(|message| Failure::new(FailureReason::Inconsistent, message))?;
    Ok(LabelSet {
        columns,
        styles: zone.styles,
        marks,
    })
}

fn decode_mark(mark: WireMark, columns: &[Column], styles: usize) -> Result<MarkLabel, String> {
    let tuple = mark.tuple;
    if let Some(run) = mark
        .runs
        .iter()
        .find(|run| usize::try_from(run.style).map_or(true, |s| s >= styles))
    {
        return Err(format!(
            "tuple {tuple} has a run in style {} of {styles}",
            run.style
        ));
    }
    let values = values(tuple, mark.cells.as_deref(), columns)?;
    Ok(MarkLabel {
        layer: mark.layer,
        tuple,
        pane: mark.pane,
        rect: mark.rect,
        lines: lines(mark.runs),
        values,
    })
}

/// The runs as drawn lines: runs on one baseline are a line, lines top to bottom, runs in
/// Tableau's order.
fn lines(runs: Vec<WireRun>) -> Vec<LabelLine> {
    let mut lines: Vec<(f64, LabelLine)> = Vec::new();
    for run in runs {
        let label = LabelRun {
            text: run.text,
            origin: Point { x: run.x, y: run.y },
            style: run.style,
        };
        match lines.iter_mut().find(|(y, _)| (*y - run.y).abs() < 0.01) {
            Some((_, line)) => line.runs.push(label),
            None => lines.push((run.y, LabelLine { runs: vec![label] })),
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines.into_iter().map(|(_, line)| line).collect()
}

/// The mark's dimension values from every pane that holds its tuple; they must agree.
fn values(
    tuple: u64,
    found: Option<&[WireCells]>,
    columns: &[Column],
) -> Result<Vec<LabelValue>, String> {
    let found = match found {
        Some(found) if !found.is_empty() => found,
        _ => return Err(format!("tuple {tuple} is not in the zone's pane data")),
    };
    let mut values: BTreeMap<usize, (Option<NativeValue>, Option<String>)> = BTreeMap::new();
    for pane in found {
        if pane.columns.len() != pane.cells.len() {
            return Err(format!(
                "tuple {tuple} has {} cells for {} columns",
                pane.cells.len(),
                pane.columns.len()
            ));
        }
        for (&index, cell) in pane.columns.iter().zip(&pane.cells) {
            let column = columns
                .get(index)
                .ok_or_else(|| format!("tuple {tuple} names column {index}, which is not there"))?;
            let field = column.field_id.as_deref().unwrap_or(&column.field_name);
            let value = if let Some(value) = native(&column.data_type, cell) {
                (Some(value), None)
            } else if let Some(text) = displayed(&column.data_type, cell) {
                (None, Some(text.to_owned()))
            } else {
                return Err(format!("tuple {tuple} has no value for {field}: {cell}"));
            };
            match values.get(&index) {
                Some(seen) if *seen != value => {
                    return Err(format!(
                        "tuple {tuple} has two different values for {field} in different panes"
                    ));
                }
                Some(_) => {}
                None => {
                    values.insert(index, value);
                }
            }
        }
    }
    Ok(values
        .into_iter()
        .map(|(index, (value, shown))| LabelValue {
            column: u32::try_from(index).unwrap_or(u32::MAX),
            value,
            shown,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn decode_one(zone: Value) -> Evidence<LabelSet> {
        let wire: WireLabels = serde_json::from_value(json!({ "zones": [zone], "ms": 7 })).unwrap();
        let (mut zones, ms) = decode(wire);
        assert_eq!(ms, 7);
        zones.remove(0).labels
    }

    fn style() -> Value {
        json!({ "fontFamily": "Tableau Book", "fontSizePt": 9, "weight": 0, "fontStyle": 0,
                "underline": false, "strikethrough": false, "color": "#333333", "alpha": 255,
                "orientation": 1 })
    }

    fn zone(marks: Value) -> Value {
        json!({
            "zone": 4, "status": "captured",
            "columns": [
                { "fn": "[ds].[none:Basin:nk]", "caption": "Basin", "dataType": "cstring" },
                { "fn": "[ds].[none:Tardy:nk]", "caption": "Tardy", "dataType": "boolean" },
            ],
            "styles": [style(), style()],
            "marks": marks,
        })
    }

    fn mark(tuple: u64, cells: Value) -> Value {
        json!({
            "layer": "label", "tuple": tuple, "pane": [0, 1],
            "rect": { "x": 10, "y": 20, "width": 30, "height": 24 },
            "runs": [
                { "text": "QTD", "x": 12, "y": 40, "style": 1 },
                { "text": "-38K", "x": 10, "y": 28, "style": 0 },
                { "text": "", "x": 40, "y": 28, "style": 0 },
            ],
            "cells": cells,
        })
    }

    fn failure(evidence: &Evidence<LabelSet>) -> (FailureReason, String) {
        let failure = evidence.failure().expect("the zone failed");
        (failure.reason, failure.message.clone())
    }

    #[test]
    fn a_mark_is_joined_to_its_values_and_its_runs_are_drawn_lines() {
        let labels = decode_one(zone(json!([mark(
            17,
            json!([
                { "columns": [0], "cells": [["v", "Mesa"]] },
                // The same tuple in a second pane (a dual axis) with another dimension.
                { "columns": [0, 1], "cells": [["v", "Mesa"], ["f", "Punctual"]] },
            ])
        )])));
        let set = labels.captured().expect("captured");
        assert_eq!(set.columns[0].data_type, "string");
        assert_eq!(set.columns[1].data_type, "bool");
        let mark = &set.marks[0];
        assert_eq!(
            (mark.tuple, mark.pane, mark.layer),
            (17, [0, 1], LabelLayer::Label)
        );
        assert_eq!(
            mark.values,
            vec![
                LabelValue {
                    column: 0,
                    value: Some(NativeValue::String("Mesa".into())),
                    shown: None
                },
                LabelValue {
                    column: 1,
                    value: None,
                    shown: Some("Punctual".into())
                },
            ]
        );
        // Two baselines: the first line holds two runs (one of them empty), top to bottom.
        let texts: Vec<Vec<&str>> = mark
            .lines
            .iter()
            .map(|line| line.runs.iter().map(|run| run.text.as_str()).collect())
            .collect();
        assert_eq!(texts, vec![vec!["-38K", ""], vec!["QTD"]]);
        assert_eq!(mark.lines[1].runs[0].origin, Point { x: 12.0, y: 40.0 });
    }

    #[test]
    fn a_mark_of_a_pane_without_dimensions_has_no_values() {
        let labels = decode_one(zone(json!([mark(
            3,
            json!([{ "columns": [], "cells": [] }])
        )])));
        assert_eq!(labels.captured().unwrap().marks[0].values, Vec::new());
    }

    #[test]
    fn a_zone_fails_inconsistent_when_a_mark_does_not_join() {
        let cases = [
            (json!(null), "not in the zone's pane data"),
            (json!([]), "not in the zone's pane data"),
            (
                json!([{ "columns": [0], "cells": [["x"]] }]),
                "has no value for [ds].[none:Basin:nk]",
            ),
            (
                json!([
                    { "columns": [0], "cells": [["v", "Mesa"]] },
                    { "columns": [0], "cells": [["v", "Dune"]] },
                ]),
                "two different values",
            ),
            (
                json!([{ "columns": [5], "cells": [["v", "Mesa"]] }]),
                "names column 5",
            ),
            (
                json!([{ "columns": [0, 1], "cells": [["v", "Mesa"]] }]),
                "1 cells for 2 columns",
            ),
        ];
        for (cells, expected) in cases {
            let (reason, message) = failure(&decode_one(zone(json!([mark(9, cells.clone())]))));
            assert_eq!(reason, FailureReason::Inconsistent, "{cells}");
            assert!(message.contains(expected), "{cells}: {message}");
        }
        let mut bad = mark(9, json!([{ "columns": [], "cells": [] }]));
        bad["runs"][0]["style"] = json!(2);
        let (reason, message) = failure(&decode_one(zone(json!([bad]))));
        assert_eq!(reason, FailureReason::Inconsistent);
        assert!(message.contains("style 2 of 2"), "{message}");
    }

    #[test]
    fn a_zone_the_reader_could_not_read_fails_with_its_reason() {
        for (status, reason) in [
            ("notFound", FailureReason::NotFound),
            ("serverRendered", FailureReason::ServerRendered),
            ("tooMany", FailureReason::TooMany),
            ("inconsistent", FailureReason::Inconsistent),
            ("somethingElse", FailureReason::InvalidResult),
        ] {
            let labels = decode_one(json!({ "zone": 1, "status": status, "message": "why" }));
            assert_eq!(failure(&labels).0, reason, "{status}");
        }
    }
}
