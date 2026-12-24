//! A client-side limit on how often one kind of request is sent, shared by every process signed
//! in as the same identity.
//!
//! The Power BI `executeQueries` (JSON) and `executeDaxQueries` (Arrow) endpoints each document a
//! limit of 120 query requests a minute per user (Learn: "Datasets - Execute Queries" and
//! "Datasets - Execute Dax Queries"), answer 429 past it, and the tool paces itself under the
//! documented limit. Every process signed in as
//! the same identity shares each allowance, so a process that sends as fast as it can uses up
//! what the others need and is then refused itself. A [`RequestQuota`] keeps all of them under
//! one endpoint's share: before each attempt, [`RequestQuota::acquire`] waits until fewer than
//! `per_minute` attempts were sent to its [`Endpoint`] in the last minute, and after a 429,
//! [`RequestQuota::pause_for`] holds every request to that endpoint (not only the one refused)
//! until the time the service named. The time waited is returned to the caller, which reports
//! it apart from the query's own time.
//!
//! **Across processes.** Once the quota knows the identity a request is sent as
//! ([`RequestQuota::bind_identity`], from the bearer token's tenant and object ids), its window
//! is a file per identity in [`quota_dir`], `<identity>.endpoints.json`: per endpoint, the send
//! times of the last minute and the time of the latest pause, in wall-clock milliseconds. Each
//! acquire takes an exclusive lock on the file, reads it, counts itself or learns how long to
//! wait, writes it and lets go; nothing waits while holding the lock. The operating system
//! releases the lock of a process that dies, so a crashed holder blocks no one, and what it sent
//! still counts for the rest of its minute, as it does at the service. When there is no
//! identity (a token that is not a JWT) or the file cannot be used, the quota falls back to a
//! window of its own process.
//!
//! **Lanes.** Without a lane, `per_minute` is a ceiling on the identity's sends to the endpoint:
//! the process sends while fewer than `per_minute` sends of anyone are in the last minute. A
//! process that names its lane ([`QUOTA_LANE_VAR`], [`RequestQuota::in_lane`]) instead holds a
//! share: it sends while fewer than `per_minute` sends *of its lane* are in the last minute, and
//! the identity's sends to the endpoint stay under [`IDENTITY_PER_MINUTE`]. Two lanes of 55 each
//! then get 55 each when both are busy, where a ceiling of 30 for one of them would let it send
//! only when the other was nearly idle.
//!
//! **Older binaries.** Binaries before this window counted both endpoints in one file per
//! identity, `<identity>.json`, under their own rate. A process of this binary also takes that
//! file's lock (always before its own, so that no two processes wait on each other), writes each
//! of its sends into it as well, so that an older binary counts them, and counts every send in
//! it beyond its own as an older binary's, against either endpoint, since the older file does
//! not say which. An older and a newer binary on one identity therefore never both believe they
//! own the minute: each counts the other's sends, so the identity's sends to either endpoint stay
//! under the higher of their limits, below the service's 120. A 429 an older binary
//! recorded holds this binary's requests to both endpoints; this binary's own 429s pause only
//! their endpoint and are not written into the older file.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::http::Clock;

/// The environment variable that sets [`execute_queries_quota`]'s rate, in requests a minute;
/// `0` turns the limit off. With a lane ([`QUOTA_LANE_VAR`]) it is the lane's share, without one
/// a ceiling on the identity's sends.
pub const EXECUTE_QUERIES_RATE_VAR: &str = "RFM_EXECUTE_QUERIES_PER_MINUTE";

/// The environment variable that sets [`execute_dax_queries_quota`]'s rate, as
/// [`EXECUTE_QUERIES_RATE_VAR`] does for `executeQueries`. When it is not set, the rate of
/// [`EXECUTE_QUERIES_RATE_VAR`] applies to both endpoints.
pub const EXECUTE_DAX_QUERIES_RATE_VAR: &str = "RFM_EXECUTE_DAX_QUERIES_PER_MINUTE";

/// The environment variable naming the process's lane: its rates are then the lane's share
/// rather than a ceiling on the identity's sends (see the module's "Lanes"). Letters, digits, `-`
/// and `_` are kept; a name with none of them is no lane.
pub const QUOTA_LANE_VAR: &str = "RFM_QUOTA_LANE";

/// The environment variable naming the directory of the identities' windows ([`quota_dir`]);
/// `off` keeps every quota to its own process.
pub const QUOTA_DIR_VAR: &str = "RFM_QUOTA_DIR";

