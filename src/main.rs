#![cfg_attr(
    all(not(debug_assertions), not(feature = "previews")),
    windows_subsystem = "windows"
)]

mod art;
mod curation;
mod download_control;
mod epic_social;
#[cfg(any(not(feature = "previews"), test))]
mod instance;
mod library;
mod native;
mod product;
mod runtime;
mod steam_data;
mod studio;
mod update;
use studio::*;
mod fixtures;
mod model;
mod view;
use fixtures::FRIENDS;
use gpui::{prelude::*, *};
use gpui_platform_windows::WindowsPlatform;
use model::*;
use std::{rc::Rc, time::Instant};
use view::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Games,
    Shop,
    Friends,
    Settings,
    Storage,
    Downloads,
    Sale(Store),
    Showcase,
    Stats,
    Game(usize),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SteamRequest {
    Update,
    Play,
    Install(Option<char>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    SteamConfirm(u32, SteamRequest),
    Account,
    CancelDownload,
    InstallDisk(usize),
    Choose(usize, bool),
    Profile,
    Settings,
    Filters,
    Hidden,
    Context(usize),
    Remove(usize),
    Add,
    Friend(usize),
    Manage(usize),
    Move(usize),
    Delete(usize),
    Play(usize),
    Albums(usize),
    FolderContents(usize),
    NewShelf,
    Trophy(usize, usize),
    Notice,
    Sources(usize),
    Prices(usize),
    None,
}
#[derive(Clone, Copy)]
enum Action {
    AppUpdate,
    Ui(Cmd),
    Go(Page),
    Back,
    Show(Popup),
    Dismiss,
    Slide(usize),
    HomeTab(HomeTab),
    ScrollTo(f32),
    Favorite(usize),
    Search,
    Clear,
    Add,
    Source(Option<Store>),
    List,
    Sort,
    Installed,
    Disk(char),
    Move(usize, char),
    Delete(usize),
    TopNav,
    FeedArticle(usize),
    FeedPage(usize, isize),
    ToggleSteamCommands,
    ToggleBrowser,
    ToggleLibraryNews,
    ToggleTint,
    ToggleMotion,
    Suggest,
    FilterFriends(Option<Store>),
    Run(usize),
    StoreFilter(Option<Store>),
}
use crate::Action as A;
use Page as P;
use Popup as D;
type Cx<'a> = Context<'a, Launcher>;

struct Launcher {
    demo: bool,
    studio: Studio,
    rt: runtime::Runtime,
    games: Vec<Game>,
    page: Page,
    popup: Popup,
    history: Vec<(Page, f32, Option<[f32; 4]>)>,
    focus: FocusHandle,
    slide: usize,
    query: String,
    store_query: String,
    input: String,
    editing: bool,
    select_all: bool,
    filter: Option<Store>,
    friends_filter: Option<Store>,
    shop_filter: Option<Store>,
    installed: bool,
    list: bool,
    sort: usize,
    disk: char,
    region: library::Region,
    tint: bool,
    motion: bool,
    suggestion: usize,
    scroll: f32,
    target: f32,
    limit: f32,
    rail: view::scroll::Rail,
    rim_pending: bool,
    last_frame: Instant,
    recent_art: Vec<&'static str>,
    start: Instant,
    timing: bool,
    first: bool,
    ready: bool,
    #[cfg(feature = "previews")]
    snapshot: Option<String>,
}

impl Launcher {
    fn new(focus: FocusHandle, start: Instant) -> Self {
        Self {
            demo: cfg!(test)
                || cfg!(feature = "previews") && !std::env::args().any(|a| a.starts_with("real")),
            games: fixtures::library(),
            studio: Studio::default(),
            rt: runtime::Runtime::default(),
            page: P::Home,
            popup: D::None,
            history: vec![],
            focus,
            slide: 0,
            query: String::new(),
            store_query: String::new(),
            input: String::new(),
            editing: false,
            select_all: false,
            filter: None,
            friends_filter: None,
            shop_filter: None,
            installed: false,
            list: false,
            sort: 0,
            disk: '*',
            region: Default::default(),
            tint: true,
            motion: true,
            suggestion: 0,
            scroll: 0.,
            target: 0.,
            limit: 0.,
            rail: Default::default(),
            rim_pending: false,
            last_frame: start,
            recent_art: vec![],
            start,
            timing: std::env::args().any(|a| a == "--measure"),
            first: true,
            ready: false,
            #[cfg(feature = "previews")]
            snapshot: std::env::args().nth(1).filter(|s| {
                matches!(
                    s.as_str(),
                    "home"
                        | "patches"
                        | "docs-library"
                        | "docs-shop"
                        | "credits"
                        | "flight-icon"
                        | "transfer-game"
                        | "compact-transfer"
                        | "transfer-wait"
                        | "flight-home"
                        | "flight-library"
                        | "flight-return"
                        | "flight-store"
                        | "upper"
                        | "compact-upper"
                        | "upper-account"
                        | "glass"
                        | "glass-game"
                        | "glass-dock"
                        | "library-news"
                        | "friends-shelf"
                        | "home-gift"
                        | "topics"
                        | "shelf"
                        | "home-epic"
                        | "home-loved"
                        | "home-lower"
                        | "home-friends"
                        | "compact-home"
                        | "product"
                        | "buy-choice"
                        | "real"
                        | "real-storage"
                        | "real-library"
                        | "real-game"
                        | "real-shop"
                        | "real-friends"
                        | "real-stats"
                        | "store2"
                        | "store3"
                        | "library"
                        | "menu"
                        | "cyberpunk"
                        | "dbd"
                        | "witcher"
                        | "cs2"
                        | "cs2-dock"
                        | "witcher-dock"
                        | "compact-list"
                        | "compact-store"
                        | "compact-offers"
                        | "wash"
                        | "deadlock"
                        | "disks"
                        | "localstats"
                        | "gtav"
                        | "settings"
                        | "filters"
                        | "chart"
                        | "filegame"
                        | "related"
                        | "tracking"
                        | "downloads"
                        | "showcase"
                        | "lookup"
                        | "dual"
                        | "deals"
                        | "epicdeals"
                        | "campaign"
                        | "personal"
                        | "tops"
                        | "categories"
                        | "scrolltest"
                        | "storelive"
                        | "chart-mid"
                        | "chart-edge"
                        | "offers-mid"
                        | "offers2"
                        | "football"
                        | "offers"
                        | "fortnite"
                        | "game"
                        | "local"
                        | "shop"
                        | "marks"
                        | "compact-marks"
                        | "storage"
                        | "friends"
                        | "stats"
                        | "add"
                        | "compact"
                        | "blur"
                        | "folder-list"
                        | "folder-editor"
                        | "list"
                        | "discover"
                        | "kcd"
                        | "sticky"
                        | "shelves"
                        | "tilt"
                        | "morph"
                        | "recommend"
                ) || s
                    .strip_prefix("release-")
                    .is_some_and(|n| n.parse::<usize>().is_ok_and(|v| v < 10))
            }),
        }
    }

    fn index(&self, key: &str) -> usize {
        self.games
            .iter()
            .position(|g| g.key == key)
            .expect("fixture id")
    }
    fn current(&self) -> usize {
        if let Some(ids) = self.rt.home_frame.as_ref().filter(|v| !v.is_empty()) {
            return ids[self.slide % ids.len()];
        }
        let ids = self.featured();
        ids[self.slide % ids.len()]
    }
    fn usage(&self, drive: char) -> u32 {
        if !self.demo {
            return ((self
                .games
                .iter()
                .map(|g| library::bytes(g, drive))
                .sum::<u64>()
                + library::GB / 2)
                / library::GB) as u32;
        }
        self.games
            .iter()
            .filter(|g| g.owned && g.installed() && (drive == '*' || g.drive == drive))
            .map(|g| g.gb)
            .sum()
    }
    fn results(&self) -> Vec<usize> {
        let mut ids: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                self.visible(g)
                    && g.available(self.filter, self.installed)
                    && (!self.studio.only_favorites || g.favorite)
            })
            .map(|(i, _)| i)
            .collect();
        if !self.query.is_empty() {
            let mut scored: Vec<_> = ids
                .into_iter()
                .map(|i| (i, self.games[i].score(&self.query, true)))
                .filter(|(_, score)| *score >= 76)
                .collect();
            scored.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
            ids = scored.into_iter().map(|(i, _)| i).collect();
        }
        match self.sort {
            1 => ids.sort_by_cached_key(|&i| self.games[i].title.to_lowercase()),
            2 => ids.sort_by_key(|&i| std::cmp::Reverse(self.games[i].time)),
            _ if self.query.is_empty()
                && (self.list
                    || self.studio.flat
                    || self.filter.is_some()
                    || self.installed
                    || self.studio.only_favorites) =>
            {
                let special = if self.studio.only_favorites { 1 } else { 2 };
                if let Some(shelf) = self.studio.shelves.iter().find(|s| s.special == special) {
                    let mut rank = vec![usize::MAX; self.games.len()];
                    for (n, &i) in shelf.items.iter().enumerate() {
                        rank[i] = n;
                    }
                    ids.sort_by_key(|&i| rank[i]);
                }
            }
            _ => {}
        }
        ids
    }
    fn goto(&mut self, page: Page) {
        if let P::Game(i) = page {
            if self.games.get(i).is_none_or(|g| self.hidden(g)) {
                return;
            }
        }
        if self.page == P::Shop && matches!(page, P::Game(_)) {
            self.studio.from_search = self.editing || !self.store_query.is_empty();
        }

        if self.page != page {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push((self.page, self.scroll, None));
        }
        if matches!(page, P::Sale(_)) {
            self.studio.discount = 0;
            self.studio.sale_sort = 0;
        }
        if matches!(page, P::Games) {
            self.query.clear();
            self.filter = None;
            self.installed = false;
        }
        self.studio.cancel_motion();
        self.studio.rearrange = false;
        if page == P::Games {
            self.studio.only_favorites = false;
        }
        if page == P::Home && (self.rt.steam_game != 0 || !self.rt.playing.is_empty()) {
            self.slide = 0;
            self.studio.home_tab = HomeTab::Recent;
        }
        self.page = page;
        if matches!(page, P::Downloads | P::Game(_)) {
            self.wake_transfers();
        }
        self.popup = D::None;
        self.editing = false;
        self.scroll = 0.;
        self.target = 0.;
    }
    fn act(&mut self, action: A, cx: &mut Cx) {
        self.rt.updater.activity();
        self.select_all = false;
        if !self.demo {
            let item = match action {
                A::Go(P::Game(i)) | A::Ui(Cmd::Open(i, _)) => Some(i),
                _ => None,
            };
            if let Some(i) =
                item.filter(|&i| !matches!(self.page, P::Shop | P::Sale(_)) && self.needs_choice(i))
            {
                self.popup = D::Choose(i, false);
                cx.notify();
                return;
            }
        }
        if matches!(self.popup, D::Context(_) | D::Account) && !matches!(action, A::Back) {
            self.popup = D::None;
        }
        if !self.demo {
            match action {
                A::Show(D::Add) => {
                    self.rt.picked = None;
                    self.rt.error.clear();
                }
                A::Add => {
                    self.add_local(cx);
                    self.update_page(cx);
                    cx.notify();
                    return;
                }
                A::Show(D::Delete(i)) => {
                    self.popup = D::Remove(i);
                    cx.notify();
                    return;
                }
                A::Show(D::Move(i)) => {
                    if !self.games[i].installed() {
                        self.execute(i, cx);
                    } else {
                        self.popup = D::Sources(i);
                    }
                    cx.notify();
                    return;
                }
                A::Run(i) if self.page == P::Game(i) || !self.games[i].installed() => {
                    self.execute(i, cx);
                    cx.notify();
                    return;
                }
                A::Move(..) | A::Delete(_) => return,
                _ => {}
            }
        }
        match action {
            A::Go(p)
                if matches!(self.page, P::Game(_))
                    && self.popup == D::None
                    && self.history.last().is_some_and(|(previous, _, anchor)| {
                        *previous == p && anchor.is_some()
                    }) =>
            {
                self.go_back()
            }
            A::Go(p) => self.goto(p),
            A::AppUpdate => self.rt.updater.request(),
            A::Ui(cmd) => self.command(cmd, cx),
            A::Back => {
                if self.popup != D::None {
                    self.popup = D::None;
                } else if self.studio.rearrange {
                    self.studio.rearrange = false;
                } else if self.page == P::Shop
                    && self.studio.explore.is_some()
                    && self.store_query.is_empty()
                {
                    self.command(Cmd::Explore(None), cx);
                } else if self.page == P::Shop && (self.editing || !self.store_query.is_empty()) {
                    self.studio.explore = None;
                    self.store_query.clear();
                    self.editing = false;
                    self.lookup(cx);
                } else if self.editing || (!self.query.is_empty() && matches!(self.page, P::Games))
                {
                    self.query.clear();
                    self.editing = false;
                } else {
                    self.go_back();
                }
            }
            A::Show(D::Settings) => self.goto(P::Settings),
            A::Show(d) => {
                if d == D::NewShelf {
                    self.studio.create_for = None;
                }
                self.popup = d;
                self.editing = false;
                if matches!(d, D::Add | D::NewShelf) {
                    self.input.clear()
                }
            }
            A::Dismiss => self.popup = D::None,
            A::ScrollTo(y) => {
                self.target = y.clamp(0., self.limit);
                if !self.motion {
                    self.scroll = self.target;
                }
            }
            A::HomeTab(tab) => {
                if tab != self.studio.home_tab {
                    let previous = self.current();
                    self.studio.home_tab = tab;
                    self.studio.home_motion = Default::default();
                    self.slide = 0;
                    self.studio.tab_enter = if self.motion { 0. } else { 1. };
                    self.studio.banner_dir = 1.;
                    self.studio.banner =
                        (self.motion && previous != self.current()).then_some((previous, 0.));
                }
            }
            A::Slide(i) => {
                let ids = self.featured();
                let previous = ids[self.slide % ids.len()];
                self.studio.banner_dir = if i == self.slide + ids.len() - 1 && ids.len() > 2
                    || (i < self.slide && self.slide - i <= ids.len() / 2)
                {
                    -1.
                } else {
                    1.
                };
                let cols = view::home::columns(self.studio.hero[2]);
                let start = |i: usize| view::home::first_card(i, cols, ids.len()) as f32;
                let next = i % ids.len();
                let step = start(next) - start(self.slide % ids.len());
                if step.abs() > cols as f32 {
                    self.studio.home_motion = Default::default();
                    if self.motion {
                        self.studio.tab_enter = 0.;
                    }
                } else {
                    self.studio.home_motion.shift(step, self.motion);
                }
                self.studio.rim = if self.motion && next.abs_diff(self.slide) < cols {
                    self.studio.rim + self.slide as f32 - next as f32
                } else {
                    0.
                };
                self.slide = next;
                if self.motion && previous != ids[self.slide] {
                    self.studio.banner = Some((previous, 0.));
                }
            }
            A::Favorite(i) => self.games[i].favorite = !self.games[i].favorite,
            A::Search => {
                if self.motion {
                    self.studio.tab_enter = 0.;
                }
                if self.page == P::Shop {
                    self.scroll = 0.;
                    self.target = 0.;
                    self.studio.explore = None;
                }
                if !matches!(self.page, P::Games | P::Shop) {
                    self.goto(P::Games)
                }
                self.studio.rearrange = false;
                self.editing = true;
                self.select_all = true
            }
            A::Clear => {
                if matches!(self.popup, D::Add | D::NewShelf) {
                    self.input.clear()
                } else if self.page == P::Shop {
                    self.editing = true;
                    self.store_query.clear();
                    self.lookup(cx);
                } else {
                    self.query.clear();
                    self.editing = true;
                }
            }
            A::Source(f) => self.filter = f,
            A::FilterFriends(f) => self.friends_filter = f,
            A::StoreFilter(f) => {
                self.rt.shop_index.take();
                self.studio.filter_enter = if self.motion && f != self.shop_filter {
                    0.
                } else {
                    1.
                };
                self.studio.deals_motion = Default::default();
                self.shop_filter = f;
                self.studio.deals_page = 0;
            }
            A::List => {
                self.list = !self.list;
                self.studio.rearrange = false;
            }
            A::Sort => self.sort = (self.sort + 1) % 3,
            A::Installed => self.installed = !self.installed,
            A::Disk(d) => {
                self.disk = d;
                self.studio.disk_item = None;
            }
            A::Move(i, d) => {
                if self.disk_info(d)[2] < self.games[i].gb {
                    return;
                }
                self.games[i].drive = d;
                self.studio.disk_item = Some(i);
                if self.page == P::Storage {
                    self.target = 0.;
                }
                self.disk = d;
                self.popup = D::None;
            }
            A::Delete(i) => {
                self.games[i].drive = '-';
                self.studio.disk_item = None;
                self.popup = D::None;
            }
            A::ToggleMotion => self.motion = !self.motion,
            A::FeedPage(index, step) => {
                self.studio.news_motion.shift(step as f32, self.motion);
                self.studio.news_cursor = index;
            }
            A::FeedArticle(i) => {
                if let Some(story) = self
                    .games
                    .get(i)
                    .filter(|g| self.public_game(g))
                    .and_then(|g| self.rt.feed.get(&g.uid))
                {
                    self.open_link(story.link.clone(), cx);
                }
            }
            A::ToggleSteamCommands => self.rt.prefs.steam_commands = !self.rt.prefs.steam_commands,
            A::ToggleBrowser => self.rt.prefs.hide_browser = !self.rt.prefs.hide_browser,
            A::ToggleLibraryNews => {
                self.rt.prefs.hide_library_news = !self.rt.prefs.hide_library_news
            }
            A::TopNav => {
                self.rt.prefs.top_nav = !self.rt.prefs.top_nav;
                self.studio.flight = None;
            }
            A::ToggleTint => self.tint = !self.tint,
            A::Suggest => self.suggestion = self.suggestion.wrapping_add(1),
            A::Run(i) => {
                if self.page != P::Game(i) && self.games[i].installed() {
                    self.open_game(i, self.studio.hero);
                    self.update_page(cx);
                    cx.notify();
                    return;
                }
                self.popup = if self.games[i].installed() {
                    D::Play(i)
                } else {
                    D::Move(i)
                };
            }
            A::Add => {
                if self.input.trim().is_empty() {
                    return;
                }
                let id = if let Some(i) = best_match(&self.games, &self.input) {
                    if !self.games[i].owned {
                        let g = &mut self.games[i];
                        g.owned = true;
                        g.store = Store::Local;
                        g.drive = 'D';
                        g.trophies = None;
                    }
                    i
                } else {
                    self.games.push(Game::new(
                        "custom",
                        self.input.trim(),
                        Store::Local,
                        (0, 0),
                        0,
                        'D',
                        "Нет запусков",
                        None,
                        0x545454,
                    ));
                    let id = self.games.len() - 1;
                    for shelf in &mut self.studio.shelves {
                        if shelf.special > 0 {
                            shelf.items.push(id)
                        }
                    }
                    id
                };
                self.goto(P::Game(id));
            }
        }
        if matches!(
            action,
            A::Source(_)
                | A::Search
                | A::Clear
                | A::FilterFriends(_)
                | A::Disk(_)
                | A::Installed
                | A::List
                | A::Sort
        ) {
            self.scroll = 0.;
            self.target = 0.;
        }
        if matches!(
            action,
            A::Favorite(_)
                | A::List
                | A::TopNav
                | A::ToggleSteamCommands
                | A::ToggleBrowser
                | A::ToggleLibraryNews
                | A::ToggleTint
                | A::ToggleMotion
                | A::Ui(
                    Cmd::StartPage
                        | Cmd::Create
                        | Cmd::Collapse(_)
                        | Cmd::FoldAll(_)
                        | Cmd::ChangeView
                        | Cmd::Member(..)
                        | Cmd::MoveShelf(..)
                        | Cmd::Primary(..)
                )
        ) {
            self.save();
        }
        self.update_page(cx);
        cx.notify();
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Cx) {
        self.rt.updater.activity();
        let key = &event.keystroke;
        let ctrl = key.modifiers.control;
        let typing = matches!(self.popup, D::Add | D::NewShelf) || self.editing;
        match key.key.as_str() {
            "escape" => {
                if window.is_fullscreen() && self.popup == D::None {
                    window.toggle_fullscreen()
                } else {
                    self.act(A::Back, cx)
                }
            }
            "f5" if matches!(self.popup, D::None | D::Profile) && !typing => self.sync(cx),
            "f11" => window.toggle_fullscreen(),
            "k" | "f" if ctrl && self.popup == D::None => self.act(A::Search, cx),
            "enter" if self.popup == D::NewShelf => self.act(A::Ui(Cmd::Create), cx),
            "enter" if self.popup == D::Add => self.act(A::Add, cx),
            "enter" if self.editing && self.page == P::Shop => {
                self.editing = false;
                cx.notify();
            }
            "enter" if self.editing => {
                if let Some(&id) = self.results().first() {
                    self.act(A::Go(P::Game(id)), cx)
                }
            }
            "a" if typing && ctrl => {
                self.select_all = true;
                cx.notify();
            }
            _ if typing => {
                let text = if matches!(self.popup, D::Add | D::NewShelf) {
                    &mut self.input
                } else {
                    self.target = 0.;
                    if self.page == P::Shop {
                        &mut self.store_query
                    } else {
                        &mut self.query
                    }
                };
                let value = match key.key.as_str() {
                    "backspace" | "delete" => {
                        if self.select_all || ctrl {
                            text.clear()
                        } else {
                            text.pop();
                        }
                        Some(String::new())
                    }
                    "space" => Some(" ".into()),
                    "v" if ctrl => cx.read_from_clipboard().and_then(|c| c.text()),
                    _ if !ctrl && !key.modifiers.alt => key
                        .key_char
                        .clone()
                        .or_else(|| (key.key.chars().count() == 1).then(|| key.key.clone())),
                    _ => None,
                };
                if let Some(value) = value {
                    if self.select_all {
                        text.clear();
                        self.select_all = false;
                    }
                    text.extend(
                        value
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(64usize.saturating_sub(text.chars().count())),
                    );
                    if self.editing && self.page == P::Shop {
                        self.lookup(cx);
                    }
                    cx.notify();
                }
            }
            _ if self.popup != D::None => {}
            "left" | "right" if self.page == P::Shop => {
                let n = self.spotlights().len().max(1);
                let step = if key.key == "right" { 1 } else { n - 1 };
                self.act(
                    A::Ui(Cmd::Spotlight((self.studio.spotlight + step) % n)),
                    cx,
                )
            }
            "left" | "right" if self.page == P::Home => self.act(
                A::Slide(
                    self.slide
                        + if key.key == "right" {
                            1
                        } else {
                            self.featured().len() - 1
                        },
                ),
                cx,
            ),
            "backspace" => self.act(A::Back, cx),
            "down" | "up" | "pageup" | "pagedown" | "home" | "end" => {
                self.studio.hover = None;
                let to = match key.key.as_str() {
                    "down" => self.target + 100.,
                    "up" => self.target - 100.,
                    "pageup" => self.target - f32::from(window.viewport_size().height) * 0.85,
                    "pagedown" => self.target + f32::from(window.viewport_size().height) * 0.85,
                    "home" => 0.,
                    _ => self.limit,
                };
                self.target = to.clamp(0., self.limit);
                cx.notify();
            }
            _ => {}
        }
    }

    fn keep_recent(&mut self, window: &mut Window, cx: &mut Cx) {
        let key = match self.page {
            P::Home => self.games[self.current()].key,
            P::Shop => match self.spotlight() {
                Some(i) => self.games[i].key,
                None => return,
            },
            P::Game(i) => self.games[i].key,
            _ => return,
        };
        self.remember_art(key, window, cx);
    }

    fn remember_art(&mut self, key: &'static str, window: &mut Window, cx: &mut Cx) {
        if key == "custom" || self.recent_art.last() == Some(&key) {
            return;
        }
        self.recent_art.retain(|&k| k != key);
        self.recent_art.push(key);
        if self.recent_art.len() > 3 {
            art::evict(self.recent_art.remove(0), window, cx);
        }
    }
}

