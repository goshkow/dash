//! Bind controller actions to an observed game window, never a game title or
//! launcher PID. No process suspension or synthetic keypresses.
use super::*;
mod handoff;

struct Tracked {
    session: Session,
    window: Surface,
    stamp: u64,
    exit_requested: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Windows {
    main: Option<Surface>,
    tracked: Vec<Tracked>,
    serial: u64,
    returning: Option<(u64, String)>,
    handoff: Option<gpui::Task<()>>,
    #[cfg(test)]
    simulated: Option<(String, u64)>,
}

impl Windows {
    // WM_CLOSE can be ignored or open a save dialog. Never infer completion
    // from PostMessageW. Explain a still-open game once if the user returns.
    pub(super) fn record_exit_request(&mut self, session: &Session, game: Surface, now: Instant) {
        if let Some(target) = self.tracked.iter_mut().find(|t| t.session == *session && t.window == game) {
            target.exit_requested = Some(now);
        }
    }

    pub(super) fn take_exit_request(&mut self, session: &Session, game: Surface, now: Instant) -> bool {
        self.tracked.iter_mut()
            .find(|t| t.session == *session && t.window == game)
            .and_then(|t| t.exit_requested.take())
            .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(30))
    }

    fn pending_return(&self, source: Surface, game: Surface, stamp: u64) -> bool {
        self.main == Some(source)
            && self.tracked.iter().any(|t| t.stamp == stamp && t.window == game)
    }

    fn observe(&mut self, session: &Session, game: Surface) {
        if let Some(idx) = self
            .tracked
            .iter()
            .position(|t| t.session == *session && t.window == game)
        {
            // Last foreground, independent of the stamp guarding confirmations.
            if idx + 1 < self.tracked.len() {
                self.tracked[idx..].rotate_left(1);
            }
            return;
        }
        self.tracked.retain(|t| t.session.uid != session.uid);
        self.serial = self.serial.wrapping_add(1);
        self.tracked.push(Tracked {
            session: session.clone(),
            window: game,
            stamp: self.serial,
            exit_requested: None,
        });
    }
}

impl Launcher {
    pub(crate) fn bind_launcher_surface(&mut self, w: &Window) {
        self.rt.overlay.switching.main = Surface::of(w);
    }

    pub(crate) fn clear_couch_return(&mut self) {
        self.rt.overlay.switching.handoff = None;
        self.rt.overlay.switching.returning = None;
    }

    pub(super) fn track_game_surface(&mut self, active: &hotkey::Bound) {
        self.observe_game(&active.session, active.game);
    }

    fn observe_game(&mut self, session: &Session, game: Surface) {
        if session.running_game(self).is_none() || !game.visible_foreground() {
            return;
        }
        self.rt.overlay.switching.observe(session, game);
    }

    // Only re-activate the console when the foreground game has gone away.
    // Leaving for a chat/editor/other app remains the user's choice.
    pub(super) fn reconcile_game_windows(&mut self, games: &[Candidate], cx: &mut Cx) {
        // With the overlay disabled, keep only the game switcher available.
        // No shortcuts or screenshot keys are registered in this mode.
        if self.rt.prefs.disable_overlay {
            if let Some((game, session)) = Surface::current_game(games) {
                self.observe_game(session, game);
            }
        }
        let state = &mut self.rt.overlay.switching;
        state.tracked.retain(|t| {
            t.session.profile == self.rt.profile_key
                && games.iter().any(|g| g.session == t.session)
                && t.window.valid()
        });
        let Some((profile, uid)) = &state.returning else {
            return;
        };
        if *profile != self.rt.profile_key {
            state.returning = None;
            return;
        }
        if self.rt.playing.contains(uid) || state.tracked.iter().any(|t| &t.session.uid == uid) {
            return;
        }
        state.returning = None;
        if self.rt.couch.active && !self.rt.background_games.closing() {
            if let Some(window) = state.main {
                window.restore_dash_after_game();
            }
            cx.notify();
        }
    }

    pub(crate) fn launcher_foreground(&self) -> bool {
        self.rt
            .overlay
            .switching
            .main
            .is_some_and(Surface::visible_foreground)
    }

