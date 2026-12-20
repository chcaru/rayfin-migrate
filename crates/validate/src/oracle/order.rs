//! The order in which Tableau displays each zone's discrete headers, read from its scene's header
//! tree by the evidence reader (`orderSection` in `assets/evidence.js`): decoded here, zone by
//! zone, failing a zone closed when the tree does not hold together.
//!
//! The reader lists each side's header levels and, depth first in display order, every member of
//! them with its parent. This module checks what a consumer relies on: each member's level is a
//! level of its side, a member of level 0 has no parent and one of a deeper level has as its parent the last member
//! before it one level up (the tree is depth first), and a member of a shown level has text.

use rfm_ir::oracle::{
    Evidence, Failure, FailureReason, HeaderLocation, HeaderOrder, OrderLevel, OrderMember,
    OrderSide, ZoneOrder,
};
use serde::Deserialize;

/// The reader's `order` section, when captured.
#[derive(Debug, Deserialize)]
pub(super) struct WireOrder {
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
    rows: Option<WireSide>,
    #[serde(default)]
    columns: Option<WireSide>,
}

#[derive(Debug, Deserialize)]
struct WireSide {
    levels: Vec<OrderLevel>,
    members: Vec<OrderMember>,
    extent: f64,
}

/// Decodes the section: the zones, and how long the reader took.
pub(super) fn decode(wire: WireOrder) -> (Vec<ZoneOrder>, u64) {
    let zones = wire
        .zones
        .into_iter()
        .map(|zone| ZoneOrder {
            zone: zone.zone,
            order: decode_zone(zone).map_or_else(Evidence::Failed, Evidence::Captured),
        })
        .collect();
    (zones, wire.ms)
}

fn decode_zone(zone: WireZone) -> Result<HeaderOrder, Failure> {
    let reason = match zone.status.as_str() {
        "captured" => None,
        "notFound" => Some(FailureReason::NotFound),
        "serverRendered" => Some(FailureReason::ServerRendered),
        "tooMany" => Some(FailureReason::TooMany),
        "inconsistent" => Some(FailureReason::Inconsistent),
        other => {
            return Err(Failure::new(
                FailureReason::InvalidResult,
                format!("the order reader returned status {other}"),
            ));
        }
    };
    if let Some(reason) = reason {
        return Err(Failure::new(reason, zone.message.unwrap_or_default()));
    }
    let side = |side: Option<WireSide>, name: &str, locations: [HeaderLocation; 2]| {
        let side = side.ok_or_else(|| {
            Failure::new(
                FailureReason::InvalidResult,
                format!("the order reader returned no {name}"),
            )
        })?;
        check(&side, &locations).map_err(|message| {
            Failure::new(FailureReason::Inconsistent, format!("{name}: {message}"))
        })?;
        Ok::<_, Failure>(OrderSide {
            levels: side.levels,
            members: side.members,
            extent: side.extent,
        })
    };
    Ok(HeaderOrder {
        rows: side(
            zone.rows,
            "rows",
            [HeaderLocation::Left, HeaderLocation::Right],
        )?,
        columns: side(
            zone.columns,
            "columns",
            [HeaderLocation::Top, HeaderLocation::Bottom],
        )?,
    })
}

