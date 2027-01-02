//! Read-only snapshots of download state recorded by the two clients.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Waiting,
    Downloading,
    Staging,
    Verifying,
    Paused,
    Queued,
    Update,
}
pub(crate) fn fraction(done: u64, total: u64) -> f32 {
    // Adjacent byte counts in a large download can round to the same f32.
    if total == 0 {
        0.
    } else if done < total {
        (done as f32 / total as f32).min(1. - f32::EPSILON)
    } else {
        1.
    }
}
pub(crate) fn percent(fraction: f32) -> String {
    if fraction > 0. && fraction < 0.001 {
        "<0,1%".into()
    } else if fraction > 0.999 && fraction < 1. {
        ">99,9%".into()
    } else {
        format!("{:.1}%", fraction * 100.).replace('.', ",")
    }
}
pub(crate) fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} ГБ", n as f64 / 1e9).replace('.', ",")
    } else if n >= 1_000_000 {
        format!("{:.1} МБ", n as f64 / 1e6).replace('.', ",")
    } else if n >= 1000 {
        format!("{} КБ", n / 1000)
    } else {
        format!("{n} Б")
    }
}

/// Rates and transfer counters stay in bytes. Only network labels change unit.
pub(crate) fn rate_label(bytes_per_sec: u64, bits: bool) -> String {
    if bytes_per_sec == 0 {
        return if bits { "0 Мбит/с" } else { "0 МБ/с" }.into();
    }
    if !bits {
        return format!("{}/с", bytes(bytes_per_sec));
    }
    let bps = u128::from(bytes_per_sec) * 8;
    if bps >= 1_000_000_000 {
        format!("{:.2} Гбит/с", bps as f64 / 1e9).replace('.', ",")
    } else if bps >= 1_000_000 {
        format!("{:.1} Мбит/с", bps as f64 / 1e6).replace('.', ",")
    } else if bps >= 1_000 {
        format!("{} Кбит/с", bps / 1_000)
    } else {
        format!("{bps} бит/с")
    }
}

impl Prefs {
    pub(crate) fn download_limit_label(&self) -> String {
        match self.download_mbps {
            0 => "Без лимита".into(),
            n if self.network_bits => format!("{} Мбит/с", u64::from(n) * 8),
            n => format!("{n} МБ/с"),
        }
    }
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Ожидает подтверждения",
            Self::Downloading => "Скачивание",
            Self::Staging => "Установка",
            Self::Verifying => "Проверка",
            Self::Paused => "На паузе",
            Self::Queued => "В очереди",
            Self::Update => "Доступно обновление",
        }
    }
    pub fn command(self) -> (&'static str, &'static str) {
        match self {
            Self::Waiting => ("Открыть", "external"),
            Self::Downloading => ("Пауза", "pause"),
            Self::Update => ("Обновить", "download"),
            Self::Paused => ("Продолжить", "play"),
            Self::Queued => ("Скачать", "download"),
            _ => ("Загрузки", "download"),
        }
    }
}
/// Temporary work during patch planning. Never persisted as a download or receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalCheck {
    Manifest,
    Saved,
    Blocks,
    Reuse,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub(crate) local_check: Option<LocalCheck>,
    pub staged: Option<(u64, u64)>,
    // Native jobs retain logical files in done/total for resume.
    // Only confirmed, compressed chunks advance this separate download plan.
    pub payload: Option<(u64, u64)>,
    // Updating or repairing an existing DASH-managed installation.
    // Its manifest describes the whole game, never the size of the patch.
    pub native_update: bool,
    // Keep the original client counters for rate sampling even while the
    // displayed patch switches from network work to local application.
    pub(crate) external_update: bool,
    external_download_complete: bool,
    // Steam stores a UTC epoch. Check it at display time even on a cached ACF.
    pub scheduled_at: Option<u64>,
    // An absent external counter must not be used as a measured zero baseline.
    pub download_counter: bool,
    pub target: Target,
    pub title: String,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub speed: u64,
    // Last client-wide observation, attributed only to a single active game.
    pub(crate) steam_rate: Option<(u64, u64)>,
    // Native jobs count installed bytes separately from the received payload.
    // External snapshots only supply one counter for both rates.
    pub logical_speed: Option<u64>,
    pub build: u64,
    pub disk: Option<char>,
    pub requested: Option<std::time::Instant>,
}
impl Transfer {
    pub(crate) fn steam_rate_sample(&self) -> Option<(u64, u64)> {
        let (rate, at) = self.steam_rate?;
        let age = now().checked_sub(at)?;
        (matches!(self.target, Target::Steam(_)) && self.phase == Phase::Downloading
            && self.requested.is_none() && rate > 0 && age <= 65).then_some((rate, age))
    }

    pub(crate) fn is_steam_component(&self) -> bool {
        matches!(self.target, Target::Steam(steam::COMMON_REDISTRIBUTABLES))
    }

    pub fn pending(target: Target, title: String, disk: Option<char>) -> Self {
        Self {
            target,
            staged: None,
            payload: None,
            native_update: false,
            local_check: None,
            external_update: false,
            external_download_complete: false,
            scheduled_at: None,
            download_counter: true,
            title,
            phase: Phase::Waiting,
            done: 0,
            total: 0,
            speed: 0,
            steam_rate: None,
            logical_speed: None,
            build: 0,
            disk,
            requested: Some(std::time::Instant::now()),
        }
    }
    #[cfg(test)]
    pub fn cancellable(&self) -> bool {
        !matches!(self.target, Target::Steam(_))
            && matches!(
                self.phase,
                Phase::Waiting | Phase::Queued | Phase::Paused | Phase::Downloading
            )
    }
    pub fn eta(&self) -> Option<u64> {
        // The wire rate includes retries. Only Sample knows the rate of
        // confirmed chunks for a native download plan.
        if self.native_update || self.payload.is_some() || self.applying_changes() {
            return None;
        }
        let rate = self.logical_speed.unwrap_or(self.speed);
        (self.phase == Phase::Downloading && rate > 0 && self.total > self.done)
            .then(|| (self.total - self.done).div_ceil(rate))
    }
    #[cfg(test)]
    pub fn keep_waiting(&self, now: std::time::Instant, next: &[Transfer]) -> bool {
        self.requested
            .is_some_and(|t| now.saturating_duration_since(t).as_secs() < 120)
            && !next.iter().any(|r| r.matches(&self.target))
    }
    pub fn matches(&self, target: &Target) -> bool {
        Self::matches_target(&self.target, target)
    }

    // Older Epic reports may carry only the artifact name. Never merge
    // distinct fully qualified copies just because that last field matches.
    pub(crate) fn matches_target(left: &Target, right: &Target) -> bool {
        match (left, right) {
            (Target::Epic(a), Target::Epic(b)) => {
                a == b
                    || (!a.contains(':') || !b.contains(':'))
                        && a.rsplit(':').next() == b.rsplit(':').next()
            }
            _ => left == right,
        }
    }
    pub(crate) fn is_patch(&self) -> bool {
        self.native_update || self.external_update
    }

    pub(crate) fn applying_changes(&self) -> bool {
        if !self.is_patch() {
            return false;
        }
        match self.phase {
            Phase::Staging => true,
            Phase::Verifying | Phase::Downloading if self.native_update => self.payload.map_or(
                self.phase == Phase::Verifying && self.total > 0 && self.done == self.total,
                |(done, total)| done == total,
            ),
            Phase::Verifying | Phase::Downloading => self.external_download_complete,
            _ => false,
        }
    }

