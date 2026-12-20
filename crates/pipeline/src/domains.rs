//! The domain gate: what a filter control lists, against what Tableau lists.
//!
//! A worksheet's plan carries, per filter control, the query that lists the control's domain
//! ([`ControlPlan`], rules D1 to D3 of the planner). The capture records, per filter and
//! scenario, the domains Tableau's `getDomainAsync` returns (unless `--no-domains`). The gate compares the
//! two with G1's comparison: the members as a one-column table (a multiset, so a missing or an
//! extra member fails), or a range as its two bounds. Which captured domain is compared follows
//! the workbook: all values in the database or only relevant values for members; a range is
//! compared with its relevant domain, which the captures show equal to its database domain.
//!
//! The gate is a record, not a part of G1: a domain that fails does not fail its worksheet.
//! `rayfin-migrate run` reports it beside G1, and a workbook with a failing control fails.
//!
//! With evidence of the rendered view, one rule decides each control-state, in this order
//! ([`Basis`]):
//!
//! - (a) the evidence holds what a list or a slider shows on its worksheet's own page
//!   ([`on_page`]): the listed domain is compared with those values, pass or fail;
//! - (b) otherwise a slider over relevant members is not evaluable
//!   ([`hold_relevant_slider`]);
//! - (c) otherwise the listed domain is compared with the domain Tableau's API returns.
//!
//! A control is paired with the page's control as G4 pairs a worksheet's tab
//! ([`rfm_validate::gates::g4::tab_zone_ids`]): the card of the same kind on the same side, in
//! order from the top. Where that does not name one control of the card's mode, the control is
//! not evaluable (`controlPairingAmbiguous`), never guessed.

use std::cmp::Ordering;

use rfm_fabric::dax::DaxValue;
use rfm_ir::gates::{Cell, ColumnMapping, ColumnRule, G1Report, GateOutcome, ValueType};
use rfm_ir::gates::{NotEvaluable, NotEvaluableReason};
use rfm_ir::layout::{DashboardPlan, ZoneContent, ZoneKind};
use rfm_ir::oracle::{
    Column, Control, ControlKind, ControlMode, DataValue, DomainCapture, FilterCapture,
    FilterState, OracleCapture, SheetEvidence,
};
use rfm_ir::plan::{ControlListing, ControlPlan, DomainForm, DomainQuery, NamedMember};
use rfm_ir::semantic::ControlDomain;
use rfm_validate::gates::g1::{self, G1Options, OracleTable};
use rfm_validate::gates::g4::tab_zone_ids;
use serde::Serialize;

use crate::candidate;
use crate::run::QueryTimings;

/// The candidate column a domain is compared in.
const VALUE: &str = "value";

/// One control's domain in one scenario.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct DomainScore {
    /// The filtered field's id in the capture.
    pub field: String,
    /// What the control lists.
    pub listing: ControlListing,
    /// Which values it lists, as the workbook says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<ControlDomain>,
    /// How the domain query is formed, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<DomainForm>,
    /// What blocks the domain query (construct names), when it is blocked.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
    /// The query's timings, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryTimings>,
    /// The members (or bounds) the query listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listed: Option<usize>,
    /// The members (or bounds) Tableau listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captured: Option<usize>,
    /// The comparison's outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<GateOutcome>,
    /// Why the comparison is not evaluable, when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<NotEvaluableReason>,
    /// Which rule decided the outcome, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// Whether Tableau listed the members in ascending order with null first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ascending: Option<bool>,
    /// Why the query or the comparison could not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether the control was not compared because the capture holds its filter without its
    /// domains (taken with `--no-domains`, or before domains were read by default): a recapture
    /// with them would compare it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub uncaptured: bool,
}

impl DomainScore {
    /// A score for `control` before its query runs; blocked controls stay so.
    #[must_use]
    pub fn new(control: &ControlPlan) -> Self {
        Self {
            field: control.oracle_field.clone(),
            listing: control.listing,
            domain: control.domain,
            form: control.query.as_ref().map(|q| q.form),
            blockers: control
                .blockers
                .iter()
                .map(|b| b.construct.clone())
                .collect(),
            query: None,
            listed: None,
            captured: None,
            outcome: None,
            not_evaluable: None,
            basis: None,
            ascending: None,
            error: None,
            uncaptured: false,
        }
    }

    /// Decides a control whose filter the capture holds without its domains, where the
    /// evidence does not show the control (`on_page` is not [`OnPage::Shown`]). A control that
    /// a recapture would not judge either is not evaluable for its own cause, and `None` is
    /// returned: one the evidence cannot pair (`controlPairingAmbiguous`), or a slider over
    /// relevant members (`relevantSliderUnmeasured`, rule (b)). Any other is marked
    /// [`DomainScore::uncaptured`] and the message says how to capture its domains.
    pub fn without_domains(&mut self, on_page: &OnPage, control: &ControlPlan) -> Option<String> {
        if self.held_anyway(on_page, control) {
            return None;
        }
        self.uncaptured = true;
        Some(UNCAPTURED.to_owned())
    }

    /// Decides a control the evidence does not show (`on_page` is not [`OnPage::Shown`]) whose
    /// worksheet has no filters in the capture's scenario: not evaluable, for its own cause
    /// when a capture with its filters would not judge it either (as
    /// [`DomainScore::without_domains`]), else `filtersNotCaptured`.
    pub fn without_filters(&mut self, on_page: &OnPage, control: &ControlPlan) {
        if !self.held_anyway(on_page, control) {
            self.outcome = Some(GateOutcome::NotEvaluable);
            self.not_evaluable = Some(NotEvaluableReason::FiltersNotCaptured);
        }
    }

