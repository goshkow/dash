//! Personal bookmarks. Local saves are never uploaded automatically.
use super::*;
mod combine;
mod epic;
use dash_cm::wishlist::Wishlist;
use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    time::Duration,
};

const PAGE: usize = 24;

#[derive(Clone, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct Saved {
    pub title: String,
    pub steam: u32,
    pub slug: String,
    pub epic: bool,
}

impl Saved {
    fn key(&self) -> Key {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut h);
        Key::Local(h.finish())
    }
    fn matches(&self, id: u32, name: &str, slug: &str) -> bool {
        let own = self.slug.trim_end_matches("/home");
        let other = slug.trim_end_matches("/home");
        if (own.contains("--") || other.contains("--")) || (!own.is_empty() && !other.is_empty()) {
            return own.eq_ignore_ascii_case(other)
                && (self.steam == 0 || id == 0 || self.steam == id);
        }
        if id != 0 && self.steam != 0 {
            self.steam == id
        } else {
            model::normalize(name) == model::normalize(&self.title)
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug)]
pub(crate) enum Key {
    Steam(u32),
    Local(u64),
    Epic(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Epic {
        game: Option<usize>,
        key: Key,
        revision: u64,
        offer: u64,
        add: bool,
    },
    Change {
        game: Option<usize>,
        key: Key,
        profile: u64,
        session: u64,
        add: bool,
    },
    Page(usize),
    Retry,
    Wait,
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub game: Saved,
    pub steam_unavailable: bool,
    pub price: Option<String>,
    pub art: Option<&'static str>,
    pub sale: u32,
}

#[derive(Default)]
pub(crate) struct State {
    epic: combine::Book,
    session: Option<Wishlist>,
    user: u64,
    region: library::Region,
    epoch: u64,
    revision: u64,
    asked: Option<Instant>,
    pub busy: bool,
    pub failed: bool,
    pub loaded: bool,
    ids: Vec<u32>,
    membership: HashSet<u32>,
    steam_names: std::cell::OnceCell<HashMap<String, Option<u32>>>,
    details: HashMap<u32, Entry>,
    steam_terms: library::network::SteamTerms,
    attempted: HashMap<u32, u64>,
    fetching: Option<std::sync::Arc<()>>,
    pub page: usize,
}

fn next_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl State {
    pub(crate) fn detach_epic(&mut self) {
        // Dropping the active operation cancels any in-flight preflight.
        if self.epic.loaded {
            self.revision = next_epoch();
        }
        self.epic = Default::default();
    }
    fn matches(&self, user: u64, session: Option<&Wishlist>) -> bool {
        self.user == user
            && match (&self.session, session) {
                (Some(a), Some(b)) => a.same_session(b),
                (None, None) => true,
                _ => false,
            }
    }
    pub(crate) fn wish_epoch(&self) -> u64 {
        self.epoch
    }
    pub fn pending(&self) -> bool {
        self.fetching.is_some()
    }
    fn set(&mut self, ids: Vec<u32>) {
        if !self.loaded || self.ids != ids {
            self.revision = next_epoch();
        }
        self.steam_names.take();
        self.membership = ids.iter().copied().collect();
        self.ids = ids;
        self.loaded = true;
        self.failed = false;
    }
}

fn metadata(
    ids: &[u32],
    region: library::Region,
) -> (HashMap<u32, Entry>, library::network::SteamTerms) {
    let cc = region.steam();
    steam_cards(ids, cc, library::network::browse_items(ids, cc))
}

fn steam_cards(
    ids: &[u32],
    cc: &str,
    items: Vec<serde_json::Value>,
) -> (HashMap<u32, Entry>, library::network::SteamTerms) {
    use library::network;
    let mut out = HashMap::new();
    let mut terms = HashMap::new();
    for value in items {
        let Some(id) = value["appid"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v != 0 && ids.contains(v))
        else {
            continue;
        };
        let Some(title) = value["name"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 1024)
        else {
            continue;
        };
        // StoreBrowse may return only the title of an unavailable app. Its
        // library image is still usable, but a cached offer is not a quote.
        let steam_unavailable = value["visible"] == false
            || value["success"].as_i64().is_some_and(|result| result != 1);
        let (price, sale) = if steam_unavailable {
            terms.remove(&id);
            (None, 0)
        } else {
            network::catalog_price(id, &value, cc, &mut terms)
                .map_or((None, 0), |(label, sale)| (Some(label), sale))
        };
        let art = match network::asset(
            &value,
            &["header_2x", "header", "main_capsule", "small_capsule"],
        ) {
            Some(url) => art::remote(
                format!("wish-{id}-{cc}"),
                [String::new(), url, String::new()],
            ),
            None => art::register(format!("steam-{id}"), Default::default()),
        };
        out.insert(
            id,
            Entry {
                game: Saved {
                    steam: id,
                    title: title.into(),
                    slug: String::new(),
                    epic: false,
                },
                price,
                steam_unavailable,
                art: Some(art),
                sale,
            },
        );
    }
    (out, terms)
}

impl Launcher {
    pub(crate) fn wish_steam_terms(&self, app: u32) -> Option<crate::free_license::Offer> {
        let state = &self.rt.wishlist;
        let offer = *state.steam_terms.get(&app)?;
        (state.attempted.get(&app) == Some(&self.rt.shop_generation) && self.current_wishes())
            .then_some(offer)
    }

