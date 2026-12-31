//! Personal Epic offers are read with the active DASH-linked account. The Steam
//! and DASH edit buttons never send a change to Epic.
mod edit;
use super::{epic, next_epoch, Entry, Key, Saved};
use crate::{
    accounts, art,
    model::{self, Store},
    Cx, Launcher,
};
use egs_api::EpicGames;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Book {
    pub(super) revision: u64,
    account: String,
    generation: u64,
    api: Option<Weak<EpicGames>>,
    ticket: u64,
    requested: Option<Instant>,
    pub busy: bool,
    pub failed: bool,
    pub loaded: bool,
    keys: Vec<Key>,
    rows: HashMap<Key, epic::Item>,
    ids: HashSet<(String, String)>,
    update: Option<edit::InFlight>,
    by_name: HashMap<String, Option<Key>>,
    by_slug: HashMap<String, Option<Key>>,
}

fn single(index: &mut HashMap<String, Option<Key>>, value: String, key: Key) {
    if !value.is_empty() {
        index
            .entry(value)
            .and_modify(|k| *k = None)
            .or_insert(Some(key));
    }
}

fn page_slug(slug: &str) -> String {
    crate::epic_product::page_key(slug).to_ascii_lowercase()
}

impl super::State {
    // Steam membership, Epic membership and public artwork have independent
    // requests. Retry a failed store even while the other one is syncing.
    pub(super) fn retry_idle(&mut self) {
        if !self.busy {
            self.asked = None;
            if !self.pending() {
                self.attempted.clear();
            }
        }
        if !self.epic.busy {
            self.epic.requested = None;
        }
    }
}

impl Book {
    pub(super) fn matches(&self, user: &accounts::epic::Epic) -> bool {
        self.generation == user.generation
            && self.account == user.id
            && match (&self.api, &user.session) {
                (Some(old), Some(api)) => old.ptr_eq(&Arc::downgrade(api)),
                (None, None) => cfg!(any(test, feature = "previews")) && !self.account.is_empty(),
                _ => false,
            }
    }
    #[cfg(any(test, feature = "previews"))]
    fn finish(&mut self, ticket: u64, rows: Result<Vec<epic::Item>, ()>) {
        self.accept(ticket, rows.map(Into::into));
    }
    fn accept(&mut self, ticket: u64, rows: Result<epic::Snapshot, ()>) {
        if self.ticket != ticket || !self.busy {
            return;
        }
        self.busy = false;
        self.failed = rows.is_err();
        let changing = self.update.take().is_some();
        if changing && self.failed {
            // The server may have applied the write even if the response
            // was lost. Keep the last snapshot for display only until a read.
            return;
        }
        self.revision = next_epoch();
        self.ids.clear();
        self.loaded = !self.failed;
        self.rows.clear();
        self.keys.clear();
        self.by_name.clear();
        self.by_slug.clear();
        let Ok(snapshot) = rows else { return };
        self.ids = snapshot.ids;
        let rows = snapshot.items;
        let mut seen = HashSet::new();
        for row in rows {
            let slug = page_slug(&row.slug);
            if slug.is_empty() || !seen.insert((row.namespace.clone(), row.offer_id.clone())) {
                continue;
            }
            let key = Key::Epic(next_epoch());
            if !slug.contains("--") {
                single(&mut self.by_name, model::normalize(&row.title), key);
            }
            single(&mut self.by_slug, slug, key);
            self.keys.push(key);
            self.rows.insert(key, row);
        }
    }
    fn find(&self, title: &str, slug: &str) -> Option<Key> {
        let name = model::normalize(title);
        if slug.is_empty() {
            return self.by_name.get(&name).copied().flatten();
        }
        let key = self.by_slug.get(&page_slug(slug)).copied().flatten()?;
        (self
            .rows
            .get(&key)
            .is_some_and(|row| model::normalize(&row.title) == name))
        .then_some(key)
    }
}

#[derive(Default)]
struct Exclusions {
    slugs: HashSet<String>,
    items: HashSet<String>,
}
fn base(slug: &str) -> &str {
    crate::epic_product::page_key(slug)
        .split("--")
        .next()
        .unwrap_or("")
}

