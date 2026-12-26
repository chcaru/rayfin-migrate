//! Bounded published-evidence bracket used by the opt-in comparison.
use std::{collections::VecDeque, time::Duration};

use rfm_fabric::{
    FabricClient, PowerBiClient,
    arrow::BoundedTable,
    attestation::{ItemKind, Target},
    dax_requests::{ExecuteDaxQueriesTransport, ReadTable, ReadTableFailure},
    http::{ReadFailure, ReadSession},
};
use rfm_powerbi::comparison::join::{
    AppRequest, CountPlan, Evidence, QueryBoundary, QueryFailure, Reply, ReportComparison,
    ResultColumn, Revision, Settings, TypedResult,
};

mod authority;
pub(super) mod diagnostics;
pub(super) mod rule;

#[cfg(test)]
#[allow(
    dead_code,
    reason = "Use only the bracket's part of the shared stand-in"
)]
#[path = "../../../fabric/src/testing.rs"]
pub(super) mod stand_in;

use super::{bounded::project, report::readiness::CheckedInput};
use authority::{CHANGE, NO_ROLES, Refresh, covers, epoch, newest, presentation};
use diagnostics::{Hold, Notes};

pub(super) struct Service<'a> {
    pub fabric: &'a FabricClient,
    pub pbi: &'a PowerBiClient,
    pub target: &'a Target,
    pub session: &'a ReadSession,
    #[cfg(test)]
    pub checkpoint: &'a dyn Fn(&str),
    #[cfg(test)]
    pub extra_reply: bool,
}

#[derive(Default)]
pub(super) struct Receipts {
    #[cfg(test)]
    pub bindings: Vec<String>,
    #[cfg(test)]
    pub pending: Pending,
    pub notes: Notes,
}

type Pending = Vec<(bool, (u64, u64))>;