    pub(crate) fn local_check_label(&self) -> Option<&'static str> {
        if self.phase != Phase::Verifying || self.applying_changes() {
            return None;
        }
        Some(match self.local_check? {
            LocalCheck::Manifest => "Получаем список файлов",
            LocalCheck::Saved => "Проверка кэша",
            LocalCheck::Blocks => "Сверка блоков",
            LocalCheck::Reuse => "Сборка из файлов",
        })
    }

    pub(crate) fn active_payload(&self) -> Option<(u64, u64)> {
        self.payload.filter(|&(_, total)| {
            total > 0
                && matches!(
                    self.phase,
                    Phase::Downloading | Phase::Queued | Phase::Paused
                )
        })
    }
    /// Local work only, never a network estimate. ACF BytesStaged does not
    /// measure verification. Native patch verification has a separate cursor.
    pub(crate) fn local_counts(&self) -> Option<(u64, u64)> {
        if self.local_check == Some(LocalCheck::Manifest) {
            return None;
        }
        let counts = match self.phase {
            Phase::Verifying if self.native_update && self.applying_changes() => self.staged,
            Phase::Verifying if self.logical_speed.is_some() && !self.applying_changes() => {
                self.staged.or(Some((self.done, self.total)))
            }
            Phase::Staging => self.staged,
            _ => None,
        };
        counts.filter(|&(done, total)| total != 0 && done <= total)
    }

    pub(crate) fn display_counts(&self) -> (u64, u64) {
        if self.applying_changes() {
            (0, 0)
        } else if self.native_update {
            self.active_payload().unwrap_or_default()
        } else {
            (self.done, self.total)
        }
    }
    pub(crate) fn displays_files(&self, native: bool) -> bool {
        !self.is_patch() && (native || matches!(self.phase, Phase::Verifying | Phase::Staging))
    }
    pub(crate) fn count_label(&self, native: bool) -> &'static str {
        if self.is_patch() {
            "Патч"
        } else if self.displays_files(native) {
            "Файлы"
        } else {
            "Сеть"
        }
    }
    pub fn progress(&self) -> Option<f32> {
        let (done, total) = self.display_counts();
        (total > 0
            && !matches!(self.phase, Phase::Update | Phase::Waiting)
            && !(done == 0
                && !self.native_update
                && matches!(
                    self.phase,
                    Phase::Downloading | Phase::Queued | Phase::Staging | Phase::Paused
                )))
        .then(|| fraction(done, total))
    }
    #[cfg(test)]
    pub fn sample(&mut self, previous: &Self, seconds: f64) {
        if self.phase == Phase::Downloading
            && previous.phase == self.phase
            && self.download_counter
            && previous.download_counter
            && self.total == previous.total
            && seconds > 0.
        {
            self.speed = (self.done.saturating_sub(previous.done) as f64 / seconds) as u64;
        }
    }
}
fn steam_entry(data: &str) -> Option<Transfer> {
    let (mut id, mut title, mut flags, mut done, mut total, mut staged, mut size) =
        (0, String::new(), 0u32, 0, 0, None, 0);
    let mut build = 0;
    let mut scheduled_at = None;
    let mut download_counter = false;
    let mut download_size_known = false;
    steam::visit(data, |stack, k, v| {
        if stack.len() == 1 && stack[0].eq_ignore_ascii_case("AppState") {
            let n = v.parse::<u64>().unwrap_or_default();
            match k {
                "appid" => id = n as u32,
                "name" => title = v.into(),
                "StateFlags" => flags = n as u32,
                "BytesToDownload" => {
                    total = n;
                    download_size_known = v.parse::<u64>().is_ok();
                }
                "BytesDownloaded" => {
                    if let Ok(value) = v.parse::<u64>() {
                        done = value;
                        download_counter = true;
                    }
                }
                "BytesToStage" => size = n,
                "TargetBuildID" => build = n,
                "ScheduledAutoUpdate" if n != 0 => scheduled_at = Some(n),
                "BytesStaged" => staged = v.parse::<u64>().ok(),
                _ => {}
            }
        }
    });
    if id == 0 || title.is_empty() {
        return None;
    }
    if total > 0 && done > total {
        // A stale counter from another build cannot establish a rate or
        // prove that this payload has finished.
        done = 0;
        download_counter = false;
    }
    // UpdateStarted (1024) stays set while Steam verifies or commits files.
    // A simultaneous Downloading + Staging state still has two live counters.
    let network_pending = done < total || total == 0 && (size == 0 || done > 0);
    let complete = download_size_known && download_counter && done == total;
    let phase = if flags & 512 != 0 {
        Phase::Paused
    } else if flags & 131072 != 0 && network_pending {
        Phase::Downloading
    } else if flags & 65536 != 0 {
        // A completed payload is not the fraction of files verified.
        (done, total) = (0, 0);
        download_counter = false;
        Phase::Verifying
    } else if flags & (262144 | 524288) != 0 || flags & (1024 | 131072) != 0 && !network_pending {
        done = staged.filter(|&n| n <= size).unwrap_or_default();
        total = size;
        download_counter = false;
        Phase::Staging
    } else if flags & 1024 != 0 {
        Phase::Downloading
    } else if flags & 6 == 6 && done == 0 && flags & 256 == 0 {
        Phase::Update
    } else if flags & (256 | 1048576) != 0 || done > 0 && done < total && flags & 2 != 0 {
        Phase::Queued
    } else if flags & 2 != 0 && flags & 4 != 0 {
        Phase::Update
    } else if flags & 2 != 0 {
        Phase::Queued
    } else {
        return None;
    };
    if phase == Phase::Update && done != 0 {
        // Installed games can retain the finished previous build's counters
        // until Steam computes a fresh update plan.
        (done, total) = (0, 0);
        staged = None;
        download_counter = false;
    }
    Some(Transfer {
        target: Target::Steam(id),
        payload: None,
        native_update: false,
        local_check: None,
        external_update: flags & 4 != 0,
        external_download_complete: complete && matches!(phase, Phase::Staging | Phase::Verifying),
        staged: staged.filter(|&n| size > 0 && n <= size).map(|n| (n, size)),
        scheduled_at,
        download_counter,
        disk: None,
        requested: None,
        build,
        title,
        phase,
        total,
        done,
        speed: 0,
        steam_rate: None,
        logical_speed: None,
    })
}
fn epic_entry(row: &Value) -> Option<Transfer> {
    let keys = [row, &row["appId"], &row["key"]];
    let names = ["artifactId", "appName", "AppName"];
    let app = names.into_iter().find_map(|field| {
        keys.into_iter()
            .find_map(|key| key[field].as_str().filter(|s| !s.is_empty()))
    })?;
    // Two catalogs can use the same artifact (for example "win"). Only
    // join fields belonging to the very same identity in the queue or .item.
    let target = keys
        .into_iter()
        .filter(|key| names.into_iter().any(|field| key[field] == app))
        .find_map(|key| {
            let namespace = ["namespace", "namespaceId", "NamespaceId", "CatalogNamespace"]
                .into_iter()
                .find_map(|k| key[k].as_str().filter(|s| !s.is_empty()))?;
            let item = ["itemId", "ItemId", "catalogItemId", "CatalogItemId"]
                .into_iter()
                .find_map(|k| key[k].as_str().filter(|s| !s.is_empty()))?;
            (!app.contains(':') && !namespace.contains(':') && !item.contains(':'))
                .then(|| format!("{namespace}:{item}:{app}"))
        })
        .unwrap_or_else(|| app.to_owned());
    let title = ["displayName", "DisplayName", "title"]
        .into_iter()
        .find_map(|f| row[f].as_str())
        .unwrap_or(app);
    let state = text(&row["state"]).to_ascii_lowercase();
    let phase = match state.as_str() {
        "complete" | "completed" | "canceled" | "cancelled" => return None,
        "paused" => Phase::Paused,
        "downloading" | "active" | "updating" => Phase::Downloading,
        "verifying" => Phase::Verifying,
        "installing" | "patching" | "applying" => Phase::Staging,
        "updaterequired" => Phase::Update,
        _ if row["paused"] == true => Phase::Paused,
        _ => Phase::Queued,
    };
    let counter = |key: &str| {
        [row.get(key), row["progress"].get(key)]
            .into_iter()
            .flatten()
            .find_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
    };
    let update = matches!(state.as_str(), "updating" | "patching" | "updaterequired")
        || row["isUpdate"] == true
        || row["bIsUpdate"] == true
        || ["operation", "type"].into_iter().any(|key| {
            row[key]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("update"))
        });
    // EGL may report totalBytes for the entire game alongside a small
    // network patch. Prefer a complete pair and never combine maxima from
    // different counters. Explicit zero is a valid download plan.
    let network = [
        (counter("bytesDownloaded"), counter("bytesToDownload")),
        (counter("BytesDownloaded"), counter("BytesToDownload")),
        (counter("downloadedBytes"), counter("downloadSize")),
    ];
    let (transferred, size) = network
        .into_iter()
        .find(|(done, total)| done.is_some() && total.is_some())
        .or_else(|| network.into_iter().find(|(_, total)| total.is_some()))
        .unwrap_or_else(|| {
            let done = network.into_iter().find_map(|(n, _)| n);
            (done, if update { None } else { counter("totalBytes") })
        });
    let transferred = transferred.filter(|&n| size.is_none_or(|total| n <= total));
    let done = transferred.unwrap_or_default();
    let total = size.unwrap_or_default();
    let phase = if phase == Phase::Queued && state.is_empty() && done > 0 && done < total {
        Phase::Downloading
    } else {
        phase
    };
    // Do not infer bytes written from compressed network bytes. Only
    // pair counters for the same unit and stage, even when a key is zero.
    let pair = |done: &str, total: &str| {
        counter(done)
            .zip(counter(total))
            .filter(|&(n, size)| size > 0 && n <= size)
    };
    let staged = pair("installedBytes", "installSize")
        .or_else(|| pair("bytesInstalled", "bytesToInstall"))
        .or_else(|| pair("BytesInstalled", "BytesToInstall"));
    let (done, total) = match phase {
        Phase::Staging => staged.unwrap_or_default(),
        Phase::Verifying => (0, 0),
        _ => (done, total),
    };
    Some(Transfer {
        title: title.into(),
        target: Target::Epic(target),
        staged,
        payload: None,
        native_update: false,
        local_check: None,
        external_update: update,
        external_download_complete: transferred
            .zip(size)
            .is_some_and(|(done, total)| total > 0 && done == total),
        scheduled_at: None,
        download_counter: transferred.is_some(),
        requested: None,
        disk: ["installLocation", "InstallLocation", "installPath"]
            .iter()
            .filter_map(|&f| row[f].as_str())
            .find_map(|s| {
                let d = drive(Path::new(s));
                (d != '-').then_some(d)
            }),
        build: 0,
        phase,
        done,
        total,
        speed: 0,
        steam_rate: None,
        logical_speed: None,
    })
}
// ACF snapshots can lag a short patch by an entire download. Read only the
// current update's state changes. Never send status commands to the client.
#[derive(Default)]
struct ContentLog {
    root: PathBuf,
    rate: Option<(u64, u64)>,
    stamp: Option<(std::time::SystemTime, u64)>,
    states: HashMap<u32, (Phase, u64)>,
    sizes: HashMap<u32, (u64, u64)>,
}
impl ContentLog {
    const MAX_AGE: u64 = 600;

