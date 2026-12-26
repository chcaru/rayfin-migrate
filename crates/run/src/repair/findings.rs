//! Every residual finding of a run, one per line of its reports: a G4b issue, a G4c difference,
//! another gate's failed check, an unserved state of a query module, a worksheet without a query,
//! a part a sheet leaves out, a gate left unevaluated. Each knows the key it is grouped by and
//! the nodes of the source map it concerns.
//!
//! What a report does not yet carry as a field (a G4b placeholder's construct, a zone's
//! worksheet) is read in one function per report, so that a structured field replaces the
//! reading in one place.

use std::collections::BTreeSet;

use rfm_ir::app::{
    AppDomain, AppInput, Construct as Omission, DashboardModule, SheetModule, ZoneModule,
    ZoneRender,
};
use rfm_ir::gates::{
    AppNotEvaluableReason, DataMode, DifferenceDirection, EvidenceCheck, GateId, GateOutcome,
    MarkColourEvidence,
};
use rfm_ir::oracle::ColourCluster;
use rfm_plan::blockers::{self, Construct};
use rfm_validate::gates::evidence::{Rgb, colour};

use super::inputs::{ControlRecord, Inputs};
use super::normalise::{first, place, wording};
use crate::data::{BLOCKED, DOMAINS_NOT_CAPTURED, FILTERS_NOT_CAPTURED};
use crate::score::{
    DOMAIN_CHECK, PAGE_THREW, SUPPLY_DOMAINS, missing_input, supply_filters, variant,
};

/// What kind of residual an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemClass {
    /// A gate on how the app looks or behaves failed a check (G4a, G4b, G4c, G2, G6, G3, G5, the
    /// live-data check, a module's conformance).
    Difference,
    /// A query's result differs from Tableau's (G1).
    Data,
    /// A zone drawn as a placeholder, or a part of a sheet the app leaves out.
    Placeholder,
    /// A visible worksheet the planner gave no query.
    Query,
    /// A state of an input a query module does not serve. Listed only.
    Unserved,
    /// Errors the page logged that no zone owns. Listed only.
    Console,
    /// A gate left unevaluated for want of an input the user can give, or a G4c check measured
    /// whose tolerance is not approved yet (`calibrating`). Listed only.
    NotEvaluated,
    /// A filter control the domain gate could not judge because the capture lacks what it needs
    /// (the control's domains, or its worksheet's filters): the capture is to be taken again,
    /// never the app edited. Listed only.
    Recapture,
}

/// A construct of the blocker registry behind a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    /// A construct the planner does not support.
    Planner(&'static Construct),
    /// A construct the app cannot draw yet, or leaves out.
    Omission(Omission),
}

/// One line of a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    pub class: ItemClass,
    /// The gate as the scorecard serialises it (`g4c`, `liveData`), or `plan`.
    pub gate: String,
    pub check: String,
    pub kind: Option<String>,
    /// What varies between findings of one item replaced ([`wording`]).
    pub wording: Option<String>,
    /// The grouping key, without the app.
    pub key: String,
    pub mode: Option<DataMode>,
    /// The subject as the gate names it: `dashboard/zone`, a worksheet, a query, a dashboard.
    pub subject: String,
    pub dashboard: Option<String>,
    pub zone: Option<String>,
    pub worksheet: Option<String>,
    pub at: Option<String>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    /// Which side has what differs, when the report records it.
    pub direction: Option<DifferenceDirection>,
    pub message: Option<String>,
    /// Nodes whose files an edit for the finding would touch (zone, worksheet, control).
    pub nodes: BTreeSet<String>,
    /// Nodes whose emitted tests pin the finding's subject (dashboard, worksheet).
    pub pinned: BTreeSet<String>,
    pub causes: Vec<Cause>,
    /// Why a listed-only finding has no brief, or what to supply.
    pub reason: Option<String>,
}