    /// Holds the control not evaluable, and says so, when no capture of Tableau's domain would
    /// judge it: the evidence cannot pair it (`controlPairingAmbiguous`), or it is a slider over
    /// relevant members (`relevantSliderUnmeasured`, rule (b)).
    fn held_anyway(&mut self, on_page: &OnPage, control: &ControlPlan) -> bool {
        let decided = match on_page {
            OnPage::Ambiguous(_) => Some((
                Basis::Ambiguous,
                NotEvaluableReason::ControlPairingAmbiguous,
            )),
            _ if relevant_slider(control) => Some((
                Basis::RelevantSlider,
                NotEvaluableReason::RelevantSliderUnmeasured,
            )),
            _ => None,
        };
        let Some((basis, reason)) = decided else {
            return false;
        };
        self.basis = Some(basis);
        self.outcome = Some(GateOutcome::NotEvaluable);
        self.not_evaluable = Some(reason);
        true
    }
}

/// Whether the capture holds the filters of `worksheet` in `scenario` (read or not): Tableau's
/// API reads those of the worksheets on the sheet the scenario shows.
#[must_use]
pub fn worksheet_filters_captured(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
) -> bool {
    capture
        .scenario(scenario)
        .is_some_and(|s| s.state.filters.iter().any(|f| f.worksheet == worksheet))
}

/// Why a control whose filter's domains are not in the capture is not compared.
const UNCAPTURED: &str =
    "the capture holds no domains for this filter (take it again without --no-domains)";

/// Whether `control` is a slider over members whose workbook names relevant values: the
/// controls rule (b) holds where the evidence does not show them. A defaulted control is not
/// one: it is judged against the database domain.
#[must_use]
pub fn relevant_slider(control: &ControlPlan) -> bool {
    control.slider
        && control.listing == ControlListing::Members
        && control.domain == Some(ControlDomain::Relevant)
        && !control.defaulted
}

/// Which rule decided a control-state's outcome (see the module).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Basis {
    /// (a) Compared with what the control shows on its worksheet's page in the evidence.
    Shown,
    /// (b) A slider over relevant members with no evidence of what it shows: not evaluable.
    RelevantSlider,
    /// (c) Compared with the domain Tableau's API returns.
    Domain,
    /// The control could not be paired with one control of its page: not evaluable.
    Ambiguous,
}

impl Basis {
    /// The note a report carries of the rule.
    const fn note(self) -> &'static str {
        match self {
            Self::Shown => {
                "rule a: compared with the values the control shows on its worksheet's page"
            }
            Self::RelevantSlider => {
                "rule b: a slider over relevant members, and no evidence of what it shows"
            }
            Self::Domain => "rule c: compared with the domain Tableau's API returns",
            Self::Ambiguous => "the control is not paired with one control of its page",
        }
    }
}

/// What a control shows on its worksheet's own page, by the evidence of that page.
#[derive(Debug, Clone, PartialEq)]
pub enum OnPage {
    /// The page's control paired with the card shows these values.
    Shown(Shown),
    /// The card is not paired with one control of its mode; why.
    Ambiguous(String),
    /// The evidence does not say what the control shows; why.
    Absent(String),
}

/// The values a list or a slider shows on its page.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// The control's zone in the evidence of the page.
    pub zone: i64,
    /// The members, in the order the control lists them, never "(All)".
    pub values: Vec<Cell>,
    /// For a slider, its stops: the members, plus one where the first stop is "(All)".
    pub stops: Option<usize>,
}

/// What the filter control over `field` (the filter's field as the workbook writes it, without
/// its data source) shows on the page planned for its worksheet's tab, `page`, by the evidence
/// of that tab, `sheet`. Only a list or a slider is read; a drop-down or a type-in is
/// [`OnPage::Absent`].
#[must_use]
pub fn on_page(page: &DashboardPlan, sheet: &SheetEvidence, field: &str) -> OnPage {
    let (zone, mode) = match control_card(page, field) {
        Ok(card) => card,
        Err(why) => return why,
    };
    let expected = match mode.unwrap_or_default() {
        "slider" => ControlMode::Slider,
        m if m.is_empty() || m.ends_with("list") => ControlMode::List,
        m => return OnPage::Absent(format!("a `{m}` control (only lists and sliders are read)")),
    };
    let control = match paired_control(page, sheet, zone, expected) {
        Ok(control) => control,
        Err(why) => return why,
    };
    if control.domain.is_empty() {
        return OnPage::Absent("Tableau's control holds no domain".into());
    }
    let stops = if expected == ControlMode::Slider {
        let Some(all) = control.all_stop else {
            return OnPage::Absent("the slider's stops do not add up to its domain".into());
        };
        Some(control.domain.len() + usize::from(all))
    } else {
        None
    };
    OnPage::Shown(Shown {
        zone: control.zone,
        values: control
            .domain
            .iter()
            .map(|m| Cell::from(&m.value))
            .collect(),
        stops,
    })
}

fn control_card<'a>(
    page: &'a DashboardPlan,
    field: &str,
) -> Result<(i64, Option<&'a str>), OnPage> {
    let cards: Vec<(i64, Option<&str>)> = page
        .zones
        .iter()
        .filter(|z| z.kind == ZoneKind::FilterControl)
        .filter_map(|z| match &z.content {
            Some(ZoneContent::Field {
                reference, mode, ..
            }) if reference.name == field => Some((z.zone_id?, mode.as_deref())),
            _ => None,
        })
        .collect();
    match cards.as_slice() {
        [] => Err(OnPage::Absent(
            "the worksheet's page has no card over the field".into(),
        )),
        [one] => Ok(*one),
        many => Err(OnPage::Ambiguous(format!(
            "{} cards over the field on the worksheet's page",
            many.len()
        ))),
    }
}

