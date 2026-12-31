//! The main window owns Guide routing. Face buttons navigate only a focused
//! console. A foreground game keeps all inputs except the explicit DASH gesture.
mod quick;
use super::*;
use crate::gamepad::{Action as PadAction, Guide};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Controls {
    previous_fullscreen: Option<bool>,
    quick: quick::State,
    initialized: bool,
    started: bool,
    switching: Option<(u64, u64, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Game(u64),
    Desktop,
    Console {
        focus: couch::InputTarget,
        quick: (usize, quick::Pick),
        popup: D,
        agreement: bool,
        call: Option<u64>,
        chat: Option<(u64, bool)>,
        splash: Option<Instant>,
    },
}

impl Route {
    fn foreground(app: &Launcher) -> Self {
        let Some(focus) = couch::InputTarget::current(app) else {
            return Self::Desktop;
        };
        Self::Console {
            focus,
            quick: app.console.quick.focus(),
            popup: app.popup,
            agreement: app.agreement.is_some(),
            call: app.controller_call_focus(),
            chat: app.rt.couch.chat.as_ref().map(|c| (c.ticket, c.prompt())),
            splash: app.active_couch_splash().map(|s| s.started),
        }
    }

    fn poll(self, input: &mut gamepad::Poller) -> Vec<gamepad::Button> {
        match self {
            Self::Game(stamp) => input.poll_game(stamp),
            Self::Desktop => input.poll_context(false, true),
            Self::Console { .. } => input.poll(true),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PadTarget {
    account: (u64, u64, u64),
    session: u64,
    route: Route,
    controls: crate::controls::Settings,
}

impl Launcher {
    fn couch_identity(&self) -> (u64, u64, u64) {
        (
            self.rt.selected_profile_key(),
            self.rt.steam.generation,
            self.rt.egs.generation,
        )
    }

    pub(crate) fn activate_couch_account(&mut self, slot: u64, cx: &mut Cx) {
        let before = self.couch_identity();
        self.act(A::Ui(Cmd::Activate(slot)), cx);
        let after = self.couch_identity();
        if after != before && self.rt.couch.active {
            // Drop old gallery, input and owner-bound actions before the next
            // profile can paint. The scan gate keeps the same fullscreen window.
            self.toggle_couch(cx);
            self.console.switching = Some(after);
        }
    }

    pub(crate) fn keep_couch_window(&mut self) -> bool {
        if self.rt.login.active()
            || self.needs_welcome()
            || self.console.switching != Some(self.couch_identity())
        {
            self.console.switching = None;
            return false;
        }
        true
    }

    fn resume_couch_account(&mut self, cx: &mut Cx) {
        if let Some(identity) = self.console.switching.take() {
            if !self.rt.couch.active
                && self.couch_identity() == identity
                && self.rt.profile_key == identity.0
                && !self.changing_profile()
            {
                self.toggle_couch(cx);
            }
        }
    }

    pub fn toggle_couch(&mut self, cx: &mut Cx) {
        self.unfocus_call(cx);
        self.console.switching = None;
        if !self.rt.couch.active
            && (self.rt.login.active() || self.needs_welcome() || self.changing_profile())
        {
            return;
        }
        self.close_quick_panel();
        if self.rt.couch.active {
            self.clear_couch_return();
            self.end_couch(cx);
        } else {
            self.begin_couch(cx);
        }
        self.last_frame = Instant::now();
        cx.notify();
    }
    pub(super) fn restore_console_window(&mut self, w: &mut Window) {
        if let Some(full) = self.console.previous_fullscreen.take() {
            if full != w.is_fullscreen() {
                w.toggle_fullscreen();
            }
        }
    }

    pub(super) fn sync_console(&mut self, w: &mut Window, cx: &mut Cx) {
        self.resume_couch_account(cx);
        if !self.console.initialized && !self.rt.loading && !self.demo {
            self.console.initialized = true;
            if !self.rt.couch.active
                && (self.rt.prefs.startup_couch || std::env::args().any(|a| a == "--big-picture"))
            {
                self.toggle_couch(cx);
            }
        }
        if !self.rt.couch.active && !self.couch_page_open() {
            self.restore_console_window(w);
        } else if self.console.previous_fullscreen.is_none()
            && !self.demo
            && !cfg!(any(test, feature = "previews"))
        {
            let old = *self
                .console
                .previous_fullscreen
                .get_or_insert(w.is_fullscreen());
            if !old && !w.is_fullscreen() {
                w.toggle_fullscreen();
            }
        }
        if self.console.started || self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        self.console.started = true;
        self.bind_launcher_surface(w);
        let weak = cx.weak_entity();
        w.spawn(cx, async move |cx| {
            let mut input = gamepad::Poller::default();
            let mut account = None;
            loop {
                let Ok(Some((target, sony))) = cx.update(|window, cx| {
                    let app = weak.upgrade()?;
                    let app = app.read(cx);
                    Some((app.pad_target(window), app.rt.couch.playstation))
                }) else {
                    break;
                };
                let Some(target) = target else {
                    input.suspend();
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    continue;
                };
                if account.replace(target.account) != Some(target.account) {
                    input.suspend();
                }
                // Read one sample off the UI thread, just like the overlay. Empty XInput
                // slots can block, so never queue a second poll behind a slow driver.
                let started = Instant::now();
                let route = target.route;
                let controls = target.controls;
                let (next, buttons) = cx
                    .background_executor()
                    .spawn(async move {
                        controls.configure(&mut input);
                        let buttons = route.poll(&mut input);
                        (input, buttons)
                    })
                    .await;
                input = next;
                let connected = input.connected();
                let guide = input.take_guide();
                let hints_changed = connected && sony != input.playstation();
                if hints_changed || guide.is_some() || !buttons.is_empty() {
                    let Ok(Some(())) = cx.update(|window, cx| {
                        weak.update(cx, |app, cx| {
                            // A click, profile change or Alt+Tab may have happened during
                            // the read. Never forward its edge to the new destination.
                            if app.pad_target(window) != Some(target) {
                                return;
                            }
                            if hints_changed {
                                app.rt.couch.playstation = input.playstation();
                                if matches!(route, Route::Console { .. }) && !app.rt.couch.keyboard
                                {
                                    cx.notify();
                                }
                            }
                            if let Some(action) =
                                PadAction::fresh(started.elapsed(), guide, &buttons)
                            {
                                app.route_pad_action(route, action, cx);
                            }
                        })
                        .ok()
                    }) else {
                        break;
                    };
                }
                cx.background_executor()
                    .timer(Duration::from_millis(if connected { 16 } else { 100 }))
                    .await;
            }
        })
        .detach();
    }

    fn pad_target(&self, window: &Window) -> Option<PadTarget> {
        if self.rt.loading
            || self.rt.login.active()
            || self.needs_welcome()
            || self.changing_profile()
        {
            return None;
        }
        let route = if window.is_window_active() && self.launcher_foreground() {
            Route::foreground(self)
        } else {
            Route::Game(self.game_focus_stamp()?)
        };
        Some(PadTarget {
            account: (
                self.rt.profile_key,
                self.rt.steam.generation,
                self.rt.egs.generation,
            ),
            session: self.rt.session,
            route,
            controls: self.rt.prefs.controls,
        })
    }

    fn route_pad_action(&mut self, route: Route, action: PadAction, cx: &mut Cx) {
        self.rt.couch.keyboard = false;
        match action {
            PadAction::Guide(press) => match (route, press) {
                (Route::Game(_), Guide::Short) => {
                    self.request_game_overlay();
                }
                (Route::Game(_), Guide::Long) => self.return_from_current_game(cx),
                (Route::Desktop, _) => self.toggle_couch(cx),
                (Route::Console { .. }, _) if self.couch_page_open() => {
                    self.resume_couch_page(cx);
                }
                (_, Guide::Short) => self.toggle_quick_panel(cx),
                (_, Guide::Long) if self.quick_open() => {
                    self.close_quick_panel();
                    cx.notify();
                }
                _ => {}
            },
            PadAction::Button(button) => {
                if self.quick_pad(button, cx) {
                    return;
                }
                if self.incoming_pad(button, cx) {
                    self.rt.updater.activity();
                } else {
                    self.couch_input(button, cx);
                }
            }
        }
    }

    pub fn couch_controller(&self, i: usize) -> Option<bool> {
        let id = self.games.get(i)?.steam;
        let details = self.product_details(i);
        if details.is_some_and(|d| d.controller.is_some()) {
            return Some(true);
        }
        details
            .and_then(|d| d.gamepad)
            .or_else(|| self.rt.controller_support.get(&id).copied().flatten())
    }
    pub fn load_controller_support(&mut self, i: usize, cx: &mut Cx) {
        let Some(id) = self.games.get(i).map(|g| g.steam).filter(|id| *id != 0) else {
            return;
        };
        if self.demo
            || cfg!(test)
            || !self.region.includes(Store::Steam)
            || self.rt.product_data.contains_key(&id)
            || self.rt.controller_support.contains_key(&id)
        {
            return;
        }
        self.rt.controller_support.insert(id, None);
        let region = self.region;
        let task = cx
            .background_executor()
            .spawn(async move { product_data::gamepad_support(id, region) });
        cx.spawn(async move |weak, cx| {
            let label = task.await;
            let _ = weak.update(cx, |app, cx| {
                app.rt.controller_support.insert(id, label);
                if app.rt.couch.active {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod switch_tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn controller_read_is_bound_to_the_visible_destination(cx: &mut gpui::TestAppContext) {
        use gamepad::Button::{Down, A};
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            assert!(Route::foreground(a) == Route::Desktop);
            a.route_pad_action(Route::Desktop, PadAction::Guide(Guide::Short), cx);
            let home = Route::foreground(a);
            assert!(matches!(home, Route::Console { .. }));
            a.route_pad_action(home, PadAction::Guide(Guide::Short), cx);
            let menu = Route::foreground(a);
            assert!(a.quick_open() && menu != home);
            assert!(PadAction::fresh(Duration::ZERO, None, &[Down, A]).is_none());
            a.route_pad_action(menu, PadAction::Button(Down), cx);
            let library = Route::foreground(a);
            assert!(library != menu);
            a.route_pad_action(library, PadAction::Button(A), cx);
            assert!(!a.quick_open() && a.rt.couch.tab == couch::Tab::Library);
            assert!(Route::foreground(a) != library);
        });
    }

    #[gpui::test]
    fn resume_only_the_chosen_account_after_scan(cx: &mut gpui::TestAppContext) {
        for matched in [true, false] {
            let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            e.update(cx, |a, cx| {
                a.sample_players(a.index("arc"), true, cx);
                let slot = a.rt.accounts.steam[0].generation;
                a.toggle_couch(cx);
                a.activate_couch_account(slot, cx);
                assert!(a.keep_couch_window() && !a.rt.couch.active);
                assert_eq!(a.rt.steam.generation, slot);
                if matched {
                    a.rt.profile_key = a.rt.selected_profile_key();
                }
                a.resume_couch_account(cx);
                assert_eq!(a.rt.couch.active, matched);
                assert!(a.rt.couch.sheet.is_none());
            });
        }
    }
}