impl Finding {
    fn new(class: ItemClass, gate: &str, check: &str, key: String, subject: &str) -> Self {
        Self {
            class,
            gate: gate.to_owned(),
            check: check.to_owned(),
            kind: None,
            wording: None,
            key,
            mode: None,
            subject: subject.to_owned(),
            dashboard: None,
            zone: None,
            worksheet: None,
            at: None,
            expected: None,
            actual: None,
            direction: None,
            message: None,
            nodes: BTreeSet::new(),
            pinned: BTreeSet::new(),
            causes: Vec::new(),
            reason: None,
        }
    }
}

/// Every finding of `inputs`, in report order; checks accepted as deviations are left out.
pub(crate) fn findings(inputs: &Inputs) -> Vec<Finding> {
    let app = App(inputs.input.as_ref());
    let accepted: BTreeSet<(GateId, Option<DataMode>, &str, &str)> = inputs
        .failed
        .iter()
        .filter(|c| c.accepted.is_some())
        .map(|c| (c.gate, c.mode, c.subject.as_str(), c.check.as_str()))
        .collect();
    let is_accepted = |gate, mode, subject: &str, check: &str| {
        accepted.contains(&(gate, Some(mode), subject, check))
    };
    let mut out = Vec::new();
    for (mode, report) in &inputs.g4c {
        for dashboard in &report.dashboards {
            for zone in &dashboard.zones {
                let subject = format!("{}/{}", dashboard.dashboard, zone.zone);
                for check in zone.checks.iter().filter(|c| calibrating(c)) {
                    let name = variant(&check.check);
                    let mut f = Finding::new(
                        ItemClass::NotEvaluated,
                        "g4c",
                        &name,
                        format!("unevaluated|g4c|{CALIBRATING}|{name}"),
                        &subject,
                    );
                    f.mode = Some(*mode);
                    app.zone(&mut f, &dashboard.dashboard, &zone.zone, zone.zone_id);
                    if zone.worksheet.is_some() {
                        f.worksheet.clone_from(&zone.worksheet);
                    }
                    f.message = check.not_evaluable.as_ref().map(|n| n.message.clone());
                    f.reason = Some(
                        "measured, but the check's tolerance is not approved yet (calibrating): \
                         it neither passes nor fails, and no edit of the app settles it"
                            .into(),
                    );
                    out.push(f);
                }
                for check in zone
                    .checks
                    .iter()
                    .filter(|c| c.outcome == GateOutcome::Fail)
                {
                    let name = variant(&check.check);
                    if is_accepted(GateId::G4c, *mode, &subject, &name) {
                        continue;
                    }
                    let mut base = Finding::new(
                        ItemClass::Difference,
                        "g4c",
                        &name,
                        format!("g4c|{name}|-|-"),
                        &subject,
                    );
                    base.mode = Some(*mode);
                    app.zone(&mut base, &dashboard.dashboard, &zone.zone, zone.zone_id);
                    if zone.worksheet.is_some() {
                        base.worksheet.clone_from(&zone.worksheet);
                    }
                    if check.differences.is_empty() {
                        out.push(base);
                        continue;
                    }
                    for d in &check.differences {
                        let at = place(&d.at);
                        let (expected, actual) = nearest_named(
                            &d.at,
                            &d.expected,
                            &d.actual,
                            zone.mark_colours.as_ref(),
                        );
                        out.push(Finding {
                            key: format!("g4c|{name}|{}|{at}", d.kind),
                            kind: Some(d.kind.clone()),
                            wording: Some(at),
                            at: Some(d.at.clone()),
                            expected: Some(expected),
                            actual: Some(actual),
                            direction: d.direction,
                            ..base.clone()
                        });
                    }
                }
            }
        }
    }
    for (mode, report) in &inputs.g4b {
        for dashboard in &report.dashboards {
            for zone in &dashboard.zones {
                let name = if zone.zone.is_empty() {
                    zone.zone_id.map(|id| format!("#{id}")).unwrap_or_default()
                } else {
                    zone.zone.clone()
                };
                let subject = format!("{}/{name}", dashboard.dashboard);
                for issue in &zone.issues {
                    let check = variant(&issue.kind);
                    if is_accepted(GateId::G4b, *mode, &subject, &check) {
                        continue;
                    }
                    let mut f = Finding::new(
                        ItemClass::Difference,
                        "g4b",
                        &check,
                        String::new(),
                        &subject,
                    );
                    f.mode = Some(*mode);
                    f.message = Some(issue.message.clone());
                    let resolved = app.zone(&mut f, &dashboard.dashboard, &zone.zone, zone.zone_id);
                    if check == "placeholder" {
                        f.class = ItemClass::Placeholder;
                        let construct = placeholder_construct(&issue.message, resolved);
                        if let Some(c) = construct {
                            f.causes.push(Cause::Omission(c));
                        }
                        let name = match (construct, blocked_by(&issue.message)) {
                            (Some(c), _) => c.as_str().to_owned(),
                            (None, Some(blocked)) => blocked.to_owned(),
                            (None, None) => wording(&issue.message),
                        };
                        f.key = format!("g4b|placeholder|{name}");
                    } else {
                        let w = wording(&issue.message);
                        f.key = format!("g4b|{check}|{w}");
                        f.wording = Some(w);
                    }
                    out.push(f);
                }
            }
            let db = app.dashboard(&dashboard.dashboard);
            if let Some(line) = dashboard.console.first()
                && !is_accepted(GateId::G4b, *mode, &dashboard.dashboard, "console")
            {
                let w = first(&wording(line), 60);
                let mut f = Finding::new(
                    ItemClass::Console,
                    "g4b",
                    "console",
                    format!("g4b|console|{w}"),
                    &dashboard.dashboard,
                );
                f.mode = Some(*mode);
                f.wording = Some(w);
                f.message = Some(dashboard.console.join("\n"));
                f.dashboard = Some(dashboard.dashboard.clone());
                f.reason = Some(
                    "errors the page logged that no zone owns: listed, not briefed; read them in \
                     the G4b report"
                        .into(),
                );
                if let Some(db) = db {
                    f.nodes.insert(db.id.to_string());
                    f.pinned.insert(db.id.to_string());
                }
                out.push(f);
            }
            if let Some(threw) = &dashboard.threw
                && !is_accepted(GateId::G4b, *mode, &dashboard.dashboard, PAGE_THREW)
            {
                let mut f = Finding::new(
                    ItemClass::Difference,
                    "g4b",
                    PAGE_THREW,
                    "g4b|threw".into(),
                    &dashboard.dashboard,
                );
                f.mode = Some(*mode);
                f.message = Some(threw.clone());
                f.dashboard = Some(dashboard.dashboard.clone());
                if let Some(db) = db {
                    f.nodes.insert(db.id.to_string());
                    f.pinned.insert(db.id.to_string());
                }
                out.push(f);
            }
        }
    }
    let unserved_read = inputs
        .worksheets
        .iter()
        .any(|w| !w.unserved_causes.is_empty());
    for check in &inputs.failed {
        if check.accepted.is_some() || matches!(check.gate, GateId::G4b | GateId::G4c) {
            continue;
        }
        if check.gate == GateId::Modules && check.check.starts_with("module:") && unserved_read {
            continue;
        }
        let gate = variant(&check.gate);
        let class = if check.gate == GateId::G1 {
            ItemClass::Data
        } else {
            ItemClass::Difference
        };
        let mut f = Finding::new(
            class,
            &gate,
            &check.check,
            format!("{gate}|{}", check.check),
            &check.subject,
        );
        f.mode = check.mode;
        f.message = Some(check.message.clone());
        match check
            .check
            .strip_prefix(DOMAIN_CHECK)
            .filter(|_| check.gate == GateId::Domains)
        {
            Some(field) => {
                app.control(&mut f, &check.subject, field);
                f.causes.push(Cause::Planner(&blockers::FILTER_CONTROL));
            }
            None => app.subject(&mut f, &check.subject),
        }
        out.push(f);
    }
    for w in &inputs.worksheets {
        for (cause, states) in &w.unserved_causes {
            for state in states {
                let mut f = Finding::new(
                    ItemClass::Unserved,
                    "modules",
                    state,
                    format!("modules|unserved|{cause}"),
                    &w.worksheet,
                );
                f.wording = Some(cause.clone());
                f.causes.extend(blockers::lookup(cause).map(Cause::Planner));
                f.reason = Some(format!(
                    "a state the query module does not serve: serving it needs `{cause}`, which \
                     the planner does not support yet; listed, not briefed"
                ));
                app.worksheet(&mut f, &w.worksheet);
                out.push(f);
            }
        }
        if !w.planned {
            out.push(unplanned(&app, &w.worksheet, &w.blockers));
        }
    }
    if let Some(input) = inputs.input.as_ref() {
        if inputs.worksheets.is_empty() {
            for query in input.queries.iter().filter(|q| q.dax.is_none()) {
                if let Some(sheet) = input.sheet(&query.sheet) {
                    out.push(unplanned(&app, &sheet.name, &[]));
                }
            }
        }
        let sheets = input.sheets.iter().map(|s| (&s.name, &s.omissions));
        let dashboards = input.dashboards.iter().map(|d| (&d.name, &d.omissions));
        for (name, omissions) in sheets.chain(dashboards) {
            let mut left_out: Vec<Omission> = omissions.iter().map(|o| o.construct).collect();
            left_out.sort();
            left_out.dedup();
            for construct in left_out {
                let mut f = Finding::new(
                    ItemClass::Placeholder,
                    "plan",
                    "omission",
                    format!("plan|omission|{}", construct.as_str()),
                    name,
                );
                f.causes.push(Cause::Omission(construct));
                f.message = Some(
                    omissions
                        .iter()
                        .filter(|o| o.construct == construct)
                        .map(|o| o.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; "),
                );
                app.subject(&mut f, name);
                out.push(f);
            }
        }
    }
    for u in &inputs.unevaluated {
        if u.gate == GateId::Domains && inputs.controls.is_some() {
            continue;
        }
        let gate = variant(&u.gate);
        let mut f = Finding::new(
            ItemClass::NotEvaluated,
            &gate,
            &u.cause,
            format!("unevaluated|{gate}|{}", u.cause),
            &gate,
        );
        f.mode = u.mode;
        f.reason = Some(if missing_input(&u.cause) {
            format!(
                "not evaluated for want of an input from Tableau, which a person supplies and an \
                 agent cannot: {}; then rerun `rayfin-migrate run`",
                u.supply
            )
        } else {
            u.supply.clone()
        });
        out.push(f);
    }
    for control in inputs.controls.iter().flatten() {
        if let Some(f) = unjudged(&app, control) {
            out.push(f);
        }
    }
    out
}

/// A filter control the domain gate did not judge, one item per control: to be captured again
/// when the capture lacks its domains or its worksheet's filters, else listed as left
/// unevaluated. A control its query does not reach (`blocked`) is left to the placeholder that
/// stands in for it.
fn unjudged(app: &App<'_>, control: &ControlRecord) -> Option<Finding> {
    let cause = control.cause.as_str();
    if cause == BLOCKED {
        return None;
    }
    let check = format!("{DOMAIN_CHECK}{}", control.field);
    let recapture = [DOMAINS_NOT_CAPTURED, FILTERS_NOT_CAPTURED].contains(&cause);
    let (class, key) = if recapture {
        (
            ItemClass::Recapture,
            format!("recapture|domains|{cause}|{check}"),
        )
    } else {
        (
            ItemClass::NotEvaluated,
            format!("unevaluated|domains|{cause}|{check}"),
        )
    };
    let mut f = Finding::new(class, "domains", &check, key, &control.worksheet);
    app.control(&mut f, &control.worksheet, &control.field);
    f.wording = Some(cause.to_owned());
    f.message.clone_from(&control.error);
    f.reason = Some(if cause == DOMAINS_NOT_CAPTURED {
        format!(
            "the filter control's values were not compared with Tableau's: {SUPPLY_DOMAINS}; \
             then rerun `rayfin-migrate run`. A person takes the capture; no edit of the app \
             settles it"
        )
    } else if cause == FILTERS_NOT_CAPTURED {
        format!(
            "the filter control's values were not compared with Tableau's: {}; then rerun \
             `rayfin-migrate run`. A person takes the capture; no edit of the app settles it",
            supply_filters(&[control.worksheet.as_str()])
        )
    } else {
        format!(
            "the domain gate could not judge this filter control ({cause}): it neither passes \
             nor fails, and no edit of the app settles it"
        )
    });
    Some(f)
}

/// The cause of a G4c check that was measured but whose tolerance is not approved yet: never a
/// pass or a failure, listed as left unevaluated.
const CALIBRATING: &str = "calibrating";

fn calibrating(check: &EvidenceCheck) -> bool {
    check.outcome == GateOutcome::NotEvaluable
        && check
            .not_evaluable
            .as_ref()
            .is_some_and(|n| n.reason == AppNotEvaluableReason::Calibrating)
}

/// A colour difference's reading of the other side, `(absent; nearest ΔE 25.6)`, with the
/// nearest colour named: `(absent; nearest #333333 at ΔE 25.6)`. The colour is found as the gate
/// found it, among the other side's clusters on the page ([`colour::PRESENT`] of their pixels,
/// the page's white left out); a reading the zone's counts do not give back is left as it is.
fn nearest_named(
    at: &str,
    expected: &str,
    actual: &str,
    colours: Option<&MarkColourEvidence>,
) -> (String, String) {
    let unchanged = (expected.to_owned(), actual.to_owned());
    let Some(colours) = colours else {
        return unchanged;
    };
    let (shown, reading, side, app_side) = if at.ends_with("missing from the app") {
        (expected, actual, colours.app.as_ref(), true)
    } else if at.ends_with("not in Tableau") {
        (actual, expected, colours.tableau.as_ref(), false)
    } else {
        return unchanged;
    };
    let Some(delta) = reading
        .strip_prefix("(absent; nearest ΔE ")
        .and_then(|r| r.strip_suffix(')'))
    else {
        return unchanged;
    };
    let (Some(side), Some(colour)) = (side, shown.split_whitespace().next().and_then(Rgb::parse))
    else {
        return unchanged;
    };
    let nearest = on_page(&side.marks)
        .into_iter()
        .chain(on_page(&side.guides))
        .filter(|(_, share)| *share >= colour::PRESENT)
        .filter_map(|(c, _)| Some((Rgb::parse(&c)?.delta_e(colour), c)))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let Some((found, name)) = nearest.filter(|(d, _)| format!("{d:.1}") == delta) else {
        return unchanged;
    };
    let named = format!("(absent; nearest {name} at ΔE {found:.1})");
    if app_side {
        (expected.to_owned(), named)
    } else {
        (named, actual.to_owned())
    }
}

/// A side's clusters without the page's white, with their shares over what remains, as the
/// colour checks read them.
fn on_page(clusters: &[ColourCluster]) -> Vec<(String, f64)> {
    let white = Rgb(255, 255, 255);
    let visible: Vec<&ColourCluster> = clusters
        .iter()
        .filter(|c| {
            Rgb::parse(&c.color).is_none_or(|rgb| rgb.delta_e(white) > colour::PAGE_DELTA_E)
        })
        .collect();
    let total: f64 = visible.iter().map(|c| c.share).sum();
    visible
        .into_iter()
        .map(|c| {
            let share = if total > 0.0 { c.share / total } else { 0.0 };
            (c.color.clone(), share)
        })
        .collect()
}

fn unplanned(app: &App<'_>, worksheet: &str, lines: &[String]) -> Finding {
    let mut causes = Vec::new();
    let mut names = BTreeSet::new();
    for line in lines {
        if let Some(construct) = line.strip_prefix("drawing: ") {
            if let Some(c) = omission(construct.trim()) {
                names.insert(format!("drawing:{}", c.as_str()));
                causes.push(Cause::Omission(c));
            }
        } else if let Some(entry) = planner_construct(line).and_then(blockers::lookup) {
            names.insert(entry.name.to_owned());
            causes.push(Cause::Planner(entry));
        }
    }
    causes.sort_by_key(cause_name);
    causes.dedup();
    let key = if names.is_empty() {
        "query|noQuery".to_owned()
    } else {
        format!("query|{}", names.into_iter().collect::<Vec<_>>().join("+"))
    };
    let mut f = Finding::new(ItemClass::Query, "plan", "query", key, worksheet);
    f.message = Some(lines.join("\n"));
    f.causes = causes;
    if lines.is_empty() {
        f.reason = Some(
            "the data path gave this worksheet no query; `rayfin-migrate run` names its blockers"
                .into(),
        );
    }
    app.worksheet(&mut f, worksheet);
    f
}

/// The construct a scorecard's blocker line names, a family's member with its detail:
/// `PLN0107 generated:GeneratedLatitude: …` names `generated:GeneratedLatitude`.
fn planner_construct(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once(' ')?;
    let (construct, _) = rest.split_once(": ")?;
    let construct = construct.trim();
    (!construct.is_empty() && !construct.contains(' ')).then_some(construct)
}

/// A cause's name as the blocker page anchors it.
pub(crate) fn cause_name(cause: &Cause) -> String {
    match cause {
        Cause::Planner(entry) => entry.name.to_owned(),
        Cause::Omission(c) => c.as_str().to_owned(),
    }
}

/// The construct a G4b placeholder stands in for: the zone's own, from the assembly input, else
/// the one its message names (`… (blocked by FilterControlDomain)`).
fn placeholder_construct(
    message: &str,
    zone: Option<(&ZoneModule, Option<&SheetModule>)>,
) -> Option<Omission> {
    if let Some((zone, sheet)) = zone {
        if let Some((construct, _)) = zone.content.unfinished() {
            return Some(construct);
        }
        if let Some(b) = sheet.and_then(|s| s.blockers.first()) {
            return Some(b.construct);
        }
    }
    blocked_by(message).and_then(|pascal| {
        let mut chars = pascal.chars();
        let head = chars.next()?.to_ascii_lowercase();
        omission(&format!("{head}{}", chars.as_str()))
    })
}

/// The construct a G4b placeholder message names: `placeholder for … (blocked by Legend)`.
fn blocked_by(message: &str) -> Option<&str> {
    let (_, rest) = message.rsplit_once("(blocked by ")?;
    let name = rest.strip_suffix(')').unwrap_or(rest).trim();
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())).then_some(name)
}