impl Service<'_> {
    fn refresh(&self, notes: &Notes) -> Option<Refresh> {
        newest(notes.read(self.pbi.readiness_history(self.session, self.target))?)
    }

    fn check(
        &self,
        refresh: &Refresh,
        query: &ExecuteDaxQueriesTransport,
        pending: &mut Pending,
        notes: &Notes,
    ) -> Option<String> {
        if self.refresh(notes)? != *refresh {
            notes.keep(Hold::Changed);
            return None;
        }
        notes.read(self.pbi.readiness_report(self.session, self.target))?;
        let answer = query
            .readiness_table(self.session, CHANGE)
            .map_err(|why| {
                notes.query(&why);
                disposition(why, pending, self.session.traffic())
            })
            .ok()?;
        let value = epoch(refresh, answer.table)?;
        if self.session.clock().now() >= answer.deadline {
            notes.keep(Hold::Deadline);
            return None;
        }
        Some(value)
    }

    fn live(&self) -> bool {
        self.session.clock().now() < self.session.deadline()
    }

    fn compare(
        &self,
        input: CheckedInput<'_>,
        emit: &mut impl FnMut(&str),
    ) -> (ReportComparison, Receipts) {
        let (opened, evidence, observed) = input.parts();
        let notes = Notes::default();
        let [workspace, report, model] = self.target.ids();
        let mut settings = Settings {
            report_id: report,
            model_id: model,
            report_revision: "",
            model_revision: "",
            data_epoch: "",
            locale: "en-US",
            viewport: [1280, 720],
            security_context: NO_ROLES,
            revision: Revision::Mismatch,
            no_reduction: &[], // The pilot has no independent no-reduction evidence.
        };
        let held = |mut settings: Settings<'_>, _pending: Pending| {
            notes.keep(if self.live() {
                Hold::Unavailable
            } else {
                Hold::Deadline
            });
            settings.revision = Revision::Mismatch;
            (
                opened.compare(evidence, settings, &mut Inert),
                Receipts {
                    #[cfg(test)]
                    bindings: vec![],
                    #[cfg(test)]
                    pending: _pending,
                    notes: notes.clone(),
                },
            )
        };
        let transport = ExecuteDaxQueriesTransport::new(self.pbi.clone(), workspace, model);
        let mut pending = vec![];
        let mut begin = || {
            if !self.live() {
                return None;
            }
            for kind in [ItemKind::Report, ItemKind::SemanticModel] {
                notes.read(self.fabric.readiness_item(self.session, self.target, kind))?;
            }
            notes.read(self.pbi.readiness_report(self.session, self.target))?;
            notes.read(self.pbi.readiness_dataset(self.session, self.target))?;
            let refresh = self.refresh(&notes)?;
            let pair = self.definitions(opened, input.entry, &notes, false)?;
            let epoch = self.check(&refresh, &transport, &mut pending, &notes)?;
            if matches!(evidence, Evidence::Capture(_))
                && observed.and_then(|time| covers(&refresh, time)).is_none()
            {
                notes.keep(Hold::CaptureAge);
                return None;
            }
            self.live().then_some((refresh, pair, epoch))
        };
        let Some((refresh, pair, epoch)) = begin() else {
            return held(settings, pending);
        };
        settings.report_revision = &pair[0].digest;
        settings.model_revision = &pair[1].digest;
        settings.data_epoch = &epoch;
        settings.revision = Revision::Verified;
        if let Evidence::Capture(c) = evidence {
            settings.report_id = presentation(report, c.report_id());
            settings.model_id = presentation(model, c.model_id());
        }
        let mut boundary = Boundary {
            service: self,
            settings,
            refresh: &refresh,
            transport: &transport,
            url: self.pbi.dataset_url(workspace, model, "executeDaxQueries"),
            lost: false,
            replay: false,
            module: None,
            evidence,
            app_columns: vec![],
            buffered: VecDeque::new(),
            pending,
            notes: &notes,
        };
        // The join discovers eligible requests, but its provisional verdict never reaches the mapper.
        drop(opened.compare(evidence, settings, &mut boundary));
        if !boundary.lost {
            emit("Power BI comparison: checking closing evidence");
        }
        if boundary.lost
            || !self
                .definitions(opened, input.entry, &notes, true)
                .is_some_and(|closing| {
                    notes.unchanged(
                        closing
                            .iter()
                            .zip(&pair)
                            .all(|(a, b)| a.raw == b.raw && a.digest == b.digest),
                    )
                })
            || !self
                .check(&refresh, &transport, &mut boundary.pending, &notes)
                .is_some_and(|end| notes.unchanged(end == epoch))
            || notes
                .read(self.pbi.readiness_dataset(self.session, self.target))
                .is_none()
            || !self.live()
            || !self.session.counts().definitions_settled()
        {
            return held(settings, boundary.pending);
        }
        #[cfg(test)]
        let records = boundary
            .buffered
            .iter()
            .map(|(key, _)| key.clone())
            .collect();
        boundary.replay = true;
        boundary.module = None;
        #[cfg(test)]
        if self.extra_reply {
            boundary
                .buffered
                .push_back(("extra".into(), Err(QueryFailure::NotRun)));
        }
        let result = opened.compare(evidence, settings, &mut boundary);
        #[cfg(test)]
        (self.checkpoint)("settle");
        if boundary.lost || !boundary.buffered.is_empty() || !self.live() {
            return held(settings, boundary.pending);
        }
        (
            result,
            Receipts {
                #[cfg(test)]
                bindings: records,
                #[cfg(test)]
                pending: boundary.pending,
                notes: notes.clone(),
            },
        )
    }

    pub(super) fn compare_logged(
        &self,
        input: CheckedInput<'_>,
        mut emit: impl FnMut(&str),
    ) -> (ReportComparison, Receipts) {
        emit("Power BI comparison: checking published evidence");
        let (report, receipts) = self.compare(input, &mut emit);
        receipts.notes.lines(&self.session.counts(), emit);
        (report, receipts)
    }
}

type Answer = Result<BoundedTable, QueryFailure>;

enum Statement<'a> {
    Send(&'a str),
    Unsent(&'static str),
}

struct Boundary<'a> {
    service: &'a Service<'a>,
    settings: Settings<'a>,
    refresh: &'a Refresh,
    transport: &'a ExecuteDaxQueriesTransport,
    url: String,
    lost: bool,
    replay: bool,
    module: Option<[String; 3]>,
    evidence: Evidence<'a>,
    app_columns: Vec<ResultColumn>,
    buffered: VecDeque<(String, Answer)>,
    pending: Pending,
    notes: &'a Notes,
}

