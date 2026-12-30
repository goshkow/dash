//! Steam add-ons live outside the games index. Keep the desktop's open catalogue
//! intact and retain the exact TV game, profile, region and focused tile.
use super::*;
use crate::extras::{self, Catalog, Item, SIZE};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Source {
    index: usize,
    parent: u32,
    account: (u64, u64),
    session: u64,
    region: library::Region,
    owner: Option<u64>,
    opening: Option<u64>,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open(Source),
    Store(u64, u32),
    Verify(u64, u64),
}

#[derive(Clone, Copy)]
pub(crate) enum DlcPress {
    Button(Pad),
    Pick(usize),
}

pub(crate) struct Addons {
    source: Source,
    game: BoundGame,
    install_dir: Option<std::path::PathBuf>,
    pub catalog: Catalog,
    pub cursor: usize,
    pub ticket: u64,
    pub reveal: f32,
    pub focus: f32,
    changed: Instant,
    pub(super) closing: bool,
    last: Instant,
    task: Option<Task<()>>,
}

impl Addons {
    pub fn index(&self) -> usize {
        self.game.index
    }
    pub fn current(&self, app: &Launcher) -> bool {
        app.rt.couch.active
            && app
                .games
                .get(self.index())
                .is_some_and(|g| self.game.matches(g))
            && app.couch_addon_source(self.index()) == Some(self.source)
            && self.catalog.parent == self.source.parent
            && self
                .catalog
                .items
                .iter()
                .all(|i| !app.blocked(i.id, &i.name))
    }
    pub fn pages(&self) -> usize {
        self.catalog.ids.len().div_ceil(SIZE)
    }
    pub fn license(
        &self,
        app: &Launcher,
        grants: &[(u64, Vec<u32>)],
        id: u32,
    ) -> Option<&'static str> {
        let owners = app.rt.owners(&Target::Steam(id));
        let slots = grants
            .iter()
            .filter(|(_, ids)| ids.binary_search(&id).is_ok())
            .map(|(slot, _)| *slot)
            .chain(owners);
        let mut other = false;
        for slot in slots {
            if self.source.owner.is_none_or(|preferred| preferred == slot) {
                return Some("Есть лицензия");
            }
            other = true;
        }
        other.then_some("Другой аккаунт")
    }
    fn advance(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        self.changed = Instant::now();
    }
    fn finish(&mut self, ticket: u64, result: Option<(Vec<u32>, Vec<Item>)>) {
        if self.ticket != ticket || self.closing || self.catalog.busy.is_none() {
            return;
        }
        let cat = &mut self.catalog;
        cat.busy = None;
        cat.failed = result.is_none();
        if let Some((ids, items)) = result {
            cat.ids = ids;
            cat.items = items;
        }
        self.cursor = 0;
        self.advance();
    }
    fn request(&mut self, page: usize, refresh: bool, demo: bool, cx: &mut Cx) {
        if self.catalog.busy.is_some() || page > 0 && page >= self.pages() {
            return;
        }
        self.cursor = 0;
        self.advance();
        let ticket = self.ticket;
        let cat = &mut self.catalog;
        cat.busy = Some(Instant::now());
        cat.items.clear();
        cat.failed = false;
        cat.page = page;
        if refresh {
            cat.ids.clear();
        }
        if demo {
            #[cfg(any(test, feature = "previews"))]
            self.finish(ticket, Some(sample()));
            return;
        }
        let ids = cat.ids.clone();
        let source = self.source;
        let job = cx
            .background_executor()
            .spawn(async move { extras::load(source.parent, source.region.steam(), ids, page) });
        self.task = Some(cx.spawn(async move |weak, cx| {
            let mut result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if !app
                    .rt
                    .couch
                    .addons
                    .as_ref()
                    .is_some_and(|a| a.ticket == ticket && a.current(app))
                {
                    return;
                }
                if let Some((_, items)) = &mut result {
                    items.retain(|i| !app.blocked(i.id, &i.name));
                }
                if let Some(a) = &mut app.rt.couch.addons {
                    a.finish(ticket, result);
                    cx.notify();
                }
            });
        }));
    }
    pub fn verifier(&self, app: &Launcher) -> Option<u64> {
        let owner = self.source.owner?;
        let parent = self.source.parent;
        if app.rt.installs.contains(&Target::Steam(parent))
            || !app
                .extra_licenses(parent)
                .iter()
                .any(|(slot, _)| *slot == owner)
        {
            return None;
        }
        let (i, slot) = app.installed_parent(parent)?;
        (i == self.index()
            && self.install_dir.as_ref() == Some(&app.games[i].sources[slot].dir)
            && app.couch_copy_idle(&app.games[i], slot))
        .then_some(owner)
    }
}