fn omission(camel: &str) -> Option<Omission> {
    serde_json::from_value(serde_json::Value::String(camel.to_owned())).ok()
}

/// The assembly input, to resolve what a report names to the nodes of the source map.
struct App<'a>(Option<&'a AppInput>);

impl<'a> App<'a> {
    fn dashboard(&self, name: &str) -> Option<&'a DashboardModule> {
        self.0?.dashboards.iter().find(|d| d.name == name)
    }

    fn sheet(&self, name: &str) -> Option<&'a SheetModule> {
        self.0?.sheets.iter().find(|s| s.name == name)
    }

    /// The zone a G4b or G4c line names (by its DOM id, else Tableau's zone id), with the
    /// worksheet it draws: a sheet zone's, or the sheet whose scale a legend shows.
    fn zone(
        &self,
        f: &mut Finding,
        dashboard: &str,
        dom: &str,
        zone_id: Option<i64>,
    ) -> Option<(&'a ZoneModule, Option<&'a SheetModule>)> {
        f.dashboard = Some(dashboard.to_owned());
        f.zone = Some(if dom.is_empty() {
            zone_id.map(|id| format!("#{id}")).unwrap_or_default()
        } else {
            dom.to_owned()
        });
        let input = self.0?;
        let db = self.dashboard(dashboard)?;
        f.pinned.insert(db.id.to_string());
        let zone = db.zones.iter().find(|z| {
            (!dom.is_empty() && z.dom_id == dom) || (zone_id.is_some() && z.zone_id == zone_id)
        })?;
        f.nodes.insert(zone.zone.to_string());
        let sheet = match &zone.content {
            ZoneRender::Sheet { sheet, .. } => input.sheet(sheet),
            ZoneRender::Legend { scale, .. } => input
                .scales
                .iter()
                .find(|s| &s.name == scale)
                .and_then(|s| input.sheet(&s.sheet)),
            ZoneRender::FilterControl {
                input: Some(key), ..
            }
            | ZoneRender::ParameterControl { input: key, .. } => {
                if let Some(p) = input.inputs.iter().find(|p| &p.key == key) {
                    f.nodes.insert(p.input.id().to_owned());
                }
                None
            }
            _ => None,
        };
        if let Some(sheet) = sheet {
            f.worksheet = Some(sheet.name.clone());
            f.nodes.insert(sheet.id.to_string());
            f.pinned.insert(sheet.id.to_string());
        }
        Some((zone, sheet))
    }

    /// A filter control the domain gate names by its worksheet and field: the worksheet, and the
    /// control's node (the input of the domain query that lists the field on that worksheet,
    /// else on any worksheet). Its query's files are found from the control's node.
    fn control(&self, f: &mut Finding, worksheet: &str, field: &str) {
        self.worksheet(f, worksheet);
        let Some(input) = self.0 else { return };
        let lists = |d: &&AppDomain| d.query.fields.iter().any(|q| q.tableau_id == field);
        let on_sheet = self.sheet(worksheet).map(|s| s.id.clone());
        let domain = input
            .domains
            .iter()
            .filter(lists)
            .find(|d| on_sheet.as_ref() == Some(&d.query.sheet))
            .or_else(|| input.domains.iter().find(lists));
        if let Some(p) = domain.and_then(|d| input.inputs.iter().find(|p| p.key == d.input)) {
            f.nodes.insert(p.input.id().to_owned());
        }
    }

    /// A worksheet subject: its node, and the dashboards that show it for their tests.
    fn worksheet(&self, f: &mut Finding, name: &str) {
        f.worksheet = Some(name.to_owned());
        let Some(sheet) = self.sheet(name) else {
            return;
        };
        f.nodes.insert(sheet.id.to_string());
        f.pinned.insert(sheet.id.to_string());
        for db in self.showing(sheet) {
            f.pinned.insert(db.id.to_string());
        }
    }

    /// Another gate's subject: a worksheet, a query, a dashboard, or `scenario/<one of these>`.
    fn subject(&self, f: &mut Finding, subject: &str) {
        let Some(input) = self.0 else { return };
        for name in std::iter::once(subject).chain(subject.split_once('/').map(|(_, rest)| rest)) {
            if self.sheet(name).is_some() {
                self.worksheet(f, name);
                return;
            }
            if let Some(sheet) = input.query(name).and_then(|q| input.sheet(&q.sheet)) {
                self.worksheet(f, &sheet.name);
                return;
            }
            if let Some(db) = self.dashboard(name) {
                f.dashboard = Some(db.name.clone());
                f.nodes.insert(db.id.to_string());
                f.pinned.insert(db.id.to_string());
                return;
            }
        }
    }

    fn showing(&self, sheet: &SheetModule) -> impl Iterator<Item = &'a DashboardModule> {
        let id = sheet.id.clone();
        self.0
            .into_iter()
            .flat_map(|i| i.dashboards.iter())
            .filter(move |db| {
                db.zones
                    .iter()
                    .any(|z| matches!(&z.content, ZoneRender::Sheet { sheet, .. } if sheet == &id))
            })
    }

    /// The chart shape of a worksheet: its layers' distinct marks, joined with `+`.
    pub(crate) fn shape(&self, name: &str) -> Option<String> {
        let sheet = self.sheet(name)?;
        let marks: BTreeSet<&str> = sheet
            .chart
            .as_ref()
            .map(|c| c.layers.iter().map(|l| l.mark.as_str()).collect())
            .unwrap_or_default();
        Some(if marks.is_empty() {
            "none".to_owned()
        } else {
            marks.into_iter().collect::<Vec<_>>().join("+")
        })
    }
}

