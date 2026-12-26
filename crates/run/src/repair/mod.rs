//! The hand-off to a finishing agent (`rayfin-migrate repair`; `docs/repair-and-learning.md`,
//! "The bounded repair agent"): every residual item of a run, grouped so that a cause is fixed
//! once, with the files of the generated app it concerns, the emitted tests that pin them and the
//! gates that re-check it. The tool calls no model: it writes the bounded inputs and re-checks the
//! result; whoever runs an agent brings their own.
//!
//! An item groups the findings of one workbook that share a gate, a check, a kind of difference
//! and its wording with what varies from zone to zone replaced ([`normalise`]); fixture and live
//! findings of one cause are one item. Its id is derived from that key, so it is the same when
//! the app is generated again and its findings come in another order.

mod brief;
mod check;
mod definition;
mod findings;
pub mod inputs;
mod normalise;
pub mod notes;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::gates::DataMode;
use rfm_ir::plan::Remedy;
use rfm_plan::blockers;
use serde::Serialize;

pub use brief::{INSTRUCTION_PAGE, MAX_ROWS, brief};
pub use check::{
    CHECK_VERSION, CheckOptions, CheckOutcome, CheckRef, Edits, Forbidden, G1Run, GateRun,
    ModelFailure, ModelQuery, Reached, RepairCheck, ShapeTally, SubjectOutcome, check,
};
pub use findings::ItemClass;
use findings::{Cause, Finding, cause_name};
pub use inputs::{Inputs, Source, SourceMap, locate};

use crate::{Error, util};

/// The version of [`RepairList`]'s shape: raised when a field changes meaning.
pub const LIST_VERSION: u32 = 1;

/// Local source model retained beside a filled map comparison for repair rechecks.
pub const OUTLINE_MODEL: &str = "state/outline-model.json";

/// The page that says, for every blocker, what a person can do about it.
pub const BLOCKERS_PAGE: &str = "docs/user/blockers.md";

/// `repair list`: every residual item of a run or an assembled app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairList {
    /// [`LIST_VERSION`].
    pub version: u32,
    /// The app's package name.
    pub app: String,
    /// What was read.
    pub source: Source,
    /// How many of each there are.
    pub counts: Counts,
    /// The items, those with the most checks first.
    pub items: Vec<Item>,
}

/// The counts of a [`RepairList`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// Items.
    pub items: usize,
    /// What the items group, each once, counted as the scorecard counts it: failed checks (by
    /// gate, data mode, subject and check), worksheets without a query, unserved states of a
    /// query module, parts a sheet leaves out, gates left unevaluated.
    pub checks: usize,
    /// Lines of the reports behind the checks (a G4c check lists one line per difference).
    pub findings: usize,
    /// Items by class.
    pub by_class: BTreeMap<ItemClass, usize>,
}

/// One residual item: the findings of one cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Stable under regeneration: `r-` and the first twelve hex digits of the SHA-256 of the
    /// app's package name and [`Item::key`].
    pub id: String,
    /// What the findings share: gate, check, kind of difference and wording, joined with `|`.
    pub key: String,
    /// What kind of residual it is.
    pub class: ItemClass,
    /// The gate as the scorecard names it (`g4c`, `liveData`), or `plan` for what the planner
    /// left out.
    pub gate: String,
    /// The check.
    pub check: String,
    /// The kind of difference, for G4c.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The wording the findings share, with what varies replaced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wording: Option<String>,
    /// The data modes it was found in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<DataMode>,
    /// How many checks it groups ([`Counts::checks`]); a check whose differences fall in
    /// several items counts in each.
    pub checks: usize,
    /// How many lines of the reports ([`Counts::findings`]).
    pub findings: usize,
    /// What the findings are about, by chart shape, then name.
    pub subjects: Vec<Subject>,
    /// The files of the app that draw the subjects, from its source map (relative to the app).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The emitted tests that pin the subjects.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    /// The gates that judge the item again after an edit.
    pub recheck: Vec<String>,
    /// Whether an edit to the app can close it, by what the blocker page says can be done.
    pub fixable: bool,
    /// What a person can do, by the blocker page, for the constructs behind it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remedies: Vec<Remedy>,
    /// The constructs behind it, each with its row of the blocker page.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<BlockerRef>,
    /// Why it has no brief, or what to supply.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether `repair brief` writes one for it.
    pub brief: bool,
    /// The items it follows from, closed with them: a zone whose query fails because its
    /// worksheet has no query yet follows from that worksheet's item.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<String>,
    /// The findings it groups, for its brief.
    #[serde(skip)]
    pub(crate) lines: Vec<Finding>,
}

/// One subject of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    /// As the gate names it: `dashboard/zone`, a worksheet, a query, a dashboard.
    pub subject: String,
    /// The dashboard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<String>,
    /// The zone's DOM id (or `#` and Tableau's zone id).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// The worksheet it draws or is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// The worksheet's chart shape: its layers' distinct marks joined with `+`, or `none`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// The data modes it was found in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<DataMode>,
    /// How many lines of the reports.
    pub findings: usize,
}

/// A construct behind an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockerRef {
    /// Its name in the blocker registry.
    pub name: String,
    /// Its row of the blocker page, relative to the repository.
    pub page: String,
    /// What a person can do about it.
    pub remedies: Vec<Remedy>,
}

/// Every residual item of the run or assembled app at `dir` ([`locate`]).
///
/// # Errors
///
/// As [`locate`].
pub fn list(dir: &Path) -> Result<RepairList, Error> {
    let inputs = locate(dir)?;
    Ok(list_of(&inputs))
}