/// The default rate on each endpoint for one identity, across all its processes: 10 below the
/// endpoint's 120 a minute, for clock skew between processes and a browser or an app under the
/// same identity.
pub const DEFAULT_EXECUTE_QUERIES_PER_MINUTE: u32 = 110;

/// The most an identity's processes send to one endpoint in a minute when they hold lanes'
/// shares, whatever the shares add up to.
pub const IDENTITY_PER_MINUTE: u32 = DEFAULT_EXECUTE_QUERIES_PER_MINUTE;

const WINDOW: Duration = Duration::from_secs(60);

/// A pause read from a window longer than this is taken as damage, not as the service's word.
const LONGEST_PAUSE: Duration = Duration::from_secs(300);

mod readiness;
pub(crate) use readiness::Lease;

/// One of the query endpoints, each paced to the documented limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Endpoint {
    /// `executeQueries`, which answers in JSON.
    #[default]
    ExecuteQueries,
    /// `executeDaxQueries`, which answers in Arrow IPC streams.
    ExecuteDaxQueries,
}

impl Endpoint {
    /// The endpoint's name, as the service and the window file spell it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ExecuteQueries => "executeQueries",
            Self::ExecuteDaxQueries => "executeDaxQueries",
        }
    }
}

/// At most `per_minute` requests to one endpoint in any minute, and none while paused.
#[derive(Debug)]
pub struct RequestQuota {
    per_minute: u32,
    endpoint: Endpoint,
    lane: Option<String>,
    state: Mutex<State>,
    dir: Option<PathBuf>,
    shared: OnceLock<Option<SharedWindow>>,
}

#[derive(Debug, Default)]
struct State {
    sent: VecDeque<Instant>,
    paused_until: Option<Instant>,
    waited: Duration,
    waits: u64,
    shared_failures: u64,
}

impl RequestQuota {
    /// A quota of `per_minute` requests in any minute, for this process alone; `0` is no limit
    /// (a pause still holds). It is for [`Endpoint::ExecuteQueries`] until
    /// [`Self::for_endpoint`] says otherwise.
    #[must_use]
    pub fn new(per_minute: u32) -> Self {
        Self {
            per_minute,
            endpoint: Endpoint::default(),
            lane: None,
            state: Mutex::new(State::default()),
            dir: None,
            shared: OnceLock::new(),
        }
    }