    fn wish_session(&self) -> Option<&Wishlist> {
        (self.rt.steam.id == Some(self.rt.user) && self.region.includes(Store::Steam))
            .then_some(self.rt.steam.wishlist.as_ref())
            .flatten()
    }
    fn current_wishes(&self) -> bool {
        self.rt.selected_profile_key() == self.rt.profile_key
            && (self.demo || self.rt.wishlist.region == self.region)
            && self
                .rt
                .wishlist
                .matches(self.rt.profile_key, self.wish_session())
    }
    fn saved_game(&self, i: usize) -> Saved {
        let g = &self.games[i];
        let (steam, epic) = self.stores(i);
        Saved {
            steam,
            epic,
            title: g.title.clone(),
            slug: g.epic_slug.clone(),
        }
    }

    fn wish_change(&self, game: Option<usize>, key: Key, add: bool) -> Action {
        Action::Change {
            game,
            key,
            profile: self.rt.profile_key,
            session: self.rt.wishlist.epoch,
            add,
        }
    }

    pub(crate) fn wish_drop(&self, key: Key) -> Action {
        let state = &self.rt.wishlist;
        if matches!(key, Key::Epic(_)) {
            return self.epic_list_control(key).unwrap_or(Action::Wait);
        }
        if matches!(key, Key::Steam(_)) {
            if state.busy {
                return Action::Wait;
            }
            if state.failed || !state.loaded {
                return Action::Retry;
            }
        }
        self.wish_change(None, key, false)
    }

    pub(crate) fn wish_control(&self, i: usize) -> (&'static str, bool, Action) {
        let Some(g) = self.games.get(i) else {
            return ("", false, Action::Wait);
        };
        let steam = self.stores(i).0;
        let state = &self.rt.wishlist;
        if !self.current_wishes() || self.rt.loading {
            return ("Синхронизация", false, Action::Wait);
        }
        let local = self
            .rt
            .prefs
            .wishlist
            .iter()
            .find(|b| b.matches(steam, &g.title, &g.epic_slug));
        if steam != 0 && self.wish_session().is_some() {
            if state.busy {
                return ("Синхронизация", false, Action::Wait);
            }
            if state.failed || !state.loaded {
                return ("Повторить", false, Action::Retry);
            }
            if state.membership.contains(&steam) {
                return (
                    "В списке Steam",
                    true,
                    self.wish_change(Some(i), Key::Steam(steam), false),
                );
            }
            if local.is_none() {
                return (
                    "В желаемое Steam",
                    false,
                    self.wish_change(Some(i), Key::Steam(steam), true),
                );
            }
        }
        if let Some(book) = local {
            (
                "В списке DASH",
                true,
                self.wish_change(Some(i), book.key(), false),
            )
        } else if let Some(epic) = self.epic_product_control(i) {
            epic
        } else {
            (
                "В желаемое DASH",
                false,
                self.wish_change(Some(i), self.saved_game(i).key(), true),
            )
        }
    }

