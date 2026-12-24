//! Test-registered service bracket. Dispatch still uses the offline comparison.
use std::{collections::VecDeque, time::Instant};

use rfm_fabric::{
    FabricClient, PowerBiClient,
    arrow::BoundedTable,
    attestation::{ItemKind, Target},
    dax_requests::{BoundedFailure, ExecuteDaxQueriesTransport},
};
use rfm_powerbi::comparison::join::{
    AppRequest, ComparisonProject, CountPlan, Evidence, QueryBoundary, QueryFailure, Reply,
    ReportComparison, Revision, Settings, TypedResult,
};

mod authority;

#[cfg(test)]
#[allow(
    dead_code,
    reason = "Use only the bracket's part of the shared stand-in"
)]
#[path = "../../../fabric/src/testing.rs"]
pub(super) mod stand_in;

use super::bounded::{classify, project};
use authority::{CHANGE, NO_ROLES, Refresh, covers, epoch, newest, presentation};

pub(super) struct Service<'a> {
    pub fabric: &'a FabricClient,
    pub pbi: &'a PowerBiClient,
    pub target: &'a Target,
    pub deadline: Instant,
}

impl Service<'_> {
    fn refresh(&self) -> Option<Refresh> {
        newest(self.pbi.refresh_history(self.target, self.deadline).ok()?)
    }

    fn check(&self, refresh: &Refresh, query: &ExecuteDaxQueriesTransport) -> Option<String> {
        if self.refresh()? != *refresh {
            return None;
        }
        self.pbi.check_report(self.target, self.deadline).ok()?;
        epoch(refresh, query.bounded_table(CHANGE, self.deadline).ok()?)
    }

    fn live(&self) -> bool {
        self.pbi.http().clock().now() < self.deadline
    }

    // `bytes` is the mapper callback's input. Locale and viewport must be known independently.
    pub(super) fn compare(
        &self,
        opened: &ComparisonProject,
        evidence: Evidence<'_>,
        bytes: Option<&[u8]>,
        (locale, viewport): (&str, [u32; 2]),
    ) -> (ReportComparison, Vec<String>) {
        let [workspace, report, model] = self.target.ids();
        let mut settings = Settings {
            report_id: report,
            model_id: model,
            report_revision: "",
            model_revision: "",
            data_epoch: "",
            locale,
            viewport,
            security_context: NO_ROLES,
            revision: Revision::Mismatch,
            no_reduction: &[],
        };
        let held = |mut settings: Settings<'_>| {
            settings.revision = Revision::Mismatch;
            (opened.compare(evidence, settings, &mut Inert), vec![])
        };
        let transport = ExecuteDaxQueriesTransport::new(self.pbi.clone(), workspace, model);
        let begin = || {
            if locale.is_empty()
                || viewport.contains(&0)
                || !self.fabric.shares_attestation_context(self.pbi)
            {
                return None;
            }
            for kind in [ItemKind::Report, ItemKind::SemanticModel] {
                self.fabric
                    .check_item(self.target, kind, self.deadline)
                    .ok()?;
            }
            self.pbi.check_report(self.target, self.deadline).ok()?;
            self.pbi.check_dataset(self.target, self.deadline).ok()?;
            let refresh = self.refresh()?;
            let pair = self.definitions(opened)?;
            let epoch = self.check(&refresh, &transport)?;
            if let Evidence::Capture(capture) = evidence {
                covers(&refresh, capture, bytes?)?;
            }
            self.live().then_some((refresh, pair, epoch))
        };
        let Some((refresh, pair, epoch)) = begin() else {
            return held(settings);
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
            buffered: VecDeque::new(),
        };
        // The join discovers eligible requests, but its provisional verdict never reaches the mapper.
        drop(opened.compare(evidence, settings, &mut boundary));
        if boundary.lost
            || !self.definitions(opened).is_some_and(|closing| {
                closing
                    .iter()
                    .zip(&pair)
                    .all(|(a, b)| a.raw == b.raw && a.digest == b.digest)
            })
            || self.check(&refresh, &transport).as_ref() != Some(&epoch)
            || self.pbi.check_dataset(self.target, self.deadline).is_err()
            || !self.live()
        {
            return held(settings);
        }
        let records = boundary
            .buffered
            .iter()
            .map(|(key, _)| key.clone())
            .collect();
        boundary.replay = true;
        boundary.module = None;
        let result = opened.compare(evidence, settings, &mut boundary);
        if boundary.lost || !boundary.buffered.is_empty() || !self.live() {
            return held(settings);
        }
        (result, records)
    }
}

type Answer = Result<BoundedTable, BoundedFailure>;