/// Every residual item of `inputs`.
#[must_use]
pub fn list_of(inputs: &Inputs) -> RepairList {
    let items = items(inputs);
    let mut counts = Counts {
        items: items.len(),
        ..Counts::default()
    };
    for item in &items {
        counts.findings += item.findings;
        *counts.by_class.entry(item.class).or_default() += 1;
    }
    counts.checks = findings::findings(inputs)
        .iter()
        .map(|f| (f.gate.clone(), f.mode, f.subject.clone(), f.check.clone()))
        .collect::<BTreeSet<_>>()
        .len();
    RepairList {
        version: LIST_VERSION,
        app: inputs.package.clone(),
        source: inputs.source,
        counts,
        items,
    }
}

/// The items of `inputs`, those with the most checks first, then by key.
#[must_use]
pub fn items(inputs: &Inputs) -> Vec<Item> {
    let mut groups: BTreeMap<String, Vec<Finding>> = BTreeMap::new();
    for f in findings::findings(inputs) {
        groups.entry(f.key.clone()).or_default().push(f);
    }
    let mut items: Vec<Item> = groups
        .into_iter()
        .filter_map(|(key, lines)| item(inputs, key, lines))
        .collect();
    items.sort_by(|a, b| b.checks.cmp(&a.checks).then_with(|| a.key.cmp(&b.key)));
    follow_queries(&mut items);
    items
}

/// A G4b `queryFailed` item whose every zone draws a worksheet that has no query yet follows
/// from those worksheets' items: their query is what fails, and writing it closes both.
fn follow_queries(items: &mut [Item]) {
    let unplanned: BTreeMap<&str, &str> = items
        .iter()
        .filter(|i| i.class == ItemClass::Query)
        .flat_map(|i| {
            i.subjects
                .iter()
                .filter_map(|s| Some((s.worksheet.as_deref()?, i.id.as_str())))
        })
        .collect();
    let follows: Vec<Option<Vec<String>>> = items
        .iter()
        .map(|i| {
            if i.gate != "g4b" || i.check != "queryFailed" {
                return None;
            }
            let ids: Option<BTreeSet<&str>> = i
                .subjects
                .iter()
                .map(|s| unplanned.get(s.worksheet.as_deref()?).copied())
                .collect();
            ids.filter(|ids| !ids.is_empty())
                .map(|ids| ids.into_iter().map(str::to_owned).collect())
        })
        .collect();
    for (item, follows) in items.iter_mut().zip(follows) {
        let Some(follows) = follows else { continue };
        item.reason = Some(format!(
            "follows from {}: the zone's worksheet has no query yet, so the query the app sends \
             fails; closed when that item is",
            follows.join(", ")
        ));
        item.brief = false;
        item.follows = follows;
    }
}

