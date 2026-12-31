use super::*;
use std::sync::Arc;
// Preserve the index of every previously saved start page.
pub const LANDING: [(Page, &str); 7] = [
    (P::Home, "Главная"),
    (P::Games, "Библиотека"),
    (P::Shop, "Магазин"),
    (P::Friends, "Друзья"),
    (P::Storage, "Хранилище"),
    (P::Stats, "Статистика"),
    (P::Showcase, "Профиль"),
];

pub const NAVIGATION: [(Page, &str); 5] =
    [LANDING[0], LANDING[1], LANDING[2], LANDING[3], LANDING[6]];

#[derive(Clone, Copy)]
pub enum GameAction {
    Launch,
    Cancel,
    Hide,
    Restore,
    Private,
    Details,
    Files(usize, u64),
    Client,
    Properties(Option<crate::install::play::Scope>),
    Remove(u64),
    RemoveChecked(u64),
    Group(usize),
    Create,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Store,
    Dlc,
    Hub,
    Guides,
    News(u64),
    Achievements,
    Epic,
    New,
}
pub fn url(id: u32, kind: Link) -> String {
    match kind {
        Link::Store => format!("https://store.steampowered.com/app/{id}"),
        Link::Epic => "https://store.epicgames.com/ru/collection/most-played".into(),
        Link::Dlc => format!("https://store.steampowered.com/dlc/{id}/"),
        Link::Hub => format!("https://steamcommunity.com/app/{id}"),
        Link::Guides => format!("https://steamcommunity.com/app/{id}/guides/"),
        Link::News(post) => {
            format!("https://store.steampowered.com/news/app/{id}/view/{post}")
        }
        Link::Achievements => {
            format!("https://steamcommunity.com/stats/{id}/achievements/")
        }
        Link::New => "https://store.steampowered.com/explore/new/".into(),
    }
}