    fn refresh(&mut self, root: &Path) {
        use std::io::{Read, Seek, SeekFrom};
        if self.root != root {
            *self = Self { root: root.into(), ..Self::default() };
        }
        let path = root.join("logs/content_log.txt");
        let Ok(meta) = path.metadata() else {
            self.states.clear();
            self.sizes.clear();
            self.rate = None;
            self.stamp = None;
            return;
        };
        let Ok(time) = meta.modified() else { return };
        if time
            .elapsed()
            .is_ok_and(|age| age.as_secs() > Self::MAX_AGE)
        {
            self.states.clear();
            self.sizes.clear();
            self.rate = None;
            return;
        }
        if self.stamp == Some((time, meta.len())) {
            return;
        }
        let Ok(mut file) = fs::File::open(path) else {
            return;
        };
        let start = meta.len().saturating_sub(128 * 1024);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if file.take(128 * 1024).read_to_end(&mut bytes).is_err() {
            return;
        }
        // A patch may log hundreds of KiB of local chunk failures between
        // two counters. Keep the recent phase on append, not after rotation.
        if self.stamp.is_some_and(|(previous, size)| previous <= time && size < meta.len()) {
            let oldest = now().saturating_sub(Self::MAX_AGE);
            self.states.retain(|_, (_, at)| *at >= oldest);
            self.sizes.retain(|id, _| self.states.contains_key(id));
        } else {
            self.states.clear();
            self.sizes.clear();
            self.rate = None;
        }
        self.stamp = Some((time, meta.len()));
        self.parse(&String::from_utf8_lossy(&bytes));
    }
    fn parse(&mut self, text: &str) {
        let zone = jiff::tz::TimeZone::system();
        for line in text.lines() {
            let Some((date, event)) = line.split_once("] ") else { continue };
            // Steam writes local wall time to the log, while file times and
            // ScheduledAutoUpdate use UTC. Other apps can keep an old log fresh.
            let at = || {
                date.trim_start_matches('[')
                    .parse::<jiff::civil::DateTime>()
                    .ok()
                    .and_then(|dt| dt.to_zoned(zone.clone()).ok())
                    .and_then(|dt| dt.timestamp().as_second().try_into().ok())
                    .unwrap_or_default()
            };
            // Steam updates its ACF counters in batches. The content log
            // also reports aggregate network samples between checkpoints.
            let rate = event.strip_prefix("Current download rate: ")
                .and_then(|v| v.strip_suffix(" Mbps"))
                .or_else(|| {
                    event.strip_prefix("Increasing target number of download connections to ")?
                        .split_once("(rate was ")?.1.split_once(", now ")?.1.strip_suffix(')')
                });
            if let Some(rate) = rate {
                self.rate = rate.parse::<f64>().ok()
                    .filter(|n| n.is_finite() && *n > 0. && *n <= 1_000_000.)
                    .map(|n| ((n * 125_000.).round() as u64, at()));
                continue;
            }
            let Some((id, msg)) = event.strip_prefix("AppID ").and_then(|s| s.split_once(' ')) else {
                continue;
            };
            let Ok(id) = id.parse::<u32>() else { continue };
            if msg.starts_with("update started :") {
                self.sizes.remove(&id);
                let total = |kind: &str| {
                    msg.split_once(kind)?
                        .1
                        .split_once('/')?
                        .1
                        .split([',', ' '])
                        .next()?
                        .parse::<u64>()
                        .ok()
                };
                if let (Some(net), Some(disk)) = (total("download "), total("stage ")) {
                    self.sizes.insert(id, (net, disk));
                }
                self.states.insert(id, (Phase::Downloading, at()));
                continue;
            }
            if msg.starts_with("scheduler finished")
                || msg.starts_with("finished update")
                || msg.starts_with("App update changed : None")
            {
                self.sizes.remove(&id);
                self.states.remove(&id);
                continue;
            }
            if let Some(state) = msg.strip_prefix("App update changed : Running Update,") {
                let phase = if state.contains("Downloading") {
                    Phase::Downloading
                } else if state.contains("Staging") || state.contains("Committing") {
                    Phase::Staging
                } else if state.contains("Reconfiguring") || state.contains("Preallocating") {
                    Phase::Waiting
                } else if state.contains("Verifying") {
                    Phase::Verifying
                } else {
                    continue;
                };
                self.states.insert(id, (phase, at()));
            }
        }
    }
    fn apply_rate(&self, rows: &mut [Transfer], stamp: u64) {
        let Some((speed, at)) = self.rate else { return };
        if !stamp.checked_sub(at).is_some_and(|age| age <= 65) {
            return;
        }
        let mut active = rows.iter_mut().filter(|row| matches!(row.target, Target::Steam(_))
            && !row.is_steam_component() && row.phase == Phase::Downloading);
        let Some(row) = active.next() else { return };
        if active.next().is_some() { return; }
        let Target::Steam(id) = row.target else { return };
        if self.states.get(&id).is_some_and(|&(state, started)| state == Phase::Downloading && started <= at)
            && !self.states.iter().any(|(&other, &(phase, started))| {
                other != id && phase == Phase::Downloading
                    && stamp.saturating_sub(started) <= Self::MAX_AGE
                    && (other != steam::COMMON_REDISTRIBUTABLES || self.sizes.get(&other).is_some_and(|v| v.0 > 0))
            })
        {
            row.steam_rate = Some((speed, at));
        }
    }

    fn apply(&self, t: &mut Transfer, since: u64) {
        let Target::Steam(id) = t.target else { return };
        if t.phase == Phase::Paused {
            return;
        }
        let Some(&(state, at)) = self.states.get(&id) else {
            return;
        };
        // A log can still say Downloading while the ACF already reflects
        // completed network work. Never use a network total for staging.
        if at < since || t.phase == Phase::Staging && state == Phase::Downloading {
            return;
        }
        if let Some(&(net, _)) = self.sizes.get(&id) {
            if t.phase == Phase::Update && t.total > 0 && net != t.total {
                return;
            }
            if state == Phase::Downloading && t.total == 0 {
                t.total = net;
            }
        }
        if state == Phase::Staging {
            t.external_download_complete = true;
            // A log size is useful for the total, but is not a measured
            // BytesStaged counter and must not seed a disk speed.
            let size = if t.phase == Phase::Staging && t.total > 0 {
                t.total
            } else {
                self.sizes.get(&id).map_or(0, |s| s.1)
            };
            (t.done, t.total) = t.staged.unwrap_or((0, size));
            t.download_counter = false;
        } else if matches!(state, Phase::Verifying | Phase::Waiting) {
            (t.done, t.total) = (0, 0);
            t.download_counter = false;
        }
        t.phase = state;
    }
}
struct CachedManifest {
    stamp: std::time::SystemTime,
    len: u64,
    id: u32,
    order: usize,
    copy: steam::ManifestCopy,
    transfer: Option<Transfer>,
}

