//! Requests: a dashboard's statements sent together, as one request of several `EVALUATE`
//! statements, through `executeDaxQueries` ([`super::MigrateOptions::requests`]).
//!
//! Each request of the plan ([`rfm_ir::plan::RequestPlan`]) is combined from the statements
//! the scenario issues ([`rfm_plan::requests::combine`]), sent once cold and then warm, and its
//! answer split by statement ([`rfm_fabric::dax_requests::split`]). Each statement's rows are
//! then compared with its own query's rows (request conformance: the request must give every
//! statement exactly its own rows), and each worksheet's G1 is evaluated again from them. The
//! same statements, each sent alone with [`IN_FLIGHT`] in flight, are timed in the same rounds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rfm_fabric::dax::{DaxError, DaxQuery, DaxValue, RequestRecord};
use rfm_fabric::dax_requests::{ExecuteDaxQueriesTransport, StatementOutcome};
use rfm_ir::NodeId;
use rfm_ir::gates::GateOutcome;
use rfm_ir::oracle::{EvidenceCapture, OracleCapture};
use rfm_ir::plan::{FusedMember, FusedQuery, QueryPlan, RequestIssuer, RuntimeGuard, TotalKind};
use serde::Serialize;

use super::{
    Planned, QueryTimings, Run, SheetFailure, SheetScore, read_json, unique_slug, write_json,
    write_text,
};
use crate::fusion::{self, FusedScore};
use crate::{candidate, reuse};

/// How many statements are in flight at once when they are sent one per request: the bound
/// of the app's data layer (`docs/performance.md`).
pub const IN_FLIGHT: usize = 3;

/// One request of a scenario.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RequestScore {
    /// The request's name (`request-1`, …).
    pub name: String,
    /// Per statement it issued in the scenario, in order.
    pub statements: Vec<StatementScore>,
    /// The request's timings, and the same statements' sent one per request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timings: Option<RequestTimings>,
    /// Why the request could not be combined or sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RequestScore {
    /// Sent, and every statement passed.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.statements.iter().all(StatementScore::passed)
    }
}

/// Client-measured times of a request, and of its statements sent alone.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RequestTimings {
    /// The request: the cold run, then the warm runs. A run's wait for the process's quota
    /// (`rfm_fabric::quota`) is not part of its time.
    pub request: QueryTimings,
    /// The same statements, one per request, [`IN_FLIGHT`] in flight: the time until the last
    /// answered, per round, each round right after the request's run. A round's waits for the
    /// quota overlap its requests, so they are in its time: a round that waited is listed in
    /// `separateQuotaWaitedRuns`, and is not a timing.
    pub separate: QueryTimings,
    /// The rounds (0 is the first) of `separate` in which a statement waited for the quota.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub separate_quota_waited_runs: Vec<usize>,
    /// How many statements were in flight when sent alone.
    pub in_flight: usize,
    /// A statement sent alone that failed, in any round.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub separate_error: Option<String>,
}

/// What a statement of a request came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StatementState {
    /// Its complete result came back.
    Answered,
    /// Its own error came back.
    Failed,
    /// An error before it ended the answer: the app issues it again on its own.
    NotReached,
}

/// One statement of a request.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StatementScore {
    /// The fused query's name, or the worksheet's.
    pub source: String,
    /// Whether it is a fused query.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fused: bool,
    /// What came back for it.
    pub state: StatementState,
    /// Its rows in the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// Per worksheet it answers (its members, for a fused query), in order.
    pub sheets: Vec<RequestSheetScore>,
    /// Its error when it is not a guard's refusal, or why it could not be scored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl StatementScore {
    /// Every worksheet passed; a statement not reached passes (the app issues it again alone,
    /// which is its own query); a failed one passes when its own query refused alike.
    #[must_use]
    pub fn passed(&self) -> bool {
        match self.state {
            StatementState::NotReached => true,
            StatementState::Failed | StatementState::Answered => {
                self.error.is_none() && self.sheets.iter().all(RequestSheetScore::passed)
            }
        }
    }
}

