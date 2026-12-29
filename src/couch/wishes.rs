//! A wishlist is a temporary view above the store shelf. Its cursor follows
//! the offer, never a row number in a newly synchronized account.
use super::*;
use crate::wishlist::{Action, Key};

const WINDOW: usize = 6;

#[derive(Clone, Copy)]
pub(crate) enum WishPress {
    Button(Pad),
    Pick(usize),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct WishIdentity {
    key: Key,
    title: String,
    steam: u32,
    slug: String,
    items: Vec<String>,
}

impl WishIdentity {
    fn matches(&self, game: &Game) -> bool {
        let edition = self.slug.contains("--");
        (self.steam == 0 || game.steam == self.steam)
            && (self.slug.is_empty()
                || game
                    .epic_slug
                    .trim_end_matches("/home")
                    .eq_ignore_ascii_case(&self.slug))
            && (self.items.is_empty() || self.items == game.epic_items)
            && (!edition || game.steam == 0 || game.owns_epic_item(&self.items))
            && (self.steam != 0
                || !self.slug.is_empty()
                || !self.items.is_empty()
                || game.matches_name(&self.title))
    }

    pub(super) fn valid_product(&self, app: &Launcher, game: &Game) -> bool {
        self.matches(game)
            && app
                .rt
                .couch
                .wishes
                .as_ref()
                .is_some_and(|w| w.session.current(app))
            && WishTile::read(app, self.key).is_some_and(|r| r.id == *self)
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct WishTile {
    id: WishIdentity,
    pub art: Option<&'static str>,
    pub steam: Option<(String, u32)>,
    pub epic: Option<(String, u32)>,
    merged: bool,
}

impl WishTile {
    pub fn can_manage(&self, app: &Launcher) -> bool {
        let actionable = |a| !matches!(a, Action::Wait | Action::Retry);
        actionable(app.wish_drop(self.id.key))
            || app.wish_secondary_drop(self.id.key).is_some_and(actionable)
    }

    pub fn title(&self) -> &str {
        &self.id.title
    }

    pub fn origin(&self) -> &'static str {
        match (self.id.key, self.merged) {
            (Key::Local(_), true) => "DASH и Epic Games",
            (Key::Steam(_), true) => "Steam и Epic Games",
            (Key::Steam(_), _) => "Steam",
            (Key::Epic(_), _) => "Epic Games",
            (Key::Local(_), _) => "DASH",
        }
    }

    pub fn symbol(&self) -> &'static str {
        match self.id.key {
            Key::Steam(_) => "steam",
            Key::Epic(_) => "epic",
            Key::Local(_) => "heart_on",
        }
    }

    fn read(app: &Launcher, key: Key) -> Option<Self> {
        let row = app.wish_entry(key)?;
        let slug = row.game.slug.trim_end_matches("/home").to_owned();
        let edition = slug.contains("--");
        let steam = if edition { 0 } else { row.game.steam };
        let items = if matches!(key, Key::Epic(_)) {
            app.wish_items(key)?.to_vec()
        } else {
            Vec::new()
        };
        let offer = app.wish_epic_offer(key, &row.game);
        if offer
            .is_some_and(|(path, _, _)| !path.trim_end_matches("/home").eq_ignore_ascii_case(&slug))
            || matches!(key, Key::Epic(_)) && offer.is_none()
            || !row.game.epic && steam == 0
        {
            return None;
        }
        let epic = row.game.epic.then(|| {
            let (quote, sale) = match offer {
                Some((_, price, sale)) => (price, sale),
                None => (app.shop_epic_price(&row.game.title, &slug), 0),
            };
            (quote.unwrap_or_default().to_owned(), sale)
        });
        Some(Self {
            id: WishIdentity {
                key,
                title: row.game.title,
                steam,
                slug,
                items,
            },
            art: row.art.filter(|key| *key != "custom"),
            steam: (steam != 0).then(|| {
                (
                    row.price.unwrap_or_else(|| {
                        if row.steam_unavailable {
                            "Недоступно".to_owned()
                        } else {
                            "Уточнить цену".to_owned()
                        }
                    }),
                    app.couch_steam_sale(steam, row.sale),
                )
            }),
            epic,
            merged: offer.is_some(),
        })
    }
}

struct Session {
    profile: u64,
    user: u64,
    generation: u64,
    epoch: u64,
    epic: String,
    epic_generation: u64,
    region: library::Region,
}

impl Session {
    fn capture(app: &Launcher) -> Self {
        let rt = &app.rt;
        Self {
            profile: rt.profile_key,
            user: rt.user,
            generation: rt.steam.generation,
            epoch: rt.wishlist.wish_epoch(),
            epic: rt.egs.id.clone(),
            epic_generation: rt.egs.generation,
            region: app.region,
        }
    }