// Re-read only changed Steam metadata while polling the transfer page.
#[derive(Default)]
pub struct Tracker {
    content: ContentLog,
    manifests: HashMap<PathBuf, CachedManifest>,
}
#[cfg(any(test, feature = "previews"))]
pub fn snapshot(s: &Sources) -> Vec<Transfer> {
    let mut rows = Tracker::default().snapshot(s);
    rows.retain(|row| !row.is_steam_component());
    rows
}
impl Tracker {
    pub fn snapshot(&mut self, s: &Sources) -> Vec<Transfer> {
        self.snapshot_with(s, native::steam_client::downloads_may_run)
    }

    pub(super) fn snapshot_with(
        &mut self,
        s: &Sources,
        client: impl FnOnce(&Path) -> bool,
    ) -> Vec<Transfer> {
        let registry = (!cfg!(any(test, feature = "previews"))).then(crate::install::registry);
        self.snapshot_at(s, client, registry.as_deref())
    }

    fn snapshot_at(
        &mut self,
        s: &Sources,
        client: impl FnOnce(&Path) -> bool,
        registry: Option<&Path>,
    ) -> Vec<Transfer> {
        let mut old = std::mem::take(&mut self.manifests);
        let mut out = Vec::new();
        let mut interested = std::collections::HashSet::new();
        for lib in steam::libraries(s) {
            for (id, p) in steam::manifests(&lib) {
                let Ok(meta) = p.metadata() else { continue };
                let Ok(stamp) = meta.modified() else { continue };
                let mut entry = if let Some(prior) = old
                    .remove(&p)
                    .filter(|entry| entry.stamp == stamp && entry.len == meta.len())
                {
                    prior
                } else {
                    let Some(data) = steam::manifest(&p) else {
                        continue;
                    };
                    let Some(copy) = steam::tracked_manifest(&lib, id, &data) else {
                        continue;
                    };
                    CachedManifest {
                        stamp,
                        len: meta.len(),
                        id,
                        order: 0,
                        copy,
                        transfer: steam_entry(&data),
                    }
                };
                if let Some(t) = entry.transfer.as_mut() {
                    let d = drive(&lib);
                    t.disk = (d != '-').then_some(d);
                    interested.insert(id);
                }
                entry.order = self.manifests.len();
                self.manifests.insert(p, entry);
            }
        }
        // Use the same tie-breaker as steam::load. Include copies with no
        // pending transfer, but only probe IDs with a candidate transfer.
        let live = !interested.is_empty() && client(&s.steam);
        if live {
            #[cfg(not(any(test, feature = "previews")))]
            let active = native::steam_client::download_log_root();
            #[cfg(any(test, feature = "previews"))]
            let active: Option<PathBuf> = None;
            self.content.refresh(active.as_deref().unwrap_or(&s.steam));
        }
        let oldest_event = now().saturating_sub(ContentLog::MAX_AGE);
        let mut candidates: Vec<_> = self
            .manifests
            .values()
            .filter(|entry| interested.contains(&entry.id))
            .collect();
        candidates.sort_unstable_by_key(|row| (row.id, row.order));
        for copies in candidates.chunk_by(|a, b| a.id == b.id) {
            let Some(row) = copies
                .iter()
                .copied()
                .filter(|row| match &row.copy.directory {
                    Some(dir) => crate::install::is_local_folder(dir),
                    None => row.transfer.is_some(),
                })
                .reduce(|first, next| {
                    if next.copy.preferred_to(&first.copy, || live) {
                        next
                    } else {
                        first
                    }
                })
            else {
                continue;
            };
            if let Some(t) = &row.transfer {
                let mut current = t.clone();
                if live {
                    let modified = row.stamp.duration_since(UNIX_EPOCH).unwrap_or_default();
                    self.content
                        .apply(&mut current, modified.as_secs().max(oldest_event));
                } else if t.phase != Phase::Update {
                    if !row.copy.pending_update() {
                        continue;
                    }
                    // Closed Steam leaves in-progress counters in its last
                    // manifest. Retain the installed game's pending update only.
                    current.phase = Phase::Update;
                    current.staged = None;
                    current.done = 0;
                    current.total = 0;
                    current.download_counter = false;
                }
                // DASH publishes its record without modifying Steam's ACF.
                // Consult it outside the ACF cache and after live log events:
                // a running transfer always wins over a stale update offer.
                if current.phase == Phase::Update
                    && registry
                        .zip(row.copy.directory.as_deref())
                        .is_some_and(|(root, dir)| {
                            crate::install::Record::supersedes_steam_offer(
                                root, row.id, dir, current.build,
                            )
                        })
                {
                    continue;
                }
                out.push(current);
            }
        }
        // Only treat external EGL queue.json / incomplete .item records as active
        // blockers when EpicGamesLauncher is actually running; stale leftover files
        // from an aborted EGL session must never permanently lock DASH downloads.
        let egl_running = cfg!(any(test, feature = "previews"))
            || crate::native::process_running("EpicGamesLauncher.exe");
        if egl_running {
            let queue = json(&s.epic.join("download/queue.json"));
            let ops = &queue["operations"];
            let mut push = |v: &Value| {
                if let Some(row) = epic_entry(v) {
                    if !out.iter().any(|a| a.matches(&row.target)) {
                        out.push(row);
                    }
                }
            };
            for row in ops
                .as_array()
                .into_iter()
                .flatten()
                .chain(ops.as_object().into_iter().flat_map(|m| m.values()))
            {
                push(row);
            }
            for p in files(&s.classic.join("EpicGamesLauncher/Data/Manifests"))
                .filter(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("item")))
            {
                let v = json(&p);
                if v["bIsIncompleteInstall"] == true {
                    push(&v);
                }
            }
        }
        merge(&mut out);
        let stamp = now();
        if live {
            self.content.apply_rate(&mut out, stamp);
        }
        for t in &mut out {
            // Expiry changes equality and invalidates the displayed row even
            // if Steam did not rewrite the cached manifest at the deadline.
            t.scheduled_at = t.scheduled_at.filter(|&when| when > stamp);
        }
        out.sort_by(|a, b| a.phase.cmp(&b.phase).then_with(|| a.title.cmp(&b.title)));
        out
    }
}