struct Boundary<'a> {
    service: &'a Service<'a>,
    settings: Settings<'a>,
    refresh: &'a Refresh,
    transport: &'a ExecuteDaxQueriesTransport,
    url: String,
    lost: bool,
    replay: bool,
    module: Option<[String; 3]>,
    buffered: VecDeque<(String, Answer)>,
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
        text: Option<&str>,
        arguments: [(); 0],
    ) -> Reply {
        if self.lost || !self.service.live() {
            return self.lose();
        }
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
            typed(answer, kind)
        } else {
            let answer = match text {
                Some(text) => match self.transport.bounded_table_checked(
                    text,
                    self.service.deadline,
                    |request| request.matches_arrow_query(&self.url, text),
                ) {
                    Ok(answer) => answer,
                    Err(_) => return self.lose(),
                },
                None => Err(BoundedFailure::NotRun),
            };
            if self.service.check(self.refresh, self.transport).as_deref()
                != Some(self.settings.data_epoch)
            {
                return self.lose();
            }
            let result = typed(
                answer
                    .as_ref()
                    .map(|answer| BoundedTable {
                        table: answer.table.clone(),
                        date32_columns: answer.date32_columns.clone(),
                    })
                    .map_err(|error| *error),
                kind,
            );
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

fn typed(answer: Answer, kind: &str) -> Result<TypedResult, QueryFailure> {
    match project(answer.map_err(classify)?) {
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
        self.request(
            [r.page(), r.visual()],
            r.module(),
            "app",
            Some(r.dax()),
            r.arguments(),
        )
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        let Some([page, visual, module]) = self.module.take() else {
            return self.lose();
        };
        if [page.as_str(), visual.as_str()] != [r.page(), r.visual()] {
            return self.lose();
        }
        let text = r.render_count().ok().flatten();
        self.request(
            [r.page(), r.visual()],
            &module,
            "count",
            text.as_deref(),
            [],
        )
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
    use std::{sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::Duration};
    use rfm_fabric::{AccessToken, Audience, HttpClient, TokenProvider, http::Clock};
    use stand_in::{FakeClock, FakeServer, Reply as HttpReply};

    #[derive(Default)]
    struct Tokens(AtomicUsize);
    impl TokenProvider for Tokens {
        fn token(&self, _: Audience) -> Result<AccessToken, rfm_fabric::Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(AccessToken::new("loopback"))
        }
    }

    let tokens = Arc::new(Tokens::default());
    let clock = Arc::new(FakeClock::new());
    let deadline = clock.now() + Duration::from_secs(60);
    let server = FakeServer::start(vec![HttpReply::status(401); 2]);
    let http = HttpClient::new(tokens.clone()).with_clock(clock);
    let pbi = PowerBiClient::with_base_url(http.clone(), &server.url("/v1.0/myorg"));
    let fabric = FabricClient::with_base_url(http, server.base());
    let target = Target::parse("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", "cccccccc-cccc-cccc-cccc-cccccccccccc").unwrap();
    let [w, r, m] = target.ids();
    let service = Service { fabric: &fabric, pbi: &pbi, target: &target, deadline };
    let transport = ExecuteDaxQueriesTransport::new(pbi.clone(), w, r);
    let refresh = newest(vec![rfm_fabric::powerbi::RefreshEntry {
        request_id: rfm_fabric::attestation::Guid::parse(r).unwrap(), status: "Completed".into(),
        start: "2031-02-03T04:05:05Z".parse().unwrap(), end: Some("2031-02-03T04:05:07Z".parse().unwrap()),
    }]).unwrap();
    let settings = Settings { report_id: r, model_id: m, report_revision: "report-r",
        model_revision: "model-r", data_epoch: "epoch", locale: "en-US", viewport: [1, 1],
        security_context: NO_ROLES, revision: Revision::Verified, no_reduction: &[] };
    let mut boundary = Boundary { service: &service, settings, refresh: &refresh, transport: &transport,
        url: pbi.dataset_url(w, m, "executeDaxQueries"), lost: false, replay: false,
        module: None, buffered: VecDeque::new() };
    for _ in 0..2 {
        assert_eq!(boundary.request(["page", "visual"], "module", "app", Some("test DAX"), []).revision, Revision::Mismatch);
        assert!(boundary.lost);
        assert_eq!(tokens.0.load(Ordering::SeqCst), 0);
        assert!(server.requests().is_empty());
    }
    let receipt = serde_json::json!([
        ["page","visual"], "module", "app", "POST", &boundary.url, "PowerBi", [w,r,m],
        "report-r", "model-r", "epoch", "test DAX", []
    ]);
    let key = rfm_run::util::sha256(receipt.to_string().as_bytes());
    let mut replay = Boundary { lost: false, replay: true,
        buffered: [(key, Err(BoundedFailure::NotRun)), ("swapped".into(), Err(BoundedFailure::NotRun))].into(),
        ..boundary };
    assert_eq!(replay.request(["page", "visual"], "module", "app", Some("test DAX"), []).revision, Revision::Verified);
    assert_eq!(replay.request(["page", "visual"], "module", "app", Some("test DAX"), []).revision, Revision::Mismatch);
    assert!(replay.lost);
}
