use super::{Batch, Scope, PAGE_SIZE};
#[cfg(any(test, feature = "previews"))]
use crate::Store;
use crate::{Cx, Launcher, P};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open(usize),
    Page(usize),
    Reload,
    Focus(usize),
    Step(bool),
    Share(super::Export, usize),
    Close,
}

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Idle,
    Loading(Arc<()>),
    Ready(Batch),
    Error(&'static str),
}

#[derive(Default)]
pub(crate) struct Gallery {
    pub(crate) owner: Option<Scope>,
    pending_owner: Option<Scope>,
    pub(crate) state: State,
    pub(crate) page: usize,
    pub(crate) selected: Option<usize>,
    pub(crate) cursor: Option<usize>,
    pub(super) export: Option<Arc<()>>,
    pub(crate) export_status: Option<&'static str>,
    origin: (usize, f32),
}

impl Gallery {
    pub(crate) fn exporting(&self) -> bool {
        self.export.is_some()
    }

    fn cancel_export(&mut self) {
        self.export = None;
        self.export_status = None;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn begin(&mut self, page: usize, selected: Option<usize>) -> Arc<()> {
        self.cancel_export();
        let token = Arc::new(());
        self.pending_owner = self.owner;
        self.state = State::Loading(token.clone());
        self.page = page;
        self.selected = selected;
        self.cursor = None;
        token
    }

    fn pending(&self, token: &Arc<()>) -> bool {
        matches!(&self.state, State::Loading(key) if Arc::ptr_eq(key, token))
    }

    pub(crate) fn finish(&mut self, token: &Arc<()>, result: Result<Batch, &'static str>) -> bool {
        if !self.pending(token) {
            return false;
        }
        // A gallery can be reused by an overlay when the foreground game or
        // connected account changes. Never publish a previous owner's batch.
        if self.pending_owner.take() != self.owner
            || result
                .as_ref()
                .is_ok_and(|batch| batch.rows.iter().any(|shot| Some(shot.scope) != self.owner))
        {
            self.state = State::Idle;
            self.selected = None;
            return false;
        }
        self.state = match result {
            Ok(batch) => {
                self.selected = self
                    .selected
                    .and_then(|n| batch.rows.len().checked_sub(1).map(|last| n.min(last)));
                State::Ready(batch)
            }
            Err(message) => {
                self.selected = None;
                State::Error(message)
            }
        };
        true
    }

    // Both the arrow buttons and keyboard use this boundary check.
    pub(crate) fn neighbor(&self, forward: bool) -> Option<(usize, usize)> {
        let State::Ready(batch) = &self.state else {
            return None;
        };
        let n = self.selected.filter(|n| *n < batch.rows.len())?;
        if forward {
            if n + 1 < batch.rows.len() {
                Some((self.page, n + 1))
            } else {
                batch.more.then_some((self.page + 1, 0))
            }
        } else if n > 0 {
            Some((self.page, n - 1))
        } else {
            Some((self.page.checked_sub(1)?, PAGE_SIZE - 1))
        }
    }
}

impl Launcher {
    pub(crate) fn capture_owner(&self, i: usize) -> Option<Scope> {
        #[cfg(any(test, feature = "previews"))]
        if self.demo {
            let game = self.games.get(i)?;
            if !self.visible(game) {
                return None;
            }
            if game.steam != 0 && self.region.includes(Store::Steam) {
                return Some(super::fixture_scope(self, game.steam));
            }
            return (game.installed()
                && (game.store == Store::Local || self.region.includes(game.store)))
            .then(|| Scope {
                game: super::local::game_key(&game.uid),
                ..super::fixture_scope(self, 0)
            });
        }
        super::game_scope(self, i)
    }

    pub(crate) fn captures_available(&self, i: usize) -> bool {
        self.capture_owner(i).is_some()
    }

    pub(crate) fn captures_valid(&self, i: usize) -> bool {
        self.rt
            .captures
            .owner
            .is_some_and(|owner| self.capture_owner(i) == Some(owner))
    }

