//! The welcome tile shares the home rail with games. The editor works on
//! an isolated draft. Never persist an intermediate drag or a preview.
use super::*;
use crate::captures;
use serde::{Deserialize, Serialize};
pub(crate) mod photo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Widget {
    Friends,
    Recent,
    Updates,
    Storage,
    Awards,
    Wishlist,
    News,
    Deals,
    Gallery,
}
impl Widget {
    const ALL: [Self; 9] = [
        Self::Friends,
        Self::Recent,
        Self::Updates,
        Self::News,
        Self::Awards,
        Self::Storage,
        Self::Deals,
        Self::Wishlist,
        Self::Gallery,
    ];
    pub fn icon(self) -> &'static str {
        match self {
            Self::Friends => "people",
            Self::Recent => "history",
            Self::Updates => "download",
            Self::News => "calendar",
            Self::Awards => "trophy",
            Self::Storage => "disk",
            Self::Deals => "tag",
            Self::Wishlist => "heart",
            Self::Gallery => "camera",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Friends => "Друзья",
            Self::Recent => "Недавно играли",
            Self::Updates => "Загрузки",
            Self::News => "Новости игр",
            Self::Awards => "Достижения",
            Self::Storage => "Хранилище",
            Self::Deals => "Скидки",
            Self::Wishlist => "Желаемое",
            Self::Gallery => "Галерея",
        }
    }
}
#[derive(Default, Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub(crate) struct Options {
    // Strings allow older builds to skip future widget/theme names.
    widgets: Vec<String>,
    backdrop: String,
}
impl Options {
    fn active(&self) -> Vec<Widget> {
        let mut v = vec![];
        for name in self.widgets.iter().take(64) {
            if let Some(item) = Widget::ALL.into_iter().find(|it| it.icon() == name) {
                if !v.contains(&item) {
                    v.push(item);
                }
            }
        }
        if v.is_empty() {
            v.extend_from_slice(&Widget::ALL[..6]);
        }
        v
    }
}
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) enum Wall {
    #[default]
    Dash,
    Prism,
    Fold,
    Orbit,
    Photo(String),
    Game(String),
    Browse,
}
impl Wall {
    pub fn resource(&self) -> &'static str {
        match self {
            Self::Prism => "walls/prism.jpg",
            Self::Fold => "walls/fold.jpg",
            Self::Orbit => "walls/orbit.jpg",
            _ => "walls/dash.jpg",
        }
    }
    fn parse(options: &Options) -> Self {
        match options.backdrop.as_str() {
            "prism" => Self::Prism,
            "fold" => Self::Fold,
            "orbit" => Self::Orbit,
            s if s.starts_with("game:") => Self::Game(s[5..].to_string()),
            s if s.starts_with("photo:") => Self::Photo(s[6..].to_string()),
            _ => Self::Dash,
        }
    }
    fn key(&self) -> String {
        match self {
            Self::Prism => "prism".into(),
            Self::Fold => "fold".into(),
            Self::Orbit => "orbit".into(),
            Self::Photo(s) => format!("photo:{s}"),
            Self::Game(uid) => format!("game:{uid}"),
            _ => String::new(),
        }
    }
}
pub(crate) struct WallChoice {
    pub title: String,
    pub art: Wall,
}
pub(crate) struct Editor {
    pub items: Vec<Widget>,
    pub count: usize,
    pub at: usize,
    pub walls: Vec<WallChoice>,
    pub wall: usize,
    pub applied: usize,
    pub themes: bool,
    pub ticket: u64,
}
static SEQ: AtomicU64 = AtomicU64::new(1);
fn ticket() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}
impl Editor {
    fn start(
        active: &[Widget],
        at: usize,
        mut walls: Vec<WallChoice>,
        chosen: &Wall,
        themes: bool,
    ) -> Self {
        let mut items = active.to_vec();
        items.extend(Widget::ALL.into_iter().filter(|w| !active.contains(w)));
        let wall = walls
            .iter()
            .position(|v| &v.art == chosen)
            .unwrap_or_else(|| {
                // Editing the widgets must not clear a temporarily hidden game.
                // Do not surface its title or art in the editor.
                walls.push(WallChoice {
                    title: "Фон недоступен".into(),
                    art: chosen.clone(),
                });
                walls.len() - 1
            });
        Self {
            items,
            count: active.len(),
            at: at.min(active.len().saturating_sub(1)),
            walls,
            wall,
            applied: wall,
            themes,
            ticket: ticket(),
        }
    }
    fn toggle(&mut self) {
        if self.at < self.count {
            if self.count == 1 {
                return;
            }
            self.count -= 1;
            let it = self.items.remove(self.at);
            self.items.insert(self.count, it);
        } else {
            let it = self.items.remove(self.at);
            self.items.insert(self.count, it);
            self.at = self.count;
            self.count += 1;
        }
    }
    fn move_item(&mut self, forward: bool) {
        if self.at >= self.count {
            return;
        }
        let to = if forward {
            (self.at + 1).min(self.count - 1)
        } else {
            self.at.saturating_sub(1)
        };
        self.items.swap(self.at, to);
        self.at = to;
    }
    fn options(&self) -> Options {
        Options {
            widgets: self.items[..self.count]
                .iter()
                .map(|it| it.icon().to_owned())
                .collect(),
            backdrop: self.walls[self.applied].art.key(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Hub {
    pub active: Vec<Widget>,
    pub wall: Wall,
    pub editor: Option<Editor>,
    pub at: usize,
    pub expanded: bool,
    pub open: f32,
    ready_rows: usize,
    pub opacity: f32,
    fade: Option<(Instant, f32, bool)>,
    pub focus: [f32; 2],
    pub photo_ticket: Option<std::sync::Arc<()>>,
    pub gallery: Option<captures::Batch>,
    pub wish: Option<crate::wishlist::Entry>,
    pub wish_count: usize,
    pub ticket: u64,
    gallery_owner: Option<captures::Scope>,
    gallery_task: Option<gpui::Task<()>>,
    revision: Option<(u64, u64, u64, u64)>,
    profile: Option<(u64, u64, u64)>,
    requested: bool,
    last: Option<Instant>,
}
impl Hub {
    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub fn backdrop(&self) -> &Wall {
        if let Some(e) = &self.editor {
            let item = &e.walls[if e.themes { e.wall } else { e.applied }].art;
            if *item == Wall::Browse {
                return &e.walls[e.applied].art;
            }
            return item;
        }
        &self.wall
    }
    // Reverse from the last painted blend, even when the stick crosses the
    // shortcut twice before the previous transition has finished.
    fn blend(&mut self, visible: bool, animate: bool, now: Instant) -> bool {
        let target = if visible { 1. } else { 0. };
        if !animate || self.opacity == target {
            self.opacity = target;
            self.fade = None;
            return false;
        }
        let (start, from, _) = self
            .fade
            .filter(|(_, _, goal)| *goal == visible)
            .unwrap_or((now, self.opacity, visible));
        let t = (now.saturating_duration_since(start).as_secs_f32() / 0.235).min(1.);
        if t >= 1. {
            self.opacity = target;
            self.fade = None;
            return false;
        }
        self.fade = Some((start, from, visible));
        self.opacity = from + (target - from) * (t * t * (3. - 2. * t));
        true
    }
    fn advance(&mut self, animate: bool, now: Instant) -> bool {
        let dt = self
            .last
            .replace(now)
            .map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32());
        let target = if self.expanded { 1. } else { 0. };
        let destination = [(self.at % 3) as f32, (self.at / 3) as f32];
        let mut moving = false;
        for (f, to, rate) in [(&mut self.open, target, 17.)].into_iter().chain(
            self.focus
                .iter_mut()
                .zip(destination)
                .map(|(f, to)| (f, to, 25.)),
        ) {
            *f = if animate {
                *f + (to - *f) * (1. - (-dt.min(0.05) * rate).exp())
            } else {
                to
            };
            if (*f - to).abs() < 0.002 {
                *f = to;
            } else {
                moving = true;
            }
        }
        moving
    }
}
impl State {
    pub(crate) fn hub_preview(&self) -> bool {
        self.tab == Tab::Home && matches!(self.focused(), Some(Entry::Shortcut(Tab::Home)))
    }
}
fn step(index: usize, count: usize, cols: usize, key: Pad) -> usize {
    let last = count.saturating_sub(1);
    match key {
        Pad::Left => index.saturating_sub(1),
        Pad::Right => (index + 1).min(last),
        Pad::LT if index < cols => index,
        Pad::RT if index / cols == last / cols => index,
        Pad::Up | Pad::LT => index.saturating_sub(cols),
        Pad::Down | Pad::RT => (index + cols).min(last),
        _ => index,
    }
}
impl Launcher {
    fn hub_owner(&self) -> (u64, u64, u64) {
        (
            self.rt.profile_key,
            self.rt.steam.generation,
            self.rt.egs.generation,
        )
    }
    fn setup_hub(&mut self) {
        let owner = self.hub_owner();
        if self.rt.couch.hub.profile != Some(owner) || self.rt.couch.hub.active.is_empty() {
            self.cancel_hub_edit();
            self.rt.couch.hub = Hub {
                profile: Some(owner),
                active: self.rt.prefs.couch_home.active(),
                wall: Wall::parse(&self.rt.prefs.couch_home),
                ticket: ticket(),
                ..Default::default()
            };
        }
    }
    pub(super) fn prepare_hub(&mut self, w: &mut Window, cx: &mut Cx) {
        let visible = self.rt.couch.hub_preview();
        let now = Instant::now();
        let animate = self.motion && w.is_window_active() && self.rt.couch.tab == Tab::Home;
        if !visible {
            if self.rt.couch.hub.profile.is_some() {
                self.cancel_hub_edit();
                let same = self.rt.couch.hub.profile == Some(self.hub_owner())
                    && !self.rt.loading
                    && (self.demo || self.rt.profile_key == self.rt.selected_profile_key());
                let hub = &mut self.rt.couch.hub;
                hub.expanded = false;
                hub.open = 0.;
                if same && hub.blend(false, animate, now) {
                    w.request_animation_frame();
                } else {
                    *hub = Hub::default();
                }
            }
            return;
        }
        self.setup_hub();
        if self.rt.couch.hub.blend(
            true,
            animate && (self.rt.couch.scroll_from.is_some() || self.rt.couch.hub.fade.is_some()),
            now,
        ) {
            w.request_animation_frame();
        }
        if !self.rt.loading && !self.rt.couch.hub.requested {
            self.rt.couch.hub.requested = true;
            self.update_page(cx);
            self.rt.couch.hub.last = Some(Instant::now());
        }
        let rev = (
            self.rt.session,
            self.rt.revision,
            self.rt.shop_generation,
            self.hub_wish_version(),
        );
        if self.rt.couch.hub.revision != Some(rev) {
            self.cache_hub_wishes();
            self.rt.couch.hub.revision = Some(rev);
        }
        if let Wall::Game(uid) = self.rt.couch.hub.backdrop() {
            if let Some(key) = self
                .games
                .iter()
                .find(|g| {
                    g.uid == *uid && self.public_game(g) && !self.rt.prefs.private.contains(uid)
                })
                .map(|g| g.library_art(art::Kind::Hero))
                .filter(|&key| key != "custom")
            {
                self.remember_art(key, w, cx);
            }
        }
        let hub = &mut self.rt.couch.hub;
        if hub.advance(self.motion && w.is_window_active(), Instant::now()) {
            w.request_animation_frame();
        }
        let size = w.viewport_size();
        hub.ready_rows = Self::ready_hub_rows(size.width.into(), size.height.into(), hub.open);
        if hub.active.contains(&Widget::Gallery) || hub.editing() {
            self.prepare_hub_photos(cx);
        }
    }
    fn prepare_hub_photos(&mut self, cx: &mut Cx) {
        let source = self.hub_recent_game().and_then(|i| self.capture_owner(i));
        let hub = &mut self.rt.couch.hub;
        if hub.gallery_owner == source {
            return;
        }
        hub.gallery = None;
        hub.gallery_owner = source;
        hub.gallery_task = None;
        let Some(owner) = source else { return };
        if self.demo {
            #[cfg(any(test, feature = "previews"))]
            {
                hub.gallery = Some(captures::fixture_batch(owner, 0));
            }
            return;
        }
        let job = cx
            .background_executor()
            .spawn(async move { captures::list(owner, 0) });
        hub.gallery_task = Some(cx.spawn(async move |weak, cx| {
            let batch = job.await.ok();
            let _ = weak.update(cx, |app, cx| {
                if app.accept_hub_gallery(owner, batch) && app.rt.couch.hub_preview() {
                    cx.notify();
                }
            });
        }));
    }
    // A rapid reversal keeps the same hub alive while the wallpaper fades.
    // Bind the reply to its owner instead of discarding it when focus moves.
    fn accept_hub_gallery(
        &mut self,
        owner: captures::Scope,
        batch: Option<captures::Batch>,
    ) -> bool {
        if self.rt.couch.hub.gallery_owner != Some(owner)
            || self.rt.couch.hub.profile != Some(self.hub_owner())
            || self.hub_recent_game().and_then(|i| self.capture_owner(i)) != Some(owner)
        {
            return false;
        }
        self.rt.couch.hub.gallery = batch;
        true
    }
    fn start_hub_edit(&mut self, themes: bool) {
        let mut walls = vec![];
        for (name, art) in [
            ("DASH", Wall::Dash),
            ("Призма", Wall::Prism),
            ("Неон", Wall::Fold),
            ("Орбита", Wall::Orbit),
            ("Свой снимок", Wall::Browse),
        ] {
            walls.push(WallChoice {
                title: name.into(),
                art,
            });
        }
        let hub = &self.rt.couch.hub;
        if let Wall::Photo(_) = &hub.wall {
            walls.push(WallChoice {
                title: "Мой фон".into(),
                art: hub.wall.clone(),
            });
        }
        let mut games = self
            .games
            .iter()
            .filter(|g| {
                self.public_game(g)
                    && g.library_art(art::Kind::Hero) != "custom"
                    && !self.rt.prefs.private.contains(&g.uid)
            })
            .collect::<Vec<_>>();
        games.sort_by_key(|g| std::cmp::Reverse(g.stamp));
        walls.extend(games.into_iter().map(|g| WallChoice {
            title: g.title.to_string(),
            art: Wall::Game(g.uid.clone()),
        }));
        self.rt.couch.hub.editor =
            Some(Editor::start(&hub.active, hub.at, walls, &hub.wall, themes));
    }
    pub(super) fn cancel_hub_edit(&mut self) {
        let hub = &mut self.rt.couch.hub;
        hub.photo_ticket = None;
        if let Some(edit) = hub.editor.take() {
            let Some((owner, ..)) = hub.profile else {
                return;
            };
            for choice in edit.walls {
                if let Wall::Photo(key) = &choice.art {
                    if hub.wall != choice.art {
                        photo::hub_photo_forget(owner, key);
                    }
                }
            }
        }
    }
    pub(crate) fn accept_hub_photo(&mut self, key: String, cx: &mut Cx) {
        let Some(e) = self.rt.couch.hub.editor.as_mut() else {
            return;
        };
        let art = Wall::Photo(key);
        let id = e
            .walls
            .iter()
            .position(|v| v.art == art)
            .unwrap_or_else(|| {
                e.walls.insert(
                    5,
                    WallChoice {
                        title: "Мой снимок".into(),
                        art,
                    },
                );
                5
            });
        e.wall = id;
        e.applied = id;
        e.ticket = ticket();
        cx.notify();
    }
    fn save_hub(&mut self, cx: &mut Cx) {
        let Some(e) = self.rt.couch.hub.editor.as_ref() else {
            return;
        };
        if self.rt.loading
            || !self.demo
                && (self.rt.profile_key == 0
                    || self.rt.profile_key != self.rt.selected_profile_key())
        {
            self.notice("Подождите, пока загрузится профиль.");
            return;
        }
        let options = e.options();
        let previous = std::mem::replace(&mut self.rt.prefs.couch_home, options.clone());
        if !self.try_save_prefs() {
            self.rt.prefs.couch_home = previous;
            return;
        }
        let hub = &mut self.rt.couch.hub;
        hub.active = options.active();
        hub.at = hub.at.min(hub.active.len() - 1);
        hub.wall = Wall::parse(&options);
        hub.ticket = ticket();
        self.update_page(cx);
        self.cancel_hub_edit();
        cx.notify();
    }

    pub(crate) fn hub_click_at(&mut self, position: usize, stamp: u64, cx: &mut Cx) {
        let s = &self.rt.couch;
        if !s.active
            || !s.hub_preview()
            || s.card.is_some()
            || s.sheet.is_some()
            || s.awards.is_some()
            || s.photos.is_some()
            || self.popup != D::None
            || s.hub.profile != Some(self.hub_owner())
        {
            return;
        }
        let hub = &mut self.rt.couch.hub;
        if let Some(e) = &mut hub.editor {
            if e.ticket != stamp {
                return;
            }
            if e.themes && position < e.walls.len() {
                e.wall = position;
            } else if !e.themes && position < e.items.len() {
                e.at = position;
            } else {
                return;
            }
            self.hub_input(Pad::A, cx);
        } else if hub.ticket == stamp && position < hub.active.len() {
            hub.at = position;
            self.open_widget(cx);
        }
        cx.notify();
    }
    fn open_widget(&mut self, cx: &mut Cx) {
        let hub = &self.rt.couch.hub;
        let Some(&item) = hub.active.get(hub.at) else {
            return;
        };
        match item {
            Widget::Friends => self.couch_tab(Tab::Friends, cx),
            Widget::Storage => self.couch_hub_storage(cx),
            Widget::Updates => self.couch_tab(Tab::Downloads, cx),
            Widget::Recent => {
                if let Some(i) = self.hub_recent_game() {
                    if let Some(at) = self
                        .rt
                        .couch
                        .rows
                        .iter()
                        .position(|row| matches!(row,Entry::Game(j,_) if *j==i))
                    {
                        self.rt.couch.select(at, true);
                        self.bind_couch_action();
                        self.open_home_game(i, cx);
                    } else {
                        self.open_couch_product(i, None, cx);
                    }
                } else {
                    self.couch_tab(Tab::Library, cx);
                }
            }
            Widget::Gallery => {
                if let Some((i, scope)) = self
                    .hub_recent_game()
                    .and_then(|i| self.capture_owner(i).map(|s| (i, s)))
                {
                    self.open_couch_photos(i, scope, cx);
                } else {
                    self.couch_tab(Tab::Library, cx);
                }
            }
            Widget::News => {
                if let Some(i) = self.hub_story_game() {
                    self.couch_hub_story(i, cx)
                } else {
                    self.couch_tab(Tab::Library, cx)
                }
            }
            Widget::Awards => {
                if let Some(i) = self.hub_awards_game().filter(|&i| self.has_couch_awards(i)) {
                    self.open_couch_awards(i, cx)
                } else {
                    self.couch_tab(Tab::Library, cx)
                }
            }
            Widget::Wishlist => {
                self.couch_tab(Tab::Store, cx);
                self.open_couch_wishes(cx);
            }
            Widget::Deals => {
                let deal = self
                    .hub_deal()
                    .map(|(store, offer)| (store, offer.id, offer.name.clone()));
                self.rt.couch.filters[Tab::Store as usize] = 0;
                self.couch_tab(Tab::Store, cx);
                if self.rt.couch.filtered() {
                    self.clear_couch_search();
                }
                if let Some((service, id, name)) = deal {
                    let choice = self.rt.couch.shelves.iter().enumerate().find_map(|(r, s)| {
                        s.items
                            .iter()
                            .enumerate()
                            .find(|(_, l)| {
                                l.store() == service && l.offer.id == id && l.offer.name == name
                            })
                            .map(|(c, l)| (r, c, l.clone()))
                    });
                    if let Some((r, c, l)) = choice {
                        self.couch_open_shelf(r, c, &l, cx);
                    }
                }
            }
        }
    }
    pub(super) fn hub_input(&mut self, key: Pad, cx: &mut Cx) -> bool {
        if !self.rt.couch.hub_preview() {
            return false;
        }
        self.setup_hub();
        let hub = &mut self.rt.couch.hub;
        if let Some(e) = &mut hub.editor {
            if hub.photo_ticket.is_some() && !matches!(key, Pad::B | Pad::Back) {
                return true;
            }
            hub.photo_ticket = None;
            e.ticket = ticket();
            match key {
                Pad::B | Pad::Back if e.themes => {
                    e.wall = e.applied;
                    e.themes = false;
                }
                Pad::B | Pad::Back => self.cancel_hub_edit(),
                Pad::X => {
                    e.themes = !e.themes;
                    e.wall = e.applied;
                }
                Pad::A if e.themes && e.walls[e.wall].art == Wall::Browse => {
                    self.pick_hub_photo(cx)
                }
                Pad::A if e.themes => {
                    e.applied = e.wall;
                    e.themes = false;
                }
                Pad::Y | Pad::Start => {
                    if e.themes && e.walls[e.wall].art != Wall::Browse {
                        e.applied = e.wall;
                    }
                    self.save_hub(cx)
                }
                _ if e.themes => e.wall = step(e.wall, e.walls.len(), 4, key),
                Pad::A => e.toggle(),
                Pad::LB | Pad::RB => e.move_item(key == Pad::RB),
                _ => e.at = step(e.at, e.items.len(), 3, key),
            }
        } else if matches!(key, Pad::X | Pad::Y) {
            self.start_hub_edit(key == Pad::Y);
        } else if hub.expanded {
            match key {
                Pad::B | Pad::Back | Pad::Up if key != Pad::Up || hub.at < 3 => {
                    hub.expanded = false;
                    hub.at = 0;
                }
                Pad::A if self.motion && hub.at / 3 >= hub.ready_rows => return true,
                Pad::A => self.open_widget(cx),
                Pad::LB | Pad::RB | Pad::Start => return false,
                _ => hub.at = step(hub.at, hub.active.len(), 3, key),
            }
        } else if matches!(key, Pad::A | Pad::Down | Pad::RT) {
            hub.expanded = true;
            hub.at = 0;
        } else {
            return false;
        }
        cx.notify();
        true
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_hub(&mut self, case: &str, cx: &mut Cx) {
        self.preview_storefront();
        self.preview_downloads(false);
        self.rt.prefs.couch_home.widgets =
            Widget::ALL.iter().map(|w| w.icon().to_owned()).collect();
        if matches!(case, "fold" | "prism" | "orbit") {
            self.rt.prefs.couch_home.backdrop = case.into();
        }
        self.toggle_couch(cx);
        self.rt.couch.select(1, false);
        self.setup_hub();
        let hub = &mut self.rt.couch.hub;
        if case == "grid" {
            hub.expanded = true;
            hub.open = 1.;
            hub.at = 4;
            hub.focus = [1., 1.];
        }
        if case == "edit" || case == "walls" {
            self.start_hub_edit(case == "walls");
        }
        if case == "walls" {
            self.rt.couch.hub.editor.as_mut().unwrap().wall = 1;
        }
        self.rt.couch.keyboard = case == "keys";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::{AppContext, TestAppContext};
    #[::core::prelude::v1::test]
    fn normalize_unknown_and_duplicate_widgets_and_reorder_only_live_tiles() {
        let mut o = Options::default();
        o.widgets = vec![
            "future".into(),
            "people".into(),
            "people".into(),
            "clock-unknown".into(),
            "trophy".into(),
        ];
        assert_eq!(o.active(), [Widget::Friends, Widget::Awards]);
        let mut e = Editor::start(
            &o.active(),
            0,
            vec![WallChoice {
                title: "DASH".into(),
                art: Wall::Dash,
            }],
            &Wall::Dash,
            false,
        );
        e.move_item(true);
        assert_eq!(e.options().active(), [Widget::Awards, Widget::Friends]);
        e.toggle();
        e.at = 0;
        e.toggle();
        assert_eq!(e.count, 1);
        e.at = 8;
        e.toggle();
        assert_eq!(e.options().active(), [Widget::Awards, Widget::Gallery]);
        let parsed: Options =
            serde_json::from_slice(&serde_json::to_vec(&e.options()).unwrap()).unwrap();
        assert_eq!(parsed, e.options());
    }
    #[::core::prelude::v1::test]
    fn animation_reverses_at_presented_position_and_reduced_motion_settles() {
        let mut h = Hub::default();
        let at = Instant::now();
        h.expanded = true;
        h.advance(true, at);
        assert!(h.advance(true, at + Duration::from_millis(32)));
        let pos = h.open;
        assert!(pos > 0. && pos < 1.);
        h.expanded = false;
        h.advance(true, at + Duration::from_millis(48));
        assert!(h.open > 0. && h.open < pos);
        assert!(!h.advance(false, at + Duration::from_millis(49)));
        assert_eq!(h.open, 0.);
    }
    #[::core::prelude::v1::test]
    fn hub_wall_reverses_without_flashing_or_leaving_a_layer_behind() {
        let mut h = Hub::default();
        let start = Instant::now();
        assert!(h.blend(true, true, start));
        let mid = start + Duration::from_millis(115);
        assert!(h.blend(true, true, mid));
        let opacity = h.opacity;
        assert!((0.4..0.6).contains(&opacity));
        assert!(h.blend(false, true, mid));
        assert_eq!(h.opacity, opacity);
        assert!(h.blend(false, true, mid + Duration::from_millis(55)));
        assert!(h.opacity < opacity && h.opacity > 0.);
        assert!(!h.blend(false, true, mid + Duration::from_millis(250)));
        assert_eq!(h.opacity, 0.);
        assert!(!h.blend(true, false, mid));
        assert_eq!(h.opacity, 1.);
    }
    #[::core::prelude::v1::test]
    fn reordering_while_wall_game_unavailable_preserves_selection() {
        let wall = Wall::Game("private-entry".into());
        let mut editor = Editor::start(
            &[Widget::Friends, Widget::Recent],
            0,
            vec![WallChoice {
                title: "DASH".into(),
                art: Wall::Dash,
            }],
            &wall,
            false,
        );
        editor.move_item(true);
        assert_eq!(editor.walls[editor.applied].title, "Фон недоступен");
        assert_eq!(Wall::parse(&editor.options()), wall);
        editor.applied = 0;
        assert_eq!(Wall::parse(&editor.options()), Wall::Dash);
    }

    #[gpui::test]
    fn controller_cannot_activate_a_row_before_its_first_complete_frame(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.motion = true;
            a.rt = runtime::Runtime::preview();
            a.begin_couch(cx);
            a.rt.couch.select(1, false);
            a.setup_hub();
            a.rt.couch.hub.active[3] = Widget::Friends;
            a.rt.couch.hub.ready_rows = 1;
            for k in [Pad::Down, Pad::Down, Pad::A] {
                a.couch_input(k, cx);
            }
            assert!(a.rt.couch.hub_preview());
            assert_eq!(a.rt.couch.hub.at, 3);
            a.rt.couch.hub.ready_rows = 2;
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.tab == Tab::Friends);
        });
    }

    #[gpui::test]
    fn gallery_result_survives_a_rail_reversal_but_never_an_account_change(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.rt = runtime::Runtime::preview();
            a.games[0].owned = true;
            a.games[0].stamp = u64::MAX;
            a.games[0].steam = 123;
            a.begin_couch(cx);
            a.rt.couch.select(1, false);
            a.setup_hub();
            let owner = a.capture_owner(a.hub_recent_game().unwrap()).unwrap();
            a.rt.couch.hub.gallery_owner = Some(owner);
            a.rt.couch.select(0, true);
            assert!(!a.rt.couch.hub_preview());
            assert!(a.accept_hub_gallery(owner, Some(captures::fixture_batch(owner, 0))));
            a.rt.couch.select(1, true);
            a.setup_hub();
            assert!(a.hub_gallery().is_some());
            a.rt.steam.generation += 1;
            assert!(!a.accept_hub_gallery(owner, None));
            a.setup_hub();
            assert!(a.hub_gallery().is_none());
        });
    }