    fn current(&self, app: &Launcher) -> bool {
        let rt = &app.rt;
        self.profile == rt.profile_key
            && self.profile == rt.selected_profile_key()
            && self.user == rt.user
            && self.generation == rt.steam.generation
            && self.epoch == rt.wishlist.wish_epoch()
            && self.region == app.region
            && self.epic == rt.egs.id
            && self.epic_generation == rt.egs.generation
    }
}

pub(crate) struct WishBrowser {
    session: Session,
    desktop_page: usize,
    pub ticket: u64,
    pub rows: Vec<WishTile>,
    pub index: usize,
    pub page: usize,
    pub pages: usize,
    pub loading: bool,
    pub missing: bool,
    pub progress: f32,
    changed: Instant,
}

impl WishBrowser {
    fn changed(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        self.changed = Instant::now();
    }

    pub fn first(&self) -> usize {
        self.index / WINDOW * WINDOW
    }

    pub fn visible(&self) -> std::ops::Range<usize> {
        self.first()..(self.first() + WINDOW).min(self.rows.len())
    }

    pub fn focused(&self) -> Option<&WishTile> {
        self.rows.get(self.index)
    }

    fn select(&mut self, n: usize) {
        let n = n.min(self.rows.len().saturating_sub(1));
        if self.index != n {
            self.index = n;
            self.changed();
        }
    }
}

impl Sheet {
    pub(crate) fn wish_choices(&self) -> bool {
        matches!(
            self.choices.first(),
            Some((_, _, Order::Act(A::Ui(Cmd::Wish(_)))))
        )
    }

    fn wish_choice(&mut self, store: Store, saved: bool, command: Action) {
        let (icon, name) = match store {
            Store::Local => ("heart_on", "DASH"),
            _ => (store.icon(), store.label()),
        };
        let text = match command {
            Action::Wait => {
                self.note.push_str(&format!("   ·   Обновляем {name}…"));
                return;
            }
            Action::Retry => format!("Повторить загрузку списка {name}"),
            _ if store == Store::Local && saved => "Убрать из закладок DASH".into(),
            _ if store == Store::Local => "Добавить в закладки DASH".into(),
            _ if saved => format!("Убрать из желаемого {name}"),
            _ => format!("Добавить в желаемое {name}"),
        };
        self.action(icon, text, Cmd::Wish(command));
    }
}

impl Launcher {
    // Called after the sheet was accepted. The key must still be the same
    // visible offer in the same list, even if a refresh moved the cursor.
    pub(crate) fn couch_wish_target(&self, key: Key) -> bool {
        self.couch_wishes_visible()
            && self.popup == D::None
            && self.rt.couch.wishes.as_ref().is_some_and(|list| {
                list.session.current(self)
                    && self.wish_keys().0.contains(&key)
                    && list.focused().is_some_and(|row| {
                        row.id.key == key
                            && WishTile::read(self, key).is_some_and(|now| now.id == row.id)
                    })
            })
    }

    pub(super) fn choose_card_wish(&mut self, i: usize) {
        let Some((_, secondary_saved, secondary)) = self.wish_secondary(i) else {
            return;
        };
        let (_, saved, primary) = self.wish_control(i);
        let mut sheet = Sheet::new("Желаемое", self.games[i].title.clone());
        sheet.bind(i, &self.games[i]);
        sheet.wish_choice(
            self.wish_primary_store(i).unwrap_or(Store::Local),
            saved,
            primary,
        );
        sheet.wish_choice(Store::Epic, secondary_saved, secondary);
        if !sheet.choices.is_empty() {
            self.rt.couch.sheet = Some(sheet);
        }
    }