    pub(crate) fn capture_zoomed(&self) -> bool {
        self.rt.captures.selected.is_some()
            && matches!(self.page, P::Captures(i) if self.captures_valid(i))
    }

    pub(crate) fn captures_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &gpui::Window,
        cx: &mut Cx,
    ) -> bool {
        let P::Captures(i) = self.page else {
            return false;
        };
        let k = &event.keystroke;
        if k.modifiers.control
            && !k.modifiers.alt
            && !k.modifiers.shift
            && !k.modifiers.platform
            && !self.editing
            && self.captures_valid(i)
        {
            let request = match k.key.as_str() {
                "c" => super::Export::Copy,
                "s" => super::Export::Save,
                _ => return false,
            };
            if let Some(n) = self.rt.captures.selected {
                if !event.is_held {
                    self.captures_action(
                        Action::Share(request, self.rt.captures.page * PAGE_SIZE + n),
                        cx,
                    );
                }
                return true;
            }
        }
        if self.editing
            || k.modifiers.alt
            || k.modifiers.control
            || k.modifiers.platform
            || k.modifiers.shift
            || !self.captures_valid(i)
        {
            return false;
        }
        let key = k.key.as_str();
        let gallery = &self.rt.captures;
        let action = if gallery.selected.is_some() {
            match key {
                "escape" => Action::Close,
                "left" | "right" => Action::Step(key == "right"),
                "f5" => return true,
                _ => return false,
            }
        } else if key == "f5" {
            Action::Reload
        } else {
            let State::Ready(batch) = &gallery.state else {
                return false;
            };
            if batch.rows.is_empty() {
                return false;
            }
            let (columns, top, row) = self.capture_grid_geometry();
            let last = batch.rows.len() - 1;
            let visible = (((self.scroll - top + row * 0.5) / row).floor().max(0.) as usize
                * columns)
                .min(last);
            match key {
                "pageup" if gallery.page > 0 => Action::Page(gallery.page - 1),
                "pagedown" if batch.more => Action::Page(gallery.page + 1),
                "enter" => {
                    if event.is_held {
                        return true;
                    }
                    Action::Focus(gallery.page * PAGE_SIZE + gallery.cursor.unwrap_or(visible))
                }
                "left" | "right" | "up" | "down" | "home" | "end" => {
                    let slot = match (key, gallery.cursor) {
                        ("home", _) => 0,
                        ("end", _) => last,
                        (_, None) => visible,
                        ("left", Some(n)) => n.saturating_sub(1),
                        ("right", Some(n)) => (n + 1).min(last),
                        ("up", Some(n)) => n.checked_sub(columns).unwrap_or(n),
                        (_, Some(n)) if n / columns == last / columns => n,
                        (_, Some(n)) => (n + columns).min(last),
                    };
                    self.rt.captures.cursor = Some(slot);
                    let y = top + row * (slot / columns) as f32;
                    let height = f32::from(window.viewport_size().height) - self.studio.inset[1];
                    let start = if slot < columns { 0. } else { y - 10. };
                    let end = (y + row - height).min(start);
                    self.target = self.target.clamp(end, start).clamp(0., self.limit);
                    cx.notify();
                    return true;
                }
                _ => return false,
            }
        };
        self.captures_action(action, cx);
        true
    }

