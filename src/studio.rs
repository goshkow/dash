use super::*;
use std::sync::Arc;
pub const LANDING: [(Page, &str); 6] = [
    (P::Home, "Главная"),
    (P::Games, "Библиотека"),
    (P::Shop, "Магазин"),
    (P::Friends, "Друзья"),
    (P::Storage, "Хранилище"),
    (P::Stats, "Статистика"),
];

#[derive(Clone, Copy)]
pub enum GameAction {
    Launch,
    Cancel,
    Hide,
    Restore,
    Private,
    Files,
    Client,
    Properties,
    Remove,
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
        Link::Store => format!("steam://store/{id}"),
        Link::Epic => "com.epicgames.launcher://store/collection/most-played".into(),
        Link::Dlc => format!("steam://openurl/https://store.steampowered.com/dlc/{id}/"),
        Link::Hub => format!("steam://openurl/https://steamcommunity.com/app/{id}"),
        Link::Guides => format!("steam://openurl/https://steamcommunity.com/app/{id}/guides/"),
        Link::News(post) => {
            format!("steam://openurl/https://store.steampowered.com/news/app/{id}/view/{post}")
        }
        Link::Achievements => {
            format!("steam://openurl/https://steamcommunity.com/stats/{id}/achievements/")
        }
        Link::New => "steam://openurl/https://store.steampowered.com/explore/new/".into(),
    }
}

