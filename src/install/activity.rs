use super::{Operation, Phase, Progress, Queue, Transfer};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const MIN_INTERVAL: Duration = Duration::from_millis(900);
const MAX_INTERVAL: Duration = Duration::from_secs(5);

#[derive(PartialEq)]
struct CheckPosition {
    processed: u64,
    confirmed: u64,
    scanning: u64,
    received: u64,
    payload: Option<(u64, u64)>,
    pass: Option<crate::library::downloads::LocalCheck>,
    cursor: Option<(u64, u64)>,
}

struct CheckClock {
    target: crate::model::Target,
    requested: Option<Instant>,
    stop: std::sync::Weak<std::sync::atomic::AtomicBool>,
    started: Instant,
    changed: Instant,
    position: CheckPosition,
}

impl CheckClock {
    fn eligible(t: &Transfer) -> bool {
        t.phase == Phase::Verifying
            && !t.external_update
            && t.logical_speed.is_some()
            && !t.applying_changes()
            && (t.is_patch() || t.local_check.is_some())
    }

    fn matches(&self, t: &Transfer) -> bool {
        self.target == t.target && self.requested == t.requested
    }
}

// Account for compressed payload (including retries) and logical file work
// separately. File work includes verified data already present on the disk.
#[derive(Default)]
pub(crate) struct Sample {
    at: Option<Instant>,
    check: Option<Box<CheckClock>>,
    network: u64,
    payload_done: u64,
    processed: u64,
    done: u64,
    pub received: u64,
    pub network_available: bool,
    // Client-wide estimate and its age. Never count it as file progress,
    // an ETA sample, a per-game peak or a new point on each chart refresh.
    pub steam_rate_estimate: Option<(u64, u64)>,
    pub disk_available: bool,
    peak: u64,
    pace: Option<(Phase, f64, Instant)>,
    recent: VecDeque<(Instant, u64, u64)>,
}

impl Sample {
    pub(super) fn start(at: Instant) -> Self {
        Self {
            at: Some(at),
            network_available: true,
            disk_available: true,
            ..Self::default()
        }
    }

    pub(super) fn update(&mut self, row: &mut Transfer, meter: &Progress, now: Instant) {
        let paused = row.phase == Phase::Paused;
        let fetching = meter.fetching.load(Ordering::Acquire);
        row.total = meter.total.load(Ordering::Relaxed);
        let confirmed = meter.done.load(Ordering::Relaxed);
        let scanning = meter.scanning.load(Ordering::Relaxed);
        row.done = confirmed.min(row.total);
        row.payload = meter.payload();
        self.received = meter.transferred();
        row.phase = if meter.staging.load(Ordering::Acquire) {
            Phase::Staging
        } else if fetching
            && row.payload.map_or_else(
                || {
                    self.received > meter.fetch_start.load(Ordering::Relaxed)
                        && row.total > row.done
                },
                |(done, total)| done < total,
            )
        {
            Phase::Downloading
        } else {
            Phase::Verifying
        };
        // A byte can be read repeatedly while looking for reusable chunks.
        // processed measures disk throughput, not the position in the game.
        // The temporary cursor must never be saved as verified file progress.
        use crate::library::downloads::LocalCheck;
        row.local_check = None;
        let mut manifests = None;
        row.staged = if row.phase == Phase::Verifying
            && !row.applying_changes()
            && row.payload.is_none()
        {
            match *meter.local_check.lock().unwrap() {
                Some((LocalCheck::Manifest, done, total)) => {
                    // List counts advance the watchdog, never a byte counter.
                    row.local_check = Some(LocalCheck::Manifest);
                    manifests = Some((done, total));
                    None
                }
                Some((pass, done, total)) if row.total > 0 => {
                    row.local_check = Some(pass);
                    Some((done, total))
                }
                _ if row.total > 0 => Some((row.done.max(scanning).min(row.total), row.total)),
                _ => None,
            }
        } else if row.applying_changes() {
            // The final compressed block can have many on-disk destinations.
            // Report the copy cursor until publication owns the progress bar.
            meter
                .apply_counts()
                .or_else(|| match *meter.local_check.lock().unwrap() {
                    Some((LocalCheck::Reuse, done, total)) if done < total => Some((done, total)),
                    _ => None,
                })
        } else {
            None
        };
        if row.phase != Phase::Downloading {
            row.speed = 0;
            row.logical_speed = Some(0);
        }
        let elapsed = now.saturating_duration_since(self.at.unwrap_or(now));
        let processed = meter.processed.load(Ordering::Relaxed);
        // Even a short intervening download or a pass change between two
        // throughput samples must be observed. Resume gets a new stop token.
        if paused || meter.stop.load(Ordering::Acquire) || !CheckClock::eligible(row) {
            self.check = None;
        } else {
            let position = CheckPosition {
                processed,
                confirmed,
                scanning,
                received: self.received,
                payload: row.payload,
                pass: row.local_check,
                cursor: manifests.or(row.staged),
            };
            if let Some(check) = self.check.as_mut().filter(|c| {
                elapsed <= MAX_INTERVAL
                    && c.matches(row)
                    && c.stop.as_ptr() == std::sync::Arc::as_ptr(&meter.stop)
            }) {
                if check.position != position {
                    check.position = position;
                    check.changed = now;
                }
            } else {
                self.check = Some(Box::new(CheckClock {
                    target: row.target.clone(),
                    requested: row.requested,
                    stop: std::sync::Arc::downgrade(&meter.stop),
                    started: now,
                    changed: now,
                    position,
                }));
            }
        }
        if self.at.is_some() && elapsed < MIN_INTERVAL {
            return;
        }
        if elapsed > MAX_INTERVAL {
            // A sleeping PC is not a slow connection.
            self.recent.clear();
            self.peak = 0;
            self.pace = None;
            row.speed = 0;
            row.logical_speed = Some(0);
        } else if !elapsed.is_zero() {
            let rate = |bytes: u64| (bytes as f64 / elapsed.as_secs_f64()) as u64;
            let wire = rate(self.received.saturating_sub(self.network));
            let files = rate(row.done.saturating_sub(self.done));
            if row.phase == Phase::Downloading {
                row.speed = wire;
                row.logical_speed = Some(files);
            }
            let pace = row.active_payload().map_or(files, |(done, _)| {
                rate(done.saturating_sub(self.payload_done))
            });
            self.observe_pace(row, now, elapsed, pace);
            self.record(
                now,
                Some(wire),
                Some(rate(processed.saturating_sub(self.processed))),
            );
        }
        self.at = Some(now);
        self.network = self.received;
        self.payload_done = row.payload.map_or(0, |(done, _)| done);
        self.processed = processed;
        self.done = row.done;
    }