fn paired_control<'a>(
    page: &DashboardPlan,
    sheet: &'a SheetEvidence,
    zone: i64,
    expected: ControlMode,
) -> Result<&'a Control, OnPage> {
    if sheet.failure.is_some() {
        return Err(OnPage::Absent("the page was not read".into()));
    }
    let Some(controls) = sheet.controls.as_ref().and_then(|c| c.captured()) else {
        return Err(OnPage::Absent(
            "the page's controls were not captured".into(),
        ));
    };
    let ids = tab_zone_ids(page, sheet);
    let Some(theirs) = ids.iter().find(|(_, ours)| **ours == zone).map(|(t, _)| *t) else {
        return Err(OnPage::Absent(
            "no zone of the page's evidence pairs with the card".into(),
        ));
    };
    let Some(control) = controls.iter().find(|c| c.zone == theirs) else {
        return Err(OnPage::Absent(
            "the zone paired with the card holds no control".into(),
        ));
    };
    if control.kind != ControlKind::Filter || control.mode != expected {
        return Err(OnPage::Ambiguous(format!(
            "the card is a {expected:?} filter, the control paired with it (zone {theirs}) a \
             {:?} {:?}",
            control.mode, control.kind
        )));
    }
    Ok(control)
}

/// The complete list of labels a Measure Names control shows on its worksheet's page.
pub(crate) fn measure_names_on_page(
    page: &DashboardPlan,
    sheet: &SheetEvidence,
    field: &str,
) -> OnPage {
    let (zone, mode) = match control_card(page, field) {
        Ok(card) => card,
        Err(why) => return why,
    };
    let expected = match mode.unwrap_or_default() {
        m if m.is_empty() || m.ends_with("list") => ControlMode::List,
        m if m.ends_with("dropdown") => ControlMode::Dropdown,
        _ => return OnPage::Absent("the page has no Measure Names list or drop-down".into()),
    };
    let control = match paired_control(page, sheet, zone, expected) {
        Ok(control) => control,
        Err(why) => return why,
    };
    let members = match expected {
        ControlMode::List if control.members_complete => Some(control.members.as_slice()),
        ControlMode::Dropdown => control
            .opened
            .as_ref()
            .and_then(|e| e.captured())
            .filter(|list| list.complete)
            .map(|list| list.members.as_slice()),
        _ => None,
    };
    let Some(members) = members else {
        return OnPage::Absent("the page did not capture the complete Measure Names list".into());
    };
    OnPage::Shown(Shown {
        zone: control.zone,
        values: members
            .iter()
            .filter(|m| !m.all)
            .map(|m| Cell::text(&m.label))
            .collect(),
        stops: None,
    })
}

/// The labels Measure Names lists when the complete displayed list was not captured.
pub(crate) fn measure_names_labels(filter: &FilterState) -> Result<Vec<Cell>, String> {
    let domains = filter.domains.as_ref().ok_or(UNCAPTURED)?;
    match &domains.database {
        DomainCapture::Captured {
            values: Some(values),
            ..
        } => Ok(values
            .iter()
            .map(|value| Cell::text(&value.formatted))
            .collect()),
        DomainCapture::Captured { values: None, .. } => {
            Err("the captured domain has no members".to_owned())
        }
        DomainCapture::Failed(failure) => Err(format!("the domain was not read: {failure}")),
    }
}

/// Compares the static list label by label, including order, with no query.
pub(crate) fn judge_measure_names(
    (scenario, worksheet): (&str, &str),
    control: &ControlPlan,
    members: &[NamedMember],
    captured: Vec<Cell>,
    on_page: &OnPage,
    score: &mut DomainScore,
) -> G1Report {
    let listed: Vec<_> = members
        .iter()
        .map(|member| Cell::text(&member.label))
        .collect();
    score.listed = Some(listed.len());
    score.captured = Some(captured.len());
    let difference = (0..listed.len().max(captured.len())).find_map(|index| {
        let ours = listed.get(index);
        let theirs = captured.get(index);
        (ours != theirs).then(|| {
            format!(
                "Measure Names item {} differs: captured {}, listed {}",
                index + 1,
                theirs.map_or_else(|| "no item".to_owned(), |cell| format!("{cell:?}")),
                ours.map_or_else(|| "no item".to_owned(), |cell| format!("{cell:?}")),
            )
        })
    });
    let mut report = compare(
        scenario,
        worksheet,
        &control.oracle_field,
        ValueType::Text,
        captured,
        listed,
    );
    if let Some(message) = difference {
        report.outcome = GateOutcome::Fail;
        report.notes.push(message);
    }
    let (basis, shown) = match on_page {
        OnPage::Shown(shown) => (Basis::Shown, Some(shown)),
        OnPage::Ambiguous(why) => {
            hold_ambiguous(why, &mut report);
            (Basis::Ambiguous, None)
        }
        OnPage::Absent(_) => (Basis::Domain, None),
    };
    note_basis(basis, shown, &mut report);
    score.basis = Some(basis);
    score.outcome = Some(report.outcome);
    score.not_evaluable = report.not_evaluable.as_ref().map(|n| n.reason);
    score.uncaptured = false;
    score.error = None;
    report
}

/// Records in `report` which rule decided it, with what (a) compared against.
pub fn note_basis(basis: Basis, shown: Option<&Shown>, report: &mut G1Report) {
    let mut note = basis.note().to_owned();
    if let Some(shown) = shown {
        note.push_str(&format!(
            " (zone {}: {} members",
            shown.zone,
            shown.values.len()
        ));
        if let Some(stops) = shown.stops {
            note.push_str(&format!(", {stops} stops"));
        }
        note.push(')');
    }
    report.notes.push(note);
}

/// The captured filter of `field` on `worksheet` in `scenario`.
///
/// # Errors
///
/// A message when the scenario, the worksheet's filters, the filter or its domains are not in
/// the capture.
pub fn captured_filter<'c>(
    capture: &'c OracleCapture,
    scenario: &str,
    worksheet: &str,
    field: &str,
) -> Result<&'c FilterState, String> {
    let scenario_capture = capture
        .scenario(scenario)
        .ok_or_else(|| format!("the capture has no scenario `{scenario}`"))?;
    let filters = scenario_capture
        .state
        .filters
        .iter()
        .find(|f| f.worksheet == worksheet)
        .ok_or_else(|| format!("the capture has no filters of `{worksheet}`"))?;
    let FilterCapture::Captured { filters } = &filters.filters else {
        return Err(format!("the filters of `{worksheet}` were not captured"));
    };
    filters
        .iter()
        .find(|f| f.field_id.as_deref() == Some(field))
        .ok_or_else(|| format!("the capture has no filter on `{field}`"))
}

