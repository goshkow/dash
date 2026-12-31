//! Account-bound Steam items, independent of the client and public profile visibility.
use super::{accounts, Cmd, Cx, KeyDownEvent, Launcher, A, P};
use dash_cm::econ::{Econ, Failure, Item, Page};
use std::{borrow::Cow, collections::HashSet};

pub(crate) mod market;

pub(crate) const COMMUNITY: u32 = 753;
const COMMUNITY_TITLE: &str = "Сообщество Steam";
pub(crate) const PER_VIEW: usize = 12;
// Keep a bounded, in-memory snapshot. Icons are fetched only for the current grid.
const LIMIT: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Picker {
    #[default]
    Closed,
    Account,
    Game,
}
#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open,
    Choose(Picker),
    Owner(u64),
    Game(u32),
    Filter(usize),
    Select(u64),
    Quote(u64, u64),
    Listing(u64, u64),
    Turn(bool),
    Fetch,
    Reload,
    Search,
    Clear,
}

#[derive(Default)]
pub(crate) struct State {
    owner: u64,
    slot: u64,
    profile: u64,
    remote: Option<Econ>,
    // Explicit AppIDs outside the library, for this open account only.
    recent: Vec<u32>,
    pub app: u32,
    pub index: usize,
    pub selected: u64,
    pub filter: usize,
    pub picker: Picker,
    pub query: String,
    pub typing: bool,
    pub busy: bool,
    pub error: Option<&'static str>,
    pub ticket: u64,
    market: market::Cache,
    pub items: Vec<Item>,
    total: Option<u32>,
    next: Option<u64>,
    seen: HashSet<u64>,
    offset: f32,
}

impl State {
    fn requested_app(&self) -> Option<u32> {
        let query = self.query.trim();
        if self.picker != Picker::Game || !query.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        query.parse::<u32>().ok().filter(|id| valid_app(*id))
    }

    pub fn start(&self, len: usize) -> usize {
        self.index.min(len.saturating_sub(1) / PER_VIEW * PER_VIEW)
    }
    pub fn current<'a>(&self, visible: &[&'a Item]) -> Option<&'a Item> {
        visible
            .iter()
            .copied()
            .find(|i| i.asset == self.selected)
            .or_else(|| visible.first().copied())
    }
    pub fn clear(&mut self) {
        *self = Self {
            ticket: self.ticket.wrapping_add(1),
            ..Self::default()
        };
    }
    pub fn more(&self) -> bool {
        self.next.is_some() && self.items.len() < LIMIT
    }
    pub fn summary(&self, visible: usize) -> String {
        if self.items.len() >= LIMIT && self.next.is_some() {
            return format!("Показаны первые {visible}");
        }
        if visible != self.items.len() {
            return format!("Найдено · {visible}");
        }
        if let Some(total) = self.total.filter(|&n| n as usize > visible) {
            format!("Загружено {visible} из {total}")
        } else {
            format!("Предметы · {visible}")
        }
    }
    fn matches(&self, user: &accounts::Steam) -> bool {
        self.owner != 0
            && user.id == Some(self.owner)
            && self.slot == user.generation
            && user.connected()
            && match (&self.remote, &user.econ) {
                (Some(a), Some(b)) => a.same_session(b),
                (None, None) => cfg!(any(test, feature = "previews")),
                _ => false,
            }
    }
    fn finish(&mut self, ticket: u64, page: Result<Page, Failure>) {
        if !self.busy || self.ticket != ticket {
            return;
        }
        self.busy = false;
        let page = match page {
            Err(why) => {
                self.error = Some(match why {
                    Failure::Disconnected => "Соединение со Steam прервано",
                    Failure::Busy => "Steam занят. Повторите чуть позже",
                    Failure::RateLimited => "Слишком много запросов. Подождите немного",
                    Failure::Rejected(_) => "Steam не открыл этот инвентарь",
                    Failure::Unconfirmed => "Не удалось проверить список предметов",
                });
                return;
            }
            Ok(p) => p,
        };
        let count = self.items.len() + page.items.len();
        let total = page.total.or(self.total);
        let mut added = HashSet::with_capacity(page.items.len());
        // Commit entire pages only. A changed snapshot must never be spliced into this one.
        if page
            .total
            .zip(self.total)
            .is_some_and(|(new, old)| new != old)
            || page.next.is_some_and(|next| {
                self.seen.contains(&next) || page.items.last().map(|x| x.asset) != Some(next)
            })
            || total.is_some_and(|n| {
                if page.next.is_none() {
                    count != n as usize
                } else {
                    count >= n as usize
                }
            })
            || page
                .items
                .iter()
                .any(|i| self.seen.contains(&i.asset) || !added.insert(i.asset))
        {
            self.error = Some("Инвентарь изменился. Обновите список");
            self.next = None;
            return;
        }
        self.seen.extend(added);
        self.total = total;
        self.next = page.next;
        self.items.extend(page.items);
        self.error = None;
    }
    fn start_grid(&mut self) {
        self.index = 0;
        self.selected = 0;
    }
}