    pub(crate) fn check_time(&self, t: &Transfer) -> Option<(u64, u64)> {
        let check = self.check.as_ref()?;
        if !CheckClock::eligible(t)
            || !check.matches(t)
            || check.stop.upgrade()?.load(Ordering::Acquire)
        {
            return None;
        }
        let at = self.at?;
        Some((
            at.saturating_duration_since(check.started).as_secs(),
            at.saturating_duration_since(check.changed).as_secs(),
        ))
    }

    fn record(&mut self, now: Instant, wire: Option<u64>, files: Option<u64>) {
        self.network_available = wire.is_some();
        self.disk_available = files.is_some();
        let wire = wire.unwrap_or_default();
        self.peak = self.peak.max(wire);
        while self
            .recent
            .front()
            .is_some_and(|(at, ..)| now.saturating_duration_since(*at) > Duration::from_secs(60))
        {
            self.recent.pop_front();
        }
        self.recent
            .push_back((now, wire, files.unwrap_or_default()));
    }

    fn remaining(t: &Transfer) -> u64 {
        if t.applying_changes() {
            return 0;
        }
        let (done, total) = match (t.phase, t.staged) {
            (Phase::Downloading, _) => t.active_payload().unwrap_or_else(|| t.display_counts()),
            (Phase::Staging, Some(files)) => files,
            _ => t.display_counts(),
        };
        total.saturating_sub(done)
    }

    // Rate counters arrive in bursts. Smooth the estimate over several
    // updates but keep the displayed current speed instantaneous.
    fn observe_pace(&mut self, t: &Transfer, now: Instant, elapsed: Duration, rate: u64) {
        if !matches!(t.phase, Phase::Downloading | Phase::Staging) || Self::remaining(t) == 0 {
            self.pace = None;
            return;
        }
        let previous = self.pace.filter(|(phase, _, at)| {
            *phase == t.phase && now.saturating_duration_since(*at) < MAX_INTERVAL
        });
        self.pace = match (previous, rate) {
            (None, 0) => None,
            (None, _) => Some((t.phase, rate as f64, now)),
            (Some((_, mean, at)), _) => {
                let weight = 1. - (-elapsed.as_secs_f64() / 4.).exp();
                Some((
                    t.phase,
                    mean + weight * (rate as f64 - mean),
                    if rate > 0 { now } else { at },
                ))
            }
        };
    }

    pub fn estimate(&self, t: &Transfer) -> Option<u64> {
        if let Some((phase, mean, _)) = self.pace {
            let remaining = Self::remaining(t);
            if phase == t.phase && mean >= 1. && remaining > 0 {
                return Some((remaining as f64 / mean).ceil() as u64);
            }
        }
        t.eta()
    }

    pub fn peak(&self) -> u64 {
        self.peak
    }

    pub fn file_rate(&self) -> u64 {
        self.recent.back().map(|p| p.2).unwrap_or_default()
    }

    pub fn history(&self) -> impl Iterator<Item = (f32, u64, u64)> + '_ {
        let last = self.recent.back().map(|p| p.0);
        self.recent.iter().map(move |&(at, wire, files)| {
            (
                last.unwrap_or(at)
                    .saturating_duration_since(at)
                    .as_secs_f32(),
                wire,
                files,
            )
        })
    }
}

// The two client counters can be flushed at different intervals. Measure each
// delta from its previous change, not from the last read of the same manifest.
#[derive(Default)]
struct ClientCounter {
    baseline: Option<(u64, Instant)>,
    rate: Option<u64>,
    hold_for: Duration,
}

impl ClientCounter {
    // Only a new measurement should contribute to the moving ETA.
    fn update(
        &mut self,
        bytes: Option<u64>,
        now: Instant,
        last_poll: Option<Instant>,
    ) -> Option<Duration> {
        let Some(bytes) = bytes else {
            *self = Self::default();
            return None;
        };
        let Some((before, changed)) = self.baseline else {
            self.baseline = Some((bytes, now));
            return None;
        };
        let last_poll = last_poll?;
        let span = now.saturating_duration_since(changed);
        if span < MIN_INTERVAL {
            return None;
        }
        if bytes == before {
            // Until the first delta the client may simply not have flushed
            // its counters yet. Only a previously measured rate can stall.
            if self.rate.is_some() && span >= self.hold_for {
                self.rate = Some(0);
            }
            return None;
        }
        // Only bridge gaps after observing at least one unchanged poll
        // between writes. A slow poll by itself is not evidence of batching.
        self.hold_for = if changed < last_poll {
            span.min(MAX_INTERVAL)
        } else {
            Duration::ZERO
        };
        self.rate = Some(((bytes - before) as f64 / span.as_secs_f64()) as u64);
        self.baseline = Some((bytes, now));
        Some(span)
    }
}