    /// A quota whose window, once an identity is bound, is shared through a file in `dir` with
    /// every process that binds the same identity there.
    #[must_use]
    pub fn shared_in(per_minute: u32, dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
            ..Self::new(per_minute)
        }
    }

    /// The same quota, counting the requests to `endpoint`.
    #[must_use]
    pub fn for_endpoint(mut self, endpoint: Endpoint) -> Self {
        self.endpoint = endpoint;
        self
    }

    /// The same quota, holding the share of the lane `name` in the identity's window rather than
    /// a ceiling on the identity's sends (see the module's "Lanes"). A name with no letter or
    /// digit leaves the quota without a lane. It takes effect only in a shared window.
    #[must_use]
    pub fn in_lane(mut self, name: &str) -> Self {
        let lane: String = name
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect();
        self.lane = lane
            .chars()
            .any(|c| c.is_ascii_alphanumeric())
            .then_some(lane);
        self
    }

    /// The requests allowed in a minute; `0` when there is no limit.
    #[must_use]
    pub const fn per_minute(&self) -> u32 {
        self.per_minute
    }

    /// The endpoint whose requests this quota counts.
    #[must_use]
    pub const fn endpoint(&self) -> Endpoint {
        self.endpoint
    }

    /// The lane whose share this quota holds, if any.
    #[must_use]
    pub fn lane(&self) -> Option<&str> {
        self.lane.as_deref()
    }

    /// Shares the window with every process signed in as the identity of `bearer` (a JWT: its
    /// `tid` and `oid`, or `appid`, claims). Only the first call decides; a token that names no
    /// identity, or a quota with no directory, keeps the window to this process.
    pub fn bind_identity(&self, bearer: &str) {
        self.shared.get_or_init(|| {
            let dir = self.dir.as_ref()?;
            let identity = identity_of(bearer)?;
            Some(SharedWindow {
                path: dir.join(format!("{identity}.endpoints.json")),
                older: dir.join(format!("{identity}.json")),
                endpoint: self.endpoint,
                lane: self.lane.clone(),
            })
        });
    }

    /// Whether the window is shared with other processes of the same identity.
    #[must_use]
    pub fn is_shared(&self) -> bool {
        matches!(self.shared.get(), Some(Some(_)))
    }

    /// Waits until a request may be sent, counts it as sent, and returns how long it waited.
    pub fn acquire(&self, clock: &dyn Clock) -> Duration {
        self.acquire_impl(clock, None).unwrap_or_default()
    }

    pub(crate) fn acquire_before(&self, clock: &dyn Clock, deadline: Instant) -> Option<Duration> {
        self.acquire_impl(clock, Some(deadline))
    }

    fn acquire_impl(&self, clock: &dyn Clock, deadline: Option<Instant>) -> Option<Duration> {
        let mut waited = Duration::ZERO;
        loop {
            if deadline.is_some_and(|end| clock.now() >= end) {
                return None;
            }
            let wait = self
                .acquire_shared(clock, deadline.is_some())
                .unwrap_or_else(|| self.acquire_local(clock.now()));
            match wait {
                None => {
                    if !waited.is_zero() {
                        let mut state = self.lock();
                        state.waited += waited;
                        state.waits += 1;
                    }
                    return Some(waited);
                }
                Some(pause) => {
                    if deadline
                        .is_some_and(|end| pause >= end.saturating_duration_since(clock.now()))
                    {
                        return None;
                    }
                    clock.sleep(pause);
                    waited += pause;
                }
            }
        }
    }

    /// One try through the identity's window: `None` when there is none or it failed (the local
    /// window then decides), else the wait (`Some(None)` when the request was counted).
    #[allow(clippy::option_option)]
    fn acquire_shared(&self, clock: &dyn Clock, nonblocking: bool) -> Option<Option<Duration>> {
        let window = self.shared.get()?.as_ref()?;
        let now = clock.now();
        let local_pause = self
            .lock()
            .paused_until
            .filter(|until| *until > now)
            .map(|until| until.duration_since(now));
        if let Some(pause) = local_pause {
            return Some(Some(pause));
        }
        match window.send(
            millis_since_epoch(clock.wall()),
            self.per_minute,
            nonblocking,
        ) {
            Ok(wait) => Some(wait.map(Duration::from_millis)),
            Err(error) if nonblocking && error.kind() == std::io::ErrorKind::WouldBlock => {
                Some(Some(Duration::from_millis(10)))
            }
            Err(_) => {
                self.lock().shared_failures += 1;
                None
            }
        }
    }

    fn acquire_local(&self, now: Instant) -> Option<Duration> {
        let mut state = self.lock();
        while state
            .sent
            .front()
            .is_some_and(|sent| now.duration_since(*sent) >= WINDOW)
        {
            state.sent.pop_front();
        }
        let full = self.per_minute > 0
            && state.sent.len() >= usize::try_from(self.per_minute).unwrap_or(usize::MAX);
        let ready = [
            state.paused_until,
            full.then(|| state.sent.front().map(|sent| *sent + WINDOW))
                .flatten(),
        ]
        .into_iter()
        .flatten()
        .max()
        .filter(|ready| *ready > now);
        match ready {
            None => {
                state.sent.push_back(now);
                None
            }
            Some(ready) => Some(ready.duration_since(now)),
        }
    }

    /// Holds every request of this quota, and of every process sharing its window, for `delay`
    /// from now: the time a 429 said to retry after.
    pub fn pause_for(&self, clock: &dyn Clock, delay: Duration) {
        self.pause(clock, delay, false);
    }

    pub(crate) fn pause(&self, clock: &dyn Clock, delay: Duration, nonblocking: bool) {
        let until = clock.now() + delay;
        {
            let mut state = self.lock();
            if state.paused_until.is_none_or(|paused| paused < until) {
                state.paused_until = Some(until);
            }
        }
        if let Some(Some(window)) = self.shared.get()
            && window
                .pause(millis_since_epoch(clock.wall() + delay), nonblocking)
                .is_err()
        {
            self.lock().shared_failures += 1;
        }
    }

    /// How long requests of this process waited for the quota since it started, and how many
    /// waited.
    #[must_use]
    pub fn waited(&self) -> (Duration, u64) {
        let state = self.lock();
        (state.waited, state.waits)
    }

    /// How many times the identity's window could not be read or written, so that the local
    /// window decided instead.
    #[must_use]
    pub fn shared_failures(&self) -> u64 {
        self.lock().shared_failures
    }

    #[cfg(test)]
    pub(crate) fn paused_until(&self) -> Option<Instant> {
        self.lock().paused_until
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One identity's window, in a file several processes lock in turn, and the older binaries'
/// window beside it (see the module's "Older binaries").
#[derive(Debug)]
struct SharedWindow {
    path: PathBuf,
    older: PathBuf,
    endpoint: Endpoint,
    lane: Option<String>,
}

/// The window file of binaries before the per-endpoint windows: both endpoints in one count.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowFile {
    /// Send times of the last minute, in milliseconds since the Unix epoch.
    #[serde(default)]
    sent: Vec<u64>,
    /// No request before this time, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paused_until: Option<u64>,
}