fn merge(rows: &mut Vec<Transfer>) {
    let mut result: Vec<Transfer> = Vec::new();
    for row in rows.drain(..) {
        if let Some(old) = result.iter_mut().find(|t| t.matches(&row.target)) {
            if row.phase < old.phase
                || row.phase == old.phase && (row.done, row.total) > (old.done, old.total)
            {
                *old = row
            }
        } else {
            result.push(row)
        }
    }
    *rows = result;
}
#[test]
fn one_row_per_steam_app() {
    let mut a = Transfer::pending(Target::Steam(42), "test".into(), Some('C'));
    a.phase = Phase::Update;
    let mut b = a.clone();
    b.phase = Phase::Downloading;
    b.total = 100;
    b.done = 35;
    let mut rows = vec![a, b];
    merge(&mut rows);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].progress(), Some(0.35));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bit_labels_only_convert_network_rates() {
        let b = 39_337_500;
        assert_eq!(rate_label(b, true), "314,7 Мбит/с");
        assert_eq!(rate_label(b, false), "39,3 МБ/с");
        assert_eq!(bytes(b), "39,3 МБ");
        assert_eq!(rate_label(0, true), "0 Мбит/с");
        assert_eq!(rate_label(0, false), "0 МБ/с");
        assert_eq!(rate_label(1, true), "8 бит/с");
        assert_eq!(rate_label(125, true), "1 Кбит/с");
        assert_eq!(rate_label(125_000_000, true), "1,00 Гбит/с");
        assert!(rate_label(u64::MAX, true).ends_with(" Гбит/с"));
    }

    #[test]
    fn old_download_caps_keep_their_units_and_survive_bit_display_changes() {
        let mut prefs: Prefs = serde_json::from_str(r#"{"download_mbps":25}"#).unwrap();
        assert!(!prefs.network_bits);
        assert_eq!(prefs.download_limit_label(), "25 МБ/с");
        prefs.network_bits = true;
        let mut prefs: Prefs =
            serde_json::from_value(serde_json::to_value(prefs).unwrap()).unwrap();
        assert_eq!(prefs.download_mbps, 25);
        assert_eq!(prefs.download_limit_label(), "200 Мбит/с");
        prefs.download_mbps = 0;
        assert_eq!(prefs.download_limit_label(), "Без лимита");
    }

    #[test]
    fn scheduled_updates_keep_the_steam_time_without_marking_a_download_active() {
        let acf = |time| {
            format!("\"AppState\"\n{{\n\"appid\" \"17\"\n\"name\" \"Patch\"\n\"StateFlags\" \"6\"\n\"ScheduledAutoUpdate\" \"{time}\"\n}}")
        };
        let row = steam_entry(&acf("1900000000")).unwrap();
        assert_eq!(row.phase, Phase::Update);
        assert_eq!(row.scheduled_at, Some(1_900_000_000));
        for time in ["0", "-1", "bad"] {
            assert_eq!(steam_entry(&acf(time)).unwrap().scheduled_at, None);
        }
    }

    #[test]
    fn separates_required_updates_from_finished_and_staged() {
        let acf = |flags| {
            format!("\"AppState\"\n{{\n\"appid\" \"4704690\"\n\"name\" \"MECCHA CHAMELEON\"\n\"StateFlags\" \"{flags}\"\n\"BytesToDownload\" \"573712712\"\n\"BytesDownloaded\" \"0\"\n\"BytesToStage\" \"100\"\n\"BytesStaged\" \"23\"\n}}")
        };
        assert!(steam_entry(&acf(4)).is_none());
        for flags in [6, 1048582] {
            assert_eq!(steam_entry(&acf(flags)).unwrap().phase, Phase::Update);
        }
        assert_eq!(steam_entry(&acf(518)).unwrap().phase, Phase::Paused);
        assert_eq!(steam_entry(&acf(262144)).unwrap().progress(), Some(0.23));
        let mut active = steam_entry(&acf(131074)).unwrap();
        let old = active.clone();
        active.done = 200;
        active.sample(&old, 2.);
        assert_eq!(active.speed, 100);
    }
    #[test]
    fn waiting_handoff_expires_and_is_replaced_by_real_progress() {
        let t = Transfer::pending(Target::Steam(42), "Game".into(), Some('D'));
        let now = t.requested.unwrap();
        assert!(t.keep_waiting(now, &[]));
        assert!(!t.keep_waiting(now + std::time::Duration::from_secs(121), &[]));
        let mut active = t.clone();
        active.requested = None;
        active.phase = Phase::Downloading;
        active.done = 30;
        active.total = 93;
        active.speed = 10;
        assert!(!t.keep_waiting(now, &[active.clone()]));
        assert_eq!(active.eta(), Some(7));
        active.speed = 0;
        assert_eq!(active.eta(), None);
        active.phase = Phase::Verifying;
        assert!(!active.cancellable());
    }
    #[test]
    fn native_eta_uses_the_rate_of_installed_bytes() {
        let mut row = Transfer::pending(Target::Epic("test".into()), "Game".into(), None);
        row.phase = Phase::Downloading;
        row.done = 4_096;
        row.total = row.done + 1_048_577;
        row.speed = 1_048_576;
        row.logical_speed = Some(262_144);
        assert_eq!(row.eta(), Some(5));
        row.logical_speed = Some(0);
        assert_eq!(row.eta(), None);
        row.logical_speed = Some(524_288);
        row.speed = 0;
        assert_eq!(row.eta(), Some(3));
        row.phase = Phase::Paused;
        assert_eq!(row.eta(), None);
        row.phase = Phase::Downloading;
        row.done = row.total;
        assert_eq!(row.eta(), None);
    }
    #[test]
    fn switching_to_disk_work_does_not_report_a_finished_download_as_installed() {
        let mut v = serde_json::json!({"artifactId":"test","state":"installing","downloadedBytes":1000,"totalBytes":1000});
        let read = |v: &Value| epic_entry(v).unwrap();
        assert_eq!(read(&v).progress(), None);
        v["progress"] = serde_json::json!({"installedBytes":500,"installSize":2000});
        assert_eq!(read(&v).progress(), Some(0.25));
        v["state"] = "downloading".into();
        assert_eq!(read(&v).staged, Some((500, 2000)));
        v["state"] = "verifying".into();
        assert_eq!(read(&v).progress(), None);
        let acf = "\"AppState\"\n{\n\"appid\" \"42\"\n\"name\" \"test\"\n\"StateFlags\" \"65536\"\n\"BytesToDownload\" \"300\"\n\"BytesDownloaded\" \"300\"\n}";
        assert_eq!(steam_entry(acf).unwrap().progress(), None);
        assert_eq!(percent(0.99996), ">99,9%");
        assert_eq!(percent(0.00004), "<0,1%");
    }

    #[test]
    fn missing_counters_are_not_a_rate_baseline_and_updates_have_no_fraction() {
        let v = serde_json::json!({"artifactId":"test","state":"downloading","totalBytes":10000});
        let before = epic_entry(&v).unwrap();
        let mut measured = v;
        measured["downloadedBytes"] = 8000.into();
        let mut current = epic_entry(&measured).unwrap();
        current.sample(&before, 1.);
        assert_eq!((current.speed, current.eta()), (0, None));
        current.phase = Phase::Update;
        assert!(current.progress().is_none());
    }
    #[test]
    fn epic_queue_pairs_patch_counters_before_falling_back_to_total_bytes() {
        let mut v = serde_json::json!({
            "artifactId": "test", "state": "downloading",
            "totalBytes": 100_000_000_000u64, "downloadSize": 40_000_000_000u64,
            "downloadedBytes": 30_000_000_000u64,
            "progress": {
                "bytesDownloaded": "250000000", "bytesToDownload": "1000000000",
                "installedBytes": 75_000_000_000u64, "installSize": 100_000_000_000u64
            }
        });
        let read = |row: &Value| epic_entry(row).unwrap();
        let first = read(&v);
        assert_eq!(first.display_counts(), (250_000_000, 1_000_000_000));
        assert_eq!(first.staged, Some((75_000_000_000, 100_000_000_000)));
        assert_eq!(first.progress(), Some(0.25));
        v["progress"]["bytesDownloaded"] = 500_000_000.into();
        let mut next = read(&v);
        next.sample(&first, 1.);
        assert_eq!((next.speed, next.eta()), (250_000_000, Some(2)));
        v["progress"] = serde_json::json!({"BytesDownloaded": 50, "BytesToDownload": 200});
        assert_eq!(read(&v).display_counts(), (50, 200));
        v["progress"] = Value::Null;
        assert_eq!(read(&v).display_counts(), (30_000_000_000, 40_000_000_000));
        v["downloadSize"] = Value::Null;
        assert_eq!(read(&v).display_counts(), (30_000_000_000, 100_000_000_000));
    }

    #[test]
    fn epic_update_without_network_size_does_not_use_install_size_or_finish_at_zero() {
        let mut v = serde_json::json!({
            "artifactId":"test", "state":"updating",
            "totalBytes":100_000_000_000u64, "bytesDownloaded":250
        });
        let unknown = epic_entry(&v).unwrap();
        assert_eq!(unknown.display_counts(), (250, 0));
        assert_eq!((unknown.progress(), unknown.eta()), (None, None));
        v["state"] = "downloading".into();
        v["operation"] = "update".into();
        v["bytesDownloaded"] = 0.into();
        v["bytesToDownload"] = 0.into();
        assert!(!epic_entry(&v).unwrap().applying_changes());
        v["state"] = "installing".into();
        assert!(epic_entry(&v).unwrap().applying_changes());
    }

    #[test]
    fn epic_empty_and_stale_patch_counters_never_become_the_game_size() {
        let mut v = serde_json::json!({
            "artifactId": "test", "state": "downloading",
            "totalBytes": 100_000_000_000u64, "bytesToDownload": 0, "bytesDownloaded": 0
        });
        let empty = epic_entry(&v).unwrap();
        assert_eq!(empty.display_counts(), (0, 0));
        assert!(empty.progress().is_none());
        v["bytesToDownload"] = 1_000_000_000.into();
        for value in [Value::Null, 50_000_000_000u64.into()] {
            v["bytesDownloaded"] = value;
            let patch = epic_entry(&v).unwrap();
            assert!(!patch.download_counter);
            assert_eq!(patch.display_counts(), (0, 1_000_000_000));
            assert!(patch.progress().is_none());
        }
    }

    #[test]
    fn epic_queue_never_combines_full_keys_from_different_catalogs() {
        let queue = serde_json::json!({
            "state":"updating", "appId":{"namespaceId":"first","itemId":"base","artifactId":"win"}
        });
        let item = serde_json::json!({
            "CatalogNamespace":"second", "CatalogItemId":"base", "AppName":"win",
            "bIsIncompleteInstall":true
        });
        let mut rows = vec![epic_entry(&queue).unwrap(), epic_entry(&item).unwrap()];
        merge(&mut rows);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].target, Target::Epic("first:base:win".into()));
        assert_eq!(rows[1].target, Target::Epic("second:base:win".into()));
        assert!(!rows[0].matches(&rows[1].target));
        assert!(rows[0].matches(&Target::Epic("win".into())));
    }

    #[test]
    fn epic_partial_metadata_does_not_invent_progress() {
        let mut v = serde_json::json!({"appId":{"artifactId":"Fortnite"},"state":"paused"});
        let entry = epic_entry(&v).unwrap();
        assert!(entry.matches(&Target::Epic("fn:item:Fortnite".into())));
        assert_eq!(entry.phase, Phase::Paused);
        assert!(entry.progress().is_none());
        v["state"] = "completed".into();
        assert!(epic_entry(&v).is_none());
    }
}