    pub(crate) fn game_focus_stamp(&self) -> Option<u64> {
        if self.rt.loading {
            return None;
        }
        self.rt
            .overlay
            .switching
            .tracked
            .iter()
            .rev()
            .find(|t| t.session.profile == self.rt.profile_key && t.window.visible_foreground())
            .map(|t| t.stamp)
    }

    pub(crate) fn last_focused_game(&self) -> Option<(u64, String)> {
        #[cfg(test)]
        if let Some((uid, stamp)) = &self.rt.overlay.switching.simulated {
            return self
                .games
                .iter()
                .any(|g| g.uid == *uid && self.public_game(g) && self.is_playing(g))
                .then(|| (*stamp, uid.clone()));
        }
        self.rt
            .overlay
            .switching
            .tracked
            .iter()
            .rev()
            .find_map(|t| {
                let g = self.games.get(t.session.running_game(self)?)?;
                self.public_game(g).then(|| (t.stamp, g.uid.clone()))
            })
    }

    pub(super) fn foreground_tracked_game(&self) -> Option<(&Session, Surface)> {
        self.rt
            .overlay
            .switching
            .tracked
            .iter()
            .find(|t| t.session.profile == self.rt.profile_key && t.window.visible_foreground())
            .map(|t| (&t.session, t.window))
    }

    fn cached_game(&self, i: usize) -> Option<&Tracked> {
        let tracked = self
            .rt
            .overlay
            .switching
            .tracked
            .iter()
            .find(|t| t.session.uid == self.games.get(i).map_or("", |g| g.uid.as_str()))?;
        (tracked.session.profile == self.rt.profile_key && self.is_playing(&self.games[i]))
            .then_some(tracked)
    }

    fn tracked_game(&self, i: usize) -> Option<&Tracked> {
        let tracked = self.cached_game(i)?;
        tracked
            .window
            .verified_window(&tracked.session, &self.window_candidates())
            .then_some(tracked)
    }

    pub(crate) fn running_game_stamp(&self, i: usize) -> Option<u64> {
        #[cfg(test)]
        if let Some((uid, stamp)) = &self.rt.overlay.switching.simulated {
            return (self.games.get(i)?.uid == *uid).then_some(*stamp);
        }
        self.cached_game(i).map(|t| t.stamp)
    }

    #[cfg(test)]
    pub(crate) fn set_test_running_game_stamp(&mut self, i: usize, stamp: Option<u64>) {
        self.rt.overlay.switching.simulated = stamp.map(|stamp| (self.games[i].uid.clone(), stamp));
    }

    pub(crate) fn resume_running_game(&mut self, i: usize, cx: &mut Cx) -> bool {
        if let Some(tracked) = self.tracked_game(i) {
            if self
                .rt
                .overlay
                .switching
                .main
                .is_some_and(|source| Self::focus_game(tracked, source, cx))
            {
                return true;
            }
        }
        self.notice("Не удалось найти окно игры. Переключитесь в игру и повторите попытку.");
        cx.notify();
        false
    }

    fn focus_game(tracked: &Tracked, source: Surface, cx: &mut Cx) -> bool {
        let game = tracked.window;
        if game.visible() {
            return game.activate_from(source);
        }
        if !game.show_game_inactive(source) {
            return false;
        }
        let stamp = tracked.stamp;
        let session = tracked.session.clone();
        cx.spawn(async move |owner, cx| {
            // A minimized foreign window restores on its own UI thread.
            // Never activate it from a later foreground app or a new launch.
            let started = Instant::now();
            while started.elapsed() < Duration::from_millis(500) {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                if !source.visible_foreground() || !game.valid() {
                    return;
                }
                if game.visible() && started.elapsed() < Duration::from_millis(500) {
                    let _ = owner.update(cx, |app, cx| {
                        if !app.rt.overlay.switching.pending_return(source, game, stamp)
                            || session.running_game(app).is_none()
                            || !game.matches_game(&session, &app.window_candidates())
                        {
                            return;
                        }
                        if !game.activate_from(source) && source.visible_foreground() {
                            app.notice("Windows не передала фокус игре.");
                            cx.notify();
                        }
                    });
                    return;
                }
            }
            let _ = owner.update(cx, |app, cx| {
                if source.visible_foreground() && !game.visible()
                    && app.rt.overlay.switching.pending_return(source, game, stamp)
                    && session.running_game(app).is_some()
                {
                    app.notice("Игра не восстановила окно. Переключитесь в неё вручную.");
                    cx.notify();
                }
            });
        }).detach();
        true
    }

