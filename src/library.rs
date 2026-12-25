use crate::{art, fixtures, model::*, native};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
pub mod downloads;
mod epic;
pub mod network;
pub mod search;
mod steam;
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Region {
    steam: Option<Country>,
    epic: Option<Country>,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct Country([u8; 2]);
impl Country {
    fn parse(value: &str) -> Option<Self> {
        let mut bytes: [u8; 2] = value.trim().as_bytes().try_into().ok()?;
        bytes.make_ascii_lowercase();
        (bytes.iter().all(u8::is_ascii_alphabetic) && !matches!(&bytes, b"xx" | b"zz"))
            .then_some(Self(bytes))
    }
    fn code(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap()
    }
    fn from_store(html: &str) -> Option<Self> {
        let raw = html
            .split_once("country_code&quot;:&quot;")
            .and_then(|(_, v)| v.split_once("&quot;"))
            .or_else(|| {
                html.split_once(r#""countrycode":""#)
                    .and_then(|(_, v)| v.split_once('"'))
            })?;
        Self::parse(raw.0)
    }
    // Called only by network workers. No Steam cookies or authentication.
    fn public_store() -> &'static Self {
        static DEFAULT: std::sync::OnceLock<Country> = std::sync::OnceLock::new();
        DEFAULT.get_or_init(|| {
            native::store_header("/?l=russian")
                .as_deref()
                .and_then(Self::from_store)
                .or_else(|| native::windows_country().as_deref().and_then(Self::parse))
                .unwrap_or(Country(*b"us"))
        })
    }
}
impl Region {
    // The country of an anonymous storefront can differ from the Steam wallet.
    // Keep an explicit confirmation separate from library edits and scoped to one account.
    fn market_path(user: u64) -> PathBuf {
        data_path().join(format!("market-{user}.json"))
    }

    fn with_profile(mut self, user: u64) -> Self {
        if user != 0 {
            self.apply_market(&json(&Self::market_path(user)));
        }
        self
    }

    fn apply_market(&mut self, value: &Value) {
        if let Some(country) = value["steam"].as_str().and_then(Country::parse) {
            self.steam = Some(country);
        }
        if let Some(country) = value["epic"].as_str().and_then(Country::parse) {
            self.epic = Some(country);
        }
    }

    #[cfg(feature = "previews")]
    pub fn preview_market() -> Self {
        let sources = Sources::detect();
        let user = steam::profile_id(&steam::profile(&sources.steam, sources.active));
        Self::default().with_profile(user)
    }

    pub(crate) fn steam(&self) -> &str {
        self.steam
            .as_ref()
            .unwrap_or_else(|| Country::public_store())
            .code()
    }
    fn epic(&self) -> &str {
        self.epic
            .as_ref()
            .unwrap_or_else(|| Country::public_store())
            .code()
    }
}
#[test]
fn separate_price_markets_without_a_saved_selector() {
    let region = Region {
        steam: Country::from_store("country_code&quot;:&quot;PL&quot;"),
        epic: Country::parse("CA"),
    };
    assert!(region.steam.is_some());
    assert_eq!((region.steam(), region.epic()), ("pl", "ca"));
    assert_eq!(
        Country::from_store(r#"{"countrycode":"UA"}"#),
        Country::parse("ua")
    );
    assert_eq!(Country::parse("ru-RU"), None);
    assert_eq!(Country::parse("U&"), None);
    assert_eq!(Country::parse(""), None);
}
#[test]
fn confirmed_country_beats_public_store_and_respects_epic_country() {
    let mut region = Region::default();
    region.apply_market(&serde_json::json!({"steam":"UA","epic":"US"}));
    assert_eq!((region.steam(), region.epic()), ("ua", "us"));
    region.epic = Country::parse("CA");
    region.apply_market(&serde_json::json!({"steam":"junk"}));
    assert_eq!((region.steam(), region.epic()), ("ua", "ca"));
    assert_eq!(Region::default().with_profile(0), Region::default());
    assert_ne!(Region::market_path(1), Region::market_path(2));
}
#[test]
#[ignore = "read-only regional Steam price comparison"]
fn steam_ukrainian_search_and_product_agree() {
    let mut region = Region::default();
    region.apply_market(&serde_json::json!({"steam":"UA"}));
    let price = network::price(1091500, region).expect("product price");
    let search = search::find("Cyberpunk 2077", region);
    let (_, amount) = search
        .rows
        .iter()
        .filter_map(|row| row.steam.as_ref())
        .find(|(id, _)| *id == 1091500)
        .expect("search price");
    println!("Steam product: {price}, search: {amount}");
    assert!(amount.ends_with(" ₴") && price.ends_with(amount.as_str()));
}

pub const GB: u64 = 1_000_000_000;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn local() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
}
pub fn data_path() -> PathBuf {
    local().join("DashLauncher")
}
fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn files(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}
pub fn json(path: &Path) -> Value {
    serde_json::from_str(read(path).trim_start_matches('\u{feff}')).unwrap_or_default()
}
fn latest(items: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    items
        .filter(|p| p.exists())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn drive(p: &Path) -> char {
    p.to_string_lossy()
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('-')
}
pub fn age(stamp: u64) -> String {
    if stamp == 0 {
        return "Нет запусков".into();
    }
    let delta = now().saturating_sub(stamp);
    match delta / 86400 {
        0 if delta < 3600 => format!("{} мин назад", delta / 60),
        0 => format!("{} ч назад", delta / 3600),
        1 => "Вчера".into(),
        n => format!("{n} дн. назад"),
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct SavedShelf {
    pub name: String,
    pub items: Vec<String>,
    pub folded: bool,
    pub special: u8,
}
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Prefs {
    #[serde(rename = "navigation_at_top", default = "default_enabled")]
    pub top_nav: bool,
    pub hide_browser: bool,
    #[serde(rename = "direct_steam_requests", default = "default_enabled")]
    pub steam_commands: bool,
    pub hide_library_news: bool,
    pub seen: Vec<crate::curation::Seen>,
    pub favorites: Option<Vec<String>>,
    pub groups: Vec<SavedShelf>,
    pub shortcuts: Vec<(String, PathBuf)>,
    pub lookup_art: std::collections::HashSet<String>,
    pub start_page: usize,
    pub hidden: std::collections::HashSet<String>,
    pub hidden_metadata: HashMap<String, (u32, String)>,
    pub private: std::collections::HashSet<String>,
    pub steam_groups: HashMap<String, Vec<String>>,
    pub imported_favorites: Option<Vec<String>>,
    pub still: bool,
    pub neutral: bool,
    pub list: bool,
    pub flat: bool,
    pub played: HashMap<String, Play>,
    pub observed: HashMap<String, BTreeMap<u64, u32>>,
    pub primary: HashMap<String, usize>, // numeric choices made in earlier versions
    pub preferred: HashMap<String, Target>,
}
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Play {
    pub seconds: u64,
    pub last: u64,
    pub days: BTreeMap<u64, u64>,
    pub sessions: u32,
    pub latest: u64,
    pub longest: u64,
}
impl Play {
    pub fn record(&mut self, time: u64, elapsed: u64, start: bool) {
        if start {
            self.sessions = self.sessions.saturating_add(1);
            self.latest = 0;
        }
        self.seconds += elapsed;
        self.last = time;
        self.latest += elapsed;
        self.longest = self.longest.max(self.latest);
        let day = time / 86400;
        *self.days.entry(day).or_default() += elapsed;
        self.days.retain(|d, _| d.saturating_add(93) > day);
    }
}
pub fn hidden_name(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "скрыто" | "скрытые" | "hidden" | "скрытые игры"
    )
}
fn default_enabled() -> bool {
    true
}
impl Prefs {
    fn load_navigation_and_prefs(data: &str) -> Self {
        serde_json::from_str(data).unwrap_or_else(|_| Self {
            top_nav: true,
            steam_commands: true,
            ..Default::default()
        })
    }
    // A changed total reveals play outside DASH. Keep at most one sample per day,
    // plus the last sample preceding the window. Never add a store total to a session.
    pub fn observe_time(&mut self, g: &Game, at: u64) -> bool {
        let series = self.observed.entry(g.uid.clone()).or_default();
        let day = at / 86400;
        if let Some((&previous, &value)) = series.last_key_value() {
            if previous > day || value == g.time {
                return false;
            }
            if g.time < value {
                series.clear();
            }
        }
        let cutoff = day.saturating_sub(93);
        if let Some((&anchor, _)) = series.range(..cutoff).next_back() {
            series.retain(|d, _| *d >= anchor);
        }
        series.insert(day, g.time);
        true
    }
    pub fn observed_seconds(&self, g: &Game, first: u64, at: u64) -> u64 {
        let Some(samples) = self.observed.get(&g.uid) else {
            return 0;
        };
        let base = samples
            .range(..first / 86400)
            .next_back()
            .or_else(|| samples.first_key_value());
        let Some((&start, &minutes)) = base else {
            return 0;
        };
        if start > at / 86400 {
            return 0;
        }
        u64::from(g.time.saturating_sub(minutes)) * 60
    }

    // Merge additions and removals from Steam without losing DASH-only edits
    // or the order chosen by drag and drop.
    pub fn reconcile(&mut self, groups: &[SavedShelf], favorites: &[String]) {
        fn merge(local: &mut Vec<String>, old: &[String], current: &[String]) {
            local.retain(|id| !old.contains(id) || current.contains(id));
            for id in current {
                if !old.contains(id) && !local.contains(id) {
                    local.push(id.clone());
                }
            }
        }
        if let Some(local) = self.favorites.as_mut() {
            merge(
                local,
                self.imported_favorites.as_deref().unwrap_or(&[]),
                favorites,
            );
        }
        self.imported_favorites = Some(favorites.to_vec());
        self.groups.retain(|s| {
            !hidden_name(&s.name)
                && (!self.steam_groups.contains_key(&s.name)
                    || groups.iter().any(|g| g.name == s.name)
                    || s.special != 0
                    || s.items
                        .iter()
                        .any(|uid| !self.steam_groups[&s.name].contains(uid)))
        });
        for group in groups {
            if let Some(local) = self
                .groups
                .iter_mut()
                .find(|g| g.special == 0 && g.name == group.name)
            {
                merge(
                    &mut local.items,
                    self.steam_groups
                        .get(&group.name)
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                    &group.items,
                );
            } else {
                self.groups.push(group.clone());
            }
        }
        self.steam_groups = groups
            .iter()
            .map(|g| (g.name.clone(), g.items.clone()))
            .collect();
    }
    pub fn restore_source(&self, game: &mut Game) {
        let index = if let Some(target) = self.preferred.get(&game.uid) {
            game.sources.iter().position(|s| &s.target == target)
        } else {
            self.primary.get(&game.uid).copied()
        };
        if let Some(i) = index.filter(|&i| i < game.sources.len()) {
            select(game, i);
        }
    }
    pub fn path(user: u64) -> PathBuf {
        data_path().join(format!("library-{user}.json"))
    }
    pub fn save(&self, user: u64) -> std::io::Result<()> {
        self.save_version(user, Self::ticket())
    }
    // Reserve in the UI thread before handing a preferences snapshot to a worker.
    pub fn ticket() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
    pub fn save_version(&self, user: u64, ticket: u64) -> std::io::Result<()> {
        use std::sync::Mutex;
        static SAVED: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());
        let bytes = serde_json::to_vec_pretty(self)?;
        let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        if saved.get(&user).is_some_and(|&last| last >= ticket) {
            return Ok(());
        }
        fs::create_dir_all(data_path())?;
        let path = Self::path(user);
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temp, bytes)?;
        fs::rename(temp, path)?;
        saved.insert(user, ticket);
        Ok(())
    }
}
#[derive(Default)]
pub struct Report {
    pub region: Region,
    pub games: Vec<Game>,
    pub contacts: Vec<Contact>,
    pub drives: BTreeMap<char, (u64, u64)>,
    pub steam_drives: BTreeMap<char, (PathBuf, u64)>,
    pub user: u64,
    pub name: String,
    pub avatar: Option<PathBuf>,
    pub prefs: Prefs,
    pub groups: Vec<SavedShelf>,
    pub favorites: Vec<String>,
    pub hidden_steam: std::collections::HashSet<u32>,
}
pub fn catalog() -> Vec<Game> {
    let mut games = fixtures::library();
    for g in &mut games {
        g.owned = false;
        g.time = 0;
        g.drive = '-';
        g.last = age(0);
        g.favorite = false;
        g.trophies = None;
        g.gb = 0;
    }
    games
}
pub fn index(games: &mut Vec<Game>, id: u32, title: &str, store: Store, uid: String) -> usize {
    if let Some(i) = games
        .iter()
        .position(|g| g.uid == uid || (id != 0 && g.steam == id))
    {
        return i;
    }
    if let Some(i) = games
        .iter()
        .position(|g| (id == 0 || g.steam == 0) && g.matches_name(title))
    {
        return i;
    }
    let mut g = Game::new(
        "custom",
        title,
        store,
        (0, 0),
        0,
        '-',
        "Нет запусков",
        None,
        0x414141,
    );
    g.uid = uid;
    g.steam = id;
    g.owned = false;
    games.push(g);
    games.len() - 1
}
pub fn attach(g: &mut Game, source: Launch) {
    if g.sources.iter().any(|s| s.target == source.target) {
        return;
    }
    g.owned = true;
    if !source.dir.as_os_str().is_empty() {
        g.sources.insert(0, source)
    } else {
        g.sources.push(source)
    }
    select(g, 0);
}
pub fn select(g: &mut Game, slot: usize) {
    let idx = if slot < g.sources.len() { slot } else { 0 };
    g.sources.swap(0, idx);
    let primary = &g.sources[0];
    g.store = primary.target.store();
    g.drive = drive(&primary.dir);
    g.gb = ((g.sources.iter().map(|s| s.bytes).sum::<u64>() + GB / 2) / GB) as u32;
}
pub fn bytes(g: &Game, disk: char) -> u64 {
    g.sources
        .iter()
        .filter(|s| disk == '*' || drive(&s.dir) == disk)
        .map(|s| s.bytes)
        .sum()
}
pub fn add_file(games: &mut Vec<Game>, title: &str, path: PathBuf) -> usize {
    let id = best_match(games, title).unwrap_or_else(|| {
        index(
            games,
            0,
            title,
            Store::Local,
            format!("file:{}", path.display()),
        )
    });
    let dir = path.parent().unwrap_or(Path::new("")).to_owned();
    if games[id].key == "custom" {
        // Optional per-game artwork, kept alongside a local executable.
        let root = dir.join(".dash");
        let pics = ["cover", "hero", "logo"].map(|slot| {
            ["png", "jpg", "webp", "jpeg"]
                .into_iter()
                .map(|ext| root.join(format!("{slot}.{ext}")))
                .find(|p| p.is_file())
        });
        if pics.iter().any(Option::is_some) {
            games[id].key = crate::art::register(format!("files-{}", games[id].uid), pics);
        }
    }
    let bytes = if games[id].sources.iter().any(|s| s.dir == dir) {
        0
    } else {
        path.metadata().map_or(0, |m| m.len())
    };
    attach(
        &mut games[id],
        Launch {
            target: Target::File(path),
            dir,
            bytes,
        },
    );
    id
}
pub struct Sources {
    steam: PathBuf,
    active: u32,
    epic: PathBuf,
    classic: PathBuf,
}
impl Sources {
    pub fn detect() -> Self {
        Self {
            steam: native::steam_folder(),
            active: native::number(r"Software\Valve\Steam\ActiveProcess", "ActiveUser"),
            epic: local().join("com.epicgames.eglv2"),
            classic: PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default())
                .join("Epic"),
        }
    }
    // Probe only known game metadata. No recursive disk walks or client processes.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut files = vec![];
        steam::sources(&self.steam, self.active, &mut files);
        epic::sources(&self.epic, &self.classic, &mut files);
        files.sort_unstable();
        let mut hash = DefaultHasher::new();
        for path in files {
            path.hash(&mut hash);
            if let Ok(meta) = path.metadata() {
                meta.len().hash(&mut hash);
                meta.modified().ok().hash(&mut hash);
            }
        }
        hash.finish()
    }
    fn collect(&self) -> Report {
        let mut r = Report {
            games: catalog(),
            ..Default::default()
        };
        steam::load(&mut r, &self.steam, self.active);
        for dir in steam::libraries(&self.steam) {
            let disk = drive(&dir);
            if disk != '-' && dir.join("steamapps").is_dir() {
                if let Some((_, free)) = native::capacity(disk) {
                    r.steam_drives.entry(disk).or_insert((dir, free));
                }
            }
        }
        epic::load(&mut r, &self.epic, &self.classic);
        r
    }
    pub fn scan(&self) -> Report {
        let mut r = self.collect();
        r.region = r.region.with_profile(r.user);
        r.prefs = Prefs::load_navigation_and_prefs(&read(&Prefs::path(r.user)));
        r.prefs.reconcile(&r.groups, &r.favorites);
        for (title, file) in &r.prefs.shortcuts {
            add_file(&mut r.games, title, file.clone());
        }
        for g in r.games.iter_mut().filter(|g| g.owned) {
            if let Some(p) = r.prefs.played.get(&g.uid) {
                g.time = g.time.max((p.seconds / 60) as u32);
                g.stamp = g.stamp.max(p.last);
                let cutoff = (now() / 86400).saturating_sub(13);
                g.recent = g
                    .recent
                    .max((p.days.range(cutoff..).map(|p| *p.1).sum::<u64>() / 60) as u32);
            }
            g.last = age(g.stamp);
            g.favorite = r
                .prefs
                .favorites
                .as_ref()
                .unwrap_or(&r.favorites)
                .contains(&g.uid);
            for source in &g.sources {
                let letter = drive(&source.dir);
                if letter != '-' && !r.drives.contains_key(&letter) {
                    if let Some(d) = native::capacity(letter) {
                        r.drives.insert(letter, d);
                    }
                }
            }
        }
        r
    }
}
#[cfg(feature = "previews")]
pub fn scan_for_preview() -> Report {
    Sources::detect().scan()
}
#[cfg(test)]
pub fn scan() -> Report {
    Sources::detect().scan()
}
pub fn launch_url(target: &Target, installed: bool) -> Option<String> {
    match target {
        Target::Steam(id) => Some(format!(
            "steam://{}/{id}",
            if installed { "run" } else { "install" }
        )),
        Target::Epic(app) if installed && !app.is_empty() => Some(format!(
            "com.epicgames.launcher://apps/{}?action=launch&silent=true",
            url::form_urlencoded::byte_serialize(app.as_bytes()).collect::<String>()
        )),
        Target::Epic(_) => Some("com.epicgames.launcher://library".into()),
        _ => None,
    }
}
pub fn scan_summary() {
    let r = Sources::detect().scan();
    println!("Steam: {} games, {} installed, {} with trophies. Epic: {} games, {} installed. Disks: {}. Cached contacts: {}. Shelves: {}. Minutes / 2 weeks: {}.",
        r.games.iter().filter(|g|g.available(Some(Store::Steam),false)).count(),
        r.games.iter().filter(|g|g.available(Some(Store::Steam),true)).count(),
        r.games.iter().filter(|g|g.trophies.is_some()).count(),
        r.games.iter().filter(|g|g.available(Some(Store::Epic),false)).count(),
        r.games.iter().filter(|g|g.available(Some(Store::Epic),true)).count(),
        r.drives.len(),r.contacts.len(),r.groups.len(),r.games.iter().map(|g|g.recent).sum::<u32>());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn empty(root: &Path) -> Sources {
        Sources {
            steam: root.join("Steam"),
            active: 11,
            epic: root.join("EGL"),
            classic: root.join("OldEpic"),
        }
    }
    fn put(path: PathBuf, body: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    #[test]
    fn arbitrary_local_game_accepts_its_own_artwork() {
        let temp = tempfile::tempdir().unwrap();
        let mut games = Vec::new();
        let exe = temp.path().join("Demo.exe");
        put(exe.clone(), "placeholder");
        put(temp.path().join(".dash/cover.jpg"), "");
        put(temp.path().join(".dash/logo.png"), "");
        let index = add_file(&mut games, "Авторская игра", exe);
        let game = &games[index];
        assert!(game.installed() && game.owned);
        assert!(game.key.starts_with("files-") && crate::art::has_logo(game.key));
        assert_eq!(game.title, "Авторская игра");
    }
    #[test]
    fn client_data_can_appear_after_startup() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let initial = paths.fingerprint();
        assert!(!paths.collect().games.iter().any(|g| g.owned));
        let lib = temp.path().join("Другая библиотека");
        let escaped = lib.to_string_lossy().replace('\\', "\\\\");
        put(
            paths.steam.join("steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n\"1\"\n{{\n\"path\" \"{escaped}\"\n}}\n}}"),
        );
        let acf = lib.join("steamapps/appmanifest_1808500.acf");
        fs::create_dir_all(lib.join("steamapps/common/Test")).unwrap();
        put(
            acf.clone(),
            r#""AppState"
{
    "appid" "1808500"
    "name" "ARC Raiders"
    "installdir" "Test"
    "SizeOnDisk" "34000000000"
    "StateFlags" "4"
}"#,
        );
        let stamp = paths.fingerprint();
        assert_ne!(stamp, initial);
        let single = paths.collect();
        assert_eq!(single.games.iter().filter(|g| g.owned).count(), 1);
        assert!(single
            .games
            .iter()
            .any(|g| g.available(Some(Store::Steam), true)));
        let acc = paths.epic.join("cache/prod/account/test");
        put(
            acc.join("library-cache.json"),
            json!({"items":[
                {"recordType":"APPLICATION","owned":true,"title":"Arc-Raiders",
                    "appId":{"namespaceId":"ns","itemId":"product","appName":"arc"}},
                {"recordType":"APPLICATION","owned":false,"title":"Unowned",
                    "appId":{"appName":"not-owned"}}
            ]})
            .to_string(),
        );
        put(
            acc.join("playtime-cache.json"),
            json!({"items":[{"artifactId":"arc","totalTime":3600}]}).to_string(),
        );
        let both = paths.fingerprint();
        assert_ne!(stamp, both);
        assert_eq!(paths.fingerprint(), both);
        let r = paths.collect();
        let owned: Vec<_> = r.games.iter().filter(|g| g.owned).collect();
        assert_eq!(owned.len(), 1);
        assert_eq!(owned[0].time, 60);
        assert_eq!(owned[0].sources.len(), 2);
        assert!(owned[0].available(Some(Store::Steam), true));
        assert!(owned[0].available(Some(Store::Epic), false));
        assert!(!owned[0].available(Some(Store::Epic), true));
        let folder = temp.path().join("Epic Games/Arc");
        fs::create_dir_all(&folder).unwrap();
        put(paths.classic.join("EpicGamesLauncher/Data/Manifests/a.item"),
            json!({"AppName":"arc","DisplayName":"Arc Raiders","InstallLocation":folder,"InstallSize":35000000000_u64}).to_string());
        let r = paths.collect();
        let g = r.games.iter().find(|g| g.owned).unwrap();
        assert_eq!(g.sources.len(), 2);
        assert!(g.available(Some(Store::Epic), true));
        assert_eq!(bytes(g, '*'), 69 * GB);
        assert!(g
            .sources
            .iter()
            .any(|s| s.target == Target::Epic("ns:product:arc".into())));
        fs::remove_file(acf).unwrap();
        assert_ne!(paths.fingerprint(), both);
        assert!(!paths
            .collect()
            .games
            .iter()
            .any(|g| g.available(Some(Store::Steam), false)));
    }
    #[test]
    fn steam_self_profile_uses_own_avatar_and_never_appears_in_contacts() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let hash = "ab".repeat(20);
        let other = "ef".repeat(20);
        put(paths.steam.join("userdata/11/config/localconfig.vdf"),
            format!("\"friends\"\n{{\n\"PersonaName\" \"Current\"\n\"11\"\n{{\n\"name\" \"Old\"\n\"avatar\" \"{hash}\"\n}}\n\"22\"\n{{\n\"name\" \"Friend\"\n\"avatar\" \"{other}\"\n}}\n}}"));
        let mine = paths
            .steam
            .join(format!("appcache/avatarcache/ab/{hash}_full.jpg"));
        let friend = paths
            .steam
            .join(format!("appcache/avatarcache/{other}_medium.jpg"));
        put(mine.clone(), "profile");
        put(friend.clone(), "friend");
        let report = paths.collect();
        assert_eq!(report.name, "Current");
        assert_eq!(report.avatar, Some(mine));
        assert_eq!(report.contacts.len(), 1);
        assert_eq!(report.contacts[0].name, "Friend");
        assert_eq!(Path::new(&report.contacts[0].avatar), friend.as_path());
    }
    #[test]
    fn steam_hidden_updates_are_authoritative_and_never_become_shelves() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = empty(tmp.path());
        let dir = paths.steam.join("userdata/11/config/cloudstorage");
        let body = |added: Vec<u32>| {
            json!([["user-collections.hidden",{"value":json!({"added":added,"removed":[111],"name":"Скрыто"}).to_string()}]]).to_string()
        };
        put(dir.join("cloud-storage-namespace-1.json"), body(vec![222]));
        put(
            dir.join("cloud-storage-namespace-1.modified.json"),
            body(vec![111, 333]),
        );
        let r = paths.collect();
        assert_eq!(r.hidden_steam, [333].into_iter().collect());
        assert!(r.groups.is_empty());
    }
    #[test]
    fn merge_keeps_drag_order_and_local_changes() {
        let mut p = Prefs::default();
        let group = |items: Vec<&str>| SavedShelf {
            name: "КООП".into(),
            items: items.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        p.reconcile(&[group(vec!["1", "2", "3"])], &[]);
        p.groups[0].items = vec!["3".into(), "local".into(), "1".into()];
        p.reconcile(&[group(vec!["2", "3", "4"])], &[]);
        assert_eq!(p.groups[0].items, ["3", "local", "4"]);
    }
    #[test]
    fn steam_queue_tracks_progress_pause_resume_and_completion() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let mut tracker = downloads::Tracker::default();
        let apps = paths.steam.join("steamapps");
        let file = apps.join("appmanifest_1422450.acf");
        let write = |flags: u32, done: u64| {
            put(file.clone(), format!("\"AppState\"\n{{\n\"appid\" \"1422450\"\n\"name\" \"Deadlock\"\n\"StateFlags\" \"{flags}\"\n\"BytesToDownload\" \"10000\"\n\"BytesDownloaded\" \"{done}\"\n}}"));
        };
        write(6, 0);
        let mut snapshot = || tracker.snapshot(&paths);
        assert_eq!(snapshot()[0].phase, downloads::Phase::Update);
        write(131074, 250);
        let before = snapshot();
        assert_eq!(before[0].phase, downloads::Phase::Downloading);
        write(131074, 2500);
        let mut after = snapshot();
        after[0].sample(&before[0], 1.);
        assert_eq!(after[0].speed, 2250);
        assert_eq!(after[0].progress(), Some(0.25));
        write(518, 2500);
        assert_eq!(snapshot()[0].phase, downloads::Phase::Paused);
        write(131074, 7500);
        assert_eq!(snapshot()[0].progress(), Some(0.75));
        write(4, 10000);
        assert!(snapshot().is_empty());
    }
    #[test]
    fn active_steam_profile_and_incomplete_epic_download() {
        let temp = tempfile::tempdir().unwrap();
        let mut paths = empty(temp.path());
        for (n, name) in [(11, "Alpha"), (22, "Beta")] {
            put(
                paths
                    .steam
                    .join(format!("userdata/{n}/config/localconfig.vdf")),
                format!("\"friends\"\n{{\n\"PersonaName\" \"{name}\"\n}}"),
            );
        }
        let stamp = paths.fingerprint();
        assert_eq!(paths.collect().name, "Alpha");
        paths.active = 22;
        assert_ne!(stamp, paths.fingerprint());
        assert_eq!(paths.collect().name, "Beta");
        put(
            paths
                .epic
                .join("cache/prod/account/test/library-cache.json"),
            "{",
        );
        put(paths.classic.join("EpicGamesLauncher/Data/Manifests/b.item"),
            json!({"AppName":"b","DisplayName":"Title","InstallLocation":temp.path(),"bIsIncompleteInstall":true}).to_string());
        assert!(!paths.collect().games.iter().any(|g| g.owned));
    }
}

#[test]
fn upgrade_defaults_only_once() {
    for old in [
        "",
        r#"{"top_nav":false,"steam_commands":false,"list":true}"#,
    ] {
        let mut p = Prefs::load_navigation_and_prefs(old);
        assert!(p.top_nav && p.steam_commands);
        p.top_nav = false;
        p.steam_commands = false;
        let restored = Prefs::load_navigation_and_prefs(&serde_json::to_string(&p).unwrap());
        assert!(!restored.top_nav && !restored.steam_commands);
        assert_eq!(restored.list, !old.is_empty());
    }
}