    fn sync_wishes(&mut self, change: Option<(u32, bool)>, cx: &mut Cx) {
        let Some(session) = self.wish_session().cloned() else {
            return;
        };
        let state = &mut self.rt.wishlist;
        if state.busy
            || state
                .session
                .as_ref()
                .is_none_or(|h| !h.same_session(&session))
        {
            return;
        }
        state.asked = Some(Instant::now());
        let Some(service) = accounts::service() else {
            state.failed = true;
            return;
        };
        let owner = self.rt.user;
        let job = service.spawn(async move { session.sync(owner, change).await });
        state.busy = true;
        let session = state.session.clone();
        let profile = self.rt.profile_key;
        let epoch = state.epoch;
        cx.spawn(async move |weak,cx|{
            let result=job.await;
            let _=weak.update(cx,|app,cx|{
                if app.rt.wishlist.epoch!=epoch || !app.current_wishes() || !app.rt.wishlist.matches(profile,session.as_ref()) || app.rt.user!=owner{return}
                let state=&mut app.rt.wishlist;
                state.busy=false;
                match result{
                    Ok(Ok(ids))=>state.set(ids),
                    _=>{
                        state.failed=true;
                        if change.is_some() && app.popup==D::None && matches!(app.page,P::Game(_)|P::Wishlist) {
                            app.notice("Steam не подтвердил изменение. Обновите список желаемого, чтобы проверить результат.");
                        }
                    }
                }
                app.load_wish_cards(cx);
                cx.notify();
            });
        }).detach();
    }

    // Keep display changes separate from the account epoch used to validate
    // writes. Refreshing a thumbnail must not cancel an in-flight operation.
    pub(crate) fn hub_wish_version(&self) -> u64 {
        let state = &self.rt.wishlist;
        if !self.current_wishes() {
            return 0;
        }
        state.epoch.max(state.revision).max(state.epic.revision)
    }

    fn hub_wish_visible(&self) -> bool {
        self.rt.couch.active
            && self.rt.couch.hub_preview()
            && self
                .rt
                .couch
                .hub
                .active
                .contains(&crate::couch::hub::Widget::Wishlist)
    }

    pub(crate) fn refresh_wishlist(&mut self, cx: &mut Cx) {
        if self.demo {
            return;
        }
        if !self.current_wishes() || !self.rt.wishlist.epic.matches(&self.rt.egs) {
            self.rt.wishlist.detach_epic();
        }
        if self.rt.loading || self.rt.selected_profile_key() != self.rt.profile_key {
            return;
        }
        if !self.current_wishes() {
            self.rt.wishlist = State {
                session: self.wish_session().cloned(),
                user: self.rt.profile_key,
                region: self.region,
                epoch: next_epoch(),
                ..Default::default()
            };
        }
        let card = self.rt.couch.card.as_ref().filter(|_| self.rt.couch.active);
        let list =
            self.page == P::Wishlist || self.couch_wishes_visible() || self.hub_wish_visible();
        let needed =
            list || card.is_some_and(|c| {
                self.games
                    .get(c.index)
                    .is_some_and(|g| !g.owned && !self.hidden(g))
            }) || match self.page {
                P::Game(i) => {
                    self.on_store_product(i) && !self.games[i].owned && self.stores(i).0 != 0
                }
                _ => false,
            };
        let needs_epic = list
            || card
                .map(|c| c.index)
                .or(match self.page {
                    P::Game(i) if self.on_store_product(i) => Some(i),
                    _ => None,
                })
                .is_some_and(|i| {
                    self.games
                        .get(i)
                        .is_some_and(|g| !g.owned && !self.hidden(g) && self.stores(i).1)
                });
        self.refresh_epic_wishes(needs_epic, cx);
        if !needed {
            return;
        }
        if self.wish_session().is_some()
            && self
                .rt
                .wishlist
                .asked
                .is_none_or(|a| a.elapsed() > Duration::from_secs(180))
        {
            self.sync_wishes(None, cx);
        }
        self.load_wish_cards(cx);
    }

