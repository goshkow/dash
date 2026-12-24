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
    pub fn cancellable(&self) -> bool {
        matches!(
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
        (self.total > 0).then(|| self.done.min(self.total) as f32 / self.total as f32)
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
    } else if flags & 131072 != 0 && (done < total || total == 0) {
        Phase::Downloading
    } else if flags & 65536 != 0 {
        Phase::Verifying
    } else if flags & (262144 | 524288) != 0 {
        done = staged;
        total = size;
        Phase::Staging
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
        row[key]
            .as_u64()
            .or_else(|| row["progress"][key].as_u64())
            .unwrap_or_default()
    };
    Some(Transfer {
        title: title.into(),
        target: Target::Epic(app.into()),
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
        done: count("downloadedBytes").max(count("bytesDownloaded")),
        total: count("totalBytes").max(count("downloadSize")),
        speed: 0,
    })
}
// Re-read only changed Steam metadata while polling the transfer page.
#[derive(Default)]
pub struct Tracker {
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
        assert_eq!(steam_entry(&acf(6)).unwrap().phase, Phase::Update);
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
