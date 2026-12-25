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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub staged: Option<(u64, u64)>,
    pub target: Target,
    pub title: String,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub speed: u64,
    pub build: u64,
    pub disk: Option<char>,
    pub requested: Option<std::time::Instant>,
}
impl Transfer {
    pub fn pending(target: Target, title: String, disk: Option<char>) -> Self {
        Self {
            target,
            staged: None,
            title,
            phase: Phase::Waiting,
            done: 0,
            total: 0,
            speed: 0,
            build: 0,
            disk,
            requested: Some(std::time::Instant::now()),
        }
    }
    pub fn command(&self) -> (&'static str, &'static str) {
        if matches!(self.target, Target::Steam(_))
            && matches!(
                self.phase,
                Phase::Waiting | Phase::Downloading | Phase::Staging | Phase::Verifying
            )
        {
            ("Загрузки", "download")
        } else {
            self.phase.command()
        }
    }
    pub fn cancellable(&self) -> bool {
        !matches!(self.target, Target::Steam(_))
            && matches!(
                self.phase,
                Phase::Waiting | Phase::Queued | Phase::Paused | Phase::Downloading
            )
    }
    pub fn eta(&self) -> Option<u64> {
        (self.phase == Phase::Downloading && self.speed > 0 && self.total > self.done)
            .then(|| (self.total - self.done).div_ceil(self.speed))
    }
    pub fn keep_waiting(&self, now: std::time::Instant, next: &[Transfer]) -> bool {
        self.requested
            .is_some_and(|t| now.saturating_duration_since(t).as_secs() < 120)
            && !next.iter().any(|r| r.matches(&self.target))
    }
    pub fn matches(&self, target: &Target) -> bool {
        match (&self.target, target) {
            (Target::Epic(a), Target::Epic(b)) => {
                a == b
                    || (!a.contains(':') || !b.contains(':'))
                        && a.rsplit(':').next() == b.rsplit(':').next()
            }
            _ => self.target == *target,
        }
    }
    pub fn progress(&self) -> Option<f32> {
        (self.total > 0
            && !(self.done == 0
                && matches!(
                    self.phase,
                    Phase::Downloading | Phase::Queued | Phase::Staging
                )))
        .then(|| self.done.min(self.total) as f32 / self.total as f32)
    }
    pub fn sample(&mut self, previous: &Self, seconds: f64) {
        if self.phase == Phase::Downloading
            && previous.phase == self.phase
            && self.total == previous.total
            && seconds > 0.
        {
            self.speed = (self.done.saturating_sub(previous.done) as f64 / seconds) as u64;
        }
    }
}
pub(crate) fn volume(root: &Path, letter: char) -> Option<u32> {
    let mut volume = None;
    steam::visit(
        &read(&root.join("steamapps/libraryfolders.vdf")),
        |stack, key, value| {
            if key == "path" && drive(Path::new(value)) == letter && volume.is_none() {
                volume = stack.last().and_then(|n| n.parse().ok());
            }
        },
    );
    volume
}
fn steam_entry(data: &str) -> Option<Transfer> {
    let (mut id, mut title, mut flags, mut done, mut total, mut staged, mut size) =
        (0, String::new(), 0u32, 0, 0, 0, 0);
    let mut build = 0;
    steam::visit(data, |stack, k, v| {
        if stack.len() == 1 {
            let n = v.parse::<u64>().unwrap_or_default();
            match k {
                "appid" => id = n as u32,
                "name" => title = v.into(),
                "StateFlags" => flags = n as u32,
                "BytesToDownload" => total = n,
                "BytesDownloaded" => done = n,
                "BytesToStage" => size = n,
                "TargetBuildID" => build = n,
                "BytesStaged" => staged = n,
                _ => {}
            }
        }
    });
    if id == 0 || title.is_empty() {
        return None;
    }
    let phase = if flags & 512 != 0 {
        Phase::Paused
    } else if flags & (131072 | 1024) != 0 && (done < total || total == 0 && size == 0) {
        Phase::Downloading
    } else if flags & 65536 != 0 {
        Phase::Verifying
    } else if flags & (262144 | 524288) != 0
        || flags & (1024 | 131072) != 0 && (size > 0 || total > 0 && done >= total)
    {
        done = staged;
        total = size;
        Phase::Staging
    } else if flags & 6 == 6 && done == 0 && flags & (256 | 1024) == 0 {
        Phase::Update
    } else if flags & (256 | 1024 | 1048576) != 0 || done > 0 && done < total && flags & 2 != 0 {
        Phase::Queued
    } else if flags & 2 != 0 && flags & 4 != 0 {
        Phase::Update
    } else if flags & (256 | 1024 | 1048576 | 2) != 0 {
        Phase::Queued
    } else {
        return None;
    };
    Some(Transfer {
        target: Target::Steam(id),
        staged: (size > 0).then_some((staged, size)),
        disk: None,
        requested: None,
        build,
        title,
        phase,
        total,
        done,
        speed: 0,
    })
}
fn epic_entry(row: &Value) -> Option<Transfer> {
    let app = ["artifactId", "appName", "AppName"]
        .into_iter()
        .find_map(|field| {
            row[field]
                .as_str()
                .or_else(|| row["appId"][field].as_str())
                .or_else(|| row["key"][field].as_str())
        })?;
    if app.is_empty() {
        return None;
    }
    let title = ["displayName", "DisplayName", "title"]
        .into_iter()
        .find_map(|f| row[f].as_str())
        .unwrap_or(app);
    let state = text(&row["state"]).to_ascii_lowercase();
    let phase = match state.as_str() {
        "complete" | "completed" | "canceled" | "cancelled" => return None,
        "paused" => Phase::Paused,
        "downloading" | "active" => Phase::Downloading,
        "verifying" => Phase::Verifying,
        "installing" => Phase::Staging,
        "updaterequired" => Phase::Update,
        _ if row["paused"] == true => Phase::Paused,
        _ => Phase::Queued,
    };
    let count = |key: &str| {
        [row.get(key), row["progress"].get(key)]
            .into_iter()
            .flatten()
            .find_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(0)
    };
    let done = count("downloadedBytes")
        .max(count("bytesDownloaded"))
        .max(count("BytesDownloaded"));
    let total = count("totalBytes")
        .max(count("downloadSize"))
        .max(count("bytesToDownload"))
        .max(count("BytesToDownload"));
    let phase = if phase == Phase::Queued && state.is_empty() && done > 0 && done < total {
        Phase::Downloading
    } else {
        phase
    };
    Some(Transfer {
        title: title.into(),
        target: Target::Epic(app.into()),
        staged: None,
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
    })
}
// ACF snapshots can lag a short patch by an entire download. Read only the
// current update's state changes. Never send status commands to the client.
#[derive(Default)]
struct ContentLog {
    stamp: Option<(std::time::SystemTime, u64)>,
    states: HashMap<u32, Phase>,
    sizes: HashMap<u32, (u64, u64)>,
}
impl ContentLog {
    fn refresh(&mut self, root: &Path) {
        use std::io::{Read, Seek, SeekFrom};
        let path = root.join("logs/content_log.txt");
        let Ok(meta) = path.metadata() else {
            self.states.clear();
            self.stamp = None;
            return;
        };
        let Ok(time) = meta.modified() else { return };
        if time.elapsed().is_ok_and(|age| age.as_secs() > 600) {
            self.states.clear();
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
        self.stamp = Some((time, meta.len()));
        self.states.clear();
        self.sizes.clear();
        self.parse(&String::from_utf8_lossy(&bytes));
    }
    fn parse(&mut self, text: &str) {
        for line in text.lines() {
            let Some((id, msg)) = line
                .split_once("] AppID ")
                .and_then(|(_, s)| s.split_once(' '))
            else {
                continue;
            };
            let Ok(id) = id.parse::<u32>() else { continue };
            if msg.starts_with("update started :") {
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
                self.states.insert(id, Phase::Downloading);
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
                self.states.insert(id, phase);
            }
        }
    }
    fn apply(&self, t: &mut Transfer) {
        let Target::Steam(id) = t.target else { return };
        if t.phase == Phase::Paused {
            return;
        }
        let Some(&state) = self.states.get(&id) else {
            return;
        };
        if let Some(&(net, disk)) = self.sizes.get(&id) {
            if t.phase == Phase::Update && t.total > 0 && net != t.total {
                return;
            }
            if t.staged.is_none() && disk > 0 {
                t.staged = Some((0, disk));
            }
            if state == Phase::Downloading && t.total == 0 {
                t.total = net;
            }
        }
        if state == Phase::Staging {
            (t.done, t.total) = t.staged.unwrap_or_default();
        } else if matches!(state, Phase::Verifying | Phase::Waiting) {
            (t.done, t.total) = (0, 0);
        } else if t.phase == Phase::Staging {
            return;
        }
        t.phase = state;
    }
}
// Re-read only changed Steam metadata while polling the transfer page.
#[derive(Default)]
pub struct Tracker {
    content: ContentLog,
    manifests: HashMap<PathBuf, (std::time::SystemTime, u64, Option<Transfer>)>,
}
#[cfg(any(test, feature = "previews"))]
pub fn snapshot(s: &Sources) -> Vec<Transfer> {
    Tracker::default().snapshot(s)
}
impl Tracker {
    pub fn snapshot(&mut self, s: &Sources) -> Vec<Transfer> {
        let old = std::mem::take(&mut self.manifests);
        let mut out = Vec::new();
        for lib in steam::libraries(&s.steam) {
            for p in files(&lib.join("steamapps"))
                .filter(|p| p.extension().is_some_and(|ext| ext == "acf"))
            {
                let Ok(meta) = p.metadata() else { continue };
                let Ok(stamp) = meta.modified() else { continue };
                let mut item = if let Some((_, _, prior)) = old
                    .get(&p)
                    .filter(|(t, n, _)| *t == stamp && *n == meta.len())
                {
                    prior.clone()
                } else {
                    steam_entry(&read(&p))
                };
                if let Some(t) = item.as_mut() {
                    let d = drive(&lib);
                    t.disk = (d != '-').then_some(d);
                    out.push(t.clone());
                }
                self.manifests.insert(p, (stamp, meta.len(), item));
            }
        }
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
            .filter(|p| p.extension().is_some_and(|ext| ext == "item"))
        {
            let v = json(&p);
            if v["bIsIncompleteInstall"] == true {
                push(&v);
            }
        }
        merge(&mut out);
        self.content.refresh(&s.steam);
        for t in &mut out {
            self.content.apply(t);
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
    fn separates_required_updates_from_finished_and_staged() {
        let acf = |flags| {
            format!("\"AppState\"\n{{\n\"appid\" \"4704690\"\n\"name\" \"MECCHA CHAMELEON\"\n\"StateFlags\" \"{flags}\"\n\"BytesToDownload\" \"573712712\"\n\"BytesToStage\" \"100\"\n\"BytesStaged\" \"23\"\n}}")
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
            log.apply(&mut stale);
            assert_eq!(stale.phase, Phase::Downloading);
            assert_eq!(stale.progress(), None);
            log.parse(&format!(
                "[2026-12-25 16:33:40] AppID {id} App update changed : Running Update,Staging,"
            ));
            log.apply(&mut row);
            assert_eq!(row.phase, Phase::Staging);
            assert!((row.progress().unwrap() - 0.334).abs() < 0.001);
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
        log.apply(&mut t);
        assert_eq!(t.phase, Phase::Waiting);
        log.parse(
            "[16:52:11] AppID 4704690 App update changed : Running Update,Downloading,Staging,",
        );
        t = steam_entry(&acf(1030, 0, 0)).unwrap();
        log.apply(&mut t);
        assert_eq!(t.phase, Phase::Downloading);
        assert!(t.progress().is_none());
        t = steam_entry(&acf(1030, 585703200, 2374349367)).unwrap();
        log.apply(&mut t);
        assert_eq!(t.phase, Phase::Staging);
        assert!((t.progress().unwrap() - 0.6145).abs() < 0.001);
        assert!(steam_entry(&acf(4, 585703200, 3864016068)).is_none());
    }
    #[test]
    fn epic_queue_with_string_counts() {
        let row=epic_entry(&serde_json::json!({"artifactId":"Fortnite","progress":{"bytesDownloaded":"213","bytesToDownload":"426"}})).unwrap();
        assert_eq!(row.phase, Phase::Downloading);
        assert_eq!(row.progress(), Some(0.5));
    }
}