/// The window file: one window per endpoint.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndpointsFile {
    #[serde(default)]
    execute_queries: EndpointWindow,
    #[serde(default)]
    execute_dax_queries: EndpointWindow,
}

/// One endpoint's window: every send of the identity, and each lane's sends apart.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndpointWindow {
    /// Send times of the last minute, in milliseconds since the Unix epoch.
    #[serde(default)]
    sent: Vec<u64>,
    /// No request before this time, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paused_until: Option<u64>,
    /// Each lane's send times of the last minute (a subset of `sent`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    lanes: BTreeMap<String, Vec<u64>>,
}

impl EndpointsFile {
    fn window(&mut self, endpoint: Endpoint) -> &mut EndpointWindow {
        match endpoint {
            Endpoint::ExecuteQueries => &mut self.execute_queries,
            Endpoint::ExecuteDaxQueries => &mut self.execute_dax_queries,
        }
    }
}

const WINDOW_MS: u64 = 60_000;

/// Keeps the sends of the minute before `now` (and none from more than a minute ahead, which a
/// damaged file or a clock set back could hold), in order.
fn prune_sends(sent: &mut Vec<u64>, now: u64) {
    sent.retain(|sent| *sent + WINDOW_MS > now && *sent <= now + WINDOW_MS);
    sent.sort_unstable();
}

/// Keeps a pause that is still ahead and not further than the service could name.
fn prune_pause(paused_until: &mut Option<u64>, now: u64) {
    let pause_limit = now + u64::try_from(LONGEST_PAUSE.as_millis()).unwrap_or(u64::MAX);
    *paused_until = paused_until.filter(|until| *until > now && *until <= pause_limit);
}

/// When the `count`th-from-last of `sends` (in order) leaves the minute, if `count` sends or
/// more are in it: the time a request may follow under a limit of `limit`.
fn full_until(sends: &[u64], limit: u32) -> Option<u64> {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    (limit > 0 && sends.len() >= limit).then(|| sends[sends.len() - limit] + WINDOW_MS)
}

impl SharedWindow {
    #[cfg(test)]
    fn try_send(&self, now: u64, per_minute: u32) -> std::io::Result<Option<u64>> {
        self.send(now, per_minute, false)
    }

    /// Counts a request sent at `now` if the window has room, else returns how long to wait.
    fn send(&self, now: u64, per_minute: u32, nonblocking: bool) -> std::io::Result<Option<u64>> {
        self.update(nonblocking, |older, file| {
            prune_sends(&mut older.sent, now);
            prune_pause(&mut older.paused_until, now);
            for window in [&mut file.execute_queries, &mut file.execute_dax_queries] {
                prune_sends(&mut window.sent, now);
                prune_pause(&mut window.paused_until, now);
                for sends in window.lanes.values_mut() {
                    prune_sends(sends, now);
                }
                window.lanes.retain(|_, sends| !sends.is_empty());
            }
            // The older file holds this binary's sends to both endpoints and the older
            // binaries' sends; what is beyond this binary's is theirs.
            let ours = file.execute_queries.sent.len() + file.execute_dax_queries.sent.len();
            let theirs = older.sent.len().saturating_sub(ours);
            let window = file.window(self.endpoint);
            let identity_limit = match &self.lane {
                Some(_) if per_minute > 0 => IDENTITY_PER_MINUTE,
                _ => per_minute,
            };
            let identity_full = (identity_limit > 0
                && window.sent.len() + theirs
                    >= usize::try_from(identity_limit).unwrap_or(usize::MAX))
            .then(|| {
                // Which of the older file's sends are the older binaries' is not known, so the
                // wait ends when the earliest of all the sends could leave: never too late, and
                // a request that finds the window still full waits again.
                let mut all: Vec<u64> = window.sent.iter().chain(&older.sent).copied().collect();
                all.sort_unstable();
                let count = window.sent.len() + theirs;
                let limit = usize::try_from(identity_limit).unwrap_or(usize::MAX);
                all.get(count - limit).map(|sent| sent + WINDOW_MS)
            })
            .flatten();
            let lane_full = self.lane.as_ref().and_then(|lane| {
                full_until(
                    window.lanes.get(lane).map_or(&[][..], Vec::as_slice),
                    per_minute,
                )
            });
            let ready = [
                window.paused_until,
                older.paused_until,
                identity_full,
                lane_full,
            ]
            .into_iter()
            .flatten()
            .max();
            match ready {
                Some(ready) if ready > now => Some(ready - now),
                _ => {
                    window.sent.push(now);
                    if let Some(lane) = &self.lane {
                        window.lanes.entry(lane.clone()).or_default().push(now);
                    }
                    older.sent.push(now);
                    None
                }
            }
        })
    }