    pub(crate) fn all_wish_keys(&self) -> Vec<Key> {
        let state = &self.rt.wishlist;
        let active = self.current_wishes();
        if !active {
            return Vec::new();
        }
        let mut keys = Vec::new();
        let mut seen = HashSet::new();
        for row in &self.rt.prefs.wishlist {
            if (!self.region.includes(Store::Steam) || row.steam == 0)
                && (!row.epic || !self.region.includes(Store::Epic))
            {
                continue;
            }
            if self.blocked(row.steam, &row.title)
                || (active && state.membership.contains(&row.steam) && !row.slug.contains("--"))
            {
                continue;
            }
            let key = row.key();
            if seen.insert(key) {
                keys.push(key)
            }
        }
        if active {
            keys.extend(
                state
                    .ids
                    .iter()
                    .copied()
                    .filter(|id| {
                        !self.blocked(
                            *id,
                            state.details.get(id).map_or("", |r| r.game.title.as_str()),
                        )
                    })
                    .map(Key::Steam),
            );
        }
        self.append_epic_wishes(&mut keys);
        keys
    }

    pub(crate) fn wish_keys(&self) -> (Vec<Key>, usize) {
        let keys = self.all_wish_keys();
        let pages = keys.len().div_ceil(PAGE);
        let start = self.rt.wishlist.page.min(pages.saturating_sub(1)) * PAGE;
        (keys.into_iter().skip(start).take(PAGE).collect(), pages)
    }

    fn local_wish(&self, key: Key) -> Option<&Saved> {
        self.rt.prefs.wishlist.iter().find(|r| r.key() == key)
    }

    pub(crate) fn wish_entry(&self, key: Key) -> Option<Entry> {
        let state = &self.rt.wishlist;
        if !self.current_wishes() {
            return None;
        }
        let mut entry = match key {
            Key::Epic(_) => self.epic_wish_entry(key)?,
            Key::Steam(id) => {
                if !self.current_wishes() || !state.membership.contains(&id) {
                    return None;
                }
                state.details.get(&id)?.clone()
            }
            Key::Local(_) => {
                let saved = self.local_wish(key)?.clone();
                let meta = state.details.get(&saved.steam);
                Entry {
                    game: saved,
                    steam_unavailable: meta.is_some_and(|m| m.steam_unavailable),
                    art: meta.and_then(|m| m.art),
                    price: meta.and_then(|m| m.price.clone()),
                    sale: meta.map_or(0, |m| m.sale),
                }
            }
        };
        if let Some((slug, _, _)) = self.wish_epic_offer(key, &entry.game) {
            if entry.game.slug.is_empty() {
                entry.game.slug = slug.into();
            }
            entry.game.epic = true;
        }
        let row = &mut entry.game;
        if self.blocked(row.steam, &row.title) {
            return None;
        }
        if let Some(game) = self
            .games
            .iter()
            .find(|g| row.matches(g.steam, &g.title, &g.epic_slug))
        {
            if self.hidden(game) {
                return None;
            }
            if entry.art.is_none() && game.key != "custom" {
                entry.art = Some(game.key)
            }
        }
        if let Some(offer) = self
            .rt
            .shop
            .as_ref()
            .filter(|p| p.region == self.region)
            .and_then(|p| p.listings().find(|r| row.steam != 0 && r.id == row.steam))
        {
            row.epic |= offer.epic;
            entry.art.get_or_insert(offer.cover);
            if !offer.cost.is_empty() {
                entry.price = Some(offer.cost.clone());
                entry.sale = offer.sale;
            }
        }
        if !self.region.includes(Store::Steam) {
            row.steam = 0;
            entry.price = None;
            entry.sale = 0
        } else if entry.steam_unavailable {
            entry.price = None;
            entry.sale = 0;
        } else if row.steam != 0 {
            let fresh = self.steam_price(row.steam, entry.price.as_deref());
            if fresh == "Уточнить цену" {
                entry.price = None;
                entry.sale = 0;
            } else {
                if entry.sale >= 100 || entry.price.as_deref() != Some(fresh) {
                    entry.sale = match self.steam_terms(row.steam) {
                        Some(crate::free_license::Offer::Giveaway { .. }) => 100,
                        _ => 0,
                    };
                }
                entry.price = Some(fresh.to_owned());
            }
        }
        row.epic = self.region.includes(Store::Epic)
            && (row.epic || self.epic_price(&row.title).is_some());
        if row.steam == 0 && !row.epic {
            return None;
        }
        Some(entry)
    }