#[cfg(test)]
mod live_state_tests {
    use super::*;

    #[test]
    fn precise_steam_flags_outrank_generic_update_started() {
        let row = |flags: u32| {
            steam_entry(&format!(
                "\"AppState\"\n{{\n\"appid\" \"42\"\n\"name\" \"Patch\"\n\"StateFlags\" \"{}\"\n\"BytesToDownload\" \"300\"\n\"BytesDownloaded\" \"75\"\n\"BytesToStage\" \"500\"\n\"BytesStaged\" \"250\"\n}}",
                flags | 1024
            )).unwrap()
        };
        let verifying = row(65536);
        assert_eq!(
            (verifying.phase, verifying.progress()),
            (Phase::Verifying, None)
        );
        for flags in [262144, 524288] {
            let files = row(flags);
            assert_eq!((files.phase, files.progress()), (Phase::Staging, Some(0.5)));
            assert!(!files.download_counter);
        }
        let both = row(131072 | 262144);
        assert_eq!(
            (both.phase, both.progress()),
            (Phase::Downloading, Some(0.25))
        );
        assert_eq!(both.staged, Some((250, 500)));
        assert_eq!(row(512 | 262144).phase, Phase::Paused);
    }

    #[test]
    fn invalid_counter_cannot_finish_a_patch_or_seed_a_speed() {
        let row = |done: u64| {
            steam_entry(&format!(
                "\"AppState\"\n{{\n\"appid\" \"42\"\n\"name\" \"Patch\"\n\"StateFlags\" \"131072\"\n\"BytesToDownload\" \"5000000000\"\n\"BytesDownloaded\" \"{done}\"\n}}"
            )).unwrap()
        };
        let stale = row(6_000_000_000);
        assert_eq!(stale.phase, Phase::Downloading);
        assert!(!stale.download_counter);
        assert!(stale.progress().is_none());
        let mut current = row(4_999_999_999);
        current.sample(&stale, 1.);
        assert_eq!((current.speed, current.eta()), (0, None));
        assert_eq!(percent(current.progress().unwrap()), ">99,9%");
    }

    #[test]
    fn client_rate_requires_a_single_active_game_and_a_fresh_sample() {
        let mut log = ContentLog::default();
        log.parse("[2026-12-30 12:11:50] AppID 252490 App update changed : Running Update,Downloading,Staging,\n\
                   [2026-12-30 12:11:57] Increasing target number of download connections to 4 (rate was 129.023, now 211.894)");
        assert_eq!(log.rate.unwrap().0, 26_486_750);
        log.parse("[2026-12-30 12:12:35] Current download rate: 231.366 Mbps");
        let at = log.rate.unwrap().1;
        let mut row = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        row.phase = Phase::Downloading;
        row.requested = None;
        row.done = 78_409_120;
        let mut rows = [row.clone(), row];
        log.apply_rate(&mut rows, at);
        assert!(rows[0].steam_rate.is_none());
        log.apply_rate(&mut rows[..1], at + 66);
        assert!(rows[0].steam_rate.is_none());
        log.apply_rate(&mut rows[..1], at + 1);
        assert_eq!(rows[0].steam_rate, Some((28_920_750, at)));
        assert_eq!(rows[0].done, 78_409_120);
        log.parse("[2026-12-30 12:12:38] Current download rate: 0.000 Mbps");
        assert_eq!(log.rate, None);
    }

    #[test]
    fn unrelated_log_writes_cannot_restart_a_scheduled_update() {
        let mut row = steam_entry("\"AppState\"\n{\n\"appid\" \"42\"\n\"name\" \"Patch\"\n\"StateFlags\" \"6\"\n\"ScheduledAutoUpdate\" \"1900000000\"\n}").unwrap();
        let mut log = ContentLog::default();
        log.parse("[2026-01-15 12:00:00] AppID 42 update started : download 0/300, store 0/0, stage 0/500 ");
        log.parse(
            "[2026-01-15 12:30:00] AppID 43 App update changed : Running Update,Downloading,",
        );
        let at = log.states[&42].1;
        assert!(at > 0);
        log.apply(&mut row, log.states[&43].1 - ContentLog::MAX_AGE);
        assert_eq!(row.phase, Phase::Update);
        log.apply(&mut row, at + 1);
        assert_eq!(
            (row.phase, row.scheduled_at),
            (Phase::Update, Some(1_900_000_000))
        );
        log.apply(&mut row, at);
        assert_eq!((row.phase, row.total), (Phase::Downloading, 300));
    }

    #[test]
    fn stage_size_without_a_counter_is_not_a_zero_byte_measurement() {
        let manifest = "\"AppState\"\n{\n\"appid\" \"42\"\n\"name\" \"test\"\n\"StateFlags\" \"1030\"\n\"BytesToDownload\" \"300\"\n\"BytesToStage\" \"500\"\n}";
        let mut row = steam_entry(manifest).unwrap();
        assert!(row.staged.is_none());
        let mut log = ContentLog::default();
        log.parse("[12:00:00] AppID 42 update started : download 0/300, store 0/0, stage 0/500 ");
        let mut finalizing = steam_entry(
            &manifest
                .replace("\"1030\"", "\"524288\"")
                .replace("\"500\"", "\"0\""),
        )
        .unwrap();
        log.apply(&mut finalizing, 0);
        assert_eq!((finalizing.phase, finalizing.total), (Phase::Staging, 0));
        log.parse("[12:00:01] AppID 42 App update changed : Running Update,Staging,");
        log.apply(&mut row, 0);
        assert_eq!((row.phase, row.done, row.total), (Phase::Staging, 0, 500));
        assert!(row.staged.is_none());
    }

    #[test]
    fn completed_previous_download_is_not_the_next_steam_update_size() {
        let acf = "\"AppState\"\n{\n\"appid\" \"252490\"\n\"name\" \"Rust\"\n\"StateFlags\" \"6\"\n\"BytesToDownload\" \"56000000000\"\n\"BytesDownloaded\" \"56000000000\"\n}";
        let mut t = steam_entry(acf).unwrap();
        assert_eq!((t.phase, t.display_counts()), (Phase::Update, (0, 0)));
        assert!(!t.download_counter);
        let mut log = ContentLog::default();
        log.parse("[2026-12-25 16:33:29] AppID 252490 update started : download 0/134747664, store 0/0, stage 0/5819488207 ");
        log.apply(&mut t, 0);
        assert_eq!((t.phase, t.total), (Phase::Downloading, 134_747_664));
        assert!(t.progress().is_none());
    }

    fn rust_update(root: &Path) -> (Sources, PathBuf, Value) {
        let s = Sources {
            roots: vec![],
            steam: root.join("Steam"),
            steam_history: None,
            active: 0,
            epic: root.join("Epic"),
            classic: root.join("Classic"),
        };
        let dir = s.steam.join("steamapps/common/Rust");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Rust.exe"), b"x").unwrap();
        fs::write(
            s.steam.join("steamapps/appmanifest_252490.acf"),
            r#""AppState"
{
    "appid" "252490"
    "name" "Rust"
    "installdir" "Rust"
    "StateFlags" "6"
    "buildid" "27633226"
    "TargetBuildID" "27680431"
    "BytesToDownload" "135040212"
    "BytesDownloaded" "0"
}"#,
        )
        .unwrap();
        let root = root.join("installs-v2");
        fs::create_dir(&root).unwrap();
        let index = "a".repeat(64);
        fs::write(root.join(format!("{index}.index")), b"index").unwrap();
        let record = serde_json::json!({
            "target": Target::Steam(252490), "directory": dir,
            "entry": {"exe":"Rust.exe"}, "version":"27749227", "bytes":1,
            "index": index, "transaction":"123-abc"
        });
        (s, root, record)
    }