/// The domain Tableau lists for `control`, as rows of one column: the members in Tableau's
/// order, or the lowest then the highest value. A member control whose workbook names no domain
/// (`defaulted`) is compared with Tableau's default, all values in the database, whatever its
/// plan chose, so a plan that strays from the default fails here.
///
/// # Errors
///
/// A message when the filter has no captured domain of the kind the control lists.
pub fn oracle_domain(filter: &FilterState, control: &ControlPlan) -> Result<Vec<Cell>, String> {
    let domains = filter.domains.as_ref().ok_or(UNCAPTURED)?;
    let domain = match (control.listing, control.domain) {
        (ControlListing::Members, _) if control.defaulted => &domains.database,
        (ControlListing::Members, Some(ControlDomain::Database)) => &domains.database,
        _ => &domains.relevant,
    };
    let (values, min, max) = match domain {
        DomainCapture::Captured { values, min, max } => (values, min, max),
        DomainCapture::Failed(failure) => {
            return Err(format!("the domain was not read: {failure}"));
        }
    };
    let cell = |v: &DataValue| Cell::from(&v.value);
    match control.listing {
        ControlListing::Members => values
            .as_ref()
            .map(|values| values.iter().map(cell).collect())
            .ok_or_else(|| "the captured domain has no members".to_owned()),
        ControlListing::Range => match (min, max) {
            (Some(min), Some(max)) => Ok(vec![cell(min), cell(max)]),
            _ => Err("the captured domain has no bounds".to_owned()),
        },
    }
}

/// The domain the query lists, as rows of one column, and its type.
///
/// # Errors
///
/// A message when the result does not convert, or the plan has no such column.
pub fn listed_domain(
    query: &DomainQuery,
    listing: ControlListing,
    names: &[&str],
    rows: &[Vec<DaxValue>],
) -> Result<(Vec<Cell>, ValueType), String> {
    let candidate =
        candidate::candidate_from(&query.plan, names, rows).map_err(|e| e.to_string())?;
    let index = candidate
        .table
        .columns
        .iter()
        .position(|c| c.name == query.column)
        .ok_or_else(|| format!("the domain query has no column `{}`", query.column))?;
    let value_type = candidate.table.columns[index]
        .value_type
        .ok_or_else(|| format!("the column `{}` has no type", query.column))?;
    let cells = candidate
        .table
        .rows
        .into_iter()
        .filter_map(|mut row| (index < row.len()).then(|| row.swap_remove(index)));
    let listed = match listing {
        ControlListing::Members => {
            let mut members: Vec<Cell> = Vec::new();
            for cell in cells {
                if !members.contains(&cell) {
                    members.push(cell);
                }
            }
            members
        }
        ControlListing::Range => {
            let values: Vec<Cell> = cells.filter(|c| *c != Cell::Null).collect();
            let lowest = values.iter().min_by(|a, b| order(a, b)).cloned();
            let highest = values.iter().max_by(|a, b| order(a, b)).cloned();
            match (lowest, highest) {
                (Some(lowest), Some(highest)) => vec![lowest, highest],
                _ => Vec::new(),
            }
        }
    };
    Ok((listed, value_type))
}

/// Compares the listed domain with the captured one, as G1 compares a worksheet.
#[must_use]
pub fn compare(
    scenario: &str,
    worksheet: &str,
    field: &str,
    value_type: ValueType,
    captured: Vec<Cell>,
    listed: Vec<Cell>,
) -> G1Report {
    let oracle = OracleTable {
        columns: vec![Column {
            field_name: field.to_owned(),
            field_id: Some(field.to_owned()),
            data_type: tableau_type(value_type).to_owned(),
        }],
        rows: captured.into_iter().map(|c| vec![c]).collect(),
    };
    let candidate = rfm_ir::gates::CandidateTable {
        columns: vec![rfm_ir::gates::CandidateColumn::typed(VALUE, value_type)],
        rows: listed.into_iter().map(|c| vec![c]).collect(),
    };
    let mapping = ColumnMapping::new(vec![ColumnRule::new(field, VALUE)]);
    g1::compare_tables(
        scenario,
        worksheet,
        &oracle,
        &candidate,
        &mapping,
        &G1Options::default(),
    )
}

/// Holds `report` not evaluable (`relevantSliderUnmeasured`) when `control` is shown by a slider
/// over members whose workbook names relevant values: such a slider was seen stepping through
/// every value of the data, which the captured relevant domain does not show, so a pass against
/// that domain would pass for the wrong reason. The outcome it would have had is kept as a note.
/// A defaulted control is judged as always (against the database domain). Returns whether it
/// held the report. Rule (b): never applied where the evidence shows the slider ([`on_page`]).
pub fn hold_relevant_slider(control: &ControlPlan, report: &mut G1Report) -> bool {
    if !relevant_slider(control) || report.outcome == GateOutcome::NotEvaluable {
        return false;
    }
    hold(
        report,
        NotEvaluableReason::RelevantSliderUnmeasured,
        "a slider over relevant members: what its stops list is not established (one \
         dashboard's sliders list every value of the data)"
            .to_owned(),
    );
    true
}

/// Holds `report` not evaluable (`controlPairingAmbiguous`): the evidence of the control's page
/// does not name one control for it (`why`, from [`on_page`]).
pub fn hold_ambiguous(why: &str, report: &mut G1Report) {
    if report.outcome == GateOutcome::NotEvaluable {
        return;
    }
    hold(
        report,
        NotEvaluableReason::ControlPairingAmbiguous,
        format!("the control is not paired with one control of its worksheet's page: {why}"),
    );
}