/// One worksheet answered by a statement of a request.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct RequestSheetScore {
    /// The worksheet.
    pub name: String,
    /// Its rows from the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// Whether its rows from the request are its own query's rows (G1's comparison, with the
    /// own result as the oracle), or, for a statement that failed, whether its own query
    /// refused alike. Absent when its own query gave nothing to compare.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conformance: Option<GateOutcome>,
    /// G1 against Tableau from its rows from the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub g1: Option<GateOutcome>,
    /// G1 from its own query, for comparison.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_g1: Option<GateOutcome>,
    /// Why it could not be compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RequestSheetScore {
    /// Conforms when compared, and does not lose a G1 pass (a refusal its own query shares
    /// loses none).
    #[must_use]
    pub fn passed(&self) -> bool {
        let refused_alike = self.g1.is_none() && self.conformance == Some(GateOutcome::Pass);
        self.error.is_none()
            && self.conformance != Some(GateOutcome::Fail)
            && (self.own_g1 != Some(GateOutcome::Pass)
                || self.g1 == Some(GateOutcome::Pass)
                || refused_alike)
    }
}

/// A worksheet a statement answers: its own query, name, slug and own score; for a total, the
/// total's query, slug and whether it ran alone.
struct Sheet<'a> {
    query: QueryPlan,
    name: String,
    slug: String,
    score: &'a SheetScore,
    /// Whether its own query gave a result this run.
    own_ran: bool,
}

/// A statement of a request in a scenario.
struct Statement<'a> {
    dax: DaxQuery,
    guards: Vec<RuntimeGuard>,
    kind: Kind<'a>,
}