    pub(crate) fn close_running_game(&mut self, i: usize, cx: &mut Cx) -> bool {
        if let Some(tracked) = self.tracked_game(i) {
            if let Some(source) = self
                .rt
                .overlay
                .switching
                .main
                .filter(|w| w.visible_foreground())
            {
                if tracked.window.close_game_from(source) {
                    // A save/discard confirmation belongs to the game.
                    let session = tracked.session.clone();
                    let game = tracked.window;
                    Self::focus_game(tracked, source, cx);
                    self.rt.overlay.switching.record_exit_request(&session, game, Instant::now());
                    return true;
                }
                self.notice("Не удалось отправить запрос на выход. Выйдите через меню игры.");
                cx.notify();
                return false;
            }
        }
        self.notice("Окно игры изменилось. DASH не стал закрывать игру.");
        cx.notify();
        false
    }

    fn foreground_console(&mut self, from: Surface, cx: &mut Cx) -> bool {
        if self.rt.login.active() || self.needs_welcome() || self.changing_profile() {
            return false;
        }
        let Some(main) = self.rt.overlay.switching.main else {
            return false;
        };
        if !main.activate_from(from) {
            return false;
        }
        // A Guide return is explicit even on controllers which do not
        // update the system's keyboard/mouse input timestamp.
        self.rt.overlay.switching.handoff = None;
        if let Some(uid) = self.couch_splash_uid().map(str::to_owned) {
            self.end_couch_splash(&uid);
        }
        self.rt.background_games.cancel_close();
        if !self.rt.couch.active && !self.resume_couch_page(cx) {
            self.toggle_couch(cx);
        }
        self.close_quick_panel();
        cx.notify();
        true
    }

    pub(crate) fn return_from_current_game(&mut self, cx: &mut Cx) {
        let Some((session, game)) = self.foreground_tracked_game() else {
            return;
        };
        if session.running_game(self).is_some()
            && game.matches_game(session, &self.window_candidates())
        {
            self.foreground_console(game, cx);
        }
    }
}

// A sample belongs to the exact foreground panel and game instance that requested it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PadTarget {
    source: Surface,
    game: Surface,
    instance: Instant,
    controls: crate::controls::Settings,
}