    #[gpui::test]
    fn welcome_tile_opens_down_restores_focus_and_edits_only_on_save(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.rt = runtime::Runtime::preview();
            a.begin_couch(cx);
            a.rt.couch.select(1, false);
            assert!(a.rt.couch.hub_preview());
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.hub.at, 3);
            a.couch_input(Pad::B, cx);
            assert!(!a.rt.couch.hub.expanded);
            let before = a.rt.prefs.couch_home.clone();
            for exit in [Pad::B, Pad::Y] {
                a.couch_input(Pad::X, cx);
                let old = a.rt.couch.hub.editor.as_ref().unwrap().ticket;
                a.couch_input(Pad::RB, cx);
                a.hub_click_at(0, old, cx);
                assert_eq!(a.rt.couch.hub.editor.as_ref().unwrap().count, 6);
                a.couch_input(Pad::X, cx);
                a.couch_input(Pad::Right, cx);
                a.couch_input(Pad::A, cx);
                assert_eq!(before, a.rt.prefs.couch_home);
                a.couch_input(exit, cx);
                assert!(!a.rt.couch.hub.editing());
            }
            assert_eq!(a.rt.prefs.couch_home.backdrop, "prism");
            assert_eq!(a.rt.prefs.couch_home.active()[0], Widget::Recent);
            a.end_couch(cx);
            a.begin_couch(cx);
            a.rt.couch.select(1, false);
            a.setup_hub();
            assert_eq!(a.rt.couch.hub.active[0], Widget::Recent);
        });
    }
}