enum Kind<'a> {
    Worksheet(Sheet<'a>),
    /// A total of a worksheet: compared with its own query, never with Tableau.
    Total(Sheet<'a>),
    Fused {
        fused: FusedQuery,
        members: Vec<(FusedMember, Sheet<'a>)>,
        /// The error of the fused query sent alone, when it failed.
        own_error: Option<String>,
    },
}

impl Statement<'_> {
    fn source(&self) -> String {
        match &self.kind {
            Kind::Worksheet(sheet) | Kind::Total(sheet) => sheet.name.clone(),
            Kind::Fused { fused, .. } => fused.name.clone(),
        }
    }
}

impl Run<'_> {
    /// Sends each request of `planned` with the statements the scenario issues for its chosen
    /// worksheets, and scores each statement against its own query and Tableau. The worksheets'
    /// and fused queries' own results are this scenario's (`worksheets`, `fused`).
    pub(super) fn query_requests(
        &mut self,
        transport: &ExecuteDaxQueriesTransport,
        capture: &OracleCapture,
        planned: &Planned,
        worksheets: &[SheetScore],
        fused: &[FusedScore],
    ) -> Vec<RequestScore> {
        let mut slugs = BTreeMap::new();
        let mut used = BTreeSet::new();
        for sheet in &planned.plan.worksheets {
            slugs.insert(sheet.worksheet.clone(), unique_slug(&sheet.name, &mut used));
        }
        let templates = self.options.templates.is_some();
        let deviation = self.options.deviation;
        let sheet = |id: &NodeId| -> Option<Sheet<'_>> {
            let plan = planned
                .plan
                .worksheets
                .iter()
                .find(|w| &w.worksheet == id)?;
            let score = worksheets.iter().find(|s| s.name == plan.name)?;
            let query = if templates {
                match planned.rendered.get(&plan.name) {
                    Some(Ok(super::TemplateAnswer::Query((_, query)))) => query.as_ref().clone(),
                    _ => return None,
                }
            } else {
                plan.query.clone()?
            };
            Some(Sheet {
                query,
                name: plan.name.clone(),
                slug: slugs.get(id)?.clone(),
                score,
                own_ran: score.rows.is_some(),
            })
        };
        // A total's statement: run alone only without templates (query_scenario).
        let total_statement = |id: &NodeId, kind: TotalKind| -> Option<Statement<'_>> {
            if templates {
                return None;
            }
            let plan = planned
                .plan
                .worksheets
                .iter()
                .find(|w| &w.worksheet == id)?;
            let score = worksheets.iter().find(|s| s.name == plan.name)?;
            let query = plan.totals.iter().find(|t| t.kind == kind)?.query.clone()?;
            let dax = candidate::dax_query(&query, deviation).ok()?;
            Some(Statement {
                guards: rfm_plan::dax::runtime_guards(&query),
                dax,
                kind: Kind::Total(Sheet {
                    query,
                    name: format!("{} total-{}", plan.name, kind.as_str()),
                    slug: format!("{}.total-{}", slugs.get(id)?, kind.as_str()),
                    score,
                    own_ran: score
                        .totals
                        .iter()
                        .any(|t| t.kind == kind && t.rows.is_some()),
                }),
            })
        };
        let own_dax = |query: &QueryPlan, name: &str| -> Option<DaxQuery> {
            if templates {
                match planned.rendered.get(name) {
                    Some(Ok(super::TemplateAnswer::Query((text, _)))) => {
                        Some(candidate::dax_query_text(query, text.clone()))
                    }
                    _ => None,
                }
            } else {
                candidate::dax_query(query, deviation).ok()
            }
        };
        let worksheet_statement = |id: &NodeId| -> Option<Statement<'_>> {
            let sheet = sheet(id)?;
            let dax = own_dax(&sheet.query, &sheet.name)?;
            Some(Statement {
                guards: rfm_plan::dax::runtime_guards(&sheet.query),
                dax,
                kind: Kind::Worksheet(sheet),
            })
        };
        let mut out = Vec::new();
        for request in planned.requests.iter().flat_map(|d| &d.requests) {
            let mut statements: Vec<Statement<'_>> = Vec::new();
            for issuer in &request.issuers {
                match issuer {
                    RequestIssuer::Worksheet { worksheet, .. } => {
                        statements.extend(worksheet_statement(worksheet));
                    }
                    RequestIssuer::Total { worksheet, total } => {
                        statements.extend(total_statement(worksheet, *total));
                    }
                    RequestIssuer::Fused { fused: name, .. } => {
                        // The group's query in the scenario, or `Some(None)` when it is unfused.
                        let rendered = if templates {
                            match planned.rendered_fused.iter().find(|(n, _)| n == name) {
                                Some((_, Ok(Some((text, query))))) => Some(Some((
                                    candidate::dax_query_text(&query.query, text.clone()),
                                    query.clone(),
                                ))),
                                Some((_, Ok(None))) => Some(None),
                                _ => None,
                            }
                        } else {
                            planned
                                .plan
                                .fused
                                .iter()
                                .find(|f| &f.name == name)
                                .and_then(|f| {
                                    candidate::dax_query(&f.query, deviation)
                                        .ok()
                                        .map(|d| Some((d, f.clone())))
                                })
                        };
                        match rendered {
                            Some(Some((dax, query))) => {
                                let members: Vec<(FusedMember, Sheet<'_>)> = query
                                    .members
                                    .iter()
                                    .filter_map(|m| Some((m.clone(), sheet(&m.worksheet)?)))
                                    .collect();
                                if members.is_empty() {
                                    continue;
                                }
                                let own_error = fused
                                    .iter()
                                    .find(|s| &s.name == name)
                                    .and_then(|s| s.error.clone());
                                statements.push(Statement {
                                    guards: rfm_plan::dax::runtime_guards(&query.query),
                                    dax,
                                    kind: Kind::Fused {
                                        fused: query,
                                        members,
                                        own_error,
                                    },
                                });
                            }
                            Some(None) => {
                                let group = planned.request_groups.iter().find(|f| &f.name == name);
                                for m in group.iter().flat_map(|g| &g.members) {
                                    statements.extend(worksheet_statement(&m.worksheet));
                                }
                            }
                            None => {}
                        }
                    }
                }
            }
            if statements.is_empty() {
                continue;
            }
            out.push(self.query_request(transport, capture, planned, &request.name, &statements));
        }
        out
    }

    fn query_request(
        &mut self,
        transport: &ExecuteDaxQueriesTransport,
        capture: &OracleCapture,
        planned: &Planned,
        name: &str,
        statements: &[Statement<'_>],
    ) -> RequestScore {
        let mut score = RequestScore {
            name: name.to_owned(),
            statements: Vec::new(),
            timings: None,
            error: None,
        };
        let texts: Vec<&str> = statements.iter().map(|s| s.dax.text.as_str()).collect();
        let combined = match rfm_plan::requests::combine(&texts) {
            Ok(c) => c,
            Err(e) => {
                score.error = Some(format!("the statements do not combine: {e}"));
                return score;
            }
        };
        let dir = planned.dir.join("requests").join(name);
        let path = planned
            .dir
            .join("queries")
            .join("requests")
            .join(format!("{name}.dax"));
        if let Err(e) = write_text(&path, &combined.text) {
            score.error = Some(e.to_string());
            return score;
        }
        let what = format!("request {name}: {} statements", statements.len());
        if self.several_scenarios {
            self.say(&format!("{what} ({})", planned.scenario));
        } else {
            self.say(&what);
        }
        let queries: Vec<DaxQuery> = statements.iter().map(|s| s.dax.clone()).collect();
        let (mut request_ms, mut separate_ms) = (Vec::new(), Vec::new());
        let (mut request_records, mut separate_records) = (Vec::new(), Vec::new());
        let mut separate_quota_waited_runs = Vec::new();
        let mut outcomes = None;
        let mut separate_error = None;
        for run in 0..=self.options.warm_runs {
            let started = Instant::now();
            match transport.execute_statements(&combined.text, &queries, &combined.first_lines) {
                Ok((o, record)) => {
                    outcomes = Some(o);
                    request_ms.push(millis(started).saturating_sub(record.quota_wait_ms));
                    request_records.push(record);
                }
                Err(e) => {
                    score.error = Some(e.redacted(&self.redactor).to_string());
                    return score;
                }
            }
            let started = Instant::now();
            let (error, records) = separately(transport, &texts);
            if let Some(e) = error {
                separate_error.get_or_insert(e.redacted(&self.redactor).to_string());
            }
            separate_ms.push(millis(started));
            if records.iter().any(|r| r.quota_wait_ms > 0) {
                separate_quota_waited_runs.push(run);
            }
            separate_records.push(records);
        }
        let request = QueryTimings::from_runs(&request_ms, &request_records);
        // A round is throttled when any of its requests was; its refusals are its retries.
        let rounds: Vec<RequestRecord> = separate_records
            .iter()
            .map(|records| {
                let mut round = RequestRecord::default();
                for r in records {
                    round.retries.extend(r.retries.iter().cloned());
                    round.quota_wait_ms = round.quota_wait_ms.saturating_add(r.quota_wait_ms);
                }
                round
            })
            .collect();
        let separate = QueryTimings::from_runs(&separate_ms, &rounds);
        if let Some(throttling) = &mut self.throttling {
            throttling.add(&request);
            throttling.add(&separate);
            for record in request_records
                .iter()
                .chain(separate_records.iter().flatten())
            {
                throttling.note(record);
            }
        }
        score.timings = Some(RequestTimings {
            request,
            separate,
            separate_quota_waited_runs,
            in_flight: IN_FLIGHT,
            separate_error,
        });
        let Some(outcomes) = outcomes else {
            score.error = Some("the request was not sent".to_owned());
            return score;
        };
        for (i, (statement, outcome)) in statements.iter().zip(outcomes).enumerate() {
            let label = format!("{}-{}", i + 1, statement.source());
            score
                .statements
                .push(self.score_statement(capture, planned, &dir, &label, statement, outcome));
        }
        score.error = unowned(score.statements.iter().map(|s| s.state));
        score
    }

    fn score_statement(
        &self,
        capture: &OracleCapture,
        planned: &Planned,
        dir: &Path,
        label: &str,
        statement: &Statement<'_>,
        outcome: StatementOutcome,
    ) -> StatementScore {
        let mut score = StatementScore {
            source: statement.source(),
            fused: matches!(statement.kind, Kind::Fused { .. }),
            state: StatementState::Answered,
            rows: None,
            sheets: Vec::new(),
            error: None,
        };
        let sheets: Vec<(&Sheet<'_>, Option<&FusedMember>)> = match &statement.kind {
            Kind::Worksheet(sheet) | Kind::Total(sheet) => vec![(sheet, None)],
            Kind::Fused { members, .. } => members.iter().map(|(m, s)| (s, Some(m))).collect(),
        };
        let result = match outcome {
            StatementOutcome::Answered(result) => result,
            StatementOutcome::NotReached => {
                score.state = StatementState::NotReached;
                return score;
            }
            StatementOutcome::Failed(error) => {
                score.state = StatementState::Failed;
                let error = error.redacted(&self.redactor).to_string();
                let refused = SheetFailure::refusal(&statement.guards, &error);
                let message = match &refused {
                    Some(SheetFailure::Refused { message, .. }) => Some(message.as_str()),
                    _ => None,
                };
                // A refusal agrees when the statement's own query refused alike.
                let alike = |sheet: &Sheet<'_>| match (&statement.kind, message) {
                    (Kind::Worksheet(_) | Kind::Total(_), Some(m)) => {
                        matches!(
                            &sheet.score.failure,
                            Some(SheetFailure::Refused { message, .. }) if message == m
                        ) || sheet.score.held.iter().any(|h| h.message == m)
                    }
                    (Kind::Fused { own_error, .. }, Some(m)) => {
                        own_error.as_ref().is_some_and(|e| e.contains(m))
                    }
                    (_, None) => false,
                };
                for (sheet, _) in sheets {
                    score.sheets.push(RequestSheetScore {
                        name: sheet.name.clone(),
                        rows: None,
                        conformance: Some(if alike(sheet) {
                            GateOutcome::Pass
                        } else {
                            GateOutcome::Fail
                        }),
                        g1: None,
                        own_g1: sheet.score.g1,
                        error: None,
                    });
                }
                if refused.is_none() {
                    score.error = Some(error);
                }
                return score;
            }
            _ => {
                score.error = Some("an outcome this run does not know".to_owned());
                return score;
            }
        };
        score.rows = Some(result.rows.len());
        if let Err(e) = write_json(&dir.join(format!("{label}.json")), &result) {
            score.error = Some(e.to_string());
            return score;
        }
        let names: Vec<String> = result.columns.iter().map(|c| c.name.clone()).collect();
        for (sheet, member) in sheets {
            let mut s = RequestSheetScore {
                name: sheet.name.clone(),
                rows: None,
                conformance: None,
                g1: None,
                own_g1: match statement.kind {
                    Kind::Total(_) => None,
                    _ => sheet.score.g1,
                },
                error: None,
            };
            let gated = !matches!(statement.kind, Kind::Total(_));
            let fused = match (&statement.kind, member) {
                (Kind::Fused { fused, .. }, Some(member)) => Some((fused, member)),
                _ => None,
            };
            if let Err(e) = score_sheet(
                (capture, self.hover_evidence()),
                planned,
                dir,
                (fused, gated),
                sheet,
                (&names, &result.rows),
                &mut s,
            ) {
                s.error = Some(e);
            }
            score.sheets.push(s);
        }
        score
    }
}