    pub(crate) fn captures_action(&mut self, action: Action, cx: &mut Cx) {
        let (page, selected) = match (self.page, action) {
            (P::Game(i), Action::Open(j)) if i == j && !self.on_store_product(i) => {
                let Some(owner) = self.capture_owner(i) else {
                    return;
                };
                self.history
                    .retain(|(p, _, _)| !matches!(p, P::Captures(_)));
                self.goto(P::Captures(i));
                self.rt.captures = Gallery {
                    owner: Some(owner),
                    ..Default::default()
                };
                (0, None)
            }
            (P::Captures(i), action) if self.captures_valid(i) => {
                let s = &mut self.rt.captures;
                match action {
                    Action::Share(request, pos) => {
                        self.export_capture(i, pos, request, cx);
                        return;
                    }
                    Action::Close if s.selected.is_some() => {
                        s.cancel_export();
                        s.selected = None;
                        self.scroll = if s.page == s.origin.0 { s.origin.1 } else { 0. };
                        self.target = self.scroll;
                        cx.notify();
                        return;
                    }
                    Action::Focus(position) => {
                        let State::Ready(batch) = &s.state else {
                            return;
                        };
                        let Some(n) = position.checked_sub(s.page * PAGE_SIZE) else {
                            return;
                        };
                        if n >= batch.rows.len() {
                            return;
                        }
                        if s.selected.is_none() {
                            if s.cursor != Some(n) {
                                s.cursor = None;
                            }
                            s.origin = (s.page, self.scroll);
                        }
                        s.cancel_export();
                        s.selected = Some(n);
                        self.scroll = 0.;
                        self.target = 0.;
                        cx.notify();
                        return;
                    }
                    Action::Step(forward) => {
                        let Some((page, n)) = s.neighbor(forward) else {
                            return;
                        };
                        if s.page == page {
                            s.cancel_export();
                            s.selected = Some(n);
                            cx.notify();
                            return;
                        }
                        (page, Some(n))
                    }
                    Action::Page(page) if s.selected.is_none() && s.page.abs_diff(page) == 1 => {
                        if page > s.page && !matches!(&s.state, State::Ready(batch) if batch.more) {
                            return;
                        }
                        (page, None)
                    }
                    Action::Reload
                        if s.selected.is_none() && !matches!(s.state, State::Loading(_)) =>
                    {
                        (
                            if matches!(s.state, State::Error(_)) {
                                s.page
                            } else {
                                0
                            },
                            None,
                        )
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        let Some(owner) = self.rt.captures.owner else {
            return;
        };
        let token = self.rt.captures.begin(page, selected);
        self.scroll = 0.;
        self.target = 0.;
        cx.notify();
        #[cfg(any(test, feature = "previews"))]
        if self.demo {
            let mut batch = super::fixture_batch(owner, page);
            if !owner.includes_steam() {
                batch.rows.truncate(1);
                batch.total = batch.rows.len();
                batch.more = false;
                if matches!(self.page, P::Captures(i) if self.games[i].store == Store::Epic) {
                    if let Some(row) = batch.rows.first_mut() {
                        row.name = "DASH-Epic-20260101-120000-0000000000000000.png".into();
                    }
                }
            }
            self.rt.captures.finish(&token, Ok(batch));
            return;
        }
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(|| super::list(owner, page))
                .unwrap_or(Err("Не удалось прочитать папку со скриншотами."))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |a, cx| {
                let P::Captures(i) = a.page else { return };
                if !a.rt.captures.pending(&token) {
                    return;
                }
                if !a.captures_valid(i) {
                    a.rt.captures.clear();
                    cx.notify();
                } else if a.rt.captures.finish(&token, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_captures(&mut self, scene: &str, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let scene = scene.strip_prefix("compact-").unwrap_or(scene);
        let i = if scene == "captures-epic" {
            let i = self.index("aw2");
            let game = &mut self.games[i];
            game.owned = true;
            game.drive = 'D';
            game.steam = 0;
            i
        } else {
            self.index("cyberpunk")
        };
        self.goto(P::Game(i));
        self.captures_action(Action::Open(i), cx);
        match scene {
            "capture-item" | "captures-epic" => self.captures_action(Action::Focus(0), cx),
            "captures-empty" => self.rt.captures.state = State::Ready(Batch::default()),
            "captures-offline" => self.rt.captures.clear(),
            "captures-loading" => {
                self.rt.captures.begin(0, None);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cmd, A};
    use gpui::{point, px, size, AppContext, Modifiers, TestAppContext};

    #[test]
    fn late_page_and_closed_gallery_cannot_accept_images() {
        let mut gallery = Gallery::default();
        let original = gallery.begin(0, None);
        let newer = gallery.begin(1, Some(0));
        assert!(!gallery.finish(&original, Ok(Batch::default())));
        assert!(gallery.finish(&newer, Err("Ошибка чтения")));
        assert!(matches!(gallery.state, State::Error(_)));
        assert_eq!(gallery.selected, None);
        let pending = gallery.begin(0, Some(1));
        gallery.clear();
        assert!(!gallery.finish(&pending, Ok(Batch::default())));
    }

    #[gpui::test]
    fn captures_keep_library_scroll_and_must_match_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let other = a.index("cs2");
            a.goto(P::Game(i));
            a.scroll = 218.;
            a.captures_action(Action::Open(other), cx);
            assert!(a.page == P::Game(i));
            a.act(A::Ui(Cmd::Captures(Action::Open(i))), cx);
            assert!(a.page == P::Captures(i) && a.captures_valid(i) && !a.captures_valid(other));
            a.captures_action(Action::Page(3), cx);
            assert_eq!(a.rt.captures.page, 0);
            a.captures_action(Action::Focus(usize::MAX), cx);
            assert!(!a.capture_zoomed());
            a.scroll = 125.;
            a.captures_action(Action::Focus(PAGE_SIZE - 1), cx);
            a.captures_action(Action::Step(true), cx);
            assert_eq!(a.rt.captures.page, 1);
            assert_eq!(a.rt.captures.selected, Some(0));
            a.captures_action(Action::Focus(16), cx);
            assert!(a.rt.captures.neighbor(true).is_none());
            a.captures_action(Action::Focus(PAGE_SIZE), cx);
            a.captures_action(Action::Step(false), cx);
            assert_eq!(a.rt.captures.page, 0);
            assert_eq!(a.rt.captures.selected, Some(PAGE_SIZE - 1));
            a.act(A::Back, cx);
            assert!(!a.capture_zoomed() && a.scroll == 125. && a.target == 125.);
            a.captures_action(Action::Focus(0), cx);
            let appid = a.games[i].steam;
            a.rt.hidden_steam.insert(appid);
            assert!(!a.captures_valid(i) && !a.capture_zoomed());
            a.rt.hidden_steam.remove(&appid);
            assert!(a.capture_zoomed());
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            a.captures_action(Action::Step(true), cx);
            assert_eq!(a.rt.captures.selected, Some(0));
            assert!(!a.captures_valid(i) && !a.capture_zoomed());
            assert!(a.body(660., 540., cx).1.is_finite());
            a.act(A::Back, cx);
            assert!(a.page == P::Game(i) && a.scroll == 218. && a.target == 218.);
            assert!(matches!(a.rt.captures.state, State::Idle));
            a.captures_action(Action::Open(i), cx);
            assert!(a.captures_valid(i));
            a.rt.captures.clear();
            a.captures_action(Action::Reload, cx);
            assert!(!a.captures_valid(i) && matches!(a.rt.captures.state, State::Idle));
            assert!(a.body(560., 456., cx).1.is_finite());
            a.act(A::Back, cx);
            assert!(a.page == P::Game(i));
        });
    }

    #[gpui::test]
    fn share_only_opens_the_selected_games_steam_tab_on_request(cx: &mut TestAppContext) {
        use crate::captures::Export;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let id = a.games[i].steam;
            a.goto(P::Game(i));
            a.captures_action(Action::Open(i), cx);
            a.captures_action(Action::Share(Export::Steam, 0), cx);
            a.captures_action(Action::Focus(0), cx);
            a.captures_action(Action::Share(Export::Steam, 1), cx);
            assert!(a.rt.opened.is_empty());
            a.captures_action(Action::Share(Export::Steam, 0), cx);
            assert_eq!(
                a.rt.opened,
                [format!("https://steamcommunity.com/app/{id}/images/")]
            );
            a.captures_action(Action::Step(true), cx);
            a.captures_action(Action::Share(Export::Steam, 0), cx);
            assert_eq!(a.rt.opened.len(), 1);
            a.captures_action(Action::Share(Export::Steam, 1), cx);
            assert_eq!(
                a.rt.opened[1],
                format!("https://steamcommunity.com/app/{id}/screenshots/")
            );
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            a.captures_action(Action::Share(Export::Steam, 1), cx);
            assert_eq!(a.rt.opened.len(), 2);
        });
    }

    #[gpui::test]
    fn dash_photos_follow_the_game_and_profile_without_steam(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let epic = a.index("aw2");
            let local = a.index("hades");
            for (i, store) in [(epic, Store::Epic), (local, Store::Local)] {
                let game = &mut a.games[i];
                game.store = store;
                game.steam = 0;
                game.owned = true;
                game.drive = 'D';
            }
            for (i, other) in [(epic, local), (local, epic)] {
                a.goto(P::Game(i));
                assert!(a.captures_available(i));
                a.captures_action(Action::Open(i), cx);
                assert!(a.captures_valid(i) && !a.captures_valid(other));
                let gallery = &a.rt.captures;
                assert!(!gallery.owner.unwrap().includes_steam());
                let State::Ready(batch) = &gallery.state else {
                    panic!("missing local album")
                };
                assert!(batch.rows[0].is_local());
                a.captures_action(Action::Focus(0), cx);
                assert!(a.capture_zoomed() && a.body(520., 440., cx).1.is_finite());
                a.rt.egs.generation += 1;
                assert!(!a.capture_zoomed() && !a.captures_valid(i));
                a.act(A::Back, cx);
            }
        });
    }

    #[gpui::test]
    fn captures_click_and_keyboard_on_both_layouts(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, std::time::Instant::now());
            a.rt = crate::runtime::Runtime::preview();
            a.motion = false;
            let i = a.index("cyberpunk");
            a.goto(P::Game(i));
            a
        });
        for (width, top) in [(920., false), (1366., true)] {
            app.update(ui, |a, cx| {
                a.rt.prefs.top_nav = top;
                cx.notify();
            });
            ui.simulate_resize(size(px(width), px(720.)));
            ui.run_until_parked();
            let (left, y) = app.read_with(ui, |a, _| {
                let [side, inset] = a.studio.inset;
                let hero = crate::view::banner_height(width - side, 720. - inset);
                (side + a.studio.pad, inset + hero + 80.)
            });
            // The merged store button replaces the service-specific links.
            // This game's achievements link is in the progress header.
            let center = if top { 575. } else { 421. };
            ui.simulate_click(point(px(left + center), px(y)), Modifiers::default());
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| matches!(a.page, P::Captures(_))));
            ui.simulate_click(point(px(left + 84.), px(235.)), Modifiers::default());
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| a.capture_zoomed()
                && a.rt.captures.selected == Some(0)));
            ui.simulate_keystrokes("right");
            assert_eq!(app.read_with(ui, |a, _| a.rt.captures.selected), Some(1));
            ui.simulate_keystrokes("left");
            assert_eq!(app.read_with(ui, |a, _| a.rt.captures.selected), Some(0));
            ui.simulate_keystrokes("escape");
            assert!(app.read_with(ui, |a, _| matches!(a.page, P::Captures(_))
                && !a.capture_zoomed()
                && a.rt.opened.is_empty()));
            ui.simulate_keystrokes("end");
            assert!(app.read_with(ui, |a, _| a.rt.captures.cursor == Some(PAGE_SIZE - 1)));
            ui.simulate_keystrokes("home right enter");
            assert!(app.read_with(ui, |a, _| a.rt.captures.selected == Some(1)
                && matches!(&a.rt.captures.state, State::Ready(b) if b.rows[0].is_local() && !b.rows[1].is_local())));
            ui.simulate_keystrokes("escape pagedown");
            assert!(app.read_with(ui, |a, _| a.rt.captures.page == 1
                && a.rt.captures.cursor.is_none()));
            ui.simulate_keystrokes("f5");
            assert!(app.read_with(ui, |a, _| a.rt.captures.page == 0 && !a.capture_zoomed()));
            ui.simulate_keystrokes("escape");
            assert!(app.read_with(ui, |a, _| matches!(a.page, P::Game(_))));
        }
    }
}
