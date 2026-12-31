use crate::{art, fixtures, model::*, native};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
pub mod discovery;
pub mod downloads;
mod epic;
pub(crate) use epic::game_index as epic_game_index;
pub(crate) use epic::installed_entry as epic_installed_entry;
#[cfg(test)]
pub(crate) use epic::installed_tags as epic_installed_tags;
pub(crate) use epic::{
    client_installation as epic_installation, ClientInstallation as EpicInstall,
};
pub mod network;
pub mod search;
mod steam;
pub(crate) use steam::COMMON_REDISTRIBUTABLES;

// Exclude sentinel IDs and Steam's shared component from game listings.
// The download tracker must still see the component's own transfers.
pub(crate) fn is_steam_game_id(id: u32) -> bool {
    !matches!(id, 0 | COMMON_REDISTRIBUTABLES | u32::MAX)
}

#[test]
fn steam_game_ids_exclude_sentinels_and_shared_redistributables() {
    assert!([0, COMMON_REDISTRIBUTABLES, u32::MAX]
        .into_iter()
        .all(|id| !is_steam_game_id(id)));
    assert!(is_steam_game_id(42));
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Region {
    only: Option<Store>,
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
    #[cfg(test)]
    pub(crate) fn test_market(code: &str) -> Self {
        let market = Country::parse(code).unwrap();
        Self {
            steam: Some(market),
            epic: Some(market),
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn for_store(store: Store) -> Self {
        Self {
            only: Some(store),
            ..Default::default()
        }
    }
    pub fn includes(&self, store: Store) -> bool {
        self.only.is_none_or(|s| s == store)
    }
    pub fn single(&self) -> Option<Store> {
        self.only
    }
    pub(crate) fn restrict(&mut self, steam: bool, epic: bool) {
        self.only = match (steam, epic) {
            (true, false) => Some(Store::Steam),
            (false, true) => Some(Store::Epic),
            _ => None,
        };
    }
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

    fn apply_steam_login(&mut self, code: Option<&str>) {
        if let Some(country) = code.and_then(Country::parse) {
            self.steam = Some(country);
        }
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

    // Comparing already loaded offers on the UI thread must never trigger
    // the network-backed anonymous storefront fallback.
    pub(crate) fn confirmed_markets(&self) -> (Option<&str>, Option<&str>) {
        (
            self.steam.as_ref().map(Country::code),
            self.epic.as_ref().map(Country::code),
        )
    }

    pub(crate) fn steam(&self) -> &str {
        self.steam
            .as_ref()
            .unwrap_or_else(|| Country::public_store())
            .code()
    }
    pub(crate) fn epic(&self) -> &str {
        static FALLBACK: std::sync::OnceLock<Country> = std::sync::OnceLock::new();
        self.epic
            .as_ref()
            .unwrap_or_else(|| {
                FALLBACK.get_or_init(|| {
                    native::windows_country()
                        .as_deref()
                        .and_then(Country::parse)
                        .unwrap_or(Country(*b"us"))
                })
            })
            .code()
    }
}
#[test]
fn separate_price_markets_without_a_saved_selector() {
    let region = Region {
        steam: Country::from_store("country_code&quot;:&quot;PL&quot;"),
        epic: Country::parse("CA"),
        only: None,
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
fn signed_in_market_overrides_local_store_only_for_that_provider() {
    let mut region = Region::default();
    region.apply_market(&serde_json::json!({"steam":"GB","epic":"US"}));
    region.apply_steam_login(Some("UA"));
    assert_eq!(region.steam(), "ua");
    assert_eq!(region.epic(), "us");
    for invalid in [None, Some("XX"), Some("UAH"), Some("12")] {
        region.apply_steam_login(invalid);
        assert_eq!(region.steam(), "ua");
    }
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
// A drive letter alone is not a persistent installation identity.
pub(in crate::library) fn folder_id(dir: &Path) -> Option<(u32, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    if !crate::install::is_local_folder(dir) {
        return None;
    }
    let handle = fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return None;
    }
    let file = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    (file != 0).then_some((info.dwVolumeSerialNumber, file))
}
fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn entries(path: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(path).into_iter().flatten().flatten()
}
fn files(path: &Path) -> impl Iterator<Item = PathBuf> {
    entries(path).map(|e| e.path())
}
pub fn json(path: &Path) -> Value {
    serde_json::from_str(read(path).trim_start_matches('\u{feff}')).unwrap_or_default()
}
fn latest(items: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    items
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok(), p)))
        .max_by_key(|(stamp, _)| *stamp)
        .map(|(_, p)| p)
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
    age_at(stamp, now())
}
fn age_at(stamp: u64, at: u64) -> String {
    if stamp == 0 {
        return "Нет запусков".into();
    }
    let Some(delta) = at.checked_sub(stamp) else {
        return "Дата неизвестна".into();
    };
    match delta / 86400 {
        0 if delta < 60 => "Только что".into(),
        0 if delta < 3600 => format!("{} мин назад", delta / 60),
        0 => format!("{} ч назад", delta / 3600),
        1 => "Вчера".into(),
        n => format!("{n} дн. назад"),
    }
}

impl Game {
    // A session can stay open long after the last library scan. Only use
    // the stored caption when the source has no timestamp to refresh.
    pub(crate) fn last_played_label(&self) -> String {
        if self.stamp == 0 {
            self.last.clone()
        } else {
            age(self.stamp)
        }
    }
}

#[test]
fn relative_age_handles_boundaries_and_invalid_timestamps() {
    let at = 1_800_000_000;
    for (elapsed, label) in [
        (0, "Только что"),
        (59, "Только что"),
        (60, "1 мин назад"),
        (3599, "59 мин назад"),
        (3600, "1 ч назад"),
        (86399, "23 ч назад"),
        (86400, "Вчера"),
        (172800, "2 дн. назад"),
    ] {
        assert_eq!(age_at(at - elapsed, at), label);
    }
    assert_eq!(age_at(0, at), "Нет запусков");
    assert_eq!(age_at(at + 1, at), "Дата неизвестна");
    assert_eq!(age_at(u64::MAX, at), "Дата неизвестна");
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct SavedShelf {
    pub name: String,
    pub items: Vec<String>,
    pub folded: bool,
    pub special: u8,
}
/// Which Steam session may announce games started in DASH.
/// The existing single-profile behaviour is the upgrade default.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GamePresence {
    LaunchOwner,
    Hidden,
    #[default]
    #[serde(other)]
    Primary,
}
impl GamePresence {
    pub fn permits(self, primary: bool) -> bool {
        match self {
            Self::Primary => primary,
            Self::LaunchOwner => true,
            Self::Hidden => false,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Primary => Self::Hidden,
            Self::Hidden => Self::LaunchOwner,
            Self::LaunchOwner => Self::Primary,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Primary => "Основной аккаунт",
            Self::Hidden => "Никому",
            Self::LaunchOwner => "Аккаунт запуска",
        }
    }
}
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Prefs {
    pub(crate) couch_home: crate::couch::hub::Options,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub game_agreements: HashMap<String, Vec<String>>,
    pub steam_playing: GamePresence,
    pub wishlist: Vec<crate::wishlist::Saved>,
    #[serde(rename = "navigation_at_top", default = "default_enabled")]
    pub top_nav: bool,
    pub hide_browser: bool,
    pub disable_discovery: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovery_folders: Vec<PathBuf>,
    /// Historical key. Always decimal megabytes per second, regardless of display units.
    pub download_mbps: u32,
    pub network_bits: bool,
    #[serde(
        default,
        deserialize_with = "crate::install::recent::read",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) completed_downloads: Vec<crate::install::recent::Record>,
    pub disable_update_scan: bool,
    pub game_updates: crate::install::UpdatePolicy,
    pub manual_updates: std::collections::HashSet<String>,
    pub skipped_builds: HashMap<String, String>,
    pub controls: crate::controls::Settings,
    pub overlay_shortcut: crate::overlay::Shortcut,
    #[serde(default)]
    pub overlay_shortcut_v2: bool,
    pub disable_overlay: bool,
    pub overlay_messages: bool,
    pub disable_chat_alerts: bool,
    pub disable_chat_sounds: bool,
    pub chat_alert_preview: bool,
    #[serde(deserialize_with = "read_manual_epic_chat")]
    pub manual_epic_chat: bool,
    pub disable_chat_preload: bool,
    pub disable_chat_cache: bool,
    pub hide_typing: bool,
    pub hide_incoming_calls: bool,
    pub overlay_notes: std::collections::HashMap<String, Vec<String>>,
    pub startup_couch: bool,
    #[serde(
        default,
        deserialize_with = "read_couch_volume",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) couch_volume_percent: Option<u8>,
    pub pause_while_playing: bool,
    pub schedule: crate::install::Schedule,
    pub english_games: bool,
    pub steam_files_default: String,
    pub steam_files_override: HashMap<u32, String>,
    #[serde(
        default,
        deserialize_with = "crate::install::play::read_settings",
        skip_serializing_if = "HashMap::is_empty"
    )]
    pub launch_settings: HashMap<String, crate::install::play::Settings>,
    pub install_drive: Option<char>,
    pub install_folders: std::collections::BTreeMap<char, PathBuf>,
    pub ignored_installs: Vec<Target>,
    pub hide_library_news: bool,
    pub disable_steam_autoclose: bool,
    pub disable_steam_freeze: bool,
    pub seen: Vec<crate::curation::Seen>,
    pub favorites: Option<Vec<String>>,
    pub groups: Vec<SavedShelf>,
    pub shortcuts: Vec<(String, PathBuf)>,
    pub lookup_art: std::collections::HashSet<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) artwork: HashMap<String, crate::artwork::Selection>,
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

