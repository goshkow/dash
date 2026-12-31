//! Big Picture. Keyboard, controller and pointer all operate the same focus
//! model. The desktop keeps its page, scroll offset and navigation history.
use super::*;
use crate::gamepad::Button as Pad;
use crate::view::home::GameAccess;
use library::{downloads::Phase, network::Offer};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

mod addons;
mod awards;
pub(crate) mod basket;
mod card;
mod chat;
mod components;
mod downloads;
mod feedback;
pub(crate) mod folders;
mod game_menu;
pub(crate) mod hub;
pub(crate) mod launch;
mod photos;
mod search;
pub(crate) mod settings;
mod shelves;
mod sound;
mod splash;
mod store_search;
mod wishes;
pub(crate) use addons::{Addons, DlcPress};
pub(crate) use awards::{AwardBrowser, AwardPress};
pub(crate) use card::{Listing, ProductCard, Shot};
pub(crate) use chat::{Chat, ChatCommand, ChatTarget};
pub(crate) use feedback::Target as InputTarget;
pub(crate) use photos::{PhotoAlbum, PhotoPress};
pub(crate) use search::{CouchSearch, SearchPress};
pub(crate) use shelves::StoreShelf;
pub(crate) use sound::Device as SoundDevice;
pub(crate) use splash::Splash;
pub(crate) use wishes::{WishBrowser, WishPress, WishTile};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Tab {
    #[default]
    Home,
    Library,
    Store,
    Friends,
    Downloads,
}

pub(crate) fn store_filter(index: usize) -> Option<Store> {
    match index {
        2 => Some(Store::Steam),
        3 => Some(Store::Epic),
        _ => None,
    }
}

impl Tab {
    pub const FRIEND_STARS: usize = 5;
    pub const NAV: [Self; 4] = [Self::Home, Self::Library, Self::Friends, Self::Downloads];
    #[cfg(test)]
    pub const ALL: [Self; 5] = [
        Self::Home,
        Self::Library,
        Self::Store,
        Self::Friends,
        Self::Downloads,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "Главная",
            Self::Library => "Библиотека",
            Self::Store => "Магазин",
            Self::Friends => "Друзья",
            Self::Downloads => "Загрузки",
        }
    }

    fn adjacent(self, forward: bool) -> Self {
        let n = Self::NAV.len();
        let i = Self::NAV.iter().position(|&t| t == self).unwrap_or(0);
        Self::NAV[(i + if forward { 1 } else { n - 1 }) % n]
    }

    pub fn filters(self) -> &'static [&'static str] {
        match self {
            Self::Home => &["Недавние игры", "Любимые игры", "Играют друзья"],
            Self::Library => &[
                "Все игры",
                "Установлены",
                "Избранное",
                "Steam",
                "Epic Games",
                "Локальные",
            ],
            Self::Store => &["Подборка", "Скидки", "Steam", "Epic Games"],
            Self::Friends => &[
                "Все друзья",
                "В сети",
                "В игре",
                "Steam",
                "Epic Games",
                "Избранное",
            ],
            Self::Downloads => &downloads::FILTERS,
        }
    }
}

// Keep the identity next to the index. Presence updates, rescans and download
// completions can reorder a list between painting a card and pressing A.
#[derive(Clone)]
pub(crate) enum Entry {
    Shortcut(Tab),
    Game(usize, String),
    Offer(Rc<Listing>),
    Friend(usize, Store, u64),
    Download(usize, Target),
}

#[derive(Clone, Copy)]
pub(crate) struct StoreOrigin {
    pub frame: [f32; 5],
    pub kind: art::Kind,
}