impl Exclusions {
    fn contains(&self, row: &epic::Item) -> bool {
        self.slugs.contains(&base(&row.slug).to_ascii_lowercase())
            || row.items.iter().any(|id| self.items.contains(id))
    }
}
impl epic::Item {
    fn active(&self, now: i64) -> bool {
        self.expires.is_none_or(|t| t > now)
    }
    fn quote(&self, now: i64) -> (Option<&str>, u32) {
        if !self.active(now) || self.sale_end.is_some_and(|t| t <= now) {
            (None, 0)
        } else {
            (self.price.as_deref(), self.sale)
        }
    }
}

impl Launcher {
    fn epic_wish_exclusions(&self) -> Exclusions {
        let mut excluded = Exclusions::default();
        for game in &self.games {
            if game.epic_slug.is_empty()
                && game.epic_items.is_empty()
                && game.epic_licenses().next().is_none()
            {
                continue;
            }
            if self.hidden(game) {
                if !game.epic_slug.is_empty() {
                    excluded
                        .slugs
                        .insert(base(&game.epic_slug).to_ascii_lowercase());
                }
                excluded.items.extend(game.epic_items.iter().cloned());
                excluded
                    .items
                    .extend(game.epic_licenses().map(str::to_owned));
            }
        }
        excluded
    }

    fn counterpart(&self, book: &Book, key: Key, game: &Saved) -> Option<Key> {
        self.match_epic_row(book, key, game, None)
    }

    fn match_epic_row(
        &self,
        book: &Book,
        key: Key,
        game: &Saved,
        by_app: Option<&HashMap<u32, Vec<usize>>>,
    ) -> Option<Key> {
        let s = &self.rt.wishlist;
        if let Key::Steam(id) = key {
            let names = s.steam_names.get_or_init(|| {
                let mut names = HashMap::new();
                for id in &s.ids {
                    if let Some(entry) = s.details.get(id) {
                        names
                            .entry(model::normalize(&entry.game.title))
                            .and_modify(|v| *v = None)
                            .or_insert(Some(*id));
                    }
                }
                names
            });
            if names.get(&model::normalize(&game.title)) != Some(&Some(id)) {
                return None;
            }
        }
        let candidate = book.find(&game.title, &game.slug)?;
        let row = book.rows.get(&candidate)?;
        // A localized title alone must never override an explicit storefront
        // mapping for this app. Keep conflicting editions on separate cards.
        if game.steam != 0 {
            let expected = page_slug(&row.slug);
            let conflicts = |i: usize| {
                let g = &self.games[i];
                let slug = self.epic_product_slug(i);
                (!slug.is_empty() && !slug.eq_ignore_ascii_case(&expected))
                    || (!g.epic_items.is_empty()
                        && !row.items.is_empty()
                        && (g.epic_items.len() != row.items.len()
                            || g.epic_items.iter().any(|it| !row.items.contains(it))))
            };
            let conflict = if let Some(index) = by_app {
                index
                    .get(&game.steam)
                    .is_some_and(|indices| indices.iter().copied().any(conflicts))
            } else {
                self.games.iter().enumerate().any(|(i, g)| {
                    (g.steam == game.steam
                        || self
                            .rt
                            .matches
                            .get(&g.uid)
                            .and_then(Option::as_ref)
                            .is_some_and(|p| p.0 == game.steam))
                        && conflicts(i)
                })
            };
            if conflict {
                return None;
            }
        }
        Some(candidate)
    }
    fn epic_wish_book(&self) -> Option<&Book> {
        let book = &self.rt.wishlist.epic;
        (self.current_wishes() && self.region.includes(Store::Epic) && book.matches(&self.rt.egs))
            .then_some(book)
    }

    pub(crate) fn epic_wish_status(&self) -> (bool, bool, bool) {
        self.epic_wish_book()
            .map_or((false, false, false), |b| (b.loaded, b.busy, b.failed))
    }

