//! Native Steam Community lists. The game list belongs to the current
//! session and is never imported as ownership into the DASH library.
mod reading;
use super::{
    badges, community::Activity, games, guides, recommendations, Cx, Launcher, Visit, D, P,
};
use dash_cm::discovery::Discovery;
pub(crate) use reading::Reading;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
const PER_PAGE: usize = 24;
const OFFLINE: &str = "Для просмотра игр нужно подключение к Steam";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Activity,
    Badges,
    Games,
    Guides,
    Reviews,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sort {
    Time,
    Recent,
    Name,
}
#[derive(Clone, Copy)]
pub(crate) enum Action {
    Retry,
    Step(bool),
    Sort(Sort),
    Game(u32),
    Review(u32),
    Guide(u64),
    Library,
}
pub(crate) enum Data {
    Badges(badges::Page),
    Games(Vec<games::Item>),
    Reviews(recommendations::Page),
    Guides(guides::Page),
}

pub(crate) struct State {
    visit: Visit,
    session: Option<Discovery>,
    profile_y: f32,
    // The badge in a recent game opens the collection above that activity page.
    activity_parent: Option<Box<State>>,
    pub activity_filtered: bool,
    pub kind: Kind,
    pub number: u32,
    pub reading: Option<Reading>,
    pub expanded: HashSet<u32>,
    review_offsets: HashMap<u32, f32>,
    pub review_layout: RefCell<HashMap<u32, (u32, usize)>>,
    pub sort: Sort,
    pub ticket: u64,
    pub result: Option<Result<Data, &'static str>>,
    task: Option<gpui::Task<()>>,
}

impl State {
    fn new(visit: Visit, kind: Kind, profile_y: f32) -> Self {
        Self {
            visit,
            kind,
            profile_y,
            activity_parent: None,
            activity_filtered: false,
            number: 1,
            reading: None,
            expanded: HashSet::new(),
            review_offsets: HashMap::new(),
            review_layout: RefCell::default(),
            sort: Sort::Time,
            session: None,
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            result: None,
            task: None,
        }
    }

    fn start(&self) -> usize {
        self.number.saturating_sub(1) as usize * PER_PAGE
    }
    pub fn games(&self) -> &[games::Item] {
        let Some(Ok(Data::Games(rows))) = &self.result else {
            return &[];
        };
        let start = self.start().min(rows.len());
        &rows[start..(start + PER_PAGE).min(rows.len())]
    }
    pub(super) fn review(&self, app: u32) -> Option<&recommendations::Item> {
        let Some(Ok(Data::Reviews(p))) = &self.result else {
            return None;
        };
        p.items.iter().find(|r| r.app == app)
    }
    pub fn can_step(&self, next: bool) -> bool {
        if self.reading.is_some() {
            return false;
        }
        if !next {
            return self.result.is_some() && self.number > 1;
        }
        match &self.result {
            Some(Ok(Data::Games(items))) => self.start() + PER_PAGE < items.len(),
            Some(Ok(Data::Guides(p))) => p.more && self.number < super::gallery::MAX_PAGE,
            Some(Ok(Data::Reviews(p))) => p.more && self.number < super::gallery::MAX_PAGE,
            Some(Ok(Data::Badges(p))) => p.more && self.number < super::gallery::MAX_PAGE,
            _ => false,
        }
    }

    fn order(&mut self, sort: Sort) {
        use std::cmp::Reverse;
        let Some(Ok(Data::Games(rows))) = &mut self.result else {
            return;
        };
        if self.kind == Kind::Activity {
            return;
        }
        self.sort = sort;
        self.number = 1;
        rows.sort_by_cached_key(|row| {
            let priority = match sort {
                Sort::Time => (row.minutes, row.recent, row.last),
                Sort::Recent => (row.recent, None, row.last),
                Sort::Name => (None, None, 0),
            };
            (Reverse(priority), row.title.to_lowercase(), row.app)
        });
    }

    fn prepare_icons(&self) {
        for row in self.games() {
            if !row.icon.is_empty() {
                crate::art::remember_steam_icon(row.app, &row.icon);
            }
        }
    }

    fn for_return(mut self) -> Option<Self> {
        // The public cards can already be clicked while Steam loads the extended list.
        // Its task belongs to the old ticket and cannot complete after navigation.
        if self.kind == Kind::Activity && self.result.is_none() {
            self.task = None;
            self.result = Some(Err("Загрузка истории игр прервана"));
        }
        if let Some(reader) = self.reading.as_mut().filter(|r| r.text.is_none()) {
            self.task = None;
            reader.text = Some(Err("Загрузка руководства прервана"));
        }
        (self.result.is_some() || self.reading.is_some()).then_some(self)
    }
}

// Keep Community's featured games first, in exactly the published order.
// Ownership or all-time minutes alone do not establish when someone played.
fn order_activity(rows: &mut Vec<games::Item>, feed: &[Activity], now: u64) {
    let position = |app| feed.iter().position(|g| g.app == app).unwrap_or(feed.len());
    rows.retain_mut(|g| {
        if g.last > now {
            g.last = 0;
        }
        position(g.app) < feed.len() || g.last > 0 || g.recent.unwrap_or_default() > 0
    });
    rows.sort_unstable_by_key(|g| (position(g.app), std::cmp::Reverse(g.last), g.app));
}

impl Launcher {
    pub(crate) fn showcase_shelf(
        &self,
        section: super::showcases::Kind,
        visible: &dyn Fn(u32, &str) -> bool,
    ) -> Option<(u64, Kind)> {
        use super::showcases::Kind as Section;
        let kind = match section {
            Section::Badges => Kind::Badges,
            Section::Review => Kind::Reviews,
            Section::Guide | Section::Guides => Kind::Guides,
            Section::FavoriteGame | Section::GameCollector | Section::Completionist => Kind::Games,
            Section::Replay => Kind::Activity,
            _ => return None,
        };
        let visit = self.shelf_visit(kind)?;
        if kind == Kind::Activity
            && !self
                .rt
                .decorations
                .get(visit.friend)?
                .public
                .activity
                .iter()
                .any(|game| visible(game.app, &game.title))
        {
            return None;
        }
        Some((visit.friend, kind))
    }

