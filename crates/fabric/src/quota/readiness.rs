use super::{Clock, OpenOptions, PathBuf, RequestQuota, SharedWindow, millis_since_epoch};
use std::io::ErrorKind;
use std::time::{Duration, Instant, SystemTime};

/// Excludes other bounded attempts while a send can still produce a pause. An uncleared
/// marker is deliberately a refusal, including in another process after an interrupted write.
pub(crate) struct Lease<'a> {
    marker: PathBuf,
    window: &'a SharedWindow,
}

impl RequestQuota {
    pub(crate) fn reserve_read(
        &self,
        bearer: &str,
        clock: &dyn Clock,
        deadline: Instant,
    ) -> Option<Lease<'_>> {
        let identity = super::identity_of(bearer)?;
        let dir = self.dir.as_ref()?;
        self.bind_identity(bearer);
        let window = self.shared.get()?.as_ref()?;
        if window.path != dir.join(format!("{identity}.endpoints.json")) || clock.now() >= deadline
        {
            return None;
        }
        let marker = window
            .path
            .with_extension(format!("{}.pending", window.endpoint.name()));
        std::fs::create_dir_all(dir).ok()?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
            .ok()?;
        let lease = Lease { marker, window };
        loop {
            if clock.now() >= deadline {
                break;
            }
            let wait = match window.send(millis_since_epoch(clock.wall()), self.per_minute, true) {
                Ok(None) => return Some(lease),
                Ok(Some(ms)) => Duration::from_millis(ms),
                Err(error) if error.kind() == ErrorKind::WouldBlock => Duration::from_millis(10),
                Err(_) => break,
            };
            if wait >= deadline.saturating_duration_since(clock.now()) {
                break;
            }
            clock.sleep(wait);
        }
        lease.finish(None);
        None
    }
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

    pub(crate) fn finish(self, pause: Option<(&dyn Clock, Instant, SystemTime)>) {
        if let Some((clock, deadline, until)) = pause {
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
                let poll = Duration::from_millis(10);
                if poll >= deadline.saturating_duration_since(clock.now()) {
                    return;
                }
                clock.sleep(poll);
            }
        }
        // Failure to remove is also a refusal; never fall back to a process-local window.
        let _ = std::fs::remove_file(self.marker);
    }
}