impl Launcher {
    fn couch_addon_source(&self, i: usize) -> Option<Source> {
        let game = self.games.get(i)?;
        let parent = self.stores(i).0;
        let focused = match &self.rt.couch.card {
            Some(card) => card.index == i && !card.zoom && card.valid(self),
            None => {
                self.couch_valid()
                    && matches!(self.rt.couch.focused(), Some(Entry::Game(n, _)) if *n == i)
            }
        };
        if !focused
            || parent == 0
            || !self.region.includes(Store::Steam)
            || self.hidden(game)
            || self.blocked(parent, &game.title)
            || self.rt.prefs.private.contains(&game.uid)
        {
            return None;
        }
        Some(Source {
            index: i,
            parent,
            session: self.rt.session,
            account: (self.rt.profile_key, self.rt.steam.generation),
            owner: self.rt.preferred_owner(&Target::Steam(parent)),
            region: self.region,
            opening: self.rt.couch.card.as_ref().map(|c| c.opening),
        })
    }

    pub(super) fn couch_addon_row(&self, i: usize, sheet: &mut Sheet) {
        let Some(source) = self.couch_addon_source(i) else {
            return;
        };
        let count = self
            .rt
            .product_data
            .get(&source.parent)
            .map(|p| p.dlc.len());
        if count == Some(0) && self.extra_licenses(source.parent).is_empty() {
            return;
        }
        sheet.push("plus", "Дополнения Steam", Order::Dlc(Action::Open(source)));
    }

    pub(super) fn check_couch_addons(&mut self) -> bool {
        if self
            .rt
            .couch
            .addons
            .as_ref()
            .is_some_and(|a| !a.current(self))
        {
            self.rt.couch.addons = None;
            if self
                .rt
                .couch
                .sheet
                .as_ref()
                .is_some_and(|s| s.choices.iter().any(|c| matches!(c.2, Order::Dlc(_))))
            {
                self.rt.couch.sheet = None;
            }
            return false;
        }
        true
    }

