//! `cargo xtask scale burst`: many trivial queries at once through the process's request quota,
//! to show what the quota does with a burst above the service's limit of `executeQueries`
//! requests a minute per user.
//!
//! The queries go through the client every run uses: the process's quota
//! ([`rfm_fabric::quota::execute_queries_quota`]) and the usual retries, so a refusal (429) the
//! quota did not prevent, because another process of the same user spent the allowance, is
//! waited out for its `Retry-After` and pauses the quota. The report says how many queries
//! were answered, how many the caller saw refused, how many were refused and retried, and how
//! long they waited for the quota.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use rfm_fabric::dax::{DaxQuery, DaxTransport as _, ExecuteQueriesTransport};
use serde::Serialize;
use serde_json::json;

use super::{Common, is_429, out_dir, session};

/// What `scale burst` is asked to do.
#[derive(Debug, clap::Args)]
pub struct BurstArgs {
    #[command(flatten)]
    common: Common,
    /// The semantic model to query, by name.
    #[arg(long)]
    model: String,
    /// How many queries to send.
    #[arg(long, default_value_t = 160)]
    queries: usize,
    /// How many are in flight at once.
    #[arg(long, default_value_t = 6)]
    threads: usize,
    /// The time limit of one query, in seconds (its quota wait not counted).
    #[arg(long, default_value_t = 120)]
    query_limit: u64,
}

/// One query of the burst.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    index: usize,
    /// When the caller asked, from the start of the burst.
    asked_ms: u64,
    /// When the answer came, from the start of the burst.
    answered_ms: u64,
    quota_wait_ms: u64,
    /// The statuses of the attempts refused and retried before the answer.
    retried: Vec<Option<u16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    refused: bool,
}

/// `scale burst`.
pub fn burst(args: &BurstArgs) -> anyhow::Result<()> {
    let s = session(&args.common)?;
    let dataset = s
        .clients
        .fabric
        .find_item(&s.workspace_id, "SemanticModel", &args.model)?
        .with_context(|| format!("there is no semantic model `{}`", args.model))?
        .id;
    let quota = s
        .clients
        .powerbi
        .quota()
        .cloned()
        .context("the client has no request quota")?;
    let transport =
        ExecuteQueriesTransport::new(s.clients.powerbi.clone(), &s.workspace_id, &dataset)
            .with_time_limit(Duration::from_secs(args.query_limit));
    let query = DaxQuery::new("EVALUATE {1}");
    let next = AtomicUsize::new(0);
    let sent = Mutex::new(Vec::with_capacity(args.queries));
    let started = Instant::now();
    let started_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let ms =
        |at: Instant| u64::try_from(at.duration_since(started).as_millis()).unwrap_or(u64::MAX);
    eprintln!(
        "burst: {} queries, {} at once, quota {} a minute",
        args.queries,
        args.threads,
        quota.per_minute()
    );
    std::thread::scope(|scope| {
        for _ in 0..args.threads.max(1) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= args.queries {
                        break;
                    }
                    let asked = Instant::now();
                    let outcome = transport.execute(&query);
                    let answered = Instant::now();
                    let one = match outcome {
                        Ok(result) => Sent {
                            index,
                            asked_ms: ms(asked),
                            answered_ms: ms(answered),
                            quota_wait_ms: result.request.quota_wait_ms,
                            retried: result.request.retries.iter().map(|r| r.status).collect(),
                            error: None,
                            refused: false,
                        },
                        Err(error) => Sent {
                            index,
                            asked_ms: ms(asked),
                            answered_ms: ms(answered),
                            quota_wait_ms: 0,
                            retried: Vec::new(),
                            refused: is_429(&error),
                            error: Some(error.to_string()),
                        },
                    };
                    sent.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(one);
                }
            });
        }
    });
    let seconds = started.elapsed().as_secs_f64();
    let mut sent = sent
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    sent.sort_by_key(|q| q.index);
    let answered = sent.iter().filter(|q| q.error.is_none()).count();
    let refused = sent.iter().filter(|q| q.refused).count();
    let retried_429 = sent
        .iter()
        .filter(|q| q.retried.contains(&Some(429)))
        .count();
    let waited: Vec<u64> = sent
        .iter()
        .map(|q| q.quota_wait_ms)
        .filter(|&w| w > 0)
        .collect();
    let (total_wait, waits) = quota.waited();
    let in_first_minute = sent
        .iter()
        .filter(|q| q.error.is_none() && q.answered_ms < 60_000)
        .count();
    let report = json!({
        "model": args.model,
        "queries": args.queries,
        "threads": args.threads,
        "quotaPerMinute": quota.per_minute(),
        "quotaShared": quota.is_shared(),
        "startedAtMs": started_at,
        "seconds": seconds,
        "answered": answered,
        "answeredInFirst60s": in_first_minute,
        "refused": refused,
        "otherErrors": sent.len() - answered - refused,
        "retriedAfter429": retried_429,
        "quotaWaitedQueries": waited.len(),
        "quotaWaitMs": total_wait.as_millis(),
        "quotaWaits": waits,
        "maxQuotaWaitMs": waited.iter().max().copied().unwrap_or(0),
        "sent": sent,
    });
    let out: PathBuf = out_dir(&args.common).join("burst");
    std::fs::create_dir_all(&out)?;
    let path = out.join("burst.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
    eprintln!(
        "burst: {answered} of {} answered in {seconds:.0} s ({in_first_minute} in the first \
         60 s), {refused} refused, {retried_429} retried after a 429, {} waited {} ms for the \
         quota; {}",
        args.queries,
        waited.len(),
        total_wait.as_millis(),
        path.display()
    );
    Ok(())
}