    fn shelf_visit(&self, kind: Kind) -> Option<Visit> {
        let (visit, data) = self.public_profile_visit()?;
        let p = &data.public;
        match kind {
            Kind::Badges => Some(visit),
            Kind::Activity if !p.activity.is_empty() => Some(visit),
            Kind::Guides
                if p.stats
                    .iter()
                    .any(|r| r.label == "Руководства" && r.value > 0)
                    || data.showcases.iter().any(|section| {
                        matches!(
                            section.kind,
                            super::showcases::Kind::Guide | super::showcases::Kind::Guides
                        )
                    }) =>
            {
                Some(visit)
            }
            Kind::Reviews if p.stats.iter().any(|r| r.label == "Обзоры" && r.value > 0) => {
                Some(visit)
            }
            Kind::Games if p.stats.iter().any(|r| r.label == "Игры" && r.value > 0) => {
                Some(visit)
            }
            _ => None,
        }
    }

    fn shelf_session(&self, s: &State) -> bool {
        if !self.visit_matches(s.visit) {
            return false;
        }
        if !matches!(s.kind, Kind::Games | Kind::Activity) {
            return true;
        }
        match (&s.session, &self.rt.steam.discovery) {
            (Some(a), Some(b)) => {
                a.same_session(b)
                    && Some(self.rt.user) == s.visit.account
                    && self.rt.profile_key == self.rt.selected_profile_key()
                    && !self.rt.loading
            }
            (None, _) => {
                matches!(s.result, Some(Err(_)))
                    || (cfg!(any(test, feature = "previews")) && self.demo)
            }
            _ => false,
        }
    }

    pub(crate) fn profile_shelf(&self) -> Option<&State> {
        let s = self.rt.decorations.shelf.as_ref()?;
        (self.shelf_visit(s.kind) == Some(s.visit)
            && self.shelf_session(s)
            && self.guide_current(s))
        .then_some(s)
    }

    pub(super) fn reconcile_shelf(&mut self) {
        if self.profile_shelf().is_none() {
            self.rt.decorations.shelf = None;
        }
        let pending = &self.rt.decorations.shelf_returns;
        if !pending.is_empty() {
            let count = self
                .history
                .iter()
                .filter(|(p, _, _)| matches!(p, P::Showcase | P::SteamProfile))
                .count();
            let stale = pending.len().saturating_sub(count);
            self.rt.decorations.shelf_returns.drain(..stale);
            for i in 0..self.rt.decorations.shelf_returns.len() {
                if self.rt.decorations.shelf_returns[i]
                    .as_ref()
                    .is_some_and(|(_, s)| !self.shelf_session(s))
                {
                    self.rt.decorations.shelf_returns[i] = None;
                }
            }
        }
    }

    pub(super) fn remember_shelf(&mut self) {
        self.reconcile_shelf();
        let state = self.rt.decorations.shelf.take().and_then(State::for_return);
        let returns = &mut self.rt.decorations.shelf_returns;
        // Bound memory independently of the size of the library. Keep empty
        // slots so a nested visit can never restore another person's list.
        let mut kept = usize::from(state.is_some());
        for slot in returns.iter_mut().rev() {
            if slot.is_some() {
                kept += 1;
                if kept > 4 {
                    *slot = None;
                }
            }
        }
        returns.push_back(state.map(|s| (self.page, Box::new(s))));
    }

    pub(crate) fn open_profile_shelf(&mut self, id: u64, kind: Kind, cx: &mut Cx) {
        if self.popup != D::None || self.profile_gallery().is_some() {
            return;
        }
        let Some(visit) = self.shelf_visit(kind).filter(|v| v.friend == id) else {
            return;
        };
        let mut state = State::new(visit, kind, self.scroll);
        if let Some(parent) = self.profile_shelf() {
            if parent.kind != Kind::Activity || kind != Kind::Badges {
                return;
            }
            state.activity_parent = self
                .rt
                .decorations
                .shelf
                .take()
                .and_then(State::for_return)
                .map(Box::new);
        }
        self.load_shelf(state, false, cx);
    }

    fn load_shelf(&mut self, mut state: State, back: bool, cx: &mut Cx) {
        let (subject, kind, page, ticket) =
            (state.visit.friend, state.kind, state.number, state.ticket);
        if !self.demo && !cfg!(any(test, feature = "previews")) {
            let task =
                match kind {
                    Kind::Guides => Some(
                        cx.background_executor()
                            .spawn(async move { guides::load(subject, page).map(Data::Guides) }),
                    ),
                    Kind::Reviews => Some(cx.background_executor().spawn(async move {
                        recommendations::load(subject, page).map(Data::Reviews)
                    })),
                    Kind::Badges => Some(
                        cx.background_executor()
                            .spawn(async move { badges::load(subject, page).map(Data::Badges) }),
                    ),
                    Kind::Games | Kind::Activity => {
                        self.rt.steam.discovery.clone().and_then(|session| {
                            let service = crate::accounts::service()?;
                            state.session = Some(session.clone());
                            if !self.shelf_session(&state) {
                                state.session = None;
                                return None;
                            }
                            let fetch = service.spawn(games::load(session, subject));
                            Some(cx.background_executor().spawn(async move {
                                fetch.await.map_err(|_| OFFLINE)?.map(Data::Games)
                            }))
                        })
                    }
                };
            if let Some(fetch) = task {
                state.task = Some(cx.spawn(async move |weak, cx| {
                    let data = fetch.await;
                    let _ = weak.update(cx, |app, cx| {
                        if app.finish_shelf(ticket, data) {
                            cx.notify();
                        }
                    });
                }));
            } else {
                state.result = Some(Err(OFFLINE));
            }
        }
        self.rt.decorations.shelf = Some(state);
        self.profile_transition(0., back);
        cx.notify();
    }

    fn filter_shelf(&self, state: &mut State) {
        let visible = self.profile_game_filter();
        match &mut state.result {
            Some(Ok(Data::Guides(p))) => {
                p.items
                    .retain(|row| row.id != 0 && row.app != 0 && visible(row.app, &row.game));
            }
            Some(Ok(Data::Reviews(p))) => {
                p.items
                    .retain(|row| row.app != 0 && visible(row.app, &row.title));
            }
            Some(Ok(Data::Badges(p))) => p
                .items
                .retain(|i| i.badge.app == 0 || visible(i.badge.app, &i.badge.title)),
            Some(Ok(Data::Games(rows))) => {
                let count = rows.len();
                rows.retain(|g| {
                    g.app != 0 && !g.title.trim().is_empty() && visible(g.app, &g.title)
                });
                if state.kind == Kind::Activity {
                    state.activity_filtered |= count != rows.len();
                    let Some((_, profile)) = self.public_profile_visit() else {
                        rows.clear();
                        return;
                    };
                    order_activity(rows, &profile.public.activity, crate::library::now());
                }
                state.number = state
                    .number
                    .min(rows.len().div_ceil(PER_PAGE).max(1) as u32);
            }
            _ => {}
        }
    }