    pub(super) fn refresh_epic_wishes(&mut self, needed: bool, cx: &mut Cx) {
        let e = &self.rt.egs;
        let s = &mut self.rt.wishlist;
        if !self.region.includes(Store::Epic)
            || !accounts::profiles::epic_id(&e.id)
            || e.session.is_none()
        {
            if s.epic.requested.is_some() {
                s.epic = Book::default();
            }
            return;
        }
        if !s.epic.matches(e) {
            s.epic = Book {
                account: e.id.clone(),
                generation: e.generation,
                api: e.session.as_ref().map(Arc::downgrade),
                ..Default::default()
            };
        }
        if !needed
            || s.epic.busy
            || s.epic
                .requested
                .is_some_and(|t| t.elapsed() < Duration::from_secs(180))
        {
            return;
        }
        let Some(api) = e.session.clone() else { return };
        let country = self.region.epic().to_owned();
        let user = e.id.clone();
        let ticket = next_epoch();
        s.epic.requested = Some(Instant::now());
        s.epic.ticket = ticket;
        s.epic.busy = true;
        let Some(service) = accounts::service() else {
            s.epic.accept(ticket, Err(()));
            return;
        };
        let job = service.spawn(async move { epic::list(&api, &user, &country).await });
        cx.spawn(async move |weak, cx| {
            let rows = job.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |app, cx| {
                if app.epic_wish_book().is_none_or(|b| b.ticket != ticket) {
                    return;
                }
                app.rt.wishlist.epic.accept(ticket, rows);
                app.load_wish_cards(cx);
                cx.notify();
            });
        })
        .detach()
    }
    // Merge only unambiguous matches. Editions with different, explicit product
    // slugs must keep their own card, price and action.
    pub(super) fn append_epic_wishes(&self, keys: &mut Vec<Key>) {
        let Some(book) = self.epic_wish_book().filter(|b| b.loaded) else {
            return;
        };
        if book.keys.is_empty() {
            return;
        }
        // One library pass for the entire wishlist. Individual actions recheck
        // live mappings directly, so the index cannot outlive this view.
        let mut by_app = HashMap::<u32, Vec<usize>>::new();
        for (i, g) in self.games.iter().enumerate() {
            let found = self.rt.matches.get(&g.uid).and_then(Option::as_ref);
            if g.epic_items.is_empty() && g.epic_slug.is_empty() && found.is_none() {
                continue;
            }
            if g.steam != 0 {
                by_app.entry(g.steam).or_default().push(i);
            }
            if let Some((id, _)) = found {
                if *id != 0 && *id != g.steam {
                    by_app.entry(*id).or_default().push(i);
                }
            }
        }
        let mut known = HashSet::new();
        let s = &self.rt.wishlist;
        let visible: HashSet<_> = keys.iter().copied().collect();
        for row in &self.rt.prefs.wishlist {
            let key = row.key();
            if visible.contains(&key) {
                if let Some(k) = self.match_epic_row(book, key, row, Some(&by_app)) {
                    known.insert(k);
                }
            }
        }
        for &key in keys.iter() {
            let Key::Steam(id) = key else { continue };
            if let Some(row) = s.details.get(&id) {
                if let Some(k) = self.match_epic_row(book, key, &row.game, Some(&by_app)) {
                    known.insert(k);
                }
            }
        }
        let hidden = self.epic_wish_exclusions();
        let now = crate::library::now() as i64;
        for key in &book.keys {
            let row = &book.rows[key];
            if row.active(now)
                && !hidden.contains(row)
                && !known.contains(key)
                && !self.blocked(0, &row.title)
            {
                keys.push(*key);
            }
        }
    }
    fn verified_epic_wish(&self, key: Key) -> Option<&epic::Item> {
        let row = self.epic_wish_book()?.rows.get(&key)?;
        if !row.active(crate::library::now() as i64) || self.blocked(0, &row.title) {
            return None;
        }
        let slug = base(&row.slug);
        if self.games.iter().any(|g| {
            ((!g.epic_slug.is_empty() && base(&g.epic_slug).eq_ignore_ascii_case(slug))
                || (!row.items.is_empty()
                    && (g.epic_items.iter().any(|id| row.items.contains(id))
                        || g.epic_licenses()
                            .any(|id| row.items.iter().any(|x| x == id)))))
                && self.hidden(g)
        }) {
            return None;
        }
        Some(row)
    }
    /// A signed-in, regional wishlist can supply the initial quote while the
    /// catalog loads. Never infer an edition from a similar title alone.
    pub(crate) fn epic_wish_price_for_product(&self, i: usize) -> Option<&str> {
        let game = self.games.get(i)?;
        let slug = self.epic_product_slug(i);
        if slug.is_empty() || self.hidden(game) {
            return None;
        }
        let key = self.epic_wish_book()?.find(&game.title, slug)?;
        let row = self.verified_epic_wish(key)?;
        if !game.epic_items.is_empty() && !row.items.is_empty() && game.epic_items != row.items {
            return None;
        }
        row.quote(crate::library::now() as i64).0
    }

    pub(crate) fn wish_items(&self, key: Key) -> Option<&[String]> {
        Some(&self.verified_epic_wish(key)?.items)
    }
    pub(super) fn epic_wish_entry(&self, key: Key) -> Option<Entry> {
        let row = self.verified_epic_wish(key)?;
        if self.blocked(0, &row.title) {
            return None;
        }
        let art = (!row.cover.is_empty()).then(|| {
            art::remote(
                format!("epic-wish-{}-{}", row.namespace, row.offer_id),
                [String::new(), row.cover.clone(), String::new()],
            )
        });
        Some(Entry {
            steam_unavailable: false,
            game: Saved {
                title: row.title.clone(),
                slug: row.slug.clone(),
                steam: 0,
                epic: true,
            },
            art,
            price: None,
            sale: 0,
        })
    }

    pub(crate) fn wish_epic_offer<'a>(
        &'a self,
        key: Key,
        game: &Saved,
    ) -> Option<(&'a str, Option<&'a str>, u32)> {
        let book = self.epic_wish_book()?;
        let row = self.verified_epic_wish(if matches!(key, Key::Epic(_)) {
            key
        } else {
            self.counterpart(book, key, game)?
        })?;
        if self.blocked(0, &row.title) {
            return None;
        }
        let (price, sale) = row.quote(crate::library::now() as i64);
        Some((&row.slug, price, sale))
    }
}