fn item(inputs: &Inputs, key: String, lines: Vec<Finding>) -> Option<Item> {
    let head = lines.first()?.clone();
    let checks: BTreeSet<(&str, Option<DataMode>, &str, &str)> = lines
        .iter()
        .map(|f| {
            (
                f.gate.as_str(),
                f.mode,
                f.subject.as_str(),
                f.check.as_str(),
            )
        })
        .collect();
    let modes: Vec<DataMode> = lines
        .iter()
        .filter_map(|f| f.mode)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let nodes: BTreeSet<&str> = lines
        .iter()
        .flat_map(|f| f.nodes.iter().map(String::as_str))
        .collect();
    let pinned: BTreeSet<&str> = lines
        .iter()
        .flat_map(|f| f.pinned.iter().map(String::as_str))
        .collect();
    let (files, tests) = files_of(&inputs.map, &nodes, &pinned);
    let mut causes: Vec<Cause> = Vec::new();
    for c in lines.iter().flat_map(|f| f.causes.iter().copied()) {
        if !causes.contains(&c) {
            causes.push(c);
        }
    }
    causes.sort_by_key(cause_name);
    let blockers: Vec<BlockerRef> = causes.iter().map(blocker_ref).collect();
    let remedies: Vec<Remedy> = blockers
        .iter()
        .flat_map(|b| b.remedies.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let by_hand = |b: &BlockerRef| b.remedies.contains(&Remedy::ByHand);
    let fixable = match head.class {
        // A filter control's values that differ from Tableau's are its domain query's: fixable
        // as far as the blocker page gives an edit by hand for the control's query.
        ItemClass::Difference if head.gate == "domains" => {
            !blockers.is_empty() && blockers.iter().all(by_hand)
        }
        ItemClass::Difference | ItemClass::Data | ItemClass::Console => true,
        ItemClass::Placeholder | ItemClass::Unserved => blockers.iter().all(by_hand),
        ItemClass::Query => !blockers.is_empty() && blockers.iter().all(by_hand),
        ItemClass::NotEvaluated | ItemClass::Recapture => false,
    };
    let briefed = matches!(
        head.class,
        ItemClass::Difference | ItemClass::Data | ItemClass::Placeholder | ItemClass::Query
    );
    let pointless = briefed && fixable && files.is_empty() && tests.is_empty();
    let reason = head.reason.clone().or_else(|| {
        if pointless {
            return Some(format!(
                "the app's source map names no file for its subjects: read the scorecard's \
                 message ({})",
                normalise::first(head.message.as_deref().unwrap_or("none"), 200)
            ));
        }
        (briefed && !fixable).then(|| {
            let names: Vec<&str> = blockers.iter().map(|b| b.name.as_str()).collect();
            if names.is_empty() {
                "no construct is named for it; nothing in the app can be edited to close it".into()
            } else {
                format!(
                    "not fixable in the app: the blocker page gives no edit by hand for {}",
                    names.join(", ")
                )
            }
        })
    });
    let shape = |w: &Option<String>| {
        w.as_deref()
            .and_then(|w| findings::shape(inputs.input.as_ref(), w))
    };
    let mut subjects: BTreeMap<&str, Subject> = BTreeMap::new();
    for f in &lines {
        let s = subjects
            .entry(f.subject.as_str())
            .or_insert_with(|| Subject {
                subject: f.subject.clone(),
                dashboard: f.dashboard.clone(),
                zone: f.zone.clone(),
                worksheet: f.worksheet.clone(),
                shape: shape(&f.worksheet),
                modes: Vec::new(),
                findings: 0,
            });
        s.findings += 1;
        if let Some(m) = f.mode
            && !s.modes.contains(&m)
        {
            s.modes.push(m);
            s.modes.sort();
        }
    }
    let mut subjects: Vec<Subject> = subjects.into_values().collect();
    subjects.sort_by(|a, b| {
        (a.shape.is_none(), &a.shape, &a.subject).cmp(&(b.shape.is_none(), &b.shape, &b.subject))
    });
    Some(Item {
        id: id_of(&inputs.package, &key),
        class: head.class,
        gate: head.gate.clone(),
        check: head.check.clone(),
        kind: head.kind.clone(),
        wording: head.wording.clone(),
        modes,
        checks: checks.len(),
        findings: lines.len(),
        subjects,
        files,
        tests,
        recheck: recheck(&head),
        fixable,
        remedies,
        blockers,
        brief: briefed && fixable && !pointless,
        reason,
        key,
        follows: Vec::new(),
        lines,
    })
}

/// An item's id: `r-` and the first twelve hex digits of the SHA-256 of `package`, a line feed
/// and `key`.
#[must_use]
pub fn id_of(package: &str, key: &str) -> String {
    let hash = util::sha256(format!("{package}\n{key}").as_bytes());
    format!("r-{}", &hash[..12])
}

/// The gates that judge a finding again.
fn recheck(f: &Finding) -> Vec<String> {
    let gates: &[&str] = match (f.class, f.gate.as_str()) {
        (ItemClass::Query, _) => &["g1"],
        (ItemClass::Unserved, _) => &["modules"],
        (ItemClass::Placeholder, _) => &["g4a", "g4b", "g4c"],
        (_, gate) => return vec![gate.to_owned()],
    };
    gates.iter().map(|&g| g.to_owned()).collect()
}

fn blocker_ref(cause: &Cause) -> BlockerRef {
    match cause {
        Cause::Planner(entry) => BlockerRef {
            name: entry.name.to_owned(),
            page: format!("{BLOCKERS_PAGE}#{}", entry.name),
            remedies: entry.remedies.to_vec(),
        },
        Cause::Omission(c) => BlockerRef {
            name: c.as_str().to_owned(),
            page: format!("{BLOCKERS_PAGE}#omission-{}", c.as_str()),
            remedies: blockers::omission_remedies(*c).to_vec(),
        },
    }
}

/// The files of the source map that carry `nodes` (the app's own, not its data, its migration
/// records or its tests), and the tests that carry `pinned`.
pub(super) fn files_of(
    map: &SourceMap,
    nodes: &BTreeSet<&str>,
    pinned: &BTreeSet<&str>,
) -> (Vec<String>, Vec<String>) {
    let mut files = BTreeSet::new();
    let mut tests = BTreeSet::new();
    for file in &map.files {
        let carries = |set: &BTreeSet<&str>| file.nodes.iter().any(|n| set.contains(n.as_str()));
        if is_test(&file.path) {
            if carries(pinned) {
                tests.insert(file.path.clone());
            }
        } else if file.kind != "data" && !file.path.starts_with("migration/") && carries(nodes) {
            files.insert(file.path.clone());
        }
    }
    (files.into_iter().collect(), tests.into_iter().collect())
}

fn is_test(path: &str) -> bool {
    path.contains("/__tests__/") || path.starts_with("__tests__/")
}

#[cfg(test)]
mod tests {
    use rfm_ir::app::{AppDomain, AppInput};
    use rfm_ir::gates::{G4bReport, G4cReport};
    use serde_json::{Value, json};

    use super::inputs::ControlRecord;
    use super::*;

    const PACKAGE: &str = "golden-orders";

    pub(super) fn inputs() -> Inputs {
        let input: AppInput = serde_json::from_str(include_str!(
            "../../../assemble/tests/golden/app-input.json"
        ))
        .expect("golden assembly input");
        let map: SourceMap = serde_json::from_str(include_str!(
            "../../../../examples/generated-app/migration/source-map.json"
        ))
        .expect("golden source map");
        Inputs {
            source: Source::App,
            package: PACKAGE.into(),
            dir: "out".into(),
            app_dir: None,
            tool: None,
            workbook_sha256: None,
            capture_sha256: None,
            evidence_sha256: None,
            model: None,
            plan: None,
            design: Vec::new(),
            input: Some(input),
            map,
            g4b: Vec::new(),
            g4c: Vec::new(),
            failed: Vec::new(),
            unevaluated: Vec::new(),
            worksheets: Vec::new(),
            controls: None,
        }
    }

    #[test]
    fn zone_visibility_groups_dashboard_handoffs_under_one_remedy() {
        let mut i = inputs();
        let mut v = serde_json::to_value(&i.input).unwrap();
        let mut names = BTreeSet::new();
        for dashboard in v["dashboards"].as_array_mut().unwrap() {
            if !dashboard["id"].as_str().unwrap().starts_with("db:") {
                continue;
            }
            names.insert(dashboard["name"].as_str().unwrap().to_owned());
            dashboard["omissions"] = json!([
                {"construct": "zoneVisibility", "detail": "Opening state"},
                {"construct": "zoneVisibility", "detail": "Another condition"}
            ]);
        }
        assert!(
            names.len() > 1,
            "the fixture needs multiple real dashboards"
        );
        i.input = Some(serde_json::from_value(v).unwrap());
        let repair = list_of(&i);
        let omissions: Vec<_> = repair
            .items
            .iter()
            .filter(|item| item.key == "plan|omission|zoneVisibility")
            .collect();
        assert_eq!(omissions.len(), 1);
        let item = omissions[0];
        assert_eq!(item.subjects.len(), names.len());
        assert_eq!(
            item.subjects
                .iter()
                .map(|s| s.dashboard.clone().unwrap())
                .collect::<BTreeSet<_>>(),
            names
        );
        assert!(
            item.blockers
                .iter()
                .any(|b| b.page.ends_with("#omission-zoneVisibility"))
        );
        assert!(!item.remedies.is_empty());
        for line in &item.lines {
            assert_eq!(
                line.message.as_deref(),
                Some("Opening state; Another condition")
            );
        }
    }

    /// A G4c report of guide colour differences on zones of the golden app's first dashboard.
    pub(super) fn g4c(zones: &[(&str, i64, &str)]) -> G4cReport {
        let dashboards: Vec<Value> = zones
            .iter()
            .map(|(zone, id, at)| {
                json!({
                    "dashboard": "Overview", "domId": "overview", "outcome": "fail",
                    "zones": [{
                        "zone": zone, "zoneId": id, "outcome": "fail",
                        "checks": [{
                            "check": "guideColours", "outcome": "fail",
                            "differences": [{
                                "kind": "colour", "at": at,
                                "expected": "#1f77b4", "actual": "#ff7f0e"
                            }]
                        }]
                    }]
                })
            })
            .collect();
        serde_json::from_value(json!({
            "app": PACKAGE, "outcome": "fail", "evidence": {"status": "compared"},
            "dashboards": dashboards
        }))
        .expect("G4c report")
    }

    pub(super) fn g4b(zone: &str, id: i64, kind: &str, message: &str) -> G4bReport {
        serde_json::from_value(json!({
            "app": PACKAGE, "outcome": "fail",
            "dashboards": [{
                "dashboard": "Overview", "outcome": "fail",
                "counts": {"drawn": 7, "compared": 7, "unreported": 0, "undrawnObjects": 0, "passing": 6},
                "zones": [{"zone": zone, "zoneId": id, "kind": "zone", "issues": [{"kind": kind, "message": message}]}]
            }]
        }))
        .expect("G4b report")
    }

    pub(super) fn guide_colours() -> G4cReport {
        g4c(&[
            ("monthly-sales", 10, "legend zone 12: entry 2"),
            ("sales-by-region", 9, "legend zone 12: entry 1"),
        ])
    }

    const REGION: &str = "[federated.golden].[none:Region:nk]";
    const SEGMENT: &str = "[federated.golden].[none:Segment:nk]";

    /// The golden inputs with a filter control over the region on one worksheet, its domain
    /// query and the query's file in the source map.
    fn with_region_control() -> Inputs {
        let mut inputs = inputs();
        let input = inputs.input.as_mut().expect("the golden input");
        let mut query = input
            .queries
            .iter()
            .find(|q| q.name == "sales-by-region")
            .expect("the region query")
            .clone();
        query.name = "domain-sales-by-region-region".into();
        query.fields.truncate(1);
        input.inputs.push(
            serde_json::from_value(json!({
                "key": "regionFilter",
                "input": {
                    "kind": "filter", "id": "control:7", "caption": "Region",
                    "shape": "members", "valueTypes": ["string"],
                    "source": {"kind": "control", "filters": [], "worksheets": ["ws:Sales by Region"]},
                    "default": {"kind": "all"}
                }
            }))
            .expect("a filter input"),
        );
        input.domains.push(AppDomain {
            input: "regionFilter".into(),
            domain: None,
            form: rfm_ir::plan::DomainForm::Rows,
            query,
        });
        inputs.map.files.push(inputs::SourceFile {
            path: "packages/frontend/src/queries/domain-sales-by-region-region.dax".into(),
            kind: "emitted".into(),
            nodes: vec!["ws:Sales by Region".into(), "control:7".into()],
        });
        inputs
    }

    fn control(worksheet: &str, field: &str, cause: &str) -> ControlRecord {
        ControlRecord {
            worksheet: worksheet.into(),
            field: field.into(),
            cause: cause.into(),
            error: None,
        }
    }

    #[test]
    fn a_failing_filter_control_is_one_item_naming_its_query_and_the_blocker_pages_edit() {
        let mut inputs = with_region_control();
        inputs.failed = serde_json::from_value(json!([
            {"gate": "domains", "subject": "Sales by Region", "check": format!("domain:{REGION}"),
             "message": "the control lists 4 value(s) where its worksheet's page shows 5"},
            {"gate": "domains", "subject": "Monthly Sales", "check": format!("domain:{REGION}"),
             "message": "the control lists 4 value(s) where its worksheet's page shows 5"},
            {"gate": "domains", "subject": "Totals", "check": format!("domain:{SEGMENT}"),
             "message": "the control lists 2 value(s) where its worksheet's page shows 3"}
        ]))
        .expect("failed checks");
        let items = items(&inputs);
        assert_eq!(items.len(), 2, "one item per control: {items:#?}");
        let region = items
            .iter()
            .find(|i| i.key == format!("domains|domain:{REGION}"))
            .expect("the region control's item");
        assert_eq!(region.class, ItemClass::Difference);
        assert_eq!(region.checks, 2);
        assert!(region.fixable && region.brief, "{region:#?}");
        assert_eq!(
            region.blockers[0].page,
            "docs/user/blockers.md#filterControl"
        );
        assert!(region.remedies.contains(&Remedy::ByHand));
        assert_eq!(region.recheck, ["domains"]);
        assert!(
            region
                .files
                .iter()
                .any(|f| f == "packages/frontend/src/queries/domain-sales-by-region-region.dax"),
            "the control's query, found from either worksheet: {:?}",
            region.files
        );
        let lines = &region.lines;
        assert!(
            lines.iter().all(|f| f.nodes.contains("control:7")),
            "{lines:#?}"
        );
    }

    #[test]
    fn a_control_the_capture_cannot_judge_is_to_be_captured_again_one_item_per_control() {
        let mut inputs = with_region_control();
        inputs.unevaluated = serde_json::from_value(json!([
            {"gate": "domains", "cause": "filtersNotCaptured", "supply": "take it again"},
            {"gate": "domains", "cause": "domainsNotCaptured", "supply": "take it again"}
        ]))
        .expect("unevaluated");
        inputs.controls = Some(vec![
            control("Sales by Region", REGION, "filtersNotCaptured"),
            control("Totals", SEGMENT, "filtersNotCaptured"),
            control("Monthly Sales", SEGMENT, "domainsNotCaptured"),
            control("Profit Grid", SEGMENT, "blocked"),
            control("Sales Mix", REGION, "controlPairingAmbiguous"),
        ]);
        let items = items(&inputs);
        let keys: Vec<(&str, ItemClass)> =
            items.iter().map(|i| (i.key.as_str(), i.class)).collect();
        let region = format!("recapture|domains|filtersNotCaptured|domain:{REGION}");
        let segment = format!("recapture|domains|filtersNotCaptured|domain:{SEGMENT}");
        let domains = format!("recapture|domains|domainsNotCaptured|domain:{SEGMENT}");
        let ambiguous = format!("unevaluated|domains|controlPairingAmbiguous|domain:{REGION}");
        let mut expected = vec![
            (region.as_str(), ItemClass::Recapture),
            (segment.as_str(), ItemClass::Recapture),
            (domains.as_str(), ItemClass::Recapture),
            (ambiguous.as_str(), ItemClass::NotEvaluated),
        ];
        expected.sort();
        let mut found = keys.clone();
        found.sort();
        assert_eq!(
            found, expected,
            "no aggregate, nothing for the blocked control"
        );
        for item in &items {
            assert!(!item.fixable && !item.brief, "{item:#?}");
        }
        let by_key = |key: &str| items.iter().find(|i| i.key == key).expect("an item");
        let filters = by_key(&region).reason.clone().unwrap_or_default();
        assert!(
            filters.contains("`Sales by Region`") && filters.contains("activateSheet"),
            "{filters}"
        );
        assert!(by_key(&region).lines[0].nodes.contains("control:7"));
        let domains = by_key(&domains).reason.clone().unwrap_or_default();
        assert!(domains.contains("--no-domains"), "{domains}");

        // Without the data path's scorecard the scorecard's counts by cause are all there is.
        inputs.controls = None;
        let keys: Vec<String> = items_keys(&inputs);
        assert_eq!(
            keys,
            [
                "unevaluated|domains|domainsNotCaptured",
                "unevaluated|domains|filtersNotCaptured"
            ]
        );
    }

    fn items_keys(inputs: &Inputs) -> Vec<String> {
        let mut keys: Vec<String> = items(inputs).into_iter().map(|i| i.key).collect();
        keys.sort();
        keys
    }

    #[test]
    fn a_calibrating_map_check_is_listed_as_unevaluated_never_as_a_repair() {
        let mut inputs = inputs();
        let report: G4cReport = serde_json::from_value(json!({
            "app": PACKAGE, "outcome": "notEvaluable", "evidence": {"status": "compared"},
            "dashboards": [{
                "dashboard": "Overview", "domId": "overview", "outcome": "notEvaluable",
                "zones": [{
                    "zone": "sales-by-region", "zoneId": 9, "outcome": "notEvaluable",
                    "checks": [{
                        "check": "mapExtent", "outcome": "notEvaluable",
                        "notEvaluable": {"reason": "calibrating", "message": "measured 1.4, tolerance not approved"}
                    }]
                }]
            }]
        }))
        .expect("G4c report");
        inputs.g4c = vec![(DataMode::Fixture, report)];
        let items = items(&inputs);
        assert_eq!(items.len(), 1, "{items:#?}");
        let item = &items[0];
        assert_eq!(item.key, "unevaluated|g4c|calibrating|mapExtent");
        assert_eq!(item.class, ItemClass::NotEvaluated);
        assert!(!item.fixable && !item.brief);
    }

    #[test]
    fn one_cause_in_both_modes_on_two_zones_is_one_item_naming_their_files_and_tests() {
        let mut inputs = inputs();
        inputs.g4c = vec![
            (DataMode::Fixture, guide_colours()),
            (DataMode::Live, guide_colours()),
        ];
        let items = items(&inputs);
        assert_eq!(items.len(), 1, "{items:#?}");
        let item = &items[0];
        assert_eq!(item.key, "g4c|guideColours|colour|entry #");
        assert_eq!(item.class, ItemClass::Difference);
        assert_eq!(item.modes, [DataMode::Fixture, DataMode::Live]);
        assert_eq!((item.checks, item.findings), (4, 4));
        let subjects: Vec<(&str, Option<&str>)> = item
            .subjects
            .iter()
            .map(|s| (s.subject.as_str(), s.shape.as_deref()))
            .collect();
        assert_eq!(
            subjects,
            [
                ("Overview/sales-by-region", Some("bar")),
                ("Overview/monthly-sales", Some("line"))
            ],
            "by chart shape first"
        );
        for file in [
            "packages/frontend/src/dashboards/Overview.tsx",
            "packages/frontend/src/sheets/MonthlySales.tsx",
            "packages/frontend/src/sheets/SalesByRegion.tsx",
        ] {
            assert!(
                item.files.iter().any(|f| f == file),
                "{file}: {:?}",
                item.files
            );
        }
        assert!(
            item.files
                .iter()
                .all(|f| !f.contains("/fixtures/") && !f.contains("/__tests__/")),
            "{:?}",
            item.files
        );
        for test in [
            "packages/frontend/src/__tests__/MonthlySalesTab.test.tsx",
            "packages/frontend/src/__tests__/Overview.test.tsx",
            "packages/frontend/src/__tests__/drawing.ts",
        ] {
            assert!(
                item.tests.iter().any(|t| t == test),
                "{test}: {:?}",
                item.tests
            );
        }
        assert_eq!(item.recheck, ["g4c"]);
        assert!(item.fixable && item.brief);
    }

    #[test]
    fn an_items_id_comes_from_its_key_and_app_not_its_position() {
        let mut inputs = inputs();
        inputs.g4c = vec![(DataMode::Fixture, guide_colours())];
        let first = items(&inputs);
        let mut reversed = guide_colours();
        reversed.dashboards.reverse();
        inputs.g4c = vec![(DataMode::Live, reversed)];
        let second = items(&inputs);
        assert_eq!(first[0].id, second[0].id);
        assert_eq!(first[0].id, id_of(PACKAGE, &first[0].key));
        assert_ne!(first[0].id, id_of("another-app", &first[0].key));
        assert_eq!(first[0].id.len(), 14);
    }

    #[test]
    fn a_check_accepted_as_a_deviation_is_left_out() {
        let mut inputs = inputs();
        inputs.g4c = vec![
            (DataMode::Fixture, guide_colours()),
            (DataMode::Live, guide_colours()),
        ];
        inputs.failed = serde_json::from_value(json!([{
            "gate": "g4c", "mode": "fixture", "subject": "Overview/sales-by-region",
            "check": "guideColours", "message": "",
            "accepted": {"reason": "the palette is the organisation's", "acceptedBy": "a reviewer"}
        }]))
        .expect("failed checks");
        let items = items(&inputs);
        assert_eq!(items[0].checks, 3);
        let region = items[0]
            .subjects
            .iter()
            .find(|s| s.subject == "Overview/sales-by-region")
            .expect("the live finding stays");
        assert_eq!(region.modes, [DataMode::Live]);
    }

    #[test]
    fn whether_an_item_can_be_fixed_follows_the_blocker_page() {
        let mut inputs = inputs();
        inputs.g4b = vec![(
            DataMode::Fixture,
            g4b(
                "object-13",
                13,
                "placeholder",
                "placeholder for Web page (blocked by DashboardObject)",
            ),
        )];
        inputs.worksheets = serde_json::from_value(json!([
            {"worksheet": "Profit Grid", "planned": false, "dax": false,
             "blockers": ["RFM0001 actionFilter: a filter set by an action"]},
            {"worksheet": "Sales Mix", "planned": false, "dax": false,
             "blockers": ["RFM0002 bin: a bin of a text value"]},
            {"worksheet": "Totals", "planned": true, "dax": true,
             "unservedCauses": {"actionFilter": ["region=East", "region=West"]}}
        ]))
        .expect("worksheets");
        inputs.failed = serde_json::from_value(json!([
            {"gate": "modules", "subject": "Totals", "check": "module:region=East", "message": ""}
        ]))
        .expect("failed checks");
        let items = items(&inputs);
        let by_key = |key: &str| {
            items
                .iter()
                .find(|i| i.key == key)
                .unwrap_or_else(|| panic!("{key}: {items:#?}"))
        };
        let refused = by_key("query|actionFilter");
        assert!(!refused.fixable && !refused.brief);
        assert_eq!(
            refused.blockers[0].page,
            "docs/user/blockers.md#actionFilter"
        );
        assert!(
            refused
                .reason
                .as_deref()
                .is_some_and(|r| r.contains("actionFilter"))
        );
        let bin = by_key("query|bin");
        assert!(bin.fixable && bin.brief);
        assert_eq!(bin.remedies, [Remedy::ByHand, Remedy::Wait]);
        assert_eq!(bin.recheck, ["g1"]);
        assert!(
            bin.files
                .iter()
                .any(|f| f == "packages/frontend/src/queries/sales-mix.dax")
        );
        let object = by_key("g4b|placeholder|dashboardObject");
        assert_eq!(object.class, ItemClass::Placeholder);
        assert!(object.fixable);
        assert_eq!(
            object.blockers[0].page,
            "docs/user/blockers.md#omission-dashboardObject"
        );
        let unserved = by_key("modules|unserved|actionFilter");
        assert_eq!((unserved.checks, unserved.brief), (2, false));
        assert!(
            items.iter().all(|i| !i.key.starts_with("modules|module:")),
            "the unserved states stand for the module's failed cases"
        );
    }

    #[test]
    fn a_zone_whose_worksheet_has_no_query_follows_from_that_worksheets_item() {
        let mut inputs = inputs();
        let failed = |dashboard: &str, zone: &str, id: i64| -> G4bReport {
            serde_json::from_value(json!({
                "app": PACKAGE, "outcome": "fail",
                "dashboards": [{
                    "dashboard": dashboard, "outcome": "fail",
                    "counts": {"drawn": 1, "compared": 1, "unreported": 0, "undrawnObjects": 0, "passing": 0},
                    "zones": [{"zone": zone, "zoneId": id, "kind": "zone",
                               "issues": [{"kind": "queryFailed", "message": "the query failed"}]}]
                }]
            }))
            .expect("G4b report")
        };
        inputs.g4b = vec![
            (DataMode::Fixture, failed("Sales Mix", "sales-mix", 2)),
            (DataMode::Live, failed("Monthly Sales", "monthly-sales", 2)),
        ];
        inputs.worksheets = serde_json::from_value(json!([
            {"worksheet": "Sales Mix", "planned": false, "dax": false,
             "blockers": ["RFM0002 bin: a bin of a text value"]}
        ]))
        .expect("worksheets");
        let items = items(&inputs);
        let query = items
            .iter()
            .find(|i| i.key == "query|bin")
            .expect("the worksheet's item");
        let zones: Vec<&Item> = items.iter().filter(|i| i.check == "queryFailed").collect();
        assert_eq!(zones.len(), 1, "one cause, two zones: {items:#?}");
        assert_eq!(
            zones[0].follows,
            Vec::<String>::new(),
            "Monthly Sales has a query of its own, so the item stands alone"
        );
        inputs.g4b.pop();
        let items = super::items(&inputs);
        let zone = items
            .iter()
            .find(|i| i.check == "queryFailed")
            .expect("the zone's item");
        assert_eq!(zone.follows, std::slice::from_ref(&query.id));
        assert!(!zone.brief);
        assert!(
            zone.reason
                .as_deref()
                .is_some_and(|r| r.starts_with(&format!("follows from {}", query.id))),
            "{:?}",
            zone.reason
        );
    }

    #[test]
    fn a_brief_names_what_differs_the_files_the_rule_and_the_check_and_redacts_values() {
        let mut inputs = inputs();
        let mut missing = guide_colours();
        for d in missing
            .dashboards
            .iter_mut()
            .flat_map(|d| &mut d.zones)
            .flat_map(|z| &mut z.checks)
            .flat_map(|c| &mut c.differences)
        {
            d.direction = Some(rfm_ir::gates::DifferenceDirection::MissingFromApp);
        }
        inputs.g4c = vec![
            (DataMode::Fixture, missing.clone()),
            (DataMode::Live, missing),
        ];
        inputs.worksheets = serde_json::from_value(json!([
            {"worksheet": "Sales Mix", "planned": false, "dax": false,
             "blockers": ["RFM0002 bin: a bin of a text value"]}
        ]))
        .expect("worksheets");
        let items = items(&inputs);
        let render = |key: &str, redact: bool| {
            let item = items
                .iter()
                .find(|i| i.key == key)
                .unwrap_or_else(|| panic!("{key}: {items:#?}"));
            brief::render(
                item,
                &inputs,
                None,
                "out",
                (None, None),
                redact,
                &brief::Checker::plain(),
            )
        };
        let colours = render("g4c|guideColours|colour|entry #", false);
        for part in [
            "# Repair brief r-",
            "**The job:** one kind of difference on ",
            "Re-check with `rayfin-migrate repair check out --item r-",
            "## What differs",
            "#1f77b4",
            "| missing from the app |",
            "## Subjects, by chart shape",
            "packages/frontend/src/sheets/MonthlySales.tsx",
            "packages/frontend/src/__tests__/Overview.test.tsx",
            "## Where the component library draws it",
            "## Do not edit",
            "The queries behind them",
        ] {
            assert!(colours.contains(part), "{part}:\n{colours}");
        }
        assert!(
            colours.lines().any(|l| l.starts_with("- `")
                && l.contains("packages/frontend/src/sheets/")
                && l.contains("packages/frontend/src/dashboards/")),
            "each subject names its sheet's and its dashboard's files:\n{colours}"
        );
        assert!(
            !colours.contains("- `packages/frontend/src/queries/"),
            "a difference of look names its queries in one line:\n{colours}"
        );
        assert_eq!(
            colours,
            render("g4c|guideColours|colour|entry #", false),
            "the same run gives the same brief"
        );
        let item = items
            .iter()
            .find(|i| i.key == "g4c|guideColours|colour|entry #")
            .expect("item");
        let elsewhere = brief::Checker {
            program: r"C:\tools\rayfin-migrate.exe".into(),
            refused: Some("this program is not the one that made the run".into()),
        };
        let refused = brief::render(item, &inputs, None, "out", (None, None), false, &elsewhere);
        for part in [
            r"Run `C:\tools\rayfin-migrate.exe repair check out --item r-",
            "**This item cannot be checked as handed over:** this program is not the one that \
             made the run. Make no edit",
        ] {
            assert!(refused.contains(part), "{part}:\n{refused}");
        }
        let mut captured = inputs.clone();
        captured.capture_sha256 = Some("ab".repeat(32));
        let handed = |capture: Option<&Path>| {
            brief::render(
                item,
                &captured,
                None,
                "out",
                (capture, None),
                false,
                &brief::Checker::plain(),
            )
        };
        assert!(
            handed(None).contains(
                "**This item cannot be checked as handed over:** the brief was written without \
                 the files the run read, so its check command holds a placeholder for \
                 `--capture`: write the brief again with them. Make no edit"
            ),
            "{}",
            handed(None)
        );
        let given = handed(Some(Path::new("capture.json")));
        assert!(
            given.contains("--capture capture.json") && !given.contains("cannot be checked"),
            "{given}"
        );
        let query = render("query|bin", false);
        for part in [
            "**The job:** 1 worksheet's query to write.",
            "What the query `sales-mix` must return",
            "packages/frontend/src/queries/sales-mix.dax",
            "is shown when the brief is written with `--workbook`",
            "The tool's query of the same data source nearest in fields: \
             `packages/frontend/src/queries/",
            "docs/user/blockers.md#bin",
            "needs a model",
        ] {
            assert!(query.contains(part), "{part}:\n{query}");
        }
        let redacted = render("query|bin", true);
        assert!(redacted.contains("‹m1›"), "{redacted}");
        assert!(redacted.contains("Sales Mix"), "the app's names are kept");
        let members: Vec<&str> = inputs
            .input
            .as_ref()
            .and_then(|i| i.fixture("sales-mix"))
            .into_iter()
            .flat_map(|f| f.rows.iter().flatten())
            .filter_map(Value::as_str)
            .filter(|s| !s.starts_with("20") && !s.starts_with('['))
            .collect();
        assert!(!members.is_empty(), "the golden fixture has members");
        assert!(
            redacted.contains("[federated.golden].[sum:Sales:qk]"),
            "a Measure Names member is a field's id, kept"
        );
        for member in members {
            assert!(
                !redacted.contains(&format!("| {member} |")),
                "{member} left in:\n{redacted}"
            );
        }
    }

    #[test]
    fn a_query_brief_with_the_workbook_shows_the_worksheets_definition_redacted() {
        let mut inputs = inputs();
        inputs.worksheets = serde_json::from_value(json!([
            {"worksheet": "Profit Grid", "planned": false, "dax": false,
             "blockers": ["RFM0002 bin: a bin of a text value"]}
        ]))
        .expect("worksheets");
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assemble/tests/golden/golden-orders.twb");
        let raw = rfm_tableau::open(&path).expect("golden workbook");
        let workbook = rfm_tableau::extract_with(&raw, &rfm_tableau::ExtractOptions::default())
            .expect("extracted")
            .workbook;
        let items = items(&inputs);
        let item = items
            .iter()
            .find(|i| i.key == "query|bin")
            .unwrap_or_else(|| panic!("{items:#?}"));
        let plain = brief::render(
            item,
            &inputs,
            Some(&workbook),
            "out",
            (None, None),
            false,
            &brief::Checker::plain(),
        );
        for part in [
            "### What the worksheet `Profit Grid` computes",
            "- Rows: ",
            "- Marks, one card per pane:",
            "The filters, in the workbook's order.",
            "= \"Nowhere\"",
        ] {
            assert!(plain.contains(part), "{part}:\n{plain}");
        }
        let redacted = brief::render(
            item,
            &inputs,
            Some(&workbook),
            "out",
            (None, None),
            true,
            &brief::Checker::plain(),
        );
        assert!(!redacted.contains("Nowhere"), "{redacted}");
        assert!(redacted.contains("= \"‹m"), "{redacted}");
    }

    #[test]
    fn an_assembled_directory_is_read_through_its_one_app() {
        let root = tempfile::tempdir().expect("temporary directory");
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            std::fs::write(path, text).expect("file");
        };
        write(
            "runs/golden-orders/app-input.json",
            include_str!("../../../assemble/tests/golden/app-input.json"),
        );
        write(
            "runs/golden-orders/reports/g4b.json",
            &serde_json::to_string(&g4b(
                "object-13",
                13,
                "placeholder",
                "placeholder for Web page",
            ))
            .expect("json"),
        );
        write(
            "apps/golden-orders/migration/source-map.json",
            include_str!("../../../../examples/generated-app/migration/source-map.json"),
        );
        let list = list(root.path()).expect("one app");
        assert_eq!((list.app.as_str(), list.source), (PACKAGE, Source::App));
        assert_eq!(list.counts.items, 1);
        assert_eq!(list.items[0].key, "g4b|placeholder|dashboardObject");
        assert_eq!(
            list.items[0].files,
            ["packages/frontend/src/dashboards/Overview.tsx"]
        );
        let from_app = super::list(&root.path().join("apps/golden-orders")).expect("the app");
        assert_eq!(from_app, list);
        write("runs/another-app/app-input.json", "{}");
        let error = super::list(root.path()).expect_err("two apps");
        assert!(
            matches!(&error, Error::Usage(m) if m.contains("another-app, golden-orders")),
            "{error}"
        );
    }
}