/// The chart shape of a worksheet of `input` ([`App::shape`]).
pub(crate) fn shape(input: Option<&AppInput>, worksheet: &str) -> Option<String> {
    App(input).shape(worksheet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undecided_outline_repair_points_to_the_reasons() {
        let mut inputs = super::super::tests::inputs();
        inputs.unevaluated = vec![crate::score::tests::undecided_outline()];
        let findings = findings(&inputs);
        let finding = findings
            .iter()
            .find(|f| f.key == "unevaluated|g4a|paintedOutlineUndecided")
            .unwrap();
        assert_eq!(
            finding.reason.as_deref(),
            Some("the painted outline is undecided; see the reasons in G4a")
        );
    }

    #[test]
    fn a_missing_colours_nearest_is_named_only_when_the_counts_give_the_reading_back() {
        let colours: MarkColourEvidence = serde_json::from_value(serde_json::json!({
            "app": {
                "opaquePixels": 1000, "colours": [],
                "marks": [{"color": "#333333", "pixels": 900, "share": 0.9}],
                "guides": [{"color": "#ffffff", "pixels": 100, "share": 0.1}]
            }
        }))
        .expect("evidence");
        let at = "zone 3: guide colour missing from the app";
        let named = nearest_named(
            at,
            "#898989 (100.0 %)",
            "(absent; nearest ΔE 35.8)",
            Some(&colours),
        );
        assert_eq!(named.1, "(absent; nearest #333333 at ΔE 35.8)");
        let other = nearest_named(
            at,
            "#898989 (100.0 %)",
            "(absent; nearest ΔE 12.0)",
            Some(&colours),
        );
        assert_eq!(other.1, "(absent; nearest ΔE 12.0)");
    }

    #[test]
    fn a_placeholder_message_names_its_construct_in_pascal_case() {
        assert_eq!(
            blocked_by("placeholder for Legend: Region (blocked by Legend)"),
            Some("Legend")
        );
        assert_eq!(
            blocked_by("the zone shows an unsupported-content placeholder"),
            None
        );
        assert_eq!(
            placeholder_construct("placeholder for x (blocked by FilterControlDomain)", None),
            Some(Omission::FilterControlDomain)
        );
    }

    #[test]
    fn a_blocker_line_names_a_familys_member_with_its_detail() {
        let line = "PLN0107 generated:GeneratedLatitude: a coordinate Tableau geocodes";
        assert_eq!(planner_construct(line), Some("generated:GeneratedLatitude"));
        assert_eq!(
            planner_construct(line)
                .and_then(blockers::lookup)
                .map(|c| c.name),
            Some("generated")
        );
        assert_eq!(
            planner_construct("PLN0402 tableCalcSort: the view sorts"),
            Some("tableCalcSort")
        );
    }
}
