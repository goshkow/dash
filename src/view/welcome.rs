use super::*;

// Keep sign-in separate from page navigation. In particular, "Back" here
// cancels the outstanding challenge instead of revealing the previous page.
fn action(id: &'static str, element: Div, command: Cmd, cx: &mut Cx) -> Button {
    element
        .id(id)
        .cursor_pointer()
        .active(|e| e.opacity(0.75))
        .on_click(cx.listener(move |a, _, _, cx| {
            cx.stop_propagation();
            a.welcome_command(command, cx);
        }))
}

fn column() -> Div {
    div().flex().flex_col().items_center()
}

// Keep the full four-module white border from qr_image. Round a slightly
// larger white surface so even the corners of the source stay intact.
pub(super) fn qr_code(code: std::sync::Arc<gpui::RenderImage>, size: f32) -> Div {
    row()
        .flex_none()
        .justify_center()
        .size(px(size + 10.))
        .rounded(px(14.))
        .bg(rgb(0xffffff))
        .child(img(code).size(px(size)))
}

impl Launcher {
    pub(crate) fn needs_welcome(&self) -> bool {
        #[cfg(test)]
        let enabled = self.rt.test_welcome && !self.demo;
        #[cfg(all(feature = "previews", not(test)))]
        let enabled = self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.contains("welcome"));
        #[cfg(not(any(test, feature = "previews")))]
        let enabled = !self.demo;
        enabled && !self.rt.has_accounts()
    }

    /// The active identity can change before its library scan returns. Until
    /// that report replaces the old profile, do not mount navigation or games.
    pub(crate) fn changing_profile(&self) -> bool {
        self.rt.boot.active()
            || (!self.demo
                && self.rt.loading
                && self.rt.selected_profile_key() != self.rt.profile_key)
    }

    #[cfg(feature = "previews")]
    pub(crate) fn welcome_preview(&mut self) {
        self.rt = Default::default();
        self.preview_login();
    }

    // The account workers own challenge lifetime, cancellation and errors.
    // An expired or rejected challenge has no identity and stays on this screen.
    fn welcome_store(&self) -> Option<Store> {
        let (steam, epic) = (&self.rt.steam, &self.rt.egs);
        if steam.busy || steam.qr.is_some() {
            Some(Store::Steam)
        } else if epic.waiting || epic.busy {
            Some(Store::Epic)
        } else if steam.error.is_some() {
            Some(Store::Steam)
        } else {
            epic.error.map(|_| Store::Epic)
        }
    }

    fn welcome_command(&mut self, command: Cmd, cx: &mut Cx) {
        // A success event may land between drawing Cancel and the click. Never
        // let that click disconnect a just-authenticated account.
        if !self.needs_welcome() {
            return;
        }
        self.rt.accounts.welcome_focus = None;
        self.command(command, cx);
        cx.notify();
    }

    fn welcome_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Cx) {
        if event.is_held || !self.needs_welcome() {
            return;
        }
        let key = &event.keystroke;
        let active = self.welcome_store();
        let selected = self.rt.accounts.welcome_focus;
        let command = match key.key.as_str() {
            "escape" if active == Some(Store::Steam) => Cmd::DisconnectSteam,
            "escape" if active == Some(Store::Epic) => Cmd::EpicForget,
            "escape" if window.is_fullscreen() => return window.toggle_fullscreen(),
            "enter" if key.modifiers.alt => return window.toggle_fullscreen(),
            "tab" | "up" | "down" if active.is_none() => {
                let reverse = key.key == "up" || key.modifiers.shift;
                self.rt.accounts.welcome_focus = Some(match selected {
                    Some(Store::Steam) => Store::Epic,
                    None if reverse => Store::Epic,
                    _ => Store::Steam,
                });
                cx.notify();
                return;
            }
            "v" if key.modifiers.control && self.rt.egs.waiting => Cmd::EpicPaste,
            "enter" | "space" => match active.or(selected) {
                Some(Store::Epic) if self.rt.egs.waiting => Cmd::EpicPaste,
                Some(Store::Epic) if !self.rt.egs.busy => Cmd::EpicAccount,
                Some(Store::Steam) if !self.rt.steam.busy => Cmd::ConnectSteam,
                _ => return,
            },
            _ => return,
        };
        self.welcome_command(command, cx);
    }

    pub(crate) fn profile_wait_view(&self, width: f32, height: f32, cx: &mut Cx) -> Div {
        use gpui::{Animation, AnimationExt};
        let track = rect(0., 0., 184., 3.)
            .relative()
            .mt(px(28.))
            .rounded_full()
            .bg(rgb(0x38383b))
            .overflow_hidden();
        let bar = rect(0., 0., 64., 3.).rounded_full().bg(rgb(WHITE));
        let indicator = if self.motion && !self.demo {
            track.child(bar.with_animation(
                "boot-progress",
                Animation::new(std::time::Duration::from_millis(1700)).repeat(),
                |el, t| el.left(px(60. - 60. * (std::f32::consts::TAU * t).cos())),
            ))
        } else {
            track.child(bar.left(px(60.)))
        };
        let mut content = column()
            .child(
                svg()
                    .path("dash-srez.svg")
                    .w(px(184.))
                    .h(px(45.))
                    .text_color(rgb(WHITE)),
            )
            .child(indicator)
            .child(font(self.rt.boot.status(), 15., MED, SOFT).mt(px(18.)));
        if let Some(start) = self.rt.boot.started.filter(|&t| self.rt.boot.can_skip(t)) {
            content = content
                .child(font("Синхронизация может продолжаться в фоне", 14., REG, MUTED).mt(px(12.)))
                .child(
                    row()
                        .gap(px(12.))
                        .mt(px(22.))
                        .child(
                            row()
                                .h(px(41.))
                                .px(px(18.))
                                .rounded_full()
                                .bg(rgb(PANEL))
                                .child(font("Повторить", 15., MED, WHITE))
                                .id("boot-again")
                                .cursor_pointer()
                                .hover(|el| el.bg(rgb(HOVER)))
                                .on_click(cx.listener(move |a, _, _, cx| {
                                    if !a.rt.boot.can_skip(start) {
                                        return;
                                    }
                                    a.rt.refresh_linked(true);
                                    a.sync(cx);
                                })),
                        )
                        .child(
                            row()
                                .h(px(41.))
                                .px(px(18.))
                                .rounded_full()
                                .bg(rgb(WHITE))
                                .child(font("Открыть доступное", 15., MED, BG))
                                .id("boot-later")
                                .cursor_pointer()
                                .hover(|el| el.bg(rgb(SOFT)))
                                .on_click(cx.listener(move |a, _, _, cx| {
                                    if !a.rt.boot.can_skip(start) || !a.rt.boot.deadline(start) {
                                        return;
                                    }
                                    a.sync(cx);
                                    cx.notify();
                                })),
                        ),
                );
        }
        rect(0., 0., width, height)
            .bg(rgb(BG))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .child(content)
            .when(self.rt.prefs.top_nav, |d| {
                d.child(
                    rect(0., 0., width - WINDOW_CONTROLS, TOP_NAV)
                        .window_control_area(WindowControlArea::Drag),
                )
            })
    }

    fn welcome_choices(&self, cx: &mut Cx) -> Div {
        let mut choices = column()
            .child(
                svg()
                    .path("dash-srez.svg")
                    .w(px(205.))
                    .h(px(50.))
                    .text_color(rgb(WHITE)),
            )
            .child(font("Добро пожаловать", 32., BOLD, WHITE).mt(px(27.)))
            .child(
                font("Добавьте первый аккаунт, чтобы начать.", 16., REG, SOFT)
                    .mt(px(5.))
                    .mb(px(20.)),
            );
        for (store, cmd) in [
            (Store::Steam, Cmd::ConnectSteam),
            (Store::Epic, Cmd::EpicAccount),
        ] {
            let focused = self.rt.accounts.welcome_focus == Some(store);
            let button = row()
                .mt(px(10.))
                .w(px(402.))
                .h(px(58.))
                .px(px(18.))
                .gap(px(14.))
                .rounded(px(14.))
                .border_1()
                .border_color(rgb(if focused { WHITE } else { EDGE }))
                .bg(rgb(if focused { HOVER } else { PANEL }))
                .child(icon(store.icon(), 26., WHITE))
                .child(font(format!("Войти в {}", store.label()), 16., MED, WHITE).flex_1())
                .child(icon("right", 17., MUTED));
            choices = choices.child(action(store.icon(), button, cmd, cx).hover(move |e| {
                e.bg(rgb(HOVER))
                    .border_color(rgb(if focused { WHITE } else { 0x505050 }))
            }));
        }
        choices
    }

    fn welcome_login(&self, store: Store, cx: &mut Cx) -> Div {
        let steam = store == Store::Steam;
        let (busy, error, retry, cancel) = if steam {
            (
                self.rt.steam.busy,
                self.rt.steam.error,
                Cmd::ConnectSteam,
                Cmd::DisconnectSteam,
            )
        } else {
            (
                self.rt.egs.busy,
                self.rt.egs.error,
                Cmd::EpicAccount,
                Cmd::EpicForget,
            )
        };
        let mut body = column()
            .gap(px(18.))
            .child(icon(store.icon(), 44., WHITE))
            .child(font(format!("Вход в {}", store.label()), 30., BOLD, WHITE));
        let mut primary = None;
        if !steam && self.rt.egs.waiting {
            body = body.child(
                column()
                    .gap(px(5.))
                    .child(font("Войдите в Epic Games в браузере.", 16., REG, SOFT))
                    .child(font(
                        "Скопируйте authorizationCode или весь ответ страницы.",
                        16.,
                        REG,
                        SOFT,
                    ))
                    .child(font("Вставляйте код только в DASH.", 15., REG, MUTED)),
            );
            primary = Some(("Вставить код", Cmd::EpicPaste));
        } else if let Some(qr) = self.rt.steam.qr.as_ref().filter(|_| steam) {
            body = body.child(qr_code(qr.clone(), 224.)).child(
                column()
                    .gap(px(5.))
                    .child(font(
                        "Отсканируйте QR-код в Steam Guard на телефоне.",
                        16.,
                        REG,
                        SOFT,
                    ))
                    .child(font(
                        "Проверьте, что в запросе указано устройство DASH.",
                        15.,
                        REG,
                        MUTED,
                    )),
            );
        } else if busy {
            body = body.child(font("Подключаемся…", 16., REG, SOFT));
        } else {
            primary = Some(("Повторить вход", retry));
        }
        if let Some(message) = error {
            body = body.child(font(message, 15., MED, 0xffaaa5));
        }
        if let Some((title, cmd)) = primary {
            let button = row()
                .w(px(250.))
                .h(px(48.))
                .rounded(px(13.))
                .justify_center()
                .bg(rgb(WHITE))
                .child(font(title, 16., MED, BG));
            body = body.child(action("welcome-submit", button, cmd, cx).hover(|e| e.bg(rgb(SOFT))));
        }
        let back = row()
            .w(px(136.))
            .h(px(40.))
            .justify_center()
            .rounded(px(11.))
            .child(font("Отмена", 15., MED, SOFT));
        body.child(action("welcome-back", back, cancel, cx).hover(|e| e.bg(rgb(HOVER))))
    }

    pub(crate) fn welcome_view(&self, width: f32, height: f32, cx: &mut Cx) -> Div {
        let content = match self.welcome_store() {
            Some(store) => self.welcome_login(store, cx),
            None => self.welcome_choices(cx),
        };
        rect(0., 0., width, height)
            .overflow_hidden()
            .bg(rgb(BG))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::welcome_key))
            .flex()
            .items_center()
            .justify_center()
            .child(content)
            .when(self.rt.prefs.top_nav, |d| {
                d.child(
                    rect(0., 0., width - WINDOW_CONTROLS, TOP_NAV)
                        .window_control_area(WindowControlArea::Drag),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Cmd, Launcher, Store, D, P};
    use gpui::{prelude::*, TestAppContext};
    use std::time::Instant;

    #[gpui::test]
    fn only_a_dash_identity_opens_the_library(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt.test_welcome = true;
            assert!(!a.needs_welcome());
            a.demo = false;
            // Neither the detected local user nor cached games are a DASH login.
            a.rt.user = 42;
            a.rt.profile_key = 42;
            a.rt.steam.busy = true;
            a.rt.steam.qr = crate::accounts::qr_image("offline test");
            assert!(a.needs_welcome());
            assert_eq!(a.welcome_store(), Some(Store::Steam));
            let _ = a.welcome_view(920., 600., cx);
            a.welcome_command(Cmd::DisconnectSteam, cx);
            assert!(a.needs_welcome() && a.rt.steam.qr.is_none());
            assert_eq!(a.welcome_store(), None);

            a.rt.steam.id = Some(42);
            assert!(!a.needs_welcome());
            // Offline profiles remain linked, even while adding a new one.
            a.rt.accounts.steam.push(std::mem::take(&mut a.rt.steam));
            assert!(!a.needs_welcome());
            a.rt.egs.id = "a".repeat(32);
            a.rt.accounts.steam.clear();
            assert!(!a.needs_welcome());
            a.welcome_command(Cmd::EpicAccount, cx);
            assert!(a.rt.opened.is_empty());
            a.page = P::Settings;
            a.popup = D::Account;
            a.rt.egs.id.clear();
            a.sync_account(cx);
            assert!(a.needs_welcome() && a.page == P::Home && a.popup == D::None);
        });
    }

    #[gpui::test]
    fn switching_accounts_blocks_the_old_library_and_controller(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt.test_welcome = true;
            a.demo = false;
            a.rt.steam.id = Some(42);
            a.rt.profile_key = 41;
            a.rt.loading = true;
            a
        });
        ui.run_until_parked();
        ui.simulate_keystrokes("ctrl-k f11 escape");
        app.update(ui, |a, cx| {
            assert!(a.changing_profile() && !a.needs_welcome());
            a.toggle_couch(cx);
            assert!(!a.rt.couch.active && a.page == P::Home && a.popup == D::None);
            a.rt.profile_key = 42;
            a.rt.loading = false;
            assert!(!a.changing_profile());
            a.toggle_couch(cx);
            assert!(a.rt.couch.active);
            a.toggle_couch(cx);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn first_login_can_retry_or_cancel_without_home_shortcuts(cx: &mut TestAppContext) {
        use gpui::{point, px, size, ClipboardItem, Modifiers};

        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt.test_welcome = true;
            a.demo = false;
            a
        });
        ui.simulate_resize(size(px(920.), px(600.)));
        ui.run_until_parked();
        ui.simulate_click(point(px(80.), px(180.)), Modifiers::default());
        ui.simulate_keystrokes("ctrl-k f11 escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Home
            && !a.editing
            && !a.rt.couch.active));

        // The GPUI test backend records browser requests without opening them.
        ui.simulate_keystrokes("down down");
        assert_eq!(
            app.read_with(ui, |a, _| a.rt.accounts.welcome_focus),
            Some(Store::Epic)
        );
        ui.simulate_keystrokes("enter");
        app.update(ui, |a, cx| {
            assert!(a.rt.egs.waiting && a.page == P::Home && a.needs_welcome());
            assert!(a.rt.opened.is_empty() && a.rt.login.embedded(a.rt.egs.generation));
            a.external_epic_signin(cx);
            assert_eq!(a.rt.opened.len(), 1);
            cx.write_to_clipboard(ClipboardItem::new_string("invalid".into()));
        });
        ui.simulate_keystrokes("ctrl-v");
        assert!(app.read_with(ui, |a, _| a.rt.egs.error.is_some() && a.needs_welcome()));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.welcome_store().is_none()));
        app.update(ui, |a, cx| a.welcome_command(Cmd::EpicAccount, cx));
        app.update(ui, |a, cx| {
            assert!(a.rt.egs.waiting && a.needs_welcome());
            a.rt.login
                .epic_error(a.rt.egs.generation, "Вход не выполнен");
            cx.notify();
        });
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a, _| a.rt.opened.len() == 1
            && a.rt.egs.waiting
            && a.rt.login.embedded(a.rt.egs.generation)));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.needs_welcome() && a.welcome_store().is_none()));
    }
}