fn check(side: &WireSide, locations: &[HeaderLocation; 2]) -> Result<(), String> {
    if let Some(level) = side
        .levels
        .iter()
        .find(|l| !locations.contains(&l.location))
    {
        return Err(format!(
            "the header {} is drawn {:?}",
            level.field, level.location
        ));
    }
    // The last member seen at each level: in depth-first order, a member's parent is the last one a level up.
    let mut last: Vec<Option<u32>> = Vec::new();
    for (index, member) in side.members.iter().enumerate() {
        let level = usize::try_from(member.level)
            .ok()
            .and_then(|l| side.levels.get(l))
            .ok_or_else(|| {
                format!(
                    "member {index} is of level {} of {}",
                    member.level,
                    side.levels.len()
                )
            })?;
        match (member.level, member.parent) {
            (0, None) => {}
            (0, Some(parent)) => {
                return Err(format!("member {index} of level 0 has parent {parent}"));
            }
            (_, None) => {
                return Err(format!(
                    "member {index} of level {} has no parent",
                    member.level
                ));
            }
            (depth, Some(parent)) => {
                let up = usize::try_from(depth - 1)
                    .ok()
                    .and_then(|l| last.get(l).copied().flatten());
                if up != Some(parent) {
                    return Err(format!(
                        "member {index} of level {depth} has parent {parent}, not the last member one level up"
                    ));
                }
            }
        }
        let depth = usize::try_from(member.level).unwrap_or(usize::MAX);
        last.truncate(depth);
        last.resize(depth, None);
        last.push(u32::try_from(index).ok());
        if !level.hidden && member.text.is_none() {
            return Err(format!("member {index} has no text and its level is shown"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn zone(rows: serde_json::Value) -> Evidence<HeaderOrder> {
        let wire: WireOrder = serde_json::from_value(json!({
            "zones": [{ "zone": 1, "status": "captured", "rows": rows,
                        "columns": { "levels": [], "members": [], "extent": 0 } }],
            "ms": 3,
        }))
        .expect("wire");
        let (mut zones, ms) = decode(wire);
        assert_eq!(ms, 3);
        zones.remove(0).order
    }

    fn rows(hidden: bool, members: serde_json::Value) -> serde_json::Value {
        json!({
            "levels": [
                { "field": "a", "caption": "A", "hidden": false, "location": "left" },
                { "field": "b", "caption": "B", "hidden": hidden, "location": "left" },
            ],
            "members": members,
            "extent": 40,
        })
    }

    fn member(level: u32, parent: Option<u32>, text: Option<&str>) -> serde_json::Value {
        json!({ "level": level, "parent": parent, "text": text, "offset": 0, "size": 10 })
    }

    fn message(order: &Evidence<HeaderOrder>) -> &str {
        let failure = order.failure().expect("a failure");
        assert_eq!(failure.reason, FailureReason::Inconsistent);
        &failure.message
    }

    #[test]
    fn a_tree_that_holds_together_is_kept_in_display_order() {
        let order = zone(rows(
            false,
            json!([
                member(0, None, Some("x")),
                member(1, Some(0), Some("p")),
                member(0, None, Some("y")),
                member(1, Some(2), Some("")),
            ]),
        ));
        let rows = &order.captured().expect("captured").rows;
        assert_eq!(rows.members[3].parent, Some(2));
        assert_eq!(rows.members[3].text.as_deref(), Some(""));
    }

    #[test]
    fn a_member_whose_parent_is_not_the_last_one_a_level_up_fails_the_zone() {
        let order = zone(rows(
            false,
            json!([
                member(0, None, Some("x")),
                member(0, None, Some("y")),
                member(1, Some(0), Some("p")),
            ]),
        ));
        assert!(message(&order).contains("member 2 of level 1 has parent 0"));
        let order = zone(rows(false, json!([member(1, Some(0), Some("p"))])));
        assert!(message(&order).contains("member 0 of level 1 has parent 0"));
        let order = zone(rows(false, json!([member(2, None, Some("p"))])));
        assert!(message(&order).contains("member 0 is of level 2 of 2"));
    }

    #[test]
    fn a_member_of_a_shown_level_without_text_fails_the_zone() {
        let hidden = zone(rows(
            true,
            json!([member(0, None, Some("x")), member(1, Some(0), None)]),
        ));
        assert!(hidden.captured().is_some());
        let shown = zone(rows(false, json!([member(0, None, None)])));
        assert!(message(&shown).contains("member 0 has no text and its level is shown"));
    }

    #[test]
    fn a_header_on_the_wrong_side_or_an_unknown_status_fails_the_zone() {
        let order = zone(json!({
            "levels": [{ "field": "a", "caption": "A", "location": "top" }],
            "members": [], "extent": 0,
        }));
        assert!(message(&order).starts_with("rows: the header a is drawn Top"));
        let wire: WireOrder = serde_json::from_value(json!({
            "zones": [{ "zone": 1, "status": "odd" }, { "zone": 2, "status": "tooMany", "message": "m" }],
        }))
        .expect("wire");
        let (zones, _) = decode(wire);
        assert_eq!(
            zones[0].order.failure().map(|f| f.reason),
            Some(FailureReason::InvalidResult)
        );
        assert_eq!(
            zones[1]
                .order
                .failure()
                .map(|f| (f.reason, f.message.as_str())),
            Some((FailureReason::TooMany, "m"))
        );
    }
}