impl Boundary<'_> {
    fn lose(&mut self) -> Reply {
        self.lost = true;
        UNVERIFIED
    }

    fn request(
        &mut self,
        owner: [&str; 2],
        module: &str,
        kind: &str,
        statement: Statement<'_>,
        arguments: [(); 0],
    ) -> Reply {
        if self.lost || !self.service.live() {
            if !self.lost {
                self.notes.keep(Hold::Deadline);
            }
            return self.lose();
        }
        let (text, unsent) = match statement {
            Statement::Send(text) => (Some(text), ""),
            Statement::Unsent(why) => (None, why),
        };
        let Ok(binding) = serde_json::to_vec(&(
            owner,
            module,
            kind,
            "POST",
            &self.url,
            "PowerBi",
            self.service.target.ids(),
            self.settings.report_revision,
            self.settings.model_revision,
            self.settings.data_epoch,
            text,
            arguments,
            unsent,
        )) else {
            return self.lose();
        };
        let key = rfm_run::util::sha256(&binding);
        let result = if self.replay {
            let Some((sent, answer)) = self.buffered.pop_front() else {
                return self.lose();
            };
            if key != sent {
                return self.lose();
            }
            typed(&answer, kind)
        } else {
            let clock = self.service.session.clock();
            let cutoff = self
                .service
                .session
                .deadline()
                .min(clock.now() + Duration::from_secs(30));
            let (mut answer, deadline) = match text {
                Some(text) => match self.transport.readiness_table_checked(
                    self.service.session,
                    text,
                    |request| request.matches_arrow_query(&self.url, text),
                ) {
                    Ok(ReadTable { table, deadline }) => (Ok(table), deadline),
                    Err(ReadTableFailure::Read(ReadFailure::Binding)) => return self.lose(),
                    Err(error) => {
                        self.notes.query(&error);
                        (
                            Err(disposition(
                                error,
                                &mut self.pending,
                                self.service.session.traffic(),
                            )),
                            cutoff,
                        )
                    }
                },
                None => (Err(QueryFailure::NotRun), cutoff),
            };
            let mut result = typed(&answer, kind);
            #[cfg(test)]
            (self.service.checkpoint)(kind);
            if clock.now() >= deadline {
                self.notes.keep(Hold::Deadline);
                answer = Err(QueryFailure::Incomplete);
                result = Err(QueryFailure::Incomplete);
            }
            if !self.service.live()
                || !self
                    .service
                    .check(self.refresh, self.transport, &mut self.pending, self.notes)
                    .is_some_and(|end| self.notes.unchanged(end == self.settings.data_epoch))
            {
                return self.lose();
            }
            self.buffered.push_back((key, answer));
            result
        };
        if !self.service.live() {
            return self.lose();
        }
        Reply {
            revision: Revision::Verified,
            result,
        }
    }
}

fn disposition(
    error: ReadTableFailure,
    _pending: &mut Pending,
    _traffic: (u64, u64),
) -> QueryFailure {
    #[cfg(test)]
    if let ReadTableFailure::Read(ReadFailure::PendingQuota { already_sent, .. }) = &error {
        _pending.push((*already_sent, _traffic));
    }
    match error {
        ReadTableFailure::Refused => QueryFailure::Refused,
        ReadTableFailure::Read(
            ReadFailure::NotRun
            | ReadFailure::PendingQuota {
                already_sent: false,
                ..
            },
        ) => QueryFailure::NotRun,
        _ => QueryFailure::Incomplete,
    }
}

#[test]
fn pending_quota_receipt_keeps_send_state_and_traffic_not_the_path() {
    let mut pending = vec![];
    for (already_sent, expected) in [
        (false, QueryFailure::NotRun),
        (true, QueryFailure::Incomplete),
    ] {
        let failure = ReadFailure::PendingQuota {
            path: "private-marker".into(),
            already_sent,
        };
        assert_eq!(
            disposition(ReadTableFailure::Read(failure), &mut pending, (19, 122)),
            expected,
        );
    }
    assert_eq!(pending, [(false, (19, 122)), (true, (19, 122))]);
}

fn typed(answer: &Answer, kind: &str) -> Result<TypedResult, QueryFailure> {
    let table = answer.as_ref().map_err(|why| *why)?;
    match project(BoundedTable {
        table: table.table.clone(),
        date32_columns: table.date32_columns.clone(),
    }) {
        // A complete count with an unprojectable cell remains invalid scalar shape.
        Err(_) if kind == "count" => Ok(TypedResult {
            columns: vec![],
            rows: vec![],
        }),
        result => result,
    }
}

