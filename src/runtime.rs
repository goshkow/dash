use super::*;
use library::{network, now, Prefs, Report, SavedShelf};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Default)]
pub struct Runtime {
    pub updater: crate::update::Updater,
    // Shared by the hero, sidebar, asset retention and row for one render only.
    pub home_frame: Option<Vec<usize>>,
    #[cfg(test)]
    pub opened: Vec<String>,
    pub matches: HashMap<String, Option<(u32, String)>>,
    pub curation: std::cell::RefCell<crate::curation::Curation>,
    pub transfers: Vec<library::downloads::Transfer>,
    pub transfer_msg: String,
    transfer_wake: Option<async_channel::Sender<()>>,
    pub cancel_download: Option<(Target, String)>,
    pub transfer_busy: bool,
    pub steam_request: Option<(u32, Instant)>,
    pub results: library::search::Results,
    pub searching: bool,
    lookup_revision: u64,
    search_cache:
        std::collections::VecDeque<(library::Region, String, Instant, library::search::Results)>,
    pub recommendations: std::cell::RefCell<Option<(Page, usize, u64, usize, Instant, Vec<usize>)>>,
    pub product_epic: HashSet<String>,
    pub prices: HashMap<(u32, library::Region), Option<String>>,
    epic_requests: Option<std::sync::mpsc::Sender<epic_social::SignIn>>,
    pub epic_busy: bool,
    pub steam_busy: bool,
    social_generation: u64,
    steam_queue: Option<async_channel::Receiver<Contact>>,
    pub steam_enabled: bool,
    pub steam_public: bool,
    pub epic_enabled: bool,
    pub epic_error: Option<&'static str>,
    pub epic_live: bool,
    pub user: u64,
    pub name: String,
    pub avatar: Option<PathBuf>,
    // Steam also reports games that were started before DASH.
    pub steam_game: u32,
    pub external_epic: HashSet<String>,
    pub prefs: Prefs,
    pub hidden_steam: HashSet<u32>,
    pub pending_news: HashSet<u32>,
    pub launch_serial: u64,
    pub pending: HashMap<String, u64>,
    pub contacts: Vec<Contact>,
    pub profiles: HashMap<u64, Option<network::PublicProfile>>,
    pub live: bool,
    pub loading: bool,
    pub drives: BTreeMap<char, (u64, u64)>,
    pub steam_drives: BTreeMap<char, (PathBuf, u64)>,
    pub picked: Option<PathBuf>,
    pub playing: HashSet<String>,
    pub starting: HashSet<String>,
    pub feed: HashMap<String, network::Story>,
    pub feed_at: Option<Instant>,
    pub news: HashMap<u32, Vec<network::Story>>,
    pub info: HashMap<u32, network::GameInfo>,
    pub blocked_names: HashSet<String>,
    pub blocked_apps: HashSet<u32>,
    pub rates: crate::product::Rates,
    pub catalog_end: bool,
    pub catalog_offset: usize,
    pub more_pending: std::cell::Cell<bool>,
    pub shop: Option<network::Storefront>,
    pub spotlight_ids: std::cell::OnceCell<Vec<usize>>,
    pub shop_index: std::cell::OnceCell<crate::view::ShopIndex>,
    pub shop_updated: Option<Instant>,
    pub shop_refresh: bool,
    pub shop_generation: u64,
    pub status: String,
    pub session: u64,
    fingerprint: u64,
    checkout: Option<Instant>,
    last_licenses: Option<Instant>,
    pub(super) steam_licenses: Vec<Game>,
    pub(super) revision: u64,
    pub error: String,
}