// Keep raw client observations separate from the display queue, which can
// contain an overlaid native job or be refreshed between regular polls.
#[derive(Default)]
pub(crate) struct ExternalActivity {
    previous: Option<Transfer>,
    owner: (u64, u64, u32),
    network: ClientCounter,
    files: ClientCounter,
    sample: Sample,
}

impl ExternalActivity {
    fn continuing(&self, t: &Transfer, owner: (u64, u64, u32)) -> Option<&Transfer> {
        let old = self.previous.as_ref()?;
        (self.owner == owner
            && old.target == t.target
            && old.build == t.build
            && old.disk == t.disk
            && old.phase == t.phase
            && old.external_update == t.external_update
            && old.total == t.total
            && (!old.download_counter || !t.download_counter || old.done <= t.done)
            && old
                .staged
                .zip(t.staged)
                .is_none_or(|((a, size), (b, total))| size == total && a <= b))
        .then_some(old)
    }

    pub(crate) fn get(&self, t: &Transfer, owner: (u64, u64, u32)) -> Option<&Sample> {
        let old = self.continuing(t, owner)?;
        (old.download_counter == t.download_counter && old.staged.is_some() == t.staged.is_some())
            .then_some(&self.sample)
    }

    pub(crate) fn update(
        &mut self,
        row: &mut Transfer,
        owner: (u64, u64, u32),
        now: Instant,
    ) -> bool {
        let elapsed = now.saturating_duration_since(self.sample.at.unwrap_or(now));
        if elapsed > MAX_INTERVAL || self.continuing(row, owner).is_none() {
            *self = Self::default();
        }
        let due = self.sample.at.is_none() || elapsed >= MIN_INTERVAL;
        let last_poll = self.sample.at.filter(|_| due);
        let received =
            (row.phase == Phase::Downloading && row.download_counter).then_some(row.done);
        let wire_span = self.network.update(received, now, last_poll);
        let file_span = self.files.update(row.staged.map(|s| s.0), now, last_poll);
        row.speed = self.network.rate.unwrap_or_default();
        self.sample.received = received.unwrap_or_default();
        self.sample.network_available = self.network.rate.is_some();
        self.sample.steam_rate_estimate = if row.phase == Phase::Downloading && self.network.rate.is_none() {
            row.steam_rate_sample()
        } else {
            None
        };
        self.sample.disk_available = self.files.rate.is_some();
        let (span, rate) = if row.phase == Phase::Staging {
            (file_span, self.files.rate)
        } else {
            (wire_span, self.network.rate)
        };
        if let Some((elapsed, rate)) = span.zip(rate) {
            self.sample.observe_pace(row, now, elapsed, rate);
        } else if rate.is_none()
            || self
                .sample
                .pace
                .is_some_and(|(_, _, at)| now.saturating_duration_since(at) >= MAX_INTERVAL)
        {
            self.sample.pace = None;
        }
        if due {
            if self.network.rate.is_some() || self.files.rate.is_some() {
                self.sample.record(now, self.network.rate, self.files.rate);
            }
            self.sample.at = Some(now);
        }
        self.owner = owner;
        self.previous = Some(row.clone());
        due
    }
}

impl Queue {
    pub fn activity(&self, t: &Transfer) -> Option<&Sample> {
        let job = self.jobs.first()?;
        (self.running
            && job.operation == Operation::Install
            && job.row.matches(&t.target)
            && matches!(
                t.phase,
                Phase::Verifying | Phase::Downloading | Phase::Staging
            ))
        .then_some(&self.activity)
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_activity(&mut self, verifying: bool) {
        let now = Instant::now();
        let patch = self.jobs.first().is_some_and(|job| job.row.native_update);
        for sec in (0..=60).rev() {
            let x = sec as f32;
            let wave = if (20..28).contains(&sec) { 0.26 } else { 1. };
            let wire = if verifying || patch && sec > 18 {
                0
            } else {
                ((26. + 6. * (x * 0.35).sin() + 2. * (x * 1.1).sin()) * 1e6 * wave) as u64
            };
            let files =
                ((54. + 12. * (x * 0.43).sin() + 4. * (x * 1.93).sin()) * 1e6 * wave) as u64;
            self.activity
                .record(now - Duration::from_secs(sec), Some(wire), Some(files));
        }
        self.activity.received = self
            .jobs
            .first()
            .and_then(|job| job.row.payload)
            .map_or(0, |p| p.0);
        if !verifying {
            self.activity.pace = Some((Phase::Downloading, 26_000_000., now));
        }
    }
}

#[cfg(feature = "previews")]
impl crate::Launcher {
    pub(crate) fn preview_transfer_scene(&mut self, scene: &str) {
        use crate::model::{Launch, Target};
        let now = Instant::now();
        if scene == "tracking-idle" {
            return;
        }
        if scene.ends_with("tracking-history") {
            self.preview_completed_downloads();
            return;
        }
        if scene == "compact-tracking-side" {
            self.rt.prefs.top_nav = false;
            return self.preview_downloads(false);
        }
        let external = scene.ends_with("external") || scene == "tracking-mixed";
        let mut rows = Vec::new();
        if external || scene == "tracking-stalled" {
            let g = &self.games[self.index("witcher")];
            let mut t = Transfer::pending(Target::Steam(g.steam), g.title.clone(), Some('D'));
            t.requested = None;
            t.phase = Phase::Downloading;
            if external {
                t.total = 74_812_000_000;
                t.done = 1_505_000_000;
                t.staged = Some((750_000_000, 80_000_000_000));
            }
            rows.push(t);
        }
        if scene == "tracking-mixed" {
            let i = self.index("aw2");
            let g = &mut self.games[i];
            let target = Target::Epic("test:aw2".into());
            g.sources.push(Launch {
                target: target.clone(),
                dir: Default::default(),
                bytes: 0,
            });
            let mut t = Transfer::pending(target, g.title.clone(), Some('C'));
            t.requested = None;
            t.phase = Phase::Downloading;
            t.total = 85_000_000_000;
            t.done = 36_500_000_000;
            rows.push(t);
        }
        if external {
            for sec in (0..=60).rev() {
                let x = sec as f32;
                for (i, t) in rows.iter_mut().enumerate() {
                    let coef = if (14..20).contains(&sec) { 0.22 } else { 1. };
                    t.done += ((18. + 8. * (0.35 * x + i as f32).sin() + 5. * (x * 1.6).cos())
                        * 1e6
                        * coef) as u64;
                    if let Some((done, _)) = &mut t.staged {
                        *done += ((21. + 9. * (x * 0.49).sin() + 3. * (x * 2.).cos()) * 1e6 * coef)
                            as u64;
                    }
                }
                self.rt
                    .sample_external(&mut rows, now - Duration::from_secs(sec));
            }
        }
        if scene == "tracking-schedule" || scene.ends_with("external") || scene == "tracking-paused"
        {
            let g = &self.games[self.index("cyberpunk")];
            let mut update = Transfer::pending(Target::Steam(g.steam), g.title.clone(), Some('C'));
            update.requested = None;
            update.total = 7_288_000_000;
            update.phase = if scene == "tracking-paused" {
                Phase::Paused
            } else {
                Phase::Update
            };
            update.scheduled_at = Some(crate::library::now() + 4080);
            rows.push(update);
        }
        self.rt.transfers = rows;
    }