fn read_manual_epic_chat<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(de)?
        .as_bool()
        .unwrap_or(false))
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
// A damaged sound preference must not reset unrelated settings or start at full volume.
fn read_couch_volume<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<u8>, D::Error> {
    Ok(serde_json::Value::deserialize(de)?
        .as_u64()
        .filter(|n| *n <= 100)
        .map(|n| n as u8))
}
impl Prefs {
    pub(crate) fn search_folders(&self) -> &[PathBuf] {
        if self.disable_discovery {
            &[]
        } else {
            &self.discovery_folders[..self.discovery_folders.len().min(discovery::MAX_FOLDERS)]
        }
    }

    pub(crate) fn epic_chat_autoload(&self) -> bool {
        !self.manual_epic_chat
    }

    pub(crate) fn couch_volume(&self) -> u8 {
        self.couch_volume_percent.unwrap_or(40).min(100)
    }

    pub(crate) fn couch_volume_label(&self) -> String {
        match self.couch_volume() {
            0 => "Выкл.".into(),
            level => format!("{level} %"),
        }
    }

    pub(crate) fn step_couch_volume(&mut self, forward: bool) {
        let current = self.couch_volume();
        self.couch_volume_percent = Some(if forward {
            (current + 10).min(100)
        } else {
            current.saturating_sub(10)
        });
    }

