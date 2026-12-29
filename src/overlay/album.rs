//! The desktop and the overlay share DASH and Steam file validation and decoding,
//! but never a selected photo, a pending page or a navigation target.
use super::*;
use crate::captures::{
    self,
    gallery::{Gallery, State},
    Batch, Scope,
};
use std::sync::Arc;

mod quick;
pub(super) use quick::QuickShot;

type Frame = Result<image::RgbaImage, &'static str>;

// Keep WinRT and the D3D capture session in their own short-lived MTA.
// Both the gallery and the hotkey use this same window-only capture path.
fn request_frame(
    game: Surface,
    session: Session,
    candidates: Vec<Candidate>,
) -> Result<async_channel::Receiver<Frame>, &'static str> {
    let (send, recv) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("dash-game-frame".into())
        .spawn(move || {
            if send.is_closed() {
                return;
            }
            let frame = if game.matches_game(&session, &candidates) {
                hotkey::frame::capture(game)
            } else {
                Err("Окно игры изменилось.")
            };
            let _ = send.try_send(frame);
        })
        .map_err(|_| "Не удалось запустить съёмку.")?;
    Ok(recv)
}

fn refresh_gallery(app: &mut Launcher, session: &Session, cx: &mut Cx) {
    if let P::Captures(i) = app.page {
        if app.captures_valid(i)
            && !app.capture_zoomed()
            && session.game(app) == Some(i)
            && app.rt.captures.page == 0
        {
            app.captures_action(captures::gallery::Action::Reload, cx);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    Open,
    Take,
    Back,
    Reload,
    Focus(usize),
    Page(bool),
    Step(bool),
}

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum Shot {
    #[default]
    Idle,
    Capturing,
    Saved,
    Failed(&'static str),
}

#[derive(Default)]
pub(super) struct Album {
    pub shot: Shot,
    active_shot: Option<Arc<()>>,
    // Pin permission when the game hands off focus. A sign-in or a different
    // owner must not turn a stale click into an album for another user.
    initial: Option<Scope>,
    pub gallery: Gallery,
    pub version: u64,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
}

fn scope(app: &Launcher, session: &Session) -> Option<Scope> {
    let i = session.game(app)?;
    let g = &app.games[i];
    if !app.demo
        && (cfg!(any(test, feature = "previews"))
            || app.rt.loading
            || app.rt.selected_profile_key() != session.profile
            || !g.sources.iter().any(|s| s.target.store() == session.store))
    {
        return None;
    }
    let owner = app.capture_owner(i)?;
    if session.store != Store::Steam {
        // A shared library entry can have independent Steam/Epic game sessions.
        // Never leak files of the Steam user into another store's overlay.
        if app.demo && g.store != session.store {
            return None;
        }
        return Some(owner.local_only());
    }
    (owner.includes_steam()
        && (app.demo
            || (unambiguous_source(g.steam, &g.sources)
                && app.rt.active_capture_owner(g.steam, &g.uid))))
    .then_some(owner)
}

// A merged catalog row can contain several storefronts. The overlay session
// identifies the game and storefront, so a second Steam app ID is ambiguous.
pub(super) fn unambiguous_source(appid: u32, sources: &[Launch]) -> bool {
    let mut steam = sources.iter().filter_map(|s| match s.target {
        Target::Steam(id) => Some(id),
        _ => None,
    });
    appid != 0 && steam.next() == Some(appid) && steam.all(|id| id == appid)
}

pub(super) fn columns(width: f32) -> usize {
    if width >= 382. {
        3
    } else if width >= 256. {
        2
    } else {
        1
    }
}

pub(super) fn width(w: &Window) -> f32 {
    (f32::from(w.viewport_size().width).min(468.) - 38.).max(1.)
}

impl Album {
    pub fn bound(app: &Launcher, session: &Session) -> Self {
        Self {
            initial: scope(app, session),
            ..Self::default()
        }
    }

    pub fn open(&self) -> bool {
        self.gallery.owner.is_some()
    }

    pub fn action(&self, command: Command) -> Intent {
        Intent::Album(self.version, command)
    }

    fn advance(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    fn reset(&mut self) {
        self.advance();
        self.task = None;
        self.active_shot = None;
        self.shot = Shot::Idle;
        self.gallery.clear();
        self.scroll = UniformListScrollHandle::new();
        self.cursor = 0;
    }

    fn start(&mut self, owner: Scope, page: usize, n: Option<usize>) -> Arc<()> {
        self.advance();
        self.gallery.owner = Some(owner);
        self.scroll = UniformListScrollHandle::new();
        self.cursor = 0;
        self.gallery.begin(page, n)
    }

    fn finish(&mut self, token: &Arc<()>, result: Result<Batch, &'static str>) {
        if self.gallery.finish(token, result) {
            self.task = None;
            self.cursor = self.gallery.selected.unwrap_or_default();
            self.advance();
        }
    }

    fn focus(&mut self, n: usize, zoom: bool, cols: usize) {
        if !matches!(&self.gallery.state, State::Ready(b) if n < b.rows.len()) {
            return;
        }
        self.cursor = n;
        self.gallery.selected = zoom.then_some(n);
        if !zoom {
            self.scroll
                .scroll_to_item(n / cols, ScrollStrategy::Nearest);
        }
        self.advance();
    }
}

impl Panel {
    pub(super) fn album_owner(&self, app: &Launcher) -> Option<Scope> {
        let expected = self.album.initial?;
        if !app.demo && (!self.game.visible() || !clock::attached(app, &self.session, self.game)) {
            return None;
        }
        (scope(app, &self.session) == Some(expected)).then_some(expected)
    }

    pub(super) fn can_view_album(&self, w: &Window, app: &Launcher) -> bool {
        (self.workspace.active || (!self.reading.open && self.chat.dialog.is_none()))
            && (app.demo
                || (w.is_window_active()
                    && w.visibility().is_visible()
                    && self.focus.is_focused(w)
                    && Surface::of(w).is_some_and(Surface::focused)))
            && self.album.open()
            && self.album.gallery.owner == self.album_owner(app)
    }

    pub(super) fn close_album(&mut self, w: &mut Window, cx: &mut App) {
        if self.album.open() {
            self.album.reset();
            captures::clear(w, cx);
        }
    }

    pub(super) fn check_album(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.album.open() && !self.can_view_album(w, self.owner.read(cx)) {
            self.close_album(w, cx);
            self.workspace.close(workspace::Win::Photos);
            cx.notify();
        }
    }

    fn shot_still_current(&self, owner: Scope, ticket: u64, w: &Window, cx: &App) -> bool {
        self.album.shot == Shot::Capturing
            && self.album.version == ticket
            && self.album.gallery.owner == Some(owner)
            && self.can_view_album(w, self.owner.read(cx))
    }

    fn take_photo(&mut self, owner: Scope, w: &mut Window, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if app.demo
            || app.rt.overlay.quick_shot.busy()
            || !self.can_view_album(w, app)
            || self.album.gallery.selected.is_some()
            || matches!(self.album.gallery.state, State::Loading(_) | State::Idle)
            || self.album.shot == Shot::Capturing
        {
            return;
        }
        let game = self.game;
        let session = self.session.clone();
        let candidates = app.rt.overlay.watch.games.clone();
        if !game.matches_game(&session, &candidates) {
            self.album.shot = Shot::Failed("Окно игры изменилось. Откройте оверлей ещё раз.");
            return;
        }
        self.album.advance();
        self.album.shot = Shot::Capturing;
        let ticket = self.album.version;
        let source = session.store;
        let recv = match request_frame(game, session, candidates) {
            Ok(recv) => recv,
            Err(reason) => {
                self.album.shot = Shot::Failed(reason);
                return;
            }
        };
        let permit = Arc::new(());
        let active = Arc::downgrade(&permit);
        self.album.active_shot = Some(permit);
        self.album.task = Some(cx.spawn_in(w, async move |panel, cx| {
            let frame = recv
                .recv()
                .await
                .unwrap_or(Err("Не удалось получить снимок."));
            // Recheck identity after the asynchronous capture, before any file
            // can be written. Navigating away invalidates this exact request.
            let authorized = panel
                .update_in(cx, |p, w, cx| {
                    p.shot_still_current(owner, ticket, w, cx)
                        && p.game
                            .matches_game(&p.session, &p.owner.read(cx).rt.overlay.watch.games)
                })
                .unwrap_or(false);
            if !authorized {
                let _ = panel.update_in(cx, |p, w, cx| {
                    if p.album.version == ticket {
                        p.close_album(w, cx);
                        cx.notify();
                    }
                });
                return;
            }
            let result = match frame {
                Err(reason) => Err(reason),
                Ok(image) => {
                    cx.background_spawn(
                        async move { captures::save_for(owner, source, image, active) },
                    )
                    .await
                }
            };
            let _ = panel.update_in(cx, |p, w, cx| {
                if !p.shot_still_current(owner, ticket, w, cx) {
                    return;
                }
                p.album.task = None;
                p.album.active_shot = None;
                match result {
                    Ok(()) => {
                        p.album.shot = Shot::Saved;
                        p.owner
                            .update(cx, |app, cx| refresh_gallery(app, &p.session, cx));
                        captures::clear(w, cx);
                        p.album_page(owner, 0, None, w, cx);
                    }
                    Err(reason) => {
                        p.album.shot = Shot::Failed(reason);
                        p.album.advance();
                    }
                }
                cx.notify();
            });
        }));
    }

    fn album_page(
        &mut self,
        owner: Scope,
        page: usize,
        selected: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let token = self.album.start(owner, page, selected);
        if !self.can_view_album(w, self.owner.read(cx)) {
            self.close_album(w, cx);
            return;
        }
        #[cfg(any(test, feature = "previews"))]
        if self.owner.read(cx).demo {
            self.album
                .finish(&token, Ok(captures::fixture_batch(owner, page)));
            return;
        }
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(|| captures::list(owner, page))
                .unwrap_or(Err("Не удалось прочитать папку со скриншотами."))
        });
        self.album.task = Some(cx.spawn_in(w, async move |panel, cx| {
            let result = job.await;
            let _ = panel.update_in(cx, |p, w, cx| {
                if !matches!(&p.album.gallery.state, State::Loading(current) if Arc::ptr_eq(current, &token)) {
                    return;
                }
                if p.can_view_album(w, p.owner.read(cx)) && p.album.gallery.owner == Some(owner) {
                    p.album.finish(&token, result);
                } else {
                    p.close_album(w, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn album_command(
        &mut self,
        version: u64,
        command: Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_album(w, cx);
        if version != self.album.version
            || (!self.workspace.active && (self.reading.open || self.chat.dialog.is_some()))
        {
            return;
        }
        let Some(owner) = self.album_owner(self.owner.read(cx)) else {
            return;
        };
        if self.album.shot == Shot::Capturing && !matches!(command, Command::Back) {
            return;
        }
        if !matches!(command, Command::Take) {
            self.album.shot = Shot::Idle;
        }
        let cols = columns(self.window_inner_width(workspace::Win::Photos, w));
        let g = &self.album.gallery;
        match command {
            Command::Open if !self.album.open() => self.album_page(owner, 0, None, w, cx),
            _ if !self.album.open() => return,
            Command::Take if g.selected.is_none() => self.take_photo(owner, w, cx),
            Command::Back if g.selected.is_some() => {
                if matches!(g.state, State::Loading(_)) {
                    self.album.gallery.selected = None;
                    self.album.advance();
                } else {
                    self.album.focus(self.album.cursor, false, cols);
                }
            }
            Command::Back => self.close_album(w, cx),
            Command::Focus(n) => self.album.focus(n, true, cols),
            Command::Step(forward) => {
                let Some((page, n)) = g.neighbor(forward) else {
                    return;
                };
                if page == g.page {
                    self.album.focus(n, true, cols);
                } else {
                    self.album_page(owner, page, Some(n), w, cx);
                }
            }
            Command::Page(forward) if g.selected.is_none() => {
                let State::Ready(batch) = &g.state else {
                    return;
                };
                let page = if forward && batch.more {
                    g.page + 1
                } else if !forward && g.page > 0 {
                    g.page - 1
                } else {
                    return;
                };
                self.album_page(owner, page, None, w, cx);
            }
            Command::Reload if g.selected.is_none() && !matches!(g.state, State::Loading(_)) => {
                captures::clear(w, cx);
                self.album_page(owner, 0, None, w, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn album_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_album(w, cx);
        let key = &event.keystroke;
        if !self.album.open() || key.modifiers != Modifiers::default() {
            return;
        }
        if self.album.shot == Shot::Capturing && key.key != "escape" {
            return;
        }
        let selected = self.album.gallery.selected.is_some();
        let command = match key.key.as_str() {
            "escape" => Command::Back,
            "left" | "right" if selected => Command::Step(key.key == "right"),
            _ if selected => return,
            "pageup" | "pagedown" => Command::Page(key.key == "pagedown"),
            "f8" => Command::Take,
            "r" => Command::Reload,
            "enter" => Command::Focus(self.album.cursor),
            _ => {
                let State::Ready(batch) = &self.album.gallery.state else {
                    return;
                };
                let Some(last) = batch.rows.len().checked_sub(1) else {
                    return;
                };
                let n = self.album.cursor;
                let cols = columns(self.window_inner_width(workspace::Win::Photos, w));
                let next = match key.key.as_str() {
                    "left" => n.saturating_sub(1),
                    "right" => n + 1,
                    "up" => n.saturating_sub(cols),
                    "down" => n + cols,
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                self.album.focus(next.min(last), false, cols);
                cx.notify();
                return;
            }
        };
        if !event.is_held {
            self.album_command(self.album.version, command, w, cx);
        }
    }
}

#[cfg(feature = "previews")]
pub(super) fn scene(app: &Launcher) -> bool {
    matches!(
        app.snapshot.as_deref(),
        Some(
            "overlay-captures"
                | "overlay-capture-item"
                | "overlay-captures-empty"
                | "overlay-captures-saved"
                | "overlay-captures-error"
                | "overlay-captures-busy"
        )
    )
}

#[cfg(feature = "previews")]
pub(super) fn preview(app: &Launcher, session: &Session) -> Album {
    let mut album = Album::bound(app, session);
    if app.demo && scene(app) {
        if let Some(owner) = album.initial {
            let selected = (app.snapshot.as_deref() == Some("overlay-capture-item")).then_some(1);
            let token = album.start(owner, 0, selected);
            let batch = if app.snapshot.as_deref() == Some("overlay-captures-empty") {
                Batch::default()
            } else {
                captures::fixture_batch(owner, 0)
            };
            album.finish(&token, Ok(batch));
            album.shot = match app.snapshot.as_deref() {
                Some("overlay-captures-saved") => Shot::Saved,
                Some("overlay-captures-error") => {
                    Shot::Failed("Игра вернула пустой кадр. Попробуйте оконный режим.")
                }
                Some("overlay-captures-busy") => Shot::Capturing,
                _ => Shot::Idle,
            };
        }
    }
    album
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[test]
    fn a_merged_game_must_have_one_unambiguous_steam_id() {
        let launch = |target| Launch {
            target,
            dir: Default::default(),
            bytes: 0,
        };
        let a = launch(Target::Steam(42));
        let b = launch(Target::Steam(43));
        let epic = launch(Target::Epic("demo".into()));
        assert!(unambiguous_source(42, &[epic.clone(), a.clone()]));
        assert!(!unambiguous_source(42, &[epic]));
        assert!(!unambiguous_source(42, &[a, b]));
        assert!(!unambiguous_source(0, &[launch(Target::Steam(0))]));
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<Launcher>, Session) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.read_with(cx, |app, _| {
            let i = app.index("cyberpunk");
            Session {
                profile: app.rt.profile_key,
                uid: app.games[i].uid.clone(),
                store: Store::Steam,
            }
        });
        (owner, session)
    }

    #[gpui::test]
    fn keyboard_crosses_pages_and_escape_restores_the_original_tab(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.simulate_keystrokes("tab tab f4 end enter right");
        panel.read_with(ui, |p, _| {
            assert!(p.tab == Tab::Notes);
            assert_eq!(p.album.gallery.page, 1);
            assert_eq!(p.album.gallery.selected, Some(0));
            assert!(p.album.task.is_none());
            assert!(matches!(&p.album.gallery.state, State::Ready(b) if b.total == 17 && b.rows.len() == 5));
        });
        ui.simulate_keystrokes("left escape");
        panel.read_with(ui, |p, _| {
            assert_eq!(p.album.gallery.page, 0);
            assert_eq!(p.album.cursor, captures::PAGE_SIZE - 1);
            assert_eq!(p.album.gallery.selected, None);
        });
        ui.simulate_keystrokes("pagedown end enter right");
        panel.read_with(ui, |p, _| assert_eq!(p.album.gallery.selected, Some(4)));
        ui.simulate_keystrokes("escape escape");
        panel.read_with(ui, |p, _| {
            assert!(p.tab == Tab::Notes && !p.album.open());
            assert!(p.notes.editor.text.is_empty());
            assert!(matches!(p.album.gallery.state, State::Idle));
        });
        owner.read_with(ui, |app, _| {
            assert!(app.page == P::Home);
            assert!(app.rt.captures.owner.is_none());
        });
    }

    #[gpui::test]
    fn compact_grid_handles_clicks_and_scales_keyboard_rows(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(400.), px(420.)));
        ui.simulate_keystrokes("f4 down");
        panel.read_with(ui, |p, _| assert_eq!(p.album.cursor, 2));
        ui.simulate_click(point(px(270.), px(151.)), Modifiers::default());
        panel.read_with(ui, |p, _| assert_eq!(p.album.gallery.selected, Some(1)));
        ui.simulate_keystrokes("escape tab");
        panel.read_with(ui, |p, _| assert!(!p.album.open() && p.tab == Tab::Awards));
    }

    #[gpui::test]
    fn owner_generation_visibility_and_game_changes_unload_the_album(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        let handle = cx.add_window(|w, cx| {
            Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
        });
        handle
            .update(cx, |p, w, cx| {
                let i = owner.read(cx).index("cyberpunk");
                let id = owner.read(cx).games[i].steam;
                let steam = p.album.initial.unwrap();
                let mut other = session.clone();
                other.store = Store::Epic;
                assert!(scope(owner.read(cx), &other).is_none());
                let original = p.album.version;
                p.album_command(original, Command::Open, w, cx);
                p.album_command(original, Command::Focus(1), w, cx);
                assert!(p.album.open() && p.album.gallery.selected.is_none());
                owner.update(cx, |app, _| app.games[i].steam = id + 1);
                p.check_album(w, cx);
                assert!(!p.album.open());
                p.album_command(p.album.version, Command::Open, w, cx);
                assert!(!p.album.open());
                owner.update(cx, |app, _| app.games[i].steam = id);
                p.album_command(p.album.version, Command::Open, w, cx);
                p.album_command(p.album.version, Command::Focus(1), w, cx);
                assert_eq!(p.album.gallery.selected, Some(1));
                owner.update(cx, |app, _| {
                    app.rt.steam.generation = app.rt.steam.generation.wrapping_add(1)
                });
                p.check_album(w, cx);
                assert!(!p.album.open() && matches!(p.album.gallery.state, State::Idle));
                assert_ne!(scope(owner.read(cx), &session), Some(steam));
                owner.update(cx, |app, _| {
                    app.rt.prefs.hidden.insert(session.uid.clone());
                });
                assert!(scope(owner.read(cx), &session).is_none());
                owner.update(cx, |app, _| {
                    app.rt.prefs.hidden.clear();
                    app.rt.profile_key = app.rt.profile_key.wrapping_add(1);
                });
                assert!(scope(owner.read(cx), &session).is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn album_capture_intents_require_the_original_panel_and_never_run_in_a_demo(
        cx: &mut TestAppContext,
    ) {
        let (owner, session) = setup(cx);
        owner.update(cx, |app, cx| {
            assert!(!app.foreground_dash_game());
            assert!(!app.request_game_overlay());
            assert!(!app.capture_game_frame(cx));
            assert!(!app.capture_bound_frame(&std::sync::Weak::new(), cx));
        });
        let win = cx.add_window(|w, cx| {
            Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
        });
        win.update(cx, |p, w, cx| {
            let binding = p.album.initial.unwrap();
            assert!(!p.capture_game_frame(w, cx));
            p.album_command(p.album.version, Command::Open, w, cx);
            let ticket = p.album.version;
            p.album_command(ticket, Command::Take, w, cx);
            assert!(p.album.task.is_none() && p.album.shot == Shot::Idle);
            p.album.shot = Shot::Capturing;
            assert!(p.shot_still_current(binding, ticket, w, cx));
            for cmd in [
                Command::Take,
                Command::Focus(1),
                Command::Page(true),
                Command::Reload,
            ] {
                p.album_command(ticket, cmd, w, cx);
                assert!(p.shot_still_current(binding, ticket, w, cx));
            }
            p.album_command(ticket, Command::Back, w, cx);
            assert!(!p.shot_still_current(binding, ticket, w, cx));
            p.album_command(p.album.version, Command::Open, w, cx);
            p.album.shot = Shot::Capturing;
            assert!(!p.shot_still_current(binding, ticket, w, cx));
            let newer = p.album.version;
            owner.update(cx, |app, _| app.rt.egs.generation += 1);
            assert!(!p.shot_still_current(binding, newer, w, cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn late_or_wrong_game_batch_is_discarded_and_scenes_use_fixtures(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        owner.update(cx, |app, _| {
            let mut album = Album::bound(app, &session);
            let steam = album.initial.unwrap();
            let wrong = captures::fixture_scope(app, 42);
            let stale = album.start(steam, 0, None);
            album.reset();
            let current = album.start(steam, 1, None);
            album.finish(&stale, Ok(captures::fixture_batch(steam, 0)));
            assert!(matches!(album.gallery.state, State::Loading(_)));
            album.finish(&current, Ok(captures::fixture_batch(wrong, 1)));
            assert!(matches!(album.gallery.state, State::Idle));
            for (scene, zoom, total) in [
                ("overlay-captures", None, 17),
                ("overlay-capture-item", Some(1), 17),
                ("overlay-captures-empty", None, 0),
            ] {
                app.snapshot = Some(scene.into());
                let album = preview(app, &session);
                assert!(album.open() && album.task.is_none());
                assert_eq!(album.gallery.selected, zoom);
                assert!(matches!(&album.gallery.state, State::Ready(b) if b.total == total));
            }
        });
    }
}