fn context(app: u32) -> u64 {
    if app == COMMUNITY {
        6
    } else {
        2
    }
}

// Econ descriptions carry a signed 32-bit AppID.
fn valid_app(id: u32) -> bool {
    id > 0 && id <= i32::MAX as u32
}

fn library_game(g: &steam_cm_protocol::ProtocolGame) -> bool {
    valid_app(g.appid)
        && !g.name.trim().is_empty()
        && matches!(g.app_type.as_deref(), None | Some("game"))
}

impl Launcher {
    pub(crate) fn inventory_owner(&self) -> Option<&accounts::Steam> {
        let s = &self.rt.inventory;
        (self.page == P::Inventory
            && self.rt.profile_key == s.profile
            && self.rt.selected_profile_key() == s.profile)
            .then_some(())?;
        self.rt.all_steam().find(|u| s.matches(u))
    }
    pub(crate) fn inventory_games(&self) -> Vec<(u32, String)> {
        let mut games = vec![(COMMUNITY, COMMUNITY_TITLE.into())];
        let mut ids = HashSet::from([COMMUNITY]);
        let Some(user) = self.inventory_owner() else {
            return games;
        };
        if let Some(owned) = user.games.as_ref() {
            for g in owned.iter() {
                if ids.insert(g.appid) && library_game(g) && !self.blocked(g.appid, &g.name) {
                    games.push((g.appid, g.name.clone()));
                }
            }
            games[1..].sort_by_cached_key(|(_, name)| name.to_lowercase());
        }
        // Steam's per-app inventory API does not enumerate games. Keep access
        // to unowned games without probing the whole library or guessing titles.
        let s = &self.rt.inventory;
        let requested = s.requested_app();
        for id in requested.into_iter().chain(s.recent.iter().copied()) {
            if ids.insert(id) && self.external_inventory_allowed(id) {
                games.push((id, format!("Steam · AppID {id}")));
            }
        }
        if s.picker == Picker::Game && !s.query.trim().is_empty() {
            let query = s.query.trim().to_lowercase();
            games.retain(|(id, name)| {
                Some(*id) == requested || name.to_lowercase().contains(&query)
            });
        }
        games
    }
    fn external_inventory_allowed(&self, id: u32) -> bool {
        valid_app(id)
            && !self.blocked(id, "")
            && !self.games.iter().any(|g| g.steam == id && self.hidden(g))
    }
    pub(crate) fn inventory_context(&self) -> Option<(&accounts::Steam, Cow<'_, str>)> {
        let user = self.inventory_owner()?;
        let s = &self.rt.inventory;
        if s.app == COMMUNITY {
            return Some((user, Cow::Borrowed(COMMUNITY_TITLE)));
        }
        if let Some(g) = user
            .games
            .as_ref()
            .and_then(|v| v.iter().find(|g| g.appid == s.app))
        {
            return (library_game(g) && !self.blocked(s.app, &g.name))
                .then_some((user, Cow::Borrowed(&g.name)));
        }
        (s.recent.contains(&s.app) && self.external_inventory_allowed(s.app))
            .then(|| (user, Cow::Owned(format!("Steam · AppID {}", s.app))))
    }
    pub(crate) fn inventory_valid(&self) -> bool {
        self.inventory_context().is_some()
    }
    pub(crate) fn reconcile_inventory(&mut self) {
        if self.rt.inventory.owner != 0 && !self.inventory_valid() {
            self.rt.inventory.clear();
        }
    }
    pub(crate) fn inventory_rows(&self) -> Vec<&Item> {
        let s = &self.rt.inventory;
        if !self.inventory_valid() {
            return vec![];
        }
        let search = if s.picker == Picker::Closed {
            s.query.trim().to_lowercase()
        } else {
            String::new()
        };
        s.items
            .iter()
            .filter(|item| {
                if item
                    .games
                    .iter()
                    .any(|(id, title)| self.blocked(*id, title))
                    || self.blocked(0, &item.name)
                {
                    return false;
                }
                if (s.filter == 1 && !item.tradable) || (s.filter == 2 && !item.marketable) {
                    return false;
                }
                search.is_empty()
                    || [&item.name, &item.kind, &item.quality]
                        .into_iter()
                        .chain(&item.tags)
                        .any(|v| v.to_lowercase().contains(&search))
            })
            .collect()
    }
    fn open_inventory(&mut self, slot: Option<u64>, app: u32, cx: &mut Cx) {
        let mut recent = Vec::new();
        if let Some(user) = self
            .inventory_owner()
            .filter(|u| slot == Some(u.generation))
        {
            let external = app != COMMUNITY
                && self.rt.inventory.requested_app() == Some(app)
                && !user
                    .games
                    .as_ref()
                    .is_some_and(|v| v.iter().any(|g| g.appid == app));
            recent = std::mem::take(&mut self.rt.inventory.recent);
            if external {
                recent.retain(|id| *id != app);
                recent.insert(0, app);
                recent.truncate(12);
            }
        }
        let binding = self
            .rt
            .all_steam()
            .find(|s| {
                slot.is_none_or(|n| s.generation == n)
                    && s.connected()
                    && (s.econ.is_some() || cfg!(any(test, feature = "previews")))
            })
            .map(|s| (s.id.unwrap_or_default(), s.generation, s.econ.clone()));
        self.goto(P::Inventory);
        let s = &mut self.rt.inventory;
        s.clear();
        let Some((id, generation, remote)) = binding else {
            return;
        };
        s.owner = id;
        s.slot = generation;
        s.remote = remote;
        s.recent = recent;
        s.app = app;
        s.profile = self.rt.profile_key;
        self.request_inventory(cx);
    }
    fn request_inventory(&mut self, cx: &mut Cx) {
        if self.demo || cfg!(any(test, feature = "previews")) || !self.inventory_valid() {
            return;
        }
        let s = &mut self.rt.inventory;
        let Some(api) = s.remote.clone() else { return };
        if s.busy || (!s.more() && !s.items.is_empty()) {
            return;
        }
        let Some(service) = accounts::service() else {
            s.error = Some("Не удалось подключиться к Steam");
            return;
        };
        let (owner, id, cursor) = (s.owner, s.app, s.next);
        s.busy = true;
        s.error = None;
        s.ticket = s.ticket.wrapping_add(1);
        let token = s.ticket;
        let job = service.spawn(async move { api.page(owner, id, context(id), cursor).await });
        cx.spawn(async move |weak, cx| {
            let page = job.await.unwrap_or(Err(Failure::Disconnected));
            let _ = weak.update(cx, |a, cx| {
                if a.inventory_valid() {
                    a.rt.inventory.finish(token, page);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn request_quote(&mut self, key: market::Key, cx: &mut Cx) {
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let s = &mut self.rt.inventory;
        let ticket = s.ticket;
        if !s.market.begin(ticket, &key) {
            return;
        }
        let job = cx.background_executor().spawn(async move {
            let result = key.fetch();
            (key, result)
        });
        cx.spawn(async move |weak, cx| {
            let (key, result) = job.await;
            let _ = weak.update(cx, |a, cx| {
                if a.inventory_valid() {
                    let valid = a.inventory_owner().is_some_and(|u| key.matches(u));
                    a.rt.inventory
                        .market
                        .finish(ticket, key, result.filter(|_| valid));
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn inventory_picker(&mut self, picker: Picker) {
        let s = &mut self.rt.inventory;
        if s.picker == Picker::Closed {
            s.offset = self.scroll
        }
        s.picker = picker;
        s.typing = false;
        s.query.clear();
        s.start_grid();
        self.scroll = if picker == Picker::Closed {
            s.offset
        } else {
            0.
        };
        self.target = self.scroll;
    }
    pub(crate) fn inventory_back(&mut self) -> bool {
        let s = &mut self.rt.inventory;
        if s.typing || !s.query.is_empty() {
            s.typing = false;
            s.query.clear();
            s.start_grid();
        } else if s.picker != Picker::Closed {
            self.inventory_picker(Picker::Closed);
        } else {
            return false;
        }
        true
    }
    pub(crate) fn inventory_action(&mut self, action: Action, cx: &mut Cx) {
        use Action::*;
        let s = &self.rt.inventory;
        if self.page != P::Inventory && !matches!(action, Open) {
            return;
        }
        match action {
            Open => self.open_inventory(None, COMMUNITY, cx),
            Reload => {
                if s.busy {
                    return;
                }
                if self.inventory_valid() {
                    self.open_inventory(Some(s.slot), s.app, cx)
                } else {
                    self.open_inventory(None, COMMUNITY, cx)
                }
            }
            _ if !self.inventory_valid() => return,
            Choose(p) => self.inventory_picker(p),
            Owner(slot) if s.picker == Picker::Account => {
                if !self
                    .rt
                    .all_steam()
                    .any(|a| a.generation == slot && a.connected())
                {
                    return;
                }
                self.open_inventory(Some(slot), COMMUNITY, cx);
            }
            Game(id)
                if s.picker == Picker::Game
                    && self.inventory_games().iter().any(|(i, _)| *i == id) =>
            {
                self.open_inventory(Some(s.slot), id, cx);
            }
            Search | Clear if s.picker != Picker::Account => {
                let s = &mut self.rt.inventory;
                s.typing = matches!(action, Search);
                if !s.typing {
                    s.query.clear();
                    s.start_grid();
                }
            }
            _ if s.picker != Picker::Closed => return,
            Filter(n) if n <= 2 => {
                let s = &mut self.rt.inventory;
                s.filter = n;
                s.typing = false;
                s.start_grid();
            }
            Select(asset) => {
                let rows = self.inventory_rows();
                if !rows
                    .iter()
                    .skip(s.start(rows.len()))
                    .take(PER_VIEW)
                    .any(|i| i.asset == asset)
                {
                    return;
                }
                self.rt.inventory.selected = asset;
                self.rt.inventory.typing = false;
            }
            Quote(ticket, asset) | Listing(ticket, asset) if ticket == s.ticket => {
                // Recheck the visible selection at dispatch, including profile exclusions.
                let rows = self.inventory_rows();
                let start = s.start(rows.len());
                let Some(item) = s
                    .current(&rows[start..(start + PER_VIEW).min(rows.len())])
                    .filter(|item| item.asset == asset)
                else {
                    return;
                };
                if matches!(action, Listing(..)) {
                    if let Some(url) = market::listing(s.app, item) {
                        self.open_link(url, cx);
                    }
                } else if let Some(key) = self
                    .inventory_owner()
                    .and_then(|u| market::Key::new(s.app, item, u))
                {
                    self.request_quote(key, cx);
                }
            }
            Fetch if s.more() => self.request_inventory(cx),
            Turn(forward) => {
                let count = self.inventory_rows().len();
                let at = s.start(count);
                let next = if forward {
                    at + PER_VIEW
                } else {
                    at.saturating_sub(PER_VIEW)
                };
                if next >= count {
                    return;
                }
                self.rt.inventory.index = next;
                self.rt.inventory.selected = 0;
                self.rt.inventory.typing = false;
            }
            _ => return,
        }
        cx.notify();
    }
    pub(crate) fn inventory_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) -> bool {
        let key = &e.keystroke;
        if key.key == "escape" {
            return false;
        }
        if key.key == "f" && key.modifiers.control {
            self.act(A::Ui(Cmd::Inventory(Action::Search)), cx);
            return true;
        }
        if self.rt.inventory.typing {
            let s = &mut self.rt.inventory;
            match key.key.as_str() {
                "backspace" => {
                    s.query.pop();
                }
                "enter" => s.typing = false,
                _ => {
                    let value = if key.key == "v" && key.modifiers.control {
                        cx.read_from_clipboard().and_then(|c| c.text())
                    } else if !key.modifiers.control && !key.modifiers.alt {
                        key.key_char
                            .clone()
                            .or_else(|| (key.key == "space").then(|| " ".into()))
                    } else {
                        None
                    };
                    if let Some(v) = value {
                        s.query.extend(
                            v.chars()
                                .filter(|c| !c.is_control())
                                .take(60usize.saturating_sub(s.query.chars().count())),
                        );
                    }
                }
            }
            s.start_grid();
            self.scroll = 0.;
            self.target = 0.;
            cx.notify();
            return true;
        }
        if self.rt.inventory.picker == Picker::Closed
            && matches!(key.key.as_str(), "left" | "right")
        {
            self.inventory_action(Action::Turn(key.key == "right"), cx);
            return true;
        }
        false
    }
}

#[cfg(any(test, feature = "previews"))]
impl Launcher {
    pub(crate) fn preview_inventory(&mut self, scene: &str, cx: &mut Cx) {
        if scene == "inventory-offline" {
            self.goto(P::Inventory);
            return;
        }
        self.sample_players(self.index("cyberpunk"), true, cx);
        self.rt.steam.wallet_currency = Some(18);
        self.inventory_action(Action::Open, cx);
        if scene == "inventory-empty" {
            return;
        }
        let rows: Vec<_>=self.games.iter().filter(|g|g.store==crate::Store::Steam).cycle().take(17)
            .enumerate().map(|(i,g)|Item {
                asset:i as u64+1,amount:if i%4==0{2}else{1},
                name:g.title.clone(),
                games:vec![(g.steam,g.title.clone())],
                kind:"Коллекционная карточка".into(),
                description:format!("Часть набора «{}». Соберите все карточки из набора, чтобы создать значок игры.",g.title),
                icon:g.key.to_owned(),color:Some(g.color),
                quality:"Обычная".into(),tags:vec!["Карточка".into(),"Игровой предмет".into()],
                tradable:i%3!=1,marketable:i%3!=2,
                market_hash_name:(i%3!=2).then(||format!("{}-Sample card", g.steam)),
                ..Default::default()
        }).collect();
        let s = &mut self.rt.inventory;
        s.busy = true;
        s.finish(
            s.ticket,
            Ok(Page {
                total: Some(rows.len() as u32),
                items: rows,
                next: None,
            }),
        );
        if scene.ends_with("-item") {
            s.selected = 2;
            let key = market::Key::new(s.app, &s.items[1], &self.rt.steam).unwrap();
            s.market.begin(s.ticket, &key);
            s.market.finish(s.ticket, key, Some(market::sample()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    fn page(ids: &[u64], next: Option<u64>, total: u32) -> Page {
        Page {
            items: ids
                .iter()
                .map(|&asset| Item {
                    asset,
                    amount: 1,
                    ..Default::default()
                })
                .collect(),
            next,
            total: Some(total),
        }
    }
    #[test]
    fn rejects_changed_inventory_and_ignores_late_pages() {
        assert_eq!((context(753), context(730)), (6, 2));
        for corrupt in [
            page(&[3, 4], None, 5),
            page(&[3, 2], None, 4),
            page(&[3], Some(2), 4),
            page(&[3], None, 4),
        ] {
            let mut s = State {
                busy: true,
                ..Default::default()
            };
            s.finish(0, Ok(page(&[1, 2], Some(2), 4)));
            assert!(s.more());
            s.busy = true;
            s.finish(0, Ok(corrupt));
            assert_eq!(s.items.len(), 2);
            assert!(!s.more() && s.error.is_some());
            s.clear();
            s.busy = true;
            s.finish(0, Ok(page(&[3, 4], None, 2)));
            assert!(s.items.is_empty() && s.busy);
            s.finish(s.ticket, Ok(page(&[10], None, 1)));
            assert_eq!(s.items[0].asset, 10);
        }
    }
    #[gpui::test]
    fn picker_uses_the_selected_library_and_remembers_explicit_ids_only_for_that_owner(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_inventory("inventory", cx);
            let game = &a.rt.steam.games.as_ref().unwrap()[0];
            let owned = game.appid;
            let title = game.name.clone();
            a.inventory_action(Action::Choose(Picker::Game), cx);
            assert_eq!(
                a.inventory_games(),
                [(COMMUNITY, COMMUNITY_TITLE.into()), (owned, title)]
            );
            let extra = 8_000_123;
            for value in ["0", "+123", "2147483648", "4294967296", "8000123x"] {
                a.rt.inventory.query = value.into();
                assert!(a.rt.inventory.requested_app().is_none());
            }
            a.rt.inventory.query = extra.to_string();
            assert_eq!(
                a.inventory_games(),
                [(extra, format!("Steam · AppID {extra}"))]
            );
            a.rt.hidden_steam.insert(extra);
            a.inventory_action(Action::Game(extra), cx);
            assert_eq!(a.rt.inventory.app, COMMUNITY);
            assert!(a.inventory_games().is_empty());
            a.rt.hidden_steam.clear();
            a.rt.inventory.query = owned.to_string();
            a.inventory_action(Action::Game(extra), cx);
            assert_eq!(a.rt.inventory.app, COMMUNITY);
            assert_eq!(a.inventory_games()[0].0, owned);
            a.rt.inventory.query = extra.to_string();
            a.inventory_action(Action::Game(extra), cx);
            assert_eq!(a.rt.inventory.app, extra);
            assert!(a.inventory_valid());
            a.inventory_action(Action::Choose(Picker::Game), cx);
            a.inventory_action(Action::Game(COMMUNITY), cx);
            assert!(a.inventory_games().iter().any(|g| g.0 == extra));
            let slot = a.rt.accounts.steam[0].generation;
            a.inventory_action(Action::Choose(Picker::Account), cx);
            a.inventory_action(Action::Owner(slot), cx);
            assert!(!a.inventory_games().iter().any(|g| g.0 == extra));
        })
    }

    #[gpui::test]
    fn listing_and_prices_are_bound_to_the_visible_item_and_owner(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_inventory("inventory-item", cx);
            let s = &a.rt.inventory;
            let action = Action::Listing(s.ticket, 2);
            let quote = s.market_status(&s.items[1], &a.rt.steam);
            assert!(matches!(quote, market::Status::Loaded(_)));
            let url = market::listing(COMMUNITY, &s.items[1]).unwrap();
            a.inventory_action(Action::Listing(s.ticket, 1), cx);
            assert!(a.rt.opened.is_empty());
            a.inventory_action(action, cx);
            assert_eq!(a.rt.opened, [url]);
            a.rt.steam.wallet_currency = Some(1);
            let s = &a.rt.inventory;
            assert!(matches!(
                s.market_status(&s.items[1], &a.rt.steam),
                market::Status::Ready
            ));
            a.rt.steam.wallet_currency = Some(18);
            a.inventory_action(Action::Select(3), cx);
            a.inventory_action(action, cx);
            a.inventory_action(Action::Listing(a.rt.inventory.ticket, 3), cx);
            a.inventory_action(Action::Select(2), cx);
            a.rt.inventory.items[1].games = vec![(730, String::new())];
            a.rt.hidden_steam.insert(730);
            a.inventory_action(action, cx);
            assert_eq!(a.rt.opened.len(), 1);
            a.rt.hidden_steam.clear();
            std::mem::swap(&mut a.rt.steam, &mut a.rt.accounts.steam[0]);
            a.inventory_action(action, cx);
            a.reconcile_inventory();
            assert_eq!(a.rt.opened.len(), 1);
            assert!(a.rt.inventory.items.is_empty());
        })
    }
    #[gpui::test]
    fn switching_primary_steam_invalidates_items_before_rescan(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_inventory("inventory", cx);
            assert!(a.inventory_valid());
            std::mem::swap(&mut a.rt.steam, &mut a.rt.accounts.steam[0]);
            assert!(a.inventory_rows().is_empty());
            a.reconcile_inventory();
            assert!(a.rt.inventory.items.is_empty());
        })
    }

    #[gpui::test]
    fn hidden_cross_store_items_do_not_break_selection(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_inventory("inventory", cx);
            a.inventory_action(Action::Turn(true), cx);
            for item in a.rt.inventory.items.iter_mut().take(6) {
                item.games = vec![(0, "Private game".into())];
            }
            a.rt.blocked_names
                .insert(crate::model::recommendation_key("Private game"));
            assert_eq!(a.inventory_rows().len(), 11);
            a.inventory_action(Action::Select(8), cx);
            assert_eq!(a.rt.inventory.selected, 8);
        })
    }

    #[gpui::test]
    fn changing_steam_users_or_leaving_inventory_cannot_show_old_items(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_inventory("inventory", cx);
            assert_eq!(a.inventory_rows().len(), 17);
            a.inventory_action(Action::Turn(true), cx);
            assert_eq!(a.rt.inventory.index, 12);
            a.inventory_action(Action::Filter(2), cx);
            assert!(a.inventory_rows().iter().all(|i| i.marketable));
            assert_eq!(a.rt.inventory.index, 0);
            let id = a.rt.inventory.items[0].asset;
            a.rt.inventory.items[0].games =
                vec![(440, String::new()), (730, "Counter-Strike 2".into())];
            a.rt.hidden_steam.insert(730);
            assert!(!a.inventory_rows().iter().any(|i| i.asset == id));
            assert!(!a.inventory_games().iter().any(|(i, _)| *i == 730));
            let old = a.rt.inventory.ticket;
            let slot = a.rt.accounts.steam[0].generation;
            a.inventory_action(Action::Choose(Picker::Account), cx);
            a.inventory_action(Action::Owner(slot), cx);
            assert_eq!(a.inventory_owner().unwrap().name, "Mira");
            a.rt.inventory.busy = true;
            a.rt.inventory.finish(old, Ok(page(&[123], None, 1)));
            assert!(a.inventory_rows().is_empty());
            a.rt.accounts.steam.clear();
            a.reconcile_inventory();
            assert!(a.inventory_owner().is_none());
            a.go_back();
            assert!(a.rt.inventory.items.is_empty());
        })
    }
}