    fn load_navigation_and_prefs(data: &str) -> Self {
        let mut prefs: Self = serde_json::from_str(data).unwrap_or_else(|_| Self {
            top_nav: true,
            overlay_shortcut_v2: true,
            ..Default::default()
        });
        if !prefs.overlay_shortcut_v2 {
            if prefs.overlay_shortcut == crate::overlay::Shortcut::ShiftF2 {
                prefs.overlay_shortcut = crate::overlay::Shortcut::ShiftTab;
            }
            prefs.overlay_shortcut_v2 = true;
        }
        prefs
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
        use std::collections::HashSet;
        fn merge(local: &mut Vec<String>, old: &[String], current: &[String]) {
            if old == current {
                return;
            }
            // Keep manual removals even if Steam still lists those games.
            // Append only genuinely new Steam entries, in Steam's order.
            let previous: HashSet<_> = old.iter().collect();
            let latest: HashSet<_> = current.iter().collect();
            local.retain(|id| !previous.contains(id) || latest.contains(id));
            let mut seen: HashSet<_> = local.iter().collect();
            let additions: Vec<_> = current
                .iter()
                .filter(|id| !previous.contains(id) && seen.insert(*id))
                .cloned()
                .collect();
            local.extend(additions);
        }
        if let Some(local) = self.favorites.as_mut() {
            merge(
                local,
                self.imported_favorites.as_deref().unwrap_or(&[]),
                favorites,
            );
        }
        self.imported_favorites = Some(favorites.to_vec());
        let present: HashSet<_> = groups.iter().map(|g| &g.name).collect();
        self.groups.retain(|s| {
            if hidden_name(&s.name) {
                return false;
            }
            if s.special != 0 || present.contains(&s.name) {
                return true;
            }
            let Some(imported) = self.steam_groups.get(&s.name) else {
                return true;
            };
            // Preserve a locally extended folder if it disappeared from Steam.
            let previous: HashSet<_> = imported.iter().collect();
            s.items.iter().any(|uid| !previous.contains(uid))
        });
        let mut positions = HashMap::new();
        for (i, s) in self
            .groups
            .iter()
            .enumerate()
            .filter(|(_, s)| s.special == 0)
        {
            positions.entry(s.name.clone()).or_insert(i);
        }
        for group in groups {
            if let Some(&i) = positions.get(&group.name) {
                merge(
                    &mut self.groups[i].items,
                    self.steam_groups
                        .get(&group.name)
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                    &group.items,
                );
            } else {
                if group.special == 0 {
                    positions.insert(group.name.clone(), self.groups.len());
                }
                self.groups.push(group.clone());
            }
        }
        self.steam_groups = groups
            .iter()
            .map(|g| (g.name.clone(), g.items.clone()))
            .collect();
    }
    // Disk discovery precedes the account catalogs. A mixed game can therefore
    // change from steam:<id> to epic:<app> (or back) after an install changes.
    // Move only this profile's choice, never infer a license from the title.
    pub(crate) fn remap_store_choices(&mut self, games: &mut [Game]) {
        if self.preferred.is_empty() {
            return;
        }
        let mut candidates = Vec::new();
        for (i, game) in games.iter().enumerate() {
            if self.preferred.contains_key(&game.uid) {
                continue;
            }
            let Some(alias) = other_store_uid(game) else {
                continue;
            };
            if self.preferred.get(&alias).is_some_and(|target| {
                target.store() != Store::Local && game.sources.iter().any(|s| &s.target == target)
            }) {
                candidates.push((i, alias));
            }
        }
        if candidates.is_empty() {
            return;
        }
        let mut uids = HashMap::new();
        let mut copies = HashMap::new();
        for game in games.iter() {
            *uids.entry(game.uid.as_str()).or_insert(0usize) += 1;
            for source in &game.sources {
                *copies.entry(&source.target).or_insert(0usize) += 1;
            }
        }
        candidates.retain(|(i, alias)| {
            let game = &games[*i];
            !uids.contains_key(alias.as_str())
                && uids[game.uid.as_str()] == 1
                && game.sources.iter().all(|s| copies[&s.target] == 1)
        });
        for (i, alias) in candidates {
            let game = &mut games[i];
            if let Some(target) = self.preferred.remove(&alias) {
                self.primary.remove(&game.uid);
                self.preferred.insert(game.uid.clone(), target);
                self.restore_source(game);
            }
        }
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
    pub(crate) fn load(user: u64) -> Self {
        Self::load_navigation_and_prefs(&read(&Self::path(user)))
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
// A candidate for a catalog association, never a launch command or grant.
// Only a matching Windows manifest from that owner's Epic account can
// associate an internal publisher ID with the store's artifact.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct EpicProbe {
    pub app: String,
    pub version: String,
    pub dir: PathBuf,
    pub manifest: PathBuf,
    pub digest: [u8; 32],
    pub uid: String,
    pub bytes: u64,
}

#[derive(Default)]
pub struct Report {
    pub region: Region,
    pub games: Vec<Game>,
    pub contacts: Vec<Contact>,
    pub drives: BTreeMap<char, (u64, u64)>,
    pub steam_drives: BTreeMap<char, (PathBuf, u64)>,
    pub user: u64,
    pub profile_key: u64,
    pub name: String,
    pub avatar: Option<PathBuf>,
    pub prefs: Prefs,
    pub groups: Vec<SavedShelf>,
    pub favorites: Vec<String>,
    pub(crate) steam_collections_loaded: bool,
    pub hidden_steam: std::collections::HashSet<u32>,
    /// Validated Steam copies with a missing executable, keyed by their actual installation.
    pub(crate) repair: std::collections::HashSet<(Target, PathBuf)>,
    pub(crate) removed_epic: std::collections::HashSet<PathBuf>,
    pub(crate) epic_probes: Vec<EpicProbe>,
    // Resolve package manifests once in the background, never in the UI or a process poll.
    pub(crate) xbox_executables: std::collections::HashMap<Target, PathBuf>,
}
impl Report {
    fn reconcile_collections(&mut self, linked_steam: bool) {
        if linked_steam && !self.steam_collections_loaded {
            if self.prefs.favorites.is_none() && self.favorites.is_empty() {
                self.favorites = self.prefs.imported_favorites.clone().unwrap_or_default();
            }
            return;
        }
        self.prefs.reconcile(&self.groups, &self.favorites);
    }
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
    index_matching(games, id, title, store, uid, |_| true)
}
pub(crate) fn index_matching(
    games: &mut Vec<Game>,
    id: u32,
    title: &str,
    store: Store,
    uid: String,
    allowed: impl Fn(&Game) -> bool,
) -> usize {
    find_matching(games, id, title, &uid, allowed)
        .unwrap_or_else(|| append_game(games, id, title, store, uid))
}
pub(crate) fn find_matching(
    games: &[Game],
    id: u32,
    title: &str,
    uid: &str,
    allowed: impl Fn(&Game) -> bool,
) -> Option<usize> {
    games
        .iter()
        .position(|g| (g.uid == uid || (id != 0 && g.steam == id)) && allowed(g))
        .or_else(|| {
            games
                .iter()
                .position(|g| (id == 0 || g.steam == 0) && g.matches_name(title) && allowed(g))
        })
}
pub(crate) fn append_game(
    games: &mut Vec<Game>,
    id: u32,
    title: &str,
    store: Store,
    uid: String,
) -> usize {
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

/// One append-only account import. Steam checks its app ID map first. Keep
/// candidates in report order so a rejected edition can yield to the next one.
pub(crate) struct AccountIndex {
    store: Store,
    uids: HashMap<String, Vec<usize>>,
    names: HashMap<String, Vec<usize>>,
}
impl AccountIndex {
    pub(crate) fn new(games: &[Game], store: Store) -> Self {
        let mut index = Self {
            store,
            uids: HashMap::new(),
            names: HashMap::new(),
        };
        let prefix = if store == Store::Steam {
            "steam:"
        } else {
            "epic:"
        };
        for (i, g) in games.iter().enumerate() {
            if g.uid.starts_with(prefix) {
                index.uids.entry(g.uid.clone()).or_default().push(i);
            }
            if store == Store::Steam && g.steam != 0 {
                continue;
            }
            index.add_name(i, normalize(&g.title));
            for alias in fixtures::aliases(g.key) {
                index.add_name(i, normalize(alias));
            }
        }
        index
    }

    fn add_name(&mut self, i: usize, name: String) {
        if !name.is_empty() {
            let candidates = self.names.entry(name).or_default();
            if let Err(pos) = candidates.binary_search(&i) {
                candidates.insert(pos, i);
            }
        }
    }

    pub(crate) fn find_or_add(
        &mut self,
        games: &mut Vec<Game>,
        id: u32,
        title: &str,
        uid: String,
        allowed: impl Fn(&Game) -> bool,
    ) -> usize {
        for &i in self.uids.get(&uid).into_iter().flatten() {
            if allowed(&games[i]) {
                return i;
            }
        }
        let name = normalize(title);
        for &i in self.names.get(&name).into_iter().flatten() {
            let g = &games[i];
            // Steam may have claimed this row, or Epic may have renamed it.
            if (id == 0 || g.steam == 0) && allowed(g) && g.matches_name(title) {
                return i;
            }
        }
        let i = append_game(games, id, title, self.store, uid);
        if self.store == Store::Epic {
            self.uids.entry(games[i].uid.clone()).or_default().push(i);
            self.add_name(i, name);
        }
        i
    }
}

fn other_store_uid(game: &Game) -> Option<String> {
    if game.sources.len() < 2 {
        return None;
    }
    let (mut steam, mut epic) = (None, None);
    for source in &game.sources {
        match &source.target {
            Target::Steam(id) if *id != 0 && steam.is_none() => steam = Some(*id),
            Target::Epic(app) if !app.is_empty() && epic.is_none() => epic = Some(app),
            Target::File(_) | Target::Xbox(_) => continue,
            _ => return None,
        }
    }
    let (steam, epic) = (steam?, epic?);
    let steam = format!("steam:{steam}");
    let epic = format!("epic:{epic}");
    if game.uid == steam {
        Some(epic)
    } else if game.uid == epic {
        Some(steam)
    } else {
        None
    }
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
    attach_file(games, id, path);
    id
}
fn attach_file(games: &mut [Game], id: usize, path: PathBuf) {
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
}
pub struct Sources {
    roots: Vec<PathBuf>,
    steam: PathBuf,
    steam_history: Option<PathBuf>,
    active: u32,
    epic: PathBuf,
    classic: PathBuf,
}
pub(crate) fn epic_profile_key(id: &str) -> u64 {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(id.as_bytes());
    u64::from_le_bytes(hash[..8].try_into().unwrap()) | (1u64 << 63)
}
#[test]
fn separate_profiles_and_markets() {
    assert_ne!(epic_profile_key("one"), epic_profile_key("two"));
    assert!(epic_profile_key("one") > 1u64 << 63);
    for (steam, epic) in [(true, true), (false, true), (true, false), (false, false)] {
        let mut market = Region::default();
        market.restrict(steam, epic);
        assert_eq!(market.includes(Store::Steam), steam || !epic);
        assert_eq!(market.includes(Store::Epic), epic || !steam);
    }
}
impl Sources {
    pub fn detect() -> Self {
        Self {
            roots: discovery::roots(),
            steam: native::steam_folder(),
            steam_history: (!cfg!(any(test, feature = "previews")))
                .then(|| data_path().join("steam-libraries-v1.json")),
            active: native::number(r"Software\Valve\Steam\ActiveProcess", "ActiveUser"),
            epic: local().join("com.epicgames.eglv2"),
            classic: PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default())
                .join("Epic"),
        }
    }
    pub(crate) fn steam_libraries(&self) -> Vec<PathBuf> {
        steam::libraries(self)
    }
    // Probe only known game metadata. No recursive disk walks or client processes.
    #[cfg(test)]
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint_with_folders(&[])
    }
    #[cfg(test)]
    pub fn fingerprint_with_folders(&self, custom: &[PathBuf]) -> u64 {
        self.fingerprint_scan(custom, true, None)
    }
    pub fn fingerprint_scan(
        &self,
        custom: &[PathBuf],
        discover: bool,
        profile: Option<u64>,
    ) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut files = vec![];
        steam::sources(self, &mut files, profile);
        epic::sources(&self.epic, &self.classic, &mut files, profile.is_none());
        if discover {
            files.extend(self.roots.iter().cloned());
            files.extend(discovery::custom_roots(&self.roots));
        }
        files.push(crate::install::registry());
        files.sort_unstable();
        let mut hash = DefaultHasher::new();
        // LastPlayed in a machine-wide ACF belongs to the active client user.
        self.active.hash(&mut hash);
        profile.hash(&mut hash);
        discovery::hash_search_folders(custom, &mut hash);
        for path in files {
            path.hash(&mut hash);
            if let Ok(meta) = path.metadata() {
                meta.len().hash(&mut hash);
                meta.modified().ok().hash(&mut hash);
            }
        }
        hash.finish()
    }
    #[cfg(test)]
    fn collect(&self) -> Report {
        self.collect_for(None, true)
    }
    #[cfg(test)]
    fn collect_for(&self, steam_id: Option<u64>, preview_local_profile: bool) -> Report {
        self.collect_sources(steam_id, preview_local_profile, &mut |_| {})
    }