    /// Holds the endpoint's requests until `until`. The older file is left alone: its pause
    /// would hold this binary's requests to the other endpoint too.
    #[cfg(test)]
    fn pause_until(&self, until: u64) -> std::io::Result<()> {
        self.pause(until, false)
    }

    fn pause(&self, until: u64, nonblocking: bool) -> std::io::Result<()> {
        self.update(nonblocking, |_, file| {
            let window = file.window(self.endpoint);
            if window.paused_until.is_none_or(|paused| paused < until) {
                window.paused_until = Some(until);
            }
        })
    }

    /// Reads, changes and writes both files, each under an exclusive lock: the older binaries'
    /// file first, then this binary's, in that order in every process. A file that does not
    /// parse (a write cut short) is read as empty.
    fn update<T>(
        &self,
        nonblocking: bool,
        change: impl FnOnce(&mut WindowFile, &mut EndpointsFile) -> T,
    ) -> std::io::Result<T> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut older = open_locked(&self.older, nonblocking)?;
        let result = open_locked(&self.path, nonblocking).and_then(|mut file| {
            let result = read_change_write(&mut older, &mut file, change);
            let unlocked = file.unlock();
            let result = result?;
            unlocked?;
            Ok(result)
        });
        let unlocked = older.unlock();
        let result = result?;
        unlocked?;
        Ok(result)
    }
}

fn open_locked(path: &Path, nonblocking: bool) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    if nonblocking {
        file.try_lock()?;
    } else {
        file.lock()?;
    }
    Ok(file)
}

fn read_json<V: serde::de::DeserializeOwned + Default>(file: &mut File) -> std::io::Result<V> {
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

fn write_json<V: serde::Serialize>(file: &mut File, value: &V) -> std::io::Result<()> {
    let text = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(&text)
}

fn read_change_write<T>(
    older: &mut File,
    file: &mut File,
    change: impl FnOnce(&mut WindowFile, &mut EndpointsFile) -> T,
) -> std::io::Result<T> {
    let mut older_window: WindowFile = read_json(older)?;
    let mut window: EndpointsFile = read_json(file)?;
    let result = change(&mut older_window, &mut window);
    write_json(older, &older_window)?;
    write_json(file, &window)?;
    Ok(result)
}
fn millis_since_epoch(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// `<tenant>_<object>` from a bearer token's claims, or `None` when it is not a JWT naming one.
/// The values are ids, not secrets; nothing else of the token is kept.
fn identity_of(bearer: &str) -> Option<String> {
    let payload = bearer.split('.').nth(1)?;
    let claims: serde_json::Value = serde_json::from_slice(&base64url(payload)?).ok()?;
    let claim = |name: &str| {
        claims[name]
            .as_str()
            .map(|v| {
                v.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect::<String>()
            })
            .filter(|v| !v.is_empty())
    };
    let tenant = claim("tid").unwrap_or_else(|| "any".to_owned());
    let object = claim("oid")
        .or_else(|| claim("appid"))
        .or_else(|| claim("sub"))?;
    Some(format!("{tenant}_{object}"))
}

/// Decodes unpadded base64url.
fn base64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in text.bytes().filter(|b| *b != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xFF).ok()?);
        }
    }
    Some(out)
}