impl Entry {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Shortcut(a), Self::Shortcut(b)) => a == b,
            (Self::Game(_, a), Self::Game(_, b)) => a == b,
            (Self::Offer(a), Self::Offer(b)) => a.same(b),
            (Self::Friend(i, a, x), Self::Friend(j, b, y)) => {
                a == b && x == y && (*x != 0 || i == j)
            }
            (Self::Download(_, a), Self::Download(_, b)) => a == b,
            _ => false,
        }
    }

    fn focus_in(
        &self,
        rows: &[Self],
        shop: Option<&library::network::Storefront>,
    ) -> Option<usize> {
        if let Self::Offer(previous) = self {
            let keep = previous.focus_match(shop);
            return rows
                .iter()
                .position(|row| matches!(row, Self::Offer(next) if keep(next)));
        }
        rows.iter().position(|row| row.same(self))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Order {
    Act(A),
    Desktop(A),
    Product(usize),
    Basket(basket::Command),
    Settings(settings::Group),
    Preference(settings::Edit),
    Launch(install::play::Scope, install::play::Edit),
    LaunchInput(install::play::Scope),
    LaunchKey(usize),
    ManageComponents(install::play::Scope),
    Dlc(addons::Action),
    Awards(usize),
    Photos(usize, crate::captures::Scope),
    Chat(ChatTarget),
    Search,
    Wishes,
    Filter(usize),
    DownloadHistory(usize),
    FinishedGame(u64),
    StoreSection(&'static str),
    Sort(Option<folders::Sort>),
    LibraryGame(usize),
    MainMenu,
    GameProperties,
    ResumeGame,
    AskCloseGame,
    CloseGame,
    AwaitSource,
    Dismiss,
    Exit,
}

pub(crate) struct Sheet {
    pub id: u64,
    presented: Rc<Cell<Option<Presented>>>,
    pub title: String,
    pub note: String,
    pub choices: Vec<(&'static str, String, Order)>,
    pub selected: usize,
    pub product: bool,
    pub basket: Option<Box<basket::Presentation>>,
    pub settings: Option<Box<settings::Panel>>,
    pub launch: Option<Box<launch::Panel>>,
    copies: Option<launch::Copies>,
    pub components: Option<Box<components::Panel>>,
    binding: Option<settings::Binding>,
    native: D,
    game: Option<BoundGame>,
    context: Option<game_menu::Context>,
}

#[derive(Clone, Copy)]
struct Presented {
    selected: usize,
    first: usize,
    end: usize,
}

// The same library entry can be rebound to a different edition while a scan
// completes. Never apply an old source, disk or license choice to the new one.
#[derive(Clone, PartialEq, Eq, Hash)]
struct BoundGame {
    index: usize,
    uid: String,
    steam: u32,
    drive: char,
    sources: Vec<Target>,
}

impl BoundGame {
    fn new(index: usize, g: &Game) -> Self {
        Self {
            index,
            uid: g.uid.clone(),
            steam: g.steam,
            drive: g.drive,
            sources: g.sources.iter().map(|s| s.target.clone()).collect(),
        }
    }

    fn matches(&self, g: &Game) -> bool {
        self.uid == g.uid
            && self.steam == g.steam
            && self.drive == g.drive
            && self.sources.iter().eq(g.sources.iter().map(|s| &s.target))
    }
}

// Hold the action the user saw. The same row can switch from pause to
// resume, or disappear and expose a play button before the next frame.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ActionBinding {
    session: u64,
    account: (u64, u64),
    tab: Tab,
    folder: Option<usize>,
    card: Option<(u64, u64)>,
    game: Option<BoundGame>,
    running_window: Option<u64>,
    pub(crate) offer: Option<u64>,
    repair: Option<u64>,
    transfer: Option<runtime::TransferKey>,
    download: Option<(usize, crate::view::hub::Section)>,
    label: Option<&'static str>,
}

impl Sheet {
    fn new(title: impl Into<String>, note: impl Into<String>) -> Self {
        static NEXT_SHEET: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_SHEET.fetch_add(1, Ordering::Relaxed),
            presented: Default::default(),
            title: title.into(),
            note: note.into(),
            choices: Vec::new(),
            selected: 0,
            product: false,
            basket: None,
            settings: None,
            launch: None,
            copies: None,
            components: None,
            binding: None,
            native: D::None,
            game: None,
            context: None,
        }
    }
    // Only the paint callback can make a choice actionable. Replacing the
    // sheet also replaces this cell, even when the new choices look identical.
    pub fn on_paint(&self, first: usize, count: usize) -> impl FnOnce() + 'static {
        let destination = self.presented.clone();
        let frame = Presented {
            selected: self.selected,
            first,
            end: first + count,
        };
        move || destination.set(Some(frame))
    }

    fn visible(&self, index: usize) -> bool {
        self.presented
            .get()
            .is_some_and(|p| p.selected == self.selected && (p.first..p.end).contains(&index))
            && index < self.choices.len()
    }

    #[cfg(test)]
    fn simulate_paint(&self) {
        self.on_paint(0, self.choices.len())();
    }
    fn push(&mut self, icon: &'static str, title: impl Into<String>, order: Order) {
        self.choices.push((icon, title.into(), order));
    }
    fn action(&mut self, icon: &'static str, title: impl Into<String>, cmd: Cmd) {
        self.push(icon, title, Order::Act(A::Ui(cmd)));
    }
    fn bind(&mut self, i: usize, g: &Game) {
        self.game = Some(BoundGame::new(i, g));
    }
    pub fn controller_game(&self, app: &Launcher) -> Option<usize> {
        let bound = self.game.as_ref()?;
        let g = app.games.get(bound.index)?;
        (matches!(self.native, D::None | D::Prices(_)) && bound.matches(g) && !app.hidden(g))
            .then_some(bound.index)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct StoreRevision {
    profile: (u64, u64),
    generation: u64,
    content: u64,
    regions: (library::Region, library::Region),
}

#[derive(Clone, PartialEq, Eq)]
struct Revision {
    session: u64,
    revision: u64,
    games: usize,
    visibility: (usize, usize, usize, usize),
    loading: bool,
    playing: (usize, u32, u64),
    friend_stars: Option<u64>,
    store: Option<StoreRevision>,
}

// Only fields that affect the friends list and Home's "Играют друзья" order.
// The view reads names, avatars and other live details directly from contacts.
struct Presence {
    account: (Store, u64),
    online: bool,
    app: u32,
    game: String,
}

// Suspend the grid while the desktop renders a native page. Back from a
// nested page still follows normal desktop history.
#[derive(Clone, Copy)]
struct PageVisit {
    profile: u64,
    // Friend profiles are bound to a specific store session. The hub's
    // storage and news pages belong to the whole launcher profile.
    service: Option<(Store, u64)>,
    page: P,
    steam: Option<u64>,
    depth: usize,
    pushed: bool,
}

// A banner can be replaced independently of its wordmark. Keep their keys
// together through pending decodes, interrupted transitions and reversals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Backdrop {
    pub hero: Option<&'static str>,
    pub logo: Option<&'static str>,
}

impl Backdrop {
    pub(crate) fn new(hero: &'static str, logo: &'static str) -> Option<Self> {
        let hero = (hero != "custom").then_some(hero);
        let logo = (logo != "custom").then_some(logo);
        (hero.is_some() || logo.is_some()).then_some(Self { hero, logo })
    }

    pub(crate) fn library(game: &Game) -> Option<Self> {
        Self::new(
            game.library_art(art::Kind::Hero),
            game.library_art(art::Kind::Logo),
        )
    }

    fn most_recent(self, cache: &[&str]) -> bool {
        match (self.hero, self.logo) {
            (Some(hero), Some(logo)) if hero != logo => cache.ends_with(&[hero, logo]),
            _ => cache.last().copied() == self.hero.or(self.logo),
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub active: bool,
    gesture: feedback::Gesture,
    pub tab: Tab,
    pub previous_tab: Tab,
    pub from_shortcut: bool,
    pub tab_direction: f32,
    pub tab_progress: f32,
    pub header_collapse: f32,
    // On Home this is the moving column, elsewhere the top visible row.
    pub scroll_row: f32,
    pub shelves: Vec<StoreShelf>,
    store_returns: Vec<shelves::SectionReturn>,
    pub store_slide: Option<shelves::StoreSlide>,
    pub shelf_scroll: f32,
    pub shelf_col: f32,
    shelf_from: Option<(f32, f32)>,
    pub rows: Vec<Entry>,
    pub painted_tile: Cell<Option<(usize, [f32; 5])>>,
    pub splash: Option<Splash>,
    action_binding: Option<ActionBinding>,
    pub sheet: Option<Sheet>,
    pub card: Option<ProductCard>,
    pub awards: Option<AwardBrowser>,
    pub photos: Option<PhotoAlbum>,
    pub addons: Option<Addons>,
    pub wishes: Option<WishBrowser>,
    pub chat: Option<Chat>,
    drafts: chat::Drafts,
    pub search: CouchSearch,
    pub folders: folders::Library,
    pub hub: hub::Hub,
    store_index: Option<store_search::Catalog>,
    pub keyboard: bool,
    pub playstation: bool,
    pub previous_art: Option<Backdrop>,
    pub art: Option<Backdrop>,
    pub art_progress: f32,
    art_changed: Option<Instant>,
    art_owner: (u64, u64),
    pub previous: usize,
    pub progress: f32,
    pub cols: usize,
    pub lines: usize,
    positions: [usize; 5],
    filters: [usize; 5],
    revision: Option<Revision>,
    presence: Vec<Presence>,
    page_visit: Option<PageVisit>,
    home_return: Option<Entry>,
    download_return: Option<Entry>,
    tab_changed: Option<Instant>,
    scroll_from: Option<(f32, f32)>,
    changed: Option<Instant>,
    requested: bool,
}

// Keep one row of context above the selection, except on single-row screens.
pub(crate) fn first_row(index: usize, total: usize, cols: usize, lines: usize) -> usize {
    let cols = cols.max(1);
    (index / cols)
        .saturating_sub(usize::from(lines > 1))
        .min(total.div_ceil(cols).saturating_sub(lines.max(1)))
}

fn ease_out(elapsed: f32, duration: f32) -> f32 {
    1. - (1. - elapsed / duration).max(0.).powi(3)
}

impl State {
    fn sync_presence(&mut self, contacts: &[Contact]) -> bool {
        if self.tab != Tab::Friends && !(self.tab == Tab::Home && self.filter() == 2) {
            return false;
        }
        let mut changed = self.presence.len() != contacts.len();
        self.presence.truncate(contacts.len());
        for (i, f) in contacts.iter().enumerate() {
            let account = (f.store, f.id);
            let online = f.availability.online();
            if let Some(old) = self.presence.get_mut(i) {
                if old.account != account
                    || old.online != online
                    || old.app != f.app
                    || old.game != f.game
                {
                    old.account = account;
                    old.online = online;
                    old.app = f.app;
                    old.game.clone_from(&f.game);
                    changed = true;
                }
            } else {
                self.presence.push(Presence {
                    account,
                    online,
                    app: f.app,
                    game: f.game.clone(),
                });
            }
        }
        changed
    }

    pub fn filter(&self) -> usize {
        self.filters[self.tab as usize]
    }
    pub fn index(&self) -> usize {
        self.positions[self.tab as usize]
    }
    pub fn focused(&self) -> Option<&Entry> {
        if self.on_folder() {
            return None;
        }
        self.rows.get(self.index())
    }

    // None means a decode is still pending. Some(None) is a real transition
    // to the neutral wall, including games without a usable banner.
    fn advance_art(&mut self, ready: Option<Option<Backdrop>>, now: Instant, animate: bool) {
        const DURATION: f32 = 0.30;
        let mut t = self.art_changed.filter(|_| animate).map_or(1., |start| {
            (now.saturating_duration_since(start).as_secs_f32() / DURATION).min(1.)
        });
        if let Some(next) = ready.filter(|next| *next != self.art) {
            if t >= 1. {
                self.previous_art = self.art;
                self.art = next;
                self.art_changed = Some(now);
                t = if animate { 0. } else { 1. };
            } else if next == self.previous_art {
                // Reverse from the last blend instead of flashing either endpoint.
                std::mem::swap(&mut self.art, &mut self.previous_art);
                t = 1. - t;
                self.art_changed = now.checked_sub(Duration::from_secs_f32(t * DURATION));
            }
            // A third target waits for the current blend. Only the latest
            // focused key can start the next one, even during held navigation.
        }
        self.art_progress = t * t * (3. - 2. * t);
        if t >= 1. {
            self.previous_art = None;
            self.art_changed = None;
        }
    }

    fn select(&mut self, next: usize, animate: bool) {
        let next = next.min(self.rows.len().saturating_sub(1));
        let previous_shelf = self.shelf().map(|(row, _)| row);
        self.previous = if animate { self.index() } else { next };
        self.scroll_from = animate.then_some((self.scroll_row, self.header_collapse));
        self.shelf_from = animate.then_some((self.shelf_scroll, self.shelf_col));
        self.positions[self.tab as usize] = next;
        if let Some((row, col)) = self.shelf() {
            if animate && previous_shelf != Some(row) {
                // A pointer can open a different visible row before the next
                // frame. Its tiles were drawn at that row's own saved offset.
                self.shelf_col = self.shelves[row].selected as f32;
                self.shelf_from = Some((self.shelf_scroll, self.shelf_col));
            }
            self.shelves[row].selected = col;
        }
        self.changed = Some(Instant::now());
        self.requested = false;
    }
    fn update_scroll(&mut self, cols: usize, lines: usize) {
        if let Some((row, col)) = self.shelf() {
            let (y, x) = self.shelf_from.unwrap_or((row as f32, col as f32));
            self.shelf_scroll = y + (row as f32 - y) * self.progress;
            self.shelf_col = x + (col as f32 - x) * self.progress;
        }
        let target = if self.tab == Tab::Home {
            self.index()
        } else {
            first_row(self.index(), self.rows.len(), cols, lines)
        } as f32;
        let collapse = if self.tab != Tab::Home && self.index() >= cols {
            1.
        } else {
            0.
        };
        if self.cols != cols || self.lines != lines || self.progress >= 1. {
            self.scroll_from = None;
        }
        self.cols = cols;
        self.lines = lines;
        // A held stick may change target before a transition has finished.
        let (scroll, header) = self.scroll_from.unwrap_or((target, collapse));
        self.scroll_row = scroll + (target - scroll) * self.progress;
        self.header_collapse = header + (collapse - header) * self.progress;
    }

    fn step(&mut self, button: Pad) {
        if let Some((row, col)) = self.shelf() {
            self.step_shelf(row, col, button);
            return;
        }
        let cols = self.cols.max(1);
        let page = cols * self.lines.max(1);
        let index = self.index();
        let last = self.rows.len().saturating_sub(1);
        let target = match button {
            Pad::Left => index.saturating_sub(1),
            Pad::Right => (index + 1).min(last),
            Pad::Up if self.tab != Tab::Home && index >= cols => index - cols,
            Pad::Down if self.tab != Tab::Home && index / cols < last / cols => {
                (index + cols).min(last)
            }
            Pad::LT => index.saturating_sub(page),
            Pad::RT => (index + page).min(last),
            _ => return,
        };
        if target != self.index() {
            self.select(target, true);
        }
    }
}

impl Launcher {
    pub(crate) fn begin_couch(&mut self, cx: &mut Cx) {
        self.control_video(video::Control::Stop, cx);
        self.editing = false;
        self.studio.cancel_motion();
        self.rt.couch = State {
            active: true,
            drafts: std::mem::take(&mut self.rt.couch.drafts),
            ..Default::default()
        };
        self.check_couch_chat();
        self.couch_refresh();
        self.couch_sync_popup();
        self.couch_cue(sound::Cue::Open);
        cx.notify();
    }

    pub(crate) fn end_couch(&mut self, cx: &mut Cx) {
        self.couch_cue(sound::Cue::Close);
        if self
            .rt
            .couch
            .sheet
            .as_ref()
            .is_some_and(|s| s.settings.is_some() && self.popup == s.native)
        {
            self.popup = D::None;
        }
        self.cancel_hub_edit();
        self.stop_couch_trailer(cx);
        self.close_couch_wishes();
        self.close_couch_chat();
        self.rt.couch = State {
            drafts: std::mem::take(&mut self.rt.couch.drafts),
            ..Default::default()
        };
        self.studio.cancel_motion();
        self.last_frame = Instant::now();
        cx.notify();
    }

    pub(crate) fn couch_tab(&mut self, tab: Tab, cx: &mut Cx) {
        if !self.rt.couch.active || self.popup != D::None {
            return;
        }
        self.stop_couch_trailer(cx);
        self.close_couch_wishes();
        self.close_couch_chat();
        self.cancel_hub_edit();
        let state = &mut self.rt.couch;
        if state.tab != tab || tab != Tab::Store || state.filter() != 0 {
            state.store_returns.clear();
        }
        if state.tab == Tab::Downloads {
            state.download_return = state.focused().cloned();
        }
        if state.tab != tab {
            state.start_store_slide(tab);
            if state.tab == Tab::Home {
                state.home_return = state.focused().cloned();
            }
            state.from_shortcut = false;
            state.previous_tab = state.tab;
            state.tab_direction = if tab == state.tab.adjacent(true)
                || (tab != state.tab.adjacent(false) && tab as usize > state.tab as usize)
            {
                1.
            } else {
                -1.
            };
            state.tab_changed = Some(Instant::now());
        }
        state.sheet = None;
        state.card = None;
        state.awards = None;
        state.photos = None;
        state.addons = None;
        state.search.edit = None;
        state.tab = tab;
        state.revision = None;
        state.rows.clear();
        if tab == Tab::Downloads {
            self.wake_transfers();
        }
        if tab == Tab::Store {
            self.update_page(cx);
        }
        self.couch_refresh();
        cx.notify();
    }

    fn couch_rows(&mut self, tab: Tab, filter: usize, revision: &Revision) -> Vec<Entry> {
        let game = |i: usize| Entry::Game(i, self.games[i].uid.clone());
        match tab {
            Tab::Home => {
                let kind = match filter {
                    1 => HomeTab::Loved,
                    2 => HomeTab::Friends,
                    _ => HomeTab::Recent,
                };
                let games = self.home_ids(kind, library::now());
                [Entry::Shortcut(Tab::Store), Entry::Shortcut(Tab::Home)]
                    .into_iter()
                    .chain(games.into_iter().take(12).map(game))
                    .chain(std::iter::once(Entry::Shortcut(Tab::Library)))
                    .collect()
            }
            Tab::Library => self.couch_library_page(filter),
            Tab::Store => self.couch_store_rows(filter, revision),
            Tab::Friends => {
                // Keep both groups in roster order, including ties in presence.
                // The contact indices remain valid for profile and chat actions.
                let mut stars = Vec::new();
                let mut others = Vec::new();
                for (i, f) in self.rt.contacts.iter().enumerate() {
                    let visible = match filter {
                        1 => f.availability.online(),
                        2 => f.playing() && !self.blocked(f.app, &f.game),
                        3 => f.store == Store::Steam,
                        4 => f.store == Store::Epic,
                        _ => true,
                    };
                    if !visible {
                        continue;
                    }
                    let row = Entry::Friend(i, f.store, f.id);
                    if self.friend_starred(i) {
                        stars.push(row);
                    } else if filter != Tab::FRIEND_STARS {
                        others.push(row);
                    }
                }
                stars.extend(others);
                stars
            }
            Tab::Downloads => self.couch_downloads(filter),
        }
    }

    fn couch_refresh(&mut self) {
        self.couch_refresh_rows();
        self.bind_couch_action();
    }

    fn couch_refresh_rows(&mut self) {
        self.check_couch_search();
        self.check_couch_folders();
        let presence_changed = self.rt.couch.sync_presence(&self.rt.contacts);
        let owner = (self.rt.session, self.rt.user);
        let state = &mut self.rt.couch;
        let owner_changed = state.art_owner != owner;
        if owner_changed {
            state.art_owner = owner;
            state.art = None;
            state.previous_art = None;
            state.art_changed = None;
        }
        let state = &self.rt.couch;
        let tab = state.tab;
        let mut revision = Revision {
            session: self.rt.session,
            revision: self.rt.revision,
            games: self.games.len(),
            visibility: (
                self.rt.prefs.hidden.len(),
                self.rt.prefs.private.len(),
                self.rt.blocked_apps.len(),
                self.rt.blocked_names.len(),
            ),
            loading: self.rt.loading,
            friend_stars: (tab == Tab::Friends).then(|| self.friend_stars_version()),
            playing: (
                self.rt.playing.len(),
                self.rt.steam_game,
                self.rt.activity_generation,
            ),
            store: self.rt.shop.as_ref().map(|p| StoreRevision {
                profile: (self.rt.profile_key, self.rt.user),
                generation: self.rt.shop_generation,
                content: self.rt.shop_revision,
                regions: (self.region, p.region),
            }),
        };
        // Starting a game promotes it to the front of the rail or folder.
        // Defer only that reorder while its poster is expanding on screen.
        if matches!(tab, Tab::Home | Tab::Library) && self.couch_splash_uid().is_some() {
            if let Some(old) = &state.revision {
                revision.playing = old.playing;
            }
        }
        let valid = self.couch_valid() && self.couch_search_rows_valid();
        if !owner_changed
            && state.revision.as_ref() == Some(&revision)
            && tab != Tab::Downloads
            && !presence_changed
            && valid
        {
            return;
        }
        let filter = state.filter();
        let visibility_changed = state
            .revision
            .as_ref()
            .is_some_and(|r| r.visibility != revision.visibility);
        let market_changed = owner_changed
            || state.revision.as_ref().is_some_and(|r| {
                r.session != revision.session
                    || r.store.as_ref().map(|s| (s.profile, s.regions))
                        != revision.store.as_ref().map(|s| (s.profile, s.regions))
            });
        if market_changed || !valid || visibility_changed {
            // Catalog generations and prices can change without a new user.
            // Hide private art immediately, but retain a valid wall while
            // refreshing offers or rebuilding the same account's rows.
            if visibility_changed
                || !valid
                    && matches!(
                        state.focused(),
                        Some(Entry::Game(..) | Entry::Friend(..) | Entry::Download(..))
                    )
            {
                self.rt.couch.art = None;
                self.rt.couch.previous_art = None;
                self.rt.couch.art_changed = None;
            }
            self.rt.couch.store_index = None;
            if market_changed || tab != Tab::Store {
                self.rt.couch.shelves.clear();
                self.rt.couch.store_returns.clear();
            }
        }
        let state = &self.rt.couch;
        let previous_shelf = state
            .focused()
            .and_then(|_| state.shelf())
            .map(|(row, _)| state.shelves[row].title);
        let rows = self.couch_rows(tab, filter, &revision);
        let state = &self.rt.couch;
        let previous = state.focused().or(match tab {
            Tab::Home => state.home_return.as_ref(),
            Tab::Downloads => state.download_return.as_ref(),
            _ => None,
        });
        let retained = previous.and_then(|item| item.focus_in(&rows, self.rt.shop.as_ref()));
        let next = if tab == Tab::Home {
            // On a cold start the shortcuts can be painted before games arrive.
            if rows.len() > 3
                && state.rows.len() == 3
                && state.index() == 0
                && state.revision.as_ref().is_some_and(|r| r.loading)
            {
                2
            } else {
                retained.unwrap_or(if rows.len() > 3 { 2 } else { 0 })
            }
        } else if tab == Tab::Downloads && state.revision.is_none() {
            retained.unwrap_or(0)
        } else {
            // If a listing disappeared, stay in the same section even when
            // new rows were inserted above it.
            retained
                .or_else(|| {
                    let title = previous_shelf?;
                    let shelf = state.shelves.iter().find(|s| s.title == title)?;
                    Some(shelf.start + shelf.selected)
                })
                .unwrap_or(state.index())
                .min(rows.len().saturating_sub(1))
        };
        let reset = state.revision.is_none()
            || previous.is_none() != rows.is_empty()
            || next != state.index()
            || (previous.is_some() && retained.is_none());
        let state = &mut self.rt.couch;
        if tab == Tab::Home {
            state.home_return = None;
        } else if tab == Tab::Downloads {
            state.download_return = None;
        }
        state.rows = rows;
        if state.rows.is_empty() {
            if let Some(editor) = state.search.edit.as_mut() {
                editor.results = false;
            }
        }
        state.revision = Some(revision);
        if reset {
            state.select(next, false);
        } else if let Some((row, col)) = state.shelf() {
            state.shelves[row].selected = col;
        }
    }

    fn couch_valid(&self) -> bool {
        match self.rt.couch.focused() {
            Some(Entry::Game(i, uid)) => self.games.get(*i).is_some_and(|g| {
                g.uid == *uid
                    && if self.rt.couch.tab == Tab::Home {
                        self.public_game(g)
                    } else {
                        self.visible(g) && self.in_couch_folder(*i)
                    }
            }),
            Some(Entry::Friend(i, store, id)) => self
                .rt
                .contacts
                .get(*i)
                .is_some_and(|f| f.id == *id && f.store == *store),
            Some(Entry::Download(i, target)) => self.couch_download_row(*i, target).is_some(),
            Some(Entry::Offer(listing)) => listing.resolve(self).is_some(),
            _ => true,
        }
    }

    pub(crate) fn prepare_couch(&mut self, w: &mut Window, cx: &mut Cx) {
        self.check_couch_wishes();
        self.couch_refresh();
        self.prepare_couch_store_preview(cx);
        self.prepare_hub(w, cx);
        self.couch_sync_popup();
        if self.prepare_couch_splash(w, cx) {
            return;
        }
        if self.rt.video.couch.is_some() {
            if self.couch_trailer_current() {
                return;
            }
            self.stop_couch_trailer(cx);
        }
        if self.prepare_couch_addons(w)
            || self.prepare_couch_photos(w, cx)
            || self.prepare_couch_awards(w, cx)
        {
            return;
        }
        if self.prepare_couch_chat(w, cx) {
            return;
        }
        let product = self.prepare_couch_product(w, cx);
        // The last frame of a section transition renews its input token.
        // Bind the primary action to the same page that will be painted.
        if product && self.rt.couch.card.as_ref().is_some_and(|c| c.home) {
            self.bind_couch_action();
        }
        // The details and Home share one wall, even after the rail slides out.
        if product && !self.rt.couch.card.as_ref().is_some_and(|c| c.home) {
            return;
        }
        if self.prepare_couch_wishes(w, cx) {
            return;
        }
        let size = w.viewport_size();
        let (cols, lines) = self.couch_grid(size.width.into(), size.height.into());
        let target = self.rt.couch.focused().and_then(|e| self.couch_art(e));
        let key = target.and_then(|art| art.hero);
        // Protect both sides of the visible blend and the pending pair.
        if target.is_some_and(|a| !a.most_recent(&self.recent_art)) {
            for name in [self.rt.couch.previous_art, self.rt.couch.art, target]
                .into_iter()
                .flatten()
                .flat_map(|art| [art.hero, art.logo])
                .flatten()
            {
                self.remember_art(name, w, cx);
            }
        }
        if let Some(logo) = target
            .and_then(|a| a.logo)
            .filter(|k| Some(*k) != key && art::has_logo(k))
        {
            let _ = w.use_asset::<art::Art>(&(logo, art::Kind::Logo), cx);
        }
        // Covers use the same local asset as the grid. Prime the Options
        // icon too, but never start an icon download on each focus change.
        if let Some(Entry::Game(i, _)) = self.rt.couch.focused() {
            if self.couch_valid() {
                let g = &self.games[*i];
                for kind in [art::Kind::Cover, art::Kind::AppIcon(g.steam)] {
                    if g.custom_art(kind) {
                        let _ = w.use_asset::<art::Art>(&(g.library_art(kind), kind), cx);
                    }
                }
            }
        }
        let ready = match key {
            Some(name) => w
                .use_asset::<art::Art>(&(name, art::Kind::Hero), cx)
                .map(|result| {
                    if result.is_ok() {
                        target
                    } else {
                        target.and_then(|a| Backdrop::new("custom", a.logo?))
                    }
                }),
            None => Some(target),
        };
        let state = &mut self.rt.couch;
        let elapsed = state
            .changed
            .map_or(1., |time| time.elapsed().as_secs_f32());
        let animate = self.motion && w.is_window_active();
        state.progress = if animate {
            ease_out(elapsed, 0.235)
        } else {
            1.
        };
        state.advance_tab(animate);
        state.update_scroll(cols, lines);
        state.advance_art(ready, Instant::now(), animate);
        if (animate && elapsed < 0.235) || state.tab_progress < 1. || state.art_changed.is_some() {
            w.request_animation_frame();
        }
        if product || self.rt.couch.search.edit.is_some() {
            return;
        }
        // Avoid starting network requests for every card while a stick is held.
        if !self.rt.couch.requested && !self.rt.loading && w.is_window_active() {
            if elapsed >= 0.235 {
                self.rt.couch.requested = true;
                if let Some(Entry::Game(i, uid)) = self.rt.couch.focused() {
                    if !self.rt.prefs.private.contains(uid) {
                        self.load_controller_support(*i, cx);
                    }
                }
            } else if !self.motion {
                self.rt.couch.requested = true;
                cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(240))
                        .await;
                    let _ = weak.update(cx, |a, cx| {
                        if a.rt.couch.active
                            && a.rt
                                .couch
                                .changed
                                .is_some_and(|t| t.elapsed() >= Duration::from_millis(235))
                        {
                            a.rt.couch.requested = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub(crate) fn couch_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) {
        let button = gamepad::keyboard(&event.keystroke.key);
        self.couch_gesture(button, |me| me.couch_key_action(event, cx));
    }

    fn couch_key_action(&mut self, event: &KeyDownEvent, cx: &mut Cx) {
        if self.couch_splash_uid().is_some() {
            if !event.is_held {
                self.couch_splash_input(gamepad::keyboard(&event.keystroke.key), cx);
            }
            return;
        }
        if self.couch_launch_key(event, cx) || self.couch_chat_key(event, cx) {
            return;
        }
        if self.rt.couch.addons.is_none()
            && self.rt.couch.photos.is_none()
            && self.rt.couch.awards.is_none()
            && self.rt.video.couch.is_none()
            && self.rt.couch.wishes.is_none()
            && self.couch_search_key(event, cx)
        {
            return;
        }
        let key = &event.keystroke;
        if key.modifiers.control
            && matches!(key.key.as_str(), "f" | "а")
            && !event.is_held
            && self.rt.couch.addons.is_none()
            && self.rt.couch.photos.is_none()
            && self.rt.couch.awards.is_none()
            && self.rt.couch.sheet.is_none()
            && self.rt.video.couch.is_none()
            && self.rt.couch.card.as_ref().is_some_and(|c| {
                c.home
                    && !c.zoom
                    && self.games.get(c.index).is_some()
                    && self.has_couch_awards(c.index)
            })
        {
            self.couch_input(Pad::Back, cx);
            self.rt.couch.keyboard = true;
            return;
        }
        if key.modifiers.control || key.modifiers.alt {
            return;
        }
        if let Some(button) = gamepad::keyboard(&key.key) {
            if !event.is_held
                || matches!(
                    button,
                    Pad::Left | Pad::Right | Pad::Up | Pad::Down | Pad::LT | Pad::RT
                )
            {
                self.couch_input(button, cx);
                self.rt.couch.keyboard = true;
            }
        }
    }

    fn couch_friend_profile(&mut self, i: usize, cx: &mut Cx) {
        let service = self.rt.contacts[i].store;
        self.open_couch_page(Some(service), cx, |app, cx| {
            if !app.open_friend_profile(i, cx) {
                if app.popup == D::None {
                    app.notice("Не удалось открыть профиль друга.");
                }
                return false;
            }
            app.update_page(cx);
            true
        });
    }

    pub(crate) fn couch_hub_storage(&mut self, cx: &mut Cx) {
        self.open_couch_page(None, cx, |app, cx| {
            app.act(A::Go(P::Storage), cx);
            app.page == P::Storage
        });
    }

    pub(crate) fn couch_hub_story(&mut self, i: usize, cx: &mut Cx) {
        if !self
            .games
            .get(i)
            .is_some_and(|g| self.public_game(g) && self.rt.feed.contains_key(&g.uid))
        {
            self.couch_tab(Tab::Library, cx);
            return;
        }
        self.open_couch_page(None, cx, |app, cx| {
            // Reuse the library reader's source, privacy and official URL
            // checks without animating from an unrelated desktop card.
            app.studio.origin = None;
            app.act(A::FeedArticle(i), cx);
            app.page == P::Article && app.popup == D::None
        });
    }

    fn open_couch_page(
        &mut self,
        service: Option<Store>,
        cx: &mut Cx,
        open: impl FnOnce(&mut Self, &mut Cx) -> bool,
    ) {
        if !self.rt.couch.active || self.popup != D::None {
            return;
        }
        let depth = self.history.len();
        let origin = (self.page, self.scroll);
        self.rt.couch.active = false;
        if !open(self, cx) {
            self.rt.couch.active = true;
            return;
        }
        self.rt.couch.page_visit = Some(PageVisit {
            profile: self.rt.profile_key,
            service: service.map(|store| (store, self.request_generation(store))),
            page: self.page,
            steam: self.rt.decorations.friend,
            depth: self.history.len(),
            // A full history drops its oldest page, and the news reader
            // coalesces earlier articles, so depth alone isn't sufficient.
            pushed: self.history.len() > depth
                || ((self.page != origin.0 || self.page == P::Showcase)
                    && self.history.last().is_some_and(|r| (r.0, r.1) == origin)),
        });
    }

    pub(super) fn couch_page_open(&self) -> bool {
        self.rt.couch.page_visit.is_some_and(|v| {
            !self.rt.couch.active
                && self.rt.profile_key == v.profile
                && v.service
                    .is_none_or(|(store, generation)| generation == self.request_generation(store))
        })
    }

    pub(super) fn resume_couch_page(&mut self, cx: &mut Cx) -> bool {
        let Some(visit) = self.rt.couch.page_visit else {
            return false;
        };
        if !self.couch_page_open()
            || self.page != visit.page
            || self.rt.decorations.friend != visit.steam
            || self.history.len() > visit.depth
        {
            return false;
        }
        if visit.pushed {
            self.go_back();
        }
        self.rt.couch.page_visit = None;
        self.rt.couch.active = true;
        self.couch_refresh();
        if visit.service.is_none() {
            // Keep the hub's own tile selection intact across a roster or
            // library refresh that moved the shortcut to another column.
            if let Some(index) = self
                .rt
                .couch
                .rows
                .iter()
                .position(|row| matches!(row, Entry::Shortcut(Tab::Home)))
            {
                self.rt.couch.select(index, false);
                self.bind_couch_action();
            }
        }
        // While a desktop page is open the Back button and Escape
        // bypass couch_input. A controller already owns its gesture.
        if self.rt.couch.gesture == feedback::Gesture::Idle {
            self.couch_cue(sound::Cue::Back);
        }
        cx.notify();
        true
    }

    pub(crate) fn couch_input(&mut self, button: Pad, cx: &mut Cx) {
        self.couch_gesture(Some(button), |me| me.couch_dispatch(button, cx));
    }

    fn couch_dispatch(&mut self, button: Pad, cx: &mut Cx) {
        self.rt.updater.activity();
        if self.agreement.is_some() {
            self.agreement_key(
                match button {
                    Pad::B | Pad::Back => "escape",
                    Pad::A => "enter",
                    Pad::X => "space",
                    Pad::Up => "up",
                    Pad::Down => "down",
                    Pad::LB => "pageup",
                    Pad::RB => "pagedown",
                    _ => return,
                },
                cx,
            );
            return;
        }
        if self.couch_page_open() {
            self.rt.couch.keyboard = false;
            match button {
                Pad::B | Pad::Back => self.act(A::Back, cx),
                _ if self.popup != D::None => {}
                _ => {
                    let delta = match button {
                        Pad::Up => -100.,
                        Pad::Down => 100.,
                        Pad::LT | Pad::LB => -540.,
                        Pad::RT | Pad::RB => 540.,
                        _ => return,
                    };
                    self.target = (self.target + delta).clamp(0., self.limit);
                    cx.notify();
                }
            }
            return;
        }
        if !self.rt.couch.active {
            return;
        }
        self.rt.couch.keyboard = false;
        if self.couch_splash_input(Some(button), cx) {
            return;
        }
        if let Some(ticket) = self.rt.video.couch {
            self.couch_trailer_input(ticket, button, cx);
            return;
        }
        if !self.check_couch_addons()
            || !self.check_couch_photos()
            || !self.check_couch_wishes()
            || !self.check_couch_awards()
            || !self.check_couch_chat()
            || !self.check_couch_search()
            || !self.check_couch_product()
        {
            cx.notify();
            return;
        }
        let previous = self.rt.couch.sheet.as_ref().map(|s| s.id);
        self.couch_sync_popup();
        if previous != self.rt.couch.sheet.as_ref().map(|s| s.id)
            && (button == Pad::A || previous.is_some())
        {
            cx.notify();
            return;
        }
        if self.couch_launch_input(button, cx) || self.couch_settings_input(button, cx) {
            // Focus and value changes belong to the settings layer.
        } else if let Some(sheet) = self.rt.couch.sheet.as_mut() {
            let len = sheet.choices.len();
            match button {
                Pad::LT if sheet.components.is_some() => sheet.selected = 0,
                Pad::RT if sheet.components.is_some() => sheet.selected = len.saturating_sub(1),
                Pad::Up | Pad::Left | Pad::LB | Pad::LT => {
                    sheet.selected = sheet.selected.saturating_sub(1)
                }
                Pad::Down | Pad::Right | Pad::RB | Pad::RT => {
                    sheet.selected = (sheet.selected + 1).min(len.saturating_sub(1))
                }
                Pad::A => {
                    let (id, selected) = (sheet.id, sheet.selected);
                    self.couch_choose(id, selected, cx);
                }
                Pad::B | Pad::Start | Pad::Back => self.couch_dismiss(cx),
                _ => {}
            }
        } else if let Some(dlc) = &self.rt.couch.addons {
            self.couch_addon_input(dlc.ticket, DlcPress::Button(button), cx);
        } else if let Some(album) = &self.rt.couch.photos {
            self.couch_photo_input(album.ticket, PhotoPress::Button(button), cx);
        } else if let Some(browser) = self.rt.couch.awards.as_ref() {
            self.couch_awards_command(browser.ticket, AwardPress::Button(button), cx);
        } else if let Some(chat) = self.rt.couch.chat.as_ref() {
            self.couch_chat_command(chat.ticket, ChatCommand::Button(button), cx);
        } else if self.rt.couch.card.is_some() {
            self.couch_product_input(button, cx);
        } else if let Some(list) = self.rt.couch.wishes.as_ref() {
            self.couch_wish_input(list.ticket, WishPress::Button(button), cx);
        } else if self.rt.couch.search.edit.is_some() {
            self.couch_search_input(SearchPress::Pad(button), cx);
        } else if self.hub_input(button, cx) {
            // Focus stays in the widget grid until Up or Back releases it.
        } else if self.couch_folder_input(button) {
            // Folder navigation shares the game grid's tab, filters and search.
        } else {
            let tab = self.rt.couch.tab;
            match button {
                Pad::LB | Pad::RB => self.couch_tab(tab.adjacent(button == Pad::RB), cx),
                Pad::Down if tab == Tab::Home && self.couch_valid() => {
                    match self.rt.couch.focused() {
                        Some(Entry::Game(i, _)) => self.open_home_game(*i, cx),
                        Some(Entry::Shortcut(_)) => self.couch_activate(false, cx),
                        _ => {}
                    }
                }
                Pad::Up
                    if self.rt.couch.from_shortcut
                        && self.rt.couch.shelf().map_or_else(
                            || self.rt.couch.index() < self.rt.couch.cols.max(1),
                            |(row, col)| {
                                row == 0 && (col <= 1 || !self.rt.couch.shelves[row].deal_stack())
                            },
                        ) =>
                {
                    self.couch_tab(Tab::Home, cx)
                }
                Pad::Left | Pad::Right | Pad::Up | Pad::Down | Pad::LT | Pad::RT => {
                    let old = self.rt.couch.index();
                    self.rt.couch.step(button);
                    if self.rt.couch.index() != old {
                        self.bind_couch_action();
                    }
                }
                Pad::Start => self.couch_options(),
                Pad::X if tab == Tab::Store => self.open_couch_wishes(cx),
                Pad::Y => self.couch_filters(),
                Pad::Back if matches!(tab, Tab::Library | Tab::Store) => self.open_couch_search(cx),
                Pad::B if self.rt.couch.filtered() => self.clear_couch_search(),
                Pad::B if tab == Tab::Store && self.back_couch_store_section() => {}
                Pad::A if self.rt.couch.filtered() && self.rt.couch.rows.is_empty() => {
                    self.open_couch_search(cx)
                }
                Pad::A if self.rt.couch.rows.is_empty() && self.rt.couch.filter() != 0 => {
                    self.couch_filters()
                }
                Pad::A if self.rt.couch.rows.is_empty() => match tab {
                    Tab::Home | Tab::Downloads => self.couch_tab(Tab::Library, cx),
                    Tab::Store if !self.rt.shop_refresh => self.act(A::Ui(Cmd::RefreshStore), cx),
                    Tab::Friends | Tab::Library if !self.rt.loading => {
                        self.couch_settings(settings::Group::Accounts, 0, false);
                    }
                    _ => {}
                },
                Pad::A | Pad::X if self.couch_valid() => self.couch_activate(button == Pad::X, cx),
                Pad::B if tab != Tab::Home => self.couch_tab(Tab::Home, cx),
                Pad::B | Pad::Back => self.toggle_couch(cx),
                _ => {}
            }
        }
        if self.rt.couch.active {
            self.prepare_couch_store_preview(cx);
            self.couch_sync_popup();
        }
        cx.notify();
    }

    pub(crate) fn couch_pick(&mut self, tab: Tab, index: usize, entry: &Entry, cx: &mut Cx) {
        let state = &self.rt.couch;
        if !state.active
            || state.tab != tab
            || state.sheet.is_some()
            || self.popup != D::None
            || state.search.edit.is_some()
            || state.card.is_some()
            || state.wishes.is_some()
            || state.photos.is_some()
            || state.addons.is_some()
            || state.awards.is_some()
            || state.chat.is_some()
            || state.rows.get(index).is_none_or(|row| !row.same(entry))
            || matches!(entry, Entry::Download(i, target) if self.couch_download_row(*i, target).is_none())
        {
            return;
        }
        let activate = (index == state.index() && !state.on_folder())
            || matches!(entry, Entry::Shortcut(Tab::Library) | Entry::Friend(..));
        if index != state.index() || state.on_folder() {
            if tab == Tab::Library {
                self.rt.couch.folders.cursor = None;
            }
            self.rt.couch.select(index, true);
            self.bind_couch_action();
            self.prepare_couch_store_preview(cx);
            cx.notify();
        }
        if activate {
            self.couch_input(Pad::A, cx);
        }
    }

    pub(crate) fn couch_sheet_pick(&mut self, id: u64, choice: Option<usize>, cx: &mut Cx) {
        if !self.rt.couch.active
            || !self.check_couch_addons()
            || !self.check_couch_photos()
            || !self.check_couch_wishes()
            || !self.check_couch_awards()
            || !self.check_couch_chat()
            || !self.check_couch_search()
            || !self.check_couch_product()
        {
            cx.notify();
            return;
        }
        self.couch_sync_popup();
        if self
            .rt
            .couch
            .sheet
            .as_ref()
            .is_none_or(|s| s.id != id || s.presented.get().is_none())
        {
            cx.notify();
            return;
        }
        self.rt.updater.activity();
        if let Some(index) = choice {
            self.couch_choose(id, index, cx);
        } else {
            self.couch_dismiss(cx);
        }
        if self.rt.couch.active {
            self.couch_sync_popup();
        }
        cx.notify();
    }

    pub(crate) fn couch_menu(&mut self) {
        let mut menu = Sheet::new("Big Picture", "DASH");
        menu.binding = Some(settings::Binding::new(self));
        if let Some(target) = self.chat_alert_target() {
            menu.push("chat", "Открыть новый чат", Order::Chat(target));
        }
        menu.push("game", "Продолжить", Order::Dismiss);
        if self.rt.couch.card.is_none() {
            if self.rt.couch.tab == Tab::Store {
                menu.push("heart_on", "Желаемое", Order::Wishes);
            }
            let label = if self.rt.couch.tab == Tab::Store {
                "Поиск в магазине"
            } else {
                "Поиск в библиотеке"
            };
            menu.push("search", label, Order::Search);
        }
        if self.region.includes(Store::Steam) {
            menu.push("bag", "Корзина Steam", Order::Act(A::Show(D::Cart)));
        }
        let group = match self.rt.couch.tab {
            Tab::Store => {
                menu.action("bag", "Обновить магазин", Cmd::RefreshStore);
                settings::Group::Pad
            }
            Tab::Downloads => settings::Group::Downloads,
            _ => {
                menu.action("library", "Обновить библиотеку", Cmd::Sync);
                settings::Group::Pad
            }
        };
        menu.push("gear", "Настройки", Order::Settings(group));
        menu.push("back", "Выйти из Big Picture", Order::Exit);
        self.rt.couch.sheet = Some(menu);
    }

    fn couch_filters(&mut self) {
        let state = &self.rt.couch;
        let mut menu = Sheet::new(state.tab.name(), "Что показать");
        if state.tab == Tab::Library {
            menu.note = "Фильтры и сортировка".into();
            menu.push(
                "sort",
                format!("Сортировка  ·  {}", state.folders.sort.label()),
                Order::Sort(None),
            );
        }
        for (i, label) in state.tab.filters().iter().enumerate() {
            let unavailable = state.tab == Tab::Store
                && store_filter(i).is_some_and(|store| !self.region.includes(store));
            if !unavailable {
                if i == state.filter() {
                    menu.selected = menu.choices.len();
                }
                menu.push(
                    if i == state.filter() {
                        "check"
                    } else if state.tab == Tab::Friends && i == Tab::FRIEND_STARS {
                        "star"
                    } else {
                        "filter"
                    },
                    *label,
                    Order::Filter(i),
                );
            }
        }
        if let Some((focused, _)) = state.shelf() {
            menu.note = "Фильтры и разделы".into();
            for (i, section) in state.shelves.iter().enumerate() {
                menu.push(
                    if i == focused { "check" } else { "bag" },
                    section.title,
                    Order::StoreSection(section.title),
                );
            }
        }
        if state.tab == Tab::Downloads {
            let count = self.couch_finished_rows().len();
            menu.binding = Some(settings::Binding::new(self));
            if count > 0 {
                menu.push(
                    "clock",
                    format!("Завершено · {count}"),
                    Order::DownloadHistory(count),
                );
            }
        }
        self.rt.couch.sheet = Some(menu);
    }

    pub(crate) fn couch_action_binding(&self, entry: &Entry) -> ActionBinding {
        let mut binding = ActionBinding {
            session: self.rt.session,
            account: (self.rt.profile_key, self.rt.user),
            tab: self.rt.couch.tab,
            folder: self
                .rt
                .couch
                .folders
                .opened
                .as_ref()
                .filter(|_| self.rt.couch.tab == Tab::Library)
                .map(|f| f.slot),
            card: self
                .rt
                .couch
                .card
                .as_ref()
                .map(|c| (c.ticket, c.page_token)),
            game: None,
            running_window: None,
            offer: None,
            repair: None,
            transfer: None,
            download: None,
            label: None,
        };
        match entry {
            Entry::Game(i, uid) => {
                if let Some(game) = self.games.get(*i).filter(|g| g.uid == *uid) {
                    binding.game = Some(BoundGame::new(*i, game));
                    if self.is_playing(game) {
                        binding.running_window = self.running_game_stamp(*i);
                    }
                    binding.transfer = self.transfer_for(game).map(|n| self.rt.transfer_key(n));
                    binding.label = Some(self.couch_primary(entry));
                    if self.damaged_store_copy(game) {
                        if let GameAccess::Repair(ticket) = self.game_access(game) {
                            binding.repair = Some(ticket);
                        }
                    }
                }
            }
            Entry::Offer(listing) => binding.offer = Some(listing.control_key()),
            Entry::Download(n, target) => {
                if let Some((_, section)) = self.couch_download_row(*n, target) {
                    binding.transfer = Some(self.rt.transfer_key(*n));
                    binding.download = Some((self.rt.couch.filter(), section));
                    binding.label = Some(self.couch_primary(entry));
                }
            }
            _ => {}
        }
        binding
    }

    fn bind_couch_action(&mut self) {
        self.rt.couch.action_binding = self
            .rt
            .couch
            .focused()
            .filter(|e| matches!(e, Entry::Game(..) | Entry::Download(..)))
            .map(|entry| self.couch_action_binding(entry));
    }

    fn couch_transfer_button(&self, n: usize) -> Option<(&'static str, &'static str)> {
        let t = self.rt.transfers.get(n)?;
        ((self.rt.installs.can_control(t) || t.phase == Phase::Update)
            && !self.rt.installs.game_settings_only(t))
        .then(|| self.rt.transfer_command(t))
    }

    fn couch_control_transfer(&mut self, n: usize, cancel: bool, cx: &mut Cx) {
        let Some(key) = self
            .rt
            .couch
            .action_binding
            .as_ref()
            .and_then(|b| b.transfer)
            .filter(|&key| self.rt.transfer_index(key) == Some(n))
        else {
            return;
        };
        if cancel {
            self.act(A::Ui(Cmd::AskCancel(key)), cx);
        } else if self.couch_transfer_button(n).is_some() {
            self.couch_accepted();
            self.act(A::Ui(Cmd::Transfer(key)), cx);
        } else {
            let t = &self.rt.transfers[n];
            let note = if self.rt.installs.waiting_on_game(t) {
                "Операция в очереди до выхода из игры. Паузу на время игры можно изменить в настройках загрузок."
            } else if self.rt.installs.contains(&t.target) {
                self.rt.installs.label(t)
            } else {
                "Файлами управляет другая программа. DASH показывает ход загрузки."
            };
            let mut sheet = Sheet::new(&t.title, note);
            sheet.push("back", "Назад", Order::Dismiss);
            if self.rt.installs.contains(&t.target) {
                sheet.binding = Some(settings::Binding::new(self));
                sheet.push(
                    "gear",
                    "Настройки загрузок",
                    Order::Settings(
                        if self.rt.installs.waiting_on_schedule(t) {
                            settings::Group::Schedule
                        } else {
                            settings::Group::Downloads
                        },
                    ),
                );
            }
            self.rt.couch.sheet = Some(sheet);
        }
    }

    fn couch_access_label(access: GameAccess, installed: bool) -> &'static str {
        match access {
            GameAccess::Repair(_) => "Проверить файлы",
            GameAccess::Ready if installed => "Играть",
            GameAccess::Ready => "Установить",
            GameAccess::Checking => "Проверка…",
            GameAccess::SignIn(_) => "Войти",
            GameAccess::Missing(_) | GameAccess::Owner => "Выбрать аккаунт",
            GameAccess::Source => "Выбрать источник",
            GameAccess::Retry => "Проверить ещё раз",
        }
    }

    fn couch_launch(&self, i: usize) -> (&'static str, Option<A>) {
        let game = &self.games[i];
        let access = self.game_access(game);
        if access == GameAccess::Source || self.needs_choice(i) {
            return ("Выбрать источник", Some(A::Show(D::Choose(i, true))));
        }
        let action = match access {
            GameAccess::Ready => Some(A::Ui(Cmd::Game(i, GameAction::Launch))),
            GameAccess::Missing(store) => Some(A::Show(D::Connect(store))),
            _ => self.game_access_action(i, access),
        };
        (Self::couch_access_label(access, game.installed()), action)
    }

    fn couch_primary_button(&self, entry: &Entry) -> (&'static str, &'static str) {
        match entry {
            Entry::Shortcut(Tab::Home) => ("Дом", "dash_outline"),
            Entry::Shortcut(Tab::Store) => ("Открыть магазин", "bag"),
            Entry::Shortcut(_) => ("Открыть библиотеку", "library"),
            Entry::Game(i, _) => {
                let g = &self.games[*i];
                if self.is_playing(g) {
                    ("Вернуться в игру", "play")
                } else if self.rt.starting.contains(&g.uid) {
                    if self.rt.pending.contains_key(&g.uid) {
                        ("Отменить запуск", "x")
                    } else {
                        ("Запуск…", "play")
                    }
                } else if let Some(n) = self.transfer_for(g) {
                    self.couch_transfer_button(n)
                        .unwrap_or(("Сведения", "info"))
                } else {
                    let (label, action) = self.couch_launch(*i);
                    let icon = match action {
                        Some(A::Ui(Cmd::RepairCopy(..))) => "check",
                        Some(A::Ui(Cmd::Game(_, GameAction::Launch))) if g.installed() => "play",
                        Some(A::Ui(Cmd::Game(_, GameAction::Launch))) => "download",
                        Some(A::Show(D::Choose(..))) => "gear",
                        None => "clock",
                        _ => "people",
                    };
                    (label, icon)
                }
            }
            Entry::Offer(..) => ("Об игре", "info"),
            Entry::Friend(..) => ("Профиль", "person"),
            Entry::Download(n, _) => self
                .couch_transfer_button(*n)
                .unwrap_or(("Сведения", "info")),
        }
    }

    pub(crate) fn couch_primary(&self, entry: &Entry) -> &'static str {
        self.couch_primary_button(entry).0
    }

    pub(crate) fn couch_primary_icon(&self, entry: &Entry) -> &'static str {
        self.couch_primary_button(entry).1
    }

    pub(crate) fn couch_extra(&self, entry: &Entry) -> Option<&'static str> {
        match entry {
            Entry::Game(..) | Entry::Friend(..) => Some("Действия"),
            Entry::Download(n, target)
                if self
                    .couch_download_row(*n, target)
                    .is_some_and(|(t, _)| self.rt.installs.can_control(t)) =>
            {
                Some("Отменить")
            }
            _ => None,
        }
    }

    fn couch_activate(&mut self, extra: bool, cx: &mut Cx) {
        let Some(entry) = self.rt.couch.focused().cloned() else {
            return;
        };
        // X on a game only opens its action menu. It must remain available
        // while a new download action is being bound to the primary button.
        if (matches!(entry, Entry::Download(..)) || (!extra && matches!(entry, Entry::Game(..))))
            && self.rt.couch.action_binding.as_ref() != Some(&self.couch_action_binding(&entry))
        {
            cx.notify();
            return;
        }
        if extra && self.couch_extra(&entry).is_none() {
            return;
        }
        match entry {
            Entry::Shortcut(Tab::Home) => {
                self.hub_input(Pad::Down, cx);
            }
            Entry::Shortcut(tab) => {
                if tab == Tab::Store {
                    self.rt.couch.filters[tab as usize] = 0;
                    self.rt.couch.positions[tab as usize] = 0;
                }
                self.couch_tab(tab, cx);
                if tab == Tab::Store && self.rt.couch.filtered() {
                    self.clear_couch_search();
                    self.rt.couch.select(0, false);
                }
                // Down from the home shortcut lands on the first visible
                // row. Up can then take the player straight back to the tile.
                let state = &mut self.rt.couch;
                state.from_shortcut = true;
                if tab == Tab::Library
                    && !state.filtered()
                    && state.folders.opened.is_none()
                    && !state.folders.tiles.is_empty()
                {
                    state.select(0, false);
                    state.folders.cursor = Some(0);
                    self.bind_couch_action();
                }
            }
            Entry::Game(i, _) => {
                let g = &self.games[i];
                if extra {
                    self.rt.couch.sheet = Some(self.couch_game_sheet(i));
                } else if self.is_playing(g) {
                    if self.resume_running_game(i, cx) {
                        self.couch_accepted();
                    }
                } else if self.rt.starting.contains(&g.uid) {
                    if self.rt.pending.contains_key(&g.uid) {
                        self.couch_accepted();
                        self.act(A::Ui(Cmd::Game(i, GameAction::Cancel)), cx);
                    }
                } else if let Some(n) = self.transfer_for(g) {
                    self.couch_control_transfer(n, false, cx);
                } else if let (_, Some(action)) = self.couch_launch(i) {
                    self.couch_accepted();
                    self.act(action, cx);
                }
            }
            Entry::Offer(listing) => {
                if let Some(i) = listing
                    .resolve(self)
                    .and_then(|product| self.resolve_product(product))
                {
                    self.open_couch_product(i, Some(listing), cx);
                } else {
                    self.notice("Предложение больше недоступно. Обновите магазин.");
                }
            }
            Entry::Friend(i, ..) => {
                if extra {
                    self.act(A::Show(D::Friend(i)), cx);
                } else {
                    self.couch_friend_profile(i, cx);
                }
            }
            Entry::Download(n, _) => self.couch_control_transfer(n, extra, cx),
        }
    }

    fn couch_game_sheet(&self, i: usize) -> Sheet {
        let g = &self.games[i];
        let mut facts = vec![g.store.label().to_owned(), duration(g.time)];
        if g.installed() && g.gb != 0 {
            facts.push(format!("{} ГБ", g.gb));
        }
        let mut sheet = Sheet::new(&g.title, facts.join("   ·   "));
        sheet.bind(i, g);
        sheet.binding = Some(settings::Binding::new(self));
        self.add_game_options(i, &mut sheet);
        if let Some(owner) = self.capture_owner(i) {
            sheet.push("grid", "Скриншоты", Order::Photos(i, owner));
        }
        self.couch_addon_row(i, &mut sheet);
        if matches!(self.rt.couch.tab, Tab::Home | Tab::Library)
            && self.rt.couch.card.is_none()
            && self.visible(g)
        {
            sheet.push("game", "Страница игры", Order::LibraryGame(i));
        }
        if self.couch_game_idle(g) {
            if g.sources
                .first()
                .is_some_and(|s| self.rt.owners(&s.target).len() > 1)
            {
                sheet.action("people", "Выбрать владельца", Cmd::SelectOwner(i));
            }
            if g.sources.len() > 1 {
                sheet.push(
                    "list",
                    "Выбрать источник запуска",
                    Order::Act(A::Show(D::Choose(i, true))),
                );
            }
        }
        self.couch_launch_rows(i, &mut sheet);
        if self.stores(i) != (0, false) {
            sheet.push("bag", "Страница в магазине", Order::Product(i));
        }
        sheet.push(
            "library",
            "Подробнее в основном окне",
            Order::Desktop(A::Go(P::Game(i))),
        );
        sheet
    }

    fn couch_load_offer(&mut self, i: usize, cx: &mut Cx) {
        if self
            .games
            .get(i)
            .is_some_and(|g| !self.hidden(g) && !self.rt.prefs.private.contains(&g.uid))
        {
            self.load_product_details(i, cx);
        }
    }

    fn couch_prices(&self, i: usize) -> Sheet {
        if let Some(opening) = self.couch_checkout(i) {
            return self.couch_editions(i, opening);
        }
        let g = &self.games[i];
        let mut sheet = Sheet::new(&g.title, "Окончательную цену и регион определяет магазин.");
        sheet.product = true;
        sheet.bind(i, g);
        let (steam, _) = self.stores(i);
        for (store, cost) in self.couch_offer_prices(i) {
            let (icon, cmd) = if store == Store::Steam.label() {
                ("steam", self.steam_offer_cmd(i, steam))
            } else {
                let free = self.epic_giveaway(i);
                (
                    "epic",
                    Cmd::External(free.map(Route::Free).unwrap_or(Route::Epic(i))),
                )
            };
            let label = if matches!(cmd, Cmd::FreeLicense(_)) {
                "Получить в Steam".into()
            } else {
                format!("Открыть {store}   ·   {cost}")
            };
            sheet.action(icon, label, cmd);
        }
        if g.owned && !self.is_playing(g) && self.transfer_for(g).is_none() {
            if let (label, Some(action)) = self.couch_launch(i) {
                sheet.push("game", label, Order::Act(action));
            }
        }
        self.couch_addon_row(i, &mut sheet);
        sheet
    }

    fn couch_native_sheet(&self) -> Sheet {
        let mut sheet = match self.popup {
            D::Components(i) => self.couch_components(i),
            D::Owners(i)
            | D::InstallDisk(i)
            | D::Choose(i, _)
            | D::Prices(i)
            | D::Play(i)
            | D::Move(i)
                if i < self.games.len() && !self.hidden(&self.games[i]) =>
            {
                let g = &self.games[i];
                let mut menu = Sheet::new("", &g.title);
                menu.bind(i, g);
                match self.popup {
                    D::Owners(_) => {
                        menu.binding = Some(settings::Binding::new(self));
                        menu.copies = self.couch_owner_copies(i);
                        menu.title = if self.rt.accounts.pending_install.is_some() {
                            "Выберите владельца"
                        } else {
                            "Кто играет?"
                        }
                        .into();
                        if let Some((_, source)) = self.owner_source(i) {
                            menu.note = format!("{} · {}", source.target.store().label(), g.title);
                            let owners = self.rt.owners(&source.target);
                            for card in self.rt.account_cards().into_iter().filter(|c| {
                                c.store == source.target.store() && owners.contains(&c.slot)
                            }) {
                                menu.action(
                                    card.store.icon(),
                                    card.name,
                                    Cmd::UseOwner(i, card.slot),
                                );
                            }
                        }
                        if menu.choices.is_empty() {
                            menu.note = "Нет подключённых аккаунтов с этой игрой.".into();
                        } else {
                            menu.action(
                                if self.rt.accounts.remember {
                                    "check"
                                } else {
                                    "person"
                                },
                                if self.rt.accounts.remember {
                                    "Запомнить выбор   ·   Да"
                                } else {
                                    "Запомнить выбор   ·   Нет"
                                },
                                Cmd::RememberOwner,
                            );
                        }
                    }
                    D::InstallDisk(_) => {
                        menu.title = "Выберите диск".into();
                        for (disk, (_, free)) in self.destinations(i) {
                            menu.action(
                                "disk",
                                format!(
                                    "Диск {disk}   ·   Свободно {:.1} ГБ",
                                    free as f64 / 1073741824.
                                ),
                                Cmd::InstallDisk(i, disk),
                            );
                        }
                        if menu.choices.is_empty() {
                            menu.note = "Нет доступных дисков для установки.".into();
                        }
                    }
                    D::Choose(_, install) => {
                        use launch::SourceState::{Access, Download};
                        menu.title = "Выберите источник".into();
                        menu.binding = Some(settings::Binding::new(self));
                        let mut scopes = Vec::new();
                        let mut states = Vec::new();
                        for (n, source) in g.sources.iter().enumerate() {
                            let state = self.couch_source_state(source);
                            states.push(state);
                            if !matches!(source.target, Target::Xbox(_)) {
                                let Some(scope) = self.source_choice_scope(i, n) else {
                                    continue;
                                };
                                scopes.push(scope);
                            }
                            let store = source.target.store();
                            let mut label = if matches!(source.target, Target::File(_)) {
                                format!("Локальная   ·   {}", launch::copy_label(g, n))
                            } else {
                                store.label().into()
                            };
                            if install {
                                label.push_str("   ·   ");
                                label.push_str(match state {
                                    Access(access) => {
                                        Self::couch_access_label(access, source.dir.is_absolute())
                                    }
                                    Download => "Загрузки",
                                });
                            }
                            let action = match (install, state) {
                                (true, Download) => Order::Act(A::Go(P::Downloads)),
                                (true, Access(GameAccess::Missing(_) | GameAccess::SignIn(_))) => {
                                    Order::Act(A::Show(D::Connect(store)))
                                }
                                (true, Access(GameAccess::Checking)) => Order::AwaitSource,
                                (true, Access(GameAccess::Retry)) => Order::Act(A::Ui(Cmd::Sync)),
                                _ => Order::Act(A::Ui(Cmd::SelectSource(i, n, install))),
                            };
                            menu.push(store.icon(), label, action);
                        }
                        menu.copies = Some(launch::Copies::Sources { scopes, states });
                        if menu.choices.is_empty() {
                            menu.note = "Библиотека изменилась. Выберите игру заново.".into();
                        }
                    }
                    D::Prices(_) => menu = self.couch_prices(i),
                    _ => {
                        menu.title = if g.installed() {
                            "Запуск игры"
                        } else {
                            "Установка игры"
                        }
                        .into()
                    }
                }
                menu
            }
            D::Friend(i) if i < self.rt.contacts.len() => {
                let f = &self.rt.contacts[i];
                let mut menu = Sheet::new(
                    &f.name,
                    format!("{}   ·   {}", f.store.label(), f.availability.label()),
                );
                menu.push(
                    "chat",
                    "Написать сообщение",
                    Order::Chat(ChatTarget::new(self, i)),
                );
                if let Some(action) = self.friend_star_action(i) {
                    let (icon, label) = if self.friend_starred(i) {
                        ("star_on", "Убрать из избранного")
                    } else {
                        ("star", "Добавить в избранное")
                    };
                    menu.action(icon, label, Cmd::Social(action));
                }
                if let Some(n) = self
                    .contact_game(i)
                    .filter(|&n| self.visible(&self.games[n]))
                {
                    let g = &self.games[n];
                    if g.installed()
                        && f.playing()
                        && !self.is_playing(g)
                        && !self.damaged_store_copy(g)
                    {
                        menu.bind(n, g);
                        menu.action(
                            "play",
                            format!("Играть в {}", g.title),
                            Cmd::Game(n, GameAction::Launch),
                        );
                    }
                }
                if let Some(action) = self.friend_mute_action(i) {
                    let (icon, label) = if self.friend_muted(i) {
                        ("bell", "Включить уведомления")
                    } else {
                        ("bell-off", "Отключить уведомления")
                    };
                    menu.action(icon, label, Cmd::Social(action));
                }
                menu
            }
            D::Remove(i, key) => {
                let prompt = self.removal_prompt(i, key);
                let mut menu = Sheet::new(
                    "Удаление игры",
                    format!("{}\n{}\n{}\n{}", prompt.game, prompt.help[0], prompt.help[1], prompt.copy),
                );
                menu.push("back", "Отмена", Order::Dismiss);
                if let Some((title, icon, action)) = prompt.next {
                    menu.bind(i, &self.games[i]);
                    menu.push(icon, title, Order::Act(action));
                }
                if let Some((title, icon, action)) = prompt.checked {
                    menu.push(icon, title, Order::Act(action));
                }
                menu
            }
            D::Delete(i) if self.demo && i < self.games.len() => {
                let mut menu = Sheet::new("Снять отметку об установке?", &self.games[i].title);
                menu.bind(i, &self.games[i]);
                menu.push("back", "Отмена", Order::Dismiss);
                menu.push("bin", "Снять отметку в макете", Order::Act(A::Delete(i)));
                menu
            }
            D::CancelDownload => {
                let prompt = self.cancel_prompt();
                let mut menu = Sheet::new(
                    prompt.title,
                    format!("{}\n{}\n{}", prompt.game, prompt.help[0], prompt.help[1]),
                );
                menu.push("back", prompt.back, Order::Dismiss);
                if let Some(confirm) = prompt.confirm {
                    menu.action("x", confirm, Cmd::ConfirmCancel);
                }
                menu
            }
            D::FreeLicense(ticket) => {
                use crate::free_license::{Action, Stage};
                let s = &self.rt.claim;
                let mut menu = Sheet::new(
                    &s.title,
                    format!("{}   ·   {}", s.price_caption(), s.stage.status()),
                );
                if s.stage == Stage::Ready {
                    if let Some(seat) = s.owner() {
                        menu.action(
                            "steam",
                            format!(
                                "Добавить в библиотеку · {:04} · {}",
                                seat.steam % 10000,
                                seat.name
                            ),
                            Cmd::FreeLicense(Action::Confirm(ticket)),
                        );
                    }
                    if s.seats.len() > 1 {
                        menu.action(
                            "shuffle",
                            "Другой аккаунт",
                            Cmd::FreeLicense(Action::Next(ticket, true)),
                        );
                    }
                }
                if matches!(
                    s.stage,
                    Stage::NeedsLogin | Stage::Problem(_) | Stage::Ready | Stage::Awaiting
                ) {
                    menu.action(
                        "external",
                        "Страница в Steam",
                        Cmd::FreeLicense(Action::Website(ticket)),
                    );
                }
                menu.push(
                    "back",
                    if s.stage == Stage::Checking {
                        "Отменить"
                    } else {
                        "Закрыть"
                    },
                    Order::Dismiss,
                );
                menu
            }
            D::Connect(store) => {
                let mut menu = Sheet::new("Подключите аккаунт", self.connect_message(store));
                menu.push(
                    store.icon(),
                    format!("Подключить {}", store.label()),
                    Order::Desktop(A::Ui(Cmd::AddAccount(store))),
                );
                menu.push("back", "Отмена", Order::Dismiss);
                menu
            }
            D::Cart => self.couch_basket(),
            D::Notice => Sheet::new("DASH", &self.rt.status),
            D::SteamSetup => {
                let mut sheet = Sheet::new("Модуль Steam", &self.rt.steam_setup_label);
                sheet.push("back", "Продолжить в фоне", Order::Dismiss);
                sheet
            }
            _ => {
                let mut menu = Sheet::new("DASH", "Продолжите в основном окне.");
                menu.push("back", "Вернуться в DASH", Order::Exit);
                menu
            }
        };
        if sheet.choices.is_empty() {
            sheet.push("check", "Закрыть", Order::Dismiss);
        }
        sheet.native = self.popup;
        sheet
    }

    fn couch_sync_popup(&mut self) {
        self.sync_game_options();
        self.sync_couch_basket();
        self.sync_couch_settings();
        self.sync_couch_sources();
        self.sync_couch_launch();
        self.sync_couch_download_history();
        let shown = self.rt.couch.sheet.as_ref().map_or(D::None, |s| s.native);
        if self.popup != shown
            || self.couch_components_changed()
            || (shown == D::SteamSetup
                && self
                    .rt
                    .couch
                    .sheet
                    .as_ref()
                    .is_some_and(|s| s.note != self.rt.steam_setup_label))
            || (shown == D::Notice
                && self
                    .rt
                    .couch
                    .sheet
                    .as_ref()
                    .is_some_and(|s| s.note != self.rt.status))
        {
            self.rt.couch.sheet = (self.popup != D::None).then(|| self.couch_native_sheet());
        }
    }

    fn couch_dismiss(&mut self, cx: &mut Cx) {
        if self.back_couch_download_history() {
            return;
        }
        if self.close_couch_settings()
            || self.back_couch_launch(cx)
            || self.back_couch_components(cx)
        {
            return;
        }
        self.rt.couch.sheet = None;
        if self.back_to_couch_basket(cx) {
            self.couch_sync_popup();
            return;
        }
        if self.popup == D::CancelDownload {
            self.rt.cancel_download = None;
        }
        if matches!(self.popup, D::InstallDisk(_)) {
            self.rt.accounts.chosen = None;
        }
        if self.popup != D::None {
            self.act(A::Dismiss, cx);
        }
    }

    fn couch_choose(&mut self, id: u64, index: usize, cx: &mut Cx) {
        let Some(mut sheet) = self
            .rt
            .couch
            .sheet
            .take_if(|s| s.id == id && s.native == self.popup && s.visible(index))
        else {
            return;
        };
        sheet.selected = index;
        let Some(&(_, _, order)) = sheet.choices.get(sheet.selected) else {
            return;
        };
        if sheet.game.as_ref().is_some_and(|bound| {
            self.games
                .get(bound.index)
                .is_none_or(|g| !bound.matches(g) || self.hidden(g))
        }) {
            self.couch_dismiss(cx);
            self.notice("Библиотека изменилась. Выберите игру ещё раз.");
            return;
        }
        if !self.couch_copy_action_current(&sheet, order) {
            self.couch_dismiss(cx);
            self.notice("Игра или владелец изменились. Выберите копию ещё раз.");
            return;
        }
        if let Order::Act(A::Ui(Cmd::External(Route::Free(n)))) = order {
            if sheet
                .game
                .as_ref()
                .and_then(|g| self.epic_giveaway(g.index))
                != Some(n)
            {
                self.notice("Предложение изменилось. Проверьте цену ещё раз.");
                return;
            }
        }
        match order {
            Order::MainMenu => self.couch_menu(),
            Order::GameProperties | Order::ResumeGame | Order::AskCloseGame | Order::CloseGame => {
                self.choose_game_option(sheet, order, cx)
            }
            Order::Act(A::Go(P::Downloads)) => {
                self.couch_dismiss(cx);
                self.couch_tab(Tab::Downloads, cx);
            }
            Order::Act(action) => {
                if matches!(self.popup, D::Friend(_) | D::Prices(_)) {
                    self.popup = D::None;
                }
                self.act(action, cx);
                if matches!(sheet.native, D::Friend(_)) && matches!(action, A::Ui(Cmd::Social(_))) {
                    // Rebind immediately so a second press sees the same friend
                    // after sorting, or the next row in the favorites filter.
                    self.couch_refresh();
                }
                if let A::Show(D::Prices(i)) = action {
                    self.couch_load_offer(i, cx);
                }
                if matches!(action, A::Ui(Cmd::RememberOwner | Cmd::Components(_, _)))
                    && self.popup == sheet.native
                {
                    let mut refreshed = self.couch_native_sheet();
                    refreshed.selected = sheet
                        .selected
                        .min(refreshed.choices.len().saturating_sub(1));
                    self.rt.couch.sheet = Some(refreshed);
                } else if let A::Ui(Cmd::Primary(i, _)) = action {
                    self.refresh_couch_copy(i);
                } else if matches!(action, A::Favorite(_)) {
                    self.rt.couch.revision = None;
                }
            }
            Order::Sort(sort) => self.couch_sort(sort),
            Order::LibraryGame(i) => {
                if self.rt.couch.card.is_none()
                    && matches!(self.rt.couch.tab, Tab::Home | Tab::Library)
                    && self.couch_valid()
                    && matches!(self.rt.couch.focused(), Some(Entry::Game(index, _)) if i == *index)
                {
                    self.open_home_game(i, cx);
                }
            }
            Order::StoreSection(title) => self.couch_store_section(title, cx),
            Order::DownloadHistory(_) => self.couch_download_history(None),
            Order::FinishedGame(stamp) => self.open_finished_game(stamp, cx),
            Order::Filter(n) => {
                let state = &mut self.rt.couch;
                if n != state.filter() {
                    if state.tab == Tab::Library {
                        state.folders.cursor = None;
                    }
                    state.filters[state.tab as usize] = n;
                    if state.tab != Tab::Downloads {
                        state.positions[state.tab as usize] = 0;
                    }
                    let tab = state.tab;
                    self.couch_tab(tab, cx);
                }
            }
            Order::Desktop(action) => {
                self.toggle_couch(cx);
                self.act(action, cx);
            }
            Order::Basket(cmd) => self.couch_basket_action(&sheet, cmd, cx),
            Order::Settings(group) => self.couch_settings(
                group,
                0,
                sheet
                    .choices
                    .iter()
                    .any(|entry| matches!(entry.2, Order::Exit)),
            ),
            Order::Preference(cmd) => self.change_couch_setting(sheet, cmd, None, cx),
            Order::Launch(scope, edit) => self.edit_couch_launch(sheet, scope, edit, cx),
            Order::LaunchInput(scope) => self.open_launch_input(sheet, scope),
            Order::LaunchKey(n) => self.type_launch_key(sheet, n, cx),
            Order::ManageComponents(scope) => {
                if self.current_launch(&sheet, scope)
                    && self.couch_copy_idle(&self.games[scope.game], scope.source)
                    && self.can_change_components(scope.game, scope.source)
                {
                    self.act(A::Ui(Cmd::ManageComponents(scope.game, scope.source)), cx);
                }
            }
            Order::Product(i) => self.open_couch_game_store(i, cx),
            Order::Dlc(action) => self.couch_dlc_action(action, cx),
            Order::Awards(i) => self.open_couch_awards(i, cx),
            Order::Photos(i, owner) => self.open_couch_photos(i, owner, cx),
            Order::Chat(target) => {
                self.popup = D::None;
                self.open_couch_chat(target, cx);
            }
            Order::Search => self.open_couch_search(cx),
            Order::Wishes => self.open_couch_wishes(cx),
            Order::Exit => self.toggle_couch(cx),
            Order::AwaitSource => self.rt.couch.sheet = Some(sheet),
            Order::Dismiss => self.couch_dismiss(cx),
        }
    }
}

#[cfg(test)]
mod transfer_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;
    use library::downloads::Transfer;

    #[test]
    fn hero_waits_for_decode_reverses_blends_and_ignores_intermediate_targets() {
        let mut state = State::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let art = |key| Backdrop::new(key, if key == "a" { "my-logo" } else { key });
        let ready = |key| Some(art(key));
        state.advance_art(ready("a"), at(0), false);
        state.advance_art(None, at(600), true);
        assert_eq!((state.art, state.previous_art), (art("a"), None));
        state.advance_art(ready("b"), at(610), true);
        state.advance_art(ready("b"), at(710), true);
        let before = state.art_progress;
        assert!(before > 0. && before < 0.5);
        state.advance_art(ready("a"), at(710), true);
        assert_eq!((state.art, state.previous_art), (art("a"), art("b")));
        assert_eq!(state.art.unwrap().logo, Some("my-logo"));
        assert!((state.art_progress + before - 1.).abs() < 0.0001);
        state.advance_art(ready("c"), at(730), true);
        assert_eq!(state.art, art("a"));
        state.advance_art(ready("d"), at(850), true);
        assert_eq!((state.art, state.previous_art), (art("d"), art("a")));
        state.advance_art(Some(None), at(880), false);
        assert!(state.art.is_none() && state.previous_art.is_none());
        assert_eq!(state.art_progress, 1.);
        assert!(state.art_changed.is_none());
    }

    #[gpui::test]
    fn hero_survives_catalog_refresh_but_not_account_switch(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            app.couch_refresh_rows();
            app.rt.couch.art = Backdrop::new("a", "my-logo");
            app.rt.couch.previous_art = Backdrop::new("b", "b");
            app.rt.revision = app.rt.revision.wrapping_add(1);
            app.couch_refresh_rows();
            assert_eq!(app.rt.couch.art, Backdrop::new("a", "my-logo"));
            app.rt.user = app.rt.user.wrapping_add(1);
            app.couch_refresh_rows();
            assert!(app.rt.couch.art.is_none() && app.rt.couch.previous_art.is_none());
        });
    }

    #[gpui::test]
    fn late_clicks_and_a_stale_paint_cannot_act_for_another_license_owner(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.begin_couch(cx);
            let card = app.rt.couch.focused().unwrap().clone();
            app.rt.claim.ticket = 7;
            app.rt.claim.seats = (1_u64..=2)
                .map(|id| crate::free_license::Seat {
                    name: format!("Player {id}"),
                    slot: id,
                    steam: id,
                })
                .collect();
            app.popup = D::FreeLicense(7);
            app.couch_input(Pad::A, cx);
            let first = app.rt.couch.sheet.as_ref().unwrap();
            let first_id = first.id;
            assert!(!first.visible(0));
            let late_paint = first.on_paint(0, first.choices.len());
            first.simulate_paint();
            app.couch_sheet_pick(first_id, Some(1), cx);
            assert_eq!(app.rt.claim.index, 1);
            let second_id = app.rt.couch.sheet.as_ref().unwrap().id;
            assert_ne!(first_id, second_id);
            late_paint();
            app.couch_input(Pad::A, cx);
            assert_eq!(app.rt.couch.sheet.as_ref().unwrap().id, second_id);
            app.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            app.couch_pick(Tab::Home, app.rt.couch.index(), &card, cx);
            app.couch_sheet_pick(first_id, Some(0), cx);
            app.couch_sheet_pick(first_id, Some(1), cx);
            app.couch_sheet_pick(first_id, None, cx);
            assert_eq!(app.rt.couch.sheet.as_ref().unwrap().id, second_id);
            assert_eq!(app.rt.claim.index, 1);
            assert_eq!(app.rt.claim.ticket, 8);
            assert!(app.rt.opened.is_empty() && app.rt.playing.is_empty());
        });
    }

    #[gpui::test]
    fn sheet_confirmation_requires_the_current_visible_selection(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.couch_input(Pad::Y, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            let id = sheet.id;
            sheet.on_paint(0, 1)();
            a.couch_sheet_pick(id, Some(1), cx);
            assert_eq!(a.rt.couch.filter(), 0);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::A, cx);
            assert_eq!(a.rt.couch.filter(), 0);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(a.rt.couch.filter(), 1);
            a.couch_input(Pad::Y, cx);
            let previous = a.rt.couch.sheet.as_ref().unwrap();
            previous.simulate_paint();
            let id = previous.id;
            a.popup = D::Notice;
            a.couch_sheet_pick(id, Some(0), cx);
            assert!(a.popup == D::Notice);
            assert_eq!(a.rt.couch.filter(), 1);
            assert_ne!(a.rt.couch.sheet.as_ref().unwrap().id, id);
            a.couch_input(Pad::A, cx);
            assert!(a.popup == D::Notice);
        });
    }

    #[gpui::test]
    fn a_painted_controller_menu_can_be_used(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut view = Launcher::new(focus, Instant::now());
            view.rt = runtime::Runtime::preview();
            view.motion = false;
            view
        });
        ui.simulate_resize(size(px(1024.), px(640.)));
        ui.simulate_keystrokes("f11 f10");
        assert!(app.read_with(ui, |a, _| a.rt.couch.sheet.as_ref()
            .is_some_and(|s| s.game_dropdown() && s.visible(0))));
        ui.simulate_keystrokes("f10 y down");
        assert!(app.read_with(ui, |a, _| a
            .rt
            .couch
            .sheet
            .as_ref()
            .is_some_and(|s| s.visible(1))));
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a, _| a.rt.couch.filter() == 1
            && a.rt.couch.sheet.is_none()));
    }

    #[gpui::test]
    fn focus_returns_to_the_previous_tab_and_desktop(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Games);
            a.scroll = 77.;
            a.query = "сохранить".into();
            a.begin_couch(cx);
            a.couch_input(Pad::Right, cx);
            assert_eq!(a.rt.couch.index(), 3);
            a.couch_input(Pad::RB, cx);
            assert_eq!(a.rt.couch.tab, Tab::Library);
            a.couch_input(Pad::Y, cx);
            for key in [Pad::Down, Pad::Down] {
                a.couch_input(key, cx);
            }
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(a.rt.couch.filter(), 2);
            assert!(!a.rt.couch.rows.is_empty());
            assert!(a
                .rt
                .couch
                .rows
                .iter()
                .all(|e| matches!(e, Entry::Game(i, _) if a.games[*i].favorite)));
            let size = a.rt.couch.rows.len();
            a.couch_input(Pad::X, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.len(), size - 1);
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.index(), 3);
            a.couch_input(Pad::B, cx);
            assert!(!a.rt.couch.active);
            assert!(a.page == P::Games && a.scroll == 77. && a.query == "сохранить");
        });
    }

    #[gpui::test]
    fn keyboard_and_controller_share_focus_across_all_tabs(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut view = Launcher::new(handle, Instant::now());
            view.rt = runtime::Runtime::preview();
            view.rt.contacts[1].store = Store::Steam;
            view.rt.contacts[1].id = 76561198000000001;
            view.motion = false;
            view
        });
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.simulate_keystrokes("f11 down");
        assert!(app.read_with(ui, |a, _| {
            a.rt.couch
                .card
                .as_ref()
                .is_some_and(|c| c.home && c.reveal == 1.)
        }));
        ui.simulate_keystrokes("up left left enter");
        assert!(app.read_with(ui, |a, _| {
            a.rt.couch.tab == Tab::Store && a.rt.couch.tab_progress == 1.
        }));
        ui.simulate_keystrokes("escape right right right");
        assert!(app.read_with(ui, |a, _| a.rt.couch.keyboard && a.rt.couch.index() == 3));
        app.update(ui, |a, cx| a.couch_input(Pad::RB, cx));
        ui.simulate_keystrokes("down");
        assert!(app.read_with(ui, |a, _| {
            a.rt.couch.tab == Tab::Library
                && a.rt.couch.index() == a.rt.couch.cols
                && a.rt.couch.cols > 1
                && a.rt.couch.header_collapse == 1.
        }));
        ui.simulate_keystrokes("e right");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Friends
            && a.rt.couch.index() == 1));
        ui.simulate_keystrokes("x");
        assert!(app.read_with(ui, |a, _| a.popup == D::Friend(1)
            && a.rt.couch.sheet.is_some()));
        ui.simulate_keystrokes("escape enter");
        assert!(app.read_with(ui, |a, _| {
            a.couch_page_open() && a.rt.decorations.friend == Some(76561198000000001)
        }));
        ui.simulate_keystrokes("escape e");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Downloads));
        ui.simulate_keystrokes("e");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Home
            && a.rt.couch.index() == 3));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| !a.rt.couch.active && a.page == P::Home));
    }

    #[gpui::test]
    fn big_picture_binds_file_check_to_the_current_steam_copy(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.rt = crate::runtime::Runtime::default();
            let _rx = a.rt.steam.test_update_catalog(42, 1);
            a.games.truncate(1);
            a.games[0].sources.clear();
            a.games[0].steam = 42;
            let src = Launch {
                target: Target::Steam(42),
                dir: "D:/Games/Test".into(),
                bytes: 42,
            };
            crate::library::attach(&mut a.games[0], src.clone());
            a.rt.repair.insert((src.target, src.dir));
            let entry = Entry::Game(0, a.games[0].uid.clone());
            assert!(matches!(
                a.couch_launch(0),
                ("Проверить файлы", Some(A::Ui(Cmd::RepairCopy(0, _))))
            ));
            assert_eq!(a.couch_primary_icon(&entry), "check");
            let binding = a.couch_action_binding(&entry);
            a.rt.steam.session = Some(std::sync::Arc::new("new fixture".into()));
            assert!(binding != a.couch_action_binding(&entry));
            a.rt.repair.clear();
            assert!(matches!(
                a.couch_launch(0),
                ("Играть", Some(A::Ui(Cmd::Game(0, GameAction::Launch))))
            ));
        });
    }

    #[gpui::test]
    fn installed_games_in_big_picture_need_a_live_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.games.truncate(1);
            a.games[0].sources = vec![Launch {
                target: Target::Steam(42),
                dir: r"C:\Games\Example".into(),
                bytes: 8,
            }];
            assert!(matches!(
                a.couch_launch(0),
                ("Войти", Some(A::Show(D::Connect(Store::Steam))))
            ));
            a.games[0].sources.push(Launch {
                target: Target::File(r"C:\Other\game.exe".into()),
                dir: r"C:\Other".into(),
                bytes: 8,
            });
            assert!(matches!(
                a.couch_launch(0),
                ("Выбрать источник", Some(A::Show(D::Choose(0, true))))
            ));
            a.popup = D::Choose(0, true);
            let menu = a.couch_native_sheet();
            assert_eq!(menu.choices.len(), 2);
        });
    }

    #[gpui::test]
    fn local_source_choice_controller_filters_and_rechecks_painted_copies(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let file = |path: &str| {
                let path = std::path::PathBuf::from(path);
                Launch {
                    dir: path.parent().unwrap().to_owned(),
                    target: Target::File(path),
                    bytes: 0,
                }
            };
            a.demo = true;
            a.games.truncate(1);
            a.games[0].owned = true;
            a.games[0].sources = vec![
                Launch {
                    target: Target::Steam(42),
                    dir: r"D:\Games\Store".into(),
                    bytes: 0,
                },
                file(r"d:\games\store\bin\Game.exe"),
                file(r"D:\Games\Local\Game.exe"),
                file(r"d:\games\LOCAL\GAME.EXE"),
                file(r"E:\Second\Game.exe"),
                file(r"E:\Second\Game.cmd"),
            ];
            a.begin_couch(cx);
            a.popup = D::Choose(0, false);
            let sheet = a.couch_native_sheet();
            assert_eq!(sheet.choices.len(), 3);
            assert_ne!(sheet.choices[1].1, sheet.choices[2].1);
            let order = sheet.choices[1].2;
            assert!(matches!(order, Order::Act(A::Ui(Cmd::SelectSource(0, 2, false)))));
            assert!(a.couch_copy_action_current(&sheet, order));
            let profile = a.rt.profile_key;
            a.rt.profile_key = profile.wrapping_add(1);
            assert!(!a.couch_copy_action_current(&sheet, order));
            a.rt.profile_key = profile;
            let id = sheet.id;
            sheet.simulate_paint();
            a.rt.couch.sheet = Some(sheet);
            // Same targets, ordering and drive. The new store location now
            // includes the previously independent executable.
            a.games[0].sources[0].dir = r"D:\Games\Local".into();
            a.couch_choose(id, 1, cx);
            assert!(a.popup == D::Notice);
            assert!(a.rt.starting.is_empty() && a.rt.transfers.is_empty());
        });
    }

    #[gpui::test]
    fn controller_uses_launcher_source_selection_and_cancels_pending_owner(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.games.truncate(1);
            let g = &mut a.games[0];
            g.drive = '-';
            g.sources = [Target::Steam(24), Target::Epic("test".into())]
                .into_iter()
                .map(|target| Launch {
                    target,
                    dir: Default::default(),
                    bytes: 0,
                })
                .collect();
            a.begin_couch(cx);
            a.demo = false;
            a.couch_input(Pad::A, cx);
            a.demo = true;
            assert!(a.popup == D::Choose(0, true));
            assert_eq!(a.rt.couch.sheet.as_ref().unwrap().choices.len(), 2);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::B, cx);
            assert!(a.popup == D::None && a.rt.couch.active);
            a.popup = D::Choose(0, true);
            a.couch_sync_popup();
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.games[0].sources.swap(0, 1);
            a.couch_input(Pad::A, cx);
            assert!(a.popup == D::Notice);
            a.couch_input(Pad::B, cx);
            a.rt.accounts.pending_install = Some((
                crate::install::Request::Install(Some('D')),
                crate::model::Launch {
                    target: crate::model::Target::Steam(42),
                    dir: Default::default(),
                    bytes: 0,
                },
            ));
            a.rt.accounts.chosen = Some((Target::Steam(24), 1));
            a.popup = D::Owners(0);
            a.couch_input(Pad::B, cx);
            assert!(a.rt.accounts.pending_install.is_none() && a.rt.accounts.chosen.is_none());
            assert!(a.rt.playing.is_empty() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn stale_download_never_acts_on_the_next_game(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt.transfers = ["one", "two"]
                .into_iter()
                .map(|name| Transfer::pending(Target::Epic(name.into()), name.into(), None))
                .collect();
            a.begin_couch(cx);
            a.couch_input(Pad::LB, cx);
            assert_eq!(a.rt.couch.tab, Tab::Downloads);
            a.rt.transfers.remove(0);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none());
            a.couch_refresh();
            a.couch_input(Pad::A, cx);
            assert_eq!(a.rt.couch.sheet.as_ref().unwrap().title, "two");
            a.couch_input(Pad::B, cx);
            a.rt.cancel_download = Some((
                crate::runtime::CancelKey::test(a.rt.transfer_key(0)),
                "two".into(),
            ));
            a.popup = D::CancelDownload;
            a.couch_input(Pad::A, cx);
            assert!(a.rt.cancel_download.is_some());
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert!(a.rt.cancel_download.is_none());
            assert_eq!(a.rt.transfers.len(), 1);
        });
    }

    #[gpui::test]
    fn store_offers_resolve_inside_big_picture_without_navigating(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.rt.shop = Some(library::network::Storefront {
                offers: vec![Offer {
                    id: 920042,
                    name: "DASH test".into(),
                    cost: "10 USD".into(),
                    tags: Vec::new(),
                    sale: 20,
                    cover: "arc",
                    intro: String::new(),
                    epic: false,
                    poster: None,
                }],
                region: a.region,
                complete: true,
                ..Default::default()
            });
            a.begin_couch(cx);
            a.couch_tab(Tab::Store, cx);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.card.is_some() && a.rt.couch.sheet.is_none());
            a.couch_input(Pad::A, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.title, "DASH test");
            // The controller renders a dedicated price column next to the button.
            let (index, quote) = &sheet.basket.as_ref().unwrap().rows[0];
            assert_eq!(quote.price, "10 USD");
            assert!(matches!(
                sheet.choices[*index].2,
                Order::Act(A::Ui(Cmd::Link(920042, crate::studio::Link::Store)))
            ));
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.card.is_some() && a.rt.couch.sheet.is_none());
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.card.is_none() && a.rt.couch.tab == Tab::Store);
            assert!(a.page == P::Home && a.history.is_empty() && a.rt.opened.is_empty());
            assert!(a.games.iter().any(|g| g.steam == 920042 && !g.owned));
        });
    }

    #[gpui::test]
    fn connection_sheet_keeps_the_provider_and_can_be_cancelled(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.begin_couch(cx);
            for store in [Store::Epic, Store::Steam] {
                a.popup = D::Connect(store);
                a.couch_sync_popup();
                let menu = a.rt.couch.sheet.as_ref().unwrap();
                assert!(matches!(menu.choices[0].2,
                    Order::Desktop(A::Ui(Cmd::AddAccount(s))) if s == store));
                a.couch_input(Pad::B, cx);
                assert!(a.popup == D::None && a.rt.couch.active && a.rt.couch.sheet.is_none());
            }
        });
    }

    fn friends_fixture(app: &mut Launcher, cx: &mut Cx) {
        app.demo = true;
        app.rt = runtime::Runtime::preview();
        app.rt.contacts.truncate(4);
        for (i, f) in app.rt.contacts.iter_mut().enumerate() {
            f.id = 42 + i as u64;
            f.store = if i % 2 == 0 {
                Store::Steam
            } else {
                Store::Epic
            };
            f.availability = if i == 2 {
                Availability::Offline
            } else {
                Availability::Online
            };
            f.app = 0;
            f.game.clear();
        }
        app.preview_friend_stars(&[]);
        app.begin_couch(cx);
        app.couch_tab(Tab::Friends, cx);
    }

    fn friend_indices(app: &Launcher) -> Vec<usize> {
        app.rt
            .couch
            .rows
            .iter()
            .map(|row| match row {
                Entry::Friend(i, ..) => *i,
                _ => panic!("expected a friend"),
            })
            .collect()
    }

    #[gpui::test]
    fn hub_storage_and_news_return_to_the_home_shortcut(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.demo = true;
            a.rt = runtime::Runtime::preview();
            a.goto(P::Games);
            let depth = a.history.len();
            a.begin_couch(cx);
            let on_hub = |a: &Launcher| {
                a.rt.couch.active
                    && a.rt.couch.tab == Tab::Home
                    && matches!(a.rt.couch.focused(), Some(Entry::Shortcut(Tab::Home)))
                    && a.page == P::Games
                    && a.history.len() == depth
            };
            a.couch_hub_storage(cx);
            assert!(a.couch_page_open() && a.page == P::Storage);
            a.couch_input(Pad::B, cx);
            assert!(on_hub(a));

            let i = a.index("arc");
            let uid = a.games[i].uid.clone();
            a.rt.feed.insert(
                uid.clone(),
                library::network::Story {
                    featured: None,
                    timestamp: 1,
                    title: "Обновление игры".into(),
                    link: "https://store.epicgames.com/ru/news/demo".into(),
                    date: "Вчера".into(),
                    image: None,
                },
            );
            // Opening a new article prunes stale reader entries before goto.
            a.history.push((P::Article, 80., None));
            a.couch_hub_story(i, cx);
            assert!(a.couch_page_open() && a.page == P::Article);
            assert_eq!(a.rt.article.app, 0);
            assert_eq!(a.rt.article_source.as_ref(), Some(&uid));
            assert!(a.rt.opened.is_empty());
            a.couch_input(Pad::Back, cx);
            assert!(on_hub(a));

            a.rt.prefs.private.insert(uid);
            a.couch_hub_story(i, cx);
            assert!(a.rt.couch.active && a.rt.couch.tab == Tab::Library);
            assert!(!a.couch_page_open() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn hub_missing_story_opens_the_library_without_adding_history(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.demo = true;
            a.rt = runtime::Runtime::preview();
            a.begin_couch(cx);
            let i = a.index("arc");
            let depth = a.history.len();
            a.couch_hub_story(i, cx);
            assert!(a.rt.couch.active && a.rt.couch.tab == Tab::Library);
            assert_eq!(a.history.len(), depth);
            assert!(a.rt.couch.page_visit.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn couch_steam_profile_scrolls_and_returns_to_the_same_friend_after_reordering(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            friends_fixture(a, cx);
            let id = 76561198000000001;
            a.rt.contacts[2].id = id;
            a.rt.couch.filters[Tab::Friends as usize] = 3;
            a.couch_tab(Tab::Friends, cx);
            a.couch_input(Pad::Right, cx);
            let origin = a.page;
            let depth = a.history.len();
            let row = a.rt.couch.focused().unwrap();
            assert_eq!(a.couch_primary(row), "Профиль");
            assert_eq!(a.couch_extra(row), Some("Действия"));
            a.couch_input(Pad::A, cx);
            assert!(a.couch_page_open() && a.page == P::Showcase);
            assert_eq!(a.rt.decorations.friend, Some(id));
            assert!(a.rt.couch.chat.is_none() && a.rt.opened.is_empty());
            a.limit = 420.;
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.target, 100.);
            a.couch_input(Pad::RT, cx);
            assert_eq!(a.target, a.limit);
            a.couch_input(Pad::LT, cx);
            assert_eq!(a.target, 0.);
            a.goto(P::Stats);
            a.couch_input(Pad::B, cx);
            assert!(a.couch_page_open() && a.page == P::Showcase);
            a.rt.contacts.swap(0, 2);
            a.rt.session += 1;
            a.couch_input(Pad::B, cx);
            assert!(a.page == origin && a.history.len() == depth);
            assert!(a.rt.couch.active && a.rt.couch.tab == Tab::Friends);
            assert_eq!(a.rt.couch.filter(), 3);
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Friend(0, Store::Steam, current)) if *current == id));
        });
    }

    #[gpui::test]
    fn couch_epic_friend_uses_epic_even_when_linked_to_steam(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.demo = true;
            a.rt = runtime::Runtime::preview();
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("expected an Epic friend");
            };
            assert!(a.rt.contacts[i].linked_steam.is_some());
            a.popup = D::None;
            a.begin_couch(cx);
            a.couch_tab(Tab::Friends, cx);
            let index = friend_indices(a).iter().position(|&n| n == i).unwrap();
            let entry = a.rt.couch.rows[index].clone();
            a.couch_pick(Tab::Friends, index, &entry, cx);
            assert!(a.couch_page_open() && matches!(a.page, P::EpicFriend(_)));
            assert_eq!(a.epic_friend_index(), Some(i));
            assert!(a.rt.decorations.friend.is_none() && a.rt.opened.is_empty());
            a.act(A::Back, cx);
            assert!(a.rt.couch.active && a.page == P::Friends);
            assert!(a.rt.couch.focused().unwrap().same(&entry));
            a.couch_input(Pad::X, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert!(matches!(sheet.choices[0].2, Order::Chat(_)));
            assert!(a.popup == D::Friend(i));
        });
    }

    #[gpui::test]
    fn favorite_friends_keep_roster_order_and_refresh_even_when_the_count_is_unchanged(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            friends_fixture(a, cx);
            a.preview_friend_stars(&[2, 1]);
            a.couch_refresh();
            assert_eq!(friend_indices(a), [1, 2, 0, 3]);
            assert_eq!(a.rt.couch.index(), 2);
            a.preview_friend_stars(&[3, 0]);
            a.couch_refresh();
            assert_eq!(friend_indices(a), [0, 3, 1, 2]);
            assert_eq!(a.rt.couch.index(), 0);
            let rows = a.rt.couch.rows.as_ptr();
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.as_ptr(), rows);
            for (filter, expected) in [(1, vec![0, 3, 1]), (3, vec![0, 2]), (4, vec![3, 1])] {
                a.rt.couch.filters[Tab::Friends as usize] = filter;
                a.couch_tab(Tab::Friends, cx);
                assert_eq!(friend_indices(a), expected);
            }
        });
    }

    #[gpui::test]
    fn controller_chat_mute_toggles_the_selected_friend_without_moving_focus(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            friends_fixture(a, cx);
            for i in [0, 1] {
                if i == 1 {
                    a.couch_input(Pad::Right, cx);
                }
                for (muted, title) in [
                    (true, "Отключить уведомления"),
                    (false, "Включить уведомления"),
                ] {
                    a.couch_input(Pad::X, cx);
                    let count = a.rt.couch.sheet.as_ref().unwrap().choices.len();
                    for _ in 1..count {
                        a.couch_input(Pad::Down, cx);
                    }
                    let menu = a.rt.couch.sheet.as_ref().unwrap();
                    assert_eq!(menu.choices[menu.selected].1, title);
                    menu.simulate_paint();
                    a.couch_input(Pad::A, cx);
                    assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
                    assert_eq!(a.rt.couch.index(), i);
                    assert_eq!(a.friend_muted(i), muted);
                    assert!(!a.friend_muted(1 - i));
                }
            }
        });
    }

    #[gpui::test]
    fn controller_stars_keep_focus_and_removing_the_last_friend_opens_filters_on_a(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            friends_fixture(a, cx);
            let toggle = |a: &mut Launcher, cx: &mut Cx, title: &str| {
                a.couch_input(Pad::X, cx);
                a.couch_input(Pad::Down, cx);
                let menu = a.rt.couch.sheet.as_ref().unwrap();
                assert_eq!(menu.choices[menu.selected].1, title);
                menu.simulate_paint();
                a.couch_input(Pad::A, cx);
                assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
            };
            a.couch_input(Pad::Right, cx);
            toggle(a, cx, "Добавить в избранное");
            assert!(a.friend_starred(1));
            assert_eq!(friend_indices(a), [1, 0, 2, 3]);
            assert!(matches!(
                a.rt.couch.focused(),
                Some(Entry::Friend(1, Store::Epic, 43))
            ));
            a.couch_input(Pad::Right, cx);
            toggle(a, cx, "Добавить в избранное");
            assert!(a.friend_starred(0));
            assert!(matches!(
                a.rt.couch.focused(),
                Some(Entry::Friend(0, Store::Steam, 42))
            ));
            a.couch_input(Pad::Y, cx);
            for _ in 0..Tab::FRIEND_STARS {
                a.couch_input(Pad::Down, cx);
            }
            let menu = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(menu.choices[menu.selected].1, "Избранное");
            menu.simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(friend_indices(a), [0, 1]);
            toggle(a, cx, "Убрать из избранного");
            assert_eq!(friend_indices(a), [1]);
            assert!(matches!(
                a.rt.couch.focused(),
                Some(Entry::Friend(1, Store::Epic, 43))
            ));
            toggle(a, cx, "Убрать из избранного");
            assert!(a.rt.couch.rows.is_empty() && a.rt.couch.focused().is_none());
            a.couch_input(Pad::A, cx);
            assert_eq!(
                a.rt.couch.sheet.as_ref().unwrap().selected,
                Tab::FRIEND_STARS
            );
        });
    }

    #[gpui::test]
    fn friends_shelves_reuse_rows_and_track_presence_without_a_library_change(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            a.rt.contacts.truncate(1);
            let i = a
                .games
                .iter()
                .position(|g| a.public_game(g) && g.steam != 0)
                .unwrap();
            let f = &mut a.rt.contacts[0];
            f.store = Store::Steam;
            f.app = a.games[i].steam;
            f.game.clear();
            f.availability = Availability::Online;
            a.begin_couch(cx);
            a.rt.couch.filters[Tab::Home as usize] = 2;
            a.couch_tab(Tab::Home, cx);
            assert!(matches!(a.rt.couch.rows.get(2), Some(Entry::Game(n, _)) if *n == i));
            let rows = a.rt.couch.rows.as_ptr();
            a.rt.contacts[0].detail = "Новое сообщение".into();
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.as_ptr(), rows);
            a.rt.contacts[0].app = 0;
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.len(), 3);
            a.rt.contacts[0].game = a.games[i].key.into();
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.len(), 4);

            a.rt.couch.filters[Tab::Friends as usize] = 1;
            a.couch_tab(Tab::Friends, cx);
            assert_eq!(a.rt.couch.rows.len(), 1);
            a.rt.contacts[0].availability = Availability::Offline;
            a.couch_refresh();
            assert!(a.rt.couch.rows.is_empty());
            a.rt.contacts[0].availability = Availability::Online;
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.len(), 1);
            a.rt.contacts.clear();
            a.couch_refresh();
            assert!(a.rt.couch.rows.is_empty());
        });
    }

    #[gpui::test]
    fn home_shortcuts_return_to_the_same_tile_after_library_changes(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.begin_couch(cx);
            let rows = &a.rt.couch.rows;
            assert!(matches!(rows.first(), Some(Entry::Shortcut(Tab::Store))));
            assert!(matches!(rows.last(), Some(Entry::Shortcut(Tab::Library))));
            assert_eq!(a.rt.couch.index(), 2);
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Game(..))));
            assert!(rows.len() <= 15);
            a.couch_input(Pad::Left, cx);
            assert!(a.rt.couch.hub_preview());
            a.couch_input(Pad::Left, cx);
            a.rt.couch.filters[Tab::Store as usize] = 1;
            a.couch_pick(Tab::Home, 0, &Entry::Shortcut(Tab::Store), cx);
            assert_eq!(a.rt.couch.tab, Tab::Store);
            assert_eq!(a.rt.couch.filter(), 0);
            a.couch_input(Pad::Up, cx);
            assert!(a.rt.couch.store_preview());
            for enter in [Pad::A, Pad::Down] {
                a.couch_input(enter, cx);
                assert_eq!(a.rt.couch.tab, Tab::Store);
                a.couch_input(Pad::Up, cx);
                assert_eq!(a.rt.couch.tab, Tab::Home);
                assert_eq!(a.rt.couch.index(), 0);
            }
            let last = a.rt.couch.rows.len() - 1;
            a.couch_pick(Tab::Home, last, &Entry::Shortcut(Tab::Library), cx);
            assert_eq!(a.rt.couch.tab, Tab::Library);
            assert!(a.rt.couch.on_folder());
            a.couch_input(Pad::Down, cx);
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Game(..))));
            a.couch_input(Pad::Up, cx);
            assert!(a.rt.couch.on_folder());
            a.games.truncate(1);
            a.couch_input(Pad::B, cx);
            assert!(matches!(
                a.rt.couch.focused(),
                Some(Entry::Shortcut(Tab::Library))
            ));
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.tab, Tab::Library);
            a.couch_input(Pad::Up, cx);
            assert_eq!(a.rt.couch.tab, Tab::Home);
        });
    }

    #[gpui::test]
    fn personal_art_is_bound_to_the_game_and_stays_out_of_the_store(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.begin_couch(cx);
            a.couch_input(Pad::Right, cx);
            let entry = a.rt.couch.focused().unwrap().clone();
            let Entry::Game(i, _) = entry else { panic!() };
            let original = a.games[i].key;
            a.games[i].artwork = [Some("cover"), Some("banner"), None, Some("icon")];
            assert_eq!(a.couch_art(&entry), Backdrop::new("banner", original));
            a.games[i].artwork[2] = Some("wordmark");
            assert_eq!(a.couch_art(&entry), Backdrop::new("banner", "wordmark"));
            a.couch_input(Pad::Down, cx);
            let personal = a.rt.couch.card.as_ref().unwrap();
            assert!(personal.home);
            assert_eq!(personal.background, "banner");
            a.open_couch_game_store(i, cx);
            let store = a.rt.couch.card.as_ref().unwrap();
            assert!(!store.home);
            assert_eq!(store.background, original);
            a.games[i].uid.push_str("-other");
            assert!(a.couch_art(&entry).is_none());
        });
    }

    #[gpui::test]
    fn home_detail_keeps_focus_and_rejects_replaced_games(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.begin_couch(cx);
            a.couch_input(Pad::Right, cx);
            let Some(Entry::Game(i, _)) = a.rt.couch.focused().cloned() else {
                panic!()
            };
            for back in [Pad::Up, Pad::B] {
                a.couch_input(Pad::Down, cx);
                assert!(a
                    .rt
                    .couch
                    .card
                    .as_ref()
                    .is_some_and(|c| c.home && c.index == i));
                a.couch_input(Pad::Y, cx);
                assert_eq!(a.rt.couch.sheet.as_ref().unwrap().title, a.games[i].title);
                a.couch_input(Pad::B, cx);
                a.couch_input(back, cx);
                assert!(a.rt.couch.card.is_none() && a.rt.couch.active);
                assert_eq!(a.rt.couch.index(), 3);
            }
            a.couch_input(Pad::Down, cx);
            a.games[i].uid.push_str("-other");
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.card.is_none() && a.rt.couch.sheet.is_none());
            assert!(a.rt.playing.is_empty() && a.rt.opened.is_empty());
        });
    }

    #[test]
    fn grid_scroll_updates_a_row_at_a_time_and_keeps_the_last_item_visible() {
        let mut state = State {
            tab: Tab::Store,
            rows: (0..14).map(|i| Entry::Game(i, i.to_string())).collect(),
            ..Default::default()
        };
        state.update_scroll(4, 2);
        state.select(3, false);
        state.step(Pad::Down);
        state.progress = 0.5;
        state.update_scroll(4, 2);
        assert_eq!((state.index(), state.header_collapse), (7, 0.5));
        state.step(Pad::Down);
        state.progress = 1.;
        state.update_scroll(4, 2);
        assert_eq!((state.index(), state.scroll_row), (11, 1.));
        state.step(Pad::Down);
        state.update_scroll(4, 2);
        assert_eq!((state.index(), state.scroll_row), (13, 2.));
        state.step(Pad::Down);
        assert_eq!(state.index(), 13);
        state.step(Pad::LT);
        assert_eq!(state.index(), 5);
        state.step(Pad::RT);
        assert_eq!(state.tab, Tab::Store);
        assert_eq!(state.index(), 13);
        state.update_scroll(3, 1);
        assert_eq!(state.scroll_row, 4.);
    }

    #[gpui::test]
    fn all_tabs_render_with_an_empty_library(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.games.clear();
            a.begin_couch(cx);
            for tab in Tab::ALL {
                a.couch_tab(tab, cx);
                if tab == Tab::Home {
                    assert_eq!(a.rt.couch.rows.len(), 3);
                    assert!(matches!(
                        a.rt.couch.focused(),
                        Some(Entry::Shortcut(Tab::Store))
                    ));
                    let _ = a.couch_view(920., 560., cx);
                    continue;
                }
                for key in [Pad::Left, Pad::Down, Pad::LT, Pad::RT, Pad::Start] {
                    a.couch_input(key, cx);
                }
                assert!(a.rt.couch.focused().is_none());
                let _ = a.couch_view(920., 560., cx);
                a.couch_input(Pad::B, cx);
            }
        });
    }
}
