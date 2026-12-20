//! Every G4b and G4c difference of a batch in one list (`zones.json`, beside `portfolio.json`):
//! what the portfolio counts per gate, line by line, so that a lane reads its checks across a
//! batch rather than report by report.

use std::collections::BTreeSet;
use std::path::Path;

use rfm_ir::gates::{DataMode, G4bReport, G4cReport, GateId, GateOutcome, RunScorecard};
use serde::{Deserialize, Serialize};

use crate::portfolio::Row;
use crate::score::variant;
use crate::util;

/// The name of the list, beside `portfolio.json`.
pub const ZONES: &str = "zones.json";

/// The version of [`Zones`].
pub const ZONES_VERSION: u32 = 1;

/// Every failed G4b and G4c check of a batch's workbooks, in the manifest's order, then each
/// report's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Zones {
    /// [`ZONES_VERSION`].
    pub version: u32,
    /// The differences.
    pub rows: Vec<ZoneDifference>,
}

/// One failed check of a zone: a G4b issue, or one difference of a failed G4c comparison (a G4c
/// check that failed without naming a difference is one line without `kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneDifference {
    /// The manifest id.
    pub workbook: String,
    /// `G4b` or `G4c`.
    pub gate: String,
    /// `fixture` or `live`.
    pub mode: String,
    /// The dashboard.
    pub dashboard: String,
    /// The zone: the app's DOM id, else Tableau's zone id as `#<id>`.
    pub zone: String,
    /// The worksheet the zone draws, when G4c names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// The check: G4b's issue kind (`legendRamp`, `title`, …) or G4c's comparison (`tooltips`,
    /// `axes`, …).
    pub check: String,
    /// Which of the zone's elements G4c compared, when it has several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// G4c's difference kind (`text`, `fontSize`, `color`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Where, for G4c: the line, run, side or entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Tableau's value, for G4c.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    /// The app's value, for G4c.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    /// G4b's message (which carries both sides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The check is covered by an accepted deviation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accepted: bool,
}

/// The list over the scorecards the rows name in `out`; a run whose reports cannot be read adds
/// nothing.
#[must_use]
pub fn zones(out: &Path, rows: &[Row]) -> Zones {
    let rows = rows
        .iter()
        .filter_map(|row| {
            let path = out.join(row.scorecard.as_deref()?);
            let card: RunScorecard = util::read_json(&path).ok()?;
            Some(of(&row.id, path.parent()?, &card))
        })
        .flatten()
        .collect();
    Zones {
        version: ZONES_VERSION,
        rows,
    }
}