#[cfg(any(test, feature = "previews"))]
impl Launcher {
    pub(crate) fn preview_mixed_wishes(&mut self, cx: &mut Cx) {
        let cyberpunk = self.index("cyberpunk");
        let steam_app = self.games[cyberpunk].steam;
        self.preview_epic_awards(cx);
        self.games[cyberpunk].steam = steam_app;
        let mut book = Book {
            account: self.rt.egs.id.clone(),
            generation: self.rt.egs.generation,
            ticket: 1,
            busy: true,
            ..Default::default()
        };
        let mut entries = Vec::new();
        let mut steam = Vec::new();
        self.rt.prefs.wishlist.clear();
        let mut local = false;
        for g in self.games.iter().filter(|g| g.key != "custom").take(11) {
            let mut item = Saved {
                title: g.title.clone(),
                slug: g.epic_slug.clone(),
                steam: g.steam,
                epic: false,
            };
            if !local && g.steam != 0 {
                local = true;
                self.rt.prefs.wishlist.push(item);
                continue;
            }
            if matches!(g.key, "cyberpunk" | "rdr2" | "kcd" | "alan-wake") {
                entries.push(epic::Item {
                    namespace: "example".into(),
                    offer_id: format!("game-{}", entries.len()),
                    title: g.title.clone(),
                    slug: if g.epic_slug.is_empty() {
                        format!("demo-{}", entries.len())
                    } else {
                        g.epic_slug.clone()
                    },
                    cover: String::new(),
                    items: vec![],
                    expires: None,
                    sale_end: None,
                    price: Some(if entries.len() % 2 == 0 {
                        "14,99 $".into()
                    } else {
                        "19,99 $".into()
                    }),
                    sale: if entries.len() % 2 == 0 { 25 } else { 0 },
                });
                if g.key != "cyberpunk" {
                    continue;
                }
            }
            if item.steam != 0 {
                item.slug.clear();
                steam.push((
                    item.steam,
                    Entry {
                        steam_unavailable: false,
                        game: item,
                        price: Some(
                            match g.key {
                                "cs2" => "Бесплатно",
                                "deadlock" => "По приглашению",
                                "cyberpunk" => "419 ₴",
                                "elden-ring" => "1 199 ₴",
                                "rust" => "699 ₴",
                                "outlast" => "489 ₴",
                                _ => "649 ₴",
                            }
                            .into(),
                        ),
                        art: Some(g.key),
                        sale: 0,
                    },
                ));
            }
        }
        book.finish(1, Ok(entries));
        let s = &mut self.rt.wishlist;
        s.user = self.rt.profile_key;
        s.epic = book;
        s.set(steam.iter().map(|(id, _)| *id).collect());
        s.details = steam.into_iter().collect();
        self.goto(crate::P::Wishlist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{wishlist::Action, Product, P};
    use gpui::AppContext;
    #[test]
    fn wishlist_retry_does_not_wait_for_another_store_or_its_artwork() {
        let mut state = crate::wishlist::State::default();
        let at = Some(Instant::now());
        state.asked = at;
        state.failed = true;
        state.epic.busy = true;
        state.epic.requested = at;
        state.fetching = Some(Arc::new(()));
        state.attempted.insert(42, 8);
        state.retry_idle();
        assert!(state.asked.is_none());
        assert_eq!(state.epic.requested, at);
        assert!(state.epic.busy && state.pending());
        assert_eq!(state.attempted.get(&42), Some(&8));

        state.busy = true;
        state.asked = at;
        state.epic.busy = false;
        state.epic.failed = true;
        state.retry_idle();
        assert!(state.epic.requested.is_none());
        assert!(state.busy && state.pending());
        assert_eq!(state.asked, at);
        state.busy = false;
        state.fetching = None;
        state.retry_idle();
        assert!(state.attempted.is_empty());
    }

    fn row(id: &str, title: &str) -> epic::Item {
        epic::Item {
            namespace: "test".into(),
            offer_id: id.into(),
            slug: id.into(),
            title: title.into(),
            cover: String::new(),
            items: vec![],
            expires: None,
            sale_end: None,
            price: Some("9,99 $".into()),
            sale: 50,
        }
    }
    #[test]
    fn exact_editions_only_and_late_errors_never_restore_old_rows() {
        let mut b = Book {
            ticket: 10,
            busy: true,
            ..Default::default()
        };
        b.finish(
            10,
            Ok(vec![row("a", "One"), row("b", "One"), row("b", "One")]),
        );
        assert_eq!(b.keys.len(), 2);
        assert!(b.find("One", "").is_none());
        assert_eq!(b.find("One", "b/home"), Some(b.keys[1]));
        assert_eq!(b.find("One", "/p/b/home/"), Some(b.keys[1]));
        assert!(b.find("Two", "a").is_none());
        b.ticket = 11;
        b.busy = true;
        b.finish(10, Err(()));
        assert_eq!(b.keys.len(), 2);
        b.finish(11, Err(()));
        assert!(b.keys.is_empty() && b.by_slug.is_empty() && b.failed);
    }

    #[test]
    fn expiry_applies_after_download_and_before_next_refresh() {
        let mut r = row("abc", "Demo");
        r.sale_end = Some(100);
        r.expires = Some(110);
        assert_eq!(r.quote(99), (Some("9,99 $"), 50));
        assert_eq!(r.quote(100), (None, 0));
        assert!(r.active(109) && !r.active(110));
        let base = Saved {
            title: "Demo".into(),
            steam: 0,
            slug: "demo".into(),
            epic: true,
        };
        assert!(!base.matches(0, "Demo", "demo--deluxe"));
        let deluxe = Saved {
            slug: "demo--deluxe".into(),
            ..base
        };
        assert!(!deluxe.matches(12, "Demo", ""));
    }

    #[gpui::test]
    fn hidden_localizations_and_multiple_base_games_never_inherit_prices(
        cx: &mut gpui::TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.preview_mixed_wishes(cx);
            let i = a.index("cyberpunk");
            a.games[i].epic_slug = "Secret-Title/home".into();
            a.rt.prefs.hidden.insert(a.games[i].uid.clone());
            let mut hidden = row("other", "Локализация");
            hidden.items = vec!["example:cyberpunk".into()];
            let s = &mut a.rt.wishlist;
            s.epic.busy = true;
            s.epic.finish(
                1,
                Ok(vec![
                    row("secret-title", "Hidden EN"),
                    hidden,
                    row("common", "Common"),
                ]),
            );
            a.rt.prefs.wishlist.clear();
            s.set(vec![111, 222]);
            for id in [111, 222] {
                s.details.insert(
                    id,
                    Entry {
                        steam_unavailable: false,
                        game: Saved {
                            title: "Common".into(),
                            steam: id,
                            slug: String::new(),
                            epic: false,
                        },
                        art: None,
                        price: None,
                        sale: 0,
                    },
                );
            }
            let hidden = s.epic.keys[0];
            let by_id = s.epic.keys[1];
            assert_eq!(a.wish_keys().0.len(), 3);
            assert!(a.wish_entry(hidden).is_none() && a.wish_entry(by_id).is_none());
            assert!(!a.wish_entry(Key::Steam(111)).unwrap().game.epic);
            assert!(!a.wish_entry(Key::Steam(222)).unwrap().game.epic);
        });
    }