impl Runtime {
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
            Store::Epic if !self.epic_enabled => "Нужна настройка EOS",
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
    fn same_game(f: &Contact, g: &Game) -> bool {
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
        self.games
            .iter()
            .position(|g| Self::same_game(f, g) && !self.hidden(g))
    }
    pub fn contact_title(&self, i: usize) -> String {
        let f = &self.rt.contacts[i];
        if self.blocked(f.app, &f.game) {
            return "В игре".into();
        }
        self.contact_game(i)
            .map(|id| self.games[id].title.clone())
            .unwrap_or_else(|| {
                let f = &self.rt.contacts[i];
                if f.game.is_empty() && f.app != 0 {
                    format!("Игра Steam #{}", f.app)
                } else {
                    f.game.clone()
                }
            })
    }
    pub fn name(&self) -> String {
        if self.rt.name.is_empty() {
            "Мой профиль".into()
        } else {
            self.rt.name.clone()
        }
    }
    pub fn refresh_hidden(&mut self) {
        self.rt.blocked_names.clear();
        self.rt.blocked_apps = self.rt.hidden_steam.clone();
        // Keep a cross-store identity even when a hidden game is uninstalled.
        for (uid, (id, title)) in &self.rt.prefs.hidden_metadata {
            if self.rt.prefs.hidden.contains(uid) {
                if *id > 0 {
                    self.rt.blocked_apps.insert(*id);
                }
                self.rt.blocked_names.insert(model::normalize(title));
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
                        .map(|name| model::normalize(name))
                        .filter(|n| !n.is_empty()),
                );
                let name = crate::model::normalize(&g.title);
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
                self.rt.blocked_names.insert(model::normalize(&row.name));
            }
        }
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
        self.rt.home_frame = None;
        self.rt.recommendations.get_mut().take();
        let history = self.rt.curation.get_mut().history.clone();
        self.rt.curation.get_mut().reset(history);
    }
    pub fn blocked(&self, id: u32, name: &str) -> bool {
        (id > 0 && (self.rt.hidden_steam.contains(&id) || self.rt.blocked_apps.contains(&id)))
            || (!self.rt.blocked_names.is_empty()
                && self
                    .rt
                    .blocked_names
                    .contains(&crate::model::normalize(name)))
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
    pub fn is_playing(&self, g: &Game) -> bool {
        self.rt.external_epic.contains(&g.uid)
            || (g.steam != 0 && self.rt.steam_game == g.steam)
            || (self.rt.playing.contains(&g.uid) && !self.rt.starting.contains(&g.uid))
    }
    pub(super) fn set_steam_game(&mut self, id: u32) -> bool {
        if self.rt.steam_game == id {
            return false;
        }
        let previous =
            (self.motion && self.page == P::Home && !self.rt.loading).then(|| self.current());
        self.rt.steam_game = id;
        if id != 0 && self.games.iter().any(|g| self.visible(g) && g.steam == id) {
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
            ids.extend(
                self.games
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| self.public_game(g))
                    .map(|(i, _)| i),
            );
            ids.sort_by_cached_key(|&i| {
                let g = &self.games[i];
                (
                    !self.is_playing(g),
                    !self.rt.playing.contains(&g.uid),
                    g.stamp == 0 && g.time == 0,
                    Reverse(g.stamp),
                    !g.available(None, true),
                )
            });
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
    pub fn epic_price(&self, title: &str) -> Option<&str> {
        self.rt
            .shop
            .as_ref()
            .filter(|s| s.region == self.region)?
            .epic_prices
            .get(&model::normalize(title))
            .map(String::as_str)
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
            || matches!(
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
                .is_some_and(|p| p.listings().any(|o| o.id == id && o.epic));
        (id, epic)
    }
    pub fn product(&self, i: usize) -> A {
        let (id, epic) = self.stores(i);
        if id != 0 && epic {
            return A::Show(D::Prices(i));
        }
        if id == 0 {
            A::Ui(Cmd::External(Route::Epic(i)))
        } else {
            A::Ui(Cmd::Link(id, Link::Store))
        }
    }
    pub fn startup(&mut self, cx: &mut Cx) {
        if self.demo {
            return;
        }
        self.sync(cx);
        let (rescan, finished) = async_channel::bounded(1);
        let (wake, rx) = async_channel::bounded(1);
        self.rt.transfer_wake = Some(wake);
        cx.spawn(async move |weak, cx| {
            let mut last = Instant::now();
            let mut tracker = library::downloads::Tracker::default();
            loop {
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
                    for entry in &mut next {
                        if let Some(old) =
                            app.rt.transfers.iter().find(|t| t.target == entry.target)
                        {
                            entry.sample(old, now.duration_since(last).as_secs_f64());
                        }
                    }
                    let mut timed_out = false;
                    for row in app.rt.transfers.iter().filter(|r| r.requested.is_some()) {
                        if row.keep_waiting(now, &next) {
                            next.push(row.clone());
                        } else if !next.iter().any(|r| r.matches(&row.target)) {
                            timed_out = true;
                        }
                    }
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
                        if !app.rt.transfer_busy {
                            app.rt.transfer_msg.clear();
                        }
                        if app.rt.transfers.iter().any(|old|!next.iter().any(|t|t.matches(&old.target)) && old.requested.is_none()) {
                            let _=rescan.try_send(());
                        }
                        app.rt.transfers = next;
                        if timed_out {
                            app.rt.transfer_msg =
                                "Клиент не подтвердил установку. Проверьте его очередь.".into();
                        }
                        cx.notify();
                    }
                    if matches!(app.page, P::Home | P::Shop | P::Sale(_)) && app.shop_expired() {
                        app.update_page(cx);
                    }
                    if let Some((id,since))=app.rt.steam_request{
                        use library::downloads::Phase;
                        let active=app.rt.transfers.iter().any(|t|t.target==Target::Steam(id)&&matches!(t.phase,Phase::Downloading|Phase::Verifying|Phase::Staging));
                        if active || since.elapsed().as_secs()>=45 {
                            if !active {app.notice("Steam не подтвердил загрузку за 45 секунд.");}
                            app.rt.steam_request=None;
                            app.rt.transfer_msg=if active {String::new()} else {"Steam не подтвердил начало загрузки. Повторный запрос не отправлен.".into()};
                            cx.notify();
                        }
                    }
                    app.poll_seconds()
                }) else {
                    break;
                };
                last = now;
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
        // Keep external sessions out of the playtime recorder. Steam owns those hours.
        cx.spawn(async move |weak, cx| loop {
            let Ok(paths) = weak.update(cx, |app, _| {
                app.games
                    .iter()
                    .flat_map(|g| {
                        g.sources
                            .iter()
                            .filter(|s| matches!(s.target, Target::Epic(_)) && s.dir.is_absolute())
                            .map(|s| (g.uid.clone(), s.dir.clone()))
                    })
                    .collect::<Vec<_>>()
            }) else {
                break;
            };
            let (id, epic) = cx
                .background_executor()
                .spawn(async move {
                    let active = paths
                        .into_iter()
                        .filter(|(_, path)| native::active(path))
                        .map(|(uid, _)| uid)
                        .collect::<HashSet<_>>();
                    (native::steam_game(), active)
                })
                .await;
            if weak
                .update(cx, |app, cx| {
                    if app.rt.external_epic != epic {
                        if !epic.is_empty() {
                            app.slide = 0;
                            app.studio.home_tab = HomeTab::Recent;
                        }
                        app.rt.external_epic = epic;
                        cx.notify();
                    }
                    if app.set_steam_game(id) {
                        app.wake_transfers();
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        })
        .detach();
        cx.spawn(async move |weak, cx| loop {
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
                let ticket = app.refresh_ticket();
                if ticket.is_some()
                    && app
                        .rt
                        .last_licenses
                        .is_none_or(|t| t.elapsed().as_secs() >= app.license_intervals().1)
                {
                    app.refresh_steam_licenses(cx);
                }
                ticket
            }) else {
                break;
            };
            let Some((session, revision, previous)) = ticket else {
                continue;
            };
            let data = cx
                .background_executor()
                .spawn(async move {
                    let sources = library::Sources::detect();
                    let stamp = sources.fingerprint();
                    if stamp == previous {
                        return None;
                    }
                    let report = sources.scan();
                    // If a manifest is being written, wait for a stable snapshot.
                    (stamp == sources.fingerprint()).then_some((stamp, report))
                })
                .await;
            let Some((stamp, report)) = data else {
                continue;
            };
            if weak
                .update(cx, |app, cx| {
                    if app.refresh_ticket() != Some((session, revision, previous)) {
                        return;
                    }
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
                    let refresh_search = app.region != report.region || app.rt.user != report.user;
                    app.apply_report(report);
                    if refresh_search && !app.store_query.is_empty() {
                        app.lookup(cx);
                    }
                    app.record_platform_totals(cx);
                    if contacts_changed {
                        app.refresh_friends(cx);
                    }
                    app.update_page(cx);
                    cx.notify();
                })
                .is_err()
            {
                break;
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
        } else if matches!(self.page, P::Game(i) if self.games.get(i).is_some_and(|g| !g.owned)) {
            (5, 60)
        } else {
            (15, 300)
        }
    }

    pub(super) fn refresh_ticket(&self) -> Option<(u64, u64, u64)> {
        (!self.rt.loading
            && self.rt.playing.is_empty()
            && self.popup == D::None
            && !self.editing
            && !self.studio.rearrange
            && self.studio.flight.is_none()
            && (self.target - self.scroll).abs() < 0.5)
            .then_some((self.rt.session, self.rt.revision, self.rt.fingerprint))
    }

    pub fn sync(&mut self, cx: &mut Cx) {
        if self.demo || self.rt.loading {
            return;
        }
        if !self.rt.playing.is_empty() {
            self.notice("Дождитесь окончания игровой сессии, чтобы обновить библиотеку.");
            cx.notify();
            return;
        }
        self.rt.loading = true;
        self.popup = D::None;
        let worker = cx.background_executor().spawn(async {
            let sources = library::Sources::detect();
            (sources.fingerprint(), sources.scan())
        });
        cx.spawn(async move |weak, cx| {
            let (stamp, report) = worker.await;
            let _ = weak.update(cx, |app, cx| {
                app.rt.fingerprint = stamp;
                app.apply_report(report);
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
                app.start_epic(epic_social::SignIn::Restore, cx);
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
            let user = self.rt.user;
            let ticket = Prefs::ticket();
            cx.background_executor()
                .spawn(async move {
                    let _ = prefs.save_version(user, ticket);
                })
                .detach();
        }
    }
    pub fn apply_report(&mut self, report: Report) {
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
        let Report {
            mut games,
            contacts,
            drives,
            user,
            name,
            avatar,
            prefs,
            groups,
            ..
        } = report;
        let same_profile = self.rt.session != 0 && user == self.rt.user;
        self.rt.session += 1;
        self.rt.recommendations.get_mut().take();
        if self.rt.loading || !same_profile || self.region != report.region {
            self.rt.news.clear();
            self.rt.feed.clear();
            self.rt.feed_at = None;
            self.rt.info.clear();
            self.rt.pending_news.clear();
            self.rt.prices.clear();
            self.rt.matches.clear();
            self.rt.search_cache.clear();
            self.rt.results = Default::default();
            self.rt.searching = false;
            self.rt.lookup_revision += 1;
            self.rt.transfers.retain(|t| t.requested.is_none());
            self.rt.profiles.clear();
            self.rt.shop = None;
            self.rt.shop_refresh = false;
            self.rt.shop_updated = None;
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
        self.rt.drives = drives;
        self.rt.steam_drives = report.steam_drives;
        self.rt.name = name;
        self.rt.avatar = avatar;
        self.rt.user = user;
        // A manifest scan alone cannot see never-installed Steam purchases.
        if same_profile && self.rt.steam_enabled {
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
                if old.owned {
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
                    if new.steam == 0 && old.steam != 0 {
                        apply_metadata(new, old.steam);
                    }
                    acquired.insert(i, next);
                } else if !games
                    .iter()
                    .any(|new| new.uid == old.uid || (old.steam > 0 && new.steam == old.steam))
                {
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
        let mut shelves: Vec<_> = stored
            .iter()
            .filter(|s| s.special <= 3 && !library::hidden_name(&s.name))
            .map(|s| {
                let mut items: Vec<_> = s
                    .items
                    .iter()
                    .filter_map(|u| indices.get(u).copied())
                    .collect();
                if s.special > 0 {
                    for &i in &all {
                        if !items.contains(&i) {
                            items.push(i)
                        }
                    }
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
        for g in games.iter_mut().filter(|g| !g.sources.is_empty()) {
            if let Some((id, _)) = self.rt.matches.get(&g.uid).and_then(Option::as_ref) {
                if *id > 0 && g.steam == 0 {
                    apply_metadata(g, *id);
                }
            }
            prefs.restore_source(g);
        }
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
        self.rt.prefs = prefs;
        self.studio.cancel_motion();
        self.studio.shown_page = None;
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
                            .then(|| games.iter().position(|v| v.steam == g.steam))
                            .flatten()
                    })
                    .filter(|&next| {
                        !hidden.contains(&games[next].steam) && !excluded.contains(&games[next].uid)
                    })
            };
            let page = |p: Page| match p {
                P::Game(i) => remap(i).map(P::Game),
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
            if matches!(self.page, P::Game(_)) {
                self.page = P::Games;
            }
            self.scroll = 0.;
            self.target = 0.;
        }
        self.games = games;
        self.refresh_hidden();
        self.slide %= self.featured().len();
    }
    pub(super) fn merge_steam(&mut self, game: Game) {
        let (i, was_owned) = merge_license(&mut self.games, game);
        let g = &mut self.games[i];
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

    fn replace_contacts(&mut self, store: Store, contacts: Vec<Contact>) {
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
        if store == Store::Epic {
            for p in &mut contacts {
                if let Some(prev) = self
                    .rt
                    .contacts
                    .iter_mut()
                    .find(|q| q.store == store && q.id == p.id)
                {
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

    fn add_contact_games(&mut self) {
        for f in &self.rt.contacts {
            if f.availability == Availability::Private
                || !f.playing()
                || f.app == 0
                || f.game.is_empty()
                || self.blocked(f.app, &f.game)
            {
                continue;
            }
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
        }
    }
    fn refresh_steam_licenses(&mut self, cx: &mut Cx) {
        if self.rt.steam_enabled {
            let session = self.rt.social_generation;
            let user = self.rt.user;
            self.rt.last_licenses = Some(Instant::now());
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
                    app.rt.steam_licenses = games;
                    app.rt.shop_index.take();
                    app.rt.spotlight_ids.take();
                    app.rt.recommendations.get_mut().take();
                    app.refresh_hidden();
                    app.update_page(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }
    fn refresh_friends(&mut self, cx: &mut Cx) {
        if let Some(rx) = self.rt.steam_queue.take() {
            rx.close();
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
    pub fn connect_epic(&mut self, cx: &mut Cx) {
        self.start_epic(epic_social::SignIn::Portal, cx);
    }

    fn start_epic(&mut self, mode: epic_social::SignIn, cx: &mut Cx) {
        use epic_social::SignIn;
        if self.demo || self.rt.epic_busy || self.rt.epic_live {
            return;
        }
        self.rt.epic_enabled = epic_social::ready();
        if !self.rt.epic_enabled {
            if mode == SignIn::Portal {
                self.notice("В этой сборке доступна локальная библиотека Epic. Вход для друзей пока недоступен.");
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
        self.rt.epic_requests = Some(requests);
        std::thread::spawn(move || epic_social::run(tx, modes));
        cx.spawn(async move |weak, cx| loop {
            let result = match rx.recv().await {
                Ok(result) => result,
                Err(_) => {
                    let _ = weak.update(cx, |app, cx| {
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
        if self.demo || self.rt.loading {
            return;
        }
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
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
        if p.save(self.rt.user).is_err() {
            self.notice("Не удалось сохранить библиотеку в LocalAppData. Проверьте доступ к папке DashLauncher.");
        }
    }
    fn shop_expired(&self) -> bool {
        !self.rt.shop_refresh
            && self
                .rt
                .shop_updated
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(7200))
    }
    fn refresh_library_news(&mut self, cx: &mut Cx) {
        if self.rt.prefs.hide_library_news
            || self
                .rt
                .feed_at
                .is_some_and(|t| t.elapsed().as_secs() < 7200)
        {
            return;
        }
        let mut games = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.public_game(g) && g.store != Store::Local)
            .map(|(i, g)| {
                (
                    g.uid.clone(),
                    g.title.clone(),
                    self.stores(i).0,
                    g.store == Store::Epic || g.available(Some(Store::Epic), false),
                    g.installed(),
                    g.time,
                )
            })
            .collect::<Vec<_>>();
        if games.is_empty() {
            return;
        }
        games.sort_by_key(|g| std::cmp::Reverse((g.4, g.5)));
        self.rt.feed_at = Some(Instant::now());
        let user = self.rt.user;
        let (tx, rx) = async_channel::unbounded();
        if games.iter().any(|g| g.3) {
            let epic = games
                .iter()
                .filter(|g| g.3)
                .map(|g| (g.0.clone(), model::normalize(&g.1)))
                .collect::<Vec<_>>();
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
        let steam = games
            .into_iter()
            .filter(|g| g.2 != 0)
            .take(32)
            .collect::<Vec<_>>();
        for lane in 0..3 {
            let jobs = steam
                .iter()
                .skip(lane)
                .step_by(3)
                .map(|g| (g.0.clone(), g.2))
                .collect::<Vec<_>>();
            let tx = tx.clone();
            cx.background_executor()
                .spawn(async move {
                    for (uid, id) in jobs {
                        if tx.is_closed() {
                            break;
                        }
                        if let Some(article) =
                            network::news(id).into_iter().max_by_key(|s| s.timestamp)
                        {
                            let _ = tx.send_blocking((uid, article));
                        }
                    }
                })
                .detach();
        }
        drop(tx);
        cx.spawn(async move |weak, cx| {
            while let Ok((uid, article)) = rx.recv().await {
                if weak
                    .update(cx, |app, cx| {
                        if app.rt.user != user {
                            return false;
                        }
                        if app
                            .rt
                            .feed
                            .get(&uid)
                            .is_none_or(|s| s.timestamp < article.timestamp)
                        {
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
    pub fn update_page(&mut self, cx: &mut Cx) {
        if self.demo || self.rt.loading {
            return;
        }
        if self.page == P::Games {
            self.refresh_library_news(cx);
        }
        if let D::Friend(i) = self.popup {
            let person = &self.rt.contacts[i];
            if let Some(id) = if person.store == Store::Steam {
                Some(person.id)
            } else {
                person.linked_steam
            } {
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
            if (g.steam > 0
                || g.store == Store::Epic
                || (g.store == Store::Local && self.rt.prefs.lookup_art.contains(&g.uid)))
                && !self.rt.prefs.private.contains(&g.uid)
                && !self.rt.matches.contains_key(&g.uid)
            {
                let (uid, title, id, region, user) = (
                    g.uid.clone(),
                    g.title.clone(),
                    g.steam,
                    self.region,
                    self.rt.user,
                );
                self.rt.matches.insert(uid.clone(), None);
                let job = cx
                    .background_executor()
                    .spawn(async move { library::search::counterpart(&title, id, region) });
                cx.spawn(async move |weak, cx| {
                    let pair = job.await;
                    let _ = weak.update(cx, |app, cx| {
                        if app.rt.user != user {
                            return;
                        }
                        if pair.0 != 0 {
                            if let Some(game) =
                                app.games.iter_mut().find(|g| g.uid == uid && g.steam == 0)
                            {
                                apply_metadata(game, pair.0);
                            }
                        }
                        app.rt.matches.insert(uid, Some(pair));
                        if matches!(app.popup, D::Prices(_)) || matches!(app.page, P::Game(_)) {
                            app.update_page(cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        if let Some(i) = selected.filter(|&i| {
            self.stores(i).0 != 0 && (!self.games[i].owned || matches!(self.popup, D::Prices(_)))
        }) {
            let key = (self.stores(i).0, self.region);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.rt.prices.entry(key) {
                slot.insert(None);
                let job = cx
                    .background_executor()
                    .spawn(async move { network::price(key.0, key.1) });
                cx.spawn(async move |weak, cx| {
                    let result = job.await.unwrap_or_else(|| "Проверить в Steam".into());
                    let _ = weak.update(cx, |app, cx| {
                        app.rt.prices.insert(key, Some(result));
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        if (matches!(self.page, P::Shop | P::Sale(_))
            || (self.page == P::Home && self.rt.session > 0 && self.rt.shop.is_some())
            || (!cfg!(test) && self.rt.session > 0 && self.rt.shop.is_none()))
            && (self
                .rt
                .shop
                .as_ref()
                .is_none_or(|s| s.region != self.region)
                || self.shop_expired())
        {
            let region = self.region;
            // Drop old prices when the store is refreshed. Search and checkout
            // should never keep a previous sale price for the rest of the session.
            self.rt.prices.clear();
            self.rt.catalog_end = false;
            self.rt.catalog_offset = 0;
            self.rt.shop_generation += 1;
            let ticket = self.rt.shop_generation;
            self.rt.shop_refresh = true;
            if self.rt.shop.as_ref().is_none_or(|s| s.region != region) {
                self.rt.shop_index.take();
                self.rt.spotlight_ids.take();
                self.rt.shop = Some(network::Storefront {
                    region,
                    ..Default::default()
                });
            }
            let mut interests: Vec<_> = self
                .games
                .iter()
                .filter(|g| self.public_game(g) && g.steam != 0 && (g.time > 0 || g.favorite))
                .map(|g| {
                    (
                        g.steam,
                        1 + (g.time as f32 / 60.).sqrt().min(20.) as i32
                            + if g.favorite { 8 } else { 0 },
                    )
                })
                .collect();
            interests.sort_by_key(|row| std::cmp::Reverse(row.1));
            interests.truncate(8);
            let local_tastes = self
                .games
                .iter()
                .filter(|g| self.public_game(g) && (g.time > 0 || g.favorite))
                .map(|g| {
                    (
                        crate::model::normalize(&g.title),
                        1 + (g.time as f32 / 60.).sqrt().min(20.) as i32
                            + if g.favorite { 8 } else { 0 },
                    )
                })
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
            let shop_user = self.rt.user;
            let (tx, rx) = async_channel::unbounded();
            std::thread::spawn(move || {
                network::store_stream(region, &interests, &local_tastes, |data| {
                    let _ = tx.send_blocking(data);
                })
            });
            cx.spawn(async move |weak, cx| {
                while let Ok(data) = rx.recv().await {
                    if !matches!(
                        weak.update(cx, |app, cx| {
                            if app.region != region
                                || app.rt.user != shop_user
                                || app.rt.shop_generation != ticket
                            {
                                return false;
                            }
                            if data.complete || app.rt.shop.as_ref().is_none_or(|p| !p.complete) {
                                app.rt.shop_index.take();
                                app.rt.spotlight_ids.take();
                                if data.complete {
                                    for row in data
                                        .listings()
                                        .filter(|r| app.rt.blocked_apps.contains(&r.id))
                                    {
                                        app.rt.blocked_names.insert(model::normalize(&row.name));
                                    }
                                    app.prepare_spotlights(&data);
                                }
                                app.rt.shop = Some(data);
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
                    if app.rt.shop_generation == ticket && app.rt.user == shop_user {
                        app.rt.shop_refresh = false;
                        app.rt.shop_updated = Some(Instant::now());
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if let P::Game(i) = self.page {
            let id = self.stores(i).0;
            if id == 0 || self.rt.news.contains_key(&id) {
                return;
            }
            if !self.rt.pending_news.insert(id) {
                return;
            }
            let session = self.rt.session;
            let region = self.region;
            let info = cx
                .background_executor()
                .spawn(async move { network::game_info(id, region) });
            cx.spawn(async move |weak, cx| {
                let info = info.await;
                let _ = weak.update(cx, |app, cx| {
                    app.rt.info.insert(id, info);
                    cx.notify();
                });
            })
            .detach();
            for (n, award) in self.games[i].awards.iter().take(6).enumerate() {
                if award.image.is_some() {
                    continue;
                }
                let Some(url) = award.remote.clone() else {
                    continue;
                };
                let fetch = cx
                    .background_executor()
                    .spawn(async move { network::image_cache(&url) });
                cx.spawn(async move |weak, cx| {
                    let Some(file) = fetch.await else { return };
                    let _ = weak.update(cx, |app, cx| {
                        if app.rt.session == session {
                            let Some(award) =
                                app.games.get_mut(i).and_then(|g| g.awards.get_mut(n))
                            else {
                                return;
                            };
                            award.image = Some(file);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            let job = cx
                .background_executor()
                .spawn(async move { network::news(id) });
            cx.spawn(async move |weak, cx| {
                let data = job.await;
                let _ = weak.update(cx, |app, cx| {
                    app.rt.pending_news.remove(&id);
                    app.rt.news.insert(id, data);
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
        self.rt.prefs.shortcuts.push((title.clone(), file.clone()));
        let id = library::add_file(&mut self.games, &title, file);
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
    pub fn game_action(&mut self, i: usize, action: GameAction, cx: &mut Cx) {
        use GameAction::*;
        let Some(g) = self.games.get(i) else {
            return;
        };
        let uid = g.uid.clone();
        let store = g.store;
        let steam = g.steam;
        let mut uri = None;
        self.popup = D::None;
        match action {
            Launch => {
                if self.demo {
                    self.act(A::Run(i), cx)
                } else {
                    self.execute(i, cx)
                }
            }
            Cancel => {
                if self.rt.starting.remove(&uid) {
                    self.rt.pending.remove(&uid);
                    self.rt.playing.remove(&uid);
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
                self.refresh_hidden();
                self.save();
                self.popup = D::Hidden;
            }
            Private => {
                if !self.rt.prefs.private.remove(&uid) {
                    self.rt.prefs.private.insert(uid);
                }
                self.slide = 0;
                self.save();
            }
            Files => {
                if !g.sources.iter().any(|source| native::folder(&source.dir)) {
                    self.notice("Не удалось открыть папку игры.");
                }
            }
            Client => match store {
                Store::Steam => uri = Some(format!("steam://nav/games/details/{steam}")),
                Store::Epic => uri = Some("com.epicgames.launcher://library".to_string()),
                Store::Local => self.popup = D::Sources(i),
            },
            Properties => self.popup = D::Sources(i),
            Remove => {
                if self.demo {
                    self.act(A::Delete(i), cx)
                } else {
                    match store {
                        Store::Steam => uri = Some(format!("steam://uninstall/{steam}")),
                        Store::Epic => uri = Some("com.epicgames.launcher://library".to_string()),
                        Store::Local => self.command(Cmd::Forget(i), cx),
                    }
                }
            }
        }
        if let Some(uri) = uri {
            self.open_link(uri, cx);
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
        let Some((target, title)) = self.rt.cancel_download.take() else {
            return;
        };
        self.popup = D::None;
        if !self
            .rt
            .transfers
            .iter()
            .any(|t| t.target == target && t.cancellable() && t.title == title)
        {
            self.rt.transfer_msg = "Очередь уже изменилась. Команда не отправлена.".into();
            return;
        }
        if self.rt.transfer_busy {
            self.rt.transfer_msg = "Дождитесь ответа клиента и повторите отмену.".into();
            return;
        }
        self.request_download(target, title, download_control::Command::Cancel, cx);
    }
    pub fn poll_seconds(&self) -> u64 {
        use library::downloads::Phase;
        let active = |t: &library::downloads::Transfer| {
            matches!(
                t.phase,
                Phase::Downloading | Phase::Verifying | Phase::Staging
            )
        };
        let watching = match self.page {
            P::Downloads => self.rt.transfers.iter().any(active),
            P::Game(i) => self
                .games
                .get(i)
                .and_then(|g| self.transfer_for(g))
                .is_some_and(|n| active(&self.rt.transfers[n])),
            _ => false,
        };
        if watching {
            1
        } else {
            4
        }
    }
    pub fn transfer_for(&self, g: &Game) -> Option<usize> {
        if !g.owned {
            return None;
        }
        let target = g.sources.first().map(|s| s.target.clone()).or_else(|| {
            (g.store == Store::Steam && g.steam != 0).then_some(Target::Steam(g.steam))
        })?;
        self.rt.transfers.iter().position(|t| t.matches(&target))
    }
    pub fn control_transfer(&mut self, index: usize, cx: &mut Cx) {
        use download_control::Command;
        use library::downloads::Phase;
        let Some(row) = self.rt.transfers.get(index) else {
            return;
        };
        if matches!(row.target, Target::Steam(_)) && row.phase == Phase::Downloading {
            self.goto(P::Downloads);
            return;
        }
        let title = self
            .games
            .iter()
            .find(|g| g.sources.iter().any(|s| row.matches(&s.target)))
            .map(|g| g.title.clone())
            .unwrap_or_else(|| row.title.clone());
        let command = match row.phase {
            Phase::Update => Command::Update,
            Phase::Paused | Phase::Queued => Command::Resume,
            Phase::Downloading => Command::Pause,
            _ => {
                self.goto(P::Downloads);
                return;
            }
        };
        self.request_download(row.target.clone(), title, command, cx);
    }
    fn request_download(
        &mut self,
        target: Target,
        title: String,
        op: download_control::Command,
        cx: &mut Cx,
    ) {
        if self.rt.transfer_busy {
            return;
        }
        let steam = matches!(target, Target::Steam(_));
        if steam
            && !matches!(
                op,
                download_control::Command::Update | download_control::Command::Resume
            )
        {
            self.rt.transfer_msg =
                "Steam не поддерживает эту команду для отдельной игры в фоновом режиме.".into();
            cx.notify();
            return;
        }
        let steam_id = if let Target::Steam(id) = target {
            if self.rt.steam_request.is_some() {
                self.rt.transfer_msg = "Ожидаем ответа Steam…".into();
                cx.notify();
                return;
            }
            if !self.rt.prefs.steam_commands {
                self.popup = D::SteamConfirm(id, SteamRequest::Update);
                cx.notify();
                return;
            }
            Some(id)
        } else {
            None
        };
        self.rt.transfer_busy = true;
        if let Some(id) = steam_id {
            self.rt.steam_request = Some((id, Instant::now()));
        }
        self.wake_transfers();
        self.rt.transfer_msg = format!("Отправляем запрос для «{title}»…");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let store = target.store();
            let ok = cx
                .background_executor()
                .spawn(async move {
                    if cfg!(test) {
                        return false;
                    }
                    match target {
                        Target::Steam(id) => native::install(id, None),
                        Target::Epic(_) => download_control::invoke(store, &title, op),
                        _ => false,
                    }
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                app.rt.transfer_busy = false;
                if !ok && steam_id.is_some() {
                    app.rt.steam_request = None;
                    app.notice("Не удалось передать запрос Steam.");
                }
                app.wake_transfers();
                app.rt.transfer_msg = if ok {
                    if steam_id.is_some() && app.rt.steam_request.is_none() {
                        String::new()
                    } else {
                        "Команда передана. Ожидаем подтверждения клиента.".into()
                    }
                } else {
                    format!("{} не подтвердил действие.", store.label())
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn lookup(&mut self, cx: &mut Cx) {
        self.rt.lookup_revision += 1;
        let version = self.rt.lookup_revision;
        let q = self.store_query.trim().to_owned();
        self.rt.results = Default::default();
        self.scroll = 0.;
        self.target = 0.;
        self.rt.searching = q.chars().count() >= 2;
        if !self.rt.searching {
            return;
        }
        let region = self.region;
        let key = model::normalize(&q);
        if let Some((_, _, _, hits)) = self
            .rt
            .search_cache
            .iter()
            .find(|(r, k, t, _)| *r == region && *k == key && t.elapsed().as_secs() < 900)
        {
            self.rt.results = hits.clone();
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
            while let Ok((mut rows, complete)) = rx.recv().await {
                if !matches!(
                    weak.update(cx, |a, cx| {
                        if a.rt.lookup_revision != version || a.region != region {
                            return false;
                        }
                        for g in a
                            .games
                            .iter()
                            .filter(|g| a.visible(g) && g.available(Some(Store::Epic), false))
                        {
                            if let Some(r) = rows.rows.iter_mut().find(|r| g.matches_name(&r.title))
                            {
                                r.epic = true;
                            } else if g.score(&a.store_query, true) >= 80 {
                                rows.rows.push(library::search::Match {
                                    title: g.title.clone(),
                                    epic: true,
                                    ..Default::default()
                                });
                            }
                        }
                        for g in a.games.iter().filter(|g| g.steam > 0 && !a.hidden(g)) {
                            if let Some(row) =
                                rows.rows.iter_mut().find(|r| g.matches_name(&r.title))
                            {
                                if row.steam.is_none() {
                                    let price =
                                        a.rt.shop
                                            .as_ref()
                                            .and_then(|p| p.listings().find(|o| o.id == g.steam))
                                            .map_or("В Steam", |o| o.cost.as_str());
                                    row.steam = Some((g.steam, price.to_owned()));
                                }
                            }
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
                        a.rt.results = rows;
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

    pub fn needs_choice(&self, i: usize) -> bool {
        let g = &self.games[i];
        g.available(Some(Store::Steam), false)
            && g.available(Some(Store::Epic), false)
            && !g.available(None, true)
    }

    pub fn execute(&mut self, i: usize, cx: &mut Cx) {
        if self.needs_choice(i) {
            self.popup = D::Choose(i, true);
            return;
        }
        self.execute_selected(i, cx)
    }
    pub fn destinations(&self, i: usize) -> BTreeMap<char, (PathBuf, u64)> {
        match self.games[i].store {
            Store::Steam => self.rt.steam_drives.clone(),
            Store::Epic => self
                .rt
                .drives
                .iter()
                .map(|(&disk, &(_, free))| (disk, (format!("{disk}:\\").into(), free)))
                .collect(),
            _ => Default::default(),
        }
    }
    pub fn begin_install(&mut self, i: usize, disk: Option<char>, cx: &mut Cx) {
        let Some(g) = self.games.get(i) else { return };
        let Some(source) = g.sources.first() else {
            return;
        };
        let target = source.target.clone();
        let store = target.store();
        if self.rt.transfer_busy
            || g.installed()
            || matches!(target, Target::File(_) | Target::Steam(0))
            || disk.is_some_and(|d| !self.destinations(i).contains_key(&d))
        {
            return;
        }
        if self.rt.transfers.iter().any(|r| r.matches(&target)) {
            self.popup = D::None;
            return;
        }
        if let (Target::Steam(id), false) = (&target, self.rt.prefs.steam_commands) {
            self.popup = D::SteamConfirm(*id, SteamRequest::Install(disk));
            cx.notify();
            return;
        }
        self.popup = D::None;
        let title = g.title.clone();
        self.rt.transfers.insert(
            0,
            library::downloads::Transfer::pending(target.clone(), title.clone(), disk),
        );
        self.rt.transfer_msg = format!("Открываем установку «{title}» в {}…", store.label());
        #[cfg(test)]
        {
            self.rt
                .opened
                .push(library::launch_url(&target, false).unwrap());
            let _ = cx;
        }
        #[cfg(not(test))]
        {
            self.rt.transfer_busy = true;
            let user = self.rt.user;
            cx.spawn(async move|weak,cx|{
                let query=title.clone();
                let request=target.clone();
                let (opened,selected)=cx.background_executor().spawn(async move{
                    let ok=match request{
                        Target::Steam(id)=>return (native::install(id,disk),disk.is_some()),
                        Target::Epic(_)=>download_control::invoke(store,&query,download_control::Command::Install),
                        _=>false,
                    };
                    (ok,ok && disk.is_some_and(|d|download_control::select_disk(store,&query,d)))
                }).await;
                let _=weak.update(cx,|app,cx|{
                    app.rt.transfer_busy=false;
                    if user!=app.rt.user{return;}
                    if !opened{app.notice("Клиент не принял запрос установки.");app.rt.transfers.retain(|r|r.target!=target||r.requested.is_none());}
                    let client=store.label();
                    app.rt.transfer_msg=match (opened,selected,disk){
                        (_,_,_) if app.rt.transfers.iter().any(|r|r.requested.is_none()&&r.matches(&target))=>String::new(),
                        (false,_,_)=>format!("Клиент {client} не предоставил установку «{title}». Откройте его библиотеку."),
                        (true,_,_) if store==Store::Steam=>"Команда передана. Ожидаем подтверждения Steam.".into(),
                        (true,true,Some(d))=>format!("Выбран диск {d}. Подтвердите установку «{title}» в {client}."),
                        (true,false,Some(d))=>format!("Для «{title}» выберите диск {d} в окне {client} и подтвердите установку."),
                        _=>format!("Подтвердите установку «{title}» в {client}.")
                    };
                    app.wake_transfers();
                    cx.notify();
                });
            }).detach();
        }
    }
    pub fn execute_selected(&mut self, i: usize, cx: &mut Cx) {
        let Some(g) = self.games.get(i) else { return };
        if self.hidden(g) || self.is_playing(g) || self.rt.starting.contains(&g.uid) {
            return;
        }
        let Some(source) = g.sources.first().cloned() else {
            self.act(self.product(i), cx);
            return;
        };
        let installed = g.installed();
        if let Some(index) = self.transfer_for(g) {
            self.control_transfer(index, cx);
            return;
        }
        if !installed {
            if self.destinations(i).len() > 1 {
                self.popup = D::InstallDisk(i);
            } else {
                self.begin_install(i, None, cx);
            }
            return;
        }
        let uid = g.uid.clone();
        let mut child = None;
        let mut uri = None;
        let ok = if let Target::File(path) = &source.target {
            if valid_file(path) {
                child = std::process::Command::new(path)
                    .current_dir(&source.dir)
                    .spawn()
                    .ok();
            }
            child.is_some()
        } else {
            uri = library::launch_url(&source.target, installed);
            uri.is_some()
        };
        if !ok {
            self.notice("Запуск не удался. Проверьте путь к игре и установку клиента.");
            return;
        }
        // A URI accepted by the client can still end in a cancelled launch.
        self.rt.launch_serial = self.rt.launch_serial.wrapping_add(1);
        let serial = self.rt.launch_serial;
        if child.is_none() {
            self.rt.pending.insert(uid.clone(), serial);
            self.rt.starting.insert(uid.clone());
        }
        self.rt.playing.insert(uid.clone());
        self.studio.home_tab = HomeTab::Recent;
        self.slide = 0;
        let baseline = g.time as u64 * 60;
        let initial = self.rt.prefs.played.entry(uid.clone()).or_default();
        initial.seconds = initial.seconds.max(baseline);
        let mut previous = now();
        let mut confirmed = false;
        cx.spawn(async move |weak, cx| {
            let started = Instant::now();
            if let Some(url) = uri {
                let target = source.target.clone();
                let (update, accepted) = cx
                    .background_executor()
                    .spawn(async move {
                        let update = if matches!(target, Target::Steam(_)) {
                            library::downloads::Tracker::default()
                                .snapshot(&library::Sources::detect())
                                .into_iter()
                                .find(|t| t.matches(&target))
                        } else {
                            None
                        };
                        let accepted = update.is_none() && native::open(&url);
                        (update, accepted)
                    })
                    .await;
                if !accepted {
                    let _ = weak.update(cx, |app, cx| {
                        if app.rt.pending.get(&uid) != Some(&serial) {
                            return;
                        }
                        app.rt.pending.remove(&uid);
                        app.rt.starting.remove(&uid);
                        app.rt.playing.remove(&uid);
                        if let Some(row) = update {
                            native::log("launch blocked by active transfer");
                            app.rt.transfers.retain(|t| !row.matches(&t.target));
                            app.rt.transfers.insert(0, row);
                            app.notice("Игра требует обновления");
                            app.wake_transfers();
                        } else {
                            app.notice("Не удалось передать запуск клиенту.");
                        }
                        cx.notify();
                    });
                    return;
                }
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(if child.is_some() {
                        1
                    } else if confirmed {
                        8
                    } else {
                        2
                    }))
                    .await;
                if !confirmed
                    && child.is_none()
                    && !weak
                        .update(cx, |app, _| app.rt.pending.get(&uid) == Some(&serial))
                        .unwrap_or(false)
                {
                    break;
                }
                let running = match &source.target {
                    Target::File(_) => child
                        .as_mut()
                        .is_some_and(|p| matches!(p.try_wait(), Ok(None))),
                    Target::Steam(id) => {
                        native::number(&format!(r"Software\Valve\Steam\Apps\{id}"), "Running") != 0
                    }
                    Target::Epic(_) => {
                        let dir = source.dir.clone();
                        cx.background_executor()
                            .spawn(async move { native::active(&dir) })
                            .await
                    }
                };
                if !running
                    && !confirmed
                    && child.is_none()
                    && started.elapsed() < Duration::from_secs(60)
                {
                    previous = now();
                    continue;
                }
                let done = !running;
                let time = now();
                let elapsed = time.saturating_sub(previous).min(15);
                previous = time;
                let update = weak.update(cx, |app, cx| {
                    if !confirmed {
                        if child.is_none() && app.rt.pending.get(&uid) != Some(&serial) {
                            return false;
                        }
                        app.rt.pending.remove(&uid);
                        app.rt.starting.remove(&uid);
                    }
                    if done {
                        app.wake_transfers();
                        if !confirmed {
                            native::log("game launch not confirmed within 60s");
                        }
                        app.rt.playing.remove(&uid);
                    }
                    if running || confirmed || child.is_some() {
                        let p = app.rt.prefs.played.entry(uid.clone()).or_default();
                        let old = p.seconds / 60;
                        p.record(time, elapsed, !confirmed);
                        let Some(g) = app.games.iter_mut().find(|g| g.uid == uid) else {
                            return false;
                        };
                        g.time = (p.seconds / 60) as u32;
                        g.recent += (p.seconds / 60 - old) as u32;
                        g.stamp = time;
                        g.last = "Только что".into();
                        if done || p.seconds / 60 != old || !confirmed {
                            app.save();
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(update, Ok(true)) || done {
                    break;
                }
                confirmed = true;
            }
        })
        .detach();
    }
    pub fn notice(&mut self, msg: &str) {
        self.rt.status = msg.into();
        self.popup = D::Notice;
    }
    pub fn open_link(&mut self, uri: String, cx: &mut Cx) {
        if uri.starts_with("steam://store/")
            || uri.starts_with("com.epicgames.launcher://store/")
            || uri.starts_with("https://store.epicgames.com/")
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
            let job = cx
                .background_executor()
                .spawn(async move { native::open(&uri) });
            cx.spawn(async move |weak, cx| {
                if !job.await {
                    let _ = weak.update(cx, |app, cx| {
                        app.notice("Не удалось открыть ссылку. Проверьте установку клиента.");
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }
    pub fn browse_external(&mut self, route: Route, cx: &mut Cx) {
        let uri = match route {
            Route::Epic(i) => {
                let Some(g) = self.games.get(i) else {
                    return;
                };
                if let Some((_, slug)) = self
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
            Route::Steam(id) => format!("steam://store/{id}"),
            Route::Article(id, n) => {
                let Some(story) = self.rt.news.get(&id).and_then(|v| v.get(n)) else {
                    return;
                };
                story.link.clone()
            }
            Route::Storage(i) => {
                if self.games[i].store == Store::Steam {
                    "steam://open/settings/storage".into()
                } else {
                    "com.epicgames.launcher://library".into()
                }
            }
            Route::Community(i) => format!(
                "steam://openurl/https://steamcommunity.com/profiles/{}",
                self.rt.contacts[i]
                    .linked_steam
                    .unwrap_or(self.rt.contacts[i].id)
            ),
            Route::Friends => "steam://open/friends".into(),
            Route::Games => "com.epicgames.launcher://library".into(),
            Route::Deals => "com.epicgames.launcher://store/free-games".into(),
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
                item.url.replace(
                    "https://store.epicgames.com/ru/",
                    "com.epicgames.launcher://store/",
                )
            }
            Route::Key => "https://steamcommunity.com/dev/apikey".into(),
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
    let owned = |g: &Game| g.owned && g.store != Store::Local;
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
