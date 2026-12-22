//! Producer-only facts from the same bounded documents the inventory reads.

use crate::Limit;
use crate::budget::Budget;
use crate::budget::Text;
use crate::json::{Json, Value};

#[derive(Debug, Default)]
pub(crate) struct VisualFacts {
    pub(crate) has_root_group: bool,
    pub(crate) expansion: bool,
    pub(crate) expansion_role: Option<Text>,
    pub(crate) conditional_formatting: bool,
    pub(crate) analytics_line: bool,
    pub(crate) drill_disabled: bool,
    pub(crate) member: Option<Text>,
}

pub(crate) fn read(b: &Budget, container: &Json) -> Result<VisualFacts, Limit> {
    let mut facts = VisualFacts::default();
    let Some(body) = get(b, container, "visual")? else {
        return Ok(facts);
    };
    let kind = get(b, body, "visualType")?.and_then(|v| v.text().ok());
    if !matches!(
        kind.map(Text::as_str),
        Some("card" | "clusteredColumnChart" | "clusteredBarChart" | "lineChart")
    ) {
        return Ok(facts);
    }

    for (name, value) in members(b, body)? {
        match name.as_str() {
            "visualType" | "drillFilterOtherVisuals" | "dataReduction" => {}
            "expansionStates" => {
                let states = value.items().ok();
                facts.expansion = !states.is_some_and(|x| x.is_empty());
                if let Some(first) = states.and_then(|x| x.first())
                    && let Some(roles) = get(b, first, "roles")?
                {
                    facts.expansion_role = roles
                        .items()
                        .ok()
                        .and_then(|x| x.first())
                        .and_then(|x| x.text().ok())
                        .cloned();
                }
            }
            "query" => query(b, value, &mut facts)?,
            "objects" => objects(b, value, "objects", &mut facts)?,
            "visualContainerObjects" => {
                objects(b, value, "visualContainerObjects", &mut facts)?;
            }
            _ => bad_member(b, &mut facts, &[name])?,
        }
    }
    Ok(facts)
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

fn objects(b: &Budget, node: &Json, prefix: &str, facts: &mut VisualFacts) -> Result<(), Limit> {
    if node.members().is_err() {
        return bad_member(b, facts, &[prefix]);
    }
    for (name, entries) in members(b, node)? {
        let name = name.as_str();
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
        for item in b.visits(entries.iter()) {
            let Some(properties) = get(b, item?, "properties")? else {
                continue;
            };
            for (_, value) in members(b, properties)? {
                facts.conditional_formatting |= conditional(b, value)?;
            }
        }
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