#[derive(Clone, Copy)]
pub enum Route {
    Epic(usize),
    Steam(u32),
    Article(u32, usize),
    Storage(usize),
    Community(usize),
    Friends,
    Deals,
    Key,
    Games,
    Publisher(usize),
    Free(usize),
}
#[derive(Clone, Copy)]
pub enum Product {
    Steam(u32),
    Epic(usize),
    Free(usize),
    Search(usize),
}
#[derive(Clone, Copy)]
pub enum Cmd {
    Sync,
    Pick,
    ConnectEpic,
    External(Route),
    NextMarket,
    SaleSort(usize),
    SaleDiscount(u32),
    RefreshStore,
    MarketTab(usize),
    Product(Product),
    ProductAt(Product, [f32; 4]),
    Tag(u32),
    Transfer(usize),
    AskCancel(usize),
    ConfirmCancel,
    ConfirmSteam(bool),
    ToggleArt,
    UpdateAndPlay(u32),
    DownloadClient(Store, bool),
    OwnProfile,
    SelectSource(usize, usize, bool),
    InstallDisk(usize, char),
    Primary(usize, usize),
    Forget(usize),
    Open(usize, [f32; 4]),
    Game(usize, GameAction),
    StartPage,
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

pub struct Studio {
    pub news_cursor: usize,
    pub news_motion: PageMotion,
    pub nav: [f32; 5],
    pub flat_mix: f32,
    pub browser_scroll: f32,
    pub browser_target: f32,
    pub browser_speed: f32,
    pub browser_folded: std::collections::HashSet<usize>,
    pub browser_grab: Option<(f32, f32, f32)>,
    pub home_tab: HomeTab,
    pub rim: f32,
    pub origin: Option<[f32; 4]>,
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
    pub catalog_limit: usize,
    pub chart: usize,
    pub chart_motion: PageMotion,
    pub deals_motion: PageMotion,
    pub tab_enter: f32,
    pub filter_enter: f32,
    pub banner_dir: f32,
    pub store_hover: Option<u64>,
    pub store_reveal: std::collections::HashMap<u64, f32>,
    pub market: usize,
    pub sale_sort: usize,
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
            menu_more: false,
            skip_art: false,
            menu_at: (0., 0.),
            create_for: None,
            deals_page: 0,
            from_search: false,
            explore: None,
            catalog_limit: 5,
            chart: 0,
            home_tab: Default::default(),
            news_cursor: 0,
            news_motion: PageMotion::default(),
            nav: [1., 0., 0., 0., 0.],
            flat_mix: 0.,
            browser_scroll: 0.,
            browser_target: 0.,
            browser_speed: 0.,
            browser_folded: Default::default(),
            browser_grab: None,
            rim: 0.,
            origin: None,
            inset: [0.; 2],
            picked_shelf: Default::default(),
            landing: Default::default(),
            home_motion: Default::default(),
            chart_motion: PageMotion::default(),
            deals_motion: PageMotion::default(),
            tab_enter: 1.,
            filter_enter: 1.,
            banner_dir: 1.,
            store_hover: None,
            store_reveal: Default::default(),
            market: 0,
            sale_sort: 0,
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

impl Launcher {
    pub fn command(&mut self, cmd: Cmd, cx: &mut Cx) {
        let st = &mut self.studio;
        if self.motion
            && matches!(
                cmd,
                Cmd::MarketTab(_) | Cmd::Tag(_) | Cmd::SaleSort(_) | Cmd::SaleDiscount(_)
            )
        {
            st.tab_enter = 0.;
        }
        match cmd {
            Cmd::Open(id, origin) => self.open_game(id, origin),
            Cmd::Sync => self.sync(cx),
            Cmd::Pick => self.pick(cx),
            Cmd::ConnectEpic => self.connect_epic(cx),
            Cmd::External(route) => self.browse_external(route, cx),
            Cmd::InstallDisk(i, disk) => {
                if self.popup == D::InstallDisk(i) {
                    self.begin_install(i, Some(disk), cx);
                }
            }
            Cmd::SelectSource(i, n, install) => {
                self.popup = D::None;
                if self.games[i].sources.get(n).is_some() {
                    library::select(&mut self.games[i], n);
                    if install {
                        self.execute_selected(i, cx)
                    } else {
                        self.goto(P::Game(i));
                    }
                }
            }
            Cmd::ProductAt(product, from) => {
                self.studio.origin = Some(from);
                self.open_product(product);
                self.studio.origin = None;
            }
            Cmd::Product(product) => self.open_product(product),
            Cmd::Primary(i, n) => {
                let g = &mut self.games[i];
                library::select(g, n);
                self.rt.prefs.primary.remove(&g.uid);
                self.rt
                    .prefs
                    .preferred
                    .insert(g.uid.clone(), g.sources[0].target.clone());
                self.popup = D::None;
            }
            Cmd::Forget(i) => {
                let g = &self.games[i];
                if let Some(Launch {
                    target: Target::File(file),
                    ..
                }) = g.sources.first()
                {
                    self.rt.prefs.shortcuts.retain(|(_, f)| f != file);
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
            Cmd::Tag(tag) => {
                st.catalog_limit = 5;
                st.market_tab = 0;
                st.tag = if st.tag == Some(tag) { None } else { Some(tag) };
            }
            Cmd::Transfer(index) => self.control_transfer(index, cx),
            Cmd::AskCancel(n) => {
                if let Some(t) = self.rt.transfers.get(n).filter(|t| t.cancellable()) {
                    self.rt.cancel_download = Some((t.target.clone(), t.title.clone()));
                    self.popup = D::CancelDownload;
                }
            }
            Cmd::ConfirmCancel => self.cancel_download(cx),
            Cmd::ConfirmSteam(remember) => {
                let D::SteamConfirm(id, request) = self.popup else {
                    return;
                };
                self.popup = D::None;
                self.rt.prefs.steam_commands = true;
                match request {
                    SteamRequest::Update => {
                        if let Some(n) = self.rt.transfers.iter().position(|t| {
                            t.target == Target::Steam(id)
                                && matches!(
                                    t.phase,
                                    library::downloads::Phase::Queued
                                        | library::downloads::Phase::Paused
                                        | library::downloads::Phase::Update
                                )
                        }) {
                            self.control_transfer(n, cx);
                        }
                    }
                    SteamRequest::Play => self.command(Cmd::UpdateAndPlay(id), cx),
                    SteamRequest::Install(disk) => {
                        if let Some(i) = self.games.iter().position(|g| {
                            g.sources
                                .first()
                                .is_some_and(|s| s.target == Target::Steam(id))
                                && !self.hidden(g)
                        }) {
                            self.begin_install(i, disk, cx);
                        }
                    }
                }
                self.rt.prefs.steam_commands = remember;
                if remember {
                    self.save();
                }
            }
            Cmd::ToggleArt => st.skip_art = !st.skip_art,
            Cmd::UpdateAndPlay(id) => {
                if self.rt.transfers.iter().any(|t| {
                    t.target == Target::Steam(id) && t.phase == library::downloads::Phase::Update
                }) && !self.rt.blocked_apps.contains(&id)
                {
                    if !self.rt.prefs.steam_commands {
                        self.popup = D::SteamConfirm(id, SteamRequest::Play);
                        cx.notify();
                        return;
                    }
                    self.open_link(format!("steam://run/{id}"), cx);
                    self.wake_transfers();
                }
            }
            Cmd::OwnProfile => {
                if self.rt.user != 0 {
                    self.open_link(
                        format!(
                            "steam://openurl/https://steamcommunity.com/profiles/{}",
                            self.rt.user
                        ),
                        cx,
                    );
                }
            }
            Cmd::DownloadClient(store, settings) => {
                let url = match (store, settings) {
                    (Store::Steam, true) => "steam://settings/downloads",
                    (Store::Steam, false) => "steam://open/downloads",
                    (Store::Epic, true) => "com.epicgames.launcher://settings",
                    _ => "com.epicgames.launcher://library",
                };
                self.open_link(url.to_owned(), cx);
            }
            Cmd::Game(i, action) => self.game_action(i, action, cx),
            Cmd::StartPage => {
                self.rt.prefs.start_page =
                    (self.rt.prefs.start_page.min(LANDING.len() - 1) + 1) % LANDING.len()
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
            Cmd::Explore(index) => {
                st.explore = index;
                self.editing = true;
                self.scroll = 0.;
                self.target = 0.;
                if self.motion {
                    st.tab_enter = 0.;
                }
            }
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
        let (page, offset, anchor) = self.history.pop().unwrap_or((P::Home, 0., None));
        // Reverse from the last presented pose, including its momentum.
        let (progress, velocity) = self
            .studio
            .flight
            .filter(|f| !f.closing)
            .map_or((1., 0.), |_| {
                (self.studio.progress, self.studio.flight_velocity)
            });
        self.studio.cancel_motion();
        self.studio.backward = true;
        if let (P::Game(game), Some(from)) = (self.page, anchor) {
            if self.motion && progress > 0. {
                self.studio.flight = Some(Flight {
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
        self.page = page;
        if page == P::Shop && self.studio.from_search {
            self.editing = true;
            self.studio.from_search = false;
        }
        self.scroll = offset;
        self.target = offset;
    }

    pub fn spotlights(&self) -> Vec<usize> {
        if !self.demo && self.rt.shop.as_ref().is_some_and(|p| p.complete) {
            self.rt
                .spotlight_ids
                .get_or_init(|| self.rank_spotlights())
                .clone()
        } else {
            self.rank_spotlights()
        }
    }
    pub fn prepare_spotlights(&mut self, shop: &library::network::Storefront) {
        if self.demo {
            return;
        }
        let day = library::now() / 14400 ^ self.rt.user;
        let mut seen = std::collections::HashSet::new();
        let mut picks = shop
            .best
            .iter()
            .chain(&shop.offers)
            .chain(&shop.new)
            .chain(&shop.sale)
            .filter(|o| {
                o.id > 0
                    && seen.insert(o.id)
                    && !self.blocked(o.id, &o.name)
                    && !self.games.iter().any(|g| {
                        (g.steam == o.id || g.matches_name(&o.name))
                            && (g.owned || self.hidden(g) || self.rt.prefs.private.contains(&g.uid))
                    })
            })
            .collect::<Vec<_>>();
        picks.sort_by_cached_key(|o| {
            std::cmp::Reverse(
                shop.weight(o) * 4
                    + o.sale as i32
                    + ((day ^ o.id as u64).wrapping_mul(11400714819323198485) >> 58) as i32,
            )
        });
        for o in picks.into_iter().take(6) {
            let i = library::index(
                &mut self.games,
                o.id,
                &o.name,
                Store::Steam,
                format!("store:steam:{}", o.id),
            );
            let g = &mut self.games[i];
            g.tags.clone_from(&o.tags);
            if g.key == "custom" {
                g.key = art::register(format!("steam-{}", o.id), Default::default());
            }
        }
    }
    fn rank_spotlights(&self) -> Vec<usize> {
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
        if !self.demo {
            ids.retain(|&i| !self.games[i].owned);
            ids.sort_by_cached_key(|&i| {
                (self.games[i].steam as u64 ^ self.rt.user ^ (library::now() / 14400))
                    .wrapping_mul(11400714819323198485)
            });
            if let Some(shop) = self.rt.shop.as_ref().filter(|s| s.complete) {
                ids.extend((24..self.games.len()).filter(|&i| {
                    let g = &self.games[i];
                    !g.owned
                        && g.steam != 0
                        && !self.hidden(g)
                        && !self.rt.prefs.private.contains(&g.uid)
                }));
                let day = library::now() / 14400 ^ self.rt.user;
                let mut ranks = vec![0; self.games.len()];
                for o in shop.listings() {
                    if let Some(&i) = ids.iter().find(|&&i| self.games[i].steam == o.id) {
                        let weight = shop.weight(o);
                        ranks[i] = weight * 4
                            + o.sale as i32
                            + if self.games[i].owned { 0 } else { 70 }
                            + ((day ^ o.id as u64).wrapping_mul(11400714819323198485) >> 58) as i32;
                    }
                }
                ids.sort_by_key(|&i| std::cmp::Reverse(ranks[i]));
                let count = ids.iter().take(4).take_while(|&&i| ranks[i] > 0).count();
                if count > 1 {
                    ids.swap(0, day as usize % count);
                }
            }
        }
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
        assert_eq!(url(730, Link::Store), "steam://store/730");
        assert!(url(1771300, Link::Dlc).ends_with("/dlc/1771300/"));
        assert!(url(730, Link::Hub).ends_with("/app/730"));
        assert!(url(730, Link::News(123)).ends_with("/730/view/123"));
    }
}
