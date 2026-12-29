//! Internal facts from the same bounded documents the inventory reads.

use crate::Limit;
use crate::budget::Budget;
use crate::budget::Text;
use crate::decode::is_authoring_metadata;
use crate::json::{Json, Value};
use crate::produce::number_format::adorns_only;
use crate::visual::{POSITION_MEMBERS, ROOT_MEMBERS};

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ElementFormat {
    #[default]
    None,
    LabelNamed,
    GeneralNamed,
    Refused,
}

impl ElementFormat {
    fn saved(code: &str, chart_label: bool) -> Self {
        let code = code
            .strip_prefix('\'')
            .and_then(|inner| inner.strip_suffix('\''))
            .unwrap_or(code);
        if code.is_empty() {
            Self::None
        } else if chart_label {
            Self::LabelNamed
        } else if adorns_only(code) {
            Self::GeneralNamed
        } else {
            Self::Refused
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct VisualFacts {
    pub(crate) has_root_group: bool,
    pub(crate) plain_slicer_data: bool,
    pub(crate) conditional_formatting: bool,
    pub(crate) analytics_line: bool,
    pub(crate) drill_disabled: bool,
    pub(crate) element_format: ElementFormat,
    pub(crate) units_none: Option<bool>,
    pub(crate) label_precision: bool,
    pub(crate) logarithmic_axis: bool,
    pub(crate) member: Option<Text>,
}

pub(crate) fn read(b: &Budget, container: &Json) -> Result<VisualFacts, Limit> {
    let mut facts = VisualFacts::default();
    let Some(body) = get(b, container, "visual")? else {
        return Ok(facts);
    };
    let kind = get(b, body, "visualType")?.and_then(|v| v.text().ok());
    if kind.is_some_and(|kind| kind.as_str() == "slicer") {
        facts.plain_slicer_data = plain_slicer_data(b, body)?;
        return Ok(facts);
    }
    if !matches!(
        kind.map(Text::as_str),
        Some(
            "card"
                | "clusteredColumnChart"
                | "clusteredBarChart"
                | "barChart"
                | "lineChart"
                | "treemap"
        )
    ) {
        return Ok(facts);
    }
    let card = kind.is_some_and(|kind| kind.as_str() == "card");

    for (name, value) in members(b, body)? {
        match name.as_str() {
            "visualType" | "drillFilterOtherVisuals" | "dataReduction" => {}
            "query" => query(b, value, &mut facts)?,
            "objects" => objects(b, value, "objects", card, &mut facts)?,
            "visualContainerObjects" => {
                objects(b, value, "visualContainerObjects", card, &mut facts)?;
            }
            _ => bad_member(b, &mut facts, &[name])?,
        }
    }
    for (name, value) in members(b, container)? {
        if !ROOT_MEMBERS.contains(&name.as_str()) && !is_authoring_metadata(name) {
            bad_member(b, &mut facts, &[name])?;
        } else if name.as_str() == "position" {
            for (key, _) in members(b, value)? {
                if !POSITION_MEMBERS.contains(&key.as_str()) && !is_authoring_metadata(key) {
                    bad_member(b, &mut facts, &["position", key])?;
                }
            }
        }
    }
    Ok(facts)
}

fn plain_slicer_data(b: &Budget, body: &Json) -> Result<bool, Limit> {
    let Some(objects) = get(b, body, "objects")? else {
        return Ok(false);
    };
    if get(b, objects, "selection")?.is_some() {
        return Ok(false);
    }
    let Some(entry) = get(b, objects, "data")?.and_then(|data| data.len_is_one().ok()) else {
        return Ok(false);
    };
    let Some(properties) = get(b, entry, "properties")? else {
        return Ok(false);
    };
    Ok(
        members(b, entry)?.all(|(name, _)| name.as_str() == "properties")
            && members(b, properties)?.all(|(name, _)| name.as_str() == "mode"),
    )
}

fn get<'a>(b: &Budget, node: &'a Json, key: &str) -> Result<Option<&'a Json>, Limit> {
    match node.members() {
        Ok(fields) => fields.get(b, key),
        Err(_) => Ok(None),
    }
}

fn members<'a>(
    b: &Budget,
    node: &'a Json,
) -> Result<impl Iterator<Item = (&'a Text, &'a Json)>, Limit> {
    let map = node.members().ok();
    b.step(map.map_or(0, |m| m.iter().count() as u64))?;
    Ok(map.into_iter().flat_map(|m| m.iter()))
}

fn bad_member(b: &Budget, facts: &mut VisualFacts, path: &[&str]) -> Result<(), Limit> {
    if facts.member.is_none() {
        facts.member = Some(b.joined_by(path, ".")?);
    }
    Ok(())
}

fn query(b: &Budget, node: &Json, facts: &mut VisualFacts) -> Result<(), Limit> {
    for (name, value) in members(b, node)? {
        match name.as_str() {
            "queryState" | "sortDefinition" | "dataReduction" => {}
            "isDrillDisabled" => facts.drill_disabled = true,
            "options" => {
                for (key, _) in members(b, value)? {
                    if !matches!(
                        key.as_str(),
                        "allowBinnedLineSample" | "allowOverlappingPointsSample"
                    ) {
                        bad_member(b, facts, &["query", "options", key])?;
                    }
                }
            }
            _ => bad_member(b, facts, &["query", name])?,
        }
    }
    Ok(())
}