    fn duplicate_steam_copy(s: &Sources, flags: u32, build: &str) -> PathBuf {
        let apps = s.steam.join("steamapps");
        let dir = apps.join("common/Rust");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            apps.join("appmanifest_252490.acf"),
            format!(
                r#""AppState"
{{
    "appid" "252490"
    "name" "Primary"
    "installdir" "Rust"
    "StateFlags" "{flags}"
    "buildid" "{build}"
    "BytesToDownload" "100"
    "BytesDownloaded" "37"
}}"#
            ),
        )
        .unwrap();
        dir
    }

    fn scanned_steam_copy(s: &Sources) -> PathBuf {
        let mut report = Report::default();
        steam::load(&mut report, &s.steam, 0, &steam::libraries(s), None, Some(0));
        let mut found = report
            .games
            .iter()
            .flat_map(|g| &g.sources)
            .filter(|s| s.target == Target::Steam(252490));
        let dir = found.next().unwrap().dir.clone();
        assert!(found.next().is_none());
        dir
    }

    #[test]
    fn steam_duplicate_copy_selects_the_populated_build_for_library_and_updates() {
        let temp = tempfile::tempdir().unwrap();
        let (mut s, _, _) = rust_update(temp.path());
        let ready = s.steam.join("steamapps/common/Rust");
        s.roots.push(temp.path().join("Games"));
        s.steam = temp.path().join("OldSteam");
        let first = duplicate_steam_copy(&s, 4, "1234");
        let mut tracker = Tracker::default();
        let mut check = |expected: &Path| {
            assert_eq!(scanned_steam_copy(&s), expected);
            let rows = tracker.snapshot_with(&s, |_| false);
            if expected == ready.as_path() {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].title, "Rust");
                assert_eq!(rows[0].phase, Phase::Update);
            } else {
                assert!(rows.is_empty());
            }
        };
        check(&ready);
        // The ACF did not change. On equal evidence keep the original order.
        fs::write(first.join("Rust.exe"), b"x").unwrap();
        check(&first);
        duplicate_steam_copy(&s, 4, "0");
        check(&ready);
    }

    #[test]
    fn steam_duplicate_copy_keeps_live_updates_and_uninstalled_downloads_separate() {
        let temp = tempfile::tempdir().unwrap();
        let (mut s, _, _) = rust_update(temp.path());
        let ready = s.steam.join("steamapps/common/Rust");
        s.roots.push(temp.path().join("Games"));
        s.steam = temp.path().join("OldSteam");
        let mut tracker = Tracker::default();
        // Vary the length as well as flags for filesystems with coarse mtimes.
        for (flags, build) in [(131072 | 6, "0"), (131072 | 2, "00")] {
            duplicate_steam_copy(&s, flags, build);
            let live = tracker.snapshot_with(&s, |_| true);
            assert_eq!(live.len(), 1);
            assert_eq!(live[0].title, "Primary");
            assert_eq!(live[0].phase, Phase::Downloading);
            assert_eq!((live[0].done, live[0].total), (37, 100));
            assert_eq!(live[0].external_update, flags & 4 != 0);
            let closed = tracker.snapshot_with(&s, |_| false);
            assert_eq!(closed.len(), 1);
            assert_eq!(closed[0].title, "Rust");
            assert_eq!(closed[0].phase, Phase::Update);
            assert_eq!(scanned_steam_copy(&s), ready);
        }
        duplicate_steam_copy(&s, 8192 | 4, "0");
        assert!(tracker.snapshot_with(&s, |_| true).is_empty());
        assert_eq!(tracker.snapshot_with(&s, |_| false)[0].title, "Rust");
        duplicate_steam_copy(&s, 512 | 131072 | 6, "0");
        assert_eq!(tracker.snapshot_with(&s, |_| true)[0].title, "Rust");
    }

    // Only opt into this on a machine with a DASH publication newer than
    // the local Steam offer. Leave the game, client and both manifests alone.
    #[test]
    #[ignore = "read the stale ACF and matching published DASH record on this machine"]
    fn installed_steam_patch_supersedes_the_local_offer() {
        let id: u32 = std::env::var("DASH_TEST_UPDATED_APP")
            .unwrap()
            .parse()
            .unwrap();
        let sources = Sources::detect();
        let target = Target::Steam(id);
        let mut tracker = Tracker::default();
        let raw = tracker.snapshot_at(&sources, |_| false, None);
        let offer = raw
            .iter()
            .find(|r| r.target == target)
            .expect("no pending client offer");
        assert!(offer.phase == Phase::Update && offer.build > 0);
        let dir = tracker
            .manifests
            .values()
            .find(|entry| entry.id == id)
            .and_then(|e| e.copy.directory.as_deref())
            .unwrap();
        let registry = crate::install::registry();
        let published = crate::install::Record::published_steam_build(&registry, id, dir).unwrap();
        assert!(published >= offer.build);
        println!(
            "App {id}, Steam offer {}, DASH build {published}",
            offer.build
        );
        let displayed = tracker.snapshot_at(&sources, |_| false, Some(&registry));
        assert!(!displayed.iter().any(|r| r.target == target));
    }

    #[test]
    fn rust_publication_supersedes_cached_acf_but_never_live_steam_work() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, root, record) = rust_update(tmp.path());
        let path = root.join("steam-252490.json");
        let mut tracker = Tracker::default();
        let mut rows = |live| tracker.snapshot_at(&s, |_| live, Some(&root));
        let before = rows(false);
        assert_eq!(before.len(), 1);
        assert_eq!(
            (before[0].phase, before[0].total),
            (Phase::Update, 135_040_212)
        );
        fs::write(&path, record.to_string()).unwrap();
        assert!(rows(false).is_empty());
        assert!(rows(true).is_empty());
        let logs = s.steam.join("logs");
        fs::create_dir(&logs).unwrap();
        fs::write(
            logs.join("content_log.txt"),
            format!(
                "[{}] AppID 252490 App update changed : Running Update,Verifying,\n",
                jiff::Zoned::now().datetime()
            ),
        )
        .unwrap();
        assert_eq!(rows(true)[0].phase, Phase::Verifying);
        fs::remove_file(path).unwrap();
        assert_eq!(rows(false)[0].phase, Phase::Update);
    }

    #[test]
    #[ignore = "read-only check of a removed Steam game with a stale local update"]
    fn removed_copy_disappears_from_local_inventory_and_updates() {
        let id = std::env::var("DASH_TEST_REMOVED_APP").unwrap().parse().unwrap();
        let sources = Sources::detect();
        let target = Target::Steam(id);
        let mut tracker = Tracker::default();
        let raw = tracker.snapshot_at(&sources, |_| false, None);
        assert!(raw.iter().any(|r| r.target == target && r.phase == Phase::Update));
        let registry = crate::install::registry();
        for live in [false, true] {
            let rows = tracker.snapshot_at(&sources, |_| live, Some(&registry));
            assert!(!rows.iter().any(|r| r.target == target));
        }
        let mut report = sources.scan();
        crate::install::restore(&mut report, false);
        let mut copies = report.games.iter().flat_map(|g| &g.sources)
            .filter(|s| s.target == target).peekable();
        assert!(copies.peek().is_some(), "keep the licensed game in the library");
        assert!(copies.all(|s| s.dir.as_os_str().is_empty() && s.bytes == 0));
    }

    #[test]
    fn removed_steam_copy_hides_only_its_stale_patch_until_reinstalled() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, root, mut record) = rust_update(tmp.path());
        let dir = s.steam.join("steamapps/common/Rust");
        let exe = dir.join("Rust.exe");
        let acf = s.steam.join("steamapps/appmanifest_252490.acf");
        let path = root.join("steam-252490.json");
        let journal = root.join("steam-252490.txn");
        let mut tracker = Tracker::default();
        let mut rows = |live| tracker.snapshot_at(&s, |_| live, Some(&root));
        assert_eq!(rows(false)[0].phase, Phase::Update);
        fs::write(dir.join("mod.dll"), b"mod").unwrap();
        fs::remove_file(&exe).unwrap();
        record["removed"] = serde_json::json!(true);
        record["index"] = serde_json::json!("");
        // The imported folder may use different casing than the ACF.
        record["directory"] = serde_json::json!(dir.with_file_name("rUsT"));
        let mut other = record.clone();
        other["directory"] = serde_json::json!(tmp.path().join("another-copy"));
        fs::write(&path, other.to_string()).unwrap();
        assert_eq!(rows(false)[0].phase, Phase::Update);
        fs::write(&path, record.to_string()).unwrap();
        fs::write(&journal, b"pending").unwrap();
        assert_eq!(rows(false)[0].phase, Phase::Update);
        fs::remove_file(journal).unwrap();
        assert!(rows(false).is_empty());
        assert!(rows(true).is_empty());

        // A missing target build cannot resurrect an uninstalled game.
        let text = fs::read_to_string(&acf).unwrap().replace("27680431", "0");
        fs::write(&acf, &text).unwrap();
        assert!(rows(false).is_empty());
        fs::write(&exe, b"reinstalled").unwrap();
        assert_eq!(rows(false)[0].phase, Phase::Update);

        // Steam can start reinstalling before the executable appears.
        fs::remove_file(exe).unwrap();
        fs::write(&acf, text.replace("\"StateFlags\" \"6\"", "\"StateFlags\" \"131078\"")).unwrap();
        assert_eq!(rows(true)[0].phase, Phase::Downloading);
    }

    #[test]
    fn steam_update_requires_the_same_published_copy_and_a_known_target_build() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, root, record) = rust_update(tmp.path());
        let path = root.join("steam-252490.json");
        let mut tracker = Tracker::default();
        let mut pending = || !tracker.snapshot_at(&s, |_| false, Some(&root)).is_empty();
        let other_dir = tmp.path().join("other");
        fs::create_dir(&other_dir).unwrap();
        fs::write(other_dir.join("Rust.exe"), b"x").unwrap();
        for (field, value) in [
            ("target", serde_json::json!(Target::Steam(42))),
            ("directory", serde_json::json!(other_dir)),
            ("version", serde_json::json!("27633226")),
            ("version", serde_json::json!("invalid")),
            ("transaction", serde_json::json!("")),
            ("index", serde_json::json!("")),
            ("index", serde_json::json!("b".repeat(64))),
            ("removed", serde_json::json!(true)),
            ("entry", serde_json::json!({"exe":"missing.exe"})),
        ] {
            let mut other = record.clone();
            other[field] = value;
            fs::write(&path, other.to_string()).unwrap();
            assert!(pending(), "{field}");
        }
        let mut equal = record;
        equal["version"] = serde_json::json!("27680431");
        fs::write(&path, equal.to_string()).unwrap();
        let journal = root.join("steam-252490.txn");
        fs::write(&journal, b"pending").unwrap();
        assert!(pending());
        fs::remove_file(journal).unwrap();
        assert!(!pending());
        let acf = s.steam.join("steamapps/appmanifest_252490.acf");
        let text = fs::read_to_string(&acf).unwrap();
        fs::write(acf, text.replace("27680431", "0")).unwrap();
        assert!(pending());
    }

    #[test]
    fn rust_and_deadlock_updates_use_network_then_disk() {
        for (id, bytes) in [
            (252490, 134747664u64),
            (1422450, 21956176),
            (4704690, 573712712),
        ] {
            let manifest = |done| {
                format!("\"AppState\"\n{{\n\"appid\" \"{id}\"\n\"name\" \"test\"\n\"StateFlags\" \"1030\"\n\"BytesToDownload\" \"{bytes}\"\n\"BytesDownloaded\" \"{done}\"\n\"BytesToStage\" \"5819488207\"\n\"BytesStaged\" \"1943357932\"\n}}")
            };
            let mut row = steam_entry(&manifest(0)).unwrap();
            assert_eq!(row.phase, Phase::Downloading);
            assert!(row.progress().is_none());
            row = steam_entry(&manifest(bytes / 2)).unwrap();
            assert_eq!(row.progress(), Some(0.5));
            let mut log = ContentLog::default();
            log.parse(&format!("[2026-12-25 16:33:29] AppID {id} update started : download 0/{bytes}, store 0/0, stage 0/5819488207 "));
            let mut stale = steam_entry(&manifest(0).replace("\"1030\"", "\"6\"")).unwrap();
            assert_eq!(stale.phase, Phase::Update);
            log.apply(&mut stale, 0);
            assert_eq!(stale.phase, Phase::Downloading);
            assert_eq!(stale.progress(), None);
            log.parse(&format!(
                "[2026-12-25 16:33:40] AppID {id} App update changed : Running Update,Staging,"
            ));
            log.apply(&mut row, 0);
            assert_eq!(row.phase, Phase::Staging);
            assert_eq!(row.staged, Some((1_943_357_932, 5_819_488_207)));
            assert!(row.applying_changes());
            assert_eq!(row.display_counts(), (0, 0));
            assert!(row.progress().is_none());
            let row = steam_entry(&manifest(bytes)).unwrap();
            assert_eq!(row.phase, Phase::Staging);
            let finalizing = steam_entry(&manifest(bytes).replace("5819488207", "0")).unwrap();
            assert_eq!(finalizing.phase, Phase::Staging);
            assert_eq!(finalizing.progress(), None);
            assert!(!finalizing.cancellable());
            log.parse(&format!(
                "[2026-12-25 16:34:50] AppID {id} finished update, 2 mounted depots"
            ));
            assert!(log.states.is_empty());
        }
    }
    #[test]
    fn meccha_client_snapshots_reconfigure_then_stage() {
        let acf = |flags, net, disk| {
            format!(
                r#""AppState"
{{
"appid" "4704690"
"name" "MECCHA CHAMELEON"
"StateFlags" "{flags}"
"BytesToDownload" "585703200"
"BytesDownloaded" "{net}"
"BytesToStage" "3864016068"
"BytesStaged" "{disk}"
}}"#
            )
        };
        let mut log = ContentLog::default();
        log.parse("[16:51:59] AppID 4704690 App update changed : Running Update,Reconfiguring,");
        let mut t = steam_entry(&acf(6, 0, 0u64)).unwrap();
        log.apply(&mut t, 0);
        assert_eq!(t.phase, Phase::Waiting);
        log.parse(
            "[16:52:11] AppID 4704690 App update changed : Running Update,Downloading,Staging,",
        );
        t = steam_entry(&acf(1030, 0, 0)).unwrap();
        log.apply(&mut t, 0);
        assert_eq!(t.phase, Phase::Downloading);
        assert!(t.progress().is_none());
        t = steam_entry(&acf(1030, 585703200, 2374349367)).unwrap();
        log.apply(&mut t, 0);
        assert_eq!(t.phase, Phase::Staging);
        assert_eq!(t.staged, Some((2_374_349_367, 3_864_016_068)));
        assert!(t.applying_changes());
        assert!(t.progress().is_none());
        assert!(steam_entry(&acf(4, 585703200, 3864016068)).is_none());
    }
    #[test]
    fn epic_update_hides_disk_work_during_download_and_application() {
        let mut row = serde_json::json!({
            "artifactId":"test", "state":"downloading", "operation":"update",
            "bytesDownloaded":250, "bytesToDownload":1000,
            "installedBytes":500, "installSize":100_000_000_000u64
        });
        let patch = epic_entry(&row).unwrap();
        assert!(patch.is_patch());
        assert_eq!(patch.display_counts(), (250, 1000));
        assert!(!patch.applying_changes());
        row["bytesDownloaded"] = 1000.into();
        for state in ["downloading", "verifying", "installing"] {
            row["state"] = state.into();
            let patch = epic_entry(&row).unwrap();
            assert!(patch.applying_changes());
            assert_eq!(patch.display_counts(), (0, 0));
            assert_eq!((patch.progress(), patch.eta()), (None, None));
        }
        row["operation"] = "install".into();
        let fresh = epic_entry(&row).unwrap();
        assert!(!fresh.is_patch());
        assert_eq!(fresh.display_counts(), (500, 100_000_000_000));
    }

    #[test]
    fn epic_queue_with_string_counts() {
        let row=epic_entry(&serde_json::json!({"artifactId":"Fortnite","progress":{"bytesDownloaded":"213","bytesToDownload":"426"}})).unwrap();
        assert_eq!(row.phase, Phase::Downloading);
        assert_eq!(row.progress(), Some(0.5));
    }
}