#[derive(Clone, Copy)]
pub enum Route {
    Epic(usize),
    Article(u32, usize),
    Deals,
    Publisher(usize),
    Free(usize),
}
#[derive(Clone, Copy)]
pub enum Product {
    Edition(usize, u64),
    Steam(u32),
    Epic(usize),
    Free(usize),
    Search(usize),
    Wish(crate::wishlist::Key),
}
#[derive(Clone, Copy)]
pub enum Cmd {
    Media(usize),
    MediaZoom,
    Trailer(usize),
    Community(usize),
    Reviews(crate::review_feed::Action),
    ProductDetails(usize),
    Wish(crate::wishlist::Action),
    Video(crate::video::Control),
    ProfileAction(u8),
    Comment(u64, crate::profile::comments::Action),
    Wardrobe(crate::profile::wardrobe::Action),
    AddAccount(Store),
    Activate(u64),
    UseOwner(usize, u64),
    RememberOwner,
    SelectOwner(usize),
    Sync,
    RefreshFriends,
    AutoDiscover,
    AddSearchFolder,
    RemoveSearchFolder(usize, u64, u64),
    SteamAutoClose,
    SteamFreezeHelper,
    ClearSteamCache,
    InstallSteamRuntime,
    InstallSteamService,
    SettingsTab(usize),
    AutoCheck,
    UpdatePolicy(crate::install::UpdatePolicy),
    AutoGame(usize, u64),
    PlayingVisibility,
    PauseWhilePlaying,
    DownloadSchedule,
    AwardPlayer(u32, u64),
    Cloud(crate::cloud::Action),
    Captures(crate::captures::gallery::Action),
    Inventory(crate::inventory::Action),
    FreeLicense(crate::free_license::Action),
    ScheduleTime { end: bool, forward: bool },
    InstallDrive(bool),
    PickInstallFolder,
    ResetInstallFolder(char),
    Repair(usize),
    RepairCopy(usize, u64),
    InstallLanguage(crate::install::language::Scope, Option<&'static str>),
    DownloadLimit(bool),
    NetworkBits,
    Balance(Store),
    ConnectSteam,
    SteamStatus(u64, u64, dash_cm::Status),
    EpicAccount,
    EpicPaste,
    EpicForget,
    DisconnectSteam,
    Message(Store, u64),
    Social(crate::social_actions::Action),
    Couch,
    CouchStartup,
    CouchVolume(bool),
    Controls(crate::controls::Change),
    OverlayShortcut(bool),
    Overlay,
    OverlayMessages,
    ChatAlerts(u64),
    ChatSounds(u64),
    ChatAlertPreview { profile: u64, show: bool },
    EpicChatAutoload { profile: u64, enabled: bool },
    ChatCache,
    ChatPreload,
    ChatTyping,
    ChatIncoming,
    Pick,
    ConnectEpic,
    External(Route),
    NextMarket,
    SaleSort(usize),
    SaleDiscount(u32),
    SearchFilters(crate::view::browse::SearchFilters),
    RetrySearch,
    RefreshStore,
    MarketTab(usize),
    Product(Product),
    ProductAt(Product, [f32; 4]),
    Tag(u32),
    Transfer(crate::runtime::TransferKey),
    DownloadHistory(crate::install::recent::Action),
    AskCancel(crate::runtime::TransferKey),
    ConfirmCancel,
    ToggleArt,
    SelectSource(usize, usize, bool),
    InstallDisk(usize, char),
    Components(u64, crate::install::components::Action),
    ManageComponents(usize, usize),
    Primary(usize, usize),
    Forget(usize),
    Open(usize, [f32; 4]),
    Game(usize, GameAction),
    StartPage(bool),
    Chart(usize),
    ResetFilters,
    Link(u32, Link),
    Spotlight(usize),
    FavFilter,
    MoveShelf(usize, isize),
    Member(usize, usize),
    Create,
    Collapse(usize),
    FoldAll(bool),
    DealsPage(usize, i8),
    Explore(Option<usize>),
    ExplorePage(usize),
    MoreCatalog,
    Genre(usize),
    FocusDisk(usize),
    Reorder,
    ChangeView,
}
pub struct Shelf {
    pub name: String,
    pub items: Vec<usize>,
    pub folded: bool,
    pub expansion: f32,
    pub special: u8,
}
impl Shelf {
    pub fn new(name: &str, items: Vec<usize>, special: u8) -> Self {
        Self {
            name: name.into(),
            items,
            folded: false,
            expansion: 1.,
            special,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Flight {
    pub game: usize,
    pub old: Page,
    pub offset: f32,
    pub from: [f32; 4],
    pub since: Instant,
    pub start: f32,
    pub start_velocity: f32,
    pub closing: bool,
    pub detail_offset: f32,
}
pub type Hover = (usize, usize, f32, f32, f32);
pub struct CoverTilt {
    pub tile: Hover,
    pub pose: [f32; 3],
    pub velocity: [f32; 3],
    pub image: Option<Arc<RenderImage>>,
}
// Displacement from the requested page, in card slots or groups. A second
// click changes the destination without resetting on-screen position or speed.
#[derive(Default, Clone, Copy)]
pub struct PageMotion {
    pub offset: f32,
    pub velocity: f32,
}
impl PageMotion {
    pub fn shift(&mut self, step: f32, animate: bool) {
        if animate {
            self.offset -= step;
        } else {
            *self = Self::default();
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HomeTab {
    #[default]
    Recent,
    Loved,
    Friends,
}

#[derive(Default)]
pub(crate) struct BrowserOrder {
    snapshot: Vec<(usize, String)>,
    sorted: Vec<usize>,
}

impl BrowserOrder {
    pub fn alphabetical(&mut self, items: Vec<usize>, games: &[Game]) -> &[usize] {
        // A refresh can replace a game in place, or rename it without changing its id.
        if self.snapshot.len() != items.len()
            || self
                .snapshot
                .iter()
                .zip(&items)
                .any(|((old, title), i)| old != i || title != &games[*i].title)
        {
            self.snapshot = items.iter().map(|&i| (i, games[i].title.clone())).collect();
            self.sorted = items;
            self.sorted
                .sort_by_cached_key(|&i| games[i].title.to_lowercase());
        }
        &self.sorted
    }
}

enum GamePage {
    Direct,
    Cover([f32; 4]),
    Details,
}

pub(super) struct PageChoice {
    profile: u64,
    accounts: (u64, u64),
    from: Page,
    uid: String,
    destination: GamePage,
}

pub struct Studio {
    pub settings_tab: usize,
    pub switches: [f32; 22],
    pub news_cursor: usize,
    pub award_filter: usize,
    pub news_motion: PageMotion,
    pub nav: [f32; 5],
    pub flat_mix: f32,
    pub browser_scroll: f32,
    pub browser_target: f32,
    pub browser_speed: f32,
    pub browser_folded: std::collections::HashSet<usize>,
    pub browser_order: Vec<BrowserOrder>,
    pub browser_grab: Option<(f32, f32, f32)>,
    pub home_tab: HomeTab,
    pub rim: f32,
    pub origin: Option<[f32; 4]>,
    pub(super) page_choice: Option<PageChoice>,
    pub inset: [f32; 2],
    pub picked_shelf: std::cell::Cell<Option<usize>>,
    pub landing: std::cell::Cell<Option<[f32; 4]>>,
    pub home_motion: PageMotion,
    pub menu_more: bool,
    pub skip_art: bool,
    pub menu_at: (f32, f32),
    pub create_for: Option<usize>,
    pub deals_page: usize,
    pub from_search: bool,
    pub explore: Option<usize>,
    pub explore_page: usize,
    pub store_history: crate::storefront::StoreHistory,
    pub catalog_limit: usize,
    pub chart: usize,
    pub chart_motion: PageMotion,
    pub deals_motion: PageMotion,
    pub tab_enter: f32,
    pub media_zoom: bool,
    pub description_expanded: bool,
    pub product_languages: bool,
    pub product_features: bool,
    pub requirement_notes: bool,
    pub requirement_reveal: f32,
    pub product_editions: bool,
    pub product_news: usize,
    pub product_addon: usize,
    pub addon_expanded: bool,
    pub media_index: usize,
    pub media_prev: usize,
    pub media_fade: f32,
    pub filter_enter: f32,
    pub banner_dir: f32,
    pub store_hover: Option<u64>,
    pub store_reveal: std::collections::HashMap<u64, f32>,
    pub market: usize,
    pub sale_sort: usize,
    pub search_filters: crate::view::browse::SearchFilters,
    pub discount: u32,
    pub market_tab: usize,
    pub tag: Option<u32>,
    pub shelves: Vec<Shelf>,
    pub only_favorites: bool,
    pub rearrange: bool,
    pub flat: bool,
    pub disk_item: Option<usize>,
    pub space_sort: bool,
    pub genre: usize,
    pub spotlight: usize,
    pub hero: [f32; 4],
    pub pointer: (f32, f32),
    pub flight: Option<Flight>,
    pub article_turn: Option<Flight>,
    pub progress: f32,
    pub flight_velocity: f32,
    pub scroll_velocity: f32,
    pub shown_page: Option<Page>,
    pub backward: bool,
    pub shown_popup: Popup,
    pub popup_enter: f32,
    pub banner: Option<(usize, f32)>,
    pub freeze: Option<f32>,
    pub hover: Option<Hover>,
    pub tilts: Vec<CoverTilt>,
    pub pad: f32,
    pub page_width: f32,
}
impl Default for Studio {
    fn default() -> Self {
        let all: Vec<_> = (0..24).collect();
        Self {
            settings_tab: 0,
            switches: [0.; 22],
            menu_more: false,
            skip_art: false,
            menu_at: (0., 0.),
            create_for: None,
            deals_page: 0,
            from_search: false,
            explore: None,
            explore_page: 0,
            store_history: Default::default(),
            catalog_limit: 5,
            chart: 0,
            home_tab: Default::default(),
            news_cursor: 0,
            award_filter: 0,
            news_motion: PageMotion::default(),
            nav: [1., 0., 0., 0., 0.],
            flat_mix: 0.,
            browser_scroll: 0.,
            browser_target: 0.,
            browser_speed: 0.,
            browser_folded: Default::default(),
            browser_order: Vec::new(),
            browser_grab: None,
            rim: 0.,
            origin: None,
            page_choice: None,
            inset: [0.; 2],
            picked_shelf: Default::default(),
            landing: Default::default(),
            home_motion: Default::default(),
            chart_motion: PageMotion::default(),
            deals_motion: PageMotion::default(),
            tab_enter: 1.,
            media_zoom: false,
            description_expanded: false,
            product_languages: false,
            product_features: false,
            requirement_notes: false,
            requirement_reveal: 0.,
            product_editions: false,
            product_news: 0,
            product_addon: 0,
            addon_expanded: false,
            media_index: 0,
            media_prev: 0,
            media_fade: 1.,
            filter_enter: 1.,
            banner_dir: 1.,
            store_hover: None,
            store_reveal: Default::default(),
            market: 0,
            sale_sort: 0,
            search_filters: Default::default(),
            discount: 0,
            market_tab: 0,
            tag: None,
            shelves: vec![
                Shelf::new("Избранное", all.clone(), 1),
                Shelf::new("Установленные", all.clone(), 3),
                Shelf::new("Кооператив", vec![0, 3, 4, 8, 9, 11, 12, 16, 18], 0),
                Shelf::new("Сюжетные игры", vec![6, 1, 2, 5, 10, 17, 19, 22], 0),
                Shelf::new("Все игры", all, 2),
            ],
            only_favorites: false,
            rearrange: false,
            flat: false,
            disk_item: None,
            space_sort: true,
            genre: 0,
            spotlight: 0,
            hero: [0.; 4],
            pointer: (0., 0.),
            flight: None,
            article_turn: None,
            progress: 1.,
            flight_velocity: 0.,
            scroll_velocity: 0.,
            shown_page: None,
            backward: false,
            shown_popup: D::None,
            popup_enter: 1.,
            banner: None,
            freeze: None,
            hover: None,
            tilts: Vec::new(),
            pad: 0.,
            page_width: 0.,
        }
    }
}
impl Studio {
    pub fn reset_product(&mut self) {
        self.description_expanded = false;
        self.product_languages = false;
        self.product_features = false;
        self.requirement_notes = false;
        self.requirement_reveal = 0.;
        self.product_editions = false;
        self.product_news = 0;
        self.product_addon = 0;
        self.addon_expanded = false;
        self.media_index = 0;
    }
    pub fn sort_shelves(&mut self) {
        self.shelves.sort_by_key(|s| match s.special {
            1 => 0,
            3 => 1,
            0 => 2,
            _ => 3,
        });
    }
    pub fn cancel_motion(&mut self) {
        self.flight = None;
        self.article_turn = None;
        self.scroll_velocity = 0.;
        self.banner = None;
        self.home_motion = PageMotion::default();
        self.news_motion = PageMotion::default();
        self.chart_motion = PageMotion::default();
        self.deals_motion = PageMotion::default();
        self.tab_enter = 1.;
        self.filter_enter = 1.;
        self.backward = false;
        self.shown_popup = D::None;
        self.hover = None;
        // The next render releases each temporary texture on the window thread.
        for card in &mut self.tilts {
            card.pose = [0.; 3];
            card.velocity = [0.; 3];
        }
        self.progress = 1.;
        self.flight_velocity = 0.;
    }
}

fn cycle_index(at: usize, count: usize, forward: bool) -> usize {
    if forward {
        (at + 1) % count
    } else {
        (at + count - 1) % count
    }
}

impl Launcher {
    pub(super) fn choose_game_page(&mut self, action: A) -> bool {
        let (i, destination) = match action {
            // The menu explicitly requests the personal page, even from a
            // store listing. Returning to an open personal page needs no choice.
            A::Ui(Cmd::Game(i, GameAction::Details)) => {
                if self.page == P::Game(i)
                    && self.history.last().is_some_and(|(p, ..)| *p == self.page)
                {
                    return false;
                }
                (i, GamePage::Details)
            }
            _ if matches!(self.page, P::Shop | P::Wishlist | P::Sale(_)) => return false,
            A::Go(P::Game(i)) => (i, GamePage::Direct),
            A::Ui(Cmd::Open(i, origin)) => (i, GamePage::Cover(origin)),
            _ => return false,
        };
        if !self.needs_choice(i) || !self.visible(&self.games[i]) {
            return false;
        }
        self.studio.page_choice = Some(PageChoice {
            profile: self.rt.profile_key,
            accounts: (self.rt.steam.generation, self.rt.egs.generation),
            from: self.page,
            uid: self.games[i].uid.clone(),
            destination,
        });
        self.popup = D::Choose(i, false);
        true
    }

    fn can_select_license(&self, i: usize) -> bool {
        self.games.get(i).is_some_and(|g| self.visible(g))
            && (self.demo
                || !self.rt.loading && self.rt.selected_profile_key() == self.rt.profile_key)
    }

    fn select_game_source(&mut self, i: usize, n: usize, remember: bool) {
        let Some(g) = self.games.get_mut(i).filter(|g| n < g.sources.len()) else {
            return;
        };
        library::select(g, n);
        self.rt.accounts.chosen = None;
        self.rt.accounts.pending_install = None;
        if remember {
            self.rt.prefs.primary.remove(&g.uid);
            self.rt
                .prefs
                .preferred
                .insert(g.uid.clone(), g.sources[0].target.clone());
        }
        self.popup = D::None;
    }

    pub fn command(&mut self, cmd: Cmd, cx: &mut Cx) {
        let st = &mut self.studio;
        if self.motion
            && matches!(
                cmd,
                Cmd::MarketTab(_) | Cmd::SaleSort(_) | Cmd::SaleDiscount(_)
            )
        {
            st.tab_enter = 0.;
        }
        match cmd {
            Cmd::MediaZoom => self.studio.media_zoom = !self.studio.media_zoom,
            Cmd::ProductDetails(i) => {
                if self.page == P::Game(i)
                    && !self.on_store_product(i)
                    && self.games.get(i).is_some_and(|g| !self.hidden(g))
                {
                    if self.history.len() >= 32 {
                        self.history.remove(0);
                    }
                    self.history.push((P::Game(i), self.scroll, None));
                    self.goto(P::Game(i));
                }
            }
            Cmd::Media(n) => self.select_media(n, false, cx),
            Cmd::Trailer(n) => self.select_media(n, true, cx),
            Cmd::Wish(action) => self.wish_action(action, cx),
            Cmd::Community(i) if self.page == P::Game(i) => self.community_open(i, false, cx),
            Cmd::Community(_) => {}
            Cmd::Reviews(action) => self.review_action(action, cx),
            Cmd::Video(action) => self.control_video(action, cx),
            Cmd::ProfileAction(n) => self.profile_action(n, cx),
            Cmd::Comment(token, action) => self.comment_action(token, action, cx),
            Cmd::Wardrobe(a) => self.wardrobe_action(a, cx),
            Cmd::Activate(slot) => self.activate_account(slot, cx),
            Cmd::AddAccount(store) => self.add_account(store, cx),
            Cmd::RememberOwner => {
                if matches!(self.popup, D::Owners(_)) {
                    self.rt.accounts.remember = !self.rt.accounts.remember;
                }
            }
            Cmd::SelectOwner(i) => {
                if !self.can_select_license(i) {
                    return;
                }
                self.rt.accounts.pending_install = None;
                self.rt.accounts.remember = true;
                self.popup = if self.needs_choice(i) {
                    D::Choose(i, true)
                } else {
                    D::Owners(i)
                };
            }
            Cmd::UseOwner(i, slot) => {
                if self.popup == D::Owners(i) && self.can_select_license(i) {
                    if self.rt.accounts.pending_install.is_none() && self.needs_choice(i) {
                        self.rt.accounts.remember = true;
                        self.popup = D::Choose(i, true);
                        return;
                    }
                    let Some((source, requested)) = self.owner_source(i) else {
                        return;
                    };
                    let target = requested.target.clone();
                    let ready = self.demo || self.repair_owner_ready(&target, slot);
                    let valid = match &self.rt.accounts.pending_install {
                        Some((crate::install::Request::Repair(ticket), _)) => {
                            source == 0 && self.current_repair(i, *ticket) && ready
                        }
                        _ => ready,
                    };
                    let selected = valid && self.rt.select_owner(&target, slot);
                    self.rt.accounts.remember = true;
                    if !selected {
                        self.rt.accounts.pending_install = None;
                        self.rt.accounts.chosen = None;
                        self.notice(if valid {
                            "Не удалось подтвердить или сохранить выбор владельца."
                        } else {
                            "Аккаунт или установка изменились. Повторите выбор."
                        });
                        return;
                    }
                    self.popup = D::None;
                    if let Some((intent, _)) = self.rt.accounts.pending_install.take() {
                        self.queue_selection(i, source, intent, None, cx)
                    } else if !self.damaged_store_copy(&self.games[i]) {
                        self.execute_selected(i, cx)
                    }
                }
            }
            Cmd::PlayingVisibility => {
                if self.page == P::Settings && self.studio.settings_tab == 0 && !self.rt.loading {
                    self.rt.prefs.steam_playing = self.rt.prefs.steam_playing.next();
                    self.save();
                }
            }
            Cmd::AutoCheck => {
                self.rt.prefs.disable_update_scan = !self.rt.prefs.disable_update_scan;
                if self.rt.prefs.disable_update_scan {
                    self.rt.prefs.game_updates = crate::install::UpdatePolicy::Manual;
                    self.update_auto_pause(cx);
                } else {
                    self.check_installs(true, cx);
                }
                self.save();
            }
            Cmd::UpdatePolicy(mode) => {
                if self.popup != D::UpdatePolicy || self.rt.loading {
                    return;
                }
                self.rt.prefs.game_updates = mode;
                if mode != crate::install::UpdatePolicy::Manual {
                    self.rt.prefs.disable_update_scan = false;
                }
                self.popup = D::None;
                self.save();
                self.update_auto_pause(cx);
                self.check_installs(false, cx);
            }
            Cmd::AutoGame(i, fingerprint) => {
                if self.popup != D::Sources(i) || self.rt.loading {
                    return;
                }
                let Some((token, k)) = self.update_setting(i) else {
                    return;
                };
                if token != fingerprint {
                    return;
                }
                if !self.rt.prefs.manual_updates.remove(&k) {
                    self.rt.prefs.manual_updates.insert(k);
                }
                self.save();
                self.update_auto_pause(cx);
            }
            Cmd::Captures(action) => self.captures_action(action, cx),
            Cmd::Inventory(action) => self.inventory_action(action, cx),
            Cmd::Cloud(action) => self.cloud_action(action, cx),
            Cmd::FreeLicense(action) => self.claim_action(action, cx),
            Cmd::AwardPlayer(id, slot) => self.next_award_player(id, slot, cx),
            Cmd::DownloadSchedule => {
                let schedule = &mut self.rt.prefs.schedule;
                schedule.enabled = !schedule.enabled;
                self.update_auto_pause(cx);
                self.save();
            }
            Cmd::ScheduleTime { end, forward } => {
                self.rt.prefs.schedule.adjust(end, forward);
                self.update_auto_pause(cx);
                self.save();
            }
            Cmd::PauseWhilePlaying => {
                self.rt.prefs.pause_while_playing = !self.rt.prefs.pause_while_playing;
                self.update_auto_pause(cx);
                self.save();
            }
            Cmd::SettingsTab(n) => {
                if self.page != P::Settings {
                    self.goto(P::Settings)
                }
                self.studio.settings_tab = n.min(crate::view::SETTINGS_TABS - 1);
                self.studio.tab_enter = if self.motion { 0. } else { 1. };
                self.target = 0.;
                self.scroll = 0.;
                self.popup = D::None;
            }
            Cmd::Open(id, origin) => self.open_game(id, origin),
            Cmd::RefreshFriends => {
                if self.page == P::Friends && !self.demo {
                    let steam = self
                        .rt
                        .refresh_contact_status(self.friends_filter, Instant::now());
                    if steam {
                        self.rt.steam.refresh_avatars(cx);
                        self.sync_cm_contacts();
                        self.resolve_friend_titles(cx);
                    }
                }
            }
            Cmd::Sync => {
                self.check_installs(true, cx);
                self.rt.refresh_linked(true);
                self.sync(cx)
            }
            Cmd::EpicAccount => self.begin_epic_login(cx),
            Cmd::EpicPaste => self.paste_epic_code(cx),
            Cmd::EpicForget => {
                self.popup = D::None;
                self.forget_epic(cx)
            }
            Cmd::ConnectSteam => self.steam_login(false, cx),
            Cmd::SteamStatus(owner, generation, state) => {
                self.set_steam_status(owner, generation, state)
            }
            Cmd::DisconnectSteam => {
                self.popup = D::None;
                self.disconnect_steam(cx)
            }
            Cmd::Message(store, id) => self.open_messenger(store, id, cx),
            Cmd::Social(action) => self.social_action(action, cx),
            Cmd::Couch => self.toggle_couch(cx),
            Cmd::CouchStartup => {
                self.rt.prefs.startup_couch = !self.rt.prefs.startup_couch;
                self.save();
            }
            Cmd::CouchVolume(forward) => {
                let before = self.rt.prefs.couch_volume();
                self.rt.prefs.step_couch_volume(forward);
                if self.rt.prefs.couch_volume() != before {
                    self.save();
                }
            }
            Cmd::Controls(change) => {
                self.rt.prefs.controls.apply(change);
                self.save();
            }
            Cmd::OverlayShortcut(forward) => {
                let shortcut = &mut self.rt.prefs.overlay_shortcut;
                *shortcut = if forward {
                    shortcut.next()
                } else {
                    shortcut.previous()
                };
                self.rt.prefs.overlay_shortcut_v2 = true;
                self.save();
                self.refresh_overlay_shortcut();
            }
            Cmd::ChatIncoming => {
                self.rt.prefs.hide_incoming_calls = !self.rt.prefs.hide_incoming_calls;
                if self.rt.prefs.hide_incoming_calls {
                    self.rt.messenger.clear_rings();
                }
                self.save();
                cx.notify();
            }
            Cmd::ChatSounds(profile) => {
                if self.rt.loading || profile != self.rt.profile_key {
                    return;
                }
                self.rt.prefs.disable_chat_sounds = !self.rt.prefs.disable_chat_sounds;
                self.save();
                cx.notify();
            }
            Cmd::ChatAlerts(profile) | Cmd::ChatAlertPreview { profile, .. } => {
                if self.rt.loading || profile != self.rt.profile_key {
                    return;
                }
                let p = &mut self.rt.prefs;
                if let Cmd::ChatAlertPreview { show, .. } = cmd {
                    if p.disable_chat_alerts || p.chat_alert_preview == show {
                        return;
                    }
                    p.chat_alert_preview = show;
                } else {
                    p.disable_chat_alerts = !p.disable_chat_alerts;
                    // Resuming notifications never implicitly discloses private messages.
                    p.chat_alert_preview = false;
                    self.sync_epic_notifications(cx);
                }
                self.clear_chat_alerts(cx);
                self.save();
                cx.notify();
            }
            Cmd::EpicChatAutoload { profile, enabled } => {
                if self.rt.loading
                    || profile != self.rt.profile_key
                    || !self.region.includes(Store::Epic)
                    || self.rt.prefs.epic_chat_autoload() == enabled
                {
                    return;
                }
                self.rt.prefs.manual_epic_chat = !enabled;
                self.sync_epic_notifications(cx);
                self.save();
                cx.notify();
            }
            Cmd::ChatCache | Cmd::ChatPreload | Cmd::ChatTyping => {
                let p = &mut self.rt.prefs;
                let flag = match cmd {
                    Cmd::ChatCache => &mut p.disable_chat_cache,
                    Cmd::ChatPreload => &mut p.disable_chat_preload,
                    _ => &mut p.hide_typing,
                };
                *flag = !*flag;
                self.save();
                self.apply_chat_preferences(cx);
            }
            Cmd::OverlayMessages => {
                self.rt.prefs.overlay_messages = !self.rt.prefs.overlay_messages;
                self.sync_epic_notifications(cx);
                self.save();
            }
            Cmd::Overlay => {
                self.rt.prefs.disable_overlay = !self.rt.prefs.disable_overlay;
                self.sync_epic_notifications(cx);
                self.save();
                self.refresh_overlay_shortcut();
            }
            Cmd::RepairCopy(i, ticket) => {
                // A stale click must never start an install for a replacement
                // source. Only an explicit check can enter the normal owner
                // picker, license agreement and repair queue.
                if self.current_repair(i, ticket) {
                    self.queue_selection(i, 0, crate::install::Request::Repair(ticket), None, cx);
                }
            }
            Cmd::Repair(i) => {
                if self.games.get(i).is_some_and(|g| {
                    g.installed()
                        && !self.damaged_store_copy(g)
                        && g.sources
                            .first()
                            .is_some_and(|s| self.account_owns(&s.target))
                }) {
                    self.queue_selection(i, 0, crate::install::Request::Verify, None, cx);
                }
            }
            Cmd::PickInstallFolder => self.pick_install_folder(cx),
            Cmd::AddSearchFolder => self.pick_search_folder(cx),
            Cmd::RemoveSearchFolder(index, session, revision) => {
                if self.rt.session == session && self.rt.revision == revision {
                    self.remove_search_folder(index, cx);
                }
            }
            Cmd::ResetInstallFolder(disk) => self.reset_install_folder(disk, cx),
            Cmd::InstallDrive(forward) => {
                let mut options = vec![None];
                options.extend(
                    crate::install::destinations(&self.rt.prefs.install_folders)
                        .keys()
                        .copied()
                        .map(Some),
                );
                let at = options
                    .iter()
                    .position(|v| *v == self.rt.prefs.install_drive)
                    .unwrap_or_default();
                self.rt.prefs.install_drive = options[cycle_index(at, options.len(), forward)];
                self.save();
            }
            Cmd::InstallLanguage(scope, code) => self.choose_language(scope, code),
            Cmd::NetworkBits => {
                self.rt.prefs.network_bits = !self.rt.prefs.network_bits;
                self.save();
            }
            Cmd::DownloadLimit(forward) => {
                let limits = [0, 1, 2, 5, 10, 25, 50, 100];
                self.rt.prefs.download_mbps = limits
                    .iter()
                    .position(|v| *v == self.rt.prefs.download_mbps)
                    .map(|at| limits[cycle_index(at, limits.len(), forward)])
                    .unwrap_or(0);
                self.rt
                    .installs
                    .set_download_limit(self.rt.prefs.download_mbps);
                self.save();
            }
            Cmd::Balance(store) => self.open_link(
                if store == Store::Steam {
                    "https://store.steampowered.com/steamaccount/addfunds/"
                } else {
                    "https://www.epicgames.com/account/payment"
                }
                .into(),
                cx,
            ),
            Cmd::AutoDiscover => {
                self.rt.prefs.disable_discovery = !self.rt.prefs.disable_discovery;
                self.save();
                self.sync(cx);
            }
            Cmd::SteamAutoClose => {
                self.rt.prefs.disable_steam_autoclose = !self.rt.prefs.disable_steam_autoclose;
                if self.rt.prefs.disable_steam_autoclose {
                    crate::native::steam_client::cancel_idle_close();
                }
                self.save();
            }
            Cmd::SteamFreezeHelper => {
                self.rt.prefs.disable_steam_freeze = !self.rt.prefs.disable_steam_freeze;
                self.save();
            }
            Cmd::ClearSteamCache => {
                let job = cx
                    .background_executor()
                    .spawn(async { crate::native::steam_client::clear_steam_cache() });
                cx.spawn(async move |weak, cx| {
                    let result = job.await;
                    let _ = weak.update(cx, |app, cx| {
                        let msg = match result {
                            Ok(0) => "Кеш клиента Steam уже пуст.".to_string(),
                            Ok(bytes) => {
                                let mb = bytes as f64 / (1024. * 1024.);
                                format!("Кеш Steam очищен: освобождено {mb:.1} МБ.")
                            }
                            Err(err) => err.to_string(),
                        };
                        app.notice(&msg);
                        cx.notify();
                    });
                })
                .detach();
            }
            Cmd::InstallSteamRuntime => {
                // An explicit check in Settings must also refresh an existing client.
                self.start_steam_bootstrap(None, true, cx);
            }
            Cmd::InstallSteamService => {
                let job = cx.background_executor().spawn(async {
                    #[cfg(not(any(test, feature = "previews")))]
                    {
                        if let Some(root) = crate::native::steam_runtime::resolve_steam_root() {
                            return crate::native::steam_client::install_steam_service(&root);
                        }
                    }
                    false
                });
                cx.spawn(async move |weak, cx| {
                    let ok = job.await;
                    let _ = weak.update(cx, |app, cx| {
                        app.notice(if ok {
                            "Запущена установка службы Steam Client Service (VAC). Подтвердите запрос UAC."
                        } else {
                            "Не удалось запустить установщик службы Steam."
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
            Cmd::Pick => self.pick(cx),
            Cmd::ConnectEpic => self.connect_epic(cx),
            Cmd::External(route) => self.browse_external(route, cx),
            Cmd::Components(ticket, action) => self.components_action(ticket, action, cx),
            Cmd::ManageComponents(i, slot) => {
                if (self.popup == D::Sources(i) || (self.rt.couch.active && self.popup == D::None))
                    && self.can_change_components(i, slot)
                {
                    self.queue_selection(i, slot, crate::install::Request::Components, None, cx);
                }
            }
            Cmd::InstallDisk(i, disk) => {
                if self.popup == D::InstallDisk(i) {
                    if self.games.get(i).is_some_and(|g| g.installed()) {
                        self.manage_storage(i, Some(disk), cx);
                    } else {
                        self.begin_install(i, Some(disk), cx);
                    }
                }
            }
            Cmd::SelectSource(i, n, install) => {
                if self.popup != D::Choose(i, install) || !self.can_select_license(i) {
                    return;
                }
                let Some(source) = self.games[i].sources.get(n) else {
                    return;
                };
                // A source picker is not a pause/resume button. A task may
                // have appeared while the picker was open.
                if install && self.rt.transfers.iter().any(|t| t.matches(&source.target)) {
                    self.popup = D::None;
                    self.goto(P::Downloads);
                    return;
                }
                let destination = if install {
                    None
                } else {
                    let Some(choice) = self.studio.page_choice.take().filter(|choice| {
                        choice.profile == self.rt.profile_key
                            && choice.accounts == (self.rt.steam.generation, self.rt.egs.generation)
                            && choice.from == self.page
                            && choice.uid == self.games[i].uid
                    }) else {
                        self.popup = D::None;
                        return;
                    };
                    Some(choice.destination)
                };
                let remember =
                    source.target.store() == Store::Local || self.account_owns(&source.target);
                if !remember && install {
                    self.request_library_access(&source.target.clone(), cx);
                    return;
                }
                self.select_game_source(i, n, remember);
                if remember && !self.try_save_prefs() {
                    return;
                }
                match destination {
                    None => self.execute_selected(i, cx),
                    Some(GamePage::Direct) => self.goto(P::Game(i)),
                    Some(GamePage::Cover(origin)) => self.open_game(i, origin),
                    Some(GamePage::Details) => self.game_action(i, GameAction::Details, cx),
                }
            }
            Cmd::ProductAt(product, from) => {
                self.studio.origin = Some(from);
                self.open_product(product);
                self.studio.origin = None;
            }
            Cmd::Product(product) => self.open_product(product),
            Cmd::Primary(i, n) => {
                if self.can_select_license(i)
                    && (self.demo || self.popup == D::Sources(i) || self.rt.couch.active)
                {
                    self.select_game_source(i, n, true);
                }
            }
            Cmd::Forget(i) => {
                let g = &self.games[i];
                if let Some(Launch {
                    target: target @ (Target::File(_) | Target::Xbox(_)),
                    ..
                }) = g.sources.first()
                {
                    if let Target::File(file) = target {
                        self.rt.prefs.shortcuts.retain(|(_, f)| f != file);
                    }
                    if !self.rt.prefs.ignored_installs.contains(target) {
                        self.rt.prefs.ignored_installs.push(target.clone());
                    }
                    self.rt.prefs.lookup_art.remove(&g.uid);
                    self.rt.prefs.primary.remove(&g.uid);
                    self.rt.prefs.preferred.remove(&g.uid);
                    self.save();
                    self.sync(cx);
                }
            }
            Cmd::RefreshStore => {
                if !self.rt.shop_refresh {
                    library::network::invalidate_store();
                    self.rt.shop = None;
                }
            }
            Cmd::SaleSort(n) => {
                st.sale_sort = n;
                self.target = 0.;
            }
            Cmd::SearchFilters(value) => {
                st.search_filters = value;
                st.scroll_velocity = 0.;
                self.scroll = 0.;
                self.target = 0.;
            }
            Cmd::RetrySearch => self.lookup(cx),
            Cmd::SaleDiscount(n) => {
                st.discount = n;
                self.target = 0.;
            }
            Cmd::NextMarket => st.market = st.market.wrapping_add(1),
            Cmd::MarketTab(tab) => {
                st.catalog_limit = 5;
                st.market_tab = tab;
                if tab == 0 {
                    st.tag = None;
                }
            }
            Cmd::Tag(tag) => self.open_store_section(Some(tag as usize), cx),
            Cmd::DownloadHistory(action) => self.download_history_action(action, cx),
            Cmd::Transfer(key) => {
                if let Some(index) = self.rt.transfer_index(key) {
                    self.control_transfer(index, cx);
                }
            }
            Cmd::AskCancel(key) => {
                if let Some((pending, row)) = self.rt.cancel_candidate(key) {
                    self.rt.cancel_download = Some((pending, row.title.clone()));
                    self.popup = D::CancelDownload;
                }
            }
            Cmd::ConfirmCancel => self.cancel_download(cx),
            Cmd::ToggleArt => st.skip_art = !st.skip_art,
            Cmd::Game(i, action) => self.game_action(i, action, cx),
            Cmd::StartPage(forward) => {
                self.rt.prefs.start_page = cycle_index(
                    self.rt.prefs.start_page.min(LANDING.len() - 1),
                    LANDING.len(),
                    forward,
                )
            }
            Cmd::Chart(offset) => {
                if offset != st.chart {
                    st.chart_motion
                        .shift(offset as f32 - st.chart as f32, self.motion);
                    st.chart = offset;
                    st.store_hover = None;
                    st.store_reveal.clear();
                }
            }
            Cmd::ResetFilters => {
                self.filter = None;
                self.installed = false;
                self.sort = 0;
                st.only_favorites = false;
                st.flat = false;
                self.query.clear();
                self.target = 0.;
            }
            Cmd::Link(id, Link::Achievements) => {
                let game = match (self.popup, self.page) {
                    (D::Trophy(i, _), _) | (_, P::Game(i) | P::Awards(i)) => Some(i),
                    _ => None,
                };
                if let Some(i) = game.filter(|&i| {
                    self.games.get(i).is_some_and(|g| self.visible(g))
                        && self.stores(i).0 == id
                        && (id != 0 || self.has_epic_awards(i))
                }) {
                    self.popup = D::None;
                    self.fetch_game_achievements(i, cx);
                    if self.page != P::Awards(i) {
                        self.goto(P::Awards(i));
                    }
                }
            }
            Cmd::Link(id, link @ (Link::Hub | Link::Guides)) => {
                if let P::Game(i) = self.page {
                    if i < self.games.len() && self.stores(i).0 == id {
                        self.community_open(i, link == Link::Guides, cx);
                    }
                }
            }
            Cmd::Link(id, Link::Dlc) => self.extra_action(crate::extras::Action::Open(id), cx),
            Cmd::Link(id, kind) => self.open_link(url(id, kind), cx),
            Cmd::Spotlight(i) => {
                let previous = self.spotlight();
                let n = self.spotlights().len().max(1);
                let old = self.studio.spotlight % n;
                self.studio.banner_dir = if (i + n - old) % n > n / 2 { -1. } else { 1. };
                self.studio.spotlight = i;
                if let Some(previous) =
                    previous.filter(|&old| self.motion && Some(old) != self.spotlight())
                {
                    self.studio.banner = Some((previous, 0.));
                }
            }
            Cmd::FocusDisk(i) => {
                st.disk_item = Some(i);
                if st.page_width - 2. * st.pad < 1000. {
                    self.target = 0.;
                }
            }
            Cmd::Reorder => st.space_sort = !st.space_sort,
            Cmd::Genre(i) => st.genre = i,
            Cmd::FavFilter => {
                st.only_favorites = !st.only_favorites;
                self.target = 0.;
            }
            Cmd::DealsPage(page, step) => {
                st.deals_motion.shift(step as f32, self.motion);
                st.deals_page = page;
            }
            Cmd::Explore(index) => self.open_store_section(index, cx),
            Cmd::ExplorePage(page) => self.change_store_section_page(page),
            Cmd::MoreCatalog => st.catalog_limit = st.catalog_limit.saturating_add(12),
            Cmd::ChangeView => {
                if !self.query.is_empty() || st.only_favorites {
                    self.query.clear();
                    st.only_favorites = false;
                    st.flat = false;
                } else {
                    st.flat = !st.flat;
                }
                st.rearrange = false;
                self.editing = false;
                self.target = 0.;
            }
            Cmd::FoldAll(folded) => {
                for shelf in &mut st.shelves {
                    shelf.folded = folded;
                }
                st.hover = None;
            }
            Cmd::Collapse(n) => {
                if let Some(s) = st.shelves.get_mut(n) {
                    s.folded = !s.folded;
                }
                st.hover = None;
            }
            Cmd::MoveShelf(n, delta) => {
                let pos = n.saturating_add_signed(delta).min(st.shelves.len() - 1);
                if st.shelves[n].special == 0 && st.shelves[pos].special == 0 {
                    let shelf = st.shelves.remove(n);
                    st.shelves.insert(pos, shelf);
                }
            }
            Cmd::Member(n, i) => {
                let s = &mut st.shelves[n];
                if s.special == 1 {
                    self.games[i].favorite = !self.games[i].favorite
                } else if s.items.contains(&i) {
                    s.items.retain(|&j| j != i)
                } else {
                    s.items.push(i);
                    s.folded = false;
                }
            }
            Cmd::Create => {
                let title = self.input.trim();
                if !title.is_empty() {
                    let name = title.chars().take(36).collect::<String>();
                    if library::hidden_name(&name)
                        || st
                            .shelves
                            .iter()
                            .any(|g| g.name.to_lowercase() == name.to_lowercase())
                    {
                        self.notice("Выберите другое название папки.");
                        return;
                    }
                    let populate = self.page == P::Games && st.create_for.is_none();
                    st.shelves.insert(
                        0,
                        Shelf::new(&name, st.create_for.take().into_iter().collect(), 0),
                    );
                    st.sort_shelves();
                    self.popup = D::None;
                    if populate {
                        st.flat = false;
                        self.query.clear();
                        if let Some(n) = st.shelves.iter().position(|s| s.name == name) {
                            self.popup = D::FolderContents(n);
                        }
                    }
                    self.target = 0.;
                }
            }
        }
    }
    pub fn open_game(&mut self, id: usize, origin: [f32; 4]) {
        if self.games.get(id).is_none_or(|g| self.hidden(g)) {
            return;
        }
        let old = self.page;
        let offset = self.scroll;
        // Reopening the same item while it is still landing must not snap
        // the poster back to the slot or reset its velocity.
        let resume = self.studio.flight.filter(|f| {
            f.closing
                && f.old == old
                && f.game == id
                && (f.from[0] - origin[0]).abs() < 0.5
                && (f.from[1] + f.offset - origin[1] - offset).abs() < 0.5
                && (f.from[2] - origin[2]).abs() < 0.5
        });
        if old == P::Games && resume.is_none() {
            self.studio.picked_shelf.set(None);
            self.studio.landing.set(None);
        }
        let (start, start_velocity) = if resume.is_some() {
            (self.studio.progress, self.studio.flight_velocity)
        } else {
            (0., 0.)
        };
        // Bring the hovered cover into the first frame with its current orientation.
        let slot = (origin[1] + offset).round() as usize;
        let tilt = self
            .studio
            .tilts
            .iter()
            .position(|t| t.tile.0 == id && t.tile.1 == slot && origin[2] < origin[3])
            .map(|i| self.studio.tilts.swap_remove(i));
        self.goto(P::Game(id));
        if let Some(tilt) = tilt {
            self.studio.tilts.push(tilt);
        }
        if self.motion && old != self.page && origin[2] > 0. {
            if let Some((_, _, anchor)) = self.history.last_mut() {
                *anchor = Some(origin);
            }
            if let Some(previous) = resume {
                self.scroll = previous.detail_offset;
                self.target = self.scroll;
            }
            self.studio.flight = Some(Flight {
                game: id,
                old,
                offset,
                from: origin,
                since: Instant::now(),
                start,
                start_velocity,
                closing: false,
                detail_offset: self.scroll,
            });
            self.studio.progress = start;
            self.studio.flight_velocity = start_velocity;
        }
    }
    pub fn go_back(&mut self) {
        if matches!(self.page, P::Captures(_)) {
            self.rt.captures.clear();
        }
        if self.page == P::Inventory {
            self.rt.inventory.clear();
        }
        if matches!(self.page, P::Cloud(_)) {
            self.rt.cloud.clear();
        }
        let (page, offset, anchor) = self.history.pop().unwrap_or((P::Home, 0., None));
        // Reverse from the last presented pose, including its momentum.
        let (progress, velocity) = self
            .studio
            .flight
            .or(self.studio.article_turn)
            .filter(|f| !f.closing)
            .map_or((1., 0.), |_| {
                (self.studio.progress, self.studio.flight_velocity)
            });
        self.studio.cancel_motion();
        self.studio.backward = true;
        let game = match self.page {
            P::Game(i) => Some(i),
            P::Article => self.article_origin_game(page),
            _ => None,
        };
        if let (Some(game), Some(from)) = (game, anchor) {
            if self.motion && progress > 0. {
                let flight = if self.page == P::Article {
                    &mut self.studio.article_turn
                } else {
                    &mut self.studio.flight
                };
                *flight = Some(Flight {
                    game,
                    old: page,
                    offset,
                    from,
                    since: Instant::now(),
                    start: progress,
                    start_velocity: velocity,
                    closing: true,
                    detail_offset: self.scroll,
                });
                self.studio.progress = progress;
                self.studio.flight_velocity = velocity;
            }
        }
        if self.page != P::Article {
            self.studio.reset_product();
            self.studio.media_prev = 0;
            self.studio.media_zoom = false;
            self.studio.media_fade = 1.;
        }
        if self.page == P::Showcase && page != P::Showcase {
            self.rt.decorations.close_editor();
        }
        self.page = page;
        self.reconcile_workshop();
        self.restore_friend_profile();
        let offset = self.restore_friend_search(offset);
        if page == P::Shop {
            self.restore_store_focus();
        }
        self.scroll = offset;
        self.target = offset;
    }

    pub fn spotlights(&self) -> Vec<usize> {
        if !self.demo {
            return self.rt.spotlight_ids.get().cloned().unwrap_or_default();
        }
        self.demo_spotlights()
    }
    pub fn prepare_spotlights(&mut self, shop: &library::network::Storefront) {
        if self.demo {
            return;
        }
        let hidden = self.hidden_apps();
        let pool =
            crate::view::browse::catalog(shop, shop.region.single(), &hidden, |id, title| {
                self.blocked(id, title)
            });
        let mut ids = Vec::new();
        self.rt.spotlight_reasons.clear();
        for index in self.personal_order(shop, &pool) {
            let item = &pool[index];
            let Some(i) = self.resolve_from(item.product, Some(shop)) else {
                continue;
            };
            let g = &mut self.games[i];
            if g.owned || self.rt.prefs.private.contains(&g.uid) || ids.contains(&i) {
                continue;
            }
            g.tags.clone_from(&item.offer.tags);
            if let Some(reason) = item.reason(shop, self) {
                self.rt.spotlight_reasons.insert(i, reason.to_owned());
            }
            ids.push(i);
            if ids.len() == 6 {
                break;
            }
        }
        self.rt.spotlight_ids.take();
        let _ = self.rt.spotlight_ids.set(ids);
    }
    fn demo_spotlights(&self) -> Vec<usize> {
        #[cfg(feature = "previews")]
        if matches!(self.snapshot.as_deref(), Some("marks" | "compact-marks")) {
            return ["arc", "rdr2", "dbd", "rust", "alan-wake", "elden-ring"]
                .map(|k| self.index(k))
                .to_vec();
        }
        let mut ids: Vec<_> = [
            6, 23, 7, 2, 1, 22, 0, 3, 4, 5, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21,
        ]
        .into_iter()
        .filter(|&i| {
            self.games
                .get(i)
                .is_some_and(|g| !self.hidden(g) && !self.rt.prefs.private.contains(&g.uid))
        })
        .collect();
        ids.truncate(6);
        ids
    }
    pub fn spotlight(&self) -> Option<usize> {
        let ids = self.spotlights();
        ids.get(self.studio.spotlight % ids.len().max(1)).copied()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn routes() {
        use super::{url, Link};
        assert_eq!(
            url(730, Link::Store),
            "https://store.steampowered.com/app/730"
        );
        assert!(url(1771300, Link::Dlc).ends_with("/dlc/1771300/"));
        assert!(url(730, Link::Hub).ends_with("/app/730"));
        assert!(url(730, Link::News(123)).ends_with("/730/view/123"));
    }
}