    fn choose_list_wish(&mut self, key: Key) {
        if !self.couch_wish_target(key) {
            return;
        }
        let Some(row) = self
            .rt
            .couch
            .wishes
            .as_ref()
            .and_then(WishBrowser::focused)
            .filter(|r| r.can_manage(self))
        else {
            return;
        };
        let store = match key {
            Key::Steam(_) => Store::Steam,
            Key::Epic(_) => Store::Epic,
            Key::Local(_) => Store::Local,
        };
        let mut sheet = Sheet::new("Убрать из желаемого?", row.title());
        sheet.wish_choice(store, true, self.wish_drop(key));
        if let Some(command) = self.wish_secondary_drop(key) {
            sheet.wish_choice(Store::Epic, true, command);
        }
        if !sheet.choices.is_empty() {
            self.rt.couch.sheet = Some(sheet);
        }
    }

    pub(crate) fn couch_wishes_visible(&self) -> bool {
        let c = &self.rt.couch;
        c.active && c.wishes.is_some() && c.card.is_none()
    }

    pub(super) fn open_couch_wishes(&mut self, cx: &mut Cx) {
        let state = &self.rt.couch;
        if !state.active
            || state.tab != Tab::Store
            || state.wishes.is_some()
            || state.search.edit.is_some()
            || state.card.is_some()
            || self.popup != D::None
        {
            return;
        }
        self.rt.couch.wishes = Some(WishBrowser {
            session: Session::capture(self),
            desktop_page: self.rt.wishlist.page,
            ticket: 0,
            rows: Vec::new(),
            index: 0,
            page: 0,
            pages: 0,
            loading: false,
            missing: false,
            progress: 1.,
            changed: Instant::now(),
        });
        // The first refresh can initialize the authenticated wishlist epoch.
        self.refresh_wishlist(cx);
        let session = Session::capture(self);
        if let Some(list) = self.rt.couch.wishes.as_mut() {
            if list.session.epoch != session.epoch {
                list.desktop_page = self.rt.wishlist.page;
            }
            list.session = session;
            list.changed();
        }
        self.sync_couch_wishes();
        cx.notify();
    }

    pub(super) fn close_couch_wishes(&mut self) {
        if let Some(list) = self.rt.couch.wishes.take() {
            if list.session.current(self) {
                self.rt.wishlist.page = list.desktop_page;
            }
            self.rt.couch.card = None;
            self.rt.couch.sheet = None;
        }
    }

    pub(super) fn check_couch_wishes(&mut self) -> bool {
        if self
            .rt
            .couch
            .wishes
            .as_ref()
            .is_some_and(|list| !list.session.current(self))
        {
            self.close_couch_wishes();
            return false;
        }
        true
    }

    fn sync_couch_wishes(&mut self) {
        let (keys, pages) = self.wish_keys();
        let rows: Vec<_> = keys
            .iter()
            .filter_map(|&k| WishTile::read(self, k))
            .collect();
        let page = self.rt.wishlist.page.min(pages.saturating_sub(1));
        let pending = self.rt.loading
            || self.rt.wishlist.busy
            || self.rt.wishlist.pending()
            || self.epic_wish_status().1;
        let Some(list) = self.rt.couch.wishes.as_mut() else {
            return;
        };
        list.loading = pending;
        list.missing = rows.len() != keys.len();
        if list.page != page || list.pages != pages || list.rows != rows {
            let retain = list
                .focused()
                .and_then(|prev| rows.iter().position(|row| row.id == prev.id));
            list.index = retain
                .unwrap_or(if list.page == page { list.index } else { 0 })
                .min(rows.len().saturating_sub(1));
            list.rows = rows;
            list.page = page;
            list.pages = pages;
            list.changed();
        }
    }

    pub(super) fn prepare_couch_wishes(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.couch_wishes_visible() {
            return false;
        }
        self.sync_couch_wishes();
        let Some(list) = self.rt.couch.wishes.as_mut() else {
            return false;
        };
        let t = if self.motion && w.is_window_active() {
            (list.changed.elapsed().as_secs_f32() / 0.21).min(1.)
        } else {
            1.
        };
        list.progress = 1. - (1. - t).powi(3);
        if t < 1. {
            w.request_animation_frame();
        }
        if let Some(key) = list.focused().and_then(|r| r.art) {
            self.remember_art(key, w, cx);
        }
        true
    }

    fn open_couch_wish(&mut self, id: WishIdentity, cx: &mut Cx) {
        let Some(i) = self.resolve_product(Product::Wish(id.key)) else {
            return;
        };
        if !id.valid_product(self, &self.games[i]) {
            self.notice("Предложение изменилось. Обновите список желаемого.");
            return;
        }
        self.open_couch_product(i, None, cx);
        if let Some(card) = self.rt.couch.card.as_mut() {
            card.wish = Some(id);
        }
    }