/// One run's lines, from the reports its scorecard names under `dir`.
#[must_use]
pub fn of(workbook: &str, dir: &Path, card: &RunScorecard) -> Vec<ZoneDifference> {
    let accepted: BTreeSet<(GateId, Option<DataMode>, &str, &str)> = card
        .failed_checks
        .iter()
        .filter(|c| c.accepted.is_some())
        .map(|c| (c.gate, c.mode, c.subject.as_str(), c.check.as_str()))
        .collect();
    let report = |key: String| card.artifacts.get(&key).map(|p| dir.join(p));
    let mut lines = Vec::new();
    for mode in [DataMode::Fixture, DataMode::Live] {
        let m = variant(&mode);
        let line = |gate: GateId, dashboard: &str, zone: &str, check: String| ZoneDifference {
            workbook: workbook.to_owned(),
            gate: if gate == GateId::G4b { "G4b" } else { "G4c" }.to_owned(),
            mode: m.clone(),
            dashboard: dashboard.to_owned(),
            zone: zone.to_owned(),
            worksheet: None,
            accepted: accepted.contains(&(
                gate,
                Some(mode),
                format!("{dashboard}/{zone}").as_str(),
                check.as_str(),
            )),
            check,
            subject: None,
            kind: None,
            at: None,
            expected: None,
            actual: None,
            message: None,
        };
        if let Some(b) =
            report(format!("reports.g4b.{m}")).and_then(|p| util::read_json::<G4bReport>(&p).ok())
        {
            for dashboard in &b.dashboards {
                for zone in &dashboard.zones {
                    let name = if zone.zone.is_empty() {
                        zone.zone_id.map(|id| format!("#{id}")).unwrap_or_default()
                    } else {
                        zone.zone.clone()
                    };
                    for issue in &zone.issues {
                        lines.push(ZoneDifference {
                            message: Some(issue.message.clone()),
                            ..line(
                                GateId::G4b,
                                &dashboard.dashboard,
                                &name,
                                variant(&issue.kind),
                            )
                        });
                    }
                }
            }
        }
        if let Some(c) =
            report(format!("reports.g4c.{m}")).and_then(|p| util::read_json::<G4cReport>(&p).ok())
        {
            for dashboard in &c.dashboards {
                for zone in &dashboard.zones {
                    for check in zone
                        .checks
                        .iter()
                        .filter(|c| c.outcome == GateOutcome::Fail)
                    {
                        let base = ZoneDifference {
                            worksheet: zone.worksheet.clone(),
                            subject: check.subject.clone(),
                            ..line(
                                GateId::G4c,
                                &dashboard.dashboard,
                                &zone.zone,
                                variant(&check.check),
                            )
                        };
                        if check.differences.is_empty() {
                            lines.push(base);
                            continue;
                        }
                        for d in &check.differences {
                            lines.push(ZoneDifference {
                                kind: Some(d.kind.clone()),
                                at: Some(d.at.clone()),
                                expected: Some(d.expected.clone()),
                                actual: Some(d.actual.clone()),
                                ..base.clone()
                            });
                        }
                    }
                }
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_g4b_issue_and_g4c_difference_is_one_line_and_an_accepted_one_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let b = serde_json::json!({
            "app": "a", "outcome": "fail",
            "dashboards": [{
                "dashboard": "D", "outcome": "fail",
                "counts": {"drawn": 2, "compared": 2, "unreported": 0, "undrawnObjects": 0, "passing": 0},
                "zones": [
                    {"zone": "legend-4", "kind": "legend", "issues": [
                        {"kind": "legendRamp", "message": "ramp ends #fff..#000, Tableau's #eee..#111"}
                    ]},
                    {"zone": "", "zoneId": 7, "kind": "text", "issues": [
                        {"kind": "text", "message": "missing 'Total'"}
                    ]}
                ]
            }]
        });
        let c = serde_json::json!({
            "app": "a", "outcome": "fail",
            "evidence": {"status": "compared"},
            "dashboards": [{
                "dashboard": "D", "domId": "d", "outcome": "fail",
                "zones": [{
                    "zone": "bar-1", "worksheet": "W", "outcome": "fail",
                    "checks": [
                        {"check": "tooltips", "outcome": "fail", "differences": [
                            {"kind": "text", "at": "line 1", "expected": "Sales: 1", "actual": "Sales: 2"},
                            {"kind": "fontSize", "at": "line 1 run 1", "expected": "12", "actual": "11"}
                        ]},
                        {"check": "axes", "outcome": "pass"},
                        {"check": "markColours", "outcome": "fail"}
                    ]
                }]
            }]
        });
        util::write_json(&dir.path().join("reports/g4b.live.json"), &b).unwrap();
        util::write_json(&dir.path().join("reports/g4c.fixture.json"), &c).unwrap();
        let mut card: RunScorecard = serde_json::from_value(serde_json::json!({
            "version": 4,
            "tool": {"version": "0", "commit": "c"},
            "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
            "passed": false, "result": "failed", "tokens": 0,
            "gates": [], "dashboards": [], "worksheets": [], "steps": [],
            "placeholders": {}, "diagnostics": {},
            "artifacts": {
                "reports.g4b.live": "reports/g4b.live.json",
                "reports.g4c.fixture": "reports/g4c.fixture.json"
            },
            "failedChecks": [{
                "gate": "g4b", "mode": "live", "subject": "D/legend-4", "check": "legendRamp",
                "message": "m", "accepted": {"reason": "r", "acceptedBy": "p"}
            }]
        }))
        .unwrap();
        card.failed_checks.truncate(1);
        let lines = of("w", dir.path(), &card);
        let short: Vec<String> = lines
            .iter()
            .map(|l| {
                format!(
                    "{} {} {}/{} {} {}{}{}",
                    l.gate,
                    l.mode,
                    l.dashboard,
                    l.zone,
                    l.check,
                    l.kind.as_deref().unwrap_or("-"),
                    l.expected
                        .as_ref()
                        .map(|e| format!(" {e:?}->{:?}", l.actual.as_deref().unwrap_or("")))
                        .unwrap_or_default(),
                    if l.accepted { " (accepted)" } else { "" }
                )
            })
            .collect();
        assert_eq!(
            short,
            [
                "G4c fixture D/bar-1 tooltips text \"Sales: 1\"->\"Sales: 2\"",
                "G4c fixture D/bar-1 tooltips fontSize \"12\"->\"11\"",
                "G4c fixture D/bar-1 markColours -",
                "G4b live D/legend-4 legendRamp - (accepted)",
                "G4b live D/#7 text -",
            ]
        );
        assert_eq!(lines[0].worksheet.as_deref(), Some("W"));
        assert!(lines[3].message.as_deref().unwrap().contains("Tableau's"));
    }
}
