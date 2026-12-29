//! Settings render on the UI thread. Only the worker reads the installation.
use std::{
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

struct Cache {
    last: Option<(Instant, bool)>,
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

    fn request(&mut self, now: Instant) -> (Option<bool>, Option<Probe>) {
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

    fn finish(&mut self, probe: Probe, installed: bool, now: Instant) -> bool {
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
        let installed = super::resolve_steam_root().is_some();
        CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(self, installed, Instant::now())
    }
}

pub(crate) fn is_installed_for_display() -> (Option<bool>, Option<Probe>) {
    if cfg!(any(test, feature = "previews")) {
        return (Some(false), None);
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

    #[test]
    fn settings_coalesce_probes_and_ignore_pre_install_results() {
        let mut cache = Cache::new();
        let now = Instant::now();
        let (initial, probe) = cache.request(now);
        assert_eq!(initial, None);
        assert!(cache.request(now).1.is_none());
        drop(probe);
        let probe = cache.request(now).1.unwrap();
        assert!(cache.finish(probe, false, now));
        let (missing, probe) = cache.request(now);
        assert_eq!(missing, Some(false));
        assert!(probe.is_none());
        let later = now + Duration::from_secs(2);
        let old = cache.request(later).1.unwrap();
        cache = Cache::new();
        let fresh = cache.request(later).1.unwrap();
        assert!(cache.finish(fresh, true, later));
        assert!(!cache.finish(old, false, later));
        assert_eq!(cache.request(later).0, Some(true));
        let next = later + Duration::from_secs(2);
        let refresh = cache.request(next).1.unwrap();
        assert!(!cache.finish(refresh, true, next));
    }
}