/// Where the identities' windows are: [`QUOTA_DIR_VAR`], else `~/.rayfin-migrate/quota`; `None`
/// when it is `off` or there is no home directory.
#[must_use]
pub fn quota_dir() -> Option<PathBuf> {
    match std::env::var(QUOTA_DIR_VAR) {
        Ok(value) if value.trim().eq_ignore_ascii_case("off") => None,
        Ok(value) if !value.trim().is_empty() => Some(PathBuf::from(value.trim())),
        _ => std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|home| Path::new(&home).join(".rayfin-migrate").join("quota")),
    }
}

/// The process's quota for `executeQueries`, shared with the other processes of its identity
/// once the first request binds it: [`DEFAULT_EXECUTE_QUERIES_PER_MINUTE`], or the rate in
/// [`EXECUTE_QUERIES_RATE_VAR`], in the lane of [`QUOTA_LANE_VAR`] if one is named.
#[must_use]
pub fn execute_queries_quota() -> Arc<RequestQuota> {
    static QUOTA: OnceLock<Arc<RequestQuota>> = OnceLock::new();
    QUOTA
        .get_or_init(|| Arc::new(endpoint_quota(Endpoint::ExecuteQueries)))
        .clone()
}

/// The process's quota for `executeDaxQueries`, as [`execute_queries_quota`] is for
/// `executeQueries`, at the rate in [`EXECUTE_DAX_QUERIES_RATE_VAR`], else in
/// [`EXECUTE_QUERIES_RATE_VAR`], else [`DEFAULT_EXECUTE_QUERIES_PER_MINUTE`].
#[must_use]
pub fn execute_dax_queries_quota() -> Arc<RequestQuota> {
    static QUOTA: OnceLock<Arc<RequestQuota>> = OnceLock::new();
    QUOTA
        .get_or_init(|| Arc::new(endpoint_quota(Endpoint::ExecuteDaxQueries)))
        .clone()
}