impl QueryBoundary for Boundary<'_> {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        self.module = Some([r.page().into(), r.visual().into(), r.module().into()]);
        let reply = self.request(
            [r.page(), r.visual()],
            r.module(),
            "app",
            Statement::Send(r.dax()),
            r.arguments(),
        );
        self.app_columns = reply.result.as_ref().map_or_else(
            |_| Vec::new(),
            |answer| {
                answer
                    .columns
                    .iter()
                    .map(|c| ResultColumn {
                        name: c.name.clone(),
                        ty: c.ty,
                    })
                    .collect()
            },
        );
        reply
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        let Some([page, visual, module]) = self.module.take() else {
            return self.lose();
        };
        if [page.as_str(), visual.as_str()] != [r.page(), r.visual()] {
            return self.lose();
        }
        if let Evidence::Capture(capture) = self.evidence
            && !r.pilot_dates_match(capture, &self.app_columns)
        {
            return self.request(
                [r.page(), r.visual()],
                &module,
                "count",
                Statement::Unsent("dateTypeMismatch"),
                [],
            );
        }
        let text = r.render_pilot_count();
        let statement = match &text {
            Ok(Some(dax)) => Statement::Send(dax),
            Ok(None) => Statement::Unsent("noGroups"),
            Err(_) => Statement::Unsent("renderRefused"),
        };
        self.request([r.page(), r.visual()], &module, "count", statement, [])
    }
}

struct Inert;

const UNVERIFIED: Reply = Reply {
    revision: Revision::Mismatch,
    result: Err(QueryFailure::NotRun),
};

impl QueryBoundary for Inert {
    fn app(&mut self, _: AppRequest<'_>) -> Reply {
        UNVERIFIED
    }
    fn count(&mut self, _: CountPlan<'_>) -> Reply {
        UNVERIFIED
    }
}