    fn finish_shelf(&mut self, ticket: u64, result: Result<Data, &'static str>) -> bool {
        let Some(s) = self
            .profile_shelf()
            .filter(|s| s.ticket == ticket && s.result.is_none() && s.reading.is_none())
        else {
            return false;
        };
        if !matches!(
            (s.kind, &result),
            (_, Err(_))
                | (Kind::Games | Kind::Activity, Ok(Data::Games(_)))
                | (Kind::Reviews, Ok(Data::Reviews(_)))
                | (Kind::Guides, Ok(Data::Guides(_)))
                | (Kind::Badges, Ok(Data::Badges(_)))
        ) {
            return false;
        }
        let mut state = self.rt.decorations.shelf.take().unwrap();
        state.result = Some(result);
        self.filter_shelf(&mut state);
        state.order(state.sort);
        state.prepare_icons();
        self.rt.decorations.shelf = Some(state);
        true
    }

    pub(crate) fn shelf_action(&mut self, ticket: u64, action: Action, cx: &mut Cx) {
        if self.popup != D::None {
            return;
        }
        let Some(s) = self.profile_shelf().filter(|s| s.ticket == ticket) else {
            return;
        };
        if let Some(reader) = &s.reading {
            if matches!(action, Action::Retry) && matches!(reader.text, Some(Err(_))) {
                self.read_from_shelf(reader.item.clone(), reader.list_y, cx);
            }
            return;
        }
        match action {
            Action::Guide(id) => {
                if let Some(item) = s.guide(id) {
                    self.read_from_shelf(item.clone(), Some(self.scroll), cx);
                }
                return;
            }
            Action::Retry if matches!(s.result, Some(Err(_))) => {
                let mut new = State::new(s.visit, s.kind, s.profile_y);
                new.number = s.number;
                new.activity_parent = self
                    .rt
                    .decorations
                    .shelf
                    .as_mut()
                    .unwrap()
                    .activity_parent
                    .take();
                self.load_shelf(new, false, cx);
                return;
            }
            Action::Step(next) if s.can_step(next) => {
                let page = if next { s.number + 1 } else { s.number - 1 };
                if !matches!(s.kind, Kind::Games | Kind::Activity) {
                    let mut new = State::new(s.visit, s.kind, s.profile_y);
                    new.number = page;
                    new.activity_parent = self
                        .rt
                        .decorations
                        .shelf
                        .as_mut()
                        .unwrap()
                        .activity_parent
                        .take();
                    self.load_shelf(new, !next, cx);
                    return;
                }
                self.rt.decorations.shelf.as_mut().unwrap().number = page;
                self.profile_transition(0., !next);
            }
            Action::Sort(order)
                if s.kind == Kind::Games
                    && order != s.sort
                    && matches!(s.result, Some(Ok(Data::Games(_)))) =>
            {
                self.rt.decorations.shelf.as_mut().unwrap().order(order);
                self.profile_transition(0., false);
            }
            Action::Library if s.kind == Kind::Games && self.page == P::SteamProfile => {
                self.goto(P::Games);
                cx.notify();
                return;
            }
            Action::Review(app) if s.review(app).is_some() => {
                let state = self.rt.decorations.shelf.as_mut().unwrap();
                if state.expanded.remove(&app) {
                    if let Some(y) = state.review_offsets.remove(&app) {
                        // Return from the bottom of long reviews to their collapsed row.
                        if y < self.scroll {
                            self.scroll = y;
                            self.target = y;
                        }
                    }
                } else {
                    state.expanded.insert(app);
                    state.review_offsets.insert(app, self.scroll);
                }
            }
            Action::Game(app) => {
                let Some(title) = s
                    .games()
                    .iter()
                    .find(|r| r.app == app)
                    .map(|row| &row.title)
                    .or_else(|| s.review(app).map(|row| &row.title))
                    .or_else(|| {
                        if s.kind != Kind::Activity || s.number != 1 {
                            return None;
                        }
                        self.public_profile_visit()?
                            .1
                            .public
                            .activity
                            .iter()
                            .find(|g| g.app == app)
                            .map(|g| &g.title)
                    })
                else {
                    return;
                };
                if !(self.profile_game_filter())(app, title) {
                    return;
                }
                let Some(i) = self.resolve_product(crate::studio::Product::Steam(app)) else {
                    return;
                };
                if self.hidden(&self.games[i]) {
                    return;
                }
                self.goto(P::Game(i));
                cx.notify();
                return;
            }
            _ => return,
        }
        if let Some(s) = self.rt.decorations.shelf.as_mut() {
            s.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
            s.prepare_icons();
        }
        cx.notify();
    }

    pub(crate) fn from_profile_games(&self, source: P) -> bool {
        self.rt
            .decorations
            .shelf_returns
            .back()
            .and_then(Option::as_ref)
            .is_some_and(|(p, s)| {
                *p == source
                    && matches!(s.kind, Kind::Games | Kind::Activity | Kind::Reviews)
                    && self.shelf_session(s)
            })
    }

    pub(super) fn restore_shelf(&mut self) {
        if !matches!(self.page, P::Showcase | P::SteamProfile) {
            return;
        }
        self.rt.decorations.shelf = None;
        let Some((page, state)) = self.rt.decorations.shelf_returns.pop_back().flatten() else {
            return;
        };
        if page == self.page {
            self.resume_shelf(*state);
        }
    }

    fn resume_shelf(&mut self, mut state: State) {
        if self.shelf_visit(state.kind) != Some(state.visit) || !self.shelf_session(&state) {
            return;
        }
        self.filter_shelf(&mut state);
        if !self.guide_current(&state) {
            return;
        }
        state.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        state.prepare_icons();
        self.rt.decorations.shelf = Some(state);
    }

