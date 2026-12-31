//! Settings render on the UI thread. Only the worker reads the installation.
use std::{
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Installation {
    Missing,
    NeedsService,
    Ready,
}

impl Installation {
    pub(crate) fn installed(self) -> bool {
        self != Self::Missing
    }

    pub(crate) fn needs_service(self) -> bool {
        self == Self::NeedsService
    }
}

struct Cache {
    last: Option<(Instant, Installation)>,
    // Dropping a cancelled GPUI task releases the slot without a timer.
    pending: Weak<()>,
}

impl Cache {
    const fn new() -> Self {
        Self {
            last: None,
            pending: Weak::new(),
        }
    }

    fn request(&mut self, now: Instant) -> (Option<Installation>, Option<Probe>) {
        let value = self.last.map(|(_, installed)| installed);
        if self.pending.strong_count() != 0
            || self
                .last
                .is_some_and(|(at, _)| now.duration_since(at) < Duration::from_secs(2))
        {
            return (value, None);
        }
        let probe = Probe(Arc::new(()));
        self.pending = Arc::downgrade(&probe.0);
        (value, Some(probe))
    }

    fn finish(&mut self, probe: Probe, installed: Installation, now: Instant) -> bool {
        // A setup may have invalidated this read while it was in flight.
        if !self.pending.ptr_eq(&Arc::downgrade(&probe.0)) {
            return false;
        }
        self.last.replace((now, installed)).map(|(_, old)| old) != Some(installed)
    }
}

static CACHE: Mutex<Cache> = Mutex::new(Cache::new());

pub(crate) struct Probe(Arc<()>);

impl Probe {
    pub(crate) fn run(self) -> bool {
        let installed = if super::resolve_steam_root().is_none() {
            Installation::Missing
        } else if crate::native::steam_client::steam_service_installed() {
            Installation::Ready
        } else {
            Installation::NeedsService
        };
        CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(self, installed, Instant::now())
    }
}

pub(crate) fn is_installed_for_display() -> (Option<Installation>, Option<Probe>) {
    if cfg!(any(test, feature = "previews")) {
        return (Some(Installation::Missing), None);
    }
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .request(Instant::now())
}

#[cfg(not(any(test, feature = "previews")))]
pub(super) fn invalidate() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Cache::new();
}

#[cfg(test)]
mod tests {
    use super::*;
    use Installation::*;

    #[test]
    fn settings_coalesce_probes_and_ignore_pre_install_results() {
        let mut cache = Cache::new();
        let now = Instant::now();
        let (initial, probe) = cache.request(now);
        assert_eq!(initial, None);
        assert!(cache.request(now).1.is_none());
        drop(probe);
        let probe = cache.request(now).1.unwrap();
        assert!(cache.finish(probe, Missing, now));
        let (missing, probe) = cache.request(now);
        assert_eq!(missing, Some(Missing));
        assert!(probe.is_none());
        let later = now + Duration::from_secs(2);
        let old = cache.request(later).1.unwrap();
        cache = Cache::new();
        let fresh = cache.request(later).1.unwrap();
        assert!(cache.finish(fresh, Ready, later));
        assert!(!cache.finish(old, Missing, later));
        assert_eq!(cache.request(later).0, Some(Ready));
        let next = later + Duration::from_secs(2);
        let refresh = cache.request(next).1.unwrap();
        assert!(!cache.finish(refresh, Ready, next));
    }

    #[test]
    fn service_installation_refreshes_settings_even_when_the_runtime_is_unchanged() {
        let mut cache = Cache::new();
        let now = Instant::now();
        let probe = cache.request(now).1.unwrap();
        assert!(cache.finish(probe, NeedsService, now));
        let status = cache.request(now).0.unwrap();
        assert!(status.installed() && status.needs_service());
        let later = now + Duration::from_secs(2);
        let probe = cache.request(later).1.unwrap();
        assert!(cache.finish(probe, Ready, later));
        let status = cache.request(later).0.unwrap();
        assert!(status.installed() && !status.needs_service());
        assert!(!Missing.installed() && !Missing.needs_service());
    }
}