    pub(crate) fn couch_wish_input(&mut self, ticket: u64, press: WishPress, cx: &mut Cx) {
        if !self.couch_wishes_visible() || self.popup != D::None || self.rt.couch.sheet.is_some() {
            return;
        }
        if !self.check_couch_wishes() {
            cx.notify();
            return;
        }
        self.sync_couch_wishes();
        let Some(list) = self.rt.couch.wishes.as_mut().filter(|w| w.ticket == ticket) else {
            cx.notify();
            return;
        };
        let pos = list.index;
        let last = list.rows.len().saturating_sub(1);
        match press {
            WishPress::Button(Pad::B | Pad::Back | Pad::Start) => self.close_couch_wishes(),
            WishPress::Button(Pad::Y) => {
                if let Some(key) = list.focused().map(|row| row.id.key) {
                    self.choose_list_wish(key);
                }
            }
            WishPress::Button(Pad::X) => {
                if !list.loading {
                    self.wish_action(Action::Retry, cx);
                    self.sync_couch_wishes();
                }
            }
            WishPress::Pick(n) if n != pos => {
                if list.visible().contains(&n) {
                    list.select(n);
                }
            }
            WishPress::Button(Pad::A) | WishPress::Pick(_) => {
                if let Some(id) = list.focused().map(|r| r.id.clone()) {
                    self.open_couch_wish(id, cx);
                }
            }
            WishPress::Button(
                key @ (Pad::LB
                | Pad::RB
                | Pad::Left
                | Pad::Right
                | Pad::LT
                | Pad::RT
                | Pad::Up
                | Pad::Down),
            ) => {
                let prev = matches!(key, Pad::LB | Pad::Left | Pad::LT | Pad::Up);
                let section = matches!(key, Pad::LB | Pad::RB);
                let jump = matches!(key, Pad::LT | Pad::RT | Pad::Left | Pad::Right) || section;
                let step = if jump { WINDOW } else { 1 };
                let more = if prev {
                    list.page > 0
                } else {
                    list.page + 1 < list.pages
                };
                let edge = if prev { pos == 0 } else { pos == last };
                if more && (section || edge) {
                    let target = if prev { list.page - 1 } else { list.page + 1 };
                    self.wish_action(Action::Page(target), cx);
                    self.sync_couch_wishes();
                    if prev && !section {
                        if let Some(list) = self.rt.couch.wishes.as_mut() {
                            list.select(usize::MAX);
                        }
                    }
                } else {
                    list.select(if prev {
                        pos.saturating_sub(step)
                    } else {
                        pos + step
                    });
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn couch_offer_prices(&self, i: usize) -> Vec<(&'static str, String)> {
        if let Some(id) = self
            .rt
            .couch
            .card
            .as_ref()
            .filter(|c| c.index == i)
            .and_then(|c| c.wish.as_ref())
        {
            if self
                .games
                .get(i)
                .is_none_or(|game| !id.valid_product(self, game))
            {
                return Vec::new();
            }
        }
        self.product_prices(i)
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_wishes(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let variant = std::env::var("DASH_PREVIEW_WISH");
        if matches!(variant.as_deref(), Ok("product" | "choose")) {
            let i = self.preview_dual_wish(cx);
            self.toggle_couch(cx);
            self.couch_tab(Tab::Store, cx);
            self.open_couch_product(i, None, cx);
            if variant.as_deref() == Ok("choose") {
                self.choose_card_wish(i);
            }
            return;
        }
        self.preview_mixed_wishes(cx);
        self.goto(P::Home);
        self.toggle_couch(cx);
        self.couch_tab(Tab::Store, cx);
        self.open_couch_wishes(cx);
        if let Some(list) = self.rt.couch.wishes.as_mut() {
            if let Some(n) = list.rows.iter().position(|r| r.merged && r.id.steam != 0) {
                list.select(n);
            }
        }
        if variant.as_deref() == Ok("manage") {
            self.couch_input(Pad::Y, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wishlist::Saved;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn setup(a: &mut Launcher, cx: &mut Cx) {
        a.preview_mixed_wishes(cx);
        a.goto(P::Home);
        a.begin_couch(cx);
        a.couch_tab(Tab::Store, cx);
    }

    fn list(a: &Launcher) -> &WishBrowser {
        a.rt.couch.wishes.as_ref().unwrap()
    }

    fn local(n: u32) -> Saved {
        Saved {
            title: format!("Пример {n}"),
            steam: 10_000_000 + n,
            slug: String::new(),
            epic: false,
        }
    }

    #[gpui::test]
    fn removal_needs_the_confirmed_row_and_rejects_late_clicks(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, cx);
            a.rt.prefs.wishlist = vec![local(4), local(5)];
            a.couch_input(Pad::X, cx);
            let first = list(a).focused().unwrap().id.key;
            assert!(a.couch_wish_target(first));
            a.couch_input(Pad::Y, cx);
            let stale = a.rt.couch.sheet.as_ref().unwrap();
            assert!(stale.wish_choices());
            assert_eq!(stale.choices.len(), 1);
            let old = stale.id;
            a.couch_input(Pad::A, cx); // a new, unpainted panel cannot accept input
            assert_eq!(a.rt.prefs.wishlist.len(), 2);
            a.couch_input(Pad::B, cx);
            a.couch_input(Pad::Down, cx);
            assert!(!a.couch_wish_target(first));
            a.couch_input(Pad::Y, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_sheet_pick(old, Some(0), cx);
            assert_eq!(a.rt.prefs.wishlist.len(), 2);
            a.couch_input(Pad::A, cx);
            assert!(a.couch_wishes_visible());
            assert_eq!(a.rt.prefs.wishlist.len(), 1);
            assert_eq!(a.rt.prefs.wishlist[0].title, "Пример 4");
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn merged_remove_menu_binds_each_store_and_expires_on_epic_switch(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, cx);
            a.couch_input(Pad::X, cx);
            let n = list(a)
                .rows
                .iter()
                .position(|row| row.merged && matches!(row.id.key, Key::Steam(_)))
                .unwrap();
            for _ in 0..n {
                a.couch_input(Pad::Down, cx);
            }
            let key = list(a).focused().unwrap().id.key;
            let primary = a.wish_drop(key);
            let secondary = a.wish_secondary_drop(key).unwrap();
            assert!(matches!(
                secondary,
                Action::Epic { game: None, key: target, add: false, .. } if key == target
            ));
            a.couch_input(Pad::Y, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.choices.len(), 2);
            let actions = [("steam", primary), ("epic", secondary)];
            for ((icon, _, order), (expected, action)) in sheet.choices.iter().zip(actions) {
                assert_eq!(*icon, expected);
                assert!(matches!(*order, Order::Act(A::Ui(Cmd::Wish(c))) if c == action));
            }
            a.couch_input(Pad::Down, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.selected, 1);
            sheet.simulate_paint();
            let old = sheet.id;
            a.rt.egs.generation += 1;
            a.couch_sheet_pick(old, Some(1), cx);
            assert!(!a.couch_wish_target(key));
            assert!(a.rt.couch.wishes.is_none() && a.rt.couch.sheet.is_none());
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn store_shortcut_preserves_both_quotes_and_card_back_restores_the_same_offer(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, cx);
            let original = a.rt.couch.index();
            let saved = a.rt.prefs.wishlist.len();
            a.couch_input(Pad::X, cx);
            assert!(a.couch_wishes_visible());
            assert!(list(a)
                .rows
                .iter()
                .any(|r| matches!(r.id.key, Key::Local(_))));
            assert!(list(a)
                .rows
                .iter()
                .any(|r| matches!(r.id.key, Key::Epic(_))));
            let n = list(a)
                .rows
                .iter()
                .position(|r| matches!(r.id.key, Key::Steam(_)) && r.merged)
                .unwrap();
            for _ in 0..n {
                a.couch_input(Pad::Down, cx);
            }
            let row = list(a).focused().unwrap();
            let id = row.id.clone();
            let steam = row.steam.as_ref().unwrap().0.clone();
            let epic = row.epic.as_ref().unwrap().0.clone();
            assert!(!steam.is_empty() && !epic.is_empty());
            a.couch_input(Pad::A, cx);
            assert!(!a.couch_wishes_visible());
            let index = a.rt.couch.card.as_ref().unwrap().index;
            assert!(id.valid_product(a, &a.games[index]));
            let prices = a.couch_offer_prices(index);
            assert!(prices.contains(&("Steam", steam)) && prices.contains(&("Epic Games", epic)));
            a.couch_input(Pad::B, cx);
            assert!(a.couch_wishes_visible() && list(a).focused().unwrap().id == id);
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.tab, Tab::Store);
            assert_eq!(a.rt.couch.index(), original);
            assert_eq!(a.rt.prefs.wishlist.len(), saved);
            assert!(a.rt.couch.wishes.is_none() && a.rt.opened.is_empty() && a.popup == D::None);
        });
    }

    #[gpui::test]
    fn menu_and_page_controls_do_not_scroll_or_repage_the_desktop(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, cx);
            a.rt.prefs.wishlist = (0..55).map(local).collect();
            a.rt.wishlist.page = 1;
            a.scroll = 72.;
            a.target = 106.;
            a.couch_input(Pad::Start, cx);
            a.couch_input(Pad::Down, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(list(a).page, 1);
            assert_eq!(list(a).rows.len(), 24);
            a.couch_input(Pad::RT, cx);
            assert_eq!(list(a).visible(), 6..12);
            let stale = list(a).ticket;
            a.couch_input(Pad::LB, cx);
            assert_eq!(list(a).page, 0);
            a.couch_wish_input(stale, WishPress::Pick(0), cx);
            assert!(a.rt.couch.card.is_none());
            a.couch_input(Pad::RB, cx);
            a.couch_input(Pad::RB, cx);
            assert_eq!(list(a).page, 2);
            assert_eq!(list(a).focused().unwrap().title(), "Пример 48");
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.wishlist.page, 1);
            assert_eq!((a.scroll, a.target), (72., 106.));
        });
    }

    #[gpui::test]
    fn explicit_edition_never_borrows_a_steam_base_price_or_activates_a_rebound_card(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, cx);
            let i = a.index("cyberpunk");
            let title = a.games[i].title.clone();
            a.rt.prefs.wishlist.insert(
                0,
                Saved {
                    title,
                    steam: a.games[i].steam,
                    slug: "cyberpunk-2077--ultimate".into(),
                    epic: true,
                },
            );
            a.couch_input(Pad::X, cx);
            assert!(list(a).focused().unwrap().steam.is_none());
            a.couch_input(Pad::A, cx);
            let index = a.rt.couch.card.as_ref().unwrap().index;
            assert_ne!(index, i);
            assert_eq!(a.games[index].steam, 0);
            assert_eq!(a.games[index].epic_slug, "cyberpunk-2077--ultimate");
            a.games[index].epic_slug = "cyberpunk-2077".into();
            a.couch_input(Pad::A, cx);
            assert!(
                a.couch_wishes_visible() && a.rt.couch.sheet.is_none() && a.rt.opened.is_empty()
            );
        });
    }

