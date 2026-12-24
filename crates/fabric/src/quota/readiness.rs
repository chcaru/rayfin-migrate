use super::{
    Clock, OpenOptions, PathBuf, RequestQuota, SharedWindow, millis_since_epoch, open_locked,
};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};

use crate::http::ReadFailure;
use ReadFailure::{NotRun as Quota, PendingQuota as Pending};

const POLL: Duration = Duration::from_millis(10);

/// Excludes other bounded attempts while a send can still produce a pause. An uncleared
/// marker is a refusal until it expires, even in another process after an interrupted write.
pub(crate) struct Lease<'a> {
    marker: PathBuf,
    owner: String,
    window: &'a SharedWindow,
}

impl RequestQuota {
    pub(crate) fn reserve_read(
        &self,
        bearer: &str,
        clock: &dyn Clock,
        deadline: Instant,
    ) -> Result<Lease<'_>, ReadFailure> {
        let identity = super::identity_of(bearer).ok_or(Quota)?;
        let dir = self.dir.as_ref().ok_or(Quota)?;
        self.bind_identity(bearer);
        let window = self.shared.get().and_then(Option::as_ref).ok_or(Quota)?;
        if window.path != dir.join(format!("{identity}.endpoints.json")) || clock.now() >= deadline
        {
            return Err(Quota);
        }
        let marker = std::path::absolute(
            window
                .path
                .with_extension(format!("{}.pending", window.endpoint.name())),
        )
        .map_err(|_| Quota)?;
        std::fs::create_dir_all(dir).map_err(|_| Quota)?;
        let owner = loop {
            if clock.now() >= deadline {
                return Err(Quota);
            }
            match open_locked(&window.path, true) {
                Ok(lock) => {
                    let result = claim_marker(&marker, millis_since_epoch(clock.wall()));
                    let _ = lock.unlock();
                    break result?;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if marker.try_exists().unwrap_or(true) {
                        return Err(pending(&marker));
                    }
                    if POLL >= deadline.saturating_duration_since(clock.now()) {
                        return Err(Quota);
                    }
                    clock.sleep(POLL);
                }
                Err(_) => return Err(Quota),
            }
        };
        let lease = Lease {
            marker,
            owner,
            window,
        };
        loop {
            let now = clock.now();
            if now >= deadline {
                break;
            }
            let local_pause = self.lock().paused_until.filter(|until| *until > now);
            let wait = if let Some(until) = local_pause {
                until.duration_since(now)
            } else {
                match window.send(millis_since_epoch(clock.wall()), self.per_minute, true) {
                    Ok(None) => return Ok(lease),
                    Ok(Some(ms)) => Duration::from_millis(ms),
                    Err(error) if error.kind() == ErrorKind::WouldBlock => POLL,
                    Err(_) => break,
                }
            };
            if wait >= deadline.saturating_duration_since(clock.now()) {
                break;
            }
            clock.sleep(wait);
        }
        lease.finish(clock, deadline, None);
        Err(Quota)
    }
}

fn pending(marker: &Path) -> ReadFailure {
    Pending {
        path: marker.to_owned(),
        already_sent: false,
    }
}

fn marker_text(marker: &Path) -> Option<String> {
    let mut time = String::new();
    std::fs::File::open(marker)
        .ok()?
        .take(128)
        .read_to_string(&mut time)
        .ok()?;
    Some(time)
}

fn claim_marker(marker: &Path, now: u64) -> Result<String, ReadFailure> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let create = || OpenOptions::new().write(true).create_new(true).open(marker);
    let mut file = match create() {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            let old = marker_text(marker)
                .and_then(|text| text.split_ascii_whitespace().next()?.parse::<u64>().ok())
                .or_else(|| {
                    std::fs::metadata(marker)
                        .ok()?
                        .modified()
                        .ok()
                        .map(millis_since_epoch)
                })
                // A date in the future gives age 0 and is never obsolete.
                .is_some_and(|then| now.saturating_sub(then) > 360_000);
            if !old {
                return Err(pending(marker));
            }
            std::fs::remove_file(marker).map_err(|error| match error.kind() {
                ErrorKind::NotFound => Quota,
                _ => pending(marker),
            })?;
            match create() {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    return Err(pending(marker));
                }
                Err(_) => return Err(Quota),
            }
        }
        Err(_) => return Err(Quota),
    };
    let owner = format!(
        "{now} {} {}",
        std::process::id(),
        NEXT.fetch_add(1, Relaxed)
    );
    file.write_all(owner.as_bytes())
        .map_err(|_| pending(marker))?;
    Ok(owner)
}

impl Lease<'_> {
    pub(crate) fn record_pause(
        &self,
        clock: &dyn Clock,
        deadline: Instant,
        until: SystemTime,
    ) -> bool {
        clock.now() < deadline && self.window.pause(millis_since_epoch(until), true).is_ok()
    }

    pub(crate) fn finish(self, clock: &dyn Clock, deadline: Instant, pause: Option<SystemTime>) {
        if let Some(until) = pause {
            let until = millis_since_epoch(until);
            loop {
                if clock.now() >= deadline {
                    return;
                }
                match self.window.pause(until, true) {
                    Ok(()) => break,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => (),
                    Err(_) => return,
                }
                if POLL >= deadline.saturating_duration_since(clock.now()) {
                    return;
                }
                clock.sleep(POLL);
            }
        }
        // Check and remove under the same lock as replacement. Expiry bounds a failed delete.
        let mut extra = 20;
        loop {
            let left = deadline.saturating_duration_since(clock.now());
            if left.is_zero() {
                if extra == 0 {
                    return;
                }
                extra -= 1;
            }
            match open_locked(&self.window.path, true) {
                Ok(lock) => {
                    if marker_text(&self.marker).as_deref() == Some(&self.owner) {
                        let _ = std::fs::remove_file(self.marker);
                    }
                    let _ = lock.unlock();
                    return;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock && extra != 0 => {
                    clock.sleep(if left.is_zero() { POLL } else { POLL.min(left) });
                }
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_create_failure_has_no_pending_path() {
        let dir = crate::http::ReadSession::test_scratch();
        let missing = dir.path().join("missing").join("pending");
        assert_eq!(claim_marker(&missing, 0), Err(Quota));
    }
}