    pub(crate) fn profile_shelf_back(&mut self) -> bool {
        let Some(s) = self.profile_shelf() else {
            return false;
        };
        if let Some(y) = s.reading.as_ref().and_then(|r| r.list_y) {
            let mut state = self.rt.decorations.shelf.take().unwrap();
            state.task = None;
            state.reading = None;
            self.resume_shelf(state);
            self.profile_transition(y, true);
            return true;
        }
        let mut y = s.profile_y;
        if let Some(parent) = self
            .rt
            .decorations
            .shelf
            .take()
            .and_then(|s| s.activity_parent)
        {
            let origin = parent.profile_y;
            self.resume_shelf(*parent);
            if self.rt.decorations.shelf.is_none() {
                y = origin;
            }
        }
        self.profile_transition(y, true);
        true
    }
    pub(super) fn profile_shelf_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        let k = &event.keystroke;
        if self.popup != D::None || k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            return false;
        }
        let Some(s) = self.profile_shelf() else {
            return false;
        };
        match k.key.as_str() {
            "escape" => {
                if !event.is_held {
                    self.profile_shelf_back();
                    cx.notify();
                }
            }
            "left" | "right" => {
                if !event.is_held {
                    self.shelf_action(s.ticket, Action::Step(k.key == "right"), cx);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_profile_shelf(&mut self) {
        let Some(scene) = self.snapshot.as_deref() else {
            return;
        };
        let (kind, data) = if scene.ends_with("profile-badges") {
            let items = [
                ("Годы службы", "8 лет в Steam", "400", "18 дек. 2026 г."),
                (
                    "Коллекционер игр",
                    "В библиотеке 124 игры",
                    "124",
                    "12 дек. 2026 г.",
                ),
                (
                    "Зимняя распродажа",
                    "Значок события • уровень 5",
                    "500",
                    "7 дек. 2026 г.",
                ),
                (
                    "Лидер сообщества",
                    "Выполнены задания сообщества",
                    "500",
                    "21 ноя. 2026 г.",
                ),
                (
                    "Hollow Knight",
                    "Значок игры • уровень 3",
                    "300",
                    "4 ноя. 2026 г.",
                ),
                (
                    "Исследователь",
                    "Открыто 100 игр в очереди рекомендаций",
                    "100",
                    "29 окт. 2026 г.",
                ),
                (
                    "Летняя распродажа",
                    "Значок события • уровень 2",
                    "200",
                    "1 июл. 2026 г.",
                ),
                (
                    "Участник Steam",
                    "Значок сообщества",
                    "100",
                    "8 мар. 2026 г.",
                ),
            ]
            .into_iter()
            .map(|(name, detail, xp, day)| badges::Item {
                badge: super::community::Badge {
                    title: name.into(),
                    detail: detail.into(),
                    ..Default::default()
                },
                xp: format!("{xp} ед. опыта"),
                unlocked: day.into(),
                favorite_key: None,
            })
            .collect();
            (
                Kind::Badges,
                Data::Badges(badges::Page {
                    items,
                    more: false,
                    level: Some(32),
                    xp: "7 050 ед. опыта".into(),
                    remaining: "150 ед. опыта до 33-го уровня".into(),
                    percent: Some(63),
                }),
            )
        } else if scene.ends_with("profile-guides") || scene.ends_with("profile-guide") {
            let Some(owner) = self.profile_id() else {
                return;
            };
            let Some((_, _, profile)) = self
                .rt
                .decorations
                .cache
                .iter_mut()
                .find(|(id, _, _)| *id == owner)
            else {
                return;
            };
            profile.public.stats.push(super::community::Stat {
                label: "Руководства",
                value: 4,
            });
            let items = [
                (
                    367520,
                    "Hollow Knight",
                    "Как ориентироваться в Зелёной тропе",
                    "Маршрут к картографу, ближайшая скамейка и полезные метки для второго похода.",
                    5,
                ),
                (
                    1091500,
                    "Cyberpunk 2077",
                    "Ночной город в объективе",
                    "Настройки фоторежима, приёмы работы со светом и прогулка по Уотсону.",
                    4,
                ),
                (
                    620,
                    "Portal 2",
                    "Кооператив без подсказок",
                    "Как договориться о сигналах с напарником до первого сложного испытания.",
                    5,
                ),
                (
                    413150,
                    "Stardew Valley",
                    "Первый сезон на ферме",
                    "Огород, рыбалка и планы на первую весну. Что успеть до смены сезона.",
                    4,
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (app, game, title, summary, stars))| guides::Item {
                id: i as u64 + 1,
                app,
                title: title.into(),
                game: game.into(),
                summary: summary.into(),
                stars: Some(stars),
                ..Default::default()
            })
            .collect();
            (
                Kind::Guides,
                Data::Guides(guides::Page { items, more: false }),
            )
        } else if scene.ends_with("profile-reviews") {
            let items = [
                (1091500, "Cyberpunk 2077", true, "86,4 ч. в игре", "15 дек. 2026 г.", "34 человека сочли обзор полезным", "3 награды", "Взял за привычку добираться до заданий пешком. На карте это всего две улицы, но по пути встречаешь уличного музыканта, натыкаешься на перестрелку и вдруг замечаешь, что уже рассвело.\n\nОсобенно запомнились задания Джуди и Панам. После финала вернулся к старому сохранению, чтобы ещё раз пройти их истории и попробовать другие варианты в диалогах.\n\nНа втором прохождении сменил винтовку на кибердеку. Знакомые места пришлось изучить заново. Только тогда заметил, сколько в зданиях лестниц и обходных путей."),
                (367520, "Hollow Knight", true, "29,1 ч. в игре", "24 ноя. 2026 г.", "18 человек сочли обзор полезным", "", "Заблудился в Грибных пустошах, вышел в Город слёз. Сел на скамейку послушать дождь и минут пять вообще не трогал геймпад."),
                (730, "Counter-Strike 2", false, "452,6 ч. в игре", "11 сент. 2026 г.", "6 человек сочли обзор полезным", "", "Вместе с друзьями играть по-прежнему весело. В одиночку устаю от матчей, в которых команда перестаёт разговаривать после пары проигранных раундов."),
                (1174180, "Red Dead Redemption 2", true, "88,2 ч. в игре", "6 июн. 2026 г.", "", "", "Чаще всего я просто брал лошадь и ехал к озеру. Мне понравилось, что в лагере и через несколько десятков часов можно услышать новые разговоры."),
            ].into_iter().map(|(app, title, vote, playtime, date, helpful, award, text)| recommendations::Item {
                app, title:title.into(), positive:Some(vote), playtime:playtime.into(), date:date.into(), helpful: helpful.into(), award:award.into(), text:text.into(), ..Default::default()
            }).collect();
            (
                Kind::Reviews,
                Data::Reviews(recommendations::Page { items, more: true }),
            )
        } else if scene.ends_with("profile-activity") {
            let now = crate::library::now();
            let rows = [
                (1091500, "Cyberpunk 2077", 4440, 638, 0),
                (367520, "Hollow Knight", 1740, 273, 1),
                (1174180, "Red Dead Redemption 2", 3480, 169, 3),
                (730, "Counter-Strike 2", 27156, 0, 19),
                (570, "Dota 2", 4800, 0, 37),
            ]
            .into_iter()
            .map(|(app, title, minutes, recent, days)| games::Item {
                app,
                title: title.into(),
                minutes: Some(minutes),
                recent: Some(recent),
                last: now.saturating_sub(days * 86400 + 3600),
                ..Default::default()
            })
            .collect();
            (Kind::Activity, Data::Games(rows))
        } else if scene.ends_with("profile-games") {
            let rows = self
                .games
                .iter()
                .filter(|g| g.steam > 0 && g.store == crate::Store::Steam)
                .enumerate()
                .map(|(i, g)| games::Item {
                    app: g.steam,
                    title: g.title.clone(),
                    minutes: Some(g.time),
                    recent: Some(
                        [247, 404, 120, 32, 55, 76, 146]
                            .get(i)
                            .copied()
                            .unwrap_or(0)
                            .min(g.time),
                    ),
                    last: if g.time == 0 {
                        0
                    } else {
                        crate::library::now().saturating_sub(3600 * (i as u64 + 1).pow(2) * 5)
                    },
                    icon: String::new(),
                })
                .collect();
            (Kind::Games, Data::Games(rows))
        } else {
            return;
        };
        let Some(visit) = self.shelf_visit(kind) else {
            return;
        };
        let reading = scene.ends_with("profile-guide");
        let mut s = State::new(visit, kind, 0.);
        let sample = std::env::var("DASH_PREVIEW_SHELF").unwrap_or_default();
        let data = match (sample.as_str(), data) {
            ("public", Data::Guides(_)) => std::env::var("DASH_GUIDES_OWNER")
                .ok()
                .and_then(|id| id.parse().ok())
                .ok_or("Нет примера Steam")
                .and_then(|id| guides::load(id, 1))
                .map(Data::Guides),
            ("public", Data::Reviews(_)) => std::env::var("DASH_REVIEWS_OWNER")
                .ok()
                .and_then(|id| id.parse().ok())
                .ok_or("Нет примера Steam")
                .and_then(|id| recommendations::load(id, 1))
                .map(Data::Reviews),
            ("expanded", Data::Reviews(page)) => {
                s.expanded.insert(page.items[0].app);
                Ok(Data::Reviews(page))
            }
            ("hidden", Data::Games(_)) => Err(games::HIDDEN),
            ("public", Data::Badges(_)) => std::env::var("DASH_GALLERY_OWNER")
                .ok()
                .and_then(|id| id.parse().ok())
                .ok_or("Нет примера Steam")
                .and_then(|id| badges::load(id, 1))
                .map(Data::Badges),
            ("second", Data::Badges(page)) => {
                s.number = 2;
                Ok(Data::Badges(page))
            }
            (_, data) => Ok(data),
        };
        let ticket = s.ticket;
        self.rt.decorations.shelf = Some(s);
        self.finish_shelf(ticket, data);
        if reading {
            use crate::article_data::Paragraph::*;
            let s = self.rt.decorations.shelf.as_mut().unwrap();
            if sample == "public" {
                if let Some(Ok(Data::Guides(page))) = &s.result {
                    for item in page.items.iter().take(3) {
                        let Ok(rows) = crate::guides::read(item.app, item.id) else {
                            continue;
                        };
                        let Some(i) = rows.iter().position(|p| matches!(p, Illustration { .. }))
                        else {
                            continue;
                        };
                        // Isolated reader test: position the preview near the first image.
                        let parts = rows.into_iter().skip(i).collect();
                        s.reading = Some(Reading {
                            item: item.clone(),
                            list_y: Some(0.),
                            text: Some(Ok(parts)),
                            layout: RefCell::default(),
                        });
                        break;
                    }
                }
                return;
            }
            let Some(item) = s.guide(1).cloned() else {
                return;
            };
            s.reading=Some(Reading{item,list_y:Some(0.),text:Some(Ok(vec![
                Text("Первый раз я обошёл Зелёную тропу по кругу и вернулся к тому же указателю. С тех пор сначала ищу карту, а развилки оставляю на обратный путь.".into()),
                Heading("Как найти картографа".into()),
                Text("На развилке остановитесь и послушайте. Корнифер тихонько напевает за работой. Сверните в сторону звука и следите за обрывками бумаги на земле.".into()),
                Heading("Что отметить на карте".into()),
                Bullet("Ближайшую скамейку. Отдохните на ней, чтобы обновить карту, если у вас есть перо.".into()),
                Bullet("Высокие уступы, до которых пока нельзя допрыгнуть. Вернитесь сюда с новыми способностями.".into()),
                Bullet("Закрытые проходы. Один значок на входе сэкономит вам целый круг по тропе.".into()),
            ])),layout:RefCell::default()});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{
        community::{Stat, Visibility},
        Details,
    };
    use gpui::{AppContext, TestAppContext};

    const OWNER: u64 = 0x0110_0001_0000_0003;
    const FRIEND: u64 = OWNER + 1;
    fn setup(app: &mut Launcher, id: u64) {
        app.rt = crate::runtime::Runtime::preview();
        app.rt.steam.id = Some(OWNER);
        app.demo = true;
        app.goto(P::SteamProfile);
        if id != OWNER {
            app.show_steam_profile(id);
        }
        let mut d = Details::default();
        d.public.visibility = Visibility::Public;
        d.public.total_badges = Some(213);
        d.public.stats.push(Stat {
            label: "Игры",
            value: 40,
        });
        d.public.stats.push(Stat {
            label: "Обзоры",
            value: 3,
        });
        app.rt.decorations.store(id, d);
    }
    #[gpui::test]
    fn published_guides_keep_position_and_never_cross_visits(cx: &mut TestAppContext) {
        use crate::article_data::Paragraph;
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            for owner in [OWNER, FRIEND] {
                setup(a, owner);
                a.scroll = 329.;
                a.rt.decorations.cache[0].2.public.stats.push(Stat {
                    label: "Руководства",
                    value: 2,
                });
                a.open_profile_shelf(owner, Kind::Guides, cx);
                let first = a.profile_shelf().unwrap().ticket;
                let data = Data::Guides(guides::Page {
                    items: vec![
                        guides::Item {
                            id: 123,
                            app: 730,
                            title: "Тактика".into(),
                            ..Default::default()
                        },
                        guides::Item {
                            id: 124,
                            app: 234,
                            title: "Скрыто".into(),
                            ..Default::default()
                        },
                    ],
                    more: true,
                });
                if owner == OWNER {
                    a.rt.prefs.private.insert("steam:234".into());
                }
                assert!(a.finish_shelf(first, Ok(data)));
                a.scroll = 163.;
                a.shelf_action(first, Action::Guide(321), cx);
                if owner == OWNER {
                    a.shelf_action(first, Action::Guide(124), cx);
                }
                assert!(a.profile_shelf().unwrap().reading.is_none());
                a.shelf_action(first, Action::Guide(123), cx);
                let r = a.profile_shelf().unwrap();
                let ticket = r.ticket;
                assert!(!r.can_step(true));
                assert_eq!(r.reading.as_ref().unwrap().item.app, 730);
                assert!(a.finish_guide(ticket, Ok((432, vec![]))));
                assert!(matches!(
                    a.profile_shelf().unwrap().reading.as_ref().unwrap().text,
                    Some(Err(_))
                ));
                a.shelf_action(ticket, Action::Retry, cx);
                let retry = a.profile_shelf().unwrap().ticket;
                assert_ne!(ticket, retry);
                assert!(!a.finish_guide(ticket, Err("stale")));
                assert!(a.finish_guide(retry, Ok((730, vec![Paragraph::Text("текст".into())]))));
                assert!(a.profile_shelf_back());
                assert_eq!(a.scroll, 163.);
                assert!(a.profile_shelf().unwrap().can_step(true));
                assert!(!a.finish_guide(retry, Err("late")));
                a.shelf_action(first, Action::Guide(123), cx);
                assert!(a.profile_shelf().unwrap().reading.is_none());
                assert!(a.profile_shelf_back());
                assert_eq!(a.scroll, 329.);
                assert!(a.profile_shelf().is_none());
            }
        });
    }

    #[gpui::test]
    fn featured_guide_requires_current_section_and_a_public_profile(cx: &mut TestAppContext) {
        use crate::profile::showcases::{self, Showcase};
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            a.rt.decorations.cache[0].2.showcases.push(Showcase {
                kind: showcases::Kind::Guide,
                title: String::new(),
                description: String::new(),
                stats: vec![],
                items: vec![showcases::Item {
                    guide: Some(42),
                    ..Default::default()
                }],
            });
            a.scroll = 220.;
            a.open_showcase_guide(OWNER, 0, 42, cx);
            a.open_showcase_guide(FRIEND, 1, 42, cx);
            a.open_showcase_guide(FRIEND, 0, 43, cx);
            assert!(a.profile_shelf().is_none());
            a.open_showcase_guide(FRIEND, 0, 42, cx);
            let ticket = a.profile_shelf().unwrap().ticket;
            assert!(a.profile_shelf_back());
            assert_eq!(a.scroll, 220.);
            a.open_showcase_guide(FRIEND, 0, 42, cx);
            let newer = a.profile_shelf().unwrap().ticket;
            assert!(!a.finish_guide(ticket, Err("late")));
            a.rt.decorations.cache[0].2.showcases[0].items[0].guide = Some(43);
            assert!(!a.finish_guide(newer, Err("changed")));
            a.reconcile_shelf();
            a.open_showcase_guide(FRIEND, 0, 43, cx);
            let active = a.profile_shelf().unwrap().ticket;
            a.rt.hidden_steam.insert(730);
            assert!(a.finish_guide(active, Ok((730, vec![]))));
            assert!(a.profile_shelf().is_none());
            assert_eq!(a.rt.decorations.cache[0].2.showcases[0].items[0].app, 730);
            a.open_showcase_guide(FRIEND, 0, 43, cx);
            assert!(a.profile_shelf().is_none());
            a.rt.hidden_steam.clear();
            a.open_showcase_guide(FRIEND, 0, 43, cx);
            let newer = a.profile_shelf().unwrap().ticket;
            a.rt.decorations.cache[0].2.public = Default::default();
            assert!(!a.finish_guide(newer, Err("private")));
            a.reconcile_shelf();
            assert!(a.profile_shelf().is_none());
        });
    }

    fn items() -> Data {
        Data::Games(
            (1..=34)
                .map(|i| games::Item {
                    app: 8_000_000 + i,
                    title: format!("Sample {i:02}"),
                    minutes: Some(50 - i),
                    recent: Some(i),
                    ..Default::default()
                })
                .collect(),
        )
    }

    fn recent(app: u32) -> Activity {
        Activity {
            app,
            title: format!("Game {app}"),
            ..Default::default()
        }
    }

    #[test]
    fn activity_preserves_feed_order_and_skips_unplayed_or_undated_ownership() {
        let feed = [recent(5), recent(3)];
        let mut rows = [
            (1, 0),
            (2, 401),
            (3, 399),
            (4, 230),
            (5, 0),
            (6, 300),
            (7, 0),
        ]
        .into_iter()
        .map(|(app, last)| games::Item {
            app,
            last,
            minutes: Some(50_000),
            recent: (app == 7).then_some(20),
            ..Default::default()
        })
        .collect();
        order_activity(&mut rows, &feed, 400);
        assert_eq!(
            rows.iter().map(|g| g.app).collect::<Vec<_>>(),
            [5, 3, 6, 4, 7]
        );
    }

    #[gpui::test]
    fn showcase_links_match_visible_sections_and_return_to_the_same_position(
        cx: &mut TestAppContext,
    ) {
        use crate::profile::showcases::Kind as Section;
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            let visible = |_: u32, _: &str| true;
            assert!(a.showcase_shelf(Section::Replay, &visible).is_none());
            assert!(a.showcase_shelf(Section::Text, &visible).is_none());
            a.rt.decorations.cache[0].2.public.activity.push(recent(77));
            assert!(a.showcase_shelf(Section::Replay, &|_, _| false).is_none());
            for (section, expected) in [
                (Section::Badges, Kind::Badges),
                (Section::FavoriteGame, Kind::Games),
                (Section::Completionist, Kind::Games),
                (Section::GameCollector, Kind::Games),
                (Section::Review, Kind::Reviews),
                (Section::Replay, Kind::Activity),
            ] {
                let (owner, shelf) = a.showcase_shelf(section, &visible).unwrap();
                assert_eq!((owner, shelf), (FRIEND, expected));
                a.scroll = 218.;
                a.open_profile_shelf(owner, shelf, cx);
                assert_eq!(a.profile_shelf().unwrap().kind, expected);
                assert!(a.profile_shelf_back());
                assert_eq!(a.scroll, 218.);
            }
            a.rt.decorations.cache[0].2.public.stats.clear();
            assert!(a.showcase_shelf(Section::Review, &visible).is_none());
            assert!(a.showcase_shelf(Section::GameCollector, &visible).is_none());
            a.rt.decorations.cache[0].2.public.visibility = Visibility::Private;
            assert!(a.showcase_shelf(Section::Badges, &visible).is_none());
        });
    }

    #[gpui::test]
    fn public_badges_do_not_require_a_count_or_featured_slots(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            let mut profile = Details::default();
            profile.public.visibility = Visibility::Public;
            a.rt.decorations.store(FRIEND, profile);
            a.open_profile_shelf(FRIEND, Kind::Activity, cx);
            assert!(a.profile_shelf().is_none());
            a.open_profile_shelf(FRIEND, Kind::Badges, cx);
            assert_eq!(a.profile_shelf().unwrap().kind, Kind::Badges);
        });
    }

    #[gpui::test]
    fn activity_filters_history_and_restores_after_badges_or_game(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, OWNER);
            let private = 8_000_001;
            let featured = 8_000_005;
            let mut profile = Details::default();
            profile.public.visibility = Visibility::Public;
            profile.public.activity.push(recent(featured));
            a.rt.decorations.store(OWNER, profile);
            a.rt.prefs.private.insert(format!("steam:{private}"));
            a.scroll = 223.;
            a.open_profile_shelf(OWNER, Kind::Activity, cx);
            let ticket = a.profile_shelf().unwrap().ticket;
            assert!(a.finish_shelf(ticket, Ok(items())));
            let s = a.profile_shelf().unwrap();
            assert!(s.activity_filtered && s.games().iter().all(|g| g.app != private));
            assert_eq!(s.games()[0].app, featured);
            a.shelf_action(ticket, Action::Game(private), cx);
            a.shelf_action(ticket, Action::Sort(Sort::Name), cx);
            assert_eq!(a.profile_shelf().unwrap().ticket, ticket);
            a.scroll = 87.;
            a.open_profile_shelf(OWNER, Kind::Badges, cx);
            let sub = a.profile_shelf().unwrap().ticket;
            assert!(a.finish_shelf(sub, Err("offline")));
            a.shelf_action(sub, Action::Retry, cx);
            assert!(a.profile_shelf_back());
            let s = a.profile_shelf().unwrap();
            assert_eq!((s.kind, a.scroll), (Kind::Activity, 87.));
            assert_ne!(s.ticket, ticket);
            a.shelf_action(s.ticket, Action::Step(true), cx);
            let s = a.profile_shelf().unwrap();
            assert_eq!(s.number, 2);
            let (ticket, app) = (s.ticket, s.games()[0].app);
            a.shelf_action(ticket, Action::Game(featured), cx);
            assert!(a.page == P::SteamProfile);
            a.shelf_action(ticket, Action::Game(app), cx);
            assert!(
                matches!(a.page, P::Game(i) if a.games[i].steam == app && a.on_store_product(i))
            );
            a.go_back();
            let s = a.profile_shelf().unwrap();
            assert_eq!((s.kind, s.number), (Kind::Activity, 2));
            assert!(a.profile_shelf_back());
            assert_eq!(a.scroll, 223.);
        });
    }

    #[gpui::test]
    fn activity_keeps_public_cards_when_history_is_unavailable(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            let app = 8_000_222;
            let mut profile = Details::default();
            profile.public.visibility = Visibility::Public;
            profile.public.activity.push(recent(app));
            a.rt.decorations.store(FRIEND, profile);
            a.open_profile_shelf(FRIEND, Kind::Activity, cx);
            let t = a.profile_shelf().unwrap().ticket;
            assert!(a.finish_shelf(t, Err(games::HIDDEN)));
            a.shelf_action(t, Action::Game(app), cx);
            assert!(
                matches!(a.page, P::Game(i) if a.games[i].steam == app && a.on_store_product(i))
            );
            a.go_back();
            let t = a.profile_shelf().unwrap().ticket;
            a.shelf_action(t, Action::Retry, cx);
            let retry = a.profile_shelf().unwrap().ticket;
            a.rt.steam.generation += 1;
            assert!(!a.finish_shelf(retry, Ok(items())));
            assert!(a.profile_shelf().is_none());
        });
    }

    #[gpui::test]
    fn reviews_expand_per_game_return_to_scroll_and_isolate_stale_events(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            let app = 8_000_099;
            let make = || {
                Data::Reviews(recommendations::Page {
                    items: (app..app + 3)
                        .map(|id| recommendations::Item {
                            app: id,
                            title: format!("Game {id}"),
                            text: "text ".repeat(120),
                            ..Default::default()
                        })
                        .collect(),
                    more: true,
                })
            };
            a.rt.blocked_apps.insert(app + 2);
            a.scroll = 204.;
            a.open_profile_shelf(FRIEND, Kind::Reviews, cx);
            let first = a.profile_shelf().unwrap().ticket;
            assert!(!a.finish_shelf(first, Ok(items())));
            assert!(a.finish_shelf(first, Ok(make())));
            assert!(a.profile_shelf().unwrap().review(app + 2).is_none());
            a.shelf_action(first, Action::Game(app + 2), cx);
            assert!(a.page == P::Showcase);
            a.scroll = 83.;
            a.shelf_action(first, Action::Review(app), cx);
            a.shelf_action(first, Action::Game(app), cx);
            assert!(a.page == P::Showcase);
            assert!(a.profile_shelf().unwrap().expanded.contains(&app));
            let second = a.profile_shelf().unwrap().ticket;
            a.shelf_action(second, Action::Game(app), cx);
            assert!(
                matches!(a.page, P::Game(i) if a.games[i].steam == app && a.on_store_product(i))
            );
            a.go_back();
            assert_eq!(a.scroll, 83.);
            let s = a.profile_shelf().unwrap();
            assert!(s.expanded.contains(&app));
            let t = s.ticket;
            a.scroll = 770.;
            a.shelf_action(t, Action::Review(app), cx);
            assert_eq!(a.scroll, 83.);
            let s = a.profile_shelf().unwrap();
            assert!(s.expanded.is_empty());
            a.shelf_action(s.ticket, Action::Step(true), cx);
            let next = a.profile_shelf().unwrap();
            assert_eq!(next.number, 2);
            assert!(next.review_layout.borrow().is_empty());
            let next = next.ticket;
            assert!(!a.finish_shelf(t, Ok(make())));
            assert!(a.finish_shelf(next, Ok(make())));
            assert!(a.profile_shelf_back());
            assert_eq!(a.scroll, 204.);
            assert!(!a.finish_shelf(next, Ok(make())));
        });
    }

    #[gpui::test]
    fn game_pages_sort_filter_restore_and_reject_obsolete_clicks(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            let before = a.history.len();
            a.scroll = 370.;
            a.open_profile_shelf(FRIEND, Kind::Games, cx);
            let first = a.profile_shelf().unwrap().ticket;
            a.rt.blocked_apps.insert(8_000_001);
            assert!(a.finish_shelf(first, Ok(items())));
            assert!(!a.finish_shelf(first, Err("late")));
            let s = a.profile_shelf().unwrap();
            assert_eq!(s.games().len(), PER_PAGE);
            assert_eq!(s.games()[0].app, 8_000_002);
            a.shelf_action(first, Action::Game(8_000_034), cx);
            assert!(a.page == P::Showcase);
            a.shelf_action(first, Action::Sort(Sort::Recent), cx);
            let second = a.profile_shelf().unwrap().ticket;
            assert_eq!(a.profile_shelf().unwrap().games()[0].app, 8_000_034);
            a.shelf_action(first, Action::Step(true), cx);
            assert_eq!(a.profile_shelf().unwrap().number, 1);
            a.shelf_action(second, Action::Step(true), cx);
            let s = a.profile_shelf().unwrap();
            assert_eq!(s.games().len(), 9);
            assert!(!s.can_step(true));
            let (ticket, id) = (s.ticket, s.games()[2].app);
            a.scroll = 178.;
            a.shelf_action(ticket, Action::Game(id), cx);
            let P::Game(i) = a.page else {
                panic!("Expected a store game")
            };
            assert_eq!(a.games[i].steam, id);
            assert!(!a.games[i].owned && a.on_store_product(i));
            // Open a reviewer's profile on the product page, follow another
            // profile, and return without stealing the first visit's position.
            a.show_steam_profile(FRIEND + 1);
            a.show_steam_profile(FRIEND + 2);
            a.go_back();
            assert!(a.profile_shelf().is_none());
            assert_eq!(a.profile_id(), Some(FRIEND + 1));
            a.go_back();
            assert!(a.on_store_product(i));
            a.go_back();
            let s = a.profile_shelf().unwrap();
            assert_eq!((s.sort, s.number), (Sort::Recent, 2));
            assert_ne!(ticket, s.ticket);
            assert_eq!(a.scroll, 178.);
            assert_eq!(a.profile_id(), Some(FRIEND));
            assert!(a.profile_shelf_back());
            assert_eq!(a.scroll, 370.);
            assert_eq!(a.history.len(), before);
        });
    }

    #[gpui::test]
    fn own_profile_routes_to_store_and_library_without_losing_the_list(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, OWNER);
            let mut rows: Vec<_> = a
                .games
                .iter()
                .filter(|g| g.steam > 0 && g.owned)
                .take(2)
                .map(|g| games::Item {
                    app: g.steam,
                    title: g.title.clone(),
                    ..Default::default()
                })
                .collect();
            let private = rows[1].app;
            let public = rows[0].app;
            a.rt.prefs.private.insert(
                a.games
                    .iter()
                    .find(|g| g.steam == private)
                    .unwrap()
                    .uid
                    .clone(),
            );
            a.open_profile_shelf(OWNER, Kind::Games, cx);
            let ticket = a.profile_shelf().unwrap().ticket;
            rows.push(games::Item::default());
            assert!(a.finish_shelf(ticket, Ok(Data::Games(rows))));
            assert_eq!(a.profile_shelf().unwrap().games().len(), 1);
            a.shelf_action(ticket, Action::Game(private), cx);
            assert!(a.page == P::SteamProfile);
            a.shelf_action(ticket, Action::Game(public), cx);
            let P::Game(i) = a.page else {
                panic!("Expected store")
            };
            assert!(a.games[i].owned && a.on_store_product(i));
            a.go_back();
            let t = a.profile_shelf().unwrap().ticket;
            a.shelf_action(t, Action::Library, cx);
            assert!(a.page == P::Games);
            a.go_back();
            assert_eq!(a.profile_shelf().unwrap().games()[0].app, public);
            let t = a.profile_shelf().unwrap().ticket;
            a.shelf_action(t, Action::Game(public), cx);
            a.rt.steam.generation += 1;
            a.go_back();
            assert!(a.profile_shelf().is_none());
        });
    }

    #[gpui::test]
    fn badge_pages_reject_changed_privacy_and_stale_answers(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |a, cx| {
            setup(a, FRIEND);
            a.open_profile_shelf(OWNER, Kind::Badges, cx);
            assert!(a.profile_shelf().is_none());
            a.open_profile_shelf(FRIEND, Kind::Badges, cx);
            let first = a.profile_shelf().unwrap().ticket;
            assert!(!a.finish_shelf(first, Ok(items())));
            assert!(a.finish_shelf(
                first,
                Ok(Data::Badges(badges::Page {
                    more: true,
                    ..Default::default()
                }))
            ));
            a.shelf_action(first, Action::Step(true), cx);
            assert_eq!(a.profile_shelf().unwrap().number, 2);
            let second = a.profile_shelf().unwrap().ticket;
            assert!(a.finish_shelf(second, Err("offline")));
            a.shelf_action(second, Action::Retry, cx);
            assert_eq!(a.profile_shelf().unwrap().number, 2);
            assert!(!a.finish_shelf(second, Err("late")));
            let retry = a.profile_shelf().unwrap().ticket;
            let mut d = Details::default();
            d.public.visibility = Visibility::Private;
            a.rt.decorations.store(FRIEND, d);
            a.reconcile_shelf();
            assert!(!a.finish_shelf(retry, Ok(Data::Badges(badges::Page::default()))));
            assert!(a.profile_shelf().is_none());
        });
    }
}
