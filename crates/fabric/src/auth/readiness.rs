use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use super::{AccessToken, Audience};
use crate::http::Clock;

#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    Busy,
    Deadline,
    Unavailable,
    Failed,
}

#[derive(Clone)]
pub(crate) struct Grant {
    pub(crate) token: AccessToken,
    pub(crate) expires: SystemTime,
}

#[derive(Default)]
pub(crate) struct ReadTokens {
    cache: Mutex<BTreeMap<Audience, Result<Grant, Lookup>>>,
    #[cfg(any(test, feature = "test-read-session"))]
    source: Option<Source>,
}

#[cfg(any(test, feature = "test-read-session"))]
type Source = Box<dyn Fn(Audience, &dyn Clock, Instant) -> Result<Grant, Lookup> + Send + Sync>;

impl ReadTokens {
    pub(crate) fn get(
        &self,
        audience: Audience,
        clock: &dyn Clock,
        deadline: Instant,
    ) -> Result<Grant, Lookup> {
        if clock.now() >= deadline {
            return Err(Lookup::Deadline);
        }
        let mut cache = self.cache.try_lock().map_err(|_| Lookup::Busy)?;
        let entry = cache
            .entry(audience)
            .or_insert_with(|| self.fetch(audience, clock, deadline));
        if clock.now() >= deadline {
            return Err(Lookup::Deadline);
        }
        let grant = entry.clone()?;
        (clock.wall() < grant.expires)
            .then_some(grant)
            .ok_or(Lookup::Failed)
    }

    fn fetch(
        &self,
        audience: Audience,
        clock: &dyn Clock,
        deadline: Instant,
    ) -> Result<Grant, Lookup> {
        #[cfg(any(test, feature = "test-read-session"))]
        if let Some(source) = &self.source {
            return source(audience, clock, deadline);
        }
        #[cfg(windows)]
        {
            windows::fetch(audience, clock, deadline)
        }
        #[cfg(not(windows))]
        {
            let _ = (audience, clock, deadline);
            Err(Lookup::Unavailable)
        }
    }

    #[cfg(any(test, feature = "test-read-session"))]
    pub(crate) fn stand_in(
        source: impl Fn(Audience, &dyn Clock, Instant) -> Result<Grant, Lookup> + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests;