#[test]
#[rustfmt::skip]
fn bracket_refuses_the_wrong_wire_before_token_or_send_and_checks_replay_key() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use rfm_fabric::{AccessToken, Audience, HttpClient, http::{Method, Request}};
    use stand_in::{FakeClock, FakeServer, Reply as HttpReply, StaticTokens};

    let tokens = Arc::new(AtomicUsize::new(0));
    let counted = tokens.clone();
    let session = ReadSession::stand_in(Arc::new(FakeClock::new()), move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        AccessToken::new("loopback")
    });
    let server = FakeServer::start(vec![HttpReply::status(401); 2]);
    let http = HttpClient::new(Arc::new(StaticTokens));
    let quota = tempfile::tempdir().unwrap();
    let pbi = PowerBiClient::with_base_url(http.clone(), &server.url("/v1.0/myorg"))
        .with_quota(Arc::new(rfm_fabric::quota::RequestQuota::shared_in(100, quota.path())));
    let fabric = FabricClient::with_base_url(http, server.base());
    let target = Target::parse("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", "cccccccc-cccc-cccc-cccc-cccccccccccc").unwrap();
    let [w, r, m] = target.ids();
    let url = pbi.dataset_url(w, m, "executeDaxQueries");
    let valid = ExecuteDaxQueriesTransport::new(pbi.clone(), w, m);
    assert!(matches!(valid.readiness_table_checked(&session, "wrong dax",
        |r| r.matches_arrow_query(&url, "expected dax")), Err(ReadTableFailure::Read(ReadFailure::Binding))));
    let extra_args = valid.readiness_table_checked(&session, "expected dax", |request| {
        assert!(request.matches_arrow_query(&url, "expected dax"));
        request.clone().bytes(br#"{"query":"expected dax","args":[]}"#.to_vec())
            .matches_arrow_query(&url, "expected dax")
    });
    assert!(matches!(extra_args, Err(ReadTableFailure::Read(ReadFailure::Binding))), "checked transport refused extra args");
    for (audience, json) in [
        (Audience::PowerBi, r#"{"query":"expected dax","args":[]}"#),
        (Audience::PowerBi, r#"{"query":"x","query":"expected dax"}"#),
        (Audience::Fabric, r#"{"query":"expected dax"}"#),
    ] {
        let req = Request::new(Method::Post, &url, audience).bytes(json.as_bytes().to_vec())
            .header("Accept", "application/vnd.apache.arrow.stream").header("content-type", "application/json");
        assert!(!req.matches_arrow_query(&url, "expected dax"));
    }
    let service = Service { fabric: &fabric, pbi: &pbi, target: &target, session: &session, checkpoint: &|_| {}, extra_reply: false };
    let transport = ExecuteDaxQueriesTransport::new(pbi.clone(), w, r);
    let refresh = newest(vec![rfm_fabric::powerbi::RefreshEntry {
        request_id: rfm_fabric::attestation::Guid::parse(r).unwrap(), status: "Completed".into(),
        start: "2031-02-03T04:05:05Z".parse().unwrap(), end: Some("2031-02-03T04:05:07Z".parse().unwrap()),
    }]).unwrap();
    let settings = Settings { report_id: r, model_id: m, report_revision: "report-r",
        model_revision: "model-r", data_epoch: "epoch", locale: "en-US", viewport: [1, 1],
        security_context: NO_ROLES, revision: Revision::Verified, no_reduction: &[] };
    let mut boundary = Boundary { service: &service, settings, refresh: &refresh, transport: &transport,
        url, lost: false, replay: false,
        module: None, evidence: Evidence::Missing, app_columns: vec![], buffered: VecDeque::new(), pending: vec![], notes: &Notes::default() };
    struct CountFirst<'a, 'b>(&'a mut Boundary<'b>);
    impl QueryBoundary for CountFirst<'_, '_> {
        fn app(&mut self, r: AppRequest<'_>) -> Reply {
            let result = if r.visual() == "e2000000000000000002" {
                Ok(TypedResult {
                    columns: [("[group0]", rfm_powerbi::comparison::NativeType::I64),
                        ("[value0]", rfm_powerbi::comparison::NativeType::F64)]
                        .map(|(name, ty)| ResultColumn { name: name.into(), ty }).into(),
                    rows: vec![],
                })
            } else { Err(QueryFailure::NotRun) };
            Reply { revision: Revision::Verified, result }
        }
        fn count(&mut self, r: CountPlan<'_>) -> Reply {
            assert!(!self.0.lost);
            let reply = self.0.count(r);
            assert!(self.0.lost, "count first cannot certify an owner");
            reply
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../powerbi/tests/fixtures/invented_comparison/invented_comparison.pbip");
    let capture = rfm_powerbi::comparison::Capture::parse(include_bytes!(
        "../../../powerbi/tests/fixtures/invented_comparison/capture.json"
    )).unwrap();
    let project = super::at_entry(&root, rfm_powerbi::comparison::join::ComparisonProject::open).unwrap().unwrap();
    let compared = project.compare(Evidence::Capture(&capture), Settings {
        report_id: capture.report_id(), model_id: capture.model_id(), report_revision: capture.report_revision(),
        model_revision: capture.model_revision(), data_epoch: capture.data_epoch(), viewport: [1280, 720],
        security_context: "invented-fixture-owner", ..settings
    }, &mut CountFirst(&mut boundary));
    assert!(boundary.lost, "count-first row was exercised");
    assert_eq!(compared.pages[0].visuals.iter().find(|v| v.id == "e2000000000000000002").unwrap().values.reasons,
        [rfm_ir::gates::ReportVisualReason::RevisionMismatch]);
    assert_eq!(tokens.load(Ordering::SeqCst), 0);
    assert!(server.requests().is_empty());
    boundary.lost = false;
    for _ in 0..2 {
        assert_eq!(boundary.request(["page", "visual"], "module", "app", Statement::Send("test DAX"), []).revision, Revision::Mismatch);
        assert!(boundary.lost);
        assert_eq!(tokens.load(Ordering::SeqCst), 0);
        assert!(server.requests().is_empty());
    }
    let receipt = serde_json::json!([
        ["page","visual"], "module", "app", "POST", &boundary.url, "PowerBi", [w,r,m],
        "report-r", "model-r", "epoch", "test DAX", [], ""
    ]);
    let key = rfm_run::util::sha256(receipt.to_string().as_bytes());
    let mut replay = Boundary { lost: false, replay: true,
        buffered: [(key.clone(), Err(QueryFailure::NotRun)), ("swapped".into(), Err(QueryFailure::NotRun))].into(),
        ..boundary };
    assert_eq!(replay.request(["page", "visual"], "module", "app", Statement::Send("test DAX"), []).revision, Revision::Verified);
    assert_eq!(replay.request(["page", "visual"], "module", "app", Statement::Send("test DAX"), []).revision, Revision::Mismatch);
    for (owner, module, kind) in [(["page", "sibling"], "module", "app"), (["page", "visual"], "other", "app"),
        (["page", "visual"], "module", "count")] {
        replay.lost = false;
        replay.buffered.push_back((key.clone(), Err(QueryFailure::NotRun)));
        assert_eq!(replay.request(owner, module, kind, Statement::Send("test DAX"), []).revision, Revision::Mismatch);
        assert!(replay.lost);
    }
    assert!(server.requests().is_empty());
}
