use super::*;
use library::{network, now, Prefs, Report, SavedShelf};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

mod activity;
mod epic_alias;
mod epic_start;
mod friend_titles;
pub(crate) mod game_window;
mod queued_play;
mod steam_progress;
mod steam_start;
mod direct_handoff;
pub(crate) use direct_handoff::is_loader;

const REPAIR_REQUIRED: &str = "Файл запуска не найден. В меню игры выберите «Проверить файлы».";

// A button can still be in the previous frame when a transfer finishes or
// switches account. Bind it to the displayed action, never just to its slot.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransferKey {
    index: usize,
    identity: u64,
}

impl TransferKey {
    pub(crate) fn identity(self) -> u64 {
        self.identity
    }
}

pub struct CancelKey {
    transfer: TransferKey,
    attempt: std::sync::Weak<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
impl CancelKey {
    pub(crate) fn test(transfer: TransferKey) -> Self {
        Self {
            transfer,
            attempt: std::sync::Weak::new(),
        }
    }
}

// Positions are interchangeable only when the exact ordering inputs at
// each position match. No titles or account identifiers are retained here.
type RecentRank = (bool, bool, bool, std::cmp::Reverse<u64>, bool);

#[derive(Default)]
struct RecentOrder {
    keys: Vec<Option<RecentRank>>,
    sorted: Vec<usize>,
    #[cfg(test)]
    sorts: usize,
}

impl RecentOrder {
    fn games(&mut self, app: &Launcher) -> Vec<usize> {
        let mut changed = self.keys.len() != app.games.len();
        self.keys.resize(app.games.len(), None);
        for (prev, g) in self.keys.iter_mut().zip(&app.games) {
            let key = app.public_game(g).then(|| {
                (
                    !app.is_playing(g),
                    !app.rt.playing.contains(&g.uid),
                    g.stamp == 0 && g.time == 0,
                    std::cmp::Reverse(g.stamp),
                    !g.available(None, true),
                )
            });
            if *prev != key {
                *prev = key;
                changed = true;
            }
        }
        if changed {
            self.sorted.clear();
            self.sorted.extend(
                self.keys
                    .iter()
                    .enumerate()
                    .filter_map(|(i, k)| k.is_some().then_some(i)),
            );
            // Library position keeps the original stable ordering of ties.
            self.sorted.sort_unstable_by_key(|&i| (self.keys[i], i));
            #[cfg(test)]
            {
                self.sorts += 1;
            }
        }
        self.sorted.clone()
    }
}

#[derive(Default)]
pub struct Runtime {
    pub(crate) window_handle: isize,
    pub(crate) background_games: game_window::BackgroundGames,
    pub(crate) cart: crate::cart::State,
    pub(crate) boot: crate::accounts::catalog::Startup,
    pub(crate) login: crate::view::login::Login,
    pub wishlist: crate::wishlist::State,
    #[cfg(test)]
    pub test_welcome: bool,
    library_wake: Option<async_channel::Sender<()>>,
    library_owners: (Vec<Option<u64>>, Vec<String>),
    pub reviews: crate::review_feed::Feed,
    pub product_reviews: crate::review_feed::Feed,
    pub product_friends: crate::product_friends::State,
    pub editorial_active: bool,
    pub editorial_video: crate::video::Loop,
    pub product_loading: std::collections::HashSet<String>,
    pub extras: crate::extras::Catalog,
    pub community: crate::community::Hub,
    pub(crate) workshop_pending: Option<crate::community::Pending>,
    pub article: crate::article::Reader,
    pub article_source: Option<String>,
    pub achievements: crate::achievements::State,
    pub cloud: crate::cloud::State,
    pub(crate) steam_cloud_pending: HashMap<u32, std::sync::Weak<()>>,
    pub captures: crate::captures::gallery::Gallery,
    pub inventory: crate::inventory::State,
    pub overlay: crate::overlay::State,
    pub messenger: crate::messenger::State,
    pub couch: crate::couch::State,
    pub controller_support: HashMap<u32, Option<bool>>,
    pub steam: crate::accounts::Steam,
    pub accounts: crate::accounts::profiles::Accounts,
    pub decorations: crate::profile::Profiles,
    pub video: crate::video::Player,
    pub product_data: HashMap<u32, std::sync::Arc<crate::product_data::Details>>,
    pub claim: crate::free_license::State,
    pub product_layout: std::cell::RefCell<crate::view::DescriptionLayout>,
    pub epic_products: HashMap<String, std::sync::Arc<crate::product_data::Details>>,
    pub product_pending: HashMap<String, Instant>,
    product_prices_since: Option<Instant>,
    pub product_live: Option<(u32, Instant)>,
    pub egs: crate::accounts::epic::Epic,
    pub installs: crate::install::Queue,
    pub updater: crate::update::Updater,
    // Shared by the hero, sidebar, asset retention and row for one render only.
    pub home_frame: Option<Vec<usize>>,
    recent_order: std::cell::RefCell<RecentOrder>,
    #[cfg(test)]
    pub opened: Vec<String>,
    pub matches: HashMap<String, Option<(u32, String)>>,
    counterpart_requests: HashMap<String, std::sync::Arc<CounterpartRequest>>,
    pub curation: std::cell::RefCell<crate::curation::Curation>,
    pub transfers: Vec<library::downloads::Transfer>,
    external_samples: HashMap<Target, crate::install::ExternalActivity>,
    pub transfer_msg: String,
    transfer_wake: Option<async_channel::Sender<()>>,
    pub cancel_download: Option<(CancelKey, String)>,
    pub results: library::search::Results,
    // Catalog responses never include data derived from a player's library.
    // Re-project the current one when a license or privacy flag changes.
    search_catalog: Option<library::search::Results>,
    pub searching: bool,
    lookup_revision: u64,
    search_cache:
        std::collections::VecDeque<(library::Region, String, Instant, library::search::Results)>,
    pub recommendations: std::cell::RefCell<Option<(Page, usize, u64, usize, Instant, Vec<usize>)>>,
    pub product_epic: HashSet<String>,
    pub prices: HashMap<(u32, library::Region), Option<String>>,
    epic_requests: Option<std::sync::mpsc::Sender<epic_social::SignIn>>,
    epic_presence_epoch: u64,
    pub epic_busy: bool,
    pub steam_busy: bool,
    pub(crate) steam_bootstrapping: bool,
    pub(crate) steam_setup_label: String,
    pub(crate) steam_setup_fraction: Option<f32>,
    steam_setup_retry: Option<steam_start::Retry>,
    steam_setup_notice: Option<gpui::Subscription>,
    steam_update_probe: Option<Instant>,
    steam_update_available: bool,
    social_generation: u64,
    steam_queue: Option<async_channel::Receiver<Contact>>,
    pub steam_enabled: bool,
    pub steam_public: bool,
    pub epic_enabled: bool,
    pub epic_error: Option<&'static str>,
    pub epic_live: bool,
    pub user: u64,
    pub profile_key: u64,
    pub name: String,
    pub avatar: Option<PathBuf>,
    // Steam also reports games that were started before DASH.
    pub steam_game: u32,
    client_steam_user: u32,
    pub(crate) external_games: native::activity_index::Active,
    pub(crate) activity_generation: u64,
    activity_index: std::sync::Arc<native::activity_index::Index>,
    pub(crate) xbox_executables: HashMap<Target, PathBuf>,
    epic_aliases: Vec<epic_alias::Check>,
    launch_sources: HashMap<String, native::activity_index::Source>,
    pub prefs: Prefs,
    pub hidden_steam: HashSet<u32>,
    pub(crate) repair: HashSet<(Target, PathBuf)>,
    pub pending_news: HashSet<u32>,
    pub launch_serial: u64,
    pub pending: HashMap<String, u64>,
    pub contacts: Vec<Contact>,
    friend_titles: friend_titles::Cache,
    pub profiles: HashMap<u64, Option<network::PublicProfile>>,
    pub live: bool,
    pub loading: bool,
    pub drives: BTreeMap<char, (u64, u64)>,
    pub picked: Option<PathBuf>,
    pub playing: HashSet<String>,
    steam_launches: HashMap<String, (u32, u64)>,
    steam_progress: HashMap<String, (u64, steam_progress::Stage)>,
    pub starting: HashSet<String>,
    pub feed: HashMap<String, network::Story>,
    pub feed_at: Option<Instant>,
    feed_dirty: bool,
    feed_sources: HashMap<String, (u32, Option<String>)>,
    pub news: HashMap<u32, Vec<network::Story>>,
    news_refresh_at: HashMap<u32, Instant>,
    pub info: HashMap<u32, network::GameInfo>,
    pub blocked_names: HashSet<String>,
    library_names: HashMap<String, String>,
    pub blocked_apps: HashSet<u32>,
    pub rates: crate::product::Rates,
    pub catalog_end: bool,
    pub catalog_failed: bool,
    pub catalog_offset: usize,
    pub more_pending: std::cell::Cell<bool>,
    pub shop: Option<network::Storefront>,
    pub spotlight_ids: std::cell::OnceCell<Vec<usize>>,
    pub spotlight_reasons: HashMap<usize, String>,
    pub shop_index: std::cell::OnceCell<crate::view::ShopIndex>,
    // Changes with the set of selectable rows, not a refresh timer or a seasonal label.
    pub shop_revision: u64,
    pub(crate) shop_blurbs: Option<(u64, HashMap<u32, String>)>,
    pub shop_updated: Option<Instant>,
    shop_retry: Option<Instant>,
    pub shop_refresh: bool,
    pub shop_generation: u64,
    shop_audience: ShopAudience,
    pub status: String,
    pub session: u64,
    fingerprint: u64,
    pub(crate) checkout: Option<Instant>,
    last_licenses: Option<Instant>,
    pub(super) steam_licenses: Vec<Game>,
    pub(super) revision: u64,
    pub error: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ShopAudience {
    steam: Option<(u64, u64)>,
    epic: Option<(u64, u64)>,
}

struct NewsRequests {
    steam: Vec<(String, u32)>,
    epic: Vec<(String, String)>,
}

struct CounterpartRequest {
    uid: String,
    title: String,
    steam: u32,
    slug: String,
    items: Vec<String>,
    region: library::Region,
    profile: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ShopTicket {
    audience: ShopAudience,
    profile: u64,
    region: library::Region,
    generation: u64,
}

impl Runtime {
    // The primary profile can stay the same while switching an Epic account
    // or unlinking a secondary Steam owner. Preserve slot order, not session
    // readiness: signing back into a restored slot does not change its ID.
    fn catalog_owners(&self) -> (Vec<Option<u64>>, Vec<String>) {
        (
            self.all_steam().map(|s| s.id).collect(),
            self.all_epic().map(|e| e.id.clone()).collect(),
        )
    }

    fn wake_current_library(&self) -> bool {
        let Some(wake) = &self.library_wake else {
            return false;
        };
        if self.boot.active()
            || self.session == 0
            || self.selected_profile_key() != self.profile_key
            || self.catalog_owners() != self.library_owners
        {
            return false;
        }
        // A full queue already guarantees the worker will read a fresh plan.
        !matches!(
            wake.try_send(()),
            Err(async_channel::TrySendError::Closed(_))
        )
    }

    fn external_source(&self, t: &library::downloads::Transfer) -> Option<(u64, u64, u32)> {
        use library::downloads::Phase;
        let observed = match t.phase {
            Phase::Downloading => {
                t.download_counter && (t.total > 0 || t.done > 0)
                    || t.staged.is_some() || t.steam_rate_sample().is_some()
            }
            Phase::Verifying | Phase::Staging => t.staged.is_some(),
            _ => false,
        };
        if t.requested.is_some()
            || t.logical_speed.is_some()
            || self.installs.contains(&t.target)
            || !observed
        {
            return None;
        }
        match t.target {
            Target::Steam(_) => Some((
                self.profile_key,
                self.steam.generation,
                self.client_steam_user,
            )),
            Target::Epic(_) => Some((self.profile_key, self.egs.generation, 0)),
            _ => None,
        }
    }

    pub(crate) fn external_activity(
        &self,
        t: &library::downloads::Transfer,
    ) -> Option<&crate::install::Sample> {
        self.external_samples
            .get(&t.target)?
            .get(t, self.external_source(t)?)
    }

    pub(crate) fn sample_external(
        &mut self,
        next: &mut [library::downloads::Transfer],
        now: Instant,
    ) -> bool {
        self.external_samples
            .retain(|key, _| next.iter().any(|t| t.target == *key));
        let mut changed = false;
        for row in next {
            if let Some(owner) = self.external_source(row) {
                changed |= self
                    .external_samples
                    .entry(row.target.clone())
                    .or_default()
                    .update(row, owner, now);
            } else {
                self.external_samples.remove(&row.target);
            }
        }
        changed
    }

    pub fn transfer_command(
        &self,
        t: &library::downloads::Transfer,
    ) -> (&'static str, &'static str) {
        if self.installs.can_control(t) || t.phase == library::downloads::Phase::Update {
            self.installs.command(t)
        } else {
            ("Загрузки", "download")
        }
    }

    pub fn transfer_key(&self, index: usize) -> TransferKey {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        self.profile_key.hash(&mut h);
        if let Some(t) = self.transfers.get(index) {
            let attempt = self
                .installs
                .attempt(&t.target)
                .map(|(owner, signal)| (owner, signal.as_ptr()));
            (
                &t.target,
                attempt,
                std::mem::discriminant(&t.phase),
                t.requested,
                t.build,
                t.disk,
                self.transfer_command(t),
            )
                .hash(&mut h);
        }
        TransferKey {
            index,
            identity: h.finish(),
        }
    }

    pub fn transfer_index(&self, key: TransferKey) -> Option<usize> {
        (key.index < self.transfers.len() && self.transfer_key(key.index) == key)
            .then_some(key.index)
    }

    pub(crate) fn cancel_candidate(
        &self,
        key: TransferKey,
    ) -> Option<(CancelKey, &library::downloads::Transfer)> {
        let row = self.transfers.get(self.transfer_index(key)?)?;
        if !self.installs.can_control(row) {
            return None;
        }
        let (_, attempt) = self.installs.attempt(&row.target)?;
        Some((
            CancelKey {
                transfer: key,
                attempt,
            },
            row,
        ))
    }

    pub(crate) fn pending_cancellation(&self) -> Option<&library::downloads::Transfer> {
        let (pending, title) = self.cancel_download.as_ref()?;
        let (current, row) = self.cancel_candidate(pending.transfer)?;
        (row.title == *title && pending.attempt.ptr_eq(&current.attempt)).then_some(row)
    }

    // Only the account that launched this Steam copy can show its local
    // screenshots. A client hand-off to a different Steam user revokes access.
    pub(crate) fn active_capture_owner(&self, appid: u32, uid: &str) -> bool {
        if appid == 0
            || self.user == 0
            || self.steam.id != Some(self.user)
            || !self.steam.connected()
            || self.steam.licenses_changing
            || self.other_steam_user(appid, self.steam.id)
        {
            return false;
        }
        if self.playing.contains(uid) {
            self.steam_launches.get(uid) == Some(&(appid, self.steam.generation))
        } else {
            self.steam_game == appid
                && self.client_steam_user != 0
                && self.client_steam_user == self.user as u32
        }
    }

    fn end_launch(&mut self, uid: &str) {
        self.steam_progress.remove(uid);
        let ended = self.playing.remove(uid);
        self.launch_sources.remove(uid);
        self.steam_launches.remove(uid);
        if ended && self.playing.is_empty() && self.fingerprint == 0 {
            self.wake_current_library();
        }
    }

    pub(crate) fn own_steam_activity(&self) -> bool {
        self.steam_game != 0 && !self.other_steam_user(self.steam_game, self.steam.id)
    }

    fn other_steam_user(&self, app: u32, owner: Option<u64>) -> bool {
        self.steam_game == app
            && self.client_steam_user != 0
            && owner.map(|o| o as u32) != Some(self.client_steam_user)
    }
    pub(crate) fn shop_has_games(page: &network::Storefront) -> bool {
        let at = now();
        page.listings().next().is_some()
            || !page.epic_sales.is_empty()
            || page.epic.iter().any(|g| g.ends > at)
            || page.gifts.iter().any(|g| {
                matches!(
                    page.gift_terms.get(&g.id),
                    Some(term @ crate::free_license::Offer::Giveaway { .. }) if term.live(at)
                )
            })
    }

    fn shop_has_all_sources(page: &network::Storefront) -> bool {
        (!page.region.includes(Store::Steam) || page.listings().next().is_some())
            && (!page.region.includes(Store::Epic)
                || (!page.epic_incomplete && !page.epic_sales.is_empty()))
    }

    pub(crate) fn accept_shop_snapshot(&self, next: &network::Storefront) -> bool {
        self.shop.as_ref().is_none_or(|current| {
            current.region != next.region
                || !Self::shop_has_games(current)
                || (Self::shop_has_games(next)
                    && (!current.complete
                        || next.complete
                            && (Self::shop_has_all_sources(next)
                                || !Self::shop_has_all_sources(current))))
        })
    }

    pub(crate) fn current_quote(&self, started: Instant) -> bool {
        self.product_prices_since
            .is_none_or(|since| started >= since)
    }

    fn invalidate_shop_quotes(&mut self, since: Instant) {
        let Some(shop) = &self.shop else { return };
        let steam = shop.listings().next().is_some();
        let epic = !shop.epic_prices.is_empty() || !shop.epic_sales.is_empty();
        if !steam && !epic {
            return;
        }
        self.product_prices_since = Some(since);
        self.search_cache.clear();
        // Keep the gallery, review data and newly fetched quotes. A failed
        // provider must not erase the other provider's latest valid price.
        let old = |key: &str| self.product_pending.get(key).is_none_or(|t| *t < since);
        if steam {
            for (id, data) in &mut self.product_data {
                if (data.has_steam_quote() || !data.editions.is_empty()) && old(&format!("s-{id}"))
                {
                    let details = std::sync::Arc::make_mut(data);
                    details.editions.clear();
                    details.price.clear();
                    details.steam_free = None;
                    details.steam_quote_rejected = false;
                }
            }
            for row in self.results.rows.iter_mut().chain(
                self.search_catalog
                    .iter_mut()
                    .flat_map(|r| r.rows.iter_mut()),
            ) {
                if let Some((id, cost)) = &mut row.steam {
                    if let Some(offer) = shop.listings().find(|o| o.id == *id && !o.cost.is_empty())
                    {
                        cost.clone_from(&offer.cost);
                    }
                }
            }
        }
        if epic {
            for (name, data) in &mut self.epic_products {
                if (data.epic_price.is_some()
                    || data.epic_quote_rejected
                    || data.epic_facts.is_some())
                    && old(&format!("e-{name}"))
                {
                    let details = std::sync::Arc::make_mut(data);
                    details.epic_price = None;
                    details.epic_expires = None;
                    if let Some(facts) = &mut details.epic_facts {
                        facts.prices = Default::default();
                    }
                    details.epic_quote_rejected = false;
                }
            }
        }
    }

    pub fn contact_avatar<'a>(&'a self, contact: &'a Contact) -> &'a str {
        if contact.store != Store::Epic || !contact.avatar.is_empty() {
            return &contact.avatar;
        }
        // A shared name is not proof of identity. Only use a link the SDK supplied.
        contact
            .linked_steam
            .and_then(|id| {
                self.contacts
                    .iter()
                    .find(|f| f.store == Store::Steam && f.id == id)
            })
            .map_or("", |f| f.avatar.as_str())
    }

    pub fn social_status(&self, store: Store) -> &'static str {
        match store {
            Store::Steam if self.live && self.steam_public => "Публичные статусы",
            Store::Steam if self.live => "Друзья подключены",
            Store::Steam if self.steam_busy => "Обновляем статусы…",
            Store::Steam if self.steam_enabled => "Статусы недоступны",
            Store::Steam if self.contacts.iter().any(|f| f.store == Store::Steam) => {
                "Контакты из кэша"
            }
            Store::Steam => "Нет статусов",
            Store::Epic if self.epic_live => "Друзья подключены",
            Store::Epic if self.epic_busy => "Подключаемся…",
            Store::Epic if self.egs.friends => "Друзья подключены",
            Store::Epic if self.egs.busy => "Подключаемся…",
            Store::Epic if self.egs.session.is_some() => "Друзья недоступны",
            Store::Epic if !self.epic_enabled => "Войти в Epic Games",
            Store::Epic if self.epic_error.is_some() => "Вход не выполнен",
            Store::Epic => "Требуется вход",
            Store::Local => "Локально",
        }
    }

    pub fn preview() -> Self {
        Self {
            name: "Player".into(),
            live: true,
            contacts: FRIENDS
                .iter()
                .map(|f| Contact {
                    last_played: Default::default(),
                    played: Default::default(),
                    id: 0,
                    name: f.name.into(),
                    game: f.game.into(),
                    app: 0,
                    avatar: f.avatar.into(),
                    store: f.store,
                    availability: if f.online {
                        Availability::Online
                    } else {
                        Availability::Offline
                    },
                    linked_steam: None,
                    photo_url: String::new(),
                    detail: String::new(),
                    minutes: f.minutes,
                })
                .collect(),
            ..Default::default()
        }
    }
}
impl Launcher {
    pub(crate) fn same_game(f: &Contact, g: &Game) -> bool {
        f.playing()
            && ((f.app != 0 && g.steam == f.app)
                || g.key == f.game
                || g.title.eq_ignore_ascii_case(&f.game)
                || (!f.game.is_empty()
                    && (f.store == Store::Epic || g.steam == 0)
                    && g.matches_name(&f.game)))
    }
    pub fn players<'a>(&'a self, g: &'a Game) -> impl Iterator<Item = usize> + 'a {
        self.rt
            .contacts
            .iter()
            .enumerate()
            .filter(move |(_, f)| Self::same_game(f, g))
            .map(|(i, _)| i)
    }
    pub fn played_before(&self, g: &Game) -> Vec<(usize, u32)> {
        let id = format!("steam:{}", g.steam);
        let name = model::normalize(&g.title);
        let mut list = self
            .rt
            .contacts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.availability != Availability::Private && !Self::same_game(p, g))
            .filter_map(|(i, p)| {
                p.played
                    .get(&id)
                    .or_else(|| p.played.get(&name))
                    .copied()
                    .map(|t| (i, t))
            })
            .collect::<Vec<_>>();
        list.sort_by_key(|&(i, t)| {
            (
                !self.rt.contacts[i].availability.online(),
                std::cmp::Reverse(t),
            )
        });
        list
    }
    pub fn contact_game(&self, i: usize) -> Option<usize> {
        let f = &self.rt.contacts[i];
        self.games.iter().position(|g| {
            Self::same_game(f, g) && !self.hidden(g) && !self.rt.prefs.private.contains(&g.uid)
        })
    }
    pub fn contact_title(&self, i: usize) -> String {
        let f = &self.rt.contacts[i];
        if self.blocked(f.app, &f.game) {
            return String::new();
        }
        self.contact_game(i)
            .map(|id| self.games[id].title.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| f.game.trim().to_owned())
    }
    pub fn name(&self) -> String {
        if self.rt.name.is_empty() {
            "Мой профиль".into()
        } else {
            self.rt.name.clone()
        }
    }
    fn hide_epic_aliases(&mut self, page: &network::Storefront) {
        let prefs = &self.rt.prefs;
        if prefs.hidden.is_empty() && self.rt.hidden_steam.is_empty() {
            return;
        }
        let mut hidden: HashSet<_> = prefs
            .hidden
            .iter()
            .filter_map(|uid| uid.strip_prefix("epic:").and_then(model::epic_item))
            .collect();
        for g in &self.games {
            if prefs.hidden.contains(&g.uid) || self.rt.hidden_steam.contains(&g.steam) {
                hidden.extend(g.epic_licenses());
                hidden.extend(g.epic_items.iter().map(String::as_str));
            }
        }
        if hidden.is_empty() {
            return;
        }
        let offers = page
            .epic_sales
            .iter()
            .map(|r| (&r.epic_items, &r.offer.name));
        let free = page.epic.iter().map(|r| (&r.epic_items, &r.title));
        for (items, title) in offers.chain(free) {
            if items.iter().any(|key| hidden.contains(key.as_str())) {
                self.rt
                    .blocked_names
                    .insert(model::recommendation_key(title));
            }
        }
    }

    pub fn refresh_hidden(&mut self) {
        self.rebuild_hidden(false);
    }