#[cfg(feature = "previews")]
static SCROLL_STEP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Render for Launcher {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        let screen_h = height;
        let upper = self.rt.prefs.top_nav;
        let top = if upper { view::TOP_NAV } else { 0. };
        let height = screen_h - top;
        let side = if !upper || (self.page == P::Games && !self.rt.prefs.hide_browser) {
            sidebar_width(width)
        } else {
            0.
        };
        self.studio.inset = [side, top];
        self.studio.page_width = width - side;
        self.studio.pad = page_padding(width - side);
        let now = Instant::now();
        let frame = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.advance_scroll(frame.min(0.026), w);
        self.studio.hero =
            view::home::hero_bounds(width - side - 2. * self.studio.pad, height, self.scroll);
        #[cfg(feature = "previews")]
        if self.snapshot.as_deref() == Some("tilt") {
            let (_, cw, between) = view::home::grid(self.studio.hero[2], height);
            let x = self.studio.pad + cw + between;
            let y = self.studio.hero[1] + self.studio.hero[3] + view::home::shelf_gap(height);
            self.studio.pointer = (x + cw * 0.91, y + cw * 0.12);
            self.studio.hover = Some((2, y.round() as usize, x, y, cw));
        }
        if self.page == P::Home && !self.rt.loading {
            self.rt.home_frame = Some(self.home_ids(self.studio.home_tab, library::now()));
        }
        // Cap the slow highlight independently of the display refresh rate.
        if self.motion
            && self.page == P::Home
            && self.popup == D::None
            && self
                .rt
                .home_frame
                .as_ref()
                .is_some_and(|ids| !ids.is_empty())
            && w.is_window_active()
            && !self.rim_pending
            && !cfg!(feature = "previews")
            && self.studio.hero[1]
                + self.studio.hero[3]
                + view::home::shelf_gap(height)
                + view::home::tile_height(self.studio.hero[2], height)
                > 0.
        {
            self.rim_pending = true;
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(40))
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    app.rim_pending = false;
                    if app.page == P::Home {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if !self.rt.loading {
            self.keep_recent(w, cx);
        }
        self.studio.rearrange = cx.has_active_drag();
        self.advance(frame, w, cx);
        if self.motion
            && w.is_window_active()
            && matches!(self.page, P::Game(_) | P::Downloads | P::Home)
            && (self.rt.steam_request.is_some()
                || self.rt.transfers.iter().any(|t| {
                    t.progress().is_none()
                        && matches!(
                            t.phase,
                            library::downloads::Phase::Waiting
                                | library::downloads::Phase::Downloading
                                | library::downloads::Phase::Staging
                                | library::downloads::Phase::Verifying
                        )
                }))
        {
            w.request_animation_frame();
        }
        if self.motion
            && (matches!(self.page,P::Game(i) if self.rt.pending_news.contains(&self.games[i].steam))
                || (matches!(self.page, P::Shop | P::Sale(_))
                    && (self.rt.searching || self.rt.shop.as_ref().is_some_and(|s| !s.complete))))
        {
            w.request_animation_frame();
        }
        #[cfg(feature = "previews")]
        if self.rt.shop.as_ref().is_some_and(|p| p.complete) {
            let offset = match self.snapshot.as_deref() {
                Some("compact-store") => Some(555.),
                Some("shelf") => Some(2480.),
                Some("compact-offers") => Some(1167.),
                Some("personal") => Some(1760.),
                Some("scrolltest") => {
                    let n = SCROLL_STEP.load(std::sync::atomic::Ordering::Relaxed) % 160;
                    Some(n.min(160 - n) as f32 * 39.)
                }
                Some("chart-mid" | "chart-edge") => {
                    self.studio.chart = 3;
                    self.studio.chart_motion.offset =
                        if self.snapshot.as_deref() == Some("chart-edge") {
                            -0.45
                        } else {
                            -1.5
                        };
                    Some(691.)
                }
                Some("offers-mid") => {
                    self.studio.deals_page = 1;
                    self.studio.deals_motion.offset = -0.5;
                    Some(1307.)
                }
                Some("offers2") => {
                    self.studio.deals_page = 1;
                    Some(1307.)
                }
                Some("storelive") => Some(691.),
                Some("categories") => Some(2280.),
                Some("tops") => Some(2480.),
                Some("offers") => Some(1387.),
                Some("football") => Some(1307.),
                _ => None,
            };
            if let Some(y) = offset {
                self.scroll = y;
                self.target = y;
            }
        }
        let frame_left = if upper { 0. } else { side };
        let (body, full_h) = if self.rt.loading {
            (
                div()
                    .size_full()
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(WHITE))
                    .child("Читаем библиотеки Steam и Epic Games…"),
                height,
            )
        } else {
            self.composition(width - frame_left, height, cx)
        };
        self.warm_store(w, cx);
        let deck = self.rt.curation.get_mut();
        if std::mem::take(&mut deck.animating) {
            w.request_animation_frame();
        }
        if std::mem::take(&mut deck.dirty) && !self.demo && self.rt.session > 0 && !self.rt.loading
        {
            self.rt.prefs.seen = deck.history.clone();
            self.rt.revision += 1;
            let user = self.rt.user;
            let ticket = library::Prefs::ticket();
            let prefs = self.rt.prefs.clone();
            let write = cx
                .background_executor()
                .spawn(async move { prefs.save_version(user, ticket) });
            cx.spawn(async move |weak, cx| {
                if write.await.is_err() {
                    let _ = weak.update(cx, |app, cx| {
                        if app.rt.user == user {
                            app.notice("Не удалось сохранить историю рекомендаций");
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        self.limit = (full_h - height).max(0.);
        self.target = self.target.clamp(0., self.limit);
        if self.scroll > self.limit {
            self.scroll = self.limit;
            w.request_animation_frame()
        }
        let mut root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(BG))
            .font_family("Segoe UI")
            .text_color(rgb(WHITE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_rail))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_rail))
            .on_mouse_move(cx.listener(move |me, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button.is_some() {
                    me.rt.updater.activity();
                }
                if me.move_rail(e, height, cx) {
                    return;
                }
                if !me.motion || me.popup != D::None || me.studio.flight.is_some() {
                    return;
                }
                let p = (
                    f32::from(e.position.x) - side,
                    f32::from(e.position.y) - top,
                );
                me.studio.pointer = p;
                if me.studio.hover.is_some() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|me, e: &ScrollEvent, _, cx| {
                me.rt.updater.activity();
                if me.popup == D::None {
                    me.studio.hover = None;
                    me.target =
                        (me.target - f32::from(e.delta.pixel_delta(px(36.)).y)).clamp(0., me.limit);
                    cx.notify();
                }
            }))
            .child(
                rect(frame_left, top, width - frame_left, height)
                    .when(!upper, |el| el.overflow_hidden())
                    .child(body),
            )
            .child(if upper {
                self.top_navigation(width, cx)
            } else {
                self.sidebar(side, height, cx)
            });
        if let Some(rail) = self.scroll_rail(width, height, frame, w, cx) {
            root = root.child(rail);
        }
        if self.studio.shown_popup != D::None {
            let actual = self.popup;
            self.popup = self.studio.shown_popup;
            let dialog = self
                .popup_view(width, screen_h, cx)
                .opacity(self.popup_opacity());
            self.popup = actual;
            root = root.child(dialog);
            if actual == D::None {
                root = root.child(rect(0., 0., width, height).occlude());
            }
        }
        if !w.is_fullscreen() {
            root = root.child(self.chrome(width, screen_h, side));
        }
        if self.timing && self.first {
            let start = self.start;
            w.on_next_frame(move |_, _| {
                println!("First frame: {} ms", start.elapsed().as_millis())
            });
            self.first = false;
        }
        if self.timing && !self.ready {
            let loaded = |i: usize, kind, window: &mut Window, app: &mut App| {
                matches!(
                    window.get_asset::<art::Art>(&(self.games[i].key, kind), app),
                    Some(Ok(_))
                )
            };
            let id = self.current();
            if self.page == P::Home
                && !self.rt.loading
                && loaded(id, art::Kind::Hero, w, cx)
                && loaded(id, art::Kind::Logo, w, cx)
                && self
                    .rt
                    .home_frame
                    .iter()
                    .flatten()
                    .take(view::home::columns(self.studio.hero[2]))
                    .all(|&i| loaded(i, art::Kind::Small, w, cx))
            {
                self.ready = true;
                let start = self.start;
                w.on_next_frame(move |_, _| {
                    println!("Home art: {} ms", start.elapsed().as_millis())
                });
            }
        }
        self.rt.home_frame = None;
        root
    }
}
fn main() -> Result<()> {
    #[cfg(not(feature = "previews"))]
    {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let place = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            native::log(&format!(
                "panic at {place} thread={:?} {}",
                std::thread::current().id(),
                std::backtrace::Backtrace::force_capture()
            ));
            previous(info);
        }));
        if std::env::args().nth(1).as_deref() == Some("--queue-action") {
            std::process::exit(if download_control::worker() { 0 } else { 2 });
        }
    }
    if std::env::args().any(|a| a == "--check-library") {
        library::scan_summary();
        return Ok(());
    }
    #[cfg(not(feature = "previews"))]
    let Some(_instance) = instance::enter()?
    else {
        return Ok(());
    };
    let start = Instant::now();
    let platform = WindowsPlatform::new(false)?;
    Application::with_platform(Rc::new(platform))
        .with_assets(art::Files)
        .run(move |cx| {
            let screen = cx.primary_display().unwrap().visible_bounds().size;
            let (sw, sh) = (f32::from(screen.width), f32::from(screen.height));
            let size_w = (sw * 0.91).min(1680.);
            let size_h = (sh * 0.92).min(1080.);
            #[cfg(feature = "previews")]
            let (size_w, size_h) = if std::env::args()
                .nth(1)
                .is_some_and(|a| a.starts_with("compact"))
            {
                (960., 660.)
            } else {
                (size_w, size_h)
            };
            let bounds = Bounds::centered(None, size(px(size_w), px(size_h)), cx);
            let options = WindowOptions {
                show: !cfg!(feature = "previews"),
                focus: !cfg!(feature = "previews"),
                titlebar: Some(TitlebarOptions {
                    title: Some("DASH".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_bounds: Some(restore_window(cx).unwrap_or_else(|| {
                    if (size_w < 1220. || size_h < 740.) && !cfg!(feature = "previews") {
                        WindowBounds::Maximized(bounds)
                    } else {
                        WindowBounds::Windowed(bounds)
                    }
                })),
                window_min_size: Some(size(px(920.), px(600.))),
                app_id: Some("DASH.Launcher".into()),
                ..Default::default()
            };
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            if std::env::args().any(|a| a == "--measure") {
                let timeout = cx
                    .background_executor()
                    .timer(std::time::Duration::from_secs(8));
                cx.spawn(async move |cx| {
                    timeout.await;
                    cx.update(|app| app.quit());
                })
                .detach();
            }
            cx.open_window(options, move |w, cx| {
                #[cfg(not(feature = "previews"))]
                instance::mark(w);
                #[cfg(feature = "previews")]
                if std::env::args()
                    .nth(1)
                    .is_some_and(|s| s.starts_with("compact"))
                {
                    w.resize(size(px(size_w), px(size_h)));
                }
                let focus = cx.focus_handle();
                if !cfg!(feature = "previews") {
                    w.focus(&focus, cx);
                }
                #[cfg(feature = "previews")]
                w.spawn(cx, async move |cx| {
                    let name = std::env::args().nth(1).unwrap_or_else(|| "home".into());
                    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        return;
                    }
                    // Hidden-window replay: four sweeps over the same store sections.
                    // Exclude warmup, timers and screenshot encoding from draw timings.
                    let replay = name == "scrolltest";
                    let mut samples = Vec::new();
                    let count: usize = if replay {
                        340
                    } else if matches!(
                        name.as_str(),
                        "lookup"
                            | "topics"
                            | "shelf"
                            | "product"
                            | "buy-choice"
                            | "compact-store"
                            | "compact-offers"
                            | "dual"
                            | "deals"
                            | "epicdeals"
                            | "campaign"
                            | "personal"
                            | "tops"
                            | "categories"
                            | "storelive"
                            | "chart-mid"
                            | "chart-edge"
                            | "offers-mid"
                            | "offers2"
                            | "football"
                            | "offers"
                    ) {
                        58
                    } else if name.starts_with("release-") {
                        26
                    } else if name.starts_with("real") {
                        28
                    } else {
                        10
                    };
                    for step in 0..count {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(if replay && step >= 20 {
                                8
                            } else {
                                150
                            }))
                            .await;
                        let _ = cx.update(|window, app| {
                            if replay {
                                SCROLL_STEP.store(
                                    step.saturating_sub(20),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                            }
                            let before = Instant::now();
                            window.simulate_next_frame(app);
                            window.refresh();
                            window.draw(app).clear(app);
                            if replay && step >= 20 {
                                samples.push(before.elapsed().as_micros());
                            }
                            if step + 1 == count {
                                if replay {
                                    samples.sort_unstable();
                                    eprintln!(
                                        "store draw us: n={} p50={} p95={} p99={} max={}",
                                        samples.len(),
                                        samples[160],
                                        samples[304],
                                        samples[316],
                                        samples[319]
                                    );
                                }
                                window
                                    .render_to_image()
                                    .unwrap()
                                    .save(format!("{name}.png"))
                                    .unwrap();
                                app.quit();
                            }
                        });
                    }
                })
                .detach();
                cx.new(|cx| {
                    let mut app = Launcher::new(focus, start);
                    if !cfg!(feature = "previews") {
                        let mut last = None;
                        cx.observe_window_bounds(w, move |_, w, _| {
                            let b = w.window_bounds();
                            let max = matches!(b, WindowBounds::Maximized(_));
                            let (WindowBounds::Windowed(rect) | WindowBounds::Maximized(rect)) = b
                            else {
                                return;
                            };
                            let state = (
                                [
                                    f32::from(rect.origin.x),
                                    f32::from(rect.origin.y),
                                    f32::from(rect.size.width),
                                    f32::from(rect.size.height),
                                ],
                                max,
                            );
                            if state.0[2] >= 918.
                                && state.0[3] >= 598.
                                && state.0[0] > -30000.
                                && last != Some(state)
                            {
                                last = Some(state);
                                let _ = std::fs::create_dir_all(library::data_path());
                                let _ = std::fs::write(
                                    library::data_path().join("window.json"),
                                    serde_json::to_vec(&state).unwrap(),
                                );
                            }
                        })
                        .detach();
                    }
                    if app.demo {
                        app.rt = runtime::Runtime::preview();
                        #[cfg(feature = "previews")]
                        {
                            app.region = library::Region::preview_market();
                        }
                        for (g, recent) in app.games.iter_mut().zip([530, 620, 238, 172, 108]) {
                            g.recent = recent;
                        }
                    } else {
                        app.games = library::catalog();
                        app.startup(cx);
                        #[cfg(not(feature = "previews"))]
                        if !cfg!(debug_assertions)
                            && !std::env::current_exe().ok().is_some_and(|p| {
                                p.file_stem()
                                    .is_some_and(|s| s.to_string_lossy().ends_with("-local"))
                            })
                            && !std::env::args().any(|a| a == "--measure")
                        {
                            app.rt.updater = update::watch(cx);
                        }
                    }
                    #[cfg(feature = "previews")]
                    if matches!(
                        app.snapshot.as_deref(),
                        Some("home" | "offers" | "tracking")
                    ) {
                        app.rt.prefs.top_nav = true;
                    }
                    #[cfg(feature = "previews")]
                    match app.snapshot.as_deref() {
                        Some(scene) if scene.starts_with("release-") => {
                            let n = scene[8..].parse::<usize>().unwrap();
                            let chart = library::network::major_releases("ua");
                            let id = chart[n].offer.id;
                            app.rt.shop = Some(library::network::Storefront {
                                region: app.region,
                                chart,
                                complete: true,
                                ..Default::default()
                            });
                            app.open_product(Product::Steam(id));
                        }
                        Some("topics" | "shelf") => {
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                            app.editing = app.snapshot.as_deref() == Some("topics");
                        }
                        Some("home-loved") => app.studio.home_tab = HomeTab::Loved,
                        Some("home-friends") => app.studio.home_tab = HomeTab::Friends,
                        Some("home-lower") => {
                            app.scroll = 760.;
                            app.target = 760.;
                        }
                        Some("product" | "buy-choice") => {
                            let i = app.index("cyberpunk");
                            let g = &mut app.games[i];
                            g.owned = false;
                            g.time = 0;
                            g.last.clear();
                            g.drive = '-';
                            g.trophies = None;
                            g.recent = 0;
                            app.demo = false;
                            // Exercise the same regional shop data as a product opened from search.
                            app.goto(P::Shop);
                            app.update_page(cx);
                            app.goto(P::Game(i));
                            app.update_page(cx);
                            if app.snapshot.as_deref() == Some("buy-choice") {
                                app.popup = D::Prices(i);
                            }
                        }
                        Some("library") => app.goto(P::Games),
                        Some("menu") => {
                            app.goto(P::Games);
                            app.studio.menu_at = (471., 258.);
                            app.studio.menu_more = true;
                            app.popup = D::Context(1);
                        }
                        Some("cyberpunk") => app.goto(P::Game(app.index("cyberpunk"))),
                        Some(
                            "dbd" | "witcher" | "cs2" | "cs2-dock" | "witcher-dock" | "deadlock"
                            | "wash" | "disks" | "localstats",
                        ) => {
                            let scene = app.snapshot.clone().unwrap();
                            let key = match scene.as_str() {
                                "disks" | "wash" => "cyberpunk",
                                "localstats" => "alan-wake",
                                _ => scene.trim_end_matches("-dock"),
                            };
                            let id = app.index(key);
                            if scene == "dbd" {
                                app.games[id].store = Store::Epic;
                                app.games[id].owned = false;
                            }
                            if scene == "localstats" {
                                let p = app
                                    .rt
                                    .prefs
                                    .played
                                    .entry(app.games[id].uid.clone())
                                    .or_default();
                                p.record(library::now() - 86400, 5840, true);
                                p.record(library::now(), 2392, true);
                            }
                            if scene == "deadlock" && app.rt.contacts.len() > 1 {
                                app.rt.contacts[1]
                                    .played
                                    .insert(format!("steam:{}", app.games[id].steam), 95);
                            }
                            app.goto(P::Game(id));
                            if scene == "wash" || scene.ends_with("-dock") {
                                app.scroll = 440.;
                                app.target = 440.;
                            }
                            if scene == "disks" {
                                app.rt.steam_drives.insert(
                                    'C',
                                    (r"C:\Program Files (x86)\Steam".into(), 177 << 30),
                                );
                                app.rt
                                    .steam_drives
                                    .insert('D', (r"D:\SteamLibrary".into(), 521 << 30));
                                app.popup = D::InstallDisk(id);
                            }
                        }
                        Some("settings") => app.goto(P::Settings),
                        Some("credits") => {
                            app.goto(P::Settings);
                            app.target = 900.;
                            app.scroll = 900.;
                        }
                        Some("docs-shop") => {
                            app.rt.prefs.top_nav = false;
                            app.goto(P::Shop);
                        }
                        Some("flight-icon") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Games);
                            let width = f32::from(w.viewport_size().width);
                            let side = sidebar_width(width);
                            app.open_game(
                                app.index("alan-wake"),
                                [12. - side - page_padding(width - side), 51., 20., 20.],
                            );
                            app.studio.freeze = Some(0.33);
                        }
                        Some("transfer-game" | "compact-transfer" | "transfer-wait") => {
                            let i = app.index("deadlock");
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Game(i));
                            let g = &app.games[i];
                            let mut t = library::downloads::Transfer::pending(
                                g.sources
                                    .first()
                                    .map(|s| s.target.clone())
                                    .unwrap_or(Target::Steam(g.steam)),
                                g.title.clone(),
                                None,
                            );
                            t.requested = None;
                            t.phase = library::downloads::Phase::Downloading;
                            t.total = 585703200;
                            if app.snapshot.as_deref() != Some("transfer-wait") {
                                t.done = 260000000;
                            }
                            app.rt.transfers.push(t);
                        }
                        Some(
                            "flight-home" | "flight-library" | "flight-return" | "flight-store",
                        ) => {
                            let mode = app.snapshot.clone().unwrap();
                            app.rt.prefs.top_nav = true;
                            let width = f32::from(w.viewport_size().width);
                            let height = f32::from(w.viewport_size().height) - view::TOP_NAV;
                            let pad = page_padding(width);
                            let full = width - pad * 2.;
                            let (game, origin) = if mode == "flight-home" {
                                (app.current(), view::home::hero_bounds(full, height, 0.))
                            } else if mode == "flight-store" {
                                app.goto(P::Shop);
                                (
                                    app.spotlight().unwrap_or(0),
                                    [
                                        -pad,
                                        0.,
                                        width,
                                        (width * 0.317)
                                            .clamp(330., (height * 0.465).clamp(351., 540.)),
                                    ],
                                )
                            } else {
                                app.goto(P::Games);
                                let area = width - sidebar_width(width);
                                let inner = area - 2. * page_padding(area);
                                let gap = (inner * 0.012).clamp(14., 21.).floor();
                                let cw =
                                    (inner + gap) / (inner / 175.).floor().clamp(4., 10.) - gap;
                                (app.index("cyberpunk"), [0., 247., cw, (cw * 1.5).round()])
                            };
                            app.open_game(game, origin);
                            if mode == "flight-return" {
                                app.studio.progress = 1.;
                                app.go_back();
                            }
                            app.studio.freeze =
                                Some(if mode == "flight-home" { 0.31 } else { 0.42 });
                        }
                        Some("patches") => {
                            app.goto(P::Games);
                            for g in app
                                .games
                                .iter()
                                .filter(|g| g.owned && g.installed())
                                .take(3)
                            {
                                let mut t = library::downloads::Transfer::pending(
                                    g.sources
                                        .first()
                                        .map(|s| s.target.clone())
                                        .unwrap_or(Target::Steam(g.steam)),
                                    g.title.clone(),
                                    None,
                                );
                                t.phase = library::downloads::Phase::Update;
                                app.rt.transfers.push(t);
                            }
                        }
                        Some(
                            "glass" | "glass-game" | "glass-dock" | "library-news" | "docs-library"
                            | "friends-shelf" | "home-gift",
                        ) => {
                            let mode = app.snapshot.clone().unwrap();
                            app.rt.prefs.top_nav = true;
                            app.rt.name = "дич".into();
                            if mode == "docs-library" {
                                app.rt.name = "Player".into();
                            }
                            if mode == "library-news" || mode == "docs-library" {
                                app.goto(P::Games);
                                for g in app.games.iter().filter(|g| g.owned) {
                                    if let Some(&(title, date, _)) = steam_data::news(g.key).first()
                                    {
                                        app.rt.feed.insert(
                                            g.uid.clone(),
                                            library::network::Story {
                                                timestamp: 0,
                                                title: title.into(),
                                                date: date.into(),
                                                link: String::new(),
                                                image: None,
                                            },
                                        );
                                    }
                                }
                            } else if mode == "home-gift" {
                                let (epic, _) = library::network::free_games(app.region);
                                app.rt.shop = Some(library::network::Storefront {
                                    epic,
                                    complete: true,
                                    ..Default::default()
                                });
                                app.scroll = 600.;
                                app.target = 600.;
                            } else if mode == "friends-shelf" {
                                for (n, f) in app.rt.contacts.iter_mut().enumerate() {
                                    f.played.insert(
                                        format!("steam:{}", [730, 1422450, 252490][n % 3]),
                                        60,
                                    );
                                }
                                app.scroll = 1550.;
                                app.target = 1550.;
                            } else if mode != "glass" {
                                app.goto(P::Game(app.index("deadlock")));
                                if mode == "glass-dock" {
                                    app.scroll = 560.;
                                    app.target = 560.;
                                }
                            }
                        }
                        Some("upper" | "compact-upper" | "upper-account") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Games);
                            if app.snapshot.as_deref() == Some("upper-account") {
                                app.popup = D::Account;
                            }
                        }
                        Some("filters") => {
                            app.goto(P::Games);
                            app.popup = D::Filters;
                        }
                        Some("gtav" | "fortnite" | "home-epic") => {
                            let gta = app.snapshot.as_deref() == Some("gtav");
                            let report = library::Sources::detect().scan();
                            if let Some(mut g) = report.games.into_iter().find(|g| {
                                if gta {
                                    g.steam == 3240220
                                } else {
                                    g.title == "Fortnite"
                                }
                            }) {
                                g.time = 0;
                                g.last.clear();
                                g.trophies = None;
                                if app.snapshot.as_deref() == Some("home-epic") {
                                    g.stamp = 0;
                                    g.time = 36;
                                    g.last = "36 мин назад".into();
                                    app.games.insert(1, g);
                                } else {
                                    app.games.push(g);
                                    app.demo = false;
                                    app.rt.drives = report.drives;
                                    app.goto(P::Game(app.games.len() - 1));
                                }
                            }
                        }
                        Some("filegame") => {
                            app.demo = false;
                            app.popup = D::Add;
                            app.input.clear();
                        }
                        Some("related") => {
                            app.goto(P::Game(app.index("deadlock")));
                            app.scroll = 1100.;
                            app.target = 1100.;
                        }
                        Some("tracking") => {
                            app.rt.updater.state = update::State::Downloading("v1.0.0".into(), 57);
                            use library::downloads::{Phase, Transfer};
                            for (name, phase, disk) in [
                                ("cyberpunk", Phase::Downloading, 'D'),
                                ("dbd", Phase::Paused, 'C'),
                                ("witcher", Phase::Waiting, 'D'),
                            ] {
                                let g = &app.games[app.index(name)];
                                let mut t = Transfer::pending(
                                    Target::Steam(g.steam),
                                    g.title.clone(),
                                    Some(disk),
                                );
                                t.phase = phase;
                                if phase != Phase::Waiting {
                                    t.done = 14_150_000_000;
                                    t.total = 34_000_000_000;
                                    t.requested = None;
                                }
                                if phase == Phase::Downloading {
                                    t.speed = 26_000_000;
                                }
                                app.rt.transfers.push(t);
                            }
                            app.goto(P::Downloads);
                        }
                        Some("downloads") => {
                            app.rt.transfers =
                                library::downloads::snapshot(&library::Sources::detect());
                            let report = library::scan_for_preview();
                            for game in report.games.into_iter().filter(|g| {
                                app.rt
                                    .transfers
                                    .iter()
                                    .any(|t| t.target == Target::Steam(g.steam))
                            }) {
                                app.games.push(game);
                            }
                            app.goto(P::Downloads);
                        }
                        Some("showcase") => {
                            let report = library::scan_for_preview();
                            for g in report
                                .games
                                .into_iter()
                                .filter(|g| !report.hidden_steam.contains(&g.steam))
                            {
                                if let Some(game) = app.games.iter_mut().find(|f| f.key == g.key) {
                                    game.awards = g.awards;
                                }
                            }
                            app.goto(P::Showcase);
                        }
                        Some("lookup" | "dual") => {
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                            app.store_query = if app.snapshot.as_deref() == Some("lookup") {
                                "Alan Wake 2"
                            } else {
                                "Cyberpunk 2077"
                            }
                            .into();
                            app.lookup(cx);
                        }
                        Some(
                            "deals" | "compact-store" | "compact-offers" | "epicdeals" | "campaign"
                            | "scrolltest" | "storelive" | "chart-mid" | "chart-edge"
                            | "offers-mid" | "offers2" | "football" | "offers" | "personal"
                            | "tops" | "categories",
                        ) => {
                            if app.snapshot.as_deref() == Some("tops") {
                                app.studio.market_tab = 1;
                            }
                            let deals = app.snapshot.as_deref() == Some("offers");
                            let epic = app.snapshot.as_deref() == Some("epicdeals");
                            let campaign = epic || app.snapshot.as_deref() == Some("campaign");
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                            if campaign {
                                app.goto(P::Sale(if epic { Store::Epic } else { Store::Steam }));
                            }
                            app.scroll = if deals {
                                1375.
                            } else if campaign || app.snapshot.as_deref() == Some("deals") {
                                0.
                            } else {
                                910.
                            };
                            app.target = app.scroll;
                        }
                        Some("chart") => {
                            app.goto(P::Shop);
                            app.scroll = 990.;
                            app.target = 990.;
                        }
                        Some("store2") => {
                            app.goto(P::Shop);
                            app.scroll = 1140.;
                            app.target = 1140.;
                        }
                        Some("store3") => {
                            app.goto(P::Shop);
                            app.scroll = 1700.;
                            app.target = 1700.;
                        }
                        Some("discover") => app.goto(P::Shop),
                        Some("shelves") => {
                            app.goto(P::Games);
                            app.studio.rearrange = false;
                        }
                        Some("kcd") => app.goto(P::Game(6)),
                        Some("sticky") => {
                            app.goto(P::Game(0));
                            app.scroll = 510.;
                            app.target = 510.;
                        }
                        Some("recommend") => {
                            app.scroll = 700.;
                            app.target = 700.;
                        }
                        Some("morph") => {
                            app.open_game(1, [50., 628., 169., 254.]);
                            app.studio.freeze = Some(0.39);
                        }

                        Some("game") => app.goto(P::Game(0)),
                        Some("local") => app.goto(P::Game(5)),
                        Some("shop" | "marks" | "compact-marks") => app.goto(P::Shop),
                        Some("storage") => app.goto(P::Storage),
                        Some("friends") => app.goto(P::Friends),
                        Some("stats") => app.goto(P::Stats),
                        Some("folder-editor" | "folder-list" | "compact-list") => {
                            app.goto(P::Games);
                            app.list = true;
                            for s in &mut app.studio.shelves {
                                s.folded = s.special != 0 || s.name != "Кооператив";
                                s.expansion = if s.folded { 0. } else { 1. };
                            }
                            if app.snapshot.as_deref() == Some("folder-editor") {
                                app.popup = D::FolderContents(2);
                            }
                        }
                        Some("list") => {
                            app.goto(P::Games);
                            app.list = true
                        }
                        Some("blur") => {
                            app.goto(P::Game(0));
                            app.scroll = 195.;
                            app.target = 195.;
                            app.tint = true;
                        }
                        Some("add") => {
                            app.act(A::Show(D::Add), cx);
                            app.input = "Alan-Wake-II".into()
                        }
                        _ => {}
                    }
                    let _ = (&mut app, cx);
                    app
                })
            })
            .detach_and_log_err(cx);
            if !cfg!(feature = "previews") {
                cx.activate(true);
            }
        });
    Ok(())
}