    pub(crate) fn preview_downloads(&mut self, verifying: bool) {
        use crate::model::Target;
        let mode = std::env::var("DASH_PREVIEW_PATCH").unwrap_or_default();
        let applying = mode == "apply";
        let active = if applying {
            Phase::Staging
        } else if verifying {
            Phase::Verifying
        } else {
            Phase::Downloading
        };
        for (name, phase, disk, done, total) in [
            ("cyberpunk", active, 'D', 14_150_000_000, 34_000_000_000),
            ("dbd", Phase::Paused, 'C', 1_234_000_000, 2_730_000_000),
            ("witcher", Phase::Queued, 'D', 0, 0),
        ] {
            if applying && phase != active {
                continue;
            }
            let g = &self.games[self.index(name)];
            let mut t = Transfer::pending(Target::Steam(g.steam), g.title.clone(), Some(disk));
            t.phase = phase;
            t.done = done;
            t.total = total;
            t.requested = None;
            if phase == active {
                t.logical_speed = Some(54_000_000);
                t.native_update = mode == "1" || applying;
                if t.native_update {
                    t.total = 100_000_000_000;
                    t.done = if verifying {
                        52_840_000_000
                    } else {
                        99_140_000_000
                    };
                }
                if applying {
                    t.done = t.total;
                    t.payload = Some((1_000_000_000, 1_000_000_000));
                } else if !verifying {
                    t.speed = 26_000_000;
                    t.payload = Some(if t.native_update {
                        (468_000_000, 1_000_000_000)
                    } else {
                        (5_740_000_000, 13_300_000_000)
                    });
                }
            }
            self.rt.installs.preview_running(t.clone());
            self.rt.transfers.push(t);
        }
        self.rt.installs.preview_activity(verifying || applying);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Target;
    use crate::runtime::Runtime;

    fn downloading(target: Target) -> Transfer {
        let mut t = Transfer::pending(target, String::new(), Some('D'));
        t.requested = None;
        t.phase = Phase::Downloading;
        t.total = 1_000_000;
        t
    }

    #[test]
    fn steam_first_delta_and_revised_patch_do_not_invent_zero_rates() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Steam(252490))];
        rows[0].external_update = true;
        rows[0].total = 148_345_344;
        rows[0].staged = Some((0, 5_821_369_503));
        for sec in 0..=2 {
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
            let sample = rt.external_activity(&rows[0]).unwrap();
            assert!(!sample.network_available && !sample.disk_available);
            assert!(sample.history().next().is_none());
            assert!(sample.estimate(&rows[0]).is_none());
        }
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        rows[0].steam_rate = Some((3_000_000, unix - 10));
        rt.sample_external(&mut rows, start + Duration::from_secs(3));
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert_eq!(sample.steam_rate_estimate.map(|s| s.0), Some(3_000_000));
        assert!(!sample.network_available);
        assert_eq!((sample.peak(), sample.received, rows[0].speed), (0, 0, 0));
        assert!(sample.history().next().is_none());
        assert!(sample.estimate(&rows[0]).is_none());
        rows[0].done = 4_000_000;
        rt.sample_external(&mut rows, start + Duration::from_secs(4));
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert!(sample.network_available && sample.steam_rate_estimate.is_none());
        assert_eq!(rows[0].speed, 1_000_000);
        // A stale log estimate must never hide a measured stall.
        rt.sample_external(&mut rows, start + Duration::from_secs(8));
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert!(sample.network_available && sample.steam_rate_estimate.is_none());
        assert_eq!(rows[0].speed, 0);
        rows[0].phase = Phase::Staging;
        rows[0].total = 5_821_369_503;
        rows[0].done = 0;
        rt.sample_external(&mut rows, start + Duration::from_secs(9));
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert!(sample.steam_rate_estimate.is_none());
        assert_eq!(rows[0].display_counts(), (0, 0));
        rows[0].phase = Phase::Downloading;
        rows[0].total = 872_501_376;
        rows[0].done = 78_409_120;
        rows[0].steam_rate = Some((3_000_000, unix - 120));
        rt.sample_external(&mut rows, start + Duration::from_secs(10));
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert!(sample.steam_rate_estimate.is_none());
        assert!(!sample.network_available && sample.estimate(&rows[0]).is_none());
        assert_eq!(rows[0].display_counts(), (78_409_120, 872_501_376));
    }

    #[test]
    fn external_rates_follow_each_client_across_reordering_and_early_wakeups() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [
            downloading(Target::Steam(42)),
            downloading(Target::Epic("orbit".into())),
        ];
        rows[0].staged = Some((500, 3000));
        rt.sample_external(&mut rows, start);
        assert!(!rt.external_activity(&rows[0]).unwrap().network_available);
        rows[0].done = 100;
        assert!(!rt.sample_external(&mut rows, start + Duration::from_millis(50)));
        rows.swap(0, 1);
        rows[0].done = 600;
        rows[1].done = 400;
        rows[1].staged = Some((1500, 3000));
        rt.sample_external(&mut rows, start + Duration::from_secs(2));
        let epic = rt.external_activity(&rows[0]).unwrap();
        assert!(epic.network_available && !epic.disk_available);
        assert_eq!((epic.received, rows[0].speed), (600, 300));
        let steam = rt.external_activity(&rows[1]).unwrap();
        assert!(steam.network_available && steam.disk_available);
        assert_eq!(steam.history().next(), Some((0., 200, 500)));
        rt.sample_external(&mut rows, start + Duration::from_secs(3));
        let steam = rt.external_activity(&rows[1]).unwrap();
        assert_eq!(
            (rows[1].speed, steam.file_rate(), steam.peak()),
            (0, 0, 200)
        );

        rows[1].phase = Phase::Staging;
        rows[1].done = 1500;
        rows[1].total = 3000;
        rt.sample_external(&mut rows, start + Duration::from_secs(4));
        assert_eq!(rt.external_activity(&rows[1]).unwrap().history().count(), 0);
        rows[1].done = 2000;
        rows[1].staged = Some((2000, 3000));
        rt.sample_external(&mut rows, start + Duration::from_secs(5));
        let steam = rt.external_activity(&rows[1]).unwrap();
        assert!(!steam.network_available && steam.disk_available);
        assert_eq!(
            (steam.received, rows[1].speed, steam.file_rate()),
            (0, 0, 500)
        );
    }

    #[test]
    fn sparse_client_writes_use_independent_intervals_and_expire_on_stall() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Steam(42))];
        for sec in 0..=8 {
            rows[0].done = sec / 2 * 200;
            rows[0].staged = Some((sec / 3 * 1500, 10_000));
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
            let sample = rt.external_activity(&rows[0]).unwrap();
            if sec >= 3 {
                assert_eq!(
                    (rows[0].speed, sample.file_rate(), sample.peak()),
                    (100, 500, 100)
                );
                assert_eq!(
                    sample.estimate(&rows[0]),
                    Some((rows[0].total - rows[0].done) / 100)
                );
            }
        }
        for sec in 9..=13 {
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
        }
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert_eq!(
            (rows[0].speed, sample.file_rate(), sample.peak()),
            (0, 0, 100)
        );
        assert_eq!(sample.estimate(&rows[0]), None);
    }

    #[test]
    fn intermittent_client_fields_only_rebase_the_missing_counter() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Epic("orbit".into()))];
        for sec in 0..=1 {
            rows[0].done = sec * 100;
            rows[0].staged = Some((sec * 300, 10_000));
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
        }
        rows[0].staged = None;
        rt.sample_external(&mut rows, start + Duration::from_millis(1200));
        assert!(!rt.external_activity(&rows[0]).unwrap().disk_available);
        rows[0].done = 200;
        rows[0].staged = Some((5000, 10_000));
        rt.sample_external(&mut rows, start + Duration::from_secs(2));
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert_eq!((rows[0].speed, sample.peak()), (100, 100));
        assert!(!sample.disk_available);

        for sec in 3..=4 {
            rows[0].download_counter = sec == 4;
            rows[0].done = if sec == 4 { 800_000 } else { 0 };
            rows[0].staged = Some((5000 + (sec - 2) * 300, 10_000));
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
            let sample = rt.external_activity(&rows[0]).unwrap();
            assert!(!sample.network_available);
            assert_eq!(
                (rows[0].speed, sample.file_rate(), sample.peak()),
                (0, 300, 100)
            );
            assert_eq!(sample.estimate(&rows[0]), None);
        }
    }

    #[test]
    fn stage_eta_uses_remaining_file_bytes_and_measured_write_intervals() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Epic("orbit".into()))];
        rows[0].phase = Phase::Staging;
        rows[0].done = rows[0].total;
        for sec in 0..=4 {
            rows[0].staged = Some((sec / 3 * 1500, 10_000));
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
        }
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert_eq!((rows[0].speed, sample.file_rate()), (0, 500));
        assert_eq!(sample.estimate(&rows[0]), Some(17));
    }

    #[test]
    fn a_missing_baseline_never_becomes_a_peak_and_eta_expires_on_stall() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Steam(42))];
        rows[0].download_counter = false;
        rt.sample_external(&mut rows, start);
        rows[0].download_counter = true;
        rows[0].done = 800_000;
        rt.sample_external(&mut rows, start + Duration::from_secs(1));
        assert_eq!(rt.external_activity(&rows[0]).unwrap().peak(), 0);
        rows[0].done += 10_000;
        rt.sample_external(&mut rows, start + Duration::from_secs(2));
        let current = |rt: &Runtime| rt.external_activity(&rows[0]).unwrap().estimate(&rows[0]);
        assert_eq!(current(&rt), Some(19));
        for n in 3..=7 {
            rt.sample_external(&mut rows, start + Duration::from_secs(n));
            let eta = rt.external_activity(&rows[0]).unwrap().estimate(&rows[0]);
            assert_eq!(eta.is_some(), n < 7);
        }
        rows[0].phase = Phase::Staging;
        rows[0].staged = Some((10, 100));
        rows[0].done = 10;
        rows[0].total = 100;
        rt.sample_external(&mut rows, start + Duration::from_secs(8));
        rows[0].staged = Some((20, 100));
        rows[0].done = 20;
        rt.sample_external(&mut rows, start + Duration::from_secs(9));
        assert_eq!(
            rt.external_activity(&rows[0]).unwrap().estimate(&rows[0]),
            Some(8)
        );
    }

    #[test]
    fn external_history_expires_and_cannot_cross_profiles_or_native_jobs() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Steam(42))];
        for sec in 0..=70 {
            rows[0].done = sec * 100;
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
        }
        let sample = rt.external_activity(&rows[0]).unwrap();
        assert_eq!(sample.history().count(), 61);
        assert_eq!(sample.history().next(), Some((60., 100, 0)));
        rt.profile_key += 1;
        assert!(rt.external_activity(&rows[0]).is_none());
        rt.sample_external(&mut rows, start + Duration::from_secs(71));
        assert_eq!(rt.external_activity(&rows[0]).unwrap().peak(), 0);
        rows[0].logical_speed = Some(0);
        assert!(rt.external_activity(&rows[0]).is_none());
        rows[0].logical_speed = None;
        rt.sample_external(&mut [], start + Duration::from_secs(72));
        assert!(rt.external_activity(&rows[0]).is_none());
    }

    #[test]
    fn external_history_discards_resets_and_sleep_instead_of_sampling_a_jump() {
        let mut rt = Runtime::default();
        let start = Instant::now();
        let mut rows = [downloading(Target::Steam(42))];
        for (sec, done, files, build) in [
            (0, 0, 0, 1),
            (1, 200, 300, 1),
            (2, 50, 400, 1),
            (3, 60, 10, 1),
            (4, 90, 50, 2),
            (14, 900, 600, 2),
        ] {
            rows[0].done = done;
            rows[0].staged = Some((files, 5000));
            rows[0].build = build;
            rt.sample_external(&mut rows, start + Duration::from_secs(sec));
            let sample = rt.external_activity(&rows[0]).unwrap();
            if sec == 1 {
                assert_eq!(sample.peak(), 200);
            } else {
                assert_eq!(
                    (sample.peak(), sample.history().count(), rows[0].speed),
                    (0, 0, 0)
                );
            }
        }
        rows[0].phase = Phase::Paused;
        rt.sample_external(&mut rows, start + Duration::from_secs(15));
        rows[0].phase = Phase::Downloading;
        assert!(rt.external_activity(&rows[0]).is_none());
    }

    #[test]
    fn rust_preflight_clock_keeps_total_across_passes_and_tracks_each_counter() {
        use crate::library::downloads::LocalCheck;
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), None);
        row.native_update = true;
        p.total.store(1000, Ordering::Relaxed);
        let mut tick = |sec| {
            sample.update(&mut row, &p, start + Duration::from_secs(sec));
            sample.check_time(&row)
        };
        assert_eq!(tick(0), Some((0, 0)));
        assert_eq!(tick(2), Some((2, 2)));
        p.processed.store(10, Ordering::Relaxed);
        assert_eq!(tick(3), Some((3, 0)));
        p.verified(20);
        assert_eq!(tick(4), Some((4, 0)));
        // The raw scan moves even when the displayed confirmed position is ahead.
        p.scanning.store(5, Ordering::Relaxed);
        assert_eq!(tick(5), Some((5, 0)));
        p.network.store(7, Ordering::Relaxed);
        assert_eq!(tick(6), Some((6, 0)));
        p.check_position(LocalCheck::Saved, 1, 100);
        assert_eq!(tick(7), Some((7, 0)));
        p.check_position(LocalCheck::Blocks, 1, 100);
        assert_eq!(tick(8), Some((8, 0)));
        p.check_position(LocalCheck::Blocks, 2, 100);
        assert_eq!(tick(9), Some((9, 0)));
        assert_eq!(tick(11), Some((11, 2)));
        assert_eq!(tick(19), Some((0, 0)));
    }

    #[test]
    fn rust_preflight_clock_stays_with_the_native_attempt_and_resets_on_exit() {
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), None);
        row.native_update = true;
        sample.update(&mut row, &p, start);
        sample.update(&mut row, &p, start + Duration::from_secs(2));
        assert_eq!(sample.check_time(&row), Some((2, 2)));
        let mut other = row.clone();
        other.target = Target::Steam(7);
        assert_eq!(sample.check_time(&other), None);
        for phase in [Phase::Paused, Phase::Downloading, Phase::Staging] {
            other = row.clone();
            other.phase = phase;
            assert_eq!(sample.check_time(&other), None);
        }
        p.stop.store(true, Ordering::Release);
        assert_eq!(sample.check_time(&row), None);
        let next = super::super::tests::progress();
        next.total.store(1000, Ordering::Relaxed);
        sample.update(&mut row, &next, start + Duration::from_secs(3));
        assert_eq!(sample.check_time(&row), Some((0, 0)));
        next.received(1);
        sample.update(&mut row, &next, start + Duration::from_millis(3100));
        assert_eq!(sample.check_time(&row), None);
        next.fetching.store(false, Ordering::Release);
        sample.update(&mut row, &next, start + Duration::from_secs(4));
        assert_eq!(sample.check_time(&row), Some((0, 0)));
        next.set_download_bytes(0);
        sample.update(&mut row, &next, start + Duration::from_secs(5));
        assert!(row.applying_changes());
        assert_eq!(sample.check_time(&row), None);
    }

    #[test]
    fn rust_preflight_clock_requires_a_patch_or_a_real_local_check() {
        let p = super::super::tests::progress();
        let now = Instant::now();
        let mut sample = Sample::start(now);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), None);
        p.total.store(1000, Ordering::Relaxed);
        sample.update(&mut row, &p, now);
        assert_eq!(sample.check_time(&row), None);
        p.check_position(crate::library::downloads::LocalCheck::Reuse, 4, 10);
        sample.update(&mut row, &p, now);
        assert_eq!(sample.check_time(&row), Some((0, 0)));
        row.external_update = true;
        assert_eq!(sample.check_time(&row), None);
    }

    #[test]
    fn rust_preflight_displays_checked_position_without_inflating_download_or_receipt() {
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        row.native_update = true;
        let size = 56_676_558_728;
        p.total.store(size, Ordering::Relaxed);
        p.verified(200_000_000);
        // Rereading the same physical data is not double progress.
        p.processed.store(3_000_000_000, Ordering::Relaxed);
        p.scanning.store(1_200_000_000, Ordering::Relaxed);
        sample.update(&mut row, &p, start + Duration::from_secs(1));
        assert_eq!(row.local_counts(), Some((1_200_000_000, size)));
        assert_eq!(row.done, 200_000_000);
        assert_eq!(row.display_counts(), (0, 0));
        assert_eq!(
            (row.speed, sample.received, sample.estimate(&row)),
            (0, 0, None)
        );
        p.verified(1_000_000_000);
        sample.update(&mut row, &p, start + Duration::from_millis(1100));
        assert_eq!(row.local_counts(), Some((1_200_000_000, size)));
        p.set_download_bytes(135_040_212);
        p.begin_depot();
        sample.update(&mut row, &p, start + Duration::from_secs(2));
        assert_eq!(row.local_counts(), None);
        assert_eq!(row.display_counts(), (0, 135_040_212));
        p.downloaded(135_040_212);
        sample.update(&mut row, &p, start + Duration::from_secs(3));
        assert!(row.applying_changes());
        assert_eq!(row.local_counts(), None);
        assert_eq!(row.display_counts(), (0, 0));

        p.apply_plan
            .set((3_000_000_000, 800_000_000.into()))
            .unwrap();
        p.processed.fetch_add(400_000_000, Ordering::Relaxed);
        sample.update(&mut row, &p, start + Duration::from_secs(4));
        assert_eq!(row.local_counts(), Some((400_000_000, 800_000_000)));
        p.begin_publication().unwrap();
        p.processed.fetch_add(400_000_000, Ordering::Relaxed);
        sample.update(&mut row, &p, start + Duration::from_secs(5));
        assert_eq!(row.local_counts(), Some((800_000_000, 800_000_000)));
        assert_eq!(row.display_counts(), (0, 0));
        assert_eq!(sample.estimate(&row), None);
    }

    #[test]
    fn rust_preflight_distinguishes_server_wait_and_disk_application_from_bytes() {
        use crate::library::downloads::LocalCheck;
        let p = super::super::tests::progress();
        let now = Instant::now();
        let mut sample = Sample::start(now);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        row.native_update = true;
        for (loaded, count) in [(0, 0), (1, 5), (5, 5)] {
            p.check_position(LocalCheck::Manifest, loaded, count);
            sample.update(&mut row, &p, now);
            assert_eq!(
                row.local_check_label(),
                Some("Получаем список файлов")
            );
            assert_eq!(row.local_counts(), None);
            assert_eq!(row.staged, None);
            assert_eq!(row.display_counts(), (0, 0));
            assert_eq!(
                sample.check.as_ref().unwrap().position.cursor,
                Some((loaded, count))
            );
        }
        p.total.store(56_000, Ordering::Relaxed);
        p.set_download_bytes(1000);
        p.begin_depot();
        p.downloaded(1000);
        p.check_position(LocalCheck::Reuse, 400, 800);
        sample.update(&mut row, &p, now);
        assert!(row.applying_changes());
        assert_eq!(row.local_counts(), Some((400, 800)));
        assert_eq!(row.payload, Some((1000, 1000)));
        assert_eq!(row.done, 0);
        p.reserve_apply_reads(300).unwrap();
        sample.update(&mut row, &p, now);
        assert_eq!(row.local_counts(), Some((0, 300)));
    }

    #[test]
    fn rust_preflight_exposes_each_disk_pass_without_changing_the_receipt() {
        use crate::library::downloads::LocalCheck;
        let p = super::super::tests::progress();
        let now = Instant::now();
        let mut sample = Sample::start(now);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        row.native_update = true;
        p.total.store(56_000, Ordering::Relaxed);
        p.scanning.store(56_000, Ordering::Relaxed);
        p.verified(48_000);
        for (pass, done, total, name) in [
            (LocalCheck::Saved, 500, 3000, "Проверка кэша"),
            (LocalCheck::Blocks, 2000, 8000, "Сверка блоков"),
            (LocalCheck::Reuse, 125, 500, "Сборка из файлов"),
        ] {
            p.check_position(pass, done, total);
            sample.update(&mut row, &p, now);
            assert_eq!(row.local_check_label(), Some(name));
            assert_eq!(row.local_counts(), Some((done, total)));
            assert_eq!((row.done, row.total), (48_000, 56_000));
            assert_eq!(row.display_counts(), (0, 0));
        }
        p.set_download_bytes(1000);
        p.begin_depot();
        sample.update(&mut row, &p, now);
        assert_eq!(row.local_check_label(), None);
        assert_eq!(row.display_counts(), (0, 1000));
    }

    #[test]
    fn steam_patch_eta_uses_confirmed_payload_not_disk_work_or_retries() {
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), None);
        row.native_update = true;
        p.total.store(56_000_000_000, Ordering::Relaxed);
        p.verified(55_000_000_000);
        sample.update(&mut row, &p, start + Duration::from_secs(1));
        assert_eq!((row.phase, row.payload), (Phase::Verifying, None));
        assert_eq!(sample.estimate(&row), None);

        p.set_download_bytes(140_000_000);
        p.begin_depot();
        p.received(60_000_000);
        p.downloaded(35_000_000);
        p.advance(200_000_000);
        sample.update(&mut row, &p, start + Duration::from_secs(2));
        assert_eq!((row.phase, row.speed), (Phase::Downloading, 60_000_000));
        assert_eq!((row.done, row.total), (55_200_000_000, 56_000_000_000));
        assert_eq!(row.display_counts(), (35_000_000, 140_000_000));
        assert_eq!(row.progress(), Some(0.25));
        assert_eq!(sample.estimate(&row), Some(3));
        p.received(105_000_000);
        p.downloaded(105_000_000);
        sample.update(&mut row, &p, start + Duration::from_secs(3));
        assert_eq!(row.phase, Phase::Verifying);
        assert_eq!(row.display_counts(), (0, 0));
        assert_eq!(Queue::default().label(&row), "Применение изменений");
        assert_eq!(sample.estimate(&row), None);
        assert_eq!(sample.received, 165_000_000);
    }

    #[test]
    fn patch_without_a_compressed_size_has_no_file_based_eta_or_fraction() {
        let meter = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), None);
        row.native_update = true;
        meter.total.store(100 << 30, Ordering::Relaxed);
        meter.begin_depot();
        meter.received(16 << 20);
        meter.advance(32 << 20);
        sample.update(&mut row, &meter, start + Duration::from_secs(1));
        assert_eq!((row.phase, row.speed), (Phase::Downloading, 16 << 20));
        assert_eq!(row.display_counts(), (0, 0));
        assert_eq!(
            (row.progress(), row.eta(), sample.estimate(&row)),
            (None, None, None)
        );
    }

    #[test]
    fn fully_reused_steam_plan_stays_local_until_publication() {
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), None);
        row.native_update = true;
        p.total.store(500, Ordering::Relaxed);
        p.set_download_bytes(0);
        p.begin_depot();
        p.advance(80);
        sample.update(&mut row, &p, start + Duration::from_secs(1));
        assert_eq!((row.phase, row.payload), (Phase::Verifying, Some((0, 0))));
        assert_eq!(Queue::default().label(&row), "Применение изменений");
        assert_eq!(row.display_counts(), (0, 0));
        assert_eq!((sample.received, sample.estimate(&row)), (0, None));
        p.staging.store(true, Ordering::Release);
        sample.update(&mut row, &p, start + Duration::from_secs(2));
        assert_eq!(row.phase, Phase::Staging);
        assert_eq!(Queue::default().label(&row), "Применение изменений");
        assert!(row.progress().is_none());
    }

    #[test]
    fn a_local_depot_cannot_inherit_the_previous_network_phase() {
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(42), String::new(), None);
        p.total.store(10_000_000, Ordering::Relaxed);
        p.begin_depot();
        p.received(500);
        p.advance(2000);
        sample.update(&mut row, &p, start + Duration::from_secs(1));
        assert_eq!((row.phase, row.speed), (Phase::Downloading, 500));
        p.begin_depot();
        p.advance(8000);
        sample.update(&mut row, &p, start + Duration::from_millis(1100));
        assert_eq!(
            (row.phase, row.speed, row.eta()),
            (Phase::Verifying, 0, None)
        );
        sample.update(&mut row, &p, start + Duration::from_secs(2));
        assert_eq!(sample.file_rate(), 8000);
        assert_eq!(row.logical_speed, Some(0));
        assert_eq!(sample.received, 500);
        p.received(120);
        sample.update(&mut row, &p, start + Duration::from_secs(3));
        assert_eq!((row.phase, row.speed), (Phase::Downloading, 120));
        assert!(sample.network_available && sample.disk_available);
        assert_eq!(sample.peak(), 500);
    }

    #[test]
    fn history_uses_actual_intervals_expires_and_resets_after_sleep() {
        let p = super::super::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        let mut row = Transfer::pending(Target::Steam(42), String::new(), None);
        p.total.store(10_000_000, Ordering::Relaxed);
        for n in 1..=140 {
            p.received(500);
            p.advance(2000);
            sample.update(&mut row, &p, start + Duration::from_millis(n * 500));
        }
        assert_eq!(sample.history().count(), 61);
        assert_eq!(sample.history().next(), Some((60., 1000, 4000)));
        assert_eq!(sample.received, 70_000);
        sample.update(&mut row, &p, start + Duration::from_secs(90));
        assert_eq!(sample.history().count(), 0);
        assert_eq!(sample.peak(), 0);
        assert_eq!((row.speed, row.logical_speed), (0, Some(0)));
        assert_eq!(sample.received, 70_000);
    }
}