fn objects(
    b: &Budget,
    node: &Json,
    prefix: &str,
    card: bool,
    facts: &mut VisualFacts,
) -> Result<(), Limit> {
    if node.members().is_err() {
        return bad_member(b, facts, &[prefix]);
    }
    for (name, entries) in members(b, node)? {
        let name = name.as_str();
        let mut restricted = None;
        if prefix == "objects" {
            match name {
                "trend"
                | "forecast"
                | "y1AxisReferenceLine"
                | "xAxisReferenceLine"
                | "averageLine" => {
                    facts.analytics_line = true;
                    continue;
                }
                "categoryAxis" | "categoryLabels" | "columnFormatting" | "columnHeaders"
                | "columnWidth" | "dataPoint" | "grid" | "labels" | "layout" | "legend"
                | "lineStyles" | "seriesLabels" | "total" | "valueAxis" | "values" | "wordWrap" => {
                }
                "general" => restricted = Some(&["formatString"][..]),
                "y2Axis" if !card => restricted = Some(&["logAxisScale", "secLogAxisScale"][..]),
                _ => {
                    bad_member(b, facts, &[prefix, name])?;
                    continue;
                }
            }
        }
        let Ok(entries) = entries.items() else {
            bad_member(b, facts, &[prefix, name])?;
            continue;
        };
        let mut has_restricted = false;
        for item in b.visits(entries.iter()) {
            let Some(properties) = get(b, item?, "properties")? else {
                continue;
            };
            for (key, value) in members(b, properties)? {
                if prefix == "objects" {
                    if let Some(allowed) = restricted {
                        if allowed.contains(&key.as_str()) {
                            has_restricted = true;
                        } else {
                            bad_member(b, facts, &[prefix, name])?;
                        }
                    }
                    formatting_fact(b, facts, card, name, key, value)?;
                }
                facts.conditional_formatting |= conditional(b, value)?;
            }
        }
        if restricted.is_some() && !has_restricted {
            bad_member(b, facts, &[prefix, name])?;
        }
    }
    Ok(())
}

fn literal<'a>(b: &Budget, value: &'a Json) -> Result<Option<&'a Json>, Limit> {
    let Some(expr) = get(b, value, "expr")? else {
        return Ok(None);
    };
    let Some(literal) = get(b, expr, "Literal")? else {
        return Ok(None);
    };
    get(b, literal, "Value")
}

fn formatting_fact(
    b: &Budget,
    facts: &mut VisualFacts,
    card: bool,
    object: &str,
    key: &str,
    value: &Json,
) -> Result<(), Limit> {
    match (card, object, key) {
        (_, "general", "formatString")
        | (
            false,
            "labels",
            "valueCustomFormatString"
            | "titleCustomFormatString"
            | "detailCustomFormatString"
            | "valueFormatString"
            | "titleFormatString"
            | "detailFormatString",
        ) => {
            let chart_label = object == "labels";
            let code = literal(b, value)?.unwrap_or(value);
            if code.present() {
                let state = match code.text() {
                    Ok(text) => {
                        b.step(text.len() as u64)?;
                        ElementFormat::saved(text.as_str(), chart_label)
                    }
                    Err(_) if chart_label => ElementFormat::LabelNamed,
                    Err(_) => ElementFormat::Refused,
                };
                if state > facts.element_format {
                    facts.element_format = state;
                }
            }
        }
        (true, "labels", "labelDisplayUnits") => {
            let unit = literal(b, value)?.unwrap_or(value);
            let none = match &unit.value {
                Value::Number(s) | Value::Text(s) => {
                    let text = s.as_str();
                    b.json_number(
                        text.strip_suffix(['D', 'd', 'L', 'l', 'M', 'm'])
                            .unwrap_or(text),
                    )?
                    .and_then(|n| n.as_f64())
                    .is_some_and(|n| n.total_cmp(&1.0).is_eq())
                }
                _ => false,
            };
            facts.units_none = Some(facts.units_none.unwrap_or(true) && none);
        }
        (true, "labels", "labelPrecision") => facts.label_precision = true,
        (false, "categoryAxis", "logAxisScale")
        | (false, "valueAxis" | "y2Axis", "logAxisScale" | "secLogAxisScale") => {
            let saved = literal(b, value)?;
            let literal_false = saved.unwrap_or(value).bool().is_ok_and(|value| !value);
            let encoded_false = saved
                .and_then(|v| v.text().ok())
                .is_some_and(|s| s.as_str() == "false");
            facts.logarithmic_axis |= !literal_false && !encoded_false;
        }
        _ => {}
    }
    Ok(())
}

fn conditional(b: &Budget, value: &Json) -> Result<bool, Limit> {
    match &value.value {
        Value::Array(values) => {
            for child in b.visits(values.iter()) {
                if conditional(b, child?)? {
                    return Ok(true);
                }
            }
        }
        Value::Object(_) => {
            for (name, child) in members(b, value)? {
                if name.as_str() == "expr" {
                    if get(b, child, "Literal")?.is_none()
                        && get(b, child, "ThemeDataColor")?.is_none()
                    {
                        return Ok(true);
                    }
                } else if conditional(b, child)? {
                    return Ok(true);
                }
            }
        }
        _ => {}
    }
    Ok(false)
}