#[cfg(all(test, feature = "previews"))]
mod interaction_tests;

fn restore_window(cx: &App) -> Option<WindowBounds> {
    if cfg!(feature = "previews") {
        return None;
    }
    let ([x, y, w, h], max): ([f32; 4], bool) =
        serde_json::from_slice(&std::fs::read(library::data_path().join("window.json")).ok()?)
            .ok()?;
    let screen = cx
        .displays()
        .into_iter()
        .map(|d| d.visible_bounds())
        .max_by_key(|r| {
            let dx = f32::from(r.origin.x);
            let dy = f32::from(r.origin.y);
            (((dx + f32::from(r.size.width)).min(x + w) - dx.max(x)).max(0.)
                * ((dy + f32::from(r.size.height)).min(y + h) - dy.max(y)).max(0.))
                as i64
        })?;
    let (a, b, sw, sh) = (
        f32::from(screen.origin.x),
        f32::from(screen.origin.y),
        f32::from(screen.size.width),
        f32::from(screen.size.height),
    );
    let (w, h) = (w.max(920.).min(sw), h.max(600.).min(sh));
    let rect = Bounds::new(
        point(px(x.max(a).min(a + sw - w)), px(y.max(b).min(b + sh - h))),
        size(px(w), px(h)),
    );
    Some(if max {
        WindowBounds::Maximized(rect)
    } else {
        WindowBounds::Windowed(rect)
    })
}
