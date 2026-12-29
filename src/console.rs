//! The main window owns Guide routing. Face buttons navigate only a focused
//! console. A foreground game keeps all inputs except the explicit DASH gesture.
mod quick;
use super::*;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Controls {
    previous_fullscreen: Option<bool>,
    quick: quick::State,
    initialized: bool,
    started: bool,
    switching: Option<(u64, u64, u64)>,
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
        }
        if self.rt.couch.active {
            self.end_couch(cx);
        } else {
            self.control_video(video::Control::Stop, cx);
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
            loop {
                let Ok(Some(wait)) = cx.update(|window, cx| {
                    let foreground = window.is_window_active();
                    weak.update(cx, |app, cx| {
                        let foreground = foreground && app.launcher_foreground();
                        let game_stamp = if foreground {
                            None
                        } else {
                            app.game_focus_stamp()
                        };
                        let game = game_stamp.is_some();
                        if (!foreground && !game)
                            || app.rt.loading
                            || app.rt.login.active()
                            || app.needs_welcome()
                            || app.changing_profile()
                        {
                            input.suspend();
                            return 100;
                        }
                        app.rt.prefs.controls.configure(&mut input);
                        let buttons = match game_stamp {
                            Some(stamp) => input.poll_game(stamp),
                            None => input.poll(true),
                        };
                        let wait = if input.connected() { 16 } else { 100 };
                        let console = app.rt.couch.active || app.couch_page_open();
                        if input.connected() && app.rt.couch.playstation != input.playstation() {
                            app.rt.couch.playstation = input.playstation();
                            if console && !app.rt.couch.keyboard {
                                cx.notify();
                            }
                        }
                        if let Some(press) = input.take_guide() {
                            if (game && app.game_focus_stamp() != game_stamp)
                                || (foreground && !app.launcher_foreground())
                            {
                                return wait;
                            }
                            app.rt.couch.keyboard = false;
                            match (foreground, game, press) {
                                (_, true, gamepad::Guide::Short) => {
                                    app.request_game_overlay();
                                }
                                (_, true, gamepad::Guide::Long) => app.return_from_current_game(cx),
                                (true, _, _) if app.couch_page_open() => {
                                    app.resume_couch_page(cx);
                                }
                                (true, _, _) if !app.rt.couch.active => app.toggle_couch(cx),
                                (true, _, gamepad::Guide::Short) => app.toggle_quick_panel(cx),
                                (true, _, gamepad::Guide::Long) if app.quick_open() => {
                                    app.close_quick_panel();
                                    cx.notify();
                                }
                                _ => {}
                            }
                            return wait;
                        }
                        if !foreground || !console {
                            return wait;
                        }
                        if app.quick_open() {
                            if let Some(&button) = buttons.first() {
                                app.rt.couch.keyboard = false;
                                app.quick_pad(button, cx);
                            }
                            return wait;
                        }
                        // A simultaneous press may never open the microphone.
                        if buttons.len() > 1 && app.incoming_alert().is_some() {
                            return wait;
                        }
                        let in_grid = app.rt.couch.active;
                        for button in buttons {
                            if app.rt.couch.active != in_grid {
                                break;
                            }
                            app.rt.updater.activity();
                            if !app.incoming_pad(button, cx) {
                                app.couch_input(button, cx);
                            }
                        }
                        wait
                    })
                    .ok()
                }) else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(wait))
                    .await;
            }
        })
        .detach();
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