    fn collect_sources(
        &self,
        steam_id: Option<u64>,
        preview_local_profile: bool,
        stage: &mut impl FnMut(&'static str),
    ) -> Report {
        let mut r = Report {
            games: catalog(),
            ..Default::default()
        };
        let builtin = r.games.len();
        let libraries = steam::libraries(self);
        steam::load(
            &mut r,
            &self.steam,
            self.active,
            &libraries,
            self.steam_history
                .as_deref()
                .filter(|_| !preview_local_profile),
            (!preview_local_profile).then_some(steam_id.unwrap_or_default()),
        );
        if !preview_local_profile && steam_id != Some(r.user) {
            r.user = 0;
            r.name.clear();
            r.avatar = None;
            r.contacts.clear();
            r.favorites.clear();
            r.groups.clear();
            r.hidden_steam.clear();
            r.region = Region::default();
            // Before merging by title, discard another user's uninstalled
            // rows and progress, including on games shared with Epic.
            let mut row = 0;
            r.games.retain_mut(|game| {
                row += 1;
                game.time = 0;
                game.recent = 0;
                game.stamp = 0;
                game.favorite = false;
                game.trophies = None;
                game.awards.clear();
                game.sources.retain(|s| s.dir.is_absolute());
                if game.sources.is_empty() {
                    game.owned = false;
                    game.drive = '-';
                    game.gb = 0;
                    return row <= builtin;
                }
                select(game, 0);
                true
            });
        }
        for dir in libraries {
            let disk = drive(&dir);
            if disk != '-' && dir.join("steamapps").is_dir() {
                if let Some((_, free)) = native::capacity(disk) {
                    r.steam_drives.entry(disk).or_insert((dir, free));
                }
            }
        }
        stage("Steam");
        epic::load(&mut r, &self.epic, &self.classic, preview_local_profile);
        stage("Epic");
        r
    }
    pub fn scan(&self) -> Report {
        self.scan_account(None, None, true)
    }
    pub fn scan_profiles(
        &self,
        steam: Vec<crate::accounts::SteamLibrary>,
        epic: Vec<std::sync::Arc<crate::accounts::epic::Library>>,
    ) -> Report {
        use crate::accounts::profiles::{merged_epic, merged_steam};
        self.scan_account(
            merged_steam(steam).as_ref(),
            merged_epic(epic).as_deref(),
            false,
        )
    }
    pub fn scan_account(
        &self,
        account: Option<&crate::accounts::SteamLibrary>,
        egs: Option<&crate::accounts::epic::Library>,
        preview_local_profile: bool,
    ) -> Report {
        let mut started = std::env::var_os("DASH_SCAN_TIMINGS").map(|_| std::time::Instant::now());
        let mut stages = String::new();
        let mut stage = |label: &'static str| {
            if let Some(t) = started.as_mut() {
                use std::fmt::Write;
                let _ = writeln!(stages, "{label}_us={}", t.elapsed().as_micros());
                *t = std::time::Instant::now();
            }
        };
        let local_preview = preview_local_profile && account.is_none() && egs.is_none();
        // The authenticated profile is known before disk discovery starts.
        // For a local diagnostic the active Windows Steam profile can change
        // during the scan, so re-check the key before applying any preferences.
        let key = if let Some(steam) = account {
            steam.id
        } else if let Some(epic) = egs {
            epic_profile_key(&epic.id)
        } else if local_preview {
            steam::profile_id(&steam::profile(&self.steam, self.active))
        } else {
            0
        };
        let prefs = Prefs::load(key);
        let xbox = discovery::prepare(self, &prefs);
        stage("Prepare");
        let mut r = self.collect_sources(account.map(|s| s.id), local_preview, &mut stage);
        if let Some(account) = account {
            account.populate(&mut r);
        }
        r.region = r.region.with_profile(r.user);
        r.region
            .apply_steam_login(account.and_then(|s| s.country.as_deref()));
        r.region.restrict(account.is_some(), egs.is_some());
        r.profile_key = r.user;
        if let Some(egs) = egs {
            epic::from_account(&mut r, egs);
            if account.is_none() {
                r.name = egs.name.clone();
                r.profile_key = epic_profile_key(&egs.id);
            }
        }
        stage("Accounts");
        crate::install::restore(&mut r, !local_preview);
        r.prefs = if r.profile_key == key {
            prefs
        } else {
            Prefs::load(r.profile_key)
        };
        r.reconcile_collections(account.is_some());
        for (title, file) in &r.prefs.shortcuts {
            add_file(&mut r.games, title, file.clone());
        }
        stage("Installs_and_prefs");
        if !r.prefs.disable_discovery {
            discovery::load(&mut r, self, egs, xbox);
        }
        stage("Discovery");
        let favorites: std::collections::HashSet<_> = r
            .prefs
            .favorites
            .as_ref()
            .unwrap_or(&r.favorites)
            .iter()
            .collect();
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
            g.favorite = favorites.contains(&g.uid);
            for source in &g.sources {
                let letter = drive(&source.dir);
                if letter != '-' && !r.drives.contains_key(&letter) {
                    if let Some(d) = native::capacity(letter) {
                        r.drives.insert(letter, d);
                    }
                }
            }
        }
        stage("Finalize");
        if !stages.is_empty() {
            eprint!("{stages}");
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
pub fn installed_build(dir: &Path, id: u32) -> Option<String> {
    steam::installed_metadata(dir, id).map(|(build, _)| build)
}

// A manifest alone is not proof that this client will start this copy.
// Discovery also sees disconnected libraries, old installations and manual
// imports. Only trust the client's own AppID → library mapping for hand-off.
pub(crate) fn steam_client_manages(root: &Path, dir: &Path, id: u32) -> bool {
    let Some(apps) = dir.parent().and_then(Path::parent) else {
        return false;
    };
    if id == 0 || !apps.is_absolute() {
        return false;
    }
    let Some(index) = ["steamapps", "config"].into_iter().find_map(|sub| {
        let folder = root.join(sub);
        crate::install::is_local_folder(&folder)
            .then(|| steam::manifest(&folder.join("libraryfolders.vdf")))?
    }) else {
        return false;
    };
    let expected = apps.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut selected = None;
    let mut owner = None;
    let mut duplicate = false;
    let mut folders = std::collections::HashSet::new();
    steam::visit(&index, |parents, k, v| {
        let [top, slot, tail @ ..] = parents else {
            return;
        };
        let Ok(slot) = slot.parse::<u32>() else {
            return;
        };
        if !top.eq_ignore_ascii_case("libraryfolders") {
            return;
        }
        if tail.is_empty() && k.eq_ignore_ascii_case("path") {
            duplicate |= !folders.insert(slot);
            let path = PathBuf::from(v.replace("\\\\", "\\")).join("steamapps");
            if path.to_string_lossy().replace('/', "\\").to_lowercase() == expected {
                duplicate |= selected.replace(slot).is_some();
            }
        } else if matches!(tail, [key] if key.eq_ignore_ascii_case("apps"))
            && k.parse::<u32>() == Ok(id)
        {
            duplicate |= owner.replace(slot).is_some();
        }
    });
    !duplicate && selected.is_some() && selected == owner
}

pub(crate) fn installed_steam_language(dir: &Path, id: u32) -> Option<&'static str> {
    if !dir.is_absolute()
        || !dir
            .parent()?
            .parent()?
            .file_name()?
            .to_str()?
            .eq_ignore_ascii_case("steamapps")
    {
        return None;
    }
    steam::installed_metadata(dir, id)?.1
}
pub fn scan_summary() {
    // Opt-in timings for the CLI only. Never include a path or account in diagnostics.
    let start = std::time::Instant::now();
    let sources = Sources::detect();
    let detect = start.elapsed();
    let scan = std::time::Instant::now();
    let r = sources.scan();
    if std::env::var_os("DASH_SCAN_TIMINGS").is_some() {
        println!(
            "Detect_us={} Scan_us={}",
            detect.as_micros(),
            scan.elapsed().as_micros()
        );
    }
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
            roots: vec![],
            steam: root.join("Steam"),
            steam_history: Some(root.join("DashLauncher/steam-libraries-v1.json")),
            active: 11,
            epic: root.join("EGL"),
            classic: root.join("OldEpic"),
        }
    }
    fn put(path: PathBuf, body: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn mixed_report(user: u64, steam_first: bool, prefs: Prefs) -> Report {
        let mut report = Report {
            user,
            prefs,
            ..Default::default()
        };
        let mut copies = [Target::Steam(42), Target::Epic("ns:item:win".into())];
        if !steam_first {
            copies.reverse();
        }
        for target in copies {
            let games = &mut report.games;
            let i = match &target {
                Target::Steam(id) => {
                    let i = index(games, *id, "Mixed", Store::Steam, format!("steam:{id}"));
                    games[i].steam = *id;
                    i
                }
                Target::Epic(app) => epic::game_index(games, "Mixed", app),
                _ => unreachable!(),
            };
            attach(
                &mut games[i],
                Launch {
                    target,
                    dir: Default::default(),
                    bytes: 0,
                },
            );
        }
        assert_eq!(report.games.len(), 1);
        report
    }

    #[gpui::test]
    fn mixed_store_choice_follows_both_uid_changes_only_in_its_profile(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{Cmd, Launcher, D};
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, cx| {
            a.apply_report(mixed_report(11, false, Prefs::default()));
            a.command(Cmd::Primary(0, 0), cx);
            let epic = Target::Epic("ns:item:win".into());
            assert_eq!(a.rt.prefs.preferred["epic:ns:item:win"], epic);
            let saved = serde_json::to_string(&a.rt.prefs).unwrap();
            a.apply_report(mixed_report(11, true, serde_json::from_str(&saved).unwrap()));
            assert_eq!(a.games[0].sources[0].target, epic);
            assert_eq!(a.rt.prefs.preferred["steam:42"], epic);
            assert_eq!(a.rt.prefs.preferred.len(), 1);
            assert!(!a.needs_choice(0));
            a.command(Cmd::Primary(0, 1), cx);
            let saved = a.rt.prefs.clone();
            a.apply_report(mixed_report(22, false, Prefs::default()));
            assert!(a.rt.prefs.preferred.is_empty());
            assert!(a.needs_choice(0));
            a.demo = false;
            a.popup = D::Sources(0);
            // A late properties click cannot write before the profile is confirmed.
            a.command(Cmd::Primary(0, 1), cx);
            assert!(a.rt.prefs.preferred.is_empty());
            a.apply_report(mixed_report(11, false, saved));
            assert_eq!(a.games[0].sources[0].target, Target::Steam(42));
            assert_eq!(a.rt.prefs.preferred["epic:ns:item:win"], Target::Steam(42));
        });
    }

    #[test]
    fn mixed_store_choice_rejects_split_ambiguous_or_unrelated_rows() {
        let mut prefs = Prefs::default();
        let epic = Target::Epic("ns:item:win".into());
        prefs.preferred.insert("epic:ns:item:win".into(), epic.clone());
        let game = mixed_report(11, true, Prefs::default()).games.remove(0);
        let mut duplicate = game.clone();
        duplicate.uid = "other".into();
        duplicate.sources.remove(0);
        let mut split = game.clone();
        split.sources.pop();
        let mut different = game.clone();
        different.sources[1].target = Target::Epic("ns:other:win".into());
        for mut games in [
            vec![game.clone(), duplicate.clone()],
            vec![split, duplicate],
            vec![different],
        ] {
            prefs.remap_store_choices(&mut games);
            assert_eq!(games[0].sources[0].target, Target::Steam(42));
            assert_eq!(prefs.preferred.len(), 1);
            assert_eq!(prefs.preferred["epic:ns:item:win"], epic);
        }
        prefs.preferred.insert("steam:42".into(), Target::Steam(42));
        prefs.remap_store_choices(&mut [game]);
        assert_eq!(prefs.preferred["steam:42"], Target::Steam(42));
    }

    #[test]
    fn artwork_preferences_round_trip_by_uid_and_keep_empty_profiles_compatible() {
        let mut prefs = Prefs::load_navigation_and_prefs(r#"{"start_page":2}"#);
        assert!(prefs.artwork.is_empty());
        assert!(serde_json::to_value(&prefs)
            .unwrap()
            .get("artwork")
            .is_none());
        let slots = [Some("a".repeat(64)), None, Some("b".repeat(64)), None];
        for uid in ["steam:42", "epic:game", r"file:C:\Игры\Example.exe"] {
            prefs.artwork.insert(uid.to_owned(), slots.clone());
        }
        let data = serde_json::to_string(&prefs).unwrap();
        let mut reloaded = Prefs::load_navigation_and_prefs(&data);
        reloaded.reconcile(&[], &[]);
        assert_eq!(reloaded.start_page, 2);
        assert_eq!(reloaded.artwork, prefs.artwork);
    }

    #[test]
    fn custom_search_folder_notices_late_files_in_existing_game_directory() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let shelf = temp.path().join("Collection");
        let game = shelf.join("Sample");
        fs::create_dir_all(&game).unwrap();
        // Avoid relying on file system timestamp precision on fast machines.
        fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&game)
            .unwrap()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
        let custom = [shelf.clone()];
        let before = paths.fingerprint_with_folders(&custom);
        assert_eq!(
            before,
            paths.fingerprint_with_folders(&[shelf.clone(), shelf.clone()])
        );
        assert!(discovery::extra_roots(&custom, &custom).is_empty());
        let standard = paths.fingerprint();
        fs::write(game.join("Sample.exe"), b"fixture").unwrap();
        assert_ne!(before, paths.fingerprint_with_folders(&custom));
        assert_eq!(standard, paths.fingerprint());
    }

    #[test]
    fn custom_search_folder_follows_profile_and_never_moves_game_files() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let shelf = temp.path().join("Коллекция");
        let exe = shelf.join("AlanWake2/AlanWake2.exe");
        put(exe.clone(), "fixture");
        assert!(discovery::valid_search_folder(&shelf));
        assert!(!discovery::valid_search_folder(&shelf.join("..")));
        assert!(!discovery::valid_search_folder(Path::new(
            r"\\server\games"
        )));
        assert!(!discovery::valid_search_folder(&exe));
        let mut r = Report::default();
        r.prefs.discovery_folders = vec![shelf.clone(), shelf.clone()];
        let data = serde_json::to_string(&r.prefs).unwrap();
        r.prefs = Prefs::load_navigation_and_prefs(&data);
        assert!(r.prefs.install_folders.is_empty());
        assert_ne!(
            paths.fingerprint(),
            paths.fingerprint_with_folders(r.prefs.search_folders())
        );
        discovery::load(&mut r, &paths, None, None);
        assert_eq!(r.games.len(), 1);
        assert_eq!(r.games[0].sources.len(), 1);
        assert_eq!(r.games[0].sources[0].target, Target::File(exe.clone()));
        r.prefs.disable_discovery = true;
        r.games.clear();
        assert_eq!(
            paths.fingerprint(),
            paths.fingerprint_with_folders(r.prefs.search_folders())
        );
        discovery::load(&mut r, &paths, None, None);
        assert!(r.games.is_empty());
        assert!(exe.is_file());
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
    fn steam_client_only_hands_off_its_registered_app_and_library() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Steam");
        let other = temp.path().join("Other library");
        let game = other.join("steamapps/common/Space Marine 2");
        let old = root.join("steamapps/common/Space Marine 2");
        let entry = |slot: u32, dir: &Path, id: u32| {
            let escaped = dir.to_string_lossy().replace('\\', "\\\\");
            format!("\"{slot}\"\n{{\n\"path\" \"{escaped}\"\n\"apps\"\n{{\n\"{id}\" \"42\"\n}}\n}}")
        };
        let index = |first, second| {
            format!(
                "\"libraryfolders\"\n{{\n{}\n{}\n}}",
                entry(0, &root, first),
                entry(1, &other, second)
            )
        };
        let id = 2_183_900;
        assert!(!steam_client_manages(&root, &game, id));
        put(root.join("config/libraryfolders.vdf"), index(42, id));
        assert!(steam_client_manages(&root, &game, id));
        assert!(!steam_client_manages(&root, &old, id));
        assert!(!steam_client_manages(&root, &game, 42));
        // A stale backup must not override a move or an ambiguous live index.
        put(root.join("steamapps/libraryfolders.vdf"), index(id, 42));
        assert!(!steam_client_manages(&root, &game, id));
        assert!(steam_client_manages(&root, &old, id));
        put(root.join("steamapps/libraryfolders.vdf"), index(id, id));
        assert!(!steam_client_manages(&root, &old, id));
        assert!(!steam_client_manages(&root, &game, id));
    }

    #[test]
    fn installed_build_requires_the_same_complete_steam_copy() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        let dir = apps.join("common/Game");
        fs::create_dir_all(&dir).unwrap();
        let manifest = apps.join("appmanifest_42.acf");
        let valid = "\"AppState\"\n{\n\"appid\" \"42\"\n\"installdir\" \"Game\"\n\"StateFlags\" \"6\"\n\"buildid\" \"17\"\n}";
        fs::write(&manifest, valid).unwrap();
        assert_eq!(installed_build(&dir, 42).as_deref(), Some("17"));
        for invalid in [
            valid.replace("42", "43"),
            valid.replace("Game", "Old"),
            valid.replace('6', "2"),
            valid.replace("17", "0"),
            valid.replace('}', "\"buildid\" \"18\"\n}"),
        ] {
            fs::write(&manifest, invalid).unwrap();
            assert!(installed_build(&dir, 42).is_none());
        }
    }

    #[test]
    fn clientless_steam_folder_drives_library_changes_and_updates() {
        let temp = tempfile::tempdir().unwrap();
        let mut paths = empty(temp.path());
        paths.roots.push(temp.path().join("Games"));
        let before = paths.fingerprint();
        let root = temp.path().join("SteamLibrary");
        let game = root.join("steamapps/common/Test");
        let acf = root.join("steamapps/appmanifest_99887766.acf");
        fs::create_dir_all(&game).unwrap();
        let manifest = |flags| {
            format!("\"AppState\"\n{{\n\"appid\" \"99887766\"\n\"name\" \"Test\"\n\"installdir\" \"Test\"\n\"StateFlags\" \"{flags}\"\n\"buildid\" \"11\"\n}}")
        };
        put(acf.clone(), manifest(6));
        assert_ne!(before, paths.fingerprint());
        assert_eq!(steam::libraries(&paths), vec![root.clone()]);
        let r = paths.collect_for(None, false);
        let source = r
            .games
            .iter()
            .flat_map(|g| &g.sources)
            .find(|s| s.target == Target::Steam(99887766))
            .unwrap();
        assert_eq!(source.dir, game);
        assert_eq!(
            installed_build(&source.dir, 99887766).as_deref(),
            Some("11")
        );
        let mut tracker = downloads::Tracker::default();
        let transfers = tracker.snapshot(&paths);
        assert_eq!(transfers.len(), 1);
        assert!(transfers[0].matches(&Target::Steam(99887766)));
        assert_eq!(transfers[0].phase, downloads::Phase::Update);
        let fingerprint = paths.fingerprint();
        put(acf, manifest(4) + "\n");
        assert_ne!(fingerprint, paths.fingerprint());
        assert!(tracker.snapshot(&paths).is_empty());

        // A registered copy outranks an orphan with the same app id.
        let main = paths.steam.join("steamapps");
        fs::create_dir_all(main.join("common/Test")).unwrap();
        put(main.join("appmanifest_99887766.acf"), manifest(6));
        put(
            main.join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\"1\"\n{{\n\"path\" \"{}\"\n}}\n}}",
                root.display()
            ),
        );
        assert_eq!(steam::libraries(&paths).len(), 2);
        let r = paths.collect();
        let copies: Vec<_> = r
            .games
            .iter()
            .flat_map(|g| &g.sources)
            .filter(|s| s.target == Target::Steam(99887766))
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].dir, main.join("common/Test"));
        assert_eq!(tracker.snapshot(&paths).len(), 1);
    }

    #[test]
    fn closed_steam_cannot_leave_cached_downloads_active_or_hide_a_required_update() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let apps = paths.steam.join("steamapps");
        fs::create_dir_all(apps.join("common/Test")).unwrap();
        let file = apps.join("appmanifest_99887766.acf");
        let mut tracker = downloads::Tracker::default();
        let write = |flags: u32| {
            put(file.clone(),format!("\"AppState\"\n{{\n\"appid\" \"99887766\"\n\"name\" \"Test\"\n\"StateFlags\" \"{flags}\"\n\"installdir\" \"Test\"\n\"BytesToDownload\" \"1234\"\n\"BytesDownloaded\" \"123\"\n}}"))
        };
        write(131072 + 6);
        assert_eq!(
            tracker.snapshot_with(&paths, |_| true)[0].phase,
            downloads::Phase::Downloading
        );
        let closed = tracker.snapshot_with(&paths, |_| false);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].phase, downloads::Phase::Update);
        assert_eq!((closed[0].done, closed[0].total), (0, 0));
        assert_eq!(tracker.snapshot_with(&paths, |_| true)[0].done, 123);
        write(1024);
        assert!(tracker.snapshot_with(&paths, |_| false).is_empty());
        assert_eq!(
            tracker.snapshot_with(&paths, |_| true)[0].phase,
            downloads::Phase::Downloading
        );
    }

    #[test]
    fn unchanged_manifest_tracks_the_selected_installed_copy_across_directory_changes() {
        let temp = tempfile::tempdir().unwrap();
        let mut paths = empty(temp.path());
        paths.roots.push(temp.path().join("Games"));
        let primary = paths.steam.join("steamapps");
        let second = temp.path().join("SteamLibrary/steamapps");
        let make = |apps: &Path, title: &str, flags: u32| {
            fs::create_dir_all(apps.join("common/Test")).unwrap();
            put(apps.join("appmanifest_99887766.acf"),
                format!("\"AppState\"\n{{\n\"appid\" \"99887766\"\n\"name\" \"{title}\"\n\"StateFlags\" \"{flags}\"\n\"installdir\" \"Test\"\n}}"));
        };
        let mut tracker = downloads::Tracker::default();
        let mut active = || {
            tracker
                .snapshot(&paths)
                .into_iter()
                .map(|t| t.title)
                .collect::<Vec<_>>()
        };
        make(&primary, "Primary", 6);
        assert_eq!(active(), ["Primary"]);
        fs::remove_dir(primary.join("common/Test")).unwrap();
        assert!(active().is_empty());
        make(&second, "Secondary", 6);
        assert_eq!(active(), ["Secondary"]);
        fs::create_dir(primary.join("common/Test")).unwrap();
        assert_eq!(active(), ["Primary"]);
        make(&primary, "Uninstalled", 1);
        assert_eq!(active(), ["Secondary"]);
        make(&primary, "Up to date", 4);
        assert!(active().is_empty());
        fs::remove_dir(primary.join("common/Test")).unwrap();
        assert_eq!(active(), ["Secondary"]);
    }

    #[test]
    fn remembered_steam_folder_survives_client_removal_but_not_directory_substitution() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        let custom = temp.path().join("Мои игры/Старая библиотека");
        let apps = custom.join("steamapps");
        let vdf = paths.steam.join("steamapps/libraryfolders.vdf");
        put(
            vdf.clone(),
            format!(
                "\"libraryfolders\"\n{{\n\"2\"\n{{\n\"path\" \"{}\"\n}}\n}}",
                custom.display()
            ),
        );
        let acf = apps.join("appmanifest_99887766.acf");
        let valid="\"AppState\"\n{\n\"appid\" \"99887766\"\n\"name\" \"Test\"\n\"installdir\" \"Test\"\n\"StateFlags\" \"6\"\n}";
        fs::create_dir_all(apps.join("common/Test")).unwrap();
        let cache = paths.steam_history.as_ref().unwrap();
        for invalid in [
            valid.replace("99887766", "10001"),
            valid.replace("\"installdir\" \"Test\"", "\"installdir\" \"..\""),
            valid.replace("}", "\"appid\" \"99887766\"\n}"),
        ] {
            put(acf.clone(), invalid);
            assert!(!paths.collect_for(None, false).games.iter().any(|g| g.owned));
            assert!(downloads::snapshot(&paths).is_empty());
            assert!(!cache.exists());
        }
        put(acf.clone(), valid);
        assert!(paths
            .collect_for(None, false)
            .games
            .iter()
            .any(|g| g.steam == 99887766 && g.installed()));
        assert!(cache.is_file());
        fs::remove_file(vdf).unwrap();
        assert!(paths
            .collect()
            .games
            .iter()
            .any(|g| g.steam == 99887766 && g.installed()));
        assert_eq!(downloads::snapshot(&paths).len(), 1);
        let old = custom.join("original");
        fs::rename(&apps, &old).unwrap();
        fs::create_dir_all(apps.join("common/Test")).unwrap();
        put(acf, valid);
        assert!(!paths.collect().games.iter().any(|g| g.owned));
        assert!(downloads::snapshot(&paths).is_empty());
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
    fn account_scan_keeps_both_installs_without_importing_other_users_history() {
        let temp = tempfile::tempdir().unwrap();
        let paths = empty(temp.path());
        fs::create_dir_all(paths.steam.join("steamapps/common/Test")).unwrap();
        put(
            paths.steam.join("steamapps/appmanifest_99887766.acf"),
            r#""AppState"
{
    "appid" "99887766"
    "name" "Fixture Game"
    "installdir" "Test"
    "StateFlags" "4"
    "LastPlayed" "99"
}"#,
        );
        let dir = temp.path().join("Epic/Test");
        fs::create_dir_all(dir.join(".egstore")).unwrap();
        let installed = json!({"namespace":"ns","itemId":"id","artifactId":"win",
            "platform":"Windows","complete":true,"dir":dir});
        let absent = json!({"namespace":"ns","itemId":"foreign","artifactId":"other",
            "platform":"Windows","complete":false});
        put(
            paths.epic.join("installations.jsonl"),
            format!("{installed}\n{absent}\n"),
        );
        let cache = paths.epic.join("cache/prod/account/other");
        put(
            cache.join("library-cache.json"),
            json!({"items":[
                {"recordType":"APPLICATION","owned":true,"title":"Fixture Game",
                 "appId":{"namespaceId":"ns","itemId":"id","appName":"win"}},
                {"recordType":"APPLICATION","owned":true,"title":"Private Game",
                 "appId":{"namespaceId":"ns","itemId":"foreign","appName":"other"}}
            ]})
            .to_string(),
        );
        put(
            cache.join("playtime-cache.json"),
            json!({"items":[{"artifactId":"win","totalTime":3600}]}).to_string(),
        );
        put(
            cache.join("collection-items-EGS_STATIC_FAV_COLLECTION.json"),
            json!({"items":[{"catalogId":"id"}]}).to_string(),
        );
        let steam = crate::accounts::SteamLibrary {
            id: 76561198000000017,
            country: None,
            name: "Primary".into(),
            games: Default::default(),
        };
        for owner in [None, Some(steam.id)] {
            let mut r = paths.collect_for(owner, false);
            if owner.is_some() {
                steam.populate(&mut r);
            }
            epic::from_account(&mut r, &Default::default());
            assert!(r.favorites.is_empty());
            assert!(!r.games.iter().any(|g| g.title == "Private Game"));
            let game = r.games.iter().find(|g| g.steam == 99887766).unwrap();
            assert!(game.owned && game.installed());
            assert_eq!(game.sources.len(), 2);
            assert!(game.available(Some(Store::Steam), true));
            assert!(game.available(Some(Store::Epic), true));
            assert_eq!((game.time, game.recent, game.stamp), (0, 0, 0));
        }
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
    fn library_watcher_follows_the_same_owner_as_the_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = empty(tmp.path());
        let cloud = |n| {
            paths.steam.join(format!(
                "userdata/{n}/config/cloudstorage/cloud-storage-namespace-1.json"
            ))
        };
        put(cloud(11), "[]");
        put(cloud(22), "[]");
        let epic = paths.epic.join("cache/prod/account/example");
        put(epic.join("library-cache.json"), "{}");
        let owner = Some(76_561_197_960_265_728u64 + 22);
        let stamp = || paths.fingerprint_scan(&[], false, owner);
        let before = stamp();
        put(cloud(11), "[1]");
        put(epic.join("playtime-cache.json"), "{}");
        assert_eq!(before, stamp());
        put(cloud(22), "[2]");
        assert_ne!(before, stamp());
    }

    #[test]
    fn steam_shelves_follow_dash_owner_even_if_local_steam_switches_or_disappears() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = empty(tmp.path());
        paths.active = 22;
        let base = 76_561_197_960_265_728u64;
        let scan = || paths.collect_for(Some(base + 11), false);
        put(
            paths.steam.join("steamapps/appmanifest_99887766.acf"),
            "\"AppState\"\n{\n\"appid\" \"99887766\"\n\"name\" \"Fixture\"\n\"installdir\" \"Test\"\n\"StateFlags\" \"4\"\n\"LastPlayed\" \"99\"\n}",
        );
        fs::create_dir_all(paths.steam.join("steamapps/common/Test")).unwrap();
        let file = "config/cloudstorage/cloud-storage-namespace-1.json";
        for (n, name) in [(11, "Alpha"), (22, "Beta")] {
            let user = paths.steam.join(format!("userdata/{n}"));
            put(
                user.join("config/localconfig.vdf"),
                format!("\"friends\"\n{{\n\"PersonaName\" \"{name}\"\n}}"),
            );
            let data = json!({"added":[99887766],"name":name}).to_string();
            put(
                user.join(file),
                json!([
                    ["user-collections.group",{"value":data}],
                    ["user-collections.favorite",{"value":data}]
                ])
                .to_string(),
            );
        }
        let mut a = scan();
        assert_eq!(a.name, "Alpha");
        assert_eq!(a.groups[0].name, "Alpha");
        let game = a.games.iter().find(|g| g.steam == 99887766).unwrap();
        assert_eq!(game.stamp, 0);
        let uid = game.uid.clone();
        let b = paths.collect_for(Some(base + 22), false);
        assert_eq!(b.groups[0].name, "Beta");
        assert_eq!(b.games.iter().find(|g| g.steam == 99887766).unwrap().stamp, 99);
        a.reconcile_collections(true);
        assert_eq!(a.prefs.groups[0].name, "Alpha");

        let user = paths.steam.join("userdata/11");
        fs::rename(&user, paths.steam.join("removed")).unwrap();
        let mut offline = scan();
        assert_eq!(offline.user, 0);
        assert!(offline.name.is_empty() && offline.groups.is_empty());
        offline.prefs = a.prefs;
        offline.reconcile_collections(true);
        assert_eq!(offline.prefs.groups[0].name, "Alpha");
        assert_eq!(offline.favorites, [uid]);

        put(user.join(file), "{");
        let mut partial = scan();
        partial.prefs = offline.prefs;
        partial.reconcile_collections(true);
        assert_eq!(partial.prefs.groups[0].name, "Alpha");
        put(user.join(file), "[]");
        let mut empty = scan();
        empty.prefs = partial.prefs;
        empty.reconcile_collections(true);
        assert!(empty.prefs.groups.is_empty() && empty.favorites.is_empty());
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
    fn large_collection_is_merged_without_reverting_manual_removals() {
        let mut p = Prefs::default();
        let saved = |name: &str, items: Vec<String>| SavedShelf {
            name: name.into(),
            items,
            ..Default::default()
        };
        let previous: Vec<_> = (0..10_000).map(|id| id.to_string()).collect();
        p.reconcile(
            &[
                saved("Steam", previous.clone()),
                saved("Both", previous.clone()),
            ],
            &previous,
        );
        p.groups[1].items.push("local".into());
        p.favorites = Some(vec!["8001".into(), "0".into(), "custom".into()]);
        let mut latest: Vec<_> = (5_000..15_000).map(|id| id.to_string()).collect();
        latest.push("10000".into());
        p.reconcile(&[], &latest);
        assert_eq!(p.groups.len(), 1);
        assert_eq!(p.groups[0].name, "Both");
        let merged = p.favorites.as_ref().unwrap();
        assert_eq!(merged.len(), 5_002);
        assert_eq!(&merged[..3], ["8001", "custom", "10000"]);
        assert_eq!(merged.last().unwrap(), "14999");
        let unchanged = merged.clone();
        p.reconcile(&[], &latest);
        assert_eq!(p.favorites.unwrap(), unchanged);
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
        let mut snapshot = || tracker.snapshot_with(&paths, |_| true);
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
fn epic_chat_autoload_defaults_on_and_preserves_profile_choices() {
    assert!(Prefs::default().epic_chat_autoload());
    assert!(Prefs::load_navigation_and_prefs("").epic_chat_autoload());
    let legacy =
        r#"{"disable_chat_preload":true,"disable_chat_alerts":true,"navigation_at_top":false}"#;
    let mut prefs: Prefs = serde_json::from_str(legacy).unwrap();
    assert!(prefs.epic_chat_autoload());
    for enabled in [false, true] {
        prefs.manual_epic_chat = !enabled;
        let json = serde_json::to_string_pretty(&prefs).unwrap();
        let restored = Prefs::load_navigation_and_prefs(&json);
        assert_eq!(restored.epic_chat_autoload(), enabled);
        assert!(restored.disable_chat_preload && restored.disable_chat_alerts && !restored.top_nav);
    }
    let damaged = Prefs::load_navigation_and_prefs(
        r#"{"manual_epic_chat":null,"disable_chat_preload":true}"#,
    );
    assert!(damaged.epic_chat_autoload() && damaged.disable_chat_preload);
}

#[test]
fn couch_volume_migrates_keeps_silence_and_never_wraps() {
    let mut prefs = Prefs::load_navigation_and_prefs(r#"{"startup_couch":true}"#);
    assert_eq!(Prefs::default().couch_volume(), 40);
    assert_eq!(prefs.couch_volume(), 40);
    for _ in 0..5 {
        prefs.step_couch_volume(false);
    }
    let mut restored = Prefs::load_navigation_and_prefs(&serde_json::to_string(&prefs).unwrap());
    assert!(restored.startup_couch);
    assert_eq!(restored.couch_volume(), 0);
    assert_eq!(restored.couch_volume_label(), "Выкл.");
    for _ in 0..12 {
        restored.step_couch_volume(true);
    }
    assert_eq!(restored.couch_volume(), 100);
    restored.step_couch_volume(false);
    assert_eq!(restored.couch_volume(), 90);
    for bad in ["null", "-1", "101", "5000", "true", r#""oops""#] {
        let data = format!(r#"{{"startup_couch":true,"couch_volume_percent":{bad}}}"#);
        let recovered = Prefs::load_navigation_and_prefs(&data);
        assert!(recovered.startup_couch);
        assert_eq!(recovered.couch_volume(), 40);
    }
}

#[test]
fn upgrade_defaults_only_once() {
    for old in [
        "",
        r#"{"top_nav":false,"steam_commands":false,"list":true}"#,
    ] {
        let mut p = Prefs::load_navigation_and_prefs(old);
        assert!(p.top_nav);
        assert!(!p.hide_incoming_calls);
        p.hide_incoming_calls = true;
        p.top_nav = false;
        p.download_mbps = 10;
        let restored = Prefs::load_navigation_and_prefs(&serde_json::to_string(&p).unwrap());
        assert!(!restored.top_nav && restored.download_mbps == 10);
        assert!(restored.hide_incoming_calls);
        assert_eq!(restored.list, !old.is_empty());
    }
}

#[test]
fn overlay_shortcut_migrates_legacy_shift_f2_once_and_preserves_explicit_choice() {
    use crate::overlay::Shortcut;
    let mut legacy = Prefs::load_navigation_and_prefs(r#"{"overlay_shortcut":"shift_f2"}"#);
    assert_eq!(legacy.overlay_shortcut, Shortcut::ShiftTab);
    assert!(legacy.overlay_shortcut_v2);

    // Explicit user choice back to Shift+F2 after migration must stick.
    legacy.overlay_shortcut = Shortcut::ShiftF2;
    let json = serde_json::to_string(&legacy).unwrap();
    let restored = Prefs::load_navigation_and_prefs(&json);
    assert_eq!(restored.overlay_shortcut, Shortcut::ShiftF2);
    assert!(restored.overlay_shortcut_v2);

    // Non-default legacy shortcuts must not be overwritten.
    let custom = Prefs::load_navigation_and_prefs(r#"{"overlay_shortcut":"ctrl_f2"}"#);
    assert_eq!(custom.overlay_shortcut, Shortcut::CtrlF2);
    assert!(custom.overlay_shortcut_v2);
}