    pub(super) fn couch_dlc_action(&mut self, action: Action, cx: &mut Cx) {
        if !self.rt.couch.active || !self.check_couch_addons() {
            return;
        }
        if self.popup != D::None
            && !matches!(action, Action::Open(source) if self.popup == D::Prices(source.index))
        {
            return;
        }
        match action {
            Action::Open(source) => {
                if self.couch_addon_source(source.index) != Some(source)
                    || !self.accepts_extras(source.parent)
                    || self.rt.couch.addons.is_some()
                {
                    return;
                }
                self.popup = D::None;
                let game = &self.games[source.index];
                let catalog = Catalog {
                    parent: source.parent,
                    title: game.title.clone(),
                    ids: self
                        .rt
                        .product_data
                        .get(&source.parent)
                        .map(|p| p.dlc.clone())
                        .unwrap_or_default(),
                    ..Default::default()
                };
                let now = Instant::now();
                let install_dir = self
                    .installed_parent(source.parent)
                    .filter(|(i, _)| *i == source.index)
                    .map(|(_, slot)| game.sources[slot].dir.clone());
                let mut panel = Addons {
                    source,
                    game: BoundGame::new(source.index, game),
                    catalog,
                    install_dir,
                    ticket: 0,
                    cursor: 0,
                    reveal: 0.,
                    focus: 0.,
                    closing: false,
                    changed: now,
                    last: now,
                    task: None,
                };
                panel.request(0, false, self.demo, cx);
                self.rt.couch.addons = Some(panel);
            }
            Action::Store(ticket, id) => {
                let Some(a) = self.rt.couch.addons.as_ref() else {
                    return;
                };
                if !a.closing
                    && a.ticket == ticket
                    && a.catalog.items.get(a.cursor).is_some_and(|r| r.id == id)
                    && self.can_checkout_extra(&a.catalog, id)
                {
                    self.open_link(url(id, Link::Store), cx);
                }
            }
            Action::Verify(ticket, owner) => {
                let Some(a) = self.rt.couch.addons.as_ref() else {
                    return;
                };
                if !a.closing && a.ticket == ticket && a.verifier(self) == Some(owner) {
                    self.verify_extras(a.source.parent, owner, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn prepare_couch_addons(&mut self, w: &mut Window) -> bool {
        self.check_couch_addons();
        let Some(a) = self.rt.couch.addons.as_mut() else {
            return false;
        };
        let animate = self.motion && w.is_window_active() && !self.demo;
        let dt = if animate {
            a.last.elapsed().as_secs_f32() / 0.18
        } else {
            1.
        };
        a.last = Instant::now();
        a.reveal = (a.reveal + if a.closing { -dt } else { dt }).clamp(0., 1.);
        a.focus = if animate {
            ease_out(a.changed.elapsed().as_secs_f32(), 0.16)
        } else {
            1.
        };
        if a.closing && a.reveal == 0. {
            self.rt.couch.addons = None;
            return false;
        }
        if a.reveal < 1. || a.closing || a.focus < 1. || animate && a.catalog.busy.is_some() {
            w.request_animation_frame();
        }
        true
    }

    pub(crate) fn couch_addon_input(&mut self, ticket: u64, press: DlcPress, cx: &mut Cx) {
        if !self.check_couch_addons() || self.popup != D::None || self.rt.couch.sheet.is_some() {
            return;
        }
        let Some(a) = self.rt.couch.addons.as_ref() else {
            return;
        };
        if a.ticket != ticket || a.closing {
            return;
        }
        let cat = &a.catalog;
        let page = cat.page;
        let n = cat.items.len();
        let select = match press {
            DlcPress::Button(Pad::A) => {
                let Some(item) = cat
                    .items
                    .get(a.cursor)
                    .filter(|v| self.can_checkout_extra(cat, v.id))
                else {
                    return;
                };
                let mut sheet =
                    Sheet::new(&item.name, "Проверьте цену и аккаунт на странице Steam.");
                sheet.push(
                    "steam",
                    "Открыть Steam",
                    Order::Dlc(Action::Store(ticket, item.id)),
                );
                sheet.push("back", "Отмена", Order::Dismiss);
                self.rt.couch.sheet = Some(sheet);
                None
            }
            DlcPress::Button(Pad::Y) => {
                let Some(owner) = a.verifier(self) else {
                    return;
                };
                let mut sheet =
                    Sheet::new(&cat.title, "Проверить игру и скачать файлы дополнений?");
                sheet.push(
                    "download",
                    "Проверить файлы",
                    Order::Dlc(Action::Verify(ticket, owner)),
                );
                sheet.push("back", "Отмена", Order::Dismiss);
                self.rt.couch.sheet = Some(sheet);
                None
            }
            DlcPress::Button(Pad::B | Pad::Back) => {
                if self.motion && !self.demo && a.reveal > 0. {
                    let a = self.rt.couch.addons.as_mut().unwrap();
                    a.closing = true;
                    a.advance();
                } else {
                    self.rt.couch.addons = None;
                }
                None
            }
            DlcPress::Button(Pad::LT | Pad::LB | Pad::Left) if page > 0 => {
                Some((page - 1, 0, false))
            }
            DlcPress::Button(Pad::RT | Pad::RB | Pad::Right) if page + 1 < a.pages() => {
                Some((page + 1, 0, false))
            }
            DlcPress::Button(Pad::Up) if a.cursor > 0 => Some((page, a.cursor - 1, false)),
            DlcPress::Button(Pad::Down) if a.cursor + 1 < n => Some((page, a.cursor + 1, false)),
            DlcPress::Button(Pad::X) => Some((if cat.failed { page } else { 0 }, 0, true)),
            DlcPress::Pick(index) if index < n && index != a.cursor => Some((page, index, false)),
            _ => None,
        };
        if let Some((next, index, force)) = select {
            let a = self.rt.couch.addons.as_mut().unwrap();
            if next != page || force {
                a.request(next, force && next == 0, self.demo, cx);
            } else {
                a.cursor = index;
                a.advance();
            }
        }
        cx.notify();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_dlc(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let i = self.index("cyberpunk");
        self.sample_players(i, false, cx);
        self.goto(P::Home);
        self.toggle_couch(cx);
        self.couch_tab(Tab::Library, cx);
        if let Some(pos) = self
            .rt
            .couch
            .rows
            .iter()
            .position(|row| matches!(row, Entry::Game(n, _) if *n == i))
        {
            self.rt.couch.select(pos, false);
        }
        if let Some(source) = self.couch_addon_source(i) {
            self.couch_dlc_action(Action::Open(source), cx);
        }
        if self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.ends_with("dlc-empty"))
        {
            if let Some(a) = &mut self.rt.couch.addons {
                a.catalog.items.clear();
                a.catalog.ids.clear();
            }
        }
    }
}

#[cfg(any(test, feature = "previews"))]
fn sample() -> (Vec<u32>, Vec<Item>) {
    let rows = vec![
        Item {
            id: 2138330,
            name: "Cyberpunk 2077: Phantom Liberty".into(),
            blurb: "Отправляйтесь в Пёсий город, чтобы спасти президента Новых США. В этой шпионской истории Ви предстоит выбрать, кому доверить свою жизнь.".into(),
            art: Some("cyberpunk-shot1"),
            soundtrack: false,
            price: None,
            discount: 0,
        },
        Item {
            id: 1497180,
            name: "Cyberpunk 2077: Original Score".into(),
            blurb: "Музыка Найт-Сити из оригинального саундтрека игры.".into(),
            art: Some("cyberpunk-shot2"),
            soundtrack: true,
            price: Some("169 ₴".into()),
            discount: 30,
        },
    ];
    (rows.iter().map(|i| i.id).collect(), rows)
}