    fn rebuild_hidden(&mut self, keep_selection: bool) {
        self.rt.feed_dirty = true;
        self.rt.blocked_names.clear();
        self.rt.blocked_apps = self.rt.hidden_steam.clone();
        // Keep a cross-store identity even when a hidden game is uninstalled.
        for (uid, (id, title)) in &self.rt.prefs.hidden_metadata {
            if self.rt.prefs.hidden.contains(uid) {
                if *id > 0 {
                    self.rt.blocked_apps.insert(*id);
                }
                self.rt
                    .blocked_names
                    .insert(model::recommendation_key(title));
            }
        }

        for g in &self.games {
            if self.rt.prefs.hidden.contains(&g.uid) || self.rt.hidden_steam.contains(&g.steam) {
                if g.steam > 0 {
                    self.rt.blocked_apps.insert(g.steam);
                }
                self.rt.blocked_names.extend(
                    crate::fixtures::aliases(g.key)
                        .iter()
                        .map(|name| model::recommendation_key(name))
                        .filter(|n| !n.is_empty()),
                );
                let name = crate::model::recommendation_key(&g.title);
                if !name.is_empty() {
                    self.rt.blocked_names.insert(name);
                }
            }
        }
        if let Some(page) = &self.rt.shop {
            for row in page
                .listings()
                .filter(|r| self.rt.blocked_apps.contains(&r.id))
            {
                self.rt
                    .blocked_names
                    .insert(model::recommendation_key(&row.name));
            }
        }
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
        self.rt.home_frame = None;
        self.rt.recommendations.get_mut().take();
        // Curation checks each selected key against the new pool. A catalog
        // refresh alone must not count as a request to shuffle every row.
        if !keep_selection {
            let history = self.rt.curation.get_mut().history.clone();
            self.rt.curation.get_mut().reset(history);
        }
        if let Some(shop) = self.rt.shop.take() {
            self.hide_epic_aliases(&shop);
            if shop.complete {
                self.prepare_spotlights(&shop);
            }
            self.rt.shop = Some(shop);
        }
        // Normalize known library titles once, not for every animated frame.
        // Cache only the spelling, never the decision to hide a game.
        self.rt.library_names.clear();
        if !self.rt.blocked_names.is_empty() {
            for g in self.games.iter().filter(|g| g.owned) {
                self.rt
                    .library_names
                    .insert(g.title.clone(), model::recommendation_key(&g.title));
            }
        }
    }
    pub fn blocked(&self, id: u32, name: &str) -> bool {
        (id > 0 && (self.rt.hidden_steam.contains(&id) || self.rt.blocked_apps.contains(&id)))
            || (!self.rt.blocked_names.is_empty()
                && match self.rt.library_names.get(name) {
                    Some(key) => self.rt.blocked_names.contains(key),
                    None => self
                        .rt
                        .blocked_names
                        .contains(&model::recommendation_key(name)),
                })
    }
    pub fn hidden(&self, g: &Game) -> bool {
        self.blocked(g.steam, &g.title) || self.rt.prefs.hidden.contains(&g.uid)
    }
    pub fn visible(&self, g: &Game) -> bool {
        g.owned && !self.hidden(g)
    }
    pub fn public_game(&self, g: &Game) -> bool {
        self.visible(g) && !self.rt.prefs.private.contains(&g.uid)
    }
    pub fn week_time(&self) -> String {
        let mins = if self.demo {
            1668
        } else {
            self.games
                .iter()
                .filter(|g| self.public_game(g))
                .map(|g| g.recent)
                .sum::<u32>()
        };
        format!("{} ч {} мин", mins / 60, mins % 60)
    }
    // Launches are exclusive per card. For disk operations use game_files_in_use
    // to distinguish installations of the same title.
    pub(crate) fn game_in_use(&self, g: &Game) -> bool {
        self.rt.observed_game(g)
            || (g.steam != 0 && self.rt.steam_game == g.steam)
            || (self.rt.playing.contains(&g.uid) && !self.rt.starting.contains(&g.uid))
    }
    pub fn is_playing(&self, g: &Game) -> bool {
        let rt = &self.rt;
        if !rt.other_steam_user(g.steam, rt.steam.id) {
            return self.game_in_use(g);
        }
        // A shared AppID alone cannot identify the player. Keep independent
        // local launches and an explicitly chosen secondary owner visible.
        rt.observed_game(g)
            || (rt.playing.contains(&g.uid)
                && !rt.starting.contains(&g.uid)
                && rt.steam_launches.get(&g.uid).is_none_or(|&(app, slot)| {
                    let owner = rt
                        .all_steam()
                        .find(|s| s.generation == slot)
                        .and_then(|s| s.id);
                    !rt.other_steam_user(app, owner)
                }))
    }
    pub(crate) fn set_steam_activity(&mut self, id: u32, client_user: u32) -> bool {
        let changed = self.rt.client_steam_user != client_user;
        self.rt.client_steam_user = client_user;
        self.set_steam_game(id) || changed
    }
    pub(super) fn set_steam_game(&mut self, id: u32) -> bool {
        if self.rt.steam_game == id {
            return false;
        }
        let previous =
            (self.motion && self.page == P::Home && !self.rt.loading).then(|| self.current());
        self.rt.steam_game = id;
        if id != 0
            && !self.rt.other_steam_user(id, self.rt.steam.id)
            && self.games.iter().any(|g| self.visible(g) && g.steam == id)
        {
            self.slide = 0;
            self.studio.home_tab = HomeTab::Recent;
            self.studio.home_motion = Default::default();
        }
        if let Some(old) = previous.filter(|&old| old != self.current()) {
            self.studio.banner = Some((old, 0.));
        }
        true
    }
    pub fn home_ids(&self, tab: HomeTab, at: u64) -> Vec<usize> {
        use std::cmp::Reverse;
        let mut ids = Vec::new();
        if tab == HomeTab::Friends {
            let mut active = HashMap::<usize, usize>::new();
            for (n, _) in self
                .rt
                .contacts
                .iter()
                .enumerate()
                .filter(|(_, f)| f.playing())
            {
                if let Some(i) = self
                    .contact_game(n)
                    .filter(|&i| self.public_game(&self.games[i]))
                {
                    *active.entry(i).or_default() += 1;
                }
            }
            ids.extend(active.keys().copied());
            ids.sort_by_key(|&i| (!self.games[i].available(None, true), Reverse(active[&i]), i));
        } else if tab == HomeTab::Loved {
            let first = *network::release_window(at).start();
            let day = at / 86400;
            let mut loved = Vec::new();
            for (i, g) in self
                .games
                .iter()
                .enumerate()
                .filter(|(_, g)| self.public_game(g))
            {
                let play = self.rt.prefs.played.get(&g.uid);
                let last = g.stamp.max(play.map_or(0, |p| p.last));
                let recent_start = day.saturating_sub(13);
                let mut older = 0;
                let measured = play.map_or(0, |p| {
                    older = p
                        .days
                        .range(first / 86400..recent_start.max(first / 86400))
                        .map(|(_, sec)| sec)
                        .sum::<u64>();
                    p.days
                        .range(first / 86400..=day)
                        .map(|(_, sec)| sec)
                        .sum::<u64>()
                });
                // Steam's two-week total can overlap time tracked in DASH.
                let recent = if last == 0 || (first..=at).contains(&last) {
                    g.recent as u64 * 60
                } else {
                    0
                };
                let observed = self.rt.prefs.observed_seconds(g, first, at);
                let active = (first..=at).contains(&last)
                    || observed > 0
                    || self.is_playing(g)
                    || recent > 0
                    || measured > 0
                    || (self.demo && last == 0 && g.time > 0);
                if g.favorite || active {
                    loved.push((
                        !g.available(None, true),
                        Reverse(measured.max(older + recent).max(observed)),
                        !g.favorite,
                        Reverse(if active { g.time } else { 0 }),
                        Reverse(last),
                        i,
                    ));
                }
            }
            loved.sort_unstable();
            ids.extend(loved.into_iter().map(|rank| rank.5));
        } else {
            return self.rt.recent_order.borrow_mut().games(self);
        }
        ids
    }
    pub fn featured(&self) -> Vec<usize> {
        let mut ids = self.home_ids(self.studio.home_tab, now());
        if ids.is_empty() && self.studio.home_tab != HomeTab::Recent {
            ids = self.home_ids(HomeTab::Recent, now());
        }
        if ids.is_empty() {
            ids.push(0);
        }
        ids
    }
    pub(crate) fn shop_epic_price(&self, title: &str, slug: &str) -> Option<&str> {
        self.epic_listing_price(title, slug, None)
    }
    pub(crate) fn epic_listing_price<'a>(
        &'a self,
        title: &str,
        slug: &str,
        fallback: Option<&'a str>,
    ) -> Option<&'a str> {
        let quote = self
            .rt
            .shop
            .as_ref()
            .filter(|s| s.region == self.region && self.region.includes(Store::Epic))?
            .epic_prices
            .get(&model::normalize(title));
        if !self.rt.epic_products.is_empty() {
            // A Steam-first card has no slug. Only a matching Epic listing
            // can identify which edition's newer product quote to use.
            let exact = if slug.is_empty() {
                quote
                    .filter(|q| q.title.trim().to_lowercase() == title.trim().to_lowercase())
                    .map_or("", |q| q.slug.as_str())
            } else {
                slug
            };
            if !exact.trim().trim_end_matches("/home").is_empty() {
                if let Some(details) = self.epic_product_quote(title, exact) {
                    // Rejected or expired quotes must not revive a cached deal.
                    return self.epic_session_price(details);
                }
            }
        }
        quote.map_or(fallback, |q| q.current(title, slug, now()))
    }
    pub fn epic_price(&self, title: &str) -> Option<&str> {
        self.shop_epic_price(title, "")
    }
    pub fn game_epic_price(&self, i: usize) -> Option<&str> {
        if !self.region.includes(Store::Epic) {
            return None;
        }
        let g = self.games.get(i)?;
        let slug = self.epic_product_slug(i);
        if let Some(details) = self.epic_product_quote(&g.title, slug) {
            return self.epic_session_price(details);
        }
        self.shop_epic_price(&g.title, slug)
            .or_else(|| self.linked_epic_price(g, slug))
            .or_else(|| self.epic_wish_price_for_product(i))
    }
    pub fn stores(&self, i: usize) -> (u32, bool) {
        let g = &self.games[i];
        let found = self.rt.matches.get(&g.uid).and_then(|v| v.as_ref());
        let id = if g.steam > 0 {
            g.steam
        } else {
            found.map_or(0, |f| f.0)
        };
        let epic = self.rt.product_epic.contains(&g.uid)
            || g.store == Store::Epic
            || g.available(Some(Store::Epic), false)
            || !g.epic_slug.is_empty()
            || self.demo
                && matches!(
                    g.key,
                    "dbd"
                        | "aw2"
                        | "alan-wake"
                        | "rdr2"
                        | "cyberpunk"
                        | "kcd"
                        | "gta"
                        | "hogwarts"
                        | "tsushima"
                        | "dying-light"
                        | "hades"
                        | "witcher"
                )
            || found.is_some_and(|p| !p.1.is_empty())
            || self
                .rt
                .shop
                .as_ref()
                .is_some_and(|p| p.listings().any(|o| id != 0 && o.id == id && o.epic));
        (
            if self.region.includes(Store::Steam) {
                id
            } else {
                0
            },
            epic && self.region.includes(Store::Epic),
        )
    }
    pub fn product(&self, i: usize) -> A {
        let (id, epic) = self.stores(i);
        if id != 0 && epic {
            return A::Show(D::Prices(i));
        }
        if id == 0 && !epic {
            return A::Go(P::Shop);
        }
        if id == 0 {
            A::Ui(Cmd::External(Route::Epic(i)))
        } else {
            A::Ui(self.steam_offer_cmd(i, id))
        }
    }
    pub fn startup(&mut self, cx: &mut Cx) {
        if self.demo {
            return;
        }
        #[cfg(not(any(test, feature = "previews")))]
        {
            self.restore_accounts(cx);
        }
        if !self.needs_welcome() {
            self.start_library(cx);
        }
    }

    fn start_library(&mut self, cx: &mut Cx) {
        self.sync(cx);
        if self.rt.library_wake.is_some() {
            return;
        }
        Self::watch_overlay(cx);
        let (rescan, finished) = async_channel::bounded(1);
        self.rt.library_wake = Some(rescan.clone());
        let (wake, rx) = async_channel::bounded(1);
        self.rt.transfer_wake = Some(wake);
        cx.spawn(async move |weak, cx| {
            let mut tracker = library::downloads::Tracker::default();
            loop {
                match weak.update(cx, |a, _| a.needs_welcome()) {
                    Ok(false) => {}
                    Ok(true) => {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        continue;
                    }
                    Err(_) => break,
                }
                let (cache, mut next) = cx
                    .background_executor()
                    .spawn(async move {
                        let data = tracker.snapshot(&library::Sources::detect());
                        (tracker, data)
                    })
                    .await;
                tracker = cache;
                let now = Instant::now();
                let Ok(seconds) = weak.update(cx, |app, cx| {
                    if app.needs_welcome() {
                        return 2;
                    }
                    if !app.rt.background_games.closing() {
                        app.probe_steam_update(cx);
                    }
                    // Some external queues omit the operation type. Match a
                    // currently installed copy of this store's exact title.
                    for row in next.iter_mut().filter(|row| !row.external_update) {
                        row.external_update = app.games.iter().flat_map(|g| &g.sources).any(|s| {
                            s.dir.is_absolute()
                                && row.matches(&s.target)
                                && row.disk.is_none_or(|d| d == library::drive(&s.dir))
                        });
                    }
                    let sampled = app.rt.sample_external(&mut next, now);
                    app.rt.installs.merge(&mut next);
                    if next != app.rt.transfers {
                        for entry in &next {
                            if let Target::Steam(id) = entry.target {
                                if !app
                                    .rt
                                    .transfers
                                    .iter()
                                    .any(|t| t.target == entry.target && t.phase == entry.phase)
                                {
                                    native::log(&format!(
                                        "Steam app={id} {:?} bytes={}/{}",
                                        entry.phase, entry.done, entry.total
                                    ));
                                }
                            }
                        }
                        if app.rt.transfers.iter().any(|old| {
                            !next.iter().any(|t| t.matches(&old.target)) && old.requested.is_none()
                        }) {
                            let _ = rescan.try_send(());
                        }
                        app.rt.transfers = next;
                        cx.notify();
                    } else if sampled && app.poll_seconds() == 1 {
                        // A stalled counter still advances the visible graph.
                        cx.notify();
                    }
                    if app.rt.background_games.closing() {
                        // Only the queue and game watcher matter in the tray.
                        // Wake immediately on a transfer event or window restore.
                        return app.poll_seconds();
                    }
                    if app.expire_shop_offers() {
                        cx.notify();
                    }
                    if app.shop_page() && app.shop_expired() {
                        app.update_page(cx);
                    }
                    if matches!(app.page, P::Shop)
                        || app.rt.couch.active
                            && (app.rt.couch.tab == crate::couch::Tab::Store
                                || app.rt.couch.store_preview())
                    {
                        app.fill_shop_blurbs(cx);
                    }
                    if app.page == P::Wishlist
                        || app.couch_wishes_visible()
                        || app.rt.couch.active && app.rt.couch.card.is_some()
                        || matches!(app.page,P::Game(i) if app.on_store_product(i))
                    {
                        app.refresh_wishlist(cx);
                        if matches!(app.page,P::Game(i) if app.on_store_product(i)) {
                            app.refresh_product(cx);
                        }
                    }
                    app.poll_seconds()
                }) else {
                    break;
                };
                use std::future::{poll_fn, Future};
                let mut delay =
                    std::pin::pin!(cx.background_executor().timer(Duration::from_secs(seconds)));
                let mut refresh = std::pin::pin!(rx.recv());
                poll_fn(|ctx| {
                    if refresh.as_mut().poll(ctx).is_ready() {
                        std::task::Poll::Ready(())
                    } else {
                        delay.as_mut().poll(ctx)
                    }
                })
                .await;
            }
        })
        .detach();
        Self::watch_activity(cx);
        cx.spawn(async move |weak, cx| {
            loop {
                use std::future::{poll_fn, Future};
                let Ok(seconds) = weak.update(cx, |app, _| app.license_intervals().0) else {
                    break;
                };
                let mut tick =
                    std::pin::pin!(cx.background_executor().timer(Duration::from_secs(seconds)));
                let mut event = std::pin::pin!(finished.recv());
                let closed = poll_fn(|ctx| {
                    if let std::task::Poll::Ready(result) = event.as_mut().poll(ctx) {
                        std::task::Poll::Ready(result.is_err())
                    } else {
                        tick.as_mut().poll(ctx).map(|_| false)
                    }
                })
                .await;
                if closed {
                    break;
                }
                let Ok(ticket) = weak.update(cx, |app, cx| {
                    if app.needs_welcome() || app.rt.background_games.closing() {
                        return None;
                    }
                    app.refresh_online(cx);
                    let ticket = app.refresh_ticket();
                    if ticket.is_some() {
                        let watching = app.license_intervals().1 < 300;
                        app.rt.poll_linked(watching);
                    }
                    if ticket.is_some()
                        && app
                            .rt
                            .last_licenses
                            .is_none_or(|t| t.elapsed().as_secs() >= app.license_intervals().1)
                    {
                        app.refresh_steam_licenses(cx);
                        app.check_installs(false, cx);
                    }
                    ticket.map(|t| {
                        (
                            t,
                            app.rt.catalog_plan(),
                            app.rt.prefs.search_folders().to_vec(),
                            !app.rt.prefs.disable_discovery,
                        )
                    })
                }) else {
                    break;
                };
                let Some(((session, revision, previous), plan, folders, discover)) = ticket else {
                    continue;
                };
                let data = cx
                    .background_executor()
                    .spawn(async move {
                        let sources = library::Sources::detect();
                        let stamp = sources.fingerprint_scan(&folders, discover);
                        if stamp == previous {
                            return None;
                        }
                        let report = plan.scan(&sources, false).ok()?;
                        // If a manifest is being written, wait for a stable snapshot.
                        (stamp == sources.fingerprint_scan(&folders, discover))
                            .then_some((stamp, report))
                    })
                    .await;
                let Some((stamp, report)) = data else {
                    continue;
                };
                if weak
                    .update(cx, |app, cx| {
                        if !app.accept_scan((session, revision, previous)) {
                            return;
                        }
                        crate::art::local_icons::clear(cx);
                        app.rt.fingerprint = stamp;
                        let contacts_changed = app.rt.user != report.user
                            || app
                                .rt
                                .contacts
                                .iter()
                                .filter(|p| p.store == Store::Steam)
                                .map(|p| p.id)
                                .ne(report
                                    .contacts
                                    .iter()
                                    .filter(|p| p.store == Store::Steam)
                                    .map(|p| p.id));
                        let refresh_search =
                            app.region != report.region || app.rt.user != report.user;
                        app.apply_scanned_library(report, cx);
                        if refresh_search && !app.store_query.is_empty() {
                            app.lookup(cx);
                        }
                        app.record_platform_totals(cx);
                        if contacts_changed {
                            app.refresh_friends(cx);
                        }
                        if previous == 0 {
                            // A linked account supplied new licenses, even
                            // when none of the local manifests have changed.
                            app.check_installs(false, cx);
                        }
                        app.update_page(cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn license_intervals(&self) -> (u64, u64) {
        // Cheap local metadata probes and optional Steam Web API calls have separate budgets.
        if self
            .rt
            .checkout
            .is_some_and(|t| t.elapsed() < Duration::from_secs(180))
        {
            (3, 20)
        } else if matches!(self.page, P::Game(i) if self.games.get(i).is_some_and(|g| {
            !g.owned || g.sources.iter().any(|source| {
                matches!(source.target, Target::Steam(_) | Target::Epic(_))
                    && !self.account_owns(&source.target)
            })
        })) {
            (5, 60)
        } else {
            (15, 300)
        }
    }

    pub(super) fn refresh_ticket(&self) -> Option<(u64, u64, u64)> {
        (!self.rt.loading
            && !self.rt.boot.active()
            && self.agreement.is_none()
            && !self.needs_welcome()
            && self.rt.playing.is_empty()
            && self.popup == D::None
            && !self.editing
            && !self.studio.rearrange
            && self.studio.flight.is_none()
            && self.studio.article_turn.is_none()
            && (self.target - self.scroll).abs() < 0.5)
            .then_some((self.rt.session, self.rt.revision, self.rt.fingerprint))
    }

    fn accept_scan(&self, ticket: (u64, u64, u64)) -> bool {
        match self.refresh_ticket() {
            Some(current) if current == ticket => true,
            Some((session, _, 0)) if session == ticket.0 && ticket.2 == 0 => {
                // Saving preferences (including first impressions) invalidates
                // the worker's revision. Retry pending licenses now, without
                // publishing stale preferences or waiting for the next poll.
                self.rt.wake_current_library();
                false
            }
            _ => false,
        }
    }

    pub(crate) fn catalog_unavailable(&mut self, cx: &mut Cx) {
        if self.rt.boot.active() && !self.rt.boot.skip {
            // An in-flight scan captured the account before this failure.
            self.rt.revision += 1;
            self.sync(cx);
        }
    }

    pub(super) fn sync_account(&mut self, cx: &mut Cx) {
        self.sync_shop_audience();
        if self.rt.egs.id.is_empty()
            && (self.needs_welcome() || self.rt.selected_profile_key() != self.rt.profile_key)
        {
            self.reset_epic_contacts();
        }
        if self.needs_welcome() {
            self.rt.boot = Default::default();
            self.rt.editorial_video.clear(cx);
            self.control_video(crate::video::Control::Stop, cx);
            self.page = P::Home;
            self.history.clear();
            self.popup = D::None;
            self.scroll = 0.;
            self.target = 0.;
            self.studio.cancel_motion();
            self.rt.product_friends = Default::default();
            self.rt.accounts.invalidate_owners();
            self.rt.installs.invalidate();
            cx.notify();
            return;
        }
        if !self.demo && !cfg!(test) && self.rt.library_wake.is_none() {
            self.start_library(cx);
            return;
        }
        self.rt.accounts.invalidate_owners();
        self.rt.installs.invalidate();
        self.rt.fingerprint = 0;
        self.rt.last_licenses = Some(Instant::now());
        // Live Steam and Epic catalogs can arrive separately after a warm
        // start. Wake the existing worker immediately and let it coalesce
        // replies. Its refresh ticket rejects stale scans and busy views.
        // Only a published snapshot for this exact profile may stay on screen.
        if self.rt.wake_current_library() {
            return;
        }
        if self.rt.boot.active()
            || self.refresh_ticket().is_some()
            || (self.rt.selected_profile_key() != self.rt.profile_key && self.rt.playing.is_empty())
        {
            self.sync(cx)
        }
    }
    pub fn sync(&mut self, cx: &mut Cx) {
        if self.demo || self.rt.loading || self.needs_welcome() {
            return;
        }
        if !self.rt.playing.is_empty() {
            // Forget and discovery settings can change only the preferences,
            // leaving the on-disk manifest fingerprint unchanged. Keep one
            // forced rescan pending until the last game releases its session.
            self.rt.fingerprint = 0;
            return;
        }
        self.rt.loading = true;
        self.refresh_overlay_shortcut();
        self.popup = D::None;
        if !self.rt.boot.active()
            && self.rt.has_accounts()
            && (self.rt.profile_key == 0 || self.rt.selected_profile_key() != self.rt.profile_key)
        {
            let start = Instant::now();
            self.rt.boot.started = Some(start);
            cx.spawn(async move |weak, cx| {
                use crate::accounts::catalog::{STARTUP_ACTIONS, STARTUP_WAIT};
                // Wake even when animations are disabled. The former single
                // timer offered manual actions only after it had hidden them.
                cx.background_executor()
                    .timer(STARTUP_ACTIONS.saturating_sub(start.elapsed()))
                    .await;
                let pending = weak.update(cx, |app, cx| {
                    if app.rt.boot.can_skip(start) {
                        cx.notify();
                    }
                    app.rt.boot.started == Some(start) && !app.rt.boot.skip
                });
                if pending.ok() != Some(true) {
                    return;
                }
                cx.background_executor()
                    .timer(STARTUP_WAIT.saturating_sub(start.elapsed()))
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.boot.deadline(start) {
                        app.sync(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let gate = self.rt.boot.active() && !self.rt.boot.skip;
        let plan = self.rt.catalog_plan();
        let profile = self.rt.selected_profile_key();
        let options = |prefs: &Prefs| (prefs.search_folders().to_vec(), !prefs.disable_discovery);
        let folders = (profile == self.rt.profile_key).then(|| options(&self.rt.prefs));
        let revision = self.rt.revision;
        let worker = cx.background_executor().spawn(async move {
            let sources = library::Sources::detect();
            // Until the first report arrives the UI may still hold another
            // profile's folders. Never probe those on the new user's behalf.
            let (folders, discover) = folders.unwrap_or_else(|| options(&Prefs::load(profile)));
            // If a manifest changes during this read, the next poll must
            // still see a difference and refresh the startup result.
            let stamp = sources.fingerprint_scan(&folders, discover);
            let report = plan.scan(&sources, gate)?;
            Ok::<_, u8>((stamp, report))
        });
        cx.spawn(async move |weak, cx| {
            let result = worker.await;
            let _ = weak.update(cx, |app, cx| {
                if app.rt.revision != revision || app.needs_welcome() {
                    app.rt.loading = false;
                    app.sync(cx);
                    return;
                }
                let (stamp, report) = match result {
                    Ok(report) => report,
                    Err(missing) => {
                        app.rt.loading = false;
                        if !app.rt.boot.wait_for(missing) {
                            app.sync(cx);
                        }
                        cx.notify();
                        return;
                    }
                };
                if app.rt.boot.active() && app.timing {
                    println!(
                        "Library ready: {} ms, {} titles, {} installed",
                        app.start.elapsed().as_millis(),
                        report.games.iter().filter(|g| g.owned).count(),
                        report
                            .games
                            .iter()
                            .filter(|g| g.owned && g.drive != '-')
                            .count()
                    );
                }
                app.rt.boot = Default::default();
                if app.rt.fingerprint != stamp || app.rt.profile_key != report.profile_key {
                    crate::art::local_icons::clear(cx);
                }
                app.rt.fingerprint = stamp;
                app.apply_scanned_library(report, cx);
                app.record_platform_totals(cx);
                #[cfg(feature = "previews")]
                match app.snapshot.as_deref() {
                    Some("real-storage") => app.goto(P::Storage),
                    Some("real-library") => app.goto(P::Games),
                    Some("real-game") => app.goto(P::Game(0)),
                    Some("real-shop") => app.goto(P::Shop),
                    Some("real-friends") => app.goto(P::Friends),
                    Some("real-stats") => app.goto(P::Stats),
                    _ => {}
                }
                app.refresh_friends(cx);
                app.check_installs(false, cx);
                // An EOS PersistentAuth session does not identify a DASH profile.
                // Only an explicit Connect action may attach legacy presence.
                app.rt.epic_enabled = epic_social::ready();
                app.update_page(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    // Only the real library sync writes this small per-user history.
    fn record_platform_totals(&mut self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) || self.demo {
            return;
        }
        let at = now();
        let mut changed = false;
        for g in &self.games {
            if self.public_game(g) && g.time > 0 && g.store != Store::Local {
                changed |= self.rt.prefs.observe_time(g, at);
            }
        }
        if changed {
            let prefs = self.rt.prefs.clone();
            let user = self.rt.profile_key;
            let ticket = Prefs::ticket();
            cx.background_executor()
                .spawn(async move {
                    let _ = prefs.save_version(user, ticket);
                })
                .detach();
        }
    }
    pub fn apply_report(&mut self, mut report: Report) {
        // An expired login can still identify a local profile. It must not
        // silently enable a second storefront for the other connected account.
        let steam = self.rt.all_steam().any(|s| s.connected());
        let epic = self
            .rt
            .all_epic()
            .any(|e| !e.id.is_empty() && e.session.is_some());
        if steam || epic {
            report.region.restrict(steam, epic);
        }
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
        let Report {
            mut games,
            contacts,
            drives,
            user,
            name,
            avatar,
            mut prefs,
            groups,
            ..
        } = report;
        let profile = if report.profile_key == 0 {
            user
        } else {
            report.profile_key
        };
        let same_profile =
            self.rt.session != 0 && user == self.rt.user && profile == self.rt.profile_key;
        let owners = self.rt.catalog_owners();
        let background = same_profile
            && self.rt.library_owners == owners
            && !self.rt.loading
            && self.region == report.region;
        self.rt.library_owners = owners;
        let home_uid = (background && self.page == P::Home)
            .then(|| self.games.get(self.current()))
            .flatten()
            .filter(|game| self.public_game(game))
            .map(|game| game.uid.clone());
        if self.rt.profile_key != profile {
            self.rt.installs.stop_other_profile_removals(profile);
            self.rt.cloud.clear();
            self.rt.captures.clear();
            self.rt.inventory.clear();
        }
        self.rt.profile_key = profile;
        if self.region.single() != report.region.single() {
            self.shop_filter = None;
            self.studio.market_tab = 0;
            self.studio.tag = None;
            self.rt.shop_generation += 1;
        }
        self.rt.session += 1;
        self.rt.recommendations.get_mut().take();
        if !background {
            self.rt.wishlist = Default::default();
            if !same_profile || self.region != report.region {
                self.rt.claim.clear();
                self.rt.cart = Default::default();
                if matches!(self.popup, D::FreeLicense(_) | D::Cart) {
                    self.popup = D::None;
                }
            }
            self.rt.extras = Default::default();
            self.rt.community = Default::default();
            if !same_profile {
                // A refresh may re-run a pending lookup after applying this report.
                // Keep library names and typed queries with their original profile.
                self.query.clear();
                self.store_query.clear();
                self.friend_search = None;
                self.friends_filter = None;
                self.filter = None;
                self.installed = false;
                self.select_all = false;
                self.editing = false;
                self.studio.only_favorites = false;
                self.clear_store_history();
                self.studio.search_filters = Default::default();
                self.rt.reviews = Default::default();
                self.rt.article = Default::default();
                self.rt.article_source = None;
            }
            if !same_profile || self.region != report.region {
                self.rt.news.clear();
                self.rt.feed.clear();
                self.rt.feed_sources.clear();
                self.rt.feed_at = None;
            }
            self.rt.news_refresh_at.clear();
            self.rt.info.clear();
            self.rt.pending_news.clear();
            self.rt.prices.clear();
            if !same_profile || self.region != report.region {
                self.rt.product_data.clear();
                self.rt.product_reviews = Default::default();
                self.rt.product_friends = Default::default();
                self.rt.product_loading.clear();

                self.rt.epic_products.clear();
                self.rt.product_pending.clear();
                self.rt.product_prices_since = None;
            }
            self.rt.matches.clear();
            self.rt.search_cache.clear();
            self.rt.search_catalog = None;
            self.rt.results = Default::default();
            self.rt.searching = false;
            self.rt.lookup_revision += 1;
            self.rt.transfers.retain(|t| t.requested.is_none());
            self.rt.profiles.clear();
            self.rt.shop_revision += 1;
            self.rt.shop = None;
            self.rt.shop_refresh = false;
            self.rt.shop_updated = None;
            self.rt.shop_retry = None;
        }
        self.rt.loading = false;
        if same_profile && self.rt.live && self.rt.steam_public {
            // Keep the most recent presence, but honor removals and additions from Steam.
            let mut current: HashMap<_, _> = self
                .rt
                .contacts
                .iter()
                .filter(|f| f.store == Store::Steam)
                .map(|p| (p.id, p.clone()))
                .collect();
            let people = contacts
                .into_iter()
                .map(|p| current.remove(&p.id).unwrap_or(p))
                .collect();
            self.replace_contacts(Store::Steam, people);
        } else if !same_profile || !self.rt.live {
            self.rt.live = false;
            self.rt.contacts.retain(|f| f.store == Store::Epic);
            self.rt.contacts.extend(contacts);
            self.add_contact_games();
        }
        self.rt.hidden_steam = report.hidden_steam;
        self.rt.repair = report.repair;
        self.rt.drives = drives;
        self.rt.name = name;
        self.rt.avatar = if self.rt.steam.id == Some(user) {
            self.rt.steam.avatar.clone().or(avatar)
        } else {
            avatar
        };
        self.rt.user = user;
        // A manifest scan alone cannot see never-installed Steam purchases.
        if same_profile && self.rt.steam_enabled && self.rt.steam.id.is_none() {
            for game in &self.rt.steam_licenses {
                merge_license(&mut games, game.clone());
            }
        } else {
            self.rt.steam_licenses.clear();
        }
        let mut acquired = HashMap::new();
        if same_profile {
            // Keep viewed products addressable through Back after a library rescan.
            for page in self.history.iter().map(|h| h.0).chain([self.page]) {
                let P::Game(i) = page else {
                    continue;
                };
                let Some(old) = self.games.get(i) else {
                    continue;
                };
                if old.owned && old.epic_items.is_empty() {
                    if old.steam != 0 && old.store == Store::Epic {
                        if let Some(new) =
                            games.iter_mut().find(|g| g.uid == old.uid && g.steam == 0)
                        {
                            apply_metadata(new, old.steam);
                        }
                    }
                    continue;
                }
                if let Some(next) = acquired_game(old, &games) {
                    let new = &mut games[next];
                    if new.owns_epic_item(&old.epic_items) {
                        new.epic_items.clone_from(&old.epic_items);
                        if !old.epic_slug.is_empty() {
                            new.epic_slug.clone_from(&old.epic_slug);
                        }
                    }
                    if new.steam == 0 && old.steam != 0 {
                        apply_metadata(new, old.steam);
                    }
                    acquired.insert(i, next);
                } else if old.owned {
                    // This license has gone away. Never restore its old launch sources.
                    continue;
                } else if let Some(new) = games.iter_mut().find(|new| {
                    (new.uid == old.uid || (old.steam > 0 && new.steam == old.steam))
                        && new.accepts_offer(old.steam, &old.epic_items, &old.epic_slug)
                }) {
                    if !new.owned {
                        new.epic_items.clone_from(&old.epic_items);
                        new.epic_slug.clone_from(&old.epic_slug);
                    }
                } else {
                    games.push(old.clone());
                }
            }
        } else {
            self.rt.product_epic.clear();
        }
        let stored = if prefs.groups.is_empty() {
            &groups
        } else {
            &prefs.groups
        };
        let indices: HashMap<_, _> = games
            .iter()
            .enumerate()
            .map(|(i, g)| (g.uid.clone(), i))
            .collect();
        let all: Vec<_> = (0..games.len()).filter(|&i| games[i].owned).collect();
        // Automatic shelves append all remaining games in library order.
        // Reuse a dense set across shelves and keep the first saved position.
        let mut seen = vec![false; games.len()];
        let mut shelves: Vec<_> = stored
            .iter()
            .filter(|s| s.special <= 3 && !library::hidden_name(&s.name))
            .map(|s| {
                let mut items: Vec<_> = s
                    .items
                    .iter()
                    .filter_map(|u| indices.get(u).copied())
                    .filter(|&i| !std::mem::replace(&mut seen[i], true))
                    .collect();
                if s.special > 0 {
                    items.extend(all.iter().copied().filter(|&i| !seen[i]));
                }
                for &i in &items {
                    seen[i] = false;
                }
                Shelf {
                    name: s.name.clone(),
                    special: s.special,
                    folded: s.folded,
                    expansion: if s.folded { 0. } else { 1. },
                    items,
                }
            })
            .collect();
        if !shelves.iter().any(|s| s.special == 1) {
            shelves.insert(
                0,
                Shelf {
                    name: "Избранное".into(),
                    special: 1,
                    items: all.clone(),
                    folded: false,
                    expansion: 1.,
                },
            );
        }
        if !shelves.iter().any(|s| s.special == 2) {
            shelves.push(Shelf {
                name: "Все игры".into(),
                special: 2,
                items: all,
                folded: false,
                expansion: 1.,
            });
        }
        // A scan can predate a customization or reset. Keep the live map,
        // including entries for games temporarily absent from this scan.
        if same_profile {
            prefs.artwork = std::mem::take(&mut self.rt.prefs.artwork);
        }
        // Apply once to the final set, including merged licenses and store
        // cards kept for Back navigation, which can have no launch sources.
        for g in &mut games {
            crate::artwork::restore(g, &prefs);
            if g.sources.is_empty() {
                continue;
            }
            if let Some((id, _)) = self.rt.matches.get(&g.uid).and_then(Option::as_ref) {
                if *id > 0 && g.steam == 0 {
                    apply_metadata(g, *id);
                }
            }
            prefs.restore_source(g);
        }
        prefs.remap_store_choices(&mut games);
        self.studio.shelves = shelves;
        if !self.studio.shelves.iter().any(|s| s.special == 3) {
            self.studio.shelves.push(Shelf::new(
                "Установленные",
                (0..games.len()).filter(|&i| games[i].owned).collect(),
                3,
            ));
        }
        self.studio.sort_shelves();
        if !same_profile {
            self.page = LANDING.get(prefs.start_page).map_or(P::Home, |p| p.0);
        }
        self.motion = !prefs.still;
        self.tint = !prefs.neutral;
        self.region = report.region;
        self.list = prefs.list;
        self.studio.flat = prefs.flat;
        if !same_profile {
            self.rt.curation.get_mut().reset(prefs.seen.clone());
        }
        // A refresh may have started before a download finished or its
        // history was cleared. The live profile owns that newer decision.
        if same_profile {
            prefs.completed_downloads = std::mem::take(&mut self.rt.prefs.completed_downloads);
        } else {
            self.rt.transfer_msg.clear();
        }
        self.rt.prefs = prefs;
        let mut keep_motion = false;
        self.popup = D::None;
        if same_profile {
            // Game indices change with the manifest order. Resolve open views by stable UID.
            let hidden = &self.rt.hidden_steam;
            let excluded = &self.rt.prefs.hidden;
            let remap = |i: usize| {
                acquired
                    .get(&i)
                    .copied()
                    .or_else(|| indices.get(&self.games.get(i)?.uid).copied())
                    .or_else(|| {
                        let g = self.games.get(i)?;
                        (!g.owned && g.steam > 0)
                            .then(|| {
                                games.iter().position(|v| {
                                    v.steam == g.steam
                                        && v.accepts_offer(g.steam, &g.epic_items, &g.epic_slug)
                                })
                            })
                            .flatten()
                    })
                    .filter(|&next| {
                        !hidden.contains(&games[next].steam) && !excluded.contains(&games[next].uid)
                    })
            };
            let page = |p: Page| match p {
                P::Sale(store) if !self.region.includes(store) => None,
                P::Game(i) => remap(i)
                    .filter(|&j| {
                        let g = &games[j];
                        g.owned
                            || self.region.includes(Store::Steam) && g.steam > 0
                            || self.region.includes(Store::Epic)
                                && (g.store == Store::Epic
                                    || !g.epic_slug.is_empty()
                                    || !g.epic_items.is_empty()
                                    || self.rt.product_epic.contains(&g.uid))
                    })
                    .map(P::Game),
                P::Awards(i) => remap(i).filter(|&j| games[j].owned).map(P::Awards),
                P::Captures(i) => remap(i)
                    .filter(|&j| games[j].owned && games[j].steam == self.games[i].steam)
                    .map(P::Captures),
                P::Cloud(i) => remap(i)
                    .filter(|&j| games[j].owned && games[j].steam == self.rt.cloud.app())
                    .map(P::Cloud),
                P::Article
                    if hidden.contains(&self.rt.article.app)
                        || self.rt.article_source.as_ref().is_some_and(|uid| {
                            excluded.contains(uid) || self.rt.prefs.private.contains(uid)
                        }) =>
                {
                    None
                }
                P::Community(app) | P::Contribution(app)
                    if hidden.contains(&app) || app != self.rt.community.app =>
                {
                    None
                }
                P::Extras(app) if hidden.contains(&app) || app != self.rt.extras.parent => None,
                P::Reviews(app) if hidden.contains(&app) || app != self.rt.reviews.query.app => {
                    None
                }
                other => Some(other),
            };
            self.history.retain_mut(|(p, _, _)| {
                if let Some(next) = page(*p) {
                    *p = next;
                    true
                } else {
                    false
                }
            });
            self.studio.disk_item = self.studio.disk_item.and_then(remap);
            if let Some(next) = page(self.page) {
                // Preserve the current transition only if its indexed cover
                // textures still refer to the same games after the rescan.
                keep_motion = background
                    && self.studio.shown_page == Some(self.page)
                    && self.studio.flight.is_none()
                    && self.studio.article_turn.is_none()
                    && self.studio.hover.is_none_or(|h| remap(h.0) == Some(h.0))
                    && self
                        .studio
                        .tilts
                        .iter()
                        .all(|card| remap(card.tile.0) == Some(card.tile.0));
                if keep_motion {
                    self.studio.shown_page = Some(next);
                    self.studio.banner = self.studio.banner.and_then(|(i, t)| Some((remap(i)?, t)));
                }
                self.page = next;
            } else {
                self.page = P::Games;
                self.scroll = 0.;
                self.target = 0.;
            }
            if self.disk != '*' && !self.rt.drives.contains_key(&self.disk) {
                self.disk = '*';
                self.studio.disk_item = None;
            }
        } else {
            self.disk = '*';
            self.studio.home_tab = HomeTab::Recent;
            self.slide = 0;
            self.studio.disk_item = None;
            self.history.clear();
            if matches!(
                self.page,
                P::Game(_)
                    | P::Extras(_)
                    | P::Reviews(_)
                    | P::Article
                    | P::Awards(_)
                    | P::Cloud(_)
                    | P::Captures(_)
                    | P::Community(_)
                    | P::Contribution(_)
            ) {
                self.page = P::Games;
            }
            self.scroll = 0.;
            self.target = 0.;
        }
        if !keep_motion {
            self.studio.cancel_motion();
            self.studio.shown_page = None;
        }
        self.games = games;
        self.replace_activity_index(report.xbox_executables, same_profile);
        self.refresh_overlay_shortcut();
        if !matches!(self.page,P::Captures(i) if self.captures_valid(i)) {
            self.rt.captures.clear();
        }
        self.reconcile_inventory();
        self.reconcile_workshop();
        if let P::Cloud(i) = self.page {
            self.reconcile_cloud_owner(i);
        } else {
            self.rt.cloud.clear();
        }
        self.rt.installs.report_applied();
        self.sync_cm_contacts();
        self.rebuild_hidden(background);
        self.reapply_search();
        let featured = self.featured();
        self.slide = home_uid
            .filter(|_| {
                self.slide != 0
                    || !self
                        .games
                        .get(featured[0])
                        .is_some_and(|g| self.is_playing(g))
            })
            .and_then(|uid| {
                featured
                    .iter()
                    .position(|&i| self.games.get(i).is_some_and(|g| g.uid == uid))
            })
            .unwrap_or(self.slide % featured.len());
    }
    pub(super) fn merge_steam(&mut self, game: Game) {
        let (i, was_owned) = merge_license(&mut self.games, game);
        let g = &mut self.games[i];
        crate::artwork::restore(g, &self.rt.prefs);
        if !was_owned {
            g.favorite = self
                .rt
                .prefs
                .favorites
                .as_ref()
                .is_some_and(|v| v.contains(&g.uid));
            for shelf in &mut self.studio.shelves {
                let saved = self
                    .rt
                    .prefs
                    .groups
                    .iter()
                    .find(|s| s.name == shelf.name && s.special == shelf.special);
                let belongs = saved.is_some_and(|s| s.items.contains(&g.uid));
                if (shelf.special > 0 || belongs) && !shelf.items.contains(&i) {
                    shelf.items.push(i);
                }
            }
        }
        g.last = library::age(g.stamp);
        if self.rt.prefs.preferred.contains_key(&g.uid) {
            self.rt.prefs.restore_source(g);
        }
    }

    pub(super) fn replace_contacts(&mut self, store: Store, contacts: Vec<Contact>) {
        if store == Store::Epic {
            self.rt.messenger.retain_epic_friends(&contacts);
        }
        // Indices may shift when the other platform refreshes while a profile is open.
        let key = |popup| {
            if let D::Friend(i) = popup {
                self.rt.contacts.get(i).map(|p| (p.store, p.id))
            } else {
                None
            }
        };
        let open = key(self.popup);
        let visible = key(self.studio.shown_popup);
        let mut contacts = contacts;
        if store == Store::Epic && !contacts.is_empty() {
            // Both the order and display names can change on each poll.
            // Account changes clear this store before publishing the new roster.
            let mut previous: HashMap<_, _> = self
                .rt
                .contacts
                .iter_mut()
                .filter(|p| p.store == store && p.id != 0)
                .map(|p| (p.id, p))
                .collect();
            for p in &mut contacts {
                if let Some(prev) = previous.remove(&p.id) {
                    prev.remember_game();
                    p.played = std::mem::take(&mut prev.played);
                    p.last_played = std::mem::take(&mut prev.last_played);
                }
                p.remember_game();
            }
        }
        self.rt.contacts.retain(|p| p.store != store);
        self.rt.contacts.extend(contacts);
        let resolve = |key| {
            self.rt
                .contacts
                .iter()
                .position(|p| (p.store, p.id) == key)
                .map(D::Friend)
                .unwrap_or(D::None)
        };
        if let Some(key) = open {
            self.popup = resolve(key);
        }
        if let Some(key) = visible {
            self.studio.shown_popup = resolve(key);
        }
    }

    pub(super) fn add_contact_games(&mut self) {
        self.rt.friend_titles.fill(&mut self.rt.contacts);
        for f in &self.rt.contacts {
            if f.availability == Availability::Private
                || !f.playing()
                || f.app == 0
                || f.game.trim().is_empty()
                || self.blocked(f.app, &f.game)
            {
                continue;
            }
            let before = self.games.len();
            let i = library::index(
                &mut self.games,
                f.app,
                &f.game,
                Store::Steam,
                format!("store:steam:{}", f.app),
            );
            if self.games[i].key == "custom" {
                self.games[i].key = art::register(format!("steam-{}", f.app), Default::default());
            }
            if i == before {
                crate::artwork::restore(&mut self.games[i], &self.rt.prefs);
            }
        }
    }
    fn refresh_steam_licenses(&mut self, cx: &mut Cx) {
        self.rt.refresh_linked(false);
        self.rt.last_licenses = Some(Instant::now());
        if self.rt.steam.id.is_some() {
            return;
        }
        if self.rt.steam_enabled {
            let session = self.rt.social_generation;
            let user = self.rt.user;
            // Keep the first render independent of the Web API and append new rows
            // without invalidating any selected game or a running game timer.
            let job = cx.background_executor().spawn(async move {
                let mut online = Report {
                    games: library::catalog(),
                    user,
                    ..Default::default()
                };
                network::owned(&mut online);
                online
                    .games
                    .into_iter()
                    .filter(|g| g.owned)
                    .collect::<Vec<_>>()
            });
            cx.spawn(async move |weak, cx| {
                let games = job.await;
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.social_generation != session
                        || app.rt.user != user
                        || games.is_empty()
                    {
                        return;
                    }
                    for game in &games {
                        app.merge_steam(game.clone());
                    }
                    app.rt.prefs.remap_store_choices(&mut app.games);
                    app.rt.steam_licenses = games;
                    app.rt.shop_index.take();
                    app.rt.spotlight_ids.take();
                    app.rt.recommendations.get_mut().take();
                    app.rebuild_hidden(true);
                    app.update_page(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }
    fn refresh_friends(&mut self, cx: &mut Cx) {
        self.sync_epic_notifications(cx);
        if let Some(rx) = self.rt.steam_queue.take() {
            rx.close();
        }
        if self.rt.steam.id == Some(self.rt.user) {
            self.rt.social_generation += 1;
            self.rt.steam_enabled = false;
            self.rt.steam_busy = false;
            self.sync_cm_contacts();
            self.resolve_friend_titles(cx);
            self.preload_chats(cx);
            return;
        }
        self.rt.steam_enabled = native::steam_api_ready() && self.rt.user != 0;
        let api = self.rt.steam_enabled;
        let user = self.rt.user;
        self.rt.social_generation = self.rt.social_generation.wrapping_add(1);
        let session = self.rt.social_generation;
        if user == 0 || (!api && !self.rt.contacts.iter().any(|p| p.store == Store::Steam)) {
            self.rt.steam_busy = false;
            return;
        }
        self.rt.steam_busy = true;
        self.refresh_steam_licenses(cx);
        let mut history = true;
        cx.spawn(async move |weak, cx| loop {
            let Ok(Some(mut known)) = weak.update(cx, |app, _| {
                (app.rt.social_generation == session).then(|| {
                    app.rt
                        .contacts
                        .iter()
                        .filter(|f| f.store == Store::Steam)
                        .cloned()
                        .collect::<Vec<_>>()
                })
            }) else {
                break;
            };
            let fresh = if api {
                cx.background_executor()
                    .spawn(async move { network::friends(user) })
                    .await
            } else {
                None
            };
            let public = fresh.is_none();
            if let Some(mut people) = fresh {
                let cache: HashMap<_, _> = known.iter().map(|f| (f.id, f)).collect();
                for f in &mut people {
                    if let Some(previous) = cache.get(&f.id) {
                        if f.availability != Availability::Private {
                            f.played = previous.played.clone();
                            f.last_played = previous.last_played.clone();
                            f.remember_game();
                        }
                        if f.photo_url == previous.photo_url || f.photo_url.is_empty() {
                            f.avatar = previous.avatar.clone();
                        }
                        if f.photo_url.is_empty() {
                            f.photo_url = previous.photo_url.clone();
                        }
                    }
                }
                for p in &mut people {
                    p.remember_game();
                }
                known = people.clone();
                if !matches!(
                    weak.update(cx, |app, cx| {
                        if app.rt.social_generation != session {
                            return false;
                        }
                        app.rt.steam_public = false;
                        app.rt.live = true;
                        app.rt.steam_busy = false;
                        app.replace_contacts(Store::Steam, people);
                        app.add_contact_games();
                        app.resolve_friend_titles(cx);
                        cx.notify();
                        true
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
            if !public && !history {
                known.retain(|p| p.avatar.is_empty() && !p.photo_url.is_empty());
            }
            let stream = network::contact_updates(known, public, history && !public);
            if !public {
                history = false;
            }
            if !matches!(
                weak.update(cx, |app, _| {
                    if app.rt.social_generation != session {
                        return false;
                    }
                    app.rt.steam_queue = Some(stream.clone());
                    true
                }),
                Ok(true)
            ) {
                return;
            }
            while let Ok(first) = stream.recv().await {
                if !matches!(
                    weak.update(cx, |app, cx| {
                        if app.rt.social_generation != session {
                            return false;
                        }
                        let mut next = Some(first);
                        while let Some(updated) = next {
                            if let Some(row) = app
                                .rt
                                .contacts
                                .iter_mut()
                                .find(|p| p.store == Store::Steam && p.id == updated.id)
                            {
                                *row = updated;
                            }
                            next = stream.try_recv().ok();
                        }
                        app.add_contact_games();
                        if public {
                            app.rt.steam_public = true;
                            app.rt.live = app.rt.contacts.iter().any(|p| {
                                p.store == Store::Steam
                                    && !matches!(
                                        p.availability,
                                        Availability::Unknown | Availability::Private
                                    )
                            });
                        }
                        app.resolve_friend_titles(cx);
                        cx.notify();
                        true
                    }),
                    Ok(true)
                ) {
                    return;
                }
            }
            if !matches!(
                weak.update(cx, |app, cx| {
                    if app.rt.social_generation != session {
                        return false;
                    }
                    app.rt.steam_busy = false;
                    cx.notify();
                    true
                }),
                Ok(true)
            ) {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_secs(if public { 180 } else { 90 }))
                .await;
        })
        .detach();
    }
    pub(crate) fn reset_epic_contacts(&mut self) {
        self.rt.wishlist.detach_epic();
        self.rt.epic_presence_epoch = self.rt.epic_presence_epoch.wrapping_add(1);
        self.rt.epic_requests.take();
        self.rt.epic_live = false;
        self.rt.epic_busy = false;
        self.rt.epic_error = None;
        self.rt.messenger.reset(Store::Epic);
        self.replace_contacts(Store::Epic, vec![]);
    }

    pub fn connect_epic(&mut self, cx: &mut Cx) {
        self.start_epic(epic_social::SignIn::Portal, cx);
    }

    pub(crate) fn epic_fallback_allowed(&self, generation: u64) -> bool {
        let account = &self.rt.egs;
        account.generation == generation
            && account.id.is_empty()
            && account.session.is_none()
            && !account.waiting
            && !account.busy
    }

    fn current_epic_presence(&self, generation: u64, epoch: u64) -> bool {
        self.rt.epic_presence_epoch == epoch && self.epic_fallback_allowed(generation)
    }

    fn start_epic(&mut self, mode: epic_social::SignIn, cx: &mut Cx) {
        use epic_social::SignIn;
        if self.demo
            || self.rt.epic_busy
            || self.rt.epic_live
            || !self.epic_fallback_allowed(self.rt.egs.generation)
        {
            return;
        }
        let generation = self.rt.egs.generation;
        self.rt.epic_enabled = epic_social::ready();
        if !self.rt.epic_enabled {
            if mode == SignIn::Portal {
                self.notice(
                    "Подключите Epic Games в разделе «Кто играет?», чтобы загрузить список друзей.",
                );
            }
            return;
        }
        self.rt.epic_busy = true;
        self.rt.epic_error = None;
        if let Some(requests) = &self.rt.epic_requests {
            if requests.send(mode).is_ok() {
                return;
            }
        }
        let (requests, modes) = std::sync::mpsc::channel();
        let (tx, rx) = async_channel::unbounded();
        let _ = requests.send(mode);
        self.rt.epic_presence_epoch = self.rt.epic_presence_epoch.wrapping_add(1);
        let epoch = self.rt.epic_presence_epoch;
        self.rt.epic_requests = Some(requests);
        std::thread::spawn(move || epic_social::run(tx, modes));
        cx.spawn(async move |weak, cx| loop {
            let result = match rx.recv().await {
                Ok(result) => result,
                Err(_) => {
                    let _ = weak.update(cx, |app, cx| {
                        if !app.current_epic_presence(generation, epoch) {
                            return;
                        }
                        for p in app
                            .rt
                            .contacts
                            .iter_mut()
                            .filter(|p| p.store == Store::Epic)
                        {
                            p.clear_presence();
                        }
                        app.rt.epic_requests = None;
                        app.rt.epic_busy = false;
                        app.rt.epic_live = false;
                        cx.notify();
                    });
                    break;
                }
            };
            if weak
                .update(cx, |app, cx| {
                    if !app.current_epic_presence(generation, epoch) {
                        return;
                    }
                    app.rt.epic_busy = false;
                    match result {
                        Err(message) => {
                            app.rt.epic_live = false;
                            for p in app
                                .rt
                                .contacts
                                .iter_mut()
                                .filter(|p| p.store == Store::Epic)
                            {
                                p.clear_presence();
                            }
                            app.rt.epic_error = Some(message);
                        }
                        Ok(contacts) => {
                            app.rt.epic_live = true;
                            app.rt.epic_error = None;
                            app.replace_contacts(Store::Epic, contacts);
                        }
                    }
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
    }
    pub fn save(&mut self) {
        self.try_save_prefs();
    }
    pub(crate) fn try_save_prefs(&mut self) -> bool {
        if self.demo || self.rt.loading {
            return self.demo;
        }
        self.rt.shop_index.take();
        self.rt.revision += 1;
        let p = &mut self.rt.prefs;

        p.list = self.list;
        p.flat = self.studio.flat;
        p.still = !self.motion;
        p.neutral = !self.tint;
        p.groups = self
            .studio
            .shelves
            .iter()
            .map(|s| SavedShelf {
                name: s.name.clone(),
                items: s.items.iter().map(|i| self.games[*i].uid.clone()).collect(),
                special: s.special,
                folded: s.folded,
            })
            .collect();
        p.favorites = Some(
            self.games
                .iter()
                .filter(|g| g.favorite)
                .map(|g| g.uid.clone())
                .collect(),
        );
        if p.save(self.rt.profile_key).is_err() {
            self.notice("Не удалось сохранить библиотеку в LocalAppData. Проверьте доступ к папке DashLauncher.");
            return false;
        }
        true
    }
    // A profile may keep its Steam ID while switching the active Epic account.
    // In-flight pages and cached recommendations belong to both sessions.
    fn shop_audience(&self) -> ShopAudience {
        let steam = &self.rt.steam;
        let epic = &self.rt.egs;
        ShopAudience {
            steam: steam
                .id
                .filter(|_| self.region.includes(Store::Steam) && steam.discovery.is_some())
                .map(|id| (id, steam.generation)),
            epic: epic
                .library
                .as_ref()
                .filter(|lib| {
                    self.region.includes(Store::Epic)
                        && epic.session.is_some()
                        && !epic.id.is_empty()
                        && epic.id == lib.id
                })
                .map(|lib| (library::epic_profile_key(&lib.id), epic.generation)),
        }
    }

    pub(super) fn sync_shop_audience(&mut self) {
        let audience = self.shop_audience();
        if self.rt.shop_audience == audience {
            return;
        }
        self.rt.shop_audience = audience;
        self.rt.product_friends = Default::default();
        self.rt.spotlight_reasons.clear();
        self.rt.shop_generation += 1;
        self.rt.shop_revision += 1;
        self.rt.shop = None;
        self.rt.shop_refresh = false;
        self.rt.shop_updated = None;
        self.rt.shop_retry = None;
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
        self.studio.spotlight = 0;
    }

    fn discovery_request(&self, audience: ShopAudience) -> network::DiscoveryRequest {
        let steam = audience.steam.and_then(|(owner, _)| {
            self.rt
                .steam
                .discovery
                .clone()
                .map(|session| (owner, session))
        });
        let mut epic = Vec::new();
        if let Some(library) = self
            .rt
            .egs
            .library
            .as_ref()
            .filter(|_| audience.epic.is_some())
        {
            let eligible: HashMap<_, _> = self
                .games
                .iter()
                .filter(|g| self.public_game(g))
                .flat_map(|g| g.epic_licenses().map(move |item| (item, g)))
                .collect();
            for entry in &library.games {
                let Some(item) = model::epic_item(&entry.app) else {
                    continue;
                };
                let Some(game) = eligible.get(item) else {
                    continue;
                };
                epic.push(crate::epic_recommendations::Seed {
                    item: item.into(),
                    title: game.title.clone(),
                    developer: entry.developer.clone(),
                    weight: Self::interest_weight(game),
                });
            }
        }
        network::DiscoveryRequest { steam, epic }
    }

    pub(super) fn interest_weight(game: &Game) -> i32 {
        1 + (game.time as f32 / 60.).sqrt().min(20.) as i32 + if game.favorite { 8 } else { 0 }
    }

    fn shop_ticket(&self) -> ShopTicket {
        ShopTicket {
            audience: self.shop_audience(),
            profile: self.rt.profile_key,
            region: self.region,
            generation: self.rt.shop_generation,
        }
    }

    fn finish_shop_refresh(&mut self, ticket: ShopTicket, complete: bool) -> bool {
        if !self.rt.shop_refresh || ticket != self.shop_ticket() {
            return false;
        }
        self.rt.shop_refresh = false;
        // A provider can finish after a discount ends or leave the previous
        // snapshot in place. In both cases retire the expired offer first.
        self.expire_shop_offers();
        let now = Instant::now();
        if complete {
            self.rt.shop_updated = Some(now);
            self.rt.shop_retry = None;
            self.refresh_wish_prices();
        } else {
            // A closed channel alone does not mean we received the final catalog.
            self.rt.shop_retry = Some(now + Duration::from_secs(60));
        }
        true
    }

    fn shop_profile_ready(&self) -> bool {
        self.rt.session == 0 || self.rt.selected_profile_key() == self.rt.profile_key
    }

    fn shop_expired(&self) -> bool {
        if !self.shop_profile_ready() {
            return false;
        }
        if self.rt.shop_audience != self.shop_audience() {
            return true;
        }
        if self.rt.shop_refresh {
            return false;
        }
        if let Some(retry) = self.rt.shop_retry {
            return Instant::now() >= retry;
        }
        self.rt.shop.as_ref().is_some_and(|s| {
            s.offers_changed || s.next_offer_change.is_some_and(|end| end <= now())
        }) || (self.rt.session != 0 && self.rt.shop.is_none())
            || self
                .rt
                .shop_updated
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(7200))
    }

    fn shop_page(&self) -> bool {
        (self.rt.couch.active
            && (self.rt.couch.tab == crate::couch::Tab::Store || self.rt.couch.store_preview()))
            || matches!(self.page, P::Home | P::Shop | P::Sale(_) | P::Wishlist)
            || matches!(self.page, P::Game(i) if self.on_store_product(i))
            || matches!(self.popup, D::Prices(_))
    }
    fn library_news_requests(&mut self) -> Option<NewsRequests> {
        // An offline start or a still-loading account should not suppress the
        // library feed for the full lifetime of a successful response.
        let ttl = if self.rt.feed.is_empty() { 60 } else { 7200 };
        let fresh = self.rt.feed_at.is_some_and(|t| t.elapsed().as_secs() < ttl);
        if self.rt.prefs.hide_library_news || fresh && !self.rt.feed_dirty {
            return None;
        }
        self.rt.feed_dirty = false;
        let mut games = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.public_game(g) && g.store != Store::Local)
            .collect::<Vec<_>>();
        games.sort_by_key(|(_, g)| std::cmp::Reverse((g.installed(), g.time)));
        let mut sources = HashMap::new();
        let mut steam = Vec::new();
        let mut epic = Vec::new();
        for (i, g) in games {
            let id = if steam.len() < 32 {
                self.stores(i).0
            } else {
                0
            };
            if id != 0 {
                steam.push((g.uid.clone(), id));
            }
            let name = (g.store == Store::Epic || g.available(Some(Store::Epic), false))
                .then(|| model::normalize(&g.title));
            if let Some(title) = &name {
                epic.push((g.uid.clone(), title.clone()));
            }
            if id != 0 || name.is_some() {
                sources.insert(g.uid.clone(), (id, name));
            }
        }
        // A report may arrive after the initial library render. Compare the
        // actual requests so a rescan of the same games doesn't restart them.
        if fresh && sources == self.rt.feed_sources {
            return None;
        }
        self.rt.feed.retain(|uid, _| sources.contains_key(uid));
        self.rt.feed_sources = sources;
        if self.rt.feed_sources.is_empty() {
            self.rt.feed_at = None;
            return None;
        }
        Some(NewsRequests { steam, epic })
    }

    fn refresh_library_news(&mut self, cx: &mut Cx) {
        let Some(NewsRequests { steam, epic }) = self.library_news_requests() else {
            return;
        };
        let started = Instant::now();
        self.rt.feed_at = Some(started);
        let user = self.rt.profile_key;
        let (tx, rx) = async_channel::unbounded();
        if !epic.is_empty() {
            let tx = tx.clone();
            cx.background_executor()
                .spawn(async move {
                    for article in network::epic_news() {
                        let name = model::normalize(&article.title);
                        if let Some((uid, _)) = epic
                            .iter()
                            .filter(|(_, k)| k.len() >= 4 && name.contains(k))
                            .max_by_key(|(_, k)| k.len())
                        {
                            let _ = tx.send_blocking((uid.clone(), article));
                        }
                    }
                })
                .detach();
        }
        for lane in 0..steam.len().min(3) {
            let jobs = steam
                .iter()
                .skip(lane)
                .step_by(3)
                .cloned()
                .collect::<Vec<_>>();
            let tx = tx.clone();
            cx.background_executor()
                .spawn(async move {
                    for (uid, id) in jobs {
                        if tx.is_closed() {
                            break;
                        }
                        network::latest_news(id, |article| {
                            let _ = tx.send_blocking((uid.clone(), article));
                        });
                    }
                })
                .detach();
        }
        drop(tx);
        cx.spawn(async move |weak, cx| {
            while let Ok((uid, article)) = rx.recv().await {
                if weak
                    .update(cx, |app, cx| {
                        if app.rt.profile_key != user || app.rt.feed_at != Some(started) {
                            return false;
                        }
                        if app.rt.feed.get(&uid).is_none_or(|s| article.improves(s)) {
                            app.rt.feed.insert(uid, article);
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                    == false
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn begin_counterpart(&mut self, i: usize) -> std::sync::Arc<CounterpartRequest> {
        let g = &self.games[i];
        let request = std::sync::Arc::new(CounterpartRequest {
            uid: g.uid.clone(),
            title: g.title.clone(),
            steam: g.steam,
            slug: g.epic_slug.clone(),
            items: g.epic_items.clone(),
            region: self.region,
            profile: self.rt.profile_key,
        });
        self.rt.matches.insert(g.uid.clone(), None);
        self.rt
            .counterpart_requests
            .insert(g.uid.clone(), request.clone());
        request
    }

    fn finish_counterpart(
        &mut self,
        request: &std::sync::Arc<CounterpartRequest>,
        mut pair: (u32, String),
    ) -> bool {
        let uid = &request.uid;
        // A profile or market switch can create a new pending lookup for
        // the same UID. An exact search click can also resolve it first.
        if !self
            .rt
            .counterpart_requests
            .get(uid)
            .is_some_and(|active| std::sync::Arc::ptr_eq(active, request))
        {
            return false;
        }
        self.rt.counterpart_requests.remove(uid);
        if !matches!(self.rt.matches.get(uid), Some(None)) {
            return false;
        }
        self.rt.matches.remove(uid);
        if self.rt.profile_key != request.profile || self.region != request.region {
            return false;
        }
        let Some(game) = self.games.iter_mut().find(|g| g.uid == *uid) else {
            return false;
        };
        if game.title != request.title
            || game.steam != request.steam
            || game.epic_slug != request.slug
            || game.epic_items != request.items
            || self.rt.prefs.private.contains(uid)
        {
            // Release the pending state so the current product can be checked.
            return true;
        }
        if !request.slug.is_empty()
            && !pair.1.is_empty()
            && !request
                .slug
                .trim_end_matches("/home")
                .eq_ignore_ascii_case(pair.1.trim_end_matches("/home"))
        {
            // The title lookup found another edition. Keep the known route
            // and never borrow that edition's Steam artwork or offer.
            pair = (request.steam, request.slug.clone());
        }
        if pair.0 != 0 && game.steam == 0 {
            apply_metadata(game, pair.0);
            self.rt.feed_dirty = true;
        }
        self.rt.matches.insert(uid.clone(), Some(pair));
        true
    }

    pub fn update_page(&mut self, cx: &mut Cx) {
        if self.demo || self.rt.loading || self.needs_welcome() {
            return;
        }
        if !self.couch_trailer_current()
            && !matches!(self.page,P::Game(i) if self.on_store_product(i))
        {
            self.control_video(crate::video::Control::Stop, cx);
        }
        self.sync_shop_audience();
        let refresh_started = Instant::now();
        let refresh_shop = self.shop_profile_ready()
            && (matches!(self.page, P::Shop | P::Sale(_))
                || (self.shop_page() && self.rt.session > 0 && self.rt.shop.is_some())
                || (!cfg!(test) && self.rt.session > 0 && self.rt.shop.is_none()))
            && (self
                .rt
                .shop
                .as_ref()
                .is_none_or(|s| s.region != self.region)
                || self.shop_expired());
        self.refresh_profile(cx);
        if !refresh_shop || self.rt.shop.is_none() {
            self.refresh_product(cx);
        }
        self.refresh_wishlist(cx);
        self.refresh_achievements(cx);
        if matches!(self.page, P::Games | P::Home)
            || (self.rt.couch.active && self.rt.couch.hub_preview())
        {
            self.refresh_library_news(cx);
        }
        if let D::Friend(i) = self.popup {
            if let Some(id) = self
                .rt
                .contacts
                .get(i)
                .filter(|p| p.store == Store::Steam)
                .map(|p| p.id)
            {
                if let std::collections::hash_map::Entry::Vacant(slot) = self.rt.profiles.entry(id)
                {
                    slot.insert(None);
                    let job = cx
                        .background_executor()
                        .spawn(async move { network::public_profile(id) });
                    cx.spawn(async move |weak, cx| {
                        let profile = job.await;
                        let _ = weak.update(cx, |app, cx| {
                            if let Some(slot) = app.rt.profiles.get_mut(&id) {
                                *slot = Some(profile);
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            }
        }
        let selected = match (self.popup, self.page) {
            (D::Prices(i), _) | (_, P::Game(i)) => Some(i),
            _ => None,
        };
        if let Some(i) = selected {
            let g = &self.games[i];
            if !self.rt.matches.contains_key(&g.uid) && self.needs_counterpart(g) {
                let request = self.begin_counterpart(i);
                let job = cx.background_executor().spawn(async move {
                    let pair =
                        library::search::counterpart(&request.title, request.steam, request.region);
                    (request, pair)
                });
                cx.spawn(async move |weak, cx| {
                    let (request, pair) = job.await;
                    let _ = weak.update(cx, |app, cx| {
                        if !app.finish_counterpart(&request, pair) {
                            return;
                        }
                        if matches!(app.popup, D::Prices(_)) || matches!(app.page, P::Game(_)) {
                            app.update_page(cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        if refresh_shop {
            let region = self.region;
            // Drop old prices when the store is refreshed. Search and checkout
            // should never keep a previous sale price for the rest of the session.
            self.rt.prices.clear();
            self.rt.catalog_end = false;
            self.rt.catalog_failed = false;
            self.rt.catalog_offset = 0;
            self.rt.shop_generation += 1;
            let ticket = self.shop_ticket();
            self.rt.shop_refresh = true;
            if self.rt.shop.as_ref().is_none_or(|s| s.region != region) {
                self.rt.shop_index.take();
                self.rt.spotlight_ids.take();
                self.rt.shop_revision += 1;
                self.rt.shop = Some(network::Storefront {
                    region,
                    ..Default::default()
                });
            }
            let mut interests: Vec<_> = self
                .games
                .iter()
                .filter(|g| self.public_game(g) && g.steam != 0 && (g.time > 0 || g.favorite))
                .map(|g| (g.steam, Self::interest_weight(g)))
                .collect();
            interests.sort_by_key(|row| std::cmp::Reverse(row.1));
            interests.truncate(8);
            let local_tastes = self
                .games
                .iter()
                .filter(|g| self.public_game(g) && (g.time > 0 || g.favorite))
                .map(|g| (crate::model::normalize(&g.title), Self::interest_weight(g)))
                .collect();
            if !self.demo && !cfg!(test) && !self.rt.rates.fresh() {
                cx.spawn(async move |weak, cx| {
                    let rates = cx
                        .background_executor()
                        .spawn(async { crate::product::Rates::load() })
                        .await;
                    if let Some(rates) = rates {
                        let _ = weak.update(cx, |app, cx| {
                            app.rt.rates = rates;
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            let (tx, rx) = async_channel::unbounded();
            let discovery = self.discovery_request(ticket.audience);
            let session = discovery.steam.as_ref().map(|p| p.1.clone());
            std::thread::spawn(move || {
                let late_sale =
                    network::store_stream(region, &interests, &local_tastes, discovery, |data| {
                        let _ = tx.send_blocking(Some(data));
                    });
                if late_sale {
                    // The slow seasonal header only changes a label. Replacing
                    // the catalog would undo pagination and move the selection.
                    let _ = tx.send_blocking(None);
                }
            });
            cx.spawn(async move |weak, cx| {
                let mut complete = false;
                while let Ok(update) = rx.recv().await {
                    let Some(data) = update else {
                        let _ = weak.update(cx, |app, cx| {
                            if complete
                                && app.rt.shop_refresh
                                && app.shop_ticket() == ticket
                                && app.shop_profile_ready()
                            {
                                if let Some(page) = app
                                    .rt
                                    .shop
                                    .as_mut()
                                    .filter(|p| p.complete && p.region == ticket.region)
                                {
                                    page.seasonal = true;
                                    cx.notify();
                                }
                            }
                        });
                        break;
                    };
                    if data.region != ticket.region {
                        continue;
                    }
                    // Both providers can fail while the worker still reaches the final send.
                    complete |= data.complete && Runtime::shop_has_all_sources(&data);
                    if !matches!(
                        weak.update(cx, |app, cx| {
                            if !app.rt.shop_refresh
                                || app.shop_ticket() != ticket
                                || !app.shop_profile_ready()
                            {
                                if app.rt.shop_generation == ticket.generation {
                                    app.rt.shop_refresh = false;
                                    app.rt.shop_retry = Some(Instant::now());
                                }
                                return false;
                            }
                            if session.as_ref().is_some_and(|s| {
                                app.rt
                                    .steam
                                    .discovery
                                    .as_ref()
                                    .is_none_or(|current| !s.same_session(current))
                            }) {
                                app.finish_shop_refresh(ticket, false);
                                return false;
                            }
                            if app.rt.accept_shop_snapshot(&data) {
                                app.rt.shop_index.take();
                                app.rt.spotlight_ids.take();
                                if data.complete || Runtime::shop_has_games(&data) {
                                    for row in data
                                        .listings()
                                        .filter(|r| app.rt.blocked_apps.contains(&r.id))
                                    {
                                        app.rt
                                            .blocked_names
                                            .insert(model::recommendation_key(&row.name));
                                    }
                                    app.hide_epic_aliases(&data);
                                    app.prepare_spotlights(&data);
                                }
                                app.rt.shop_revision += 1;
                                let confirmed =
                                    data.complete && Runtime::shop_has_all_sources(&data);
                                app.rt.shop = Some(data);
                                // The seasonal header can arrive several seconds later.
                                // Invalidate quotes before shelves are built for this revision.
                                if confirmed {
                                    app.rt.invalidate_shop_quotes(refresh_started);
                                }
                                cx.notify();
                            }
                            true
                        }),
                        Ok(true)
                    ) {
                        return;
                    }
                }
                let _ = weak.update(cx, |app, cx| {
                    let complete = complete
                        && app.shop_profile_ready()
                        && session.as_ref().is_none_or(|s| {
                            app.rt
                                .steam
                                .discovery
                                .as_ref()
                                .is_some_and(|current| s.same_session(current))
                        });
                    if app.finish_shop_refresh(ticket, complete) {
                        if complete && (app.page == P::Wishlist || app.couch_wishes_visible()) {
                            app.refresh_wishlist(cx);
                        }
                        app.refresh_product(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if let Some(i) = selected.filter(|&i| {
            let id = self.stores(i).0;
            id != 0
                && (!self.games[i].owned || matches!(self.popup, D::Prices(_)))
                && self
                    .rt
                    .product_data
                    .get(&id)
                    .is_none_or(|d| !d.has_steam_quote())
        }) {
            let key = (self.stores(i).0, self.region);
            let ticket = self.shop_ticket();
            if let std::collections::hash_map::Entry::Vacant(slot) = self.rt.prices.entry(key) {
                slot.insert(None);
                let job = cx
                    .background_executor()
                    .spawn(async move { network::price(key.0, key.1) });
                cx.spawn(async move |weak, cx| {
                    let Some(result) = job.await else { return };
                    let _ = weak.update(cx, |app, cx| {
                        if app.shop_ticket() == ticket
                            && app
                                .rt
                                .product_data
                                .get(&key.0)
                                .is_none_or(|d| !d.has_steam_quote())
                            && crate::product::paid_label(&result)
                        {
                            app.rt.prices.insert(key, Some(result));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        let source = match self.page {
            P::Game(i) => Some(i),
            P::Community(id) => self.community_game(id),
            _ => None,
        };
        if let Some(i) = source {
            let id = self.stores(i).0;
            if id == 0
                || self
                    .rt
                    .news_refresh_at
                    .get(&id)
                    .is_some_and(|t| *t > Instant::now())
            {
                return;
            }
            if !self.rt.pending_news.insert(id) {
                return;
            }
            let profile = self.rt.profile_key;
            let region = self.region;
            let uid = self.games[i].uid.clone();
            let info = cx
                .background_executor()
                .spawn(async move { network::game_info(id, region) });
            cx.spawn(async move |weak, cx| {
                let info = info.await;
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.profile_key != profile || app.region != region {
                        return;
                    }
                    app.rt.info.insert(id, info);
                    cx.notify();
                });
            })
            .detach();
            self.load_award_icons(i, cx);
            let job = cx
                .background_executor()
                .spawn(async move { network::game_news(id, region.steam()) });
            cx.spawn(async move |weak, cx| {
                let mut data = job.await;
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.profile_key != profile || app.region != region {
                        return;
                    }
                    app.rt.pending_news.remove(&id);
                    let ttl = if data.is_empty() {
                        60
                    } else if data.iter().any(|s| s.image.is_none()) {
                        300
                    } else {
                        7200
                    };
                    app.rt
                        .news_refresh_at
                        .insert(id, Instant::now() + Duration::from_secs(ttl));
                    if let Some(previous) = app.rt.news.get(&id) {
                        for item in data.iter_mut().filter(|s| s.image.is_none()) {
                            if let Some(old) = previous.iter().find(|s| s.same_post(item)) {
                                item.image = old.image.clone();
                            }
                        }
                    }
                    if let Some(old) = app.rt.feed.get_mut(&uid) {
                        if let Some(latest) = data.first().filter(|s| s.improves(old)) {
                            *old = latest.clone();
                        }
                    }
                    if !data.is_empty() || !app.rt.news.contains_key(&id) {
                        app.rt.news.insert(id, data);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
    pub fn pick(&mut self, cx: &mut Cx) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Выбрать игру (.exe)".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(mut paths))) = picker.await else {
                return;
            };
            let Some(path) = paths.pop() else { return };
            let _ = weak.update(cx, |app, cx| {
                if app.popup != D::Add {
                    return;
                }
                if !valid_file(&path) {
                    app.rt.error = "Выберите существующий файл .exe".into();
                } else {
                    if app.input.is_empty() {
                        app.input = path
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .chars()
                            .take(64)
                            .collect();
                    }
                    app.rt.picked = Some(path);
                    app.rt.error.clear();
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub fn add_local(&mut self, cx: &mut Cx) {
        let Some(file) = self.rt.picked.clone() else {
            self.pick(cx);
            return;
        };
        if !valid_file(&file) || self.input.trim().is_empty() {
            return;
        }
        let title = self.input.trim().to_owned();
        if let Some(id) = self.games.iter().position(|g| {
            g.sources
                .iter()
                .any(|s| s.target == Target::File(file.clone()))
        }) {
            self.goto(P::Game(id));
            return;
        }
        self.rt
            .prefs
            .ignored_installs
            .retain(|t| !matches!(t,Target::File(path) if path==&file));
        self.rt.prefs.shortcuts.push((title.clone(), file.clone()));
        let id = library::add_file(&mut self.games, &title, file);
        crate::artwork::restore(&mut self.games[id], &self.rt.prefs);
        if !self.studio.skip_art && self.games[id].steam == 0 && !title.contains(['\\', '/', ':']) {
            self.rt.prefs.lookup_art.insert(self.games[id].uid.clone());
        }
        for s in &mut self.studio.shelves {
            if s.special != 0 && !s.items.contains(&id) {
                s.items.push(id)
            }
        }
        let disk = self.games[id].drive;
        if let Some(size) = native::capacity(disk) {
            self.rt.drives.insert(disk, size);
        }
        self.goto(P::Game(id));
        self.save();
    }
    // Both desktop and Big Picture can keep a menu alive across a library refresh.
    // In particular, changing the primary copy reorders sources in place.
    fn install_folder_key(&self, i: usize, slot: usize) -> Option<u64> {
        let key = self.game_copy_key(i, slot)?;
        crate::install::is_local_folder(&self.games[i].sources[slot].dir).then_some(key)
    }

    pub(crate) fn game_copy_key(&self, i: usize, slot: usize) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let game = self.games.get(i).filter(|game| self.visible(game))?;
        let source = game.sources.get(slot)?;
        let mut h = DefaultHasher::new();
        (
            self.rt.profile_key,
            self.rt.preferred_owner(&source.target),
            &game.uid,
            &source.target,
            &source.dir,
        )
            .hash(&mut h);
        Some(h.finish())
    }

    pub(crate) fn install_folder_action(&self, i: usize, slot: usize) -> Option<A> {
        let key = self.install_folder_key(i, slot)?;
        Some(A::Ui(Cmd::Game(i, GameAction::Files(slot, key))))
    }

    pub fn game_action(&mut self, i: usize, action: GameAction, cx: &mut Cx) {
        use GameAction::*;
        let Some(g) = self.games.get(i) else {
            return;
        };
        let uid = g.uid.clone();
        let store = g.store;
        self.popup = D::None;
        match action {
            Launch => {
                if self.demo {
                    self.act(A::Run(i), cx)
                } else if self.rt.couch.active {
                    self.execute(i, cx)
                } else {
                    self.play_or_wait(i, cx)
                }
            }
            Cancel => {
                if self.rt.pending.remove(&uid).is_some() && self.rt.starting.remove(&uid) {
                    self.rt.end_launch(&uid);
                }
            }
            Group(n) => self.act(A::Ui(Cmd::Member(n, i)), cx),
            Create => {
                self.studio.create_for = Some(i);
                self.input.clear();
                self.popup = D::NewShelf;
            }
            Hide => {
                self.rt
                    .prefs
                    .hidden_metadata
                    .insert(uid.clone(), (g.steam, g.title.clone()));
                self.rt.prefs.hidden.insert(uid);
                self.rt.installs.invalidate();
                self.refresh_hidden();
                self.studio.cancel_motion();
                self.studio.disk_item = None;
                self.slide = 0;
                self.studio.banner = None;
                if self.page == P::Game(i) {
                    self.goto(P::Games);
                }
                self.history.retain(|(p, _, _)| *p != P::Game(i));
                self.save();
            }
            Restore => {
                self.rt.prefs.hidden_metadata.remove(&uid);
                self.rt.prefs.hidden.remove(&uid);
                self.rt.installs.invalidate();
                self.refresh_hidden();
                self.save();
                self.popup = D::Hidden;
            }
            Private => {
                self.rt.installs.invalidate();
                if !self.rt.prefs.private.remove(&uid) {
                    self.rt.prefs.private.insert(uid);
                }
                self.reapply_search();
                self.rt.feed_dirty = true;
                self.slide = 0;
                self.save();
            }
            Details => {
                if self.hidden(g) {
                    return;
                }
                // Store and personal details share P::Game. Repeating goto on
                // a product keeps its store ancestry and simply resets scroll.
                if g.owned
                    && self.page == P::Game(i)
                    && self.on_store_product(i)
                    && self.history.last().is_some_and(|(p, ..)| *p == P::Game(i))
                {
                    self.go_back();
                } else if self.page == P::Home && self.current() == i {
                    self.open_game(i, self.studio.hero);
                } else {
                    if g.owned
                        && (matches!(self.page, P::Shop | P::Wishlist | P::Sale(_))
                            || matches!(self.page, P::Game(n) if self.on_store_product(n))
                            || self.from_profile_games(self.page))
                    {
                        self.goto(P::Games);
                    }
                    self.goto(P::Game(i));
                }
            }
            Files(slot, key) => {
                if self.install_folder_key(i, slot) != Some(key)
                    || !native::folder(&g.sources[slot].dir)
                {
                    self.notice("Папка игры недоступна. Проверьте расположение файлов.");
                }
            }
            Client => self.popup = D::Sources(i),
            Properties(scope) => {
                if self.visible(g) {
                    self.popup = D::Sources(i);
                    if let Some(scope) = scope {
                        self.edit_play(scope, crate::install::play::Edit::Open, cx);
                    }
                }
            }
            Remove(key) if self.removal_key(i) != Some(key) => {
                self.notice("Игра или путь изменились. Выберите игру ещё раз.");
            }
            Remove(_) if self.demo => self.act(A::Delete(i), cx),
            Remove(_) if store == Store::Local => self.command(Cmd::Forget(i), cx),
            Remove(_) => self.manage_storage(i, None, cx),
        }
    }
    pub fn wake_transfers(&self) {
        if let Some(tx) = &self.rt.transfer_wake {
            let _ = tx.try_send(());
        }
    }
    pub fn cancel_download(&mut self, cx: &mut Cx) {
        if self.popup != D::CancelDownload {
            return;
        }
        self.popup = D::None;
        let target = self.rt.pending_cancellation().map(|row| row.target.clone());
        self.rt.cancel_download = None;
        if let Some(target) = target {
            self.manage_install(&target, true, cx);
        }
    }
    pub fn poll_seconds(&self) -> u64 {
        use library::downloads::Phase;
        let active = |t: &library::downloads::Transfer| {
            matches!(
                t.phase,
                Phase::Downloading | Phase::Verifying | Phase::Staging
            )
        };
        if self.rt.background_games.closing() {
            return if self.rt.transfers.iter().any(active) { 4 } else { 30 };
        }
        let watching = match self.page {
            _ if self.rt.couch.active && self.rt.couch.tab == crate::couch::Tab::Downloads => {
                self.rt.transfers.iter().any(active)
            }
            P::Downloads => self.rt.transfers.iter().any(active),
            P::Game(i) => self
                .games
                .get(i)
                .and_then(|g| self.display_transfer(g))
                .is_some_and(active),
            _ => false,
        };
        if watching {
            1
        } else {
            4
        }
    }
    /// Activity from a secondary store is visible without changing the play button.
    pub(crate) fn display_transfer(&self, g: &Game) -> Option<&library::downloads::Transfer> {
        use library::downloads::Phase;
        if !g.owned {
            return None;
        }
        let primary = self.transfer_for(g);
        self.rt
            .transfers
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                Some(*i) == primary || g.sources.iter().skip(1).any(|s| t.matches(&s.target))
            })
            .min_by_key(|(i, t)| {
                (
                    match t.phase {
                        Phase::Downloading | Phase::Verifying | Phase::Staging => 0,
                        Phase::Waiting | Phase::Queued => 1,
                        Phase::Paused => 2,
                        Phase::Update => 3,
                    },
                    Some(*i) != primary,
                )
            })
            .map(|(_, t)| t)
    }
    pub fn transfer_for(&self, g: &Game) -> Option<usize> {
        if !g.owned {
            return None;
        }
        let target = g.sources.first().map(|s| s.target.clone()).or_else(|| {
            (g.store == Store::Steam && g.steam != 0).then_some(Target::Steam(g.steam))
        })?;
        self.transfer_for_target(&target)
    }
    fn transfer_for_target(&self, target: &Target) -> Option<usize> {
        self.rt.transfers.iter().position(|t| t.matches(target))
    }
    // An invitation always addresses the Steam copy, even when the library
    // button currently points at another store.
    pub(crate) fn steam_invite_source<'a>(
        &self,
        g: &'a Game,
        app: u32,
    ) -> Option<&'a crate::model::Launch> {
        let target = Target::Steam(app);
        if g.steam != app
            || self.rt.installs.contains(&target)
            || self.transfer_for_target(&target).is_some()
        {
            return None;
        }
        g.sources
            .iter()
            .find(|s| s.target == target && s.dir.is_absolute())
            // A stale invitation must not silently switch to another copy.
            .filter(|s| !self.needs_repair(s))
    }
    pub fn control_transfer(&mut self, index: usize, cx: &mut Cx) {
        use library::downloads::Phase;
        let Some(row) = self.rt.transfers.get(index) else {
            return;
        };
        let target = row.target.clone();
        if self.rt.installs.game_settings_only(row) {
            self.command(crate::studio::Cmd::SettingsTab(3), cx);
            return;
        }
        if self.rt.installs.can_control(row) {
            self.manage_install(&target, false, cx);
            return;
        }
        // Never take over files while another manager is writing them.
        if row.phase != Phase::Update {
            if self.page != P::Downloads {
                self.goto(P::Downloads);
            }
            cx.notify();
            return;
        }
        if !self.account_owns(&target) {
            self.request_library_access(&target, cx);
            return;
        }
        if let Some((game, slot)) = self.games.iter().enumerate().find_map(|(i, g)| {
            g.sources
                .iter()
                .position(|s| row.matches(&s.target))
                .map(|j| (i, j))
        }) {
            if !self.hidden(&self.games[game]) {
                self.queue_source(game, slot, None, cx);
            }
        }
    }
    fn reapply_search(&mut self) {
        if let Some(mut rows) = self.rt.search_catalog.clone() {
            self.merge_local_search(&mut rows);
            self.rt.results = rows;
        }
    }

    fn merge_local_search(&self, results: &mut library::search::Results) {
        if self.region.includes(Store::Epic) {
            for g in self
                .games
                .iter()
                .filter(|g| self.public_game(g) && g.available(Some(Store::Epic), false))
            {
                if let Some(row) = results.rows.iter_mut().find(|r| {
                    !r.ambiguous
                        && (g.epic_slug.is_empty()
                            || r.epic_slug.is_empty()
                            || g.epic_slug == r.epic_slug)
                        && g.matches_name(&r.title)
                }) {
                    row.epic = true;
                    if row.epic_slug.is_empty() {
                        row.epic_slug.clone_from(&g.epic_slug);
                    }
                } else if g.score(&self.store_query, true) >= 80
                    && !results.rows.iter().any(|r| {
                        r.epic
                            && (r.epic_slug == g.epic_slug && !g.epic_slug.is_empty()
                                || r.ambiguous && g.matches_name(&r.title))
                    })
                {
                    results.rows.push(library::search::Match {
                        title: g.title.clone(),
                        epic: true,
                        epic_slug: g.epic_slug.clone(),
                        ..Default::default()
                    });
                }
            }
        }
        if self.region.includes(Store::Steam) {
            let shop = self.rt.shop.as_ref().filter(|s| s.region == self.region);
            for g in self.games.iter().filter(|g| {
                g.steam > 0 && !self.hidden(g) && !self.rt.prefs.private.contains(&g.uid)
            }) {
                if let Some(row) = results.rows.iter_mut().find(|r| {
                    !r.ambiguous
                        && r.steam.is_none()
                        && (g.epic_slug.is_empty()
                            || r.epic_slug.is_empty()
                            || g.epic_slug == r.epic_slug)
                        && g.matches_name(&r.title)
                }) {
                    let price = shop
                        .and_then(|p| p.listings().find(|o| o.id == g.steam))
                        .map_or("Уточнить цену", |o| o.cost.as_str());
                    row.steam = Some((g.steam, price.to_owned()));
                }
            }
        }
    }

    pub fn lookup(&mut self, cx: &mut Cx) {
        self.rt.lookup_revision += 1;
        let version = self.rt.lookup_revision;
        let q = self.store_query.trim().to_owned();
        self.rt.search_catalog = None;
        self.rt.results = Default::default();
        if q.is_empty() {
            self.studio.search_filters = Default::default();
        }
        self.scroll = 0.;
        self.target = 0.;
        self.rt.searching = q.chars().count() >= 2;
        if !self.rt.searching {
            return;
        }
        let region = self.region;
        let key = library::search::cache_key(&q);
        if let Some((_, _, _, hits)) = self
            .rt
            .search_cache
            .iter()
            .find(|(r, k, t, _)| *r == region && *k == key && t.elapsed().as_secs() < 900)
        {
            self.rt.search_catalog = Some(hits.clone());
            self.reapply_search();
            self.rt.searching = false;
            return;
        }
        let query = self
            .games
            .iter()
            .find(|g| {
                g.matches_name(&q) && g.key != "custom" && !self.rt.prefs.private.contains(&g.uid)
            })
            .map_or(q, |g| g.title.clone());
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(175))
                .await;
            if !weak
                .update(cx, |a, _| a.rt.lookup_revision == version)
                .unwrap_or(false)
            {
                return;
            }
            let (tx, rx) = async_channel::bounded(2);
            cx.background_executor()
                .spawn(async move {
                    let results = library::search::find_stream(&query, region, |first| {
                        if !first.rows.is_empty() {
                            let _ = tx.try_send((first.clone(), false));
                        }
                    });
                    let _ = tx.try_send((results, true));
                })
                .detach();
            while let Ok((rows, complete)) = rx.recv().await {
                if !matches!(
                    weak.update(cx, |a, cx| {
                        if a.rt.lookup_revision != version || a.region != region {
                            return false;
                        }
                        if complete && rows.steam_ok && rows.epic_ok {
                            a.rt.search_cache.push_front((
                                region,
                                key.clone(),
                                Instant::now(),
                                rows.clone(),
                            ));
                            a.rt.search_cache.truncate(12);
                        }
                        a.rt.search_catalog = Some(rows);
                        a.reapply_search();
                        a.rt.searching = false;
                        cx.notify();
                        true
                    }),
                    Ok(true)
                ) {
                    return;
                }
            }
        })
        .detach();
    }

    // Called while rendering cards. Compare only the paths already in the
    // report, without resolving files, hashing scopes or building a menu.
    pub(crate) fn independent_file(game: &Game, slot: usize) -> bool {
        use std::path::{Component, Path};

        fn executable(source: &Launch) -> Option<&Path> {
            let Target::File(path) = &source.target else {
                return None;
            };
            (path.is_absolute()
                && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && path.parent() == Some(source.dir.as_path())
                && !path.components().any(|part| part == Component::ParentDir))
            .then_some(path.as_path())
        }

        fn matches_path(path: &Path, prefix: &Path, exact: bool) -> bool {
            let mut parts = path.components();
            prefix.components().all(|part| {
                let Some(next) = parts.next() else {
                    return false;
                };
                let (a, b) = (part.as_os_str(), next.as_os_str());
                a.eq_ignore_ascii_case(b)
                    || a.to_str().zip(b.to_str()).is_some_and(|(a, b)| {
                        a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
                    })
            }) && (!exact || parts.next().is_none())
        }

        let Some(file) = game.sources.get(slot).and_then(executable) else {
            return false;
        };
        // A store's own executable is never an independent launch option.
        !game.sources.iter().enumerate().any(|(n, other)| match other.target {
            Target::Steam(_) | Target::Epic(_) => {
                other.dir.is_absolute() && matches_path(&game.sources[slot].dir, &other.dir, false)
            }
            Target::File(_) if n < slot => executable(other)
                .is_some_and(|previous| matches_path(file, previous, true)),
            _ => false,
        })
    }

    pub fn needs_choice(&self, i: usize) -> bool {
        let Some(g) = self.games.get(i) else {
            return false;
        };
        let Some((selected, rest)) = g.sources.split_first() else {
            return false;
        };
        let saved = self.rt.prefs.preferred.get(&g.uid);
        // A refresh can put another installation first while the preferred
        // one is unavailable. Never silently substitute a local executable
        // for a store copy or vice versa. Xbox uses its own activation path.
        if saved.is_some_and(|target| {
            target != &selected.target
                && !matches!(target, Target::Xbox(_))
                && !matches!(selected.target, Target::Xbox(_))
        }) {
            return true;
        }
        if matches!(selected.target, Target::File(_)) {
            // A rescan can move a store folder over a previously independent
            // shortcut, even when the saved path itself has not changed.
            if !Self::independent_file(g, 0) {
                return true;
            }
            return saved.is_none()
                && rest.iter().enumerate().any(|(n, source)| match &source.target {
                    Target::File(_) => Self::independent_file(g, n + 1),
                    Target::Steam(id) => *id > 0,
                    Target::Epic(app) => !app.is_empty(),
                    Target::Xbox(_) => false,
                });
        }
        let other = match selected.target.store() {
            Store::Steam => Store::Epic,
            Store::Epic => Store::Steam,
            Store::Local => return false,
        };
        if saved.is_none()
            && rest.iter().enumerate().any(|(n, source)| {
                matches!(source.target, Target::File(_)) && Self::independent_file(g, n + 1)
            })
        {
            return true;
        }
        let mut alternate = rest.iter().filter(|s| s.target.store() == other).peekable();
        if saved == Some(&selected.target) {
            return !self.account_owns(&selected.target)
                && alternate.any(|s| self.account_owns(&s.target));
        }
        if alternate.peek().is_none() {
            return false;
        }
        // An installation on disk alone is not evidence of a licence. When
        // both platforms own the game, ask even if one is already installed.
        alternate.any(|s| self.account_owns(&s.target))
            || self.rt.unsettled_licenses(other, None)
            || !self.account_owns(&selected.target) && !g.available(None, true)
    }

    pub fn execute(&mut self, i: usize, cx: &mut Cx) {
        if self.needs_choice(i) {
            self.popup = D::Choose(i, true);
            return;
        }
        self.execute_selected(i, cx)
    }
    pub fn destinations(&self, i: usize) -> BTreeMap<char, (PathBuf, u64)> {
        let mut drives = crate::install::destinations(&self.rt.prefs.install_folders);
        if let Some(g) = self.games.get(i).filter(|g| g.installed()) {
            drives.remove(&g.drive);
        }
        drives
    }
    pub fn begin_install(&mut self, i: usize, disk: Option<char>, cx: &mut Cx) {
        let Some(g) = self.games.get(i) else { return };
        let Some(source) = g.sources.first() else {
            return;
        };
        if g.installed()
            || self.hidden(g)
            || self
                .rt
                .transfers
                .iter()
                .any(|row| row.matches(&source.target))
        {
            return;
        }
        if !self.account_owns(&source.target) {
            self.request_library_access(&source.target.clone(), cx);
            return;
        }
        if disk.is_some_and(|d| !self.destinations(i).contains_key(&d)) {
            self.notice("Диск установки больше не доступен.");
            return;
        }
        self.queue_install(i, disk, cx)
    }
    fn can_share_playing(&self, id: u32, slot: u64, profile: u64, uid: &str) -> bool {
        let rt = &self.rt;
        let primary = slot == rt.steam.generation && rt.steam.id == Some(profile);
        rt.profile_key == profile
            && rt.selected_profile_key() == profile
            && rt.prefs.steam_playing.permits(primary)
            && !rt.prefs.private.contains(uid)
            && rt.owners(&Target::Steam(id)).contains(&slot)
            && rt
                .all_steam()
                .any(|s| s.generation == slot && s.connected() && !s.licenses_changing)
            && self.games.iter().any(|g| g.uid == uid && self.visible(g))
    }
    // A catalog refresh can remove or merge the row during a game. The
    // process watcher must still run to completion and release its play lock.
    fn record_session_tick(
        &mut self,
        profile: u64,
        uid: &str,
        time: u64,
        elapsed: u64,
        start: bool,
        done: bool,
    ) -> bool {
        if profile != self.rt.profile_key {
            return false;
        }
        let played = self.rt.prefs.played.entry(uid.to_owned()).or_default();
        let old = played.seconds / 60;
        played.record(time, elapsed, start);
        let minutes = played.seconds / 60;
        if let Some(game) = self.games.iter_mut().find(|g| g.uid == uid) {
            game.time = minutes.min(u32::MAX as u64) as u32;
            game.recent = game
                .recent
                .saturating_add(minutes.saturating_sub(old) as u32);
            game.stamp = time;
            game.last = "Только что".into();
        }
        start || done || minutes != old
    }
    fn epic_launch_current(&self, profile: u64, uid: &str, source: &crate::model::Launch) -> bool {
        self.rt.profile_key == profile
            && self.rt.selected_profile_key() == profile
            && matches!(source.target, Target::Epic(_))
            && source.dir.is_absolute()
            && !self.needs_repair(source)
            && self.transfer_for_target(&source.target).is_none()
            && self.games.iter().any(|g| {
                g.uid == uid
                    && self.visible(g)
                    && g.installed()
                    && g.drive == library::drive(&source.dir)
                    && !self.game_in_use(g)
                    && g.sources.first().is_some_and(|entry| {
                        entry.target == source.target && entry.dir == source.dir
                    })
            })
    }
    pub(crate) fn join_running_steam(
        &mut self,
        owner: u64,
        peer: u64,
        lobby: dash_cm::Lobby,
        cx: &mut Cx,
    ) -> bool {
        let Some(api) = self.rt.steam.social.clone() else {
            return false;
        };
        if self.demo
            || cfg!(any(test, feature = "previews"))
            || self.rt.loading
            || self.rt.steam.id != Some(owner)
            || self.rt.profile_key != owner
            || self.rt.selected_profile_key() != owner
            || self.rt.steam_game != lobby.app
            || !self.rt.steam.connected()
            || self.rt.steam.licenses_changing
            || api.friend_lobby(owner, peer, lobby.app) != Some(lobby)
        {
            return false;
        }
        let session = self.rt.session;
        let current = api.clone();
        let work = cx.background_executor().spawn(async move {
            if current.friend_lobby(owner, peer, lobby.app) != Some(lobby) {
                return Err("Приглашение больше не действует.");
            }
            native::join_running(owner, peer, lobby)
        });
        cx.spawn(async move |weak, cx| {
            if let Err(message) = work.await {
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.session == session
                        && app.rt.profile_key == owner
                        && app
                            .rt
                            .steam
                            .social
                            .as_ref()
                            .is_some_and(|s| s.same_session(&api))
                    {
                        app.notice(message);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        true
    }

    pub fn execute_selected(&mut self, i: usize, cx: &mut Cx) {
        self.execute_source(i, None, None, cx)
    }
    pub(crate) fn execute_invitation(
        &mut self,
        i: usize,
        app: u32,
        slot: u64,
        lobby: Option<dash_cm::Lobby>,
        cx: &mut Cx,
    ) {
        if self.demo
            || cfg!(test)
            || self.rt.loading
            || self.popup != D::None
            || self.rt.steam.generation != slot
            || self.rt.steam.id != Some(self.rt.profile_key)
            || self.rt.selected_profile_key() != self.rt.profile_key
            || !self.rt.steam.connected()
            || self.rt.steam.licenses_changing
            || lobby.is_some_and(|l| l.app != app)
            || !self.rt.owners(&Target::Steam(app)).contains(&slot)
        {
            return;
        }
        self.execute_source(i, Some((app, slot, lobby)), None, cx);
    }

    fn finish_xbox_launcher(&mut self, uid: &str, serial: u64, profile: u64, accepted: bool) {
        // A completed Windows activation belongs to one request. A profile
        // change invalidates its notification, never the cleanup of that request.
        if self.rt.pending.get(uid) != Some(&serial) {
            return;
        }
        self.rt.pending.remove(uid);
        self.rt.starting.remove(uid);
        if !accepted && self.rt.profile_key == profile {
            self.notice("Windows не удалось открыть Minecraft Launcher.");
        }
    }

    fn execute_source(
        &mut self,
        i: usize,
        invite: Option<(u32, u64, Option<dash_cm::Lobby>)>,
        prepared: Option<steam_start::Prepared>,
        cx: &mut Cx,
    ) {
        let Some(g) = self.games.get(i) else { return };
        if self.hidden(g) || self.is_playing(g) || self.rt.starting.contains(&g.uid) {
            return;
        }
        let source = if let Some((app, _, _)) = invite {
            if !self.public_game(g) {
                return;
            }
            let Some(source) = self.steam_invite_source(g, app) else {
                return;
            };
            source.clone()
        } else if let Some(source) = g.sources.first().cloned() {
            source
        } else {
            self.act(self.product(i), cx);
            return;
        };
        if matches!(source.target, Target::Steam(_) | Target::Epic(_))
            && !self.account_owns(&source.target)
        {
            self.request_library_access(&source.target, cx);
            return;
        }
        if self.game_in_use(g) {
            self.notice("Игра уже запущена на этом компьютере. Сначала закройте её.");
            return;
        }
        let installed = invite.is_some() || g.installed();
        let launch_owner = invite
            .map(|v| v.1)
            .or_else(|| self.rt.preferred_owner(&source.target));
        if self.account_owns(&source.target) && launch_owner.is_none() {
            self.rt.accounts.pending_install = None;
            self.popup = D::Owners(i);
            return;
        }
        if invite.is_none() {
            if let Some(index) = self.transfer_for(g) {
                self.control_transfer(index, cx);
                return;
            }
        }
        // A queued click, owner picker or agreement can outlive the scan
        // that offered Play. Only an explicit check may start a repair.
        if matches!(source.target, Target::Steam(_) | Target::Epic(_)) && self.needs_repair(&source)
        {
            self.rt.accounts.chosen = None;
            self.notice(REPAIR_REQUIRED);
            return;
        }
        if !installed {
            let drives = self.destinations(i);
            if let Some(disk) = self.rt.prefs.install_drive {
                if drives.contains_key(&disk) {
                    self.begin_install(i, Some(disk), cx);
                } else {
                    self.notice(
                        "Папка установки недоступна. Выберите другую в настройках загрузок",
                    );
                }
            } else if drives.len() > 1 {
                self.popup = D::InstallDisk(i);
            } else {
                self.begin_install(i, None, cx);
            }
            return;
        }
        let uid = g.uid.clone();
        let profile = self.rt.profile_key;
        if matches!(source.target, Target::Steam(_))
            && launch_owner.is_some_and(|owner| {
                !self
                    .rt
                    .all_steam()
                    .any(|a| a.generation == owner && a.connected())
            })
        {
            self.notice("Войдите в аккаунт Steam, на котором есть эта игра.");
            return;
        }
        if matches!(source.target, Target::Steam(_))
            && self
                .rt
                .all_steam()
                .any(|s| Some(s.generation) == launch_owner && s.licenses_changing)
        {
            self.notice(
                "Steam обновляет лицензии. Дождитесь окончания проверки и повторите запуск.",
            );
            return;
        }
        let baseline = g.time as u64 * 60;
        if let (Target::Steam(id), Some(owner)) = (&source.target, launch_owner) {
            if prepared.is_some() {
                // This is the same click returning from the worker. Never open
                // a second agreement or reuse an approval from another build.
                if self.agreement.is_some() || !self.launch_approved(*id, &source.dir, owner) {
                    if self.agreement.is_none() {
                        self.notice("Условия запуска изменились. Повторите запуск.");
                    }
                    return;
                }
            } else {
                let slot = g
                    .sources
                    .iter()
                    .position(|s| s.target == source.target && s.dir == source.dir)
                    .unwrap_or_default();
                if self.check_agreements(
                    i,
                    slot,
                    owner,
                    crate::agreements::Operation::Play(invite),
                    cx,
                ) {
                    return;
                }
                if let Some(retry) = steam_start::Retry::capture(self, i, source, owner, invite) {
                    retry.wait_for_turn(self, cx);
                } else {
                    self.notice("Аккаунт Steam изменился. Повторите запуск.");
                }
                return;
            }
        }
        let settings = self.rt.prefs.play_settings(&source.target);
        let epic = match &source.target {
            Target::Epic(_) => match epic_start::Start::capture(self, &uid, &source, launch_owner, &settings) {
                Ok(start) => Some(start),
                Err(message) => {
                    self.notice(message);
                    return;
                }
            },
            _ => None,
        };
        let mut child = None;
        let mut steam = None;
        let mut game_exe = match &source.target {
            Target::File(path) => Some(path.clone()),
            Target::Xbox(_) => self.rt.xbox_executables.get(&source.target).cloned(),
            _ => None,
        };
        let ok = if epic.is_some() {
            true
        } else if self.account_owns(&source.target) {
            let mode = settings.mode.as_deref();
            let Some(session) = launch_owner else {
                return;
            };
            let Some(entry) = self.game_entry_for(&source, session, mode) else {
                self.notice(if mode.is_some() {
                    "Выбранный вариант запуска недоступен. Откройте «Свойства» и выберите другой вариант."
                } else {
                    "Не найден файл запуска для Windows. Проверьте файлы игры или требования клиента издателя."
                });
                return;
            };
            game_exe = Some(source.dir.join(&entry.exe));
            let Some(steam_start::Prepared { permit, result }) = prepared else {
                return;
            };
            let (client, build) = match result {
                Ok(steam_start::Selection::Ready(client, build)) => (client, build),
                Ok(steam_start::Selection::Setup { updating }) => {
                    if let Some(retry) =
                        steam_start::Retry::capture(self, i, source.clone(), session, invite)
                    {
                        self.start_steam_bootstrap(Some(retry), updating, cx);
                    } else {
                        self.notice("Аккаунт Steam изменился. Повторите запуск.");
                    }
                    return;
                }
                Err(message) => {
                    self.notice(message);
                    return;
                }
            };
            match steam_start::Start::prepare(
                self,
                session,
                &source,
                &entry,
                client,
                build,
                invite,
            ) {
                Ok(start) => {
                    steam = Some((start, permit));
                    true
                }
                Err(message) => {
                    self.notice(message);
                    return;
                }
            }
        } else if let Target::File(path) = &source.target {
            match crate::install::play::local_command(path, &source.dir, &settings) {
                Ok(mut cmd) => child = cmd.spawn().ok(),
                Err(message) => {
                    self.notice(message);
                    return;
                }
            }
            child.is_some()
        } else {
            matches!(&source.target,Target::Xbox(id) if !id.is_empty())
        };
        if invite.is_none() {
            self.rt.accounts.chosen = None;
        }
        if !ok {
            self.notice("Не удалось запустить игру. Проверьте её файлы и системные требования.");
            return;
        }
        self.rt.launch_serial = self.rt.launch_serial.wrapping_add(1);
        let serial = self.rt.launch_serial;
        if child.is_none() {
            self.rt.pending.insert(uid.clone(), serial);
            self.rt.starting.insert(uid.clone());
        }
        if library::discovery::xbox_launcher(&source.target) {
            // The launcher is a utility. Do not start a play timer, attach an
            // overlay or keep the tray alive after Windows accepts activation.
            let Target::Xbox(id) = source.target else { unreachable!() };
            cx.spawn(async move |weak, cx| {
                let accepted = cx
                    .background_executor()
                    .spawn(async move { library::discovery::launch_xbox(&id) })
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    app.finish_xbox_launcher(&uid, serial, profile, accepted);
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.rt.playing.insert(uid.clone());
        self.rt.launch_sources.insert(uid.clone(), native::activity_index::Source::new(&uid, &source));
        let background_game = self.rt.background_games.begin();
        self.mark_couch_launch(&uid, &source, cx);
        if let (Target::Steam(appid), Some(slot)) = (&source.target, launch_owner) {
            self.rt.steam_launches.insert(uid.clone(), (*appid, slot));
        } else {
            self.rt.steam_launches.remove(&uid);
        }
        self.studio.home_tab = HomeTab::Recent;
        self.slide = 0;
        let initial = self.rt.prefs.played.entry(uid.clone()).or_default();
        initial.seconds = initial.seconds.max(baseline);
        let mut confirmed = false;
        cx.spawn(async move |weak, cx| {
            let uses_steam_client = steam.is_some();
            let mut steam_session = None;
            if let Some((mut start, _permit)) = steam {
                // Keep the route stable through IPC handoff, never for the game lifetime.
                start.begin_wait();
                let result = loop {
                    let pre = weak.update(cx, |app, _| {
                        if app.rt.pending.get(&uid) != Some(&serial) {
                            return Err(None);
                        }
                        start.check_pre_poll(app, &source).map_err(Some)
                    });
                    match pre {
                        Ok(Ok(())) => {}
                        Ok(Err(message)) => break Err(message),
                        Err(_) => break Err(None),
                    }
                    let Some(mut client) = start.take_client() else {
                        break Err(Some(native::steam_client::TIMEOUT));
                    };
                    let (client, ready_res) = cx
                        .background_executor()
                        .spawn(async move {
                            let res = client.ready();
                            (client, res)
                        })
                        .await;
                    start.restore_client(client);
                    use native::steam_client::ReadyState;
                    match ready_res {
                        Ok(stage @ (ReadyState::Waiting
                        | ReadyState::Updating
                        | ReadyState::LoadingLibrary)) => {
                            start.mark_waiting(stage);
                            let _ = weak.update(cx, |app, cx| {
                                if profile == app.rt.profile_key
                                    && app.rt.set_steam_progress(&uid, serial, stage)
                                {
                                    cx.notify();
                                }
                            });
                            cx.background_executor()
                                .timer(Duration::from_millis(450))
                                .await;
                            continue;
                        }
                        Err(msg) => break Err(Some(msg)),
                        Ok(ReadyState::Ready) => {
                            let _ = weak.update(cx, |app, cx| {
                                if app.rt.set_steam_progress(&uid, serial, ReadyState::Ready) {
                                    cx.notify();
                                }
                            });
                        }
                    }
                    let finish = weak.update(cx, |app, cx| {
                        if app.rt.pending.get(&uid) != Some(&serial) {
                            return Err(None);
                        }
                        let plan = start.finish_launch(app, &uid, &source, &settings).map_err(Some)?;
                        if !app.rt.commit_steam_launch(&uid, serial) {
                            return Err(None);
                        }
                        cx.notify();
                        Ok(plan)
                    });
                    let plan = match finish {
                        Ok(Ok(plan)) => plan,
                        Ok(Err(message)) => break Err(message),
                        Err(_) => break Err(None),
                    };
                    let launch_res = cx
                        .background_executor()
                        .spawn(async move {
                            match plan {
                                steam_start::LaunchPlan::AppId(client, extra, lobby) => {
                                    client.launch(&extra, lobby).map(|()| None)
                                }
                                steam_start::LaunchPlan::Entry(
                                    client,
                                    entry,
                                    dir,
                                    extra,
                                    lobby,
                                    appid,
                                    suppress_overlay,
                                ) => {
                                    client.dispatch(true, || {
                                        entry.launch_steam(&dir, &extra, lobby, appid, suppress_overlay)
                                            .map(Some)
                                            .ok_or("Не удалось запустить игру. Проверьте файлы игры.")
                                    })
                                }
                            }
                        })
                        .await;
                    break launch_res.map_err(Some);
                };
                match result {
                    Ok(maybe_child) => {
                        // Keep tracking the game when borrowing a live client.
                        // Only the managed runtime gets a cleanup session.
                        if !start.reuse_only() {
                            let root = start.steam_root();
                            steam_session = native::steam_client::register_session(serial, &root)
                                .map(|generation| (root, generation));
                        }
                        let _ = weak.update(cx, |app, cx| {
                            if maybe_child.is_some() && app.rt.owns_steam_handoff(&uid, serial) {
                                app.rt.starting.remove(&uid);
                                cx.notify();
                            }
                        });
                        if let Some(process) = maybe_child {
                            child = Some(process);
                        }
                    }
                    Err(message) => {
                        let _ = weak.update(cx, |app, cx| {
                            if app.rt.fail_steam_launch(&uid, serial) {
                                if profile == app.rt.profile_key {
                                    if let Some(message) = message {
                                        app.notice(message);
                                    }
                                }
                                cx.notify();
                            }
                        });
                        if start.started_by_dash() {
                            cx.background_executor()
                                .spawn(async { native::steam_client::shutdown_idle_owned_steam() })
                                .await;
                            let _ = weak.update(cx, |app, _| app.wake_transfers());
                        }
                        return;
                    }
                }
            }
            let mut bootstrapper = false;
            if let Some(start) = epic {
                let Some((process, path)) = start.run(&weak, serial, cx).await else { return };
                bootstrapper = direct_handoff::is_loader(&path);
                game_exe = Some(source.dir.join(path));
                child = Some(process);
            }
            if let Target::Xbox(id) = &source.target {
                let id = id.clone();
                let accepted = cx
                    .background_executor()
                    .spawn(async move { library::discovery::launch_xbox(&id) })
                    .await;
                if !accepted {
                    let _ = weak.update(cx, |app, cx| {
                        if app.rt.pending.get(&uid) != Some(&serial) {
                            return;
                        }
                        app.rt.pending.remove(&uid);
                        app.rt.starting.remove(&uid);
                        app.rt.end_launch(&uid);
                        app.notice("Windows не удалось открыть игру.");
                        cx.notify();
                    });
                    return;
                }
            }
            // Authorization and process hand-off delays are not play time.
            let started=Instant::now();
            let mut previous=now();
            let mut last_seen=Instant::now();
            let mut confirmed_at: Option<Instant> = None;
            let mut cloud_guard = None;
            let mut cleanup = None;
            let mut close_epoch = None;
            let mut cloud_probe = None;
            let mut webhelpers_frozen = false;
            let mut dash_reported_playing = false;
            let from_client = child.is_none();
            let mut original_exit_ok = false;
            let mut activity = native::GameActivity::new(&source.dir, game_exe.as_deref());
            let mut direct_handoff = direct_handoff::Monitor::for_source(
                &source.target, &source.dir, bootstrapper,
            );
            let shared_shortcut = matches!(source.target, Target::File(_)) && direct_handoff.is_none();
            let mut steam_handoff = uses_steam_client.then(steam_start::Handoff::default);
            let mut exit_poll = if steam_session.is_some() {
                weak.update(cx, |app, _| app.rt.background_games.watch_steam()).ok()
            } else {
                None
            };
            loop {
                let delay = cx.background_executor().timer(Duration::from_secs(if !from_client {
                    1
                } else if confirmed && !steam_handoff.as_ref().is_some_and(|h| h.waiting(last_seen.elapsed())) {
                    8
                } else {
                    2
                }));
                if let Some(poll) = &mut exit_poll {
                    poll.wait(delay).await;
                } else {
                    delay.await;
                }
                if !confirmed
                    && from_client
                    && !uses_steam_client
                    && !weak
                        .update(cx, |app, _| app.rt.pending.get(&uid) == Some(&serial))
                        .unwrap_or(false)
                {
                    break;
                }
                // A bootstrapper can exit before the game process appears. Follow
                // the installation directory through that hand-off without taking
                // ownership of unrelated processes in a user's shortcuts folder.
                let direct_running = match child.as_mut().map(|p| p.try_wait()) {
                    Some(Ok(None)) => true,
                    Some(Ok(Some(exit))) => {
                        original_exit_ok = exit.success();
                        // Release the finished bootstrapper. All following polls
                        // belong to its successor, including anti-cheat chains.
                        child = None;
                        false
                    }
                    _ => false,
                };
                let running = if direct_running {
                    true
                } else if shared_shortcut {
                    false
                } else {
                    let (probe, running) = cx.background_executor().spawn(async move {
                        let running = activity.running();
                        (activity, running)
                    }).await;
                    activity = probe;
                    running
                };
                if running {
                    if let Some(poll) = &mut exit_poll {
                        poll.game_alive();
                    }
                    last_seen = Instant::now();
                }
                if let Some(handoff) = &mut direct_handoff {
                    if !direct_running {
                        if handoff.waiting(original_exit_ok, running, started.elapsed(), last_seen.elapsed()) {
                            previous = now();
                            continue;
                        }
                    }
                }
                if !running
                    && (steam_handoff.as_ref().is_some_and(|h| h.waiting(last_seen.elapsed()))
                        || (!confirmed && from_client && started.elapsed() < Duration::from_secs(60)))
                {
                    previous = now();
                    continue;
                }
                let done = !running;
                let time = if running {now()}else{previous};
                let elapsed = time.saturating_sub(previous).min(15);
                previous = time;
                let client_reports_game = if uses_steam_client
                    && running
                    && confirmed_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(15))
                {
                    let (act_app, _) = cx
                        .background_executor()
                        .spawn(async { native::steam_activity() })
                        .await;
                    Some(act_app)
                } else {
                    None
                };
                let update = weak.update(cx, |app, cx| {
                    if uses_steam_client && !app.rt.owns_steam_handoff(&uid, serial) {
                        return false;
                    }
                    let mut different_owner=false;
                    if let (Target::Steam(id),Some(owner))=(&source.target,launch_owner){
                        if let Some(link)=app.rt.all_steam().find(|s|s.generation==owner){
                            different_owner=app.rt.other_steam_user(*id,link.id);
                            if let Some(handoff) = steam_handoff.as_mut().filter(|_| running) {
                                handoff.observe(
                                    !from_client && !direct_running,
                                    confirmed_at.map_or(Duration::ZERO, |t| t.elapsed()),
                                    *id,
                                    link.id,
                                    (app.rt.steam_game, app.rt.client_steam_user),
                                );
                            }
                            if !uses_steam_client {
                                link.playing(*id,running && !different_owner &&
                                    app.can_share_playing(*id,owner,profile,&uid));
                            } else if done && dash_reported_playing {
                                link.playing(*id, false);
                                dash_reported_playing = false;
                            } else if running && client_reports_game == Some(*id) && dash_reported_playing {
                                link.playing(*id, false);
                                dash_reported_playing = false;
                            } else if running && client_reports_game.is_some_and(|a| a != *id) {
                                dash_reported_playing = true;
                                link.playing(*id, !different_owner &&
                                    app.can_share_playing(*id,owner,profile,&uid));
                            }
                        }
                    }
                    if !confirmed {
                        if from_client && !uses_steam_client && app.rt.pending.get(&uid) != Some(&serial) {
                            return false;
                        }
                        app.rt.pending.remove(&uid);
                        app.rt.starting.remove(&uid);
                    }
                    if done {
                        app.wake_transfers();
                        if !confirmed {
                            native::log("game process did not start or exited immediately");
                            if app.popup==D::None {
                                app.notice("Игра не запустилась или сразу закрылась. Проверьте файлы и требования игры к клиенту издателя.");
                            }
                        }
                        if steam_session.is_some() && !app.rt.prefs.disable_steam_autoclose {
                            close_epoch = Some(native::steam_client::idle_epoch());
                            cleanup = native::steam_client::begin_cleanup();
                        }
                        if confirmed && steam_session.is_some() {
                            if let Target::Steam(id) = &source.target {
                                cloud_guard = Some(app.hold_steam_cloud(*id));
                                cloud_probe = launch_owner.and_then(|slot| {
                                    app.rt.all_steam().find(|a| a.generation == slot)?.cloud.clone()
                                });
                            }
                        }
                        app.rt.end_launch(&uid);
                    }
                    if !different_owner && (running||confirmed) && app.record_session_tick(profile,&uid,time,elapsed,!confirmed,done) {
                        app.save();
                    }
                    cx.notify();
                    true
                });
                if !matches!(update, Ok(true)) || done {
                    break;
                }
                confirmed = true;
                let entered_at = *confirmed_at.get_or_insert_with(Instant::now);
                if running
                    && !webhelpers_frozen
                    && steam_session.is_some()
                    && entered_at.elapsed() >= native::steam_client::freeze_delay()
                {
                    let should_freeze = weak
                        .update(cx, |app, _| !app.rt.prefs.disable_steam_freeze)
                        .unwrap_or(false);
                    if should_freeze {
                        webhelpers_frozen = true;
                        if let Some((root, expected_gen)) = steam_session.clone() {
                            cx.background_executor()
                                .spawn(async move {
                                    native::steam_client::freeze_webhelpers(&root, expected_gen);
                                })
                                .detach();
                        }
                    } else {
                        webhelpers_frozen = true;
                    }
                }
            }
            // The cleanup token above must exist before a tray exit releases
            // this window. A live game already answered via game_alive().
            drop(exit_poll);
            if steam_session.is_some() {
                cx.background_executor()
                    .spawn(native::steam_client::unregister_session(
                        serial, close_epoch, cloud_probe, cx.background_executor().clone(),
                    ))
                    .await;
                let _ = weak.update(cx, |app, _| app.wake_transfers());
            }
            drop(cleanup);
            if cloud_guard.is_some() {
                drop(cloud_guard);
                let _ = weak.update(cx, |_, cx| cx.notify());
            }
            drop(background_game);
        })
        .detach();
    }
    // Do not put Valve's network round trip on the Play button path.
    fn probe_steam_update(&mut self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews"))
            || self.demo
            || self.rt.steam_bootstrapping
            || !self.rt.all_steam().any(|s| s.id.is_some())
            || self
                .rt
                .steam_update_probe
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1800))
        {
            return;
        }
        let started = Instant::now();
        self.rt.steam_update_probe = Some(started);
        cx.spawn(async move |weak, cx| {
            let needed = cx
                .background_executor()
                .spawn(async {
                    native::steam_client::check_isolation().is_ok()
                        && native::steam_runtime::check_managed_update_needed().is_some()
                })
                .await;
            let _ = weak.update(cx, |app, _| {
                if app.rt.steam_update_probe == Some(started) && !app.rt.steam_bootstrapping {
                    app.rt.steam_update_available = needed;
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_steam_bootstrap(
        &mut self,
        retry_play: Option<steam_start::Retry>,
        updating: bool,
        cx: &mut Cx,
    ) {
        // Opening setup from a different game replaces the pending request.
        // Closing the sheet leaves the download running but never auto-starts a game.
        self.rt.steam_setup_notice = None;
        self.rt.steam_setup_retry = retry_play;
        self.popup = D::SteamSetup;
        if self.rt.steam_bootstrapping {
            cx.notify();
            return;
        }
        self.rt.steam_bootstrapping = true;
        self.rt.steam_update_probe = None;
        self.rt.steam_update_available = false;
        let manual_check = updating && self.rt.steam_setup_retry.is_none();
        self.rt.steam_setup_label = if manual_check {
            "Проверяем версию модуля Steam…"
        } else if updating {
            "Обновляем модуль Steam…"
        } else {
            "Скачиваем модуль Steam для запуска игр. Это нужно сделать один раз."
        }
        .to_owned();
        cx.notify();
        self.rt.steam_setup_fraction = None;
        // A single snapshot keeps bytes, total and phase together. The sender
        // closes before the next job starts, including on an early failure.
        let (sender, mut progress) = tokio::sync::watch::channel(None);
        let write = self.rt.background_games.reserve_steam_write();
        use native::steam_runtime::SetupIntent;
        let intent = if manual_check {
            SetupIntent::ManualUpdate
        } else if updating {
            SetupIntent::UpdateBeforePlay
        } else {
            SetupIntent::Install
        };
        let job = cx.background_executor().spawn(async move {
            native::steam_runtime::ensure_installed_or_updated(
                intent,
                |stage| {
                    sender.send_replace(Some(stage));
                },
                || write.claim(),
            )
        });
        cx.spawn(async move |weak, cx| {
            while progress.changed().await.is_ok() {
                let Some(stage) = *progress.borrow_and_update() else { continue };
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.update_setup_progress(stage) && app.popup == D::SteamSetup {
                        cx.notify();
                    }
                });
            }
            let result = job.await.map(|_| ());
            let _ = weak.update(cx, |app, cx| app.finish_steam_bootstrap(result, cx));
        })
        .detach();
    }

    fn finish_steam_bootstrap(&mut self, result: Result<(), &'static str>, cx: &mut Cx) {
        self.rt.steam_bootstrapping = false;
        let retry = self.rt.steam_setup_retry.take();
        self.rt.steam_setup_label.clear();
        self.rt.steam_setup_fraction = None;
        let foreground = self.popup == D::SteamSetup;
        if foreground {
            self.popup = D::None;
        }
        // Consume an optional update even when the network failed. The next
        // play still checks installation integrity and resumes unfinished setups.
        self.rt.steam_update_available = false;
        self.rt.steam_update_probe = Some(Instant::now());
        if self.rt.background_games.draining() {
            cx.notify();
            return;
        }
        match result {
            Ok(()) => {
                if foreground {
                    if let Some(retry) = retry {
                        if let Some(i) = retry.resolve(self) {
                            self.execute_source(i, retry.invite, None, cx);
                        } else {
                            self.notice(
                                "Аккаунт, игра или параметры изменились. Повторите запуск.",
                            );
                        }
                    } else {
                        self.notice("Файлы модуля Steam установлены.");
                    }
                }
            }
            Err(message) => {
                // A background failure must surface without dismissing an
                // unrelated dialog. A newer setup cancels the subscription.
                let free = |app: &Launcher| {
                    app.popup == D::None
                        && app.agreement.is_none()
                        && (!app.rt.couch.active || app.rt.couch.sheet.is_none())
                };
                if foreground || free(self) {
                    self.notice(message);
                } else {
                    self.rt.steam_setup_notice = Some(cx.observe_self(move |app, cx| {
                        if free(app) {
                            app.rt.steam_setup_notice = None;
                            app.notice(message);
                            cx.notify();
                        }
                    }));
                }
            }
        }
        cx.notify();
    }

    pub fn notice(&mut self, msg: &str) {
        self.rt.status = msg.into();
        self.popup = D::Notice;
    }
    pub fn open_link(&mut self, uri: String, cx: &mut Cx) {
        if !native::web_link(&uri) {
            self.notice("Ссылка недоступна.");
            return;
        }
        if uri == "https://store.steampowered.com/cart/"
            || uri.starts_with("https://store.steampowered.com/sub/")
            || uri.starts_with("https://store.steampowered.com/bundle/")
            || uri.starts_with("https://store.steampowered.com/app/")
            || (uri.starts_with("https://store.epicgames.com/")
                && (uri.contains("/p/") || uri.contains("/all-dlc/")))
        {
            self.rt.checkout = Some(Instant::now());
        }
        // Shell activation may pump Win32 messages. Never invoke it inside
        // GPUI's click dispatch or borrow the current window across the call.
        if matches!(self.popup, D::Prices(_)) {
            self.popup = D::None;
        }
        #[cfg(test)]
        {
            let _ = cx;
            self.rt.opened.push(uri);
        }
        #[cfg(not(test))]
        {
            let epic_login = (uri == crate::accounts::epic::LOGIN)
                .then_some(self.rt.egs.generation);
            let job = cx
                .background_executor()
                .spawn(async move { native::open(&uri) });
            cx.spawn(async move |weak, cx| {
                if !job.await {
                    let _ = weak.update(cx, |app, cx| {
                        if let Some(slot) = epic_login {
                            if !app.rt.login.active() || !app.rt.egs.waiting
                                || app.rt.egs.generation != slot
                            {
                                return;
                            }
                            app.rt.login.epic_error(slot, "Не удалось открыть браузер.");
                        } else {
                            app.notice("Не удалось открыть ссылку. Проверьте установку клиента.");
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }
    pub fn browse_external(&mut self, route: Route, cx: &mut Cx) {
        if matches!(
            route,
            Route::Epic(_) | Route::Deals | Route::Publisher(_) | Route::Free(_)
        ) && !self.region.includes(Store::Epic)
        {
            return;
        }
        let uri = match route {
            Route::Epic(i) => {
                let Some(g) = self.games.get(i) else {
                    return;
                };
                if !g.epic_slug.is_empty() {
                    library::search::epic_uri(&g.title, &g.epic_slug)
                } else if let Some((_, slug)) = self
                    .rt
                    .matches
                    .get(&g.uid)
                    .and_then(Option::as_ref)
                    .filter(|(_, s)| !s.is_empty())
                {
                    library::search::epic_uri(&g.title, slug)
                } else {
                    epic_product(g)
                }
            }
            Route::Article(id, n) => {
                let Some(story) = self.rt.news.get(&id).and_then(|v| v.get(n)) else {
                    return;
                };
                if !self.rt.hidden_steam.contains(&id) {
                    self.rt.article_source = None;
                    self.read_article(id, story.clone(), cx);
                }
                return;
            }
            Route::Deals => "https://store.epicgames.com/ru/free-games".into(),
            Route::Publisher(n) => {
                let Some(event) = self.rt.shop.as_ref().and_then(|p| p.events.get(n)) else {
                    return;
                };
                event.1.clone()
            }
            Route::Free(n) => {
                let Some(item) = self.rt.shop.as_ref().and_then(|p| p.epic.get(n)) else {
                    return;
                };
                if item.ends <= library::now()
                    || self.blocked(item.steam, &item.title)
                    || matches!(self.popup, D::Prices(i) if self.epic_giveaway(i) != Some(n))
                {
                    return;
                }
                item.url.clone()
            }
        };
        self.open_link(uri, cx);
    }
}
fn merge_license(games: &mut Vec<Game>, game: Game) -> (usize, bool) {
    let i = library::index(
        games,
        game.steam,
        &game.title,
        Store::Steam,
        game.uid.clone(),
    );
    let g = &mut games[i];
    let was_owned = g.owned;
    if g.owned {
        // An Epic or local install might be the sole match for an online-only title.
        // Keep its launch target, disk usage, favorite and shelf identity.
        g.steam = game.steam;
        if game.key != "custom" && (g.key == "custom" || g.key.starts_with("epic-")) {
            g.key = game.key;
        }
        g.time = g.time.max(game.time);
        g.recent = g.recent.max(game.recent);
        g.stamp = g.stamp.max(game.stamp);
        for source in game.sources {
            library::attach(g, source);
        }
    } else {
        *g = game;
    }
    (i, was_owned)
}

// A store preview and its newly acquired license can have different UIDs.
fn acquired_game(old: &Game, games: &[Game]) -> Option<usize> {
    if let Some(i) = model::epic_license_index(games, &old.epic_items) {
        return Some(i);
    }
    let owned = |g: &Game| {
        g.owned
            && g.store != Store::Local
            && (!old.uid.starts_with("store:epic-edition:")
                || (!old.epic_slug.is_empty()
                    && old.epic_slug == g.epic_slug
                    && g.available(Some(Store::Epic), false)))
            && g.accepts_offer(old.steam, &old.epic_items, &old.epic_slug)
    };
    if let Some(i) = games
        .iter()
        .position(|g| owned(g) && (g.uid == old.uid || (old.steam != 0 && old.steam == g.steam)))
    {
        return Some(i);
    }
    let mut candidates = games.iter().enumerate().filter(|(_, g)| {
        owned(g)
            && (old.steam == 0 || g.steam == 0)
            && if !old.epic_slug.is_empty() && !g.epic_slug.is_empty() {
                old.epic_slug == g.epic_slug
            } else {
                g.matches_name(&old.title) || old.matches_name(&g.title)
            }
    });
    let (i, _) = candidates.next()?;
    candidates.next().is_none().then_some(i)
}

// A metadata match gives us artwork and news only. It never grants ownership
// or changes the executable/launcher selected by the user.
fn apply_metadata(g: &mut Game, id: u32) {
    g.steam = id;
    if g.key == "custom" || g.key.starts_with("epic-") || g.key.starts_with("store-") {
        g.key = art::register(format!("steam-{id}"), Default::default());
    }
}
fn epic_product(g: &Game) -> String {
    let slug = match g.key {
        "dbd" => "dead-by-daylight",
        "alan-wake" => "alan-wake",
        "aw2" => "alan-wake-2",
        "fortnite" => "fortnite",
        "cyberpunk" => "cyberpunk-2077",
        "rdr2" => "red-dead-redemption-2",
        "gta" => "grand-theft-auto-v",
        _ => g.epic_slug.as_str(),
    };
    library::search::epic_uri(&g.title, slug)
}

fn valid_file(p: &std::path::Path) -> bool {
    p.is_absolute() && p.extension().is_some_and(|v| v.eq_ignore_ascii_case("exe")) && p.is_file()
}

#[cfg(test)]
mod tests {
    use super::{Launcher, Runtime, Store, D};
    use gpui::{prelude::*, TestAppContext};
    use std::time::Instant;

    #[gpui::test]
    fn single_store_checkout_never_waits_for_the_other_store(cx: &mut TestAppContext) {
        use crate::{library, studio::Route};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.games.clear();
            let epic = library::append_game(&mut a.games, 0, "Orbit", Store::Epic, "orbit".into());
            a.games[epic].epic_slug = "orbit-deluxe/home".into();
            let steam = library::append_game(&mut a.games, 74, "Nova", Store::Steam, "nova".into());
            // Both lookups are useful in the two-store view. A store can be
            // disconnected while that view still has pending title searches.
            a.region = library::Region::default();
            assert!(a.needs_counterpart(&a.games[epic]));
            assert!(a.needs_counterpart(&a.games[steam]));
            let old_epic = a.begin_counterpart(epic);
            let old_steam = a.begin_counterpart(steam);
            assert!(a.waiting_for_store(epic) && a.waiting_for_store(steam));

            a.region = library::Region::for_store(Store::Epic);
            assert!(!a.needs_counterpart(&a.games[epic]));
            assert!(!a.waiting_for_store(epic));
            assert!(!a.finish_counterpart(&old_epic, (73, "orbit-classic".into())));
            assert_eq!(a.stores(epic), (0, true));
            a.browse_external(Route::Epic(epic), cx);
            assert_eq!(
                a.rt.opened,
                ["https://store.epicgames.com/ru/p/orbit-deluxe"]
            );
            assert!(a.rt.checkout.is_some());

            a.region = library::Region::for_store(Store::Steam);
            assert!(!a.needs_counterpart(&a.games[steam]));
            assert!(!a.waiting_for_store(steam));
            assert!(!a.finish_counterpart(&old_steam, (74, "nova".into())));
            assert_eq!(a.stores(steam), (74, false));
            assert!(a.games.iter().all(|g| !g.owned && g.sources.is_empty()));
        });
    }

    #[gpui::test]
    fn epic_only_waits_for_a_missing_route_until_an_exact_url_arrives(cx: &mut TestAppContext) {
        use crate::library;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.region = library::Region::for_store(Store::Epic);
            let i = library::append_game(&mut a.games, 0, "Orbit", Store::Epic, "orbit".into());
            assert!(a.needs_counterpart(&a.games[i]));
            let pending = a.begin_counterpart(i);
            assert!(a.waiting_for_store(i));
            a.games[i].epic_slug = "orbit--deluxe".into();
            assert!(!a.waiting_for_store(i));
            assert!(a.finish_counterpart(&pending, (0, "orbit".into())));
            assert_eq!(a.epic_product_slug(i), "orbit--deluxe");
            assert!(!a.needs_counterpart(&a.games[i]));
            assert!(!a.games[i].owned && a.games[i].sources.is_empty());
        });
    }

    #[gpui::test]
    fn exact_search_click_wins_over_a_pending_title_match(cx: &mut TestAppContext) {
        use crate::{library::search::Match, studio::Product};
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games.clear();
            a.rt.results.rows.push(Match {
                title: "Orbit".into(),
                epic: true,
                epic_slug: "orbit-classic".into(),
                ..Default::default()
            });
            let i = a.resolve_product(Product::Search(0)).unwrap();
            let lookup = a.begin_counterpart(i);
            assert!(a.waiting_for_store(i));
            let art = a.games[i].key;
            a.rt.results.rows[0].ambiguous = true;
            assert_eq!(a.resolve_product(Product::Search(0)), Some(i));
            assert!(!a.finish_counterpart(&lookup, (73, "orbit-classic".into())));
            assert_eq!(a.stores(i), (0, true));
            assert_eq!(a.games[i].key, art);
            assert_eq!(a.epic_product_slug(i), "orbit-classic");
            assert!(!a.waiting_for_store(i));
            assert_eq!(a.rt.matches[&lookup.uid], Some((0, "orbit-classic".into())));
        });
    }

    #[gpui::test]
    fn counterpart_replies_require_the_pending_request_and_current_edition(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games.clear();
            let i = crate::library::index(&mut a.games, 0, "Orbit", Store::Epic, "orbit".into());
            a.games[i].epic_slug = "orbit-deluxe".into();
            let old = a.begin_counterpart(i);
            a.rt.matches.clear();
            let newer = a.begin_counterpart(i);
            assert!(!a.finish_counterpart(&old, (12, "orbit-deluxe".into())));
            assert!(a.waiting_for_store(i));
            assert!(a.finish_counterpart(&newer, (13, "orbit-classic".into())));
            assert_eq!(a.stores(i), (0, true));
            assert_eq!(a.games[i].key, "custom");
            assert!(!a.waiting_for_store(i));

            let changed = a.begin_counterpart(i);
            a.games[i].epic_items.push("ns:new".into());
            assert!(a.finish_counterpart(&changed, (14, "orbit-deluxe".into())));
            assert!(!a.rt.matches.contains_key(&changed.uid));
            assert_eq!(a.games[i].steam, 0);

            let accepted = a.begin_counterpart(i);
            assert!(a.finish_counterpart(&accepted, (15, "orbit-deluxe/home".into())));
            assert_eq!(a.stores(i), (15, true));
            assert_eq!(a.games[i].key, "steam-15");
            assert!(!a.finish_counterpart(&old, (12, "orbit-deluxe".into())));
            assert_eq!(a.games[i].steam, 15);
            assert!(a.rt.counterpart_requests.is_empty());
        });
    }

    #[gpui::test]
    fn library_news_refreshes_only_for_changed_public_sources(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            let uid = a.games[i].uid.clone();
            for game in &mut a.games {
                game.owned = false;
            }
            a.rt.prefs.hide_library_news = false;
            assert!(a.library_news_requests().is_none());
            a.games[i].owned = true;
            a.games[i].steam = 1091500;
            a.games[i].store = Store::Steam;
            a.refresh_hidden();
            let requests = a.library_news_requests().unwrap();
            assert_eq!(requests.steam, vec![(uid.clone(), 1091500)]);
            a.rt.feed_at = Some(Instant::now());
            a.refresh_hidden();
            assert!(a.library_news_requests().is_none());
            a.rt.prefs.private.insert(uid.clone());
            a.refresh_hidden();
            assert!(a.library_news_requests().is_none());
            assert!(a.rt.feed_sources.is_empty());
            a.rt.prefs.private.remove(&uid);
            a.refresh_hidden();
            assert!(a.library_news_requests().is_some());
        });
    }

    #[gpui::test]
    fn overlay_album_is_bound_to_the_actual_game_and_steam_session(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            let uid = a.games[i].uid.clone();
            let id = a.games[i].steam;
            let rt = &mut a.rt;
            assert!(!rt.active_capture_owner(id, &uid));
            rt.playing.insert(uid.clone());
            assert!(!rt.active_capture_owner(id, &uid));
            rt.steam_launches
                .insert(uid.clone(), (id, rt.accounts.steam[0].generation));
            assert!(!rt.active_capture_owner(id, &uid));
            rt.steam_launches
                .insert(uid.clone(), (id, rt.steam.generation));
            assert!(rt.active_capture_owner(id, &uid));
            assert!(!rt.active_capture_owner(id + 1, &uid));
            rt.steam_game = id;
            rt.client_steam_user = rt.user as u32 + 1;
            assert!(!rt.active_capture_owner(id, &uid));
            rt.end_launch(&uid);
            assert!(rt.steam_launches.is_empty());
            assert!(!rt.active_capture_owner(id, &uid));
            rt.client_steam_user = rt.user as u32;
            assert!(rt.active_capture_owner(id, &uid));
            rt.steam.licenses_changing = true;
            assert!(!rt.active_capture_owner(id, &uid));
        });
    }

    #[gpui::test]
    fn visibility_tracks_owner_privacy_and_client_handoff(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            let uid = a.games[i].uid.clone();
            let id = a.games[i].steam;
            let profile = a.rt.profile_key;
            let main = a.rt.steam.generation;
            let second = a.rt.accounts.steam[0].generation;
            assert!(a.can_share_playing(id, main, profile, &uid));
            assert!(!a.can_share_playing(id, second, profile, &uid));
            a.rt.prefs.steam_playing = crate::library::GamePresence::LaunchOwner;
            assert!(a.can_share_playing(id, second, profile, &uid));
            a.rt.prefs.private.insert(uid.clone());
            assert!(!a.can_share_playing(id, second, profile, &uid));
            a.rt.prefs.private.clear();
            a.rt.steam_game = id;
            a.rt.client_steam_user = profile as u32;
            assert!(!a.rt.other_steam_user(id, a.rt.steam.id));
            assert!(a.rt.other_steam_user(id, a.rt.accounts.steam[0].id));
            assert!(!a.rt.other_steam_user(id + 1, a.rt.accounts.steam[0].id));
            a.rt.accounts.steam[0].licenses_changing = true;
            assert!(!a.can_share_playing(id, second, profile, &uid));
        });
    }

    #[gpui::test]
    fn game_watch_does_not_depend_on_a_live_row_or_leak_into_a_new_profile(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.rt.profile_key = 42;
            let key = "game-not-in-catalog";
            assert!(a.record_session_tick(42, key, 100, 1, true, false));
            assert!(!a.record_session_tick(42, key, 105, 5, false, false));
            assert!(a.record_session_tick(42, key, 110, 5, false, true));
            assert_eq!(a.rt.prefs.played[key].seconds, 11);
            assert_eq!(a.rt.prefs.played[key].sessions, 1);
            a.rt.profile_key = 41;
            assert!(!a.record_session_tick(42, key, 116, 6, false, false));
            assert_eq!(a.rt.prefs.played[key].seconds, 11);
        })
    }

    #[gpui::test]
    fn stale_play_never_launches_or_repairs_a_marked_copy(cx: &mut TestAppContext) {
        use crate::{
            accounts::epic::{GameLicense, Library},
            model::{Launch, Target},
        };
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let uid = a.games[i].uid.clone();
            a.rt = Runtime::default();
            let _rx = a.rt.steam.test_update_catalog(7, 1);
            a.rt.egs.id = "a".repeat(32);
            a.rt.egs.generation = 56;
            a.rt.egs.library = Some(std::sync::Arc::new(Library {
                id: a.rt.egs.id.clone(),
                games: vec![GameLicense {
                    app: "test-app".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }));
            a.rt.profile_key = a.rt.selected_profile_key();
            a.games[i].owned = true;
            a.games[i].drive = 'D';
            a.execute(usize::MAX, cx);
            for target in [Target::Steam(7), Target::Epic("test-app".into())] {
                let source = Launch {
                    target: target.clone(),
                    dir: r"D:\Games\Test".into(),
                    bytes: 42,
                };
                a.games[i].sources = vec![source.clone()];
                a.rt.repair.insert((target.clone(), source.dir.clone()));
                for mode in [None, Some("alternate".to_owned())] {
                    a.rt.prefs
                        .launch_settings
                        .entry(crate::install::key(&target))
                        .or_default()
                        .mode = mode;
                    a.popup = D::None;
                    a.execute(i, cx);
                    assert!(a.popup == D::Notice && a.rt.status == super::REPAIR_REQUIRED);
                    assert!(a.rt.playing.is_empty() && a.rt.starting.is_empty());
                    assert!(a.rt.pending.is_empty() && a.rt.transfers.is_empty());
                    assert!(a.rt.opened.is_empty() && !a.rt.prefs.played.contains_key(&uid));
                }
                // A scan cannot stop an existing process or enter repair for it.
                a.rt.playing.insert(uid.clone());
                a.popup = D::None;
                a.execute_selected(i, cx);
                assert!(a.popup == D::None && a.rt.playing.remove(&uid));
                assert!(a.rt.transfers.is_empty());
            }
        });
    }

    #[gpui::test]
    fn steam_invite_checks_the_invited_copy_even_when_epic_is_primary(cx: &mut TestAppContext) {
        use crate::{
            library::{downloads::Transfer, select},
            model::{Launch, Target},
        };
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            let game = &mut a.games[i];
            game.steam = 7;
            game.owned = true;
            let epic = Launch {
                target: Target::Epic("test-app".into()),
                dir: r"D:\Epic\game".into(),
                bytes: 42,
            };
            let steam = Launch {
                target: Target::Steam(7),
                dir: r"D:\Steam\game".into(),
                bytes: 42,
            };
            game.sources = vec![epic.clone(), steam.clone()];
            select(game, 0);
            a.rt.transfers = vec![Transfer::pending(epic.target, "Epic".into(), Some('D'))];
            let invited = |a: &Launcher| {
                a.steam_invite_source(&a.games[i], 7)
                    .is_some_and(|s| s.dir == steam.dir && s.target == steam.target)
            };
            assert_eq!(a.transfer_for(&a.games[i]), Some(0));
            assert!(invited(a));
            a.rt.repair
                .insert((steam.target.clone(), steam.dir.clone()));
            assert!(!invited(a));
            a.rt.repair.clear();
            assert!(a.steam_invite_source(&a.games[i], 8).is_none());
            // Steam starts updating after the invitation was displayed.
            a.rt.transfers[0].target = steam.target.clone();
            assert_eq!(a.transfer_for(&a.games[i]), None);
            assert!(!invited(a));
            a.rt.transfers.clear();
            a.games[i].sources[0].dir.clear();
            select(&mut a.games[i], 0);
            assert!(!a.games[i].installed());
            assert!(invited(a));
            a.games[i].sources[1].dir.clear();
            assert!(!invited(a));
        })
    }

    #[gpui::test]
    fn xbox_launcher_finishes_only_its_request_after_a_profile_switch(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let uid = "launcher";
            a.rt.profile_key = 12;
            a.rt.starting.insert(uid.into());
            a.rt.pending.insert(uid.into(), 7);
            a.rt.status = "current".into();
            a.finish_xbox_launcher(uid, 6, 12, false);
            assert!(a.rt.starting.contains(uid));
            assert_eq!(a.rt.pending.get(uid), Some(&7));
            a.finish_xbox_launcher(uid, 7, 11, false);
            assert!(!a.rt.starting.contains(uid));
            assert!(!a.rt.pending.contains_key(uid));
            assert_eq!(a.rt.status, "current");
        });
    }

    #[gpui::test]
    fn pending_epic_start_cannot_outlive_a_change_of_source_or_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            let uid = a.games[i].uid.clone();
            a.games[i].owned = true;
            let src = crate::model::Launch {
                target: crate::model::Target::Epic("test-app".into()),
                dir: r"D:\Library\game".into(),
                bytes: 123,
            };
            a.games[i].sources = vec![src.clone()];
            a.rt.profile_key = 42;
            a.rt.steam.id = Some(42);
            assert!(a.epic_launch_current(42, &uid, &src));
            assert!(!a.epic_launch_current(43, &uid, &src));
            a.rt.steam.id = Some(43);
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.rt.steam.id = Some(42);
            a.rt.starting.insert(uid.clone());
            a.rt.playing.insert(uid.clone());
            assert!(a.epic_launch_current(42, &uid, &src));
            a.rt.repair
                .insert((src.target.clone(), r"D:\Library\other".into()));
            assert!(a.epic_launch_current(42, &uid, &src));
            a.rt.repair.insert((src.target.clone(), src.dir.clone()));
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.rt.repair.clear();
            a.rt.transfers
                .push(crate::library::downloads::Transfer::pending(
                    src.target.clone(),
                    "Epic".into(),
                    Some('D'),
                ));
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.rt.transfers.clear();
            assert!(a.epic_launch_current(42, &uid, &src));
            a.rt.external_games.insert(crate::native::activity_index::Source::new(&uid, &src));
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.rt.external_games.clear();
            let mut other = src.clone();
            other.target = crate::model::Target::Steam(7);
            a.games[i].sources.push(other.clone());
            a.games[i].drive = '-';
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.games[i].drive = 'D';
            assert!(a.epic_launch_current(42, &uid, &src));
            a.games[i].sources.pop();
            a.games[i].sources.insert(0, other);
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.games[i].sources.remove(0);
            a.games[i].sources[0].dir.push("moved");
            assert!(!a.epic_launch_current(42, &uid, &src));
            a.games[i].sources[0] = src.clone();
            a.rt.prefs.hidden.insert(uid.clone());
            assert!(!a.epic_launch_current(42, &uid, &src));
        })
    }

    #[test]
    fn price_refresh_preserves_media_and_does_not_invalidate_newer_or_unrelated_quotes() {
        use crate::library::network::{Offer, Storefront};
        use crate::product_data::{Details, Media};
        use std::{sync::Arc, time::Duration};
        let mut rt = Runtime::default();
        let before = Instant::now() - Duration::from_secs(30);
        let since = Instant::now();
        rt.product_pending.insert("s-5".into(), before);
        rt.product_pending.insert("s-6".into(), since);
        rt.product_pending.insert("e-example".into(), before);
        for id in [5, 6] {
            rt.product_data.insert(
                id,
                Arc::new(Details {
                    price: "15 USD".into(),
                    media: vec![Media::default()],
                    ..Default::default()
                }),
            );
        }
        rt.epic_products.insert(
            "example".into(),
            Arc::new(Details {
                epic_price: Some("12 USD".into()),
                ..Default::default()
            }),
        );
        rt.shop = Some(Storefront {
            complete: true,
            offers: vec![Offer {
                id: 5,
                name: "Example".into(),
                cost: "10 USD".into(),
                sale: 50,
                epic: true,
                cover: "custom",
                poster: None,
                intro: String::new(),
                tags: Vec::new(),
            }],
            ..Default::default()
        });
        let empty = Storefront {
            complete: true,
            ..Default::default()
        };
        assert!(!Runtime::shop_has_games(&empty));
        assert!(!rt.accept_shop_snapshot(&empty));
        let mut partial = rt.shop.clone().unwrap();
        partial.complete = false;
        assert!(!rt.accept_shop_snapshot(&partial));
        partial.complete = true;
        assert!(rt.accept_shop_snapshot(&partial));
        rt.invalidate_shop_quotes(since);
        assert!(!rt.current_quote(before) && rt.current_quote(since));
        assert!(rt.product_data[&5].price.is_empty());
        assert_eq!(rt.product_data[&5].media.len(), 1);
        assert_eq!(rt.product_data[&6].price, "15 USD");
        assert_eq!(
            rt.epic_products["example"].epic_price.as_deref(),
            Some("12 USD")
        );
        rt.shop.as_mut().unwrap().epic_prices.insert(
            "example".into(),
            crate::library::network::EpicPrice {
                title: "example".into(),
                label: "8 USD".into(),
                ..Default::default()
            },
        );
        for (name, stamp) in [("older", before), ("newer", since)] {
            rt.product_pending.insert(format!("e-{name}"), stamp);
            rt.epic_products.insert(
                name.into(),
                Arc::new(Details {
                    epic_quote_rejected: true,
                    ..Default::default()
                }),
            );
        }
        rt.invalidate_shop_quotes(since);
        assert!(rt.epic_products["example"].epic_price.is_none());
        assert!(!rt.epic_products["older"].epic_quote_rejected);
        assert!(rt.epic_products["newer"].epic_quote_rejected);
    }

    #[gpui::test]
    fn recommendations_expire_when_an_active_session_changes_even_under_the_same_profile(
        cx: &mut TestAppContext,
    ) {
        use crate::accounts::epic::Library;
        use std::sync::Arc;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.rt.session = 4;
            a.rt.profile_key = 12;
            a.rt.steam.id = Some(12);
            a.rt.egs.id = "abababababababababababababababab".into();
            a.rt.egs.library = Some(Arc::new(Library {
                id: a.rt.egs.id.clone(),
                ..Default::default()
            }));
            assert!(a.shop_profile_ready() && a.shop_audience().epic.is_none());
            let session = Arc::new(egs_api::EpicGames::new());
            a.rt.egs.session = Some(session.clone());
            a.sync_shop_audience();
            let original = a.shop_ticket();
            assert!(original.audience.epic.is_some());
            a.rt.shop_refresh = true;
            a.rt.shop = Some(Default::default());
            a.rt.egs.session = None;
            a.sync_shop_audience();
            assert!(a.rt.shop.is_none() && !a.rt.shop_refresh && a.shop_expired());
            a.rt.egs.session = Some(session);
            a.sync_shop_audience();
            a.rt.shop_refresh = true;
            assert!(!a.finish_shop_refresh(original, true));
            assert!(a.rt.shop_refresh && a.rt.shop_updated.is_none());
            a.rt.steam.id = Some(13);
            assert!(!a.shop_profile_ready());
        });
    }

    #[gpui::test]
    fn sync_while_playing_defers_one_forced_scan_until_last_game_exits(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.demo = false;
            let (wake, requests) = async_channel::bounded(1);
            a.rt.library_wake = Some(wake);
            a.rt.steam.id = Some(42);
            a.rt.user = 42;
            a.rt.profile_key = 42;
            a.rt.library_owners = a.rt.catalog_owners();
            a.rt.session = 3;
            a.rt.fingerprint = 123;
            a.rt.loading = false;
            a.popup = D::Profile;
            a.rt.playing.insert("first".into());
            a.rt.playing.insert("second".into());
            a.sync(cx);
            a.sync(cx);
            assert!(a.popup == D::Profile && !a.rt.loading);
            assert_eq!(a.rt.fingerprint, 0);
            a.rt.end_launch("second");
            assert!(requests.is_empty());
            a.rt.end_launch("first");
            assert_eq!(requests.try_recv(), Ok(()));
            a.rt.end_launch("first");
            assert!(requests.is_empty());
            a.popup = D::None;
            assert_eq!(a.refresh_ticket().unwrap().2, 0);
        });
    }

    #[gpui::test]
    fn same_profile_catalog_arrivals_share_one_background_scan(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            // Use an isolated wake queue. No native watcher or profile access.
            a.demo = true;
            let (wake, requests) = async_channel::bounded(1);
            a.rt.library_wake = Some(wake);
            a.rt.steam.id = Some(42);
            a.rt.user = 42;
            a.rt.profile_key = 42;
            a.rt.library_owners = a.rt.catalog_owners();
            a.rt.session = 3;
            a.rt.fingerprint = 123;
            a.rt.loading = false;
            a.scroll = 245.;
            a.target = a.scroll;
            let ticket = a.refresh_ticket().unwrap();
            for _ in 0..2 {
                a.rt.revision += 1;
                a.sync_account(cx);
                assert!(!a.rt.loading && !a.changing_profile());
                assert_eq!((a.scroll, a.target), (245., 245.));
            }
            assert_ne!(a.refresh_ticket(), Some(ticket));
            assert_eq!(a.rt.fingerprint, 0);
            assert_eq!(requests.try_recv(), Ok(()));
            assert!(requests.is_empty());

            let pending = a.refresh_ticket().unwrap();
            a.rt.revision += 1;
            assert!(!a.accept_scan(pending));
            assert_eq!(requests.try_recv(), Ok(()));
            assert!(a.accept_scan(a.refresh_ticket().unwrap()));
            assert!(requests.is_empty());
            a.popup = D::Profile;
            assert!(!a.accept_scan(pending));
            assert!(requests.is_empty());
            a.popup = D::None;

            // Boot and identity changes must still take the foreground path.
            a.rt.boot.started = Some(Instant::now());
            a.sync_account(cx);
            assert!(requests.is_empty());
            a.rt.boot = Default::default();
            a.rt.egs.id = "a".repeat(32);
            a.sync_account(cx);
            assert!(requests.is_empty());
            a.rt.egs.id.clear();
            a.rt.steam.id = Some(43);
            a.sync_account(cx);
            assert!(requests.is_empty());
        });
    }

    #[gpui::test]
    fn recent_games_reuse_the_order_until_a_rank_or_visibility_changes(cx: &mut TestAppContext) {
        use crate::{library, studio::HomeTab};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.games.clear();
            for name in ["Alpha", "Beta", "Delta", "Alpha Deluxe Edition"] {
                let i = library::append_game(&mut a.games, 0, name, Store::Local, name.to_owned());
                let g = &mut a.games[i];
                g.owned = true;
                g.stamp = 1;
                g.drive = '-';
                g.time = 1;
            }
            let recent = |a: &Launcher| a.home_ids(HomeTab::Recent, 0);
            a.rt.prefs.hidden.insert("Alpha".into());
            a.refresh_hidden();
            assert_eq!(recent(a), [1, 2]);
            let sorts = a.rt.recent_order.borrow().sorts;
            for _ in 0..5 {
                a.games[2].time += 1;
                assert_eq!(recent(a), [1, 2]);
            }
            assert_eq!(a.rt.recent_order.borrow().sorts, sorts);
            a.games[2].drive = 'D';
            assert_eq!(recent(a), [2, 1]);
            a.games[1].stamp = 99;
            assert_eq!(recent(a), [1, 2]);
            a.rt.playing.insert("Delta".into());
            assert_eq!(recent(a), [2, 1]);
            a.rt.prefs.private.insert("Delta".into());
            assert_eq!(recent(a), [1]);
            a.games[3].title = "Other".into();
            assert_eq!(recent(a), [1, 3]);
            a.rt.blocked_names.insert("other".into());
            assert_eq!(recent(a), [1]);
            a.rt.prefs.hidden.clear();
            a.refresh_hidden();
            assert_eq!(recent(a), [1, 0, 3]);
            a.games.truncate(1);
            assert_eq!(recent(a), [0]);
        });
    }

    #[gpui::test]
    fn library_rebuild_keeps_order_across_large_automatic_and_manual_shelves(
        cx: &mut TestAppContext,
    ) {
        use crate::library::{self, SavedShelf};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let mut r = library::Report {
                user: 42,
                ..Default::default()
            };
            for i in 0..10_000 {
                library::append_game(&mut r.games, 0, "Game", Store::Local, format!("game-{i}"));
                r.games[i].owned = true;
            }
            let mut order: Vec<_> = (0..5_000).rev().map(|n| format!("game-{n}")).collect();
            order.extend(["game-205".into(), "missing".into()]);
            r.prefs.groups = vec![
                SavedShelf {
                    name: "Все игры".into(),
                    special: 2,
                    items: order,
                    ..Default::default()
                },
                SavedShelf {
                    name: "КООП".into(),
                    items: vec!["game-205".into(), "game-22".into(), "game-205".into()],
                    ..Default::default()
                },
            ];
            a.apply_report(r);
            let all = a.studio.shelves.iter().find(|s| s.special == 2).unwrap();
            assert!(all
                .items
                .iter()
                .copied()
                .eq((0..5_000).rev().chain(5_000..10_000)));
            let manual = a.studio.shelves.iter().find(|s| s.special == 0).unwrap();
            assert_eq!(manual.items, [205, 22]);

            for (i, g) in a.games.iter_mut().enumerate() {
                g.stamp = ((i * 3_571) % 9_931) as u64;
            }
            let recent = a.featured();
            let sorted = a.rt.recent_order.borrow().sorts;
            for _ in 0..3 {
                assert_eq!(a.featured(), recent);
            }
            assert_eq!(a.rt.recent_order.borrow().sorts, sorted);
            assert!(recent.windows(2).all(|pair| {
                let (i, j) = (pair[0], pair[1]);
                a.games[i].stamp > a.games[j].stamp
                    || (a.games[i].stamp == a.games[j].stamp && i < j)
            }));
        });
    }

    #[gpui::test]
    fn background_catalog_preserves_home_selection_motion_and_recommendations(
        cx: &mut TestAppContext,
    ) {
        use crate::{library, P};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let report = |user, newer: bool| {
                let mut games = library::catalog();
                for (id, stamp) in [("added", 3), ("active", 2), ("other", 1)] {
                    if id == "added" && !newer {
                        continue;
                    }
                    let i = library::append_game(&mut games, 0, id, Store::Local, id.to_owned());
                    games[i].owned = true;
                    games[i].stamp = stamp;
                }
                library::Report {
                    user,
                    games,
                    ..Default::default()
                }
            };
            a.apply_report(report(42, false));
            a.page = P::Home;
            a.studio.shown_page = Some(P::Home);
            assert_eq!(a.games[a.current()].uid, "active");
            let other = a.featured()[1];
            a.studio.banner = Some((other, 0.4));
            a.studio.home_motion.offset = -0.25;
            a.scroll = 170.;
            a.target = 170.;
            let deck = a.rt.curation.get_mut();
            deck.choose(P::Home, 0, 0, true, &[("keep".into(), 1)], 1, false);
            assert!(deck.is_presented(P::Home, "keep"));

            a.apply_report(report(42, true));
            assert_eq!(a.games[a.current()].uid, "active");
            assert_eq!(a.slide, 1);
            assert_eq!(a.studio.home_motion.offset, -0.25);
            assert_eq!(a.games[a.studio.banner.unwrap().0].uid, "other");
            assert_eq!((a.scroll, a.target), (170., 170.));
            assert!(a.rt.curation.get_mut().is_presented(P::Home, "keep"));

            a.apply_report(report(43, true));
            assert_eq!((a.slide, a.scroll, a.target), (0, 0., 0.));
            assert!(a.studio.banner.is_none());
            assert!(!a.rt.curation.get_mut().is_presented(P::Home, "keep"));
        });
    }

    #[gpui::test]
    fn artwork_survives_rescans_but_missing_images_and_other_profiles_use_originals(
        cx: &mut TestAppContext,
    ) {
        use crate::{art::Kind, library};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let report = |key| library::Report {
                user: 42,
                profile_key: key,
                games: library::catalog(),
                ..Default::default()
            };
            let mut first = report(42);
            let uid = first.games[0].uid.clone();
            let original = first.games[0].key;
            let missing = [Some("0".repeat(64)), None, None, None];
            first.prefs.artwork.insert(uid.clone(), missing.clone());
            first.games[0].artwork = [Some("stale"); 4];
            a.apply_report(first);
            assert_eq!(a.rt.prefs.artwork[&uid], missing);
            assert_eq!(a.games[0].key, original);
            for kind in [Kind::Cover, Kind::Hero, Kind::Logo, Kind::AppIcon(42)] {
                assert_eq!(a.games[0].library_art(kind), original);
            }

            a.apply_report(report(42));
            assert_eq!(a.rt.prefs.artwork[&uid], missing);
            let mut other = report(43);
            other.games[0].artwork = [Some("previous-profile"); 4];
            a.apply_report(other);
            assert!(a.rt.prefs.artwork.is_empty());
            assert_eq!(a.games[0].artwork, [None; 4]);
            assert_eq!(a.games[0].library_art(Kind::Cover), original);
        });
    }

    #[gpui::test]
    fn profile_change_forgets_search_terms_before_another_lookup(cx: &mut TestAppContext) {
        use crate::{library, P};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let report = |user, profile_key| library::Report {
                user,
                profile_key,
                games: library::catalog(),
                ..Default::default()
            };
            a.apply_report(report(10, 10));
            for (user, profile_key) in [(10, 11), (12, 12)] {
                a.goto(P::Friends);
                a.friends_filter = Some(Store::Steam);
                a.preview_friend_search("private name");
                a.query = "#папка:личное".into();
                a.store_query = "private query".into();
                a.select_all = true;
                a.studio.from_search = true;
                a.apply_report(report(a.rt.user, a.rt.profile_key));
                assert!(!a.query.is_empty() && !a.store_query.is_empty());
                let rev = a.rt.lookup_revision;
                a.apply_report(report(user, profile_key));
                assert!(a.query.is_empty() && a.store_query.is_empty());
                assert!(a.friend_search.is_none() && a.friends_filter.is_none());
                assert!(!a.editing && !a.select_all && !a.studio.from_search);
                assert!(a.rt.lookup_revision > rev && !a.rt.searching);
            }
        });
    }

    #[gpui::test]
    fn disabling_a_store_drops_old_sales_and_checkout_routes(cx: &mut TestAppContext) {
        use crate::{library, studio::Route, P};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let mut games = library::catalog();
            let old = library::index(
                &mut games,
                0,
                "Exclusive Test",
                Store::Epic,
                "epic:test-exclusive".into(),
            );
            a.games = games;
            a.rt.user = 22;
            a.rt.profile_key = 22;
            a.rt.session = 1;
            a.page = P::Game(old);
            a.history = vec![
                (P::Home, 0., None),
                (P::Sale(Store::Epic), 12., None),
                (P::Shop, 0., None),
            ];
            a.apply_report(library::Report {
                user: 22,
                profile_key: 22,
                region: library::Region::for_store(Store::Steam),
                games: library::catalog(),
                ..Default::default()
            });
            assert!(!matches!(a.page, P::Game(_)));
            assert!(!a
                .history
                .iter()
                .any(|entry| matches!(entry.0, P::Sale(Store::Epic))));
            a.browse_external(Route::Deals, cx);
            a.browse_external(Route::Epic(old), cx);
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn offer_expiry_survives_failed_refresh_without_overriding_retry(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.sync_shop_audience();
            let at = crate::library::now();
            let mut page = crate::library::network::Storefront {
                upcoming: Some((at - 1, None)),
                ..Default::default()
            };
            page.refresh_offers(at - 2);
            a.rt.shop = Some(page);
            assert!(a.shop_expired());
            assert!(a.expire_shop_offers());
            assert!(a.shop_expired());
            a.rt.shop_refresh = true;
            let ticket = a.shop_ticket();
            assert!(!a.shop_expired());
            assert!(a.finish_shop_refresh(ticket, false));
            assert!(!a.expire_shop_offers());
            assert!(!a.shop_expired());
            a.rt.shop_retry = Some(Instant::now());
            assert!(a.shop_expired());
        });
    }

    #[gpui::test]
    fn epic_shop_refresh_ignores_stale_sessions_and_retries_partial_data(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.rt.user = 0;
            a.rt.profile_key = crate::library::epic_profile_key("first");
            a.region = crate::library::Region::for_store(Store::Epic);
            a.rt.shop_refresh = true;
            let first = a.shop_ticket();
            a.rt.profile_key = crate::library::epic_profile_key("second");
            assert!(!a.finish_shop_refresh(first, true));
            let previous_market = a.shop_ticket();
            a.region = Default::default();
            assert!(!a.finish_shop_refresh(previous_market, true));
            a.region = crate::library::Region::for_store(Store::Epic);
            let stale = a.shop_ticket();
            a.rt.shop_generation += 1;
            assert!(!a.finish_shop_refresh(stale, true));
            assert!(a.rt.shop_refresh && a.rt.shop_updated.is_none());

            let current = a.shop_ticket();
            assert!(a.finish_shop_refresh(current, false));
            assert!(!a.rt.shop_refresh && a.rt.shop_updated.is_none());
            assert!(a.rt.shop_retry.is_some() && !a.shop_expired());
            a.rt.shop_retry = Some(Instant::now());
            assert!(a.shop_expired());

            a.rt.shop_generation += 1;
            a.rt.shop_refresh = true;
            let retry = a.shop_ticket();
            assert!(!a.shop_expired());
            assert!(a.finish_shop_refresh(retry, true));
            assert!(!a.rt.shop_refresh && a.rt.shop_updated.is_some());
            assert!(a.rt.shop_retry.is_none() && !a.shop_expired());
        });
    }

    #[gpui::test]
    fn local_search_enrichment_respects_connected_stores(cx: &mut TestAppContext) {
        use crate::library::{search, Region};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let mut game = crate::library::catalog()
                .into_iter()
                .find(|g| g.steam > 0)
                .unwrap();
            let id = game.steam;
            let title = game.title.clone();
            game.owned = true;
            game.store = Store::Epic;
            game.sources.clear();
            a.games = vec![game];
            a.store_query = title.clone();
            let mut results = search::Results {
                rows: vec![search::Match {
                    title,
                    epic: true,
                    ..Default::default()
                }],
                ..Default::default()
            };
            a.region = Region::for_store(Store::Epic);
            a.merge_local_search(&mut results);
            assert!(results.rows[0].steam.is_none());
            a.region = Region::default();
            a.merge_local_search(&mut results);
            assert_eq!(results.rows[0].steam.as_ref().unwrap().0, id);
            results.rows[0].epic = false;
            a.region = Region::for_store(Store::Steam);
            a.merge_local_search(&mut results);
            assert!(!results.rows[0].epic);
            a.region = Region::default();
            a.merge_local_search(&mut results);
            assert!(results.rows[0].epic && results.rows.len() == 1);
            a.rt.search_catalog = Some(search::Results::default());
            a.reapply_search();
            assert!(a.rt.results.rows.iter().any(|r| r.epic));
            a.rt.prefs.private.insert(a.games[0].uid.clone());
            a.reapply_search();
            assert!(a.rt.results.rows.is_empty());
            assert!(a.rt.search_catalog.as_ref().unwrap().rows.is_empty());
        });
    }

    #[gpui::test]
    fn epic_checkout_tracks_the_catalog_item_across_editions(cx: &mut TestAppContext) {
        use crate::{
            library,
            model::*,
            studio::{Product, Route},
            P,
        };
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let mut report = library::Report {
                games: library::catalog(),
                ..Default::default()
            };
            let add = |games: &mut Vec<Game>, key: &str, title: &str| {
                let i = library::index(games, 0, title, Store::Epic, format!("epic:{key}"));
                library::attach(
                    &mut games[i],
                    Launch {
                        target: Target::Epic(key.into()),
                        bytes: 0,
                        dir: Default::default(),
                    },
                );
                i
            };
            let title = "Orbit: Sunset Edition";
            let other = add(&mut report.games, "other:game:win", title);
            let mut fresh = library::Report {
                games: report.games.clone(),
                ..Default::default()
            };
            a.apply_report(report);
            a.rt.shop = Some(library::network::Storefront {
                epic: vec![library::network::FreeGame {
                    epic_items: vec!["correct:game".into()],
                    title: title.into(),
                    url: "https://store.epicgames.com/ru/p/orbit-sunset".into(),
                    ends: u64::MAX,
                    steam: 0,
                    image: None,
                }],
                ..Default::default()
            });
            a.goto(P::Shop);
            a.open_product(Product::Free(0));
            let P::Game(old) = a.page else {
                panic!("no store preview")
            };
            assert_ne!(old, other);
            assert!(!a.games[old].owned && a.games[old].sources.is_empty());
            assert!(super::acquired_game(&a.games[old], &fresh.games).is_none());
            assert_eq!(a.epic_giveaway(other), None);
            assert_eq!(a.epic_giveaway(old), Some(0));
            a.rt.matches
                .insert(a.games[old].uid.clone(), Some((0, "wrong-edition".into())));
            a.browse_external(Route::Epic(old), cx);
            assert_eq!(
                a.rt.opened,
                ["https://store.epicgames.com/ru/p/orbit-sunset"]
            );
            let bought = add(&mut fresh.games, "correct:game:win", "Orbit");
            let repeat = library::Report {
                games: fresh.games.clone(),
                ..Default::default()
            };
            a.apply_report(fresh);
            assert!(a.page == P::Game(bought));
            a.apply_report(repeat);
            assert_eq!(a.epic_giveaway(bought), Some(0));
            assert_eq!(a.games[bought].epic_slug, "orbit-sunset");
            assert_eq!(a.resolve_product(Product::Free(0)), Some(bought));
            a.rt.prefs.hidden.insert(a.games[bought].uid.clone());
            a.refresh_hidden();
            assert!(a.blocked(0, title));
            assert!(a.resolve_product(Product::Free(0)).is_none());
        });
    }

    #[gpui::test]
    fn epic_fallback_never_overrides_an_active_or_pending_login(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let generation = app.rt.egs.generation;
            assert!(app.epic_fallback_allowed(generation));
            let epoch = app.rt.epic_presence_epoch;
            assert!(app.current_epic_presence(generation, epoch));
            app.reset_epic_contacts();
            assert!(!app.current_epic_presence(generation, epoch));
            app.rt.egs.busy = true;
            assert!(!app.epic_fallback_allowed(generation));
            app.rt.egs.busy = false;
            app.rt.egs.id = "a".repeat(32);
            assert!(!app.epic_fallback_allowed(generation));
            app.rt.egs.id.clear();
            app.rt.egs.generation += 1;
            assert!(!app.epic_fallback_allowed(generation));
        });
    }
    #[gpui::test]
    fn epic_history_follows_peer_across_reordering_but_not_account_changes(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let mut peer = Runtime::preview().contacts.remove(0);
            peer.clear_presence();
            peer.store = Store::Epic;
            peer.name = "Alex".into();
            peer.id = 41;
            let mut other = peer.clone();
            other.id = 42;
            let mut steam = peer.clone();
            steam.store = Store::Steam;
            steam.played.insert("orbit".into(), 900);
            a.rt.egs.id = "a".repeat(32);
            a.rt.contacts = vec![steam.clone(), peer.clone(), other.clone()];
            for (i, minutes, time) in [(1, 120, 1100), (2, 45, 2200)] {
                a.rt.contacts[i].played.insert("orbit".into(), minutes);
                a.rt.contacts[i].last_played.insert("orbit".into(), time);
            }
            a.popup = D::Friend(1);
            a.studio.shown_popup = a.popup;
            a.replace_contacts(Store::Epic, vec![other, peer.clone()]);
            assert!(a.rt.contacts[0] == steam);
            assert!(a.popup == D::Friend(2) && a.studio.shown_popup == a.popup);
            for (i, id, minutes, time) in [(1, 42, 45, 2200), (2, 41, 120, 1100)] {
                let f = &a.rt.contacts[i];
                assert!(f.store == Store::Epic && f.id == id);
                assert_eq!((f.played["orbit"], f.last_played["orbit"]), (minutes, time));
            }

            a.reset_epic_contacts();
            a.rt.egs.id = "b".repeat(32);
            a.replace_contacts(Store::Epic, vec![peer.clone()]);
            assert!(a.rt.contacts == [steam, peer]);
            assert!(a.popup == D::None && a.studio.shown_popup == D::None);
        });
    }

    #[gpui::test]
    fn refreshing_platforms_keeps_the_open_friend_and_only_uses_verified_links(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let mut first = Runtime::preview().contacts.remove(0);
            first.store = Store::Steam;
            first.id = 76561197960265739;
            first.avatar = "steam-face.jpg".into();
            let mut second = first.clone();
            second.id = 18;
            second.store = Store::Epic;
            second.avatar.clear();
            a.rt.contacts = vec![first.clone(), second.clone()];
            assert!(a.rt.contact_avatar(&second).is_empty());
            second.linked_steam = Some(first.id);
            a.popup = D::Friend(1);
            a.studio.shown_popup = a.popup;
            a.replace_contacts(Store::Epic, vec![second]);
            a.replace_contacts(Store::Steam, vec![first]);
            assert!(a.popup == D::Friend(0) && a.studio.shown_popup == a.popup);
            assert_eq!(a.rt.contact_avatar(&a.rt.contacts[0]), "steam-face.jpg");
            a.replace_contacts(Store::Epic, vec![]);
            assert!(a.popup == D::None && a.studio.shown_popup == D::None);
        });
    }
}