/// Judges one control on its query's answer (`names`, `rows`) against `captured`: what the
/// control shows on its page when `on_page` is [`OnPage::Shown`], else the domain Tableau's API
/// returned. Decides the rule ([`Basis`]) and fills `score`'s counts, rule and outcome; `evidence`
/// says whether the run had evidence of the rendered view, so that a control it does not show is
/// noted as such. The one comparison both a data run and a rejudge on the stored answers make.
///
/// # Errors
///
/// A message when the answer is not of the query's columns.
pub fn judge(
    (scenario, worksheet): (&str, &str),
    (control, query): (&ControlPlan, &DomainQuery),
    (names, rows): (&[&str], &[Vec<DaxValue>]),
    captured: Vec<Cell>,
    on_page: &OnPage,
    evidence: bool,
    score: &mut DomainScore,
) -> Result<G1Report, String> {
    let (listed, value_type) = listed_domain(query, control.listing, names, rows)?;
    score.listed = Some(listed.len());
    score.captured = Some(captured.len());
    if control.listing == ControlListing::Members {
        score.ascending = Some(ascending(&captured));
    }
    let mut report = compare(
        scenario,
        worksheet,
        &control.oracle_field,
        value_type,
        captured,
        listed,
    );
    let (basis, shown) = match on_page {
        OnPage::Shown(shown) => (Basis::Shown, Some(shown)),
        OnPage::Ambiguous(why) => {
            hold_ambiguous(why, &mut report);
            (Basis::Ambiguous, None)
        }
        OnPage::Absent(why) => {
            if evidence {
                report
                    .notes
                    .push(format!("the evidence does not show the control: {why}"));
            }
            if hold_relevant_slider(control, &mut report) {
                (Basis::RelevantSlider, None)
            } else {
                (Basis::Domain, None)
            }
        }
    };
    note_basis(basis, shown, &mut report);
    score.basis = Some(basis);
    score.outcome = Some(report.outcome);
    score.not_evaluable = report.not_evaluable.as_ref().map(|n| n.reason);
    score.uncaptured = false;
    score.error = None;
    Ok(report)
}

/// `report` made not evaluable, with the outcome it would have had kept as a note.
fn hold(report: &mut G1Report, reason: NotEvaluableReason, message: String) {
    report.notes.push(format!(
        "against the captured domain the control would be {}",
        report.outcome.as_str()
    ));
    report.outcome = GateOutcome::NotEvaluable;
    report.classes.clear();
    report.diagnosis = None;
    report.not_evaluable = Some(NotEvaluable { reason, message });
}

/// Whether `cells` are in ascending order with null first.
#[must_use]
pub fn ascending(cells: &[Cell]) -> bool {
    cells
        .windows(2)
        .all(|pair| order(&pair[0], &pair[1]) != Ordering::Greater)
}