fn endpoint_quota(endpoint: Endpoint) -> RequestQuota {
    let rate = |var: &str| {
        std::env::var(var)
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
    };
    let per_minute = match endpoint {
        Endpoint::ExecuteQueries => rate(EXECUTE_QUERIES_RATE_VAR),
        Endpoint::ExecuteDaxQueries => {
            rate(EXECUTE_DAX_QUERIES_RATE_VAR).or_else(|| rate(EXECUTE_QUERIES_RATE_VAR))
        }
    }
    .unwrap_or(DEFAULT_EXECUTE_QUERIES_PER_MINUTE);
    let quota = match quota_dir() {
        Some(dir) => RequestQuota::shared_in(per_minute, dir),
        None => RequestQuota::new(per_minute),
    }
    .for_endpoint(endpoint);
    match std::env::var(QUOTA_LANE_VAR) {
        Ok(lane) => quota.in_lane(&lane),
        Err(_) => quota,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeClock;

    /// A JWT-shaped token with the given claims (the signature is not read).
    fn token(claims: &str) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut encoded = String::new();
        for chunk in claims.as_bytes().chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
            for i in 0..=chunk.len() {
                encoded.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            }
        }
        format!("e30.{encoded}.sig")
    }

    #[test]
    fn requests_past_the_rate_wait_for_the_oldest_to_leave_the_minute() {
        let clock = FakeClock::new();
        let quota = RequestQuota::new(3);
        for _ in 0..3 {
            assert_eq!(quota.acquire(&clock), Duration::ZERO);
        }
        clock.sleep(Duration::from_secs(10));
        assert_eq!(quota.acquire(&clock), Duration::from_secs(50));
        assert_eq!(quota.acquire(&clock), Duration::ZERO);
        assert_eq!(quota.waited(), (Duration::from_secs(50), 1));
    }

    #[test]
    fn a_pause_holds_every_request_until_its_time() {
        let clock = FakeClock::new();
        let quota = RequestQuota::new(0);
        assert_eq!(quota.acquire(&clock), Duration::ZERO);
        quota.pause_for(&clock, Duration::from_secs(30));
        quota.pause_for(&clock, Duration::from_secs(5));
        assert_eq!(quota.acquire(&clock), Duration::from_secs(30));
        assert_eq!(quota.acquire(&clock), Duration::ZERO);
    }

    #[test]
    fn the_identity_is_the_tokens_tenant_and_object() {
        let bearer = token(r#"{"tid":"t-1","oid":"o-2","upn":"someone"}"#);
        assert_eq!(identity_of(&bearer).as_deref(), Some("t-1_o-2"));
        let app = token(r#"{"tid":"t-1","appid":"a/3"}"#);
        assert_eq!(identity_of(&app).as_deref(), Some("t-1_a3"));
        assert_eq!(identity_of("test-token"), None);
        assert_eq!(identity_of(&token(r#"{"tid":"t-1"}"#)), None);
    }

    #[test]
    fn processes_of_one_identity_share_one_window() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new();
        let (first, second) = (
            RequestQuota::shared_in(3, dir.path()),
            RequestQuota::shared_in(3, dir.path()),
        );
        let me = token(r#"{"tid":"t","oid":"me"}"#);
        first.bind_identity(&me);
        second.bind_identity(&me);
        assert!(first.is_shared() && second.is_shared());
        let other = RequestQuota::shared_in(3, dir.path());
        other.bind_identity(&token(r#"{"tid":"t","oid":"someone-else"}"#));

        assert_eq!(first.acquire(&clock), Duration::ZERO);
        assert_eq!(second.acquire(&clock), Duration::ZERO);
        clock.sleep(Duration::from_secs(10));
        assert_eq!(first.acquire(&clock), Duration::ZERO);
        // The fourth request of the identity, from either process, waits for the first to
        // leave the minute; another identity's window is its own.
        assert_eq!(second.acquire(&clock), Duration::from_secs(50));
        assert_eq!(other.acquire(&clock), Duration::ZERO);
        assert_eq!(second.waited(), (Duration::from_secs(50), 1));
        assert_eq!(first.waited(), (Duration::ZERO, 0));
        assert_eq!(first.shared_failures(), 0);
    }

    #[test]
    fn a_pause_from_one_process_holds_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new();
        let me = token(r#"{"tid":"t","oid":"me"}"#);
        let (first, second) = (
            RequestQuota::shared_in(0, dir.path()),
            RequestQuota::shared_in(0, dir.path()),
        );
        first.bind_identity(&me);
        second.bind_identity(&me);
        first.pause_for(&clock, Duration::from_secs(42));
        assert_eq!(second.acquire(&clock), Duration::from_secs(42));
    }

    #[test]
    fn a_damaged_window_or_a_far_pause_blocks_no_one() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new();
        let quota = RequestQuota::shared_in(2, dir.path());
        quota.bind_identity(&token(r#"{"tid":"t","oid":"me"}"#));
        let (older, path) = (
            dir.path().join("t_me.json"),
            dir.path().join("t_me.endpoints.json"),
        );
        std::fs::write(&older, b"{\"sent\":[1,2").unwrap();
        std::fs::write(&path, b"{\"executeQueries\":{\"sent\":[1,").unwrap();
        assert_eq!(quota.acquire(&clock), Duration::ZERO);
        let far = millis_since_epoch(clock.wall()) + 3_600_000;
        std::fs::write(&older, format!("{{\"sent\":[],\"pausedUntil\":{far}}}")).unwrap();
        std::fs::write(
            &path,
            format!("{{\"executeQueries\":{{\"sent\":[],\"pausedUntil\":{far}}}}}"),
        )
        .unwrap();
        assert_eq!(quota.acquire(&clock), Duration::ZERO);
        assert_eq!(quota.shared_failures(), 0);
    }

    /// The identity's window as a quota for `endpoint` in `lane` binds it. Its `try_send`
    /// answers how long to wait without waiting, so the clock is only the `now` given.
    fn window(dir: &Path, endpoint: Endpoint, lane: &str) -> SharedWindow {
        let quota = RequestQuota::shared_in(1, dir)
            .for_endpoint(endpoint)
            .in_lane(lane);
        SharedWindow {
            path: dir.join("t_me.endpoints.json"),
            older: dir.join("t_me.json"),
            endpoint: quota.endpoint(),
            lane: quota.lane().map(str::to_owned),
        }
    }

    const T0: u64 = 1_000_000;

    #[test]
    fn each_endpoint_has_a_window_and_a_pause_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let json = window(dir.path(), Endpoint::ExecuteQueries, "");
        let arrow = window(dir.path(), Endpoint::ExecuteDaxQueries, "");
        for _ in 0..2 {
            assert_eq!(json.try_send(T0, 2).unwrap(), None);
        }
        // executeQueries' minute is full; executeDaxQueries' is not.
        assert_eq!(json.try_send(T0 + 10_000, 2).unwrap(), Some(50_000));
        assert_eq!(arrow.try_send(T0 + 10_000, 2).unwrap(), None);
        // A 429 on executeDaxQueries pauses it alone.
        arrow.pause_until(T0 + 65_000).unwrap();
        assert_eq!(arrow.try_send(T0 + 61_000, 2).unwrap(), Some(4_000));
        assert_eq!(json.try_send(T0 + 61_000, 2).unwrap(), None);
    }

    #[test]
    fn a_lane_holds_its_share_and_the_identity_its_ceiling() {
        let dir = tempfile::tempdir().unwrap();
        let first = window(dir.path(), Endpoint::ExecuteQueries, " lane 1!");
        let second = window(dir.path(), Endpoint::ExecuteQueries, "lane2");
        assert_eq!(first.lane.as_deref(), Some("lane1"));
        for _ in 0..2 {
            assert_eq!(first.try_send(T0, 2).unwrap(), None);
        }
        assert_eq!(first.try_send(T0 + 10_000, 2).unwrap(), Some(50_000));
        // The first lane's share is spent; the second lane's is not, up to the identity's
        // ceiling, which holds both lanes whatever their shares add up to.
        for _ in 2..IDENTITY_PER_MINUTE {
            assert_eq!(second.try_send(T0 + 10_000, 200).unwrap(), None);
        }
        assert_eq!(second.try_send(T0 + 20_000, 200).unwrap(), Some(40_000));
        // Without a lane, a rate is a ceiling on all the identity's sends, lanes' or not.
        let laneless = window(dir.path(), Endpoint::ExecuteQueries, "");
        assert_eq!(laneless.lane, None);
        assert_eq!(laneless.try_send(T0 + 20_000, 111).unwrap(), None);
        assert_eq!(laneless.try_send(T0 + 20_000, 111).unwrap(), Some(40_000));
    }

    #[test]
    fn an_older_binarys_window_is_counted_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("t_me.json");
        // An older binary sent three requests, to an endpoint its file does not name.
        std::fs::write(&older, format!("{{\"sent\":[{T0},{T0},{T0}]}}")).unwrap();
        let json = window(dir.path(), Endpoint::ExecuteQueries, "");
        let arrow = window(dir.path(), Endpoint::ExecuteDaxQueries, "");
        assert_eq!(json.try_send(T0, 4).unwrap(), None);
        // They count against both endpoints.
        assert_eq!(arrow.try_send(T0 + 10_000, 4).unwrap(), None);
        assert_eq!(json.try_send(T0 + 10_000, 4).unwrap(), Some(50_000));
        assert_eq!(arrow.try_send(T0 + 10_000, 4).unwrap(), Some(50_000));
        // This binary's sends are written where the older binary counts them.
        let read: WindowFile = serde_json::from_slice(&std::fs::read(&older).unwrap()).unwrap();
        assert_eq!(read.sent.len(), 5);
        // A pause the older binary records holds both endpoints; this binary's own pause is not
        // written into the older binary's file.
        json.pause_until(T0 + 90_000).unwrap();
        let read: WindowFile = serde_json::from_slice(&std::fs::read(&older).unwrap()).unwrap();
        assert_eq!(read.paused_until, None);
        std::fs::write(
            &older,
            format!("{{\"sent\":[],\"pausedUntil\":{}}}", T0 + 80_000),
        )
        .unwrap();
        assert_eq!(arrow.try_send(T0 + 70_000, 4).unwrap(), Some(10_000));
        assert_eq!(json.try_send(T0 + 70_000, 4).unwrap(), Some(20_000));
    }
    #[test]
    fn a_window_held_by_a_dead_process_is_not_locked() {
        // The lock is the open file's: dropping the handle (as the system does for a process
        // that dies) releases it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t_me.json");
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        held.lock().unwrap();
        assert!(matches!(
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap()
                .try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(held);
        let clock = FakeClock::new();
        let quota = RequestQuota::shared_in(2, dir.path());
        quota.bind_identity(&token(r#"{"tid":"t","oid":"me"}"#));
        assert_eq!(quota.acquire(&clock), Duration::ZERO);
        assert!(quota.is_shared());
        assert_eq!(quota.shared_failures(), 0);
    }
}