impl PadTarget {
    fn bound(app: &Launcher, session: &Session, game: Surface, source: Surface) -> Option<Self> {
        if app.rt.prefs.disable_overlay || !clock::attached(app, session, game) {
            return None;
        }
        Some(Self {
            source,
            game,
            instance: clock::instance(app, session)?,
            controls: app.rt.prefs.controls,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PadAction {
    Guide(gamepad::Guide),
    Button(gamepad::Button),
}

impl PadAction {
    fn fresh(
        elapsed: Duration,
        guide: Option<gamepad::Guide>,
        buttons: &[gamepad::Button],
    ) -> Option<Self> {
        // Drop late edges, but keep the same session's connection state. Re-scanning
        // every empty XInput slot on the next tick could stall a native PS pad again.
        if elapsed >= Duration::from_millis(250) {
            return None;
        }
        match (guide, buttons) {
            (Some(guide), _) => Some(Self::Guide(guide)),
            (None, [button]) => Some(Self::Button(*button)),
            _ => None,
        }
    }
}

impl Panel {
    pub(super) fn valid_close_target(&self, cx: &App) -> bool {
        let app = self.owner.read(cx);
        self.session.game(app).is_some()
            && clock::attached(app, &self.session, self.game)
            && self.game.matches_game(&self.session, &app.overlay_games())
    }

    pub(super) fn return_after_close(&self, w: &Window, cx: &mut Context<Self>) {
        let Some(panel) = Surface::of(w) else { return };
        // Give the game its save prompt. The launcher observes the actual exit.
        if self.game.valid() {
            self.game.activate_from(panel);
        } else if self.owner.read(cx).rt.couch.active {
            self.owner.update(cx, |app, cx| {
                if !app.rt.background_games.closing() {
                    app.foreground_console(panel, cx);
                }
            });
        }
    }

    fn pad_target(&self, w: &Window, cx: &App) -> Option<PadTarget> {
        if !w.is_window_active()
            || !self.focus.is_focused(w)
            || self.workspace.closing_overlay.is_some()
        {
            return None;
        }
        let source = Surface::of(w).filter(|s| s.visible_foreground())?;
        PadTarget::bound(self.owner.read(cx), &self.session, self.game, source)
    }

    pub(super) fn watch_panel_pad(w: &mut Window, cx: &mut Context<Self>) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let weak = cx.weak_entity();
        w.spawn(cx, async move |cx| {
            let mut saved: Option<(PadTarget, gamepad::Poller)> = None;
            loop {
                let Ok(Some(target)) = cx.update(|window, cx| {
                    weak.update(cx, |panel, cx| {
                        let target = panel.pad_target(window, cx);
                        if target.is_none() {
                            panel.pad_pointer(None, cx);
                        }
                        target
                    })
                    .ok()
                }) else {
                    break;
                };
                let Some(target) = target else {
                    saved = None;
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    continue;
                };
                // Await the only poll in flight. Never queue another read behind a slow
                // driver. After focus loss, a fresh Poller baselines all held buttons.
                let mut input = saved
                    .take()
                    .filter(|(previous, _)| *previous == target)
                    .map(|(_, input)| input)
                    .unwrap_or_default();
                let started = Instant::now();
                let (mut input, buttons) = cx
                    .background_executor()
                    .spawn(async move {
                        target.controls.configure(&mut input);
                        let buttons = input.poll_context(true, true);
                        (input, buttons)
                    })
                    .await;
                let Ok(Some(accepted)) = cx.update(|window, cx| {
                    weak.update(cx, |panel, cx| {
                        if panel.pad_target(window, cx) != Some(target) {
                            return false;
                        }
                        if !input.connected() {
                            panel.pad_pointer(None, cx);
                            return true;
                        }
                        panel.pad.sony = input.playstation();
                        let Some(action) =
                            PadAction::fresh(started.elapsed(), input.take_guide(), &buttons)
                        else {
                            return true;
                        };
                        if !panel.game.visible() {
                            return false;
                        }
                        match action {
                            // pad_button already verifies the live session for normal input.
                            PadAction::Button(button) => {
                                return panel.pad_button(button, window, cx);
                            }
                            PadAction::Guide(_)
                                if panel.session.game(panel.owner.read(cx)).is_none() =>
                            {
                                return false;
                            }
                            PadAction::Guide(gamepad::Guide::Long) => {
                                if panel
                                    .owner
                                    .update(cx, |app, cx| app.foreground_console(target.source, cx))
                                {
                                    panel.save_workspace(cx);
                                    panel.close_album(window, cx);
                                    window.remove_window();
                                }
                            }
                            PadAction::Guide(gamepad::Guide::Short) => {
                                panel.activate(&Intent::Resume, window, cx)
                            }
                        }
                        true
                    })
                    .ok()
                }) else {
                    break;
                };
                let wait = if accepted && input.connected() {
                    16
                } else {
                    100
                };
                if accepted {
                    saved = Some((target, input));
                }
                cx.background_executor()
                    .timer(Duration::from_millis(wait))
                    .await;
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clock, Duration, Instant, Launcher, PadAction, PadTarget, Session, Store, Surface, Windows,
    };
    use crate::gamepad::{Button, Guide};
    use gpui::AppContext;

    #[test]
    fn panel_ignores_idle_ambiguous_and_delayed_edges_including_guide() {
        let frame = Duration::from_millis(16);
        let late = Duration::from_millis(250);
        assert_eq!(PadAction::fresh(frame, None, &[]), None);
        assert_eq!(PadAction::fresh(frame, None, &[Button::A, Button::B]), None);
        assert_eq!(
            PadAction::fresh(frame, None, &[Button::A]),
            Some(PadAction::Button(Button::A))
        );
        assert_eq!(PadAction::fresh(late, None, &[Button::A]), None);
        for guide in [Guide::Short, Guide::Long] {
            assert_eq!(
                PadAction::fresh(frame, Some(guide), &[Button::Back]),
                Some(PadAction::Guide(guide))
            );
            assert_eq!(PadAction::fresh(late, Some(guide), &[]), None);
        }
    }

    #[gpui::test]
    fn panel_poll_cannot_cross_profile_or_game_session(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, _| {
            let session = Session {
                profile: app.rt.profile_key,
                uid: "game A".into(),
                store: Store::Steam,
            };
            let window = Surface::PREVIEW;
            let current = |app: &Launcher| PadTarget::bound(app, &session, window, window);
            app.rt.prefs.disable_overlay = false;
            assert!(current(app).is_none());
            clock::attach(app, &session, window);
            let original = current(app).unwrap();
            assert!(current(app) == Some(original));
            app.rt.profile_key = session.profile.wrapping_add(1);
            assert!(current(app).is_none());
            app.rt.profile_key = session.profile;
            app.rt.prefs.disable_overlay = true;
            assert!(current(app).is_none());
            app.rt.prefs.disable_overlay = false;
            app.rt.overlay.times.clear();
            assert!(current(app).is_none());
        });
    }

    #[test]
    fn exit_feedback_is_once_per_window_and_does_not_follow_the_next_launch() {
        let mut state = Windows::default();
        let session = Session { profile: 7, uid: "game".into(), store: Store::Steam };
        let other = Session { profile: 8, ..session.clone() };
        let game = Surface::PREVIEW;
        let now = Instant::now();
        state.observe(&session, game);
        state.record_exit_request(&session, game, now);
        assert!(!state.take_exit_request(&other, game, now));
        assert!(state.take_exit_request(&session, game, now));
        assert!(!state.take_exit_request(&session, game, now));
        state.record_exit_request(&session, game, now);
        assert!(!state.take_exit_request(&session, game, now + Duration::from_secs(30)));
        state.record_exit_request(&session, game, now);
        state.tracked.clear();
        state.observe(&session, game);
        assert!(!state.take_exit_request(&session, game, now));
    }

    #[test]
    fn delayed_return_requires_the_same_launcher_and_game_stamp() {
        let mut state = Windows::default();
        let first = Session { profile: 7, uid: "game A".into(), store: Store::Epic };
        let source = Surface::PREVIEW;
        let game = Surface::PREVIEW;
        state.observe(&first, game);
        let stamp = state.tracked[0].stamp;
        assert!(!state.pending_return(source, game, stamp));
        state.main = Some(source);
        assert!(state.pending_return(source, game, stamp));
        state.tracked.clear();
        assert!(!state.pending_return(source, game, stamp));
        state.observe(&first, game);
        assert!(!state.pending_return(source, game, stamp));
        assert!(state.pending_return(source, game, state.tracked[0].stamp));
    }

    #[test]
    fn refocus_changes_the_return_order_without_reusing_a_stamp_for_a_new_profile() {
        let mut state = Windows::default();
        let a = Session {
            profile: 1,
            uid: "game A".into(),
            store: Store::Steam,
        };
        let b = Session {
            uid: "game B".into(),
            ..a.clone()
        };
        for session in [&a, &b, &a] {
            state.observe(session, Surface::PREVIEW);
        }
        assert_eq!(state.tracked.len(), 2);
        let last = state.tracked.last().unwrap();
        assert_eq!(last.session.uid, "game A");
        assert_eq!(last.stamp, 1);
        state.observe(&Session { profile: 2, ..a }, Surface::PREVIEW);
        assert_eq!(state.tracked.len(), 2);
        assert_eq!(state.tracked.last().unwrap().stamp, 3);
    }
}