    pub(crate) fn refresh_wish_prices(&mut self) {
        if !self.current_wishes() {
            return;
        }
        // Keep artwork and titles. Requests already started for this revision
        // should finish normally, without a second fetch for the same page.
        let revision = self.rt.shop_generation;
        let state = &mut self.rt.wishlist;
        state.attempted.retain(|_, stamp| *stamp == revision);
        state
            .steam_terms
            .retain(|id, _| state.attempted.contains_key(id));
        for (id, row) in &mut state.details {
            if !state.attempted.contains_key(id) {
                row.price = None;
                row.sale = 0;
            }
        }
    }

    fn load_wish_cards(&mut self, cx: &mut Cx) {
        let hub_only = self.page != P::Wishlist && !self.couch_wishes_visible();
        if (hub_only && !self.hub_wish_visible())
            || self.rt.wishlist.pending()
            || !self.region.includes(Store::Steam)
        {
            return;
        }
        // The hub always previews the first item, regardless of desktop page.
        // Select it before filtering attempted IDs to avoid walking the entire
        // wishlist one request at a time as each background fetch finishes.
        let keys = if hub_only {
            let mut keys = self.all_wish_keys();
            keys.truncate(1);
            keys
        } else {
            let (keys, pages) = self.wish_keys();
            self.rt.wishlist.page = self.rt.wishlist.page.min(pages.saturating_sub(1));
            keys
        };
        let ids: Vec<_> = keys
            .into_iter()
            .filter_map(|k| match k {
                Key::Steam(id) => Some(id),
                Key::Epic(_) => None,
                Key::Local(_) => self.local_wish(k).map(|b| b.steam),
            })
            .filter(|&id| id != 0 && !self.rt.wishlist.attempted.contains_key(&id))
            .collect();
        let revision = self.rt.shop_generation;
        let s = &mut self.rt.wishlist;
        if ids.is_empty() {
            return;
        }
        let pending = std::sync::Arc::new(());
        s.fetching = Some(pending.clone());
        s.attempted.extend(ids.iter().map(|&id| (id, revision)));
        let region = self.region;
        let job = cx
            .background_executor()
            .spawn(async move { metadata(&ids, region) });
        cx.spawn(async move |weak, cx| {
            let (rows, terms) = job.await;
            let _ = weak.update(cx, |app, cx| {
                if !app.current_wishes() || app.region != region {
                    return;
                }
                let s = &mut app.rt.wishlist;
                if !s
                    .fetching
                    .as_ref()
                    .is_some_and(|p| std::sync::Arc::ptr_eq(p, &pending))
                {
                    return;
                }
                s.fetching = None;
                if !rows.is_empty() {
                    s.revision = next_epoch();
                }
                for (id, row) in rows {
                    if s.attempted.get(&id) == Some(&revision) {
                        s.steam_names.take();
                        if let Some(offer) = terms.get(&id) {
                            s.steam_terms.insert(id, *offer);
                        } else {
                            s.steam_terms.remove(&id);
                        }
                        s.details.insert(id, row);
                    }
                }
                app.load_wish_cards(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn remove_saved(&mut self, key: Key) {
        self.rt.prefs.wishlist.retain(|row| row.key() != key);
        self.rt.wishlist.revision = next_epoch();
        self.save();
    }

    pub(crate) fn wish_action(&mut self, action: Action, cx: &mut Cx) {
        if self.rt.loading {
            return;
        }
        if !self.current_wishes() {
            self.refresh_wishlist(cx);
            return;
        }
        let state = &self.rt.wishlist;
        match action {
            Action::Retry => {
                if state.busy || state.pending() || state.epic.busy {
                    return;
                }
                self.rt.wishlist.attempted.clear();
                self.rt.wishlist.asked = None;
                self.retry_epic_wishes();
            }
            Action::Page(n) => {
                let (_, pages) = self.wish_keys();
                self.rt.wishlist.page = n.min(pages.saturating_sub(1));
                if !self.couch_wishes_visible() {
                    self.scroll = 0.;
                    self.target = 0.;
                }
            }
            Action::Wait => return,
            Action::Epic { .. } => {
                self.commit_epic_wish(action, cx);
                return;
            }
            Action::Change {
                game,
                key,
                profile,
                session,
                add,
            } => {
                if profile != self.rt.profile_key || session != state.epoch {
                    return;
                }
                // Recheck the exact button rendered before a scan, reconnect or late
                // store match. Never reinterpret Retry, Remove or a DASH-only save.
                if let Some(i) = game {
                    let visible = if self.rt.couch.active {
                        self.rt.couch.card.as_ref().is_some_and(|c| c.index == i)
                    } else {
                        self.page == P::Game(i)
                    };
                    if !visible
                        || self.games.get(i).is_none_or(|g| g.owned || self.hidden(g))
                        || self.wish_control(i).2 != action
                    {
                        return;
                    }
                } else if !self.wish_list_visible(key)
                    || self.wish_entry(key).is_none()
                    || self.wish_drop(key) != action
                {
                    return;
                }
                match key {
                    Key::Epic(_) => return,
                    Key::Local(_) if !add => self.remove_saved(key),
                    Key::Local(_) => {
                        let Some(i) = game else { return };
                        let saved = self.saved_game(i);
                        self.rt.prefs.wishlist.insert(0, saved);
                        self.rt.wishlist.revision = next_epoch();
                        self.save();
                    }
                    Key::Steam(id) => {
                        if self.wish_session().is_some()
                            && state.loaded
                            && !state.failed
                            && !state.busy
                            && state.membership.contains(&id) != add
                        {
                            self.sync_wishes(Some((id, add)), cx);
                        }
                    }
                }
            }
        }
        self.refresh_wishlist(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{metadata, steam_cards, Action, Entry, Key, Saved};
    use crate::{library, model, Launcher, Product, A, P};
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;
    fn book(steam: u32) -> Saved {
        Saved {
            title: format!("Example {steam}"),
            steam,
            epic: true,
            slug: format!("example-{steam}"),
        }
    }
    #[gpui::test]
    fn local_epic_save_reload_open_and_remove_without_activating_a_client(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.rt.results.rows.push(library::search::Match {
                title: "Only on Epic".into(),
                epic: true,
                ..Default::default()
            });
            a.goto(P::Shop);
            a.open_product(Product::Search(0));
            let P::Game(i) = a.page else { panic!() };
            assert!(!a.games[i].owned);
            let intent = a.wish_control(i).2;
            a.wish_action(intent, cx);
            a.wish_action(intent, cx); // stale second click must not reverse the first
            assert!(a.wish_control(i).1);
            let prefs = serde_json::to_string(&a.rt.prefs).unwrap();
            a.rt.prefs = serde_json::from_str(&prefs).unwrap();
            a.goto(P::Wishlist);
            a.scroll = 101.;
            let (keys, pages) = a.wish_keys();
            assert_eq!((keys.len(), pages), (1, 1));
            let k = keys[0];
            a.open_product(Product::Wish(k));
            assert!(a.page == P::Game(i) && a.on_store_product(i));
            assert!(a.rt.opened.is_empty() && !a.games[i].owned);
            a.act(A::Back, cx);
            assert!(a.page == P::Wishlist && a.scroll == 101.);
            let old = a.wish_drop(k);
            a.rt.wishlist.epoch += 1;
            a.wish_action(old, cx);
            assert!(a.wish_entry(k).is_some());
            a.wish_action(a.wish_drop(k), cx);
            assert!(a.wish_entry(k).is_none());
        });
    }
    #[gpui::test]
    fn wishlist_scopes_hidden_games_paging_and_stale_cloud_keys(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Wishlist);
            a.rt.prefs.wishlist = vec![book(17), book(17), book(51), book(53)];
            a.rt.hidden_steam.insert(51);
            a.rt.blocked_names.insert(model::normalize("Example 53"));
            let state = &mut a.rt.wishlist;
            state.set((1..=25).collect());
            state.details.insert(
                17,
                Entry {
                    steam_unavailable: false,
                    game: book(17),
                    price: None,
                    art: None,
                    sale: 0,
                },
            );
            let (first, pages) = a.wish_keys();
            assert_eq!((first.len(), pages), (24, 2));
            assert!(first.contains(&Key::Steam(17)) && a.wish_entry(Key::Steam(17)).is_some());
            let version = a.hub_wish_version();
            assert_ne!(version, 0);
            a.wish_action(Action::Page(1), cx);
            assert_eq!(a.hub_wish_version(), version);
            a.cache_hub_wishes();
            assert_eq!(a.wish_keys().0, [Key::Steam(25)]);
            assert_eq!(a.rt.couch.hub.wish_count, 25);
            assert_eq!(a.hub_wish().map(|w| w.game.steam), Some(17));
            a.rt.profile_key = 88;
            a.rt.prefs = Default::default();
            assert_ne!(a.hub_wish_version(), version);
            a.cache_hub_wishes();
            assert_eq!(a.rt.couch.hub.wish_count, 0);
            assert!(a.hub_wish().is_none());
            assert!(a.wish_keys().0.is_empty());
            assert!(a.wish_entry(Key::Steam(17)).is_none());
            assert!(a.resolve_product(Product::Wish(Key::Steam(17))).is_none());
        });
    }
    #[gpui::test]
    fn new_catalog_refreshes_prices_once_and_preserves_wish_artwork(cx: &mut TestAppContext) {
        use library::network::{Offer, Storefront};
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.rt.shop_generation = 2;
            let state = &mut a.rt.wishlist;
            state.set(vec![5, 6]);
            for id in [5, 6] {
                state.details.insert(
                    id,
                    Entry {
                        steam_unavailable: false,
                        game: book(id),
                        price: Some("18 USD".into()),
                        sale: 10,
                        art: Some("cover"),
                    },
                );
            }
            state.attempted.extend([(5, 1), (6, 2)]);
            a.rt.shop = Some(Storefront {
                complete: true,
                region: a.region,
                offers: vec![Offer {
                    id: 5,
                    name: book(5).title,
                    cost: "10 USD".into(),
                    sale: 50,
                    cover: "banner",
                    epic: false,
                    intro: String::new(),
                    poster: None,
                    tags: Vec::new(),
                }],
                ..Default::default()
            });
            let fresh = a.wish_entry(Key::Steam(5)).unwrap();
            assert_eq!(fresh.price.as_deref(), Some("10 USD"));
            assert_eq!(fresh.sale, 50);
            a.refresh_wish_prices();
            let state = &a.rt.wishlist;
            assert!(!state.attempted.contains_key(&5));
            assert_eq!(state.attempted.get(&6), Some(&2));
            assert_eq!(state.details[&6].price.as_deref(), Some("18 USD"));
            a.rt.shop = None;
            let pending = a.wish_entry(Key::Steam(5)).unwrap();
            assert_eq!(pending.art, Some("cover"));
            assert!(pending.price.is_none() && pending.sale == 0);
            a.region = library::Region::for_store(model::Store::Epic);
            assert!(a.wish_entry(Key::Steam(6)).is_none());
            assert!(a.wish_keys().0.is_empty());
        });
    }

    #[gpui::test]
    fn old_command_cannot_remove_a_wish_or_read_a_different_epic_profile(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Wishlist);
            a.rt.prefs.wishlist.push(book(42));
            let key = a.wish_keys().0[0];
            a.rt.wishlist.failed = true;
            let retry = a.wish_drop(Key::Steam(42));
            assert_eq!(retry, Action::Retry);
            a.rt.wishlist.set(vec![42]);
            a.wish_action(retry, cx);
            assert!(a.rt.wishlist.membership.contains(&42));
            a.rt.wishlist.set(Vec::new());
            let remove = a.wish_drop(key);
            a.rt.egs.id = "a".repeat(32);
            assert!(a.wish_keys().0.is_empty() && a.wish_entry(key).is_none());
            a.wish_action(remove, cx);
            assert_eq!(a.rt.prefs.wishlist.len(), 1);
        });
    }

    #[gpui::test]
    fn wish_prices_cannot_outlive_a_free_steam_offer(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let id = 57;
            let state = &mut a.rt.wishlist;
            state.set(vec![id]);
            state.details.insert(
                id,
                Entry {
                    steam_unavailable: false,
                    game: book(id),
                    price: Some("Бесплатно".into()),
                    sale: 100,
                    art: None,
                },
            );
            state.attempted.insert(id, a.rt.shop_generation);
            let now = library::now();
            let grant = |ends| crate::free_license::Offer::Giveaway { package: 7, ends };
            state.steam_terms.insert(id, grant(now + 600));
            let fresh = a.wish_entry(Key::Steam(id)).unwrap();
            assert!(fresh.price.as_deref() == Some("Бесплатно") && fresh.sale == 100);
            a.rt.wishlist.steam_terms.insert(id, grant(now));
            let expired = a.wish_entry(Key::Steam(id)).unwrap();
            assert!(expired.price.is_none() && expired.sale == 0);
            a.rt.wishlist.steam_terms.insert(id, grant(now + 600));
            a.rt.shop_generation += 1;
            assert!(a.wish_steam_terms(id).is_none());
        });
    }

    #[gpui::test]
    fn unavailable_wish_keeps_art_without_reusing_old_quotes(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            let ids = [1091500, 620];
            let (rows, terms) = steam_cards(
                &ids,
                "ru",
                vec![
                    serde_json::json!({"appid":1091500,"name":"Cyberpunk 2077","success":15}),
                    serde_json::json!({"appid":620,"name":"Portal 2","success":1,"visible":false}),
                ],
            );
            assert!(terms.is_empty());
            a.rt.wishlist.set(ids.to_vec());
            a.rt.wishlist.details = rows;
            for id in ids {
                a.rt.prices.insert((id, a.region), Some("999 ₽".into()));
                let row = a.wish_entry(Key::Steam(id)).unwrap();
                assert!(row.steam_unavailable && row.price.is_none() && row.sale == 0);
                assert_eq!(row.art.unwrap(), format!("steam-{id}"));
            }
        });
    }

    #[test]
    #[ignore = "public Steam regional catalog"]
    fn public_wish_cards() {
        let ids = [730, 1091500, 1086940, 271590];
        let (result, _) = metadata(&ids, Default::default());
        assert!(
            result.len() >= 3
                && result
                    .values()
                    .all(|v| v.art.is_some() && !v.game.title.is_empty())
        );
        assert!(result
            .values()
            .any(|v| v.price.is_some() && v.game.steam != 730));
    }
}