/// A worksheet's rows from a statement (projected on it, for a fused query's member),
/// compared with its own query's rows and, when gated, with Tableau.
fn score_sheet(
    capture: (&OracleCapture, Option<&EvidenceCapture>),
    planned: &Planned,
    dir: &Path,
    (fused, gated): (Option<(&FusedQuery, &FusedMember)>, bool),
    sheet: &Sheet<'_>,
    (names, rows): (&[String], &[Vec<DaxValue>]),
    score: &mut RequestSheetScore,
) -> Result<(), String> {
    let (names, rows) = match fused {
        Some((fused, member)) => fusion::project(fused, member, &sheet.query, names, rows)?,
        None => (names.to_vec(), rows.to_vec()),
    };
    score.rows = Some(rows.len());
    let own_path = planned
        .dir
        .join("results")
        .join(format!("{}.json", sheet.slug));
    let own = if sheet.own_ran {
        read_json::<serde_json::Value>(&own_path, "a query result")
            .map_err(|e| e.to_string())?
            .and_then(|saved| reuse::read_result(&saved))
    } else {
        None
    };
    if let Some(own) = own {
        let report = fusion::conformance(
            &planned.scenario,
            &sheet.name,
            &sheet.query,
            (&own.names, &own.rows),
            (&names, &rows),
        )?;
        write_json(
            &dir.join(format!("{}.conformance.json", sheet.slug)),
            &report,
        )
        .map_err(|e| e.to_string())?;
        score.conformance = Some(report.outcome);
    }
    if !gated {
        return Ok(());
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let candidate =
        candidate::candidate_from(&sheet.query, &names, &rows).map_err(|e| e.to_string())?;
    let (mut report, geo) = crate::geo::evaluate(
        capture,
        &planned.scenario,
        &sheet.name,
        &sheet.query,
        candidate,
    );
    planned.hold_undecided(&mut report);
    write_json(&dir.join(format!("{}.g1.json", sheet.slug)), &report).map_err(|e| e.to_string())?;
    if let Some(geo) = geo {
        write_json(&dir.join(format!("{}.g1.geo.json", sheet.slug)), &geo)
            .map_err(|e| e.to_string())?;
    }
    score.g1 = Some(report.outcome);
    Ok(())
}

/// Sends each text alone, [`IN_FLIGHT`] at a time, and waits for every answer; the first
/// error, if any, and how each answered request went.
fn separately(
    transport: &ExecuteDaxQueriesTransport,
    texts: &[&str],
) -> (Option<DaxError>, Vec<RequestRecord>) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..IN_FLIGHT.min(texts.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut first = None;
                    let mut records = Vec::new();
                    while let Some(text) = texts.get(next.fetch_add(1, Ordering::SeqCst)) {
                        match transport.recorded_streams(text) {
                            Ok((_, record)) => records.push(record),
                            Err(e) => {
                                first.get_or_insert(e);
                            }
                        }
                    }
                    (first, records)
                })
            })
            .collect();
        let mut first = None;
        let mut records = Vec::new();
        for worker in workers {
            let (error, answered) = worker.join().unwrap_or_else(|_| {
                (
                    Some(DaxError::Unexpected("a sending thread panicked".to_owned())),
                    Vec::new(),
                )
            });
            if let Some(e) = error {
                first.get_or_insert(e);
            }
            records.extend(answered);
        }
        (first, records)
    })
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// An error that no statement owns: a statement not reached with none failed. Each of the
/// request's statements answers or refuses alone, so the request itself is wrong.
fn unowned(states: impl Iterator<Item = StatementState>) -> Option<String> {
    let (mut all, mut not_reached, mut failed) = (0, 0, false);
    for state in states {
        all += 1;
        match state {
            StatementState::NotReached => not_reached += 1,
            StatementState::Failed => failed = true,
            StatementState::Answered => {}
        }
    }
    (not_reached > 0 && !failed).then(|| {
        format!("an error no statement owns ended the answer: {not_reached} of {all} statements not reached")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(conformance: Option<GateOutcome>, g1: Option<GateOutcome>) -> RequestSheetScore {
        RequestSheetScore {
            name: "s".to_owned(),
            rows: None,
            conformance,
            g1,
            own_g1: Some(GateOutcome::Pass),
            error: None,
        }
    }

    fn statement(state: StatementState, sheets: Vec<RequestSheetScore>) -> StatementScore {
        StatementScore {
            source: "s".to_owned(),
            fused: false,
            state,
            rows: None,
            sheets,
            error: None,
        }
    }

    #[test]
    fn a_statement_passes_when_its_rows_are_its_own_or_it_refused_as_its_own_query_did() {
        let pass = Some(GateOutcome::Pass);
        let fail = Some(GateOutcome::Fail);
        // Answered: its own rows and G1 kept.
        assert!(statement(StatementState::Answered, vec![sheet(pass, pass)]).passed());
        assert!(!statement(StatementState::Answered, vec![sheet(fail, pass)]).passed());
        assert!(!statement(StatementState::Answered, vec![sheet(pass, fail)]).passed());
        // Failed: passes only when its own query refused with the same guard.
        assert!(statement(StatementState::Failed, vec![sheet(pass, None)]).passed());
        assert!(!statement(StatementState::Failed, vec![sheet(fail, None)]).passed());
        let mut other = statement(StatementState::Failed, vec![sheet(fail, None)]);
        other.error = Some("syntax".to_owned());
        assert!(!other.passed());
        // Not reached: issued again alone, which is its own query.
        assert!(statement(StatementState::NotReached, Vec::new()).passed());
    }

    #[test]
    fn statements_not_reached_with_none_failed_fail_the_request() {
        use StatementState::{Answered, Failed, NotReached};
        assert!(unowned([Answered, Answered].into_iter()).is_none());
        assert!(unowned([Answered, Failed, NotReached].into_iter()).is_none());
        assert!(unowned([NotReached, NotReached].into_iter()).is_some());
        assert!(unowned([Answered, NotReached].into_iter()).is_some());
    }
}