    #[gpui::test]
    fn one_gold_edition_cannot_attach_to_a_base_game_with_the_same_title(
        cx: &mut gpui::TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.preview_mixed_wishes(cx);
            a.rt.prefs.wishlist.clear();
            let i = a.index("arc");
            let id = a.games[i].steam;
            let name = a.games[i].title.clone();
            a.games[i].epic_slug.clear();
            let s = &mut a.rt.wishlist;
            s.set(vec![id]);
            s.details.insert(
                id,
                Entry {
                    steam_unavailable: false,
                    game: Saved {
                        steam: id,
                        title: name.clone(),
                        slug: String::new(),
                        epic: false,
                    },
                    price: None,
                    sale: 0,
                    art: None,
                },
            );
            s.epic.busy = true;
            s.epic.finish(1, Ok(vec![row("sample--gold", &name)]));
            let (keys, _) = a.wish_keys();
            assert_eq!(keys.len(), 2);
            let new = a.resolve_product(Product::Wish(keys[1])).unwrap();
            assert_ne!(i, new);
            assert_eq!(a.games[new].epic_slug, "sample--gold");
            assert!(a.games[i].epic_slug.is_empty());
            assert_eq!(a.games[new].steam, 0);
        });
    }

    #[gpui::test]
    fn product_quote_is_scoped_to_the_current_epic_offer_and_account(
        cx: &mut gpui::TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.preview_mixed_wishes(cx);
            let mut item = row("island--gold", "Island Gold");
            item.items = vec!["island:base".into(), "island:expansion".into()];
            let book = &mut a.rt.wishlist.epic;
            book.busy = true;
            book.finish(1, Ok(vec![item]));
            let key = book.keys[0];
            let i = a.resolve_product(Product::Wish(key)).unwrap();
            assert_eq!(a.game_epic_price(i), Some("9,99 $"));
            assert!(a
                .product_prices(i)
                .contains(&("Epic Games", "9,99 $".into())));
            a.games[i].epic_slug = "island".into();
            assert_eq!(a.game_epic_price(i), None);
            a.games[i].epic_slug = "island--gold".into();
            let items = a.games[i].epic_items.clone();
            a.games[i].epic_items = vec!["island:different".into()];
            assert_eq!(a.game_epic_price(i), None);
            a.games[i].epic_items = items;
            a.rt.wishlist.epic.rows.get_mut(&key).unwrap().sale_end = Some(1);
            assert_eq!(a.game_epic_price(i), None);
            a.rt.wishlist.epic.rows.get_mut(&key).unwrap().sale_end = None;
            assert_eq!(a.game_epic_price(i), Some("9,99 $"));
            a.rt.egs.generation += 1;
            assert_eq!(a.game_epic_price(i), None);
        });
    }

    #[gpui::test]
    fn epic_wishes_follow_the_account_and_open_in_dash_only(cx: &mut gpui::TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a,cx|{
            a.motion=false;
            a.preview_mixed_wishes(cx);
            let account=a.rt.egs.generation;
            let book=&mut a.rt.wishlist.epic;
            book.busy=true;
            book.finish(1,Ok(vec![row("alone","Epic Only"),row("hidden","Secret game"),row("same","Common")]));
            a.rt.blocked_names.insert(model::recommendation_key("Secret game"));
            a.rt.prefs.wishlist.clear();
            let id=12345;
            let s=&mut a.rt.wishlist;
            s.set(vec![id]);
            s.details.insert(id, Entry {steam_unavailable:false,game:Saved{steam:id,title:"Common".into(),slug:String::new(),epic:false},price:Some("179 ₴".into()),sale:0,art:None});
            let (keys, pages)=a.wish_keys();
            assert_eq!((keys.len(),pages),(2,1));
            let joined=a.wish_entry(Key::Steam(id)).unwrap();
            assert_eq!(joined.price.as_deref(),Some("179 ₴"));
            assert!(joined.game.epic);
            assert_eq!(a.wish_epic_offer(Key::Steam(id),&joined.game),Some(("same",Some("9,99 $"),50)));
            let key=keys[1];
            assert!(matches!(key,Key::Epic(_)));
            assert!(matches!(a.wish_drop(key),Action::Epic{key: shown,add:false,..} if shown==key));
            assert!(a.wish_entry(key).unwrap().price.is_none());
            a.open_product(Product::Wish(key));
            assert!(matches!(a.page,P::Game(i) if a.on_store_product(i) && a.games[i].epic_slug=="alone"));
            assert!(a.rt.opened.is_empty());
            a.go_back();
            a.rt.egs.generation=account+1;
            assert_eq!(a.wish_keys().0,vec![Key::Steam(id)]);
            assert!(a.wish_entry(key).is_none());
            assert!(!a.wish_entry(Key::Steam(id)).unwrap().game.epic);
        });
    }
}