    #[gpui::test]
    fn hidden_replacement_region_and_account_changes_consume_stale_input(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, cx);
            a.couch_input(Pad::X, cx);
            let row = list(a).focused().unwrap();
            let id = row.id.clone();
            let ticket = list(a).ticket;
            let uid = a
                .games
                .iter()
                .find(|g| g.title == id.title)
                .unwrap()
                .uid
                .clone();
            a.rt.prefs.hidden.insert(uid);
            a.couch_wish_input(ticket, WishPress::Button(Pad::A), cx);
            assert!(a.rt.couch.card.is_none());
            assert!(list(a).rows.iter().all(|r| r.id != id));
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.card.is_some());
            a.rt.egs.generation += 1;
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.wishes.is_none() && a.rt.couch.card.is_none());
            a.couch_input(Pad::X, cx);
            a.region = library::Region::for_store(Store::Steam);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.wishes.is_none() && a.rt.opened.is_empty());
            a.couch_input(Pad::X, cx);
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            a.couch_input(Pad::A, cx);
            assert!(
                a.rt.couch.wishes.is_none() && a.rt.couch.card.is_none() && a.rt.opened.is_empty()
            );
        });
    }

    #[gpui::test]
    fn compact_keyboard_opens_product_and_returns_to_store_via_wishes(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut a = Launcher::new(handle, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            setup(&mut a, cx);
            a
        });
        ui.simulate_resize(size(px(800.), px(480.)));
        ui.simulate_keystrokes("x down ctrl-f");
        assert!(app.read_with(ui, |a, _| a.couch_wishes_visible()
            && list(a).index == 1
            && a.rt.couch.search.edit.is_none()));
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a, _| a.rt.couch.card.is_some()));
        ui.simulate_resize(size(px(1376.), px(774.)));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.couch_wishes_visible() && list(a).index == 1));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Store
            && a.rt.couch.wishes.is_none()
            && a.rt.opened.is_empty()));
    }
}
