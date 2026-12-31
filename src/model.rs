use crate::fixtures::aliases;

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub enum Store {
    Steam,
    Epic,
    Local,
}
impl Store {
    pub fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Epic => "Epic Games",
            Self::Local => "Локальная",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Epic => "epic",
            Self::Local => "local",
        }
    }
}

pub struct Friend {
    pub name: &'static str,
    pub store: Store,
    pub game: &'static str,
    pub avatar: &'static str,
    pub minutes: u32,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Target {
    Steam(u32),
    Epic(String),
    File(std::path::PathBuf),
    Xbox(String),
}
impl Target {
    pub fn store(&self) -> Store {
        match self {
            Self::Steam(_) => Store::Steam,
            Self::Epic(_) => Store::Epic,
            Self::File(_) | Self::Xbox(_) => Store::Local,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Launch {
    pub target: Target,
    pub dir: std::path::PathBuf,
    pub bytes: u64,
}
#[derive(Clone, Debug)]
pub struct Award {
    pub percent: Option<f64>,
    pub remote: Option<String>,
    pub name: String,
    pub description: String,
    pub image: Option<std::path::PathBuf>,
    pub earned: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Availability {
    Unknown,
    Private,
    Offline,
    Online,
    Busy,
    Away,
    Snooze,
    LookingToTrade,
    LookingToPlay,
}
impl Availability {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Статус недоступен",
            Self::Private => "Статус скрыт",
            Self::Offline => "Не в сети",
            Self::Online => "В сети",
            Self::Busy => "Не беспокоить",
            Self::Away => "Отошёл",
            Self::Snooze => "Нет на месте",
            Self::LookingToTrade => "Хочет обменяться",
            Self::LookingToPlay => "Хочет играть",
        }
    }
    pub fn online(self) -> bool {
        !matches!(self, Self::Unknown | Self::Private | Self::Offline)
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Contact {
    pub last_played: std::collections::HashMap<String, u64>,
    pub played: std::collections::HashMap<String, u32>,
    pub id: u64,
    pub name: String,
    pub store: Store,
    pub app: u32,
    pub game: String,
    pub avatar: String,
    pub photo_url: String,
    pub linked_steam: Option<u64>,
    pub availability: Availability,
    pub detail: String,
    pub minutes: u32,
}
impl Contact {
    pub fn remember_game(&mut self) {
        if self.playing() {
            let key = if self.app != 0 {
                format!("steam:{}", self.app)
            } else {
                normalize(&self.game)
            };
            if !key.is_empty() {
                self.last_played.insert(key.clone(), crate::library::now());
                self.played.entry(key).or_default();
            }
        }
    }
    pub fn clear_presence(&mut self) {
        self.availability = Availability::Unknown;
        self.detail.clear();
        self.game.clear();
        self.app = 0;
        self.minutes = 0;
    }
    pub fn playing(&self) -> bool {
        self.availability.online() && (!self.game.is_empty() || self.app != 0)
    }
}
/// Snapshot for Properties. The installer checks the manifest again on its worker.
pub(crate) struct SteamCopyLanguage {
    pub app: u32,
    pub dir: std::path::PathBuf,
    pub code: &'static str,
}

#[derive(Clone)]
pub struct Game {
    pub uid: String,
    pub epic_slug: String,
    /// Catalog items in the Epic store offer, never proof of ownership.
    pub epic_items: Vec<String>,
    pub steam: u32,
    pub(crate) steam_copy_language: Option<std::sync::Arc<SteamCopyLanguage>>,
    pub sources: Vec<Launch>,
    pub recent: u32,
    pub stamp: u64,
    pub awards: Vec<Award>,
    pub(crate) award_account: Option<u64>,
    pub tags: Vec<u32>,

    pub key: &'static str,
    /// Library-only overrides for cover, banner, logo and icon. The catalog
    /// and store always keep using the original key, even for an owned game.
    pub(crate) artwork: [Option<&'static str>; 4],
    pub title: String,
    pub store: Store,
    pub time: u32,
    pub gb: u32,
    pub drive: char,
    pub last: String,
    pub trophies: Option<(u32, u32)>,
    pub color: u32,
    pub favorite: bool,
    pub owned: bool,
}
/// Extract a catalog key from a fully qualified Epic launch target. Older
/// installations may carry only the artifact name, which is not an item ID.
pub(crate) fn epic_item(app: &str) -> Option<&str> {
    let (key, artifact) = app.rsplit_once(':')?;
    let (namespace, item) = key.split_once(':')?;
    (!namespace.is_empty() && !item.is_empty() && !item.contains(':') && !artifact.is_empty())
        .then_some(key)
}

pub(crate) fn epic_license_index(games: &[Game], items: &[String]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let mut matching = games
        .iter()
        .enumerate()
        .filter(|(_, g)| g.owns_epic_item(items));
    let (index, _) = matching.next()?;
    matching.next().is_none().then_some(index)
}

impl Game {
    fn artwork_for(&self, kind: crate::art::Kind) -> Option<&'static str> {
        use crate::art::Kind::*;
        self.artwork[match kind {
            Cover => 0,
            Hero | Soft | Ambient | Small | Feature => 1,
            Logo | MistLogo => 2,
            AppIcon(_) => 3,
            News(_) | Face => return None,
        }]
    }

    pub(crate) fn library_art(&self, kind: crate::art::Kind) -> &'static str {
        self.artwork_for(kind).unwrap_or(self.key)
    }

    pub(crate) fn custom_art(&self, kind: crate::art::Kind) -> bool {
        self.artwork_for(kind).is_some()
    }

    pub(crate) fn epic_licenses(&self) -> impl Iterator<Item = &str> {
        self.sources.iter().filter_map(|s| match &s.target {
            Target::Epic(app) => epic_item(app),
            _ => None,
        })
    }

    pub(crate) fn owns_epic_item(&self, items: &[String]) -> bool {
        // A base game can appear in several editions. A single shared item
        // does not establish ownership of an entire offer.
        self.owned
            && !items.is_empty()
            && items.iter().all(|i| self.epic_licenses().any(|k| i == k))
    }

    pub(crate) fn matches_epic_slug(&self, slug: &str) -> bool {
        use crate::epic_product::normalized_slug;
        normalized_slug(&self.epic_slug)
            .is_some_and(|own| normalized_slug(slug) == Some(own))
    }

    /// Matching names and suggested Steam counterparts cannot override
    /// conflicting catalog IDs. A genuine Steam target can still be acquired.
    pub(crate) fn accepts_offer(&self, steam: u32, items: &[String], slug: &str) -> bool {
        if !items.is_empty() {
            if self.owns_epic_item(items) {
                return true;
            }
            if !self.epic_items.is_empty() && self.epic_items != items {
                return false;
            }
            if self.owned
                && (self.epic_licenses().next().is_some()
                    || steam == 0
                    || !self
                        .sources
                        .iter()
                        .any(|s| s.target == Target::Steam(steam)))
            {
                return false;
            }
        }
        slug.is_empty() || self.epic_slug.is_empty() || self.matches_epic_slug(slug)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        key: &'static str,
        title: &str,
        store: Store,
        (hours, mins): (u32, u32),
        gb: u32,
        drive: char,
        last: &'static str,
        trophies: Option<(u32, u32)>,
        color: u32,
    ) -> Self {
        Self {
            key,
            artwork: Default::default(),
            uid: key.into(),
            epic_slug: String::new(),
            epic_items: Vec::new(),
            steam: crate::steam_data::app_id(key),
            steam_copy_language: None,
            sources: Vec::new(),
            recent: 0,
            stamp: 0,
            awards: vec![],
            award_account: None,
            tags: vec![],
            title: title.into(),
            store,
            time: hours * 60 + mins,
            gb,
            drive,
            last: last.into(),
            trophies,
            color,
            favorite: matches!(
                key,
                "rdr2" | "elden-ring" | "cyberpunk" | "alan-wake" | "kcd" | "hades"
            ),
            owned: key != "aw2",
        }
    }
    pub fn available(&self, store: Option<Store>, installed_only: bool) -> bool {
        if self.sources.is_empty() {
            return self.owned
                && store.is_none_or(|s| s == self.store)
                && (!installed_only || self.installed());
        }
        self.sources.iter().any(|source| {
            store.is_none_or(|s| s == source.target.store())
                && (!installed_only || !source.dir.as_os_str().is_empty())
        })
    }
    pub fn platforms(&self) -> impl Iterator<Item = Store> + '_ {
        std::iter::once(self.store).chain(
            [Store::Steam, Store::Epic, Store::Local]
                .into_iter()
                .filter(|&s| s != self.store && self.available(Some(s), false)),
        )
    }
    pub fn installed(&self) -> bool {
        self.drive != '-'
    }
    #[cfg(test)]
    pub fn playing(&self) -> impl Iterator<Item = usize> + '_ {
        crate::fixtures::FRIENDS
            .iter()
            .enumerate()
            .filter(|(_, f)| f.online && !f.game.is_empty() && f.game == self.key)
            .map(|(i, _)| i)
    }
    pub fn matches_name(&self, title: &str) -> bool {
        let q = normalize(title);
        !q.is_empty()
            && std::iter::once(self.title.as_str())
                .chain(aliases(self.key).iter().copied())
                .any(|s| normalize(s) == q)
    }
    pub fn score(&self, query: &str, partial: bool) -> usize {
        let q = normalize(query);
        if q.is_empty() {
            return if partial { 100 } else { 0 };
        }
        std::iter::once(self.title.as_str())
            .chain(aliases(self.key).iter().copied())
            .map(|s| normalize(s))
            .map(|s| {
                if s == q {
                    100
                } else if partial && s.contains(&q) {
                    95
                } else {
                    similarity(&q, &s)
                }
            })
            .max()
            .unwrap_or(0)
    }
}

pub fn normalize(input: &str) -> String {
    let lowercase = input.trim().to_lowercase();
    let mut name = lowercase
        .trim_end_matches(".exe")
        .replace('ё', "е")
        .replace(['Ⅱ', 'ⅱ'], "ii")
        .replace(['Ⅲ', 'ⅲ'], "iii")
        .replace(['Ⅳ', 'ⅳ'], "iv")
        .replace(['Ⅴ', 'ⅴ'], "v")
        .replace('²', "2")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>();
    if let Some(base) = name
        .strip_suffix("standardedition")
        .filter(|s| !s.is_empty())
    {
        name = base.to_owned();
    }
    for (ending, value) in [("iii", "3"), ("ii", "2"), ("iv", "4"), ("v", "5")] {
        if let Some(base) = name.strip_suffix(ending) {
            if [
                "wake",
                "вейк",
                "уэйк",
                "вэйк",
                "redemption",
                "strike",
                "deliverance",
                "cs",
                "alan",
                "auto",
                "gta",
                "aw",
            ]
            .iter()
            .any(|tail| base.ends_with(tail))
            {
                name = format!("{base}{value}");
                break;
            }
        }
    }
    name
}

/// Promotional suffixes can describe the same base game in another store.
/// Only for visibility and curation. Never use this to infer ownership, attach
/// a license, select a launch account or substitute one offer for another.
pub(crate) fn recommendation_key(input: &str) -> String {
    let mut name = normalize(input);
    for ending in [
        "обновленноеиздание",
        "расширенноеиздание",
        "полноеиздание",
        "стандартноеиздание",
        "gameoftheyearedition",
        "digitaldeluxeedition",
        "deluxeedition",
        "ultimateedition",
        "completeedition",
        "enhancededition",
        "reloadededition",
        "definitiveedition",
    ] {
        if let Some(base) = name
            .strip_suffix(ending)
            .filter(|base| base.chars().count() >= 4)
        {
            name.truncate(base.len());
            break;
        }
    }
    name
}

#[test]
fn promotion_titles_can_be_hidden_together_without_substituting_a_purchase() {
    let base = "Ведьмак 3: Дикая Охота";
    let sale = "Ведьмак 3: Дикая Охота - Обновлённое издание";
    assert_eq!(recommendation_key(base), recommendation_key(sale));
    assert_ne!(normalize(base), normalize(sale));
    assert_ne!(recommendation_key("Hades"), recommendation_key("Hades II"));
}

fn similarity(a: &str, b: &str) -> usize {
    if !a
        .chars()
        .filter(char::is_ascii_digit)
        .eq(b.chars().filter(char::is_ascii_digit))
    {
        return 0;
    }
    let n = a.chars().count().max(b.chars().count()).max(1);
    let mut row: Vec<_> = (0..=b.chars().count()).collect();
    for (i, c) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, d) in b.chars().enumerate() {
            let next = usize::min(diag + usize::from(c != d), 1 + row[j].min(row[j + 1]));
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    (n - row.last().unwrap()) * 100 / n
}

pub fn best_match(games: &[Game], query: &str) -> Option<usize> {
    games
        .iter()
        .enumerate()
        .map(|(i, g)| (i, g.score(query, false)))
        .filter(|&(_, score)| score >= 76)
        .max_by_key(|&(_, score)| score)
        .map(|(i, _)| i)
}
pub fn duration(mins: u32) -> String {
    if mins == 0 {
        "Нет запусков".into()
    } else if mins % 60 == 0 {
        format!("{} ч", mins / 60)
    } else {
        format!("{} ч {} мин", mins / 60, mins % 60)
    }
}
pub fn count(n: usize) -> String {
    format!(
        "{n} {}",
        match (n % 100, n % 10) {
            (11..=14, _) => "игр",
            (_, 1) => "игра",
            (_, 2..=4) => "игры",
            _ => "игр",
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn epic_offer_matching_keeps_editions_distinct_across_url_forms() {
        let mut game = Game::new("custom", "Orbit", Store::Epic, (0, 0), 0, '-', "", None, 0);
        assert!(!game.matches_epic_slug(""));
        game.epic_slug = "/p/orbit--deluxe/home".into();
        assert!(game.accepts_offer(0, &[], "orbit--deluxe"));
        assert!(!game.accepts_offer(0, &[], "orbit"));
        assert!(!game.accepts_offer(0, &[], "orbit--standard"));
        game.epic_slug = "../bad".into();
        assert!(!game.matches_epic_slug("../bad"));
    }

    #[test]
    fn library_art_is_scoped_to_the_game_and_slot() {
        use crate::art::Kind::*;
        let mut game = Game::new("custom", "A", Store::Local, (0, 0), 0, '-', "", None, 0);
        let other = game.clone();
        game.artwork = [Some("cover"), Some("banner"), Some("logo"), Some("icon")];
        for (kind, expected) in [
            (Cover, "cover"),
            (Hero, "banner"),
            (Soft, "banner"),
            (Ambient, "banner"),
            (Small, "banner"),
            (Feature, "banner"),
            (Logo, "logo"),
            (MistLogo, "logo"),
            (AppIcon(0), "icon"),
            (AppIcon(42), "icon"),
        ] {
            assert!(game.custom_art(kind));
            assert_eq!(game.library_art(kind), expected);
            assert!(!other.custom_art(kind));
            assert_eq!(other.library_art(kind), "custom");
        }
        game.artwork[1] = None;
        for kind in [Hero, Small, News(0), Face] {
            assert!(!game.custom_art(kind));
            assert_eq!(game.library_art(kind), "custom");
        }
        assert_eq!(game.key, "custom");
        assert_eq!(game.library_art(Cover), "cover");
    }

    #[test]
    fn titles_and_sequels() {
        let games = crate::fixtures::library();
        let find = |s| best_match(&games, s).map(|i| games[i].key);
        for s in [
            "Alan Wake II",
            "ALAN-WAKE-2.exe",
            "AlanWakeⅡ",
            "Алан Уэйк 2",
            "Alan Wke 2",
            "Alan_Wake_II",
        ] {
            assert_eq!(find(s), Some("aw2"), "{s}");
        }
        assert_eq!(find("Alan Wake"), Some("alan-wake"));
        assert_eq!(find("Alan Wake 3"), None);
        assert_eq!(find(""), None);
        assert_eq!(find("CS2"), Some("cs2"));
    }
    #[test]
    fn cross_store_identity() {
        let games = crate::fixtures::library();
        let arc = games.iter().find(|g| g.key == "arc").unwrap();
        let stores: Vec<_> = arc
            .playing()
            .map(|i| crate::fixtures::FRIENDS[i].store)
            .collect();
        assert_eq!(stores, [Store::Steam, Store::Epic]);
    }
}