/// An order of cells of one column: null first, numbers by value, the rest by their text.
fn order(a: &Cell, b: &Cell) -> Ordering {
    let number = |c: &Cell| match c {
        #[allow(clippy::cast_precision_loss, reason = "an order, not a value")]
        Cell::Integer(i) => Some(*i as f64),
        Cell::Real(r) => Some(*r),
        _ => None,
    };
    let text = |c: &Cell| match c {
        Cell::Text(t) => t.clone(),
        Cell::Date { date } => date.clone(),
        Cell::DateTime { date_time } => date_time.clone(),
        Cell::Boolean(b) => b.to_string(),
        other => format!("{other:?}"),
    };
    match (a, b) {
        (Cell::Null, Cell::Null) => Ordering::Equal,
        (Cell::Null, _) => Ordering::Less,
        (_, Cell::Null) => Ordering::Greater,
        _ => match (number(a), number(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => text(a).cmp(&text(b)),
        },
    }
}

/// Tableau's name of a type, as a captured column has it.
const fn tableau_type(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Text => "string",
        ValueType::Integer => "int",
        ValueType::Real => "float",
        ValueType::Boolean => "bool",
        ValueType::Date => "date",
        ValueType::DateTime => "date-time",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::NodeId;
    use rfm_ir::oracle::{FilterDomains, NativeValue};
    use rfm_ir::plan::{
        ColumnRef, ExistenceRule, QueryPlan, ResultColumn, ResultSource, RowExistence, ScalarType,
    };

    const FIELD: &str = "[ds].[none:D:nk]";

    fn control(listing: ControlListing, domain: Option<ControlDomain>) -> ControlPlan {
        ControlPlan {
            filter: NodeId::parse("filter:W/1").unwrap(),
            oracle_field: FIELD.to_owned(),
            group: None,
            input: None,
            listing,
            domain,
            defaulted: false,
            slider: false,
            measures: None,
            query: None,
            module: None,
            blockers: Vec::new(),
        }
    }

    fn value(v: NativeValue) -> DataValue {
        DataValue::new(v, "")
    }

    fn filter(database: Vec<DataValue>, relevant: Vec<DataValue>) -> FilterState {
        let captured = |values| DomainCapture::Captured {
            values: Some(values),
            min: None,
            max: None,
        };
        FilterState {
            field_name: "D".to_owned(),
            field_id: Some(FIELD.to_owned()),
            filter_type: "categorical".to_owned(),
            all_selected: None,
            exclude: None,
            applied_values: None,
            min: None,
            max: None,
            include_nulls: None,
            relative_date: None,
            domains: Some(FilterDomains {
                database: captured(database),
                relevant: captured(relevant),
            }),
        }
    }

    fn query(value_type: ScalarType) -> DomainQuery {
        let column = ColumnRef {
            table: "T".to_owned(),
            column: "D".to_owned(),
        };
        DomainQuery {
            plan: QueryPlan {
                table: "T".to_owned(),
                group_by: vec![column.clone()],
                computed_dimensions: Vec::new(),
                computed_filters: Vec::new(),
                filters: Vec::new(),
                measure_filters: Vec::new(),
                lods: Vec::new(),
                measures: Vec::new(),
                table_calcs: Vec::new(),
                table_calc_filters: Vec::new(),
                measure_names: None,
                full_ranges: Vec::new(),
                padded_along: Vec::new(),
                dense_along: Vec::new(),
                row_existence: RowExistence {
                    rule: ExistenceRule::Rows,
                    column: "@rows".to_owned(),
                },
                grains: Vec::new(),
                result: vec![ResultColumn {
                    name: "member".to_owned(),
                    instance: NodeId::parse("ci:x").unwrap(),
                    oracle_field: FIELD.to_owned(),
                    value_type,
                    source: ResultSource::GroupBy { column },
                }],
                sets: Vec::new(),
                text_ranks: Vec::new(),
                manual_ranks: Vec::new(),
                undecided_extremes: Vec::new(),
                order_values: Vec::new(),
            },
            column: "member".to_owned(),
            form: DomainForm::Database,
        }
    }

    fn text(t: &str) -> NativeValue {
        NativeValue::String(t.to_owned())
    }

    #[test]
    fn a_measure_names_list_compares_labels_in_order_without_a_query() {
        let mut control = control(ControlListing::Members, None);
        control.measures = Some(
            ["one", "two", "three"]
                .into_iter()
                .map(|label| NamedMember {
                    id: format!("[id {label}]"),
                    label: label.to_owned(),
                })
                .collect(),
        );
        let members = control.measures.as_deref().unwrap();
        let on_page = OnPage::Absent("no rendered page".into());
        for (captured, failure) in [
            (&["one", "two", "three"][..], None),
            (&["one", "three", "two"][..], Some("item 2 differs")),
            (&["one", "two"][..], Some("item 3 differs")),
        ] {
            let mut score = DomainScore::new(&control);
            let captured = captured.iter().map(|label| Cell::text(*label)).collect();
            let report = judge_measure_names(
                ("saved", "W"),
                &control,
                members,
                captured,
                &on_page,
                &mut score,
            );
            assert!(control.query.is_none() && score.query.is_none());
            assert_eq!(
                report.outcome,
                if failure.is_none() {
                    GateOutcome::Pass
                } else {
                    GateOutcome::Fail
                }
            );
            if let Some(message) = failure {
                assert!(
                    report.notes.iter().any(|note| note.contains(message)),
                    "{:?}",
                    report.notes
                );
            }
        }
    }

    #[test]
    fn the_workbooks_domain_chooses_the_captured_list() {
        let f = filter(
            vec![value(NativeValue::Null), value(text("a")), value(text("b"))],
            vec![value(text("a"))],
        );
        let database = oracle_domain(
            &f,
            &control(ControlListing::Members, Some(ControlDomain::Database)),
        );
        assert_eq!(database.unwrap().len(), 3);
        let relevant = oracle_domain(
            &f,
            &control(ControlListing::Members, Some(ControlDomain::Relevant)),
        );
        assert_eq!(relevant.unwrap(), vec![Cell::text("a")]);
        // A defaulted domain is held to Tableau's default even where the plan lists relevant
        // values (the `default-domain-relevant` violation).
        let mut defaulted = control(ControlListing::Members, Some(ControlDomain::Relevant));
        defaulted.defaulted = true;
        assert_eq!(oracle_domain(&f, &defaulted).unwrap().len(), 3);
    }

    #[test]
    fn members_are_a_multiset_and_null_is_a_member() {
        let q = query(ScalarType::String);
        let rows = vec![
            vec![DaxValue::String("b".to_owned())],
            vec![DaxValue::Blank],
            vec![DaxValue::String("a".to_owned())],
        ];
        let (listed, value_type) =
            listed_domain(&q, ControlListing::Members, &["[member]"], &rows).unwrap();
        let captured = vec![Cell::Null, Cell::text("a"), Cell::text("b")];
        assert!(ascending(&captured));
        let pass = compare(
            "s",
            "W",
            FIELD,
            value_type,
            captured.clone(),
            listed.clone(),
        );
        assert_eq!(pass.outcome, GateOutcome::Pass);
        let missing = compare("s", "W", FIELD, value_type, captured, listed[..2].to_vec());
        assert_eq!(missing.outcome, GateOutcome::Fail);
    }

    #[test]
    fn a_range_is_its_lowest_and_highest_value() {
        let mut q = query(ScalarType::Real);
        q.plan.result[0].source = ResultSource::Measure {
            name: "member".to_owned(),
        };
        let rows = vec![
            vec![DaxValue::Double(3.5)],
            vec![DaxValue::Blank],
            vec![DaxValue::Double(-1.0)],
            vec![DaxValue::Double(2.0)],
        ];
        let (listed, value_type) =
            listed_domain(&q, ControlListing::Range, &["[member]"], &rows).unwrap();
        assert_eq!(listed, vec![Cell::real(-1.0), Cell::real(3.5)]);
        let pass = compare(
            "s",
            "W",
            FIELD,
            value_type,
            vec![Cell::real(-1.0), Cell::real(3.5)],
            listed,
        );
        assert_eq!(pass.outcome, GateOutcome::Pass);
        assert!(!ascending(&[Cell::text("b"), Cell::text("a")]));
    }

    #[test]
    fn a_slider_over_relevant_members_is_not_judged() {
        let report = || {
            compare(
                "s",
                "W",
                FIELD,
                ValueType::Text,
                vec![Cell::text("a")],
                vec![Cell::text("a")],
            )
        };
        let slider = |domain, defaulted| ControlPlan {
            slider: true,
            defaulted,
            ..control(ControlListing::Members, Some(domain))
        };

        let mut held = report();
        assert!(hold_relevant_slider(
            &slider(ControlDomain::Relevant, false),
            &mut held
        ));
        assert_eq!(held.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            held.not_evaluable.as_ref().map(|n| n.reason),
            Some(NotEvaluableReason::RelevantSliderUnmeasured)
        );
        assert!(held.notes.iter().any(|n| n.ends_with("would be pass")));

        for judged in [
            slider(ControlDomain::Relevant, true),
            slider(ControlDomain::Database, false),
            control(ControlListing::Members, Some(ControlDomain::Relevant)),
        ] {
            let mut kept = report();
            assert!(!hold_relevant_slider(&judged, &mut kept));
            assert_eq!(kept.outcome, GateOutcome::Pass);
            assert!(kept.not_evaluable.is_none());
        }
    }
    const LIST: &str = "[none:A:nk]";
    const SLIDER: &str = "[none:B:ok]";

    /// A worksheet's page as the layout plans it: the root, the view, a right column and its
    /// filter cards from the top, each `(field, mode)`.
    fn page(cards: &[(&str, Option<&str>)]) -> DashboardPlan {
        use rfm_ir::layout::{
            Decoration, GeometrySource, PageKind, PixelSize, Rect, SizeBasis, ZonePlan,
            ZoneVisibility,
        };
        use rfm_ir::workbook::{FieldRef, SizingMode, dashboard::Sizing};
        let id = NodeId::parse("ws:W").unwrap();
        let zone = |index: usize, kind: ZoneKind, outer: Rect, content| ZonePlan {
            id: id.child(rfm_ir::workbook::kind::ZONE, &(index + 1).to_string()),
            zone_id: Some(i64::try_from(index + 1).unwrap()),
            parent: None,
            kind,
            content,
            outer,
            inner: outer,
            decoration: Decoration::default(),
            floating: false,
            z: u32::try_from(index).unwrap(),
            visibility: ZoneVisibility {
                initially_visible: true,
                toggled_by: Vec::new(),
                hidden: false,
            },
            geometry: GeometrySource::Solved,
            title: None,
            caption: None,
        };
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let mut zones = vec![
            zone(0, ZoneKind::TiledContainer, rect(0, 0, 600, 400), None),
            zone(1, ZoneKind::Worksheet, rect(0, 0, 500, 400), None),
            zone(2, ZoneKind::VerticalContainer, rect(500, 0, 100, 400), None),
        ];
        for (i, (field, mode)) in cards.iter().enumerate() {
            let content = ZoneContent::Field {
                reference: FieldRef::new(Some("ds"), field),
                field: None,
                worksheet: Some(id.clone()),
                mode: mode.map(str::to_owned),
            };
            let y = i64::try_from(i).unwrap() * 60;
            zones.push(zone(
                zones.len(),
                ZoneKind::FilterControl,
                rect(500, y, 100, 60),
                Some(content),
            ));
        }
        DashboardPlan {
            id: id.clone(),
            page: PageKind::Worksheet,
            name: "W".to_owned(),
            sizing: Sizing {
                mode: SizingMode::Automatic,
                explicit: false,
                min_width: None,
                min_height: None,
                max_width: None,
                max_height: None,
                preset_index: None,
            },
            size: PixelSize {
                width: 600,
                height: 400,
            },
            size_basis: SizeBasis::Default,
            device_layouts: Vec::new(),
            zones,
        }
    }

    /// The evidence of the page: Tableau numbers its own zones (a list at zone 6, a slider at
    /// zone 7 below it), with `slider` the slider control's fields beyond its zone.
    fn sheet(slider: serde_json::Value) -> SheetEvidence {
        let mut control = serde_json::json!({
            "zone": 7, "kind": "filter", "mode": "slider", "membersComplete": true,
            "domain": [
                {"value": 1, "selected": false},
                {"value": 2, "selected": false},
                {"value": 3, "selected": true}
            ],
            "allStop": true
        });
        if let (Some(c), Some(extra)) = (control.as_object_mut(), slider.as_object()) {
            for (k, v) in extra {
                c.insert(k.clone(), v.clone());
            }
        }
        let rect = |x: f64, y: f64, w: f64, h: f64| serde_json::json!({"x": x, "y": y, "width": w, "height": h});
        serde_json::from_value(serde_json::json!({
            "name": "W",
            "sheetType": "worksheet",
            "zones": [
                {"id": 1, "kind": "layout-basic", "rect": rect(0.0, 0.0, 600.0, 400.0)},
                {"id": 2, "kind": "viz", "rect": rect(0.0, 0.0, 500.0, 400.0)},
                {"id": 3, "kind": "layout-flow", "rect": rect(500.0, 0.0, 100.0, 400.0)},
                {"id": 6, "kind": "filter", "rect": rect(500.0, 0.0, 100.0, 60.0)},
                {"id": 7, "kind": "filter", "rect": rect(500.0, 60.0, 100.0, 70.0)}
            ],
            "controls": {"status": "captured", "value": [
                {
                    "zone": 6, "kind": "filter", "mode": "list", "membersComplete": true,
                    "domain": [
                        {"value": null, "selected": true},
                        {"value": "a", "selected": true}
                    ]
                },
                control
            ]}
        }))
        .unwrap()
    }

    #[test]
    fn a_control_is_paired_with_its_pages_control_by_side_and_order() {
        let p = page(&[(LIST, None), (SLIDER, Some("slider"))]);
        let s = sheet(serde_json::json!({}));
        assert_eq!(
            on_page(&p, &s, SLIDER),
            OnPage::Shown(Shown {
                zone: 7,
                values: vec![Cell::Integer(1), Cell::Integer(2), Cell::Integer(3)],
                stops: Some(4),
            })
        );
        assert_eq!(
            on_page(&p, &s, LIST),
            OnPage::Shown(Shown {
                zone: 6,
                values: vec![Cell::Null, Cell::text("a")],
                stops: None,
            })
        );
        // A drop-down, a field with no card and stops that do not add up are not read.
        let dropdown = page(&[(LIST, Some("checkdropdown")), (SLIDER, Some("slider"))]);
        assert!(matches!(on_page(&dropdown, &s, LIST), OnPage::Absent(_)));
        assert!(matches!(on_page(&p, &s, "[none:C:nk]"), OnPage::Absent(_)));
        let unsure = sheet(serde_json::json!({"allStop": null}));
        assert!(matches!(on_page(&p, &unsure, SLIDER), OnPage::Absent(_)));
    }

    #[test]
    fn a_pairing_that_names_no_one_control_is_ambiguous() {
        let s = sheet(serde_json::json!({}));
        let twice = page(&[(SLIDER, Some("slider")), (SLIDER, Some("slider"))]);
        assert!(matches!(on_page(&twice, &s, SLIDER), OnPage::Ambiguous(_)));
        // The card is a slider; the control in its place is a list.
        let listed = sheet(serde_json::json!({"mode": "list", "allStop": null}));
        let p = page(&[(LIST, None), (SLIDER, Some("slider"))]);
        assert!(matches!(on_page(&p, &listed, SLIDER), OnPage::Ambiguous(_)));

        let mut report = compare(
            "s",
            "W",
            FIELD,
            ValueType::Integer,
            vec![Cell::Integer(1)],
            vec![Cell::Integer(1)],
        );
        hold_ambiguous("two cards", &mut report);
        assert_eq!(
            report.not_evaluable.as_ref().map(|n| n.reason),
            Some(NotEvaluableReason::ControlPairingAmbiguous)
        );
    }

    #[test]
    fn a_relevant_slider_is_judged_by_what_its_page_shows() {
        // The plan lists two of the three stops the page shows: rule (a) fails it.
        let OnPage::Shown(shown) = on_page(
            &page(&[(LIST, None), (SLIDER, Some("slider"))]),
            &sheet(serde_json::json!({})),
            SLIDER,
        ) else {
            panic!("the slider is shown");
        };
        let mut report = compare(
            "s",
            "W",
            FIELD,
            ValueType::Integer,
            shown.values.clone(),
            vec![Cell::Integer(1), Cell::Integer(2)],
        );
        note_basis(Basis::Shown, Some(&shown), &mut report);
        assert_eq!(report.outcome, GateOutcome::Fail);
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.starts_with("rule a") && n.ends_with("(zone 7: 3 members, 4 stops)"))
        );
    }

    #[test]
    fn a_control_scored_without_domains_is_judged_by_its_page_from_the_saved_answer() {
        // The capture held no domains, so the first score asked for them; the answer was saved.
        let list = control(ControlListing::Members, Some(ControlDomain::Relevant));
        let mut score = DomainScore::new(&list);
        score.without_domains(&OnPage::Absent("no page yet".to_owned()), &list);
        assert!(score.uncaptured);
        let rows: Vec<Vec<DaxValue>> = (1..=3).map(|i| vec![DaxValue::Int64(i)]).collect();
        // The page arrives and shows the control with the three members the answer lists.
        let on_page = on_page(
            &page(&[(LIST, None), (SLIDER, Some("slider"))]),
            &sheet(serde_json::json!({})),
            SLIDER,
        );
        let OnPage::Shown(shown) = &on_page else {
            panic!("the slider is shown");
        };
        let report = judge(
            ("s", "W"),
            (&list, &query(ScalarType::Integer)),
            (&["[member]"], &rows),
            shown.values.clone(),
            &on_page,
            true,
            &mut score,
        )
        .unwrap();
        assert_eq!(report.outcome, GateOutcome::Pass);
        assert_eq!(score.basis, Some(Basis::Shown));
        assert_eq!(score.outcome, Some(GateOutcome::Pass));
        assert_eq!((score.listed, score.captured), (Some(3), Some(3)));
        assert!(!score.uncaptured && score.error.is_none());
        // An answer not of the query's columns is an error, not a judgement.
        let mut score = DomainScore::new(&list);
        assert!(
            judge(
                ("s", "W"),
                (&list, &query(ScalarType::Integer)),
                (&["[other]"], &rows),
                shown.values.clone(),
                &on_page,
                true,
                &mut score,
            )
            .is_err()
        );
    }

    #[test]
    fn a_control_without_captured_domains_asks_for_them_only_where_they_would_judge_it() {
        let absent = OnPage::Absent("no page".to_owned());
        let list = control(ControlListing::Members, Some(ControlDomain::Relevant));
        let mut score = DomainScore::new(&list);
        assert!(
            score
                .without_domains(&absent, &list)
                .is_some_and(|e| e.contains("--no-domains"))
        );
        assert!(score.uncaptured);
        assert_eq!(score.outcome, None);

        // A relevant slider is not evaluable with or without its domains (rule (b)), and an
        // unpaired control for its own cause: a recapture would not judge either.
        let mut slider = list.clone();
        slider.slider = true;
        let mut score = DomainScore::new(&slider);
        assert_eq!(score.without_domains(&absent, &slider), None);
        assert!(!score.uncaptured);
        assert_eq!(score.basis, Some(Basis::RelevantSlider));
        assert_eq!(score.outcome, Some(GateOutcome::NotEvaluable));
        assert_eq!(
            score.not_evaluable,
            Some(NotEvaluableReason::RelevantSliderUnmeasured)
        );
        let mut score = DomainScore::new(&list);
        assert_eq!(
            score.without_domains(&OnPage::Ambiguous("two cards".to_owned()), &list),
            None
        );
        assert!(!score.uncaptured);
        assert_eq!(
            score.not_evaluable,
            Some(NotEvaluableReason::ControlPairingAmbiguous)
        );
    }

    #[test]
    fn a_control_whose_worksheet_has_no_captured_filters_is_not_evaluable_for_that() {
        let absent = OnPage::Absent("no page".to_owned());
        let list = control(ControlListing::Members, Some(ControlDomain::Relevant));
        let mut score = DomainScore::new(&list);
        score.without_filters(&absent, &list);
        assert!(!score.uncaptured);
        assert_eq!(score.outcome, Some(GateOutcome::NotEvaluable));
        assert_eq!(
            score.not_evaluable,
            Some(NotEvaluableReason::FiltersNotCaptured)
        );
        // A relevant slider keeps its own cause: a capture of its filters would not judge it.
        let mut slider = list.clone();
        slider.slider = true;
        let mut score = DomainScore::new(&slider);
        score.without_filters(&absent, &slider);
        assert_eq!(
            score.not_evaluable,
            Some(NotEvaluableReason::RelevantSliderUnmeasured)
        );
    }
}
