//! Dedicated first sign-in and "add another account" surface. The account
//! worker owns the attempt; the view only owns transient field contents.
use super::login_fields::{Field, Fields};
use super::*;
use steam_cm_protocol::GuardKind;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Closed,
    Password,
    Qr,
    Sending,
    Email,
    Device,
    Confirm,
    EpicWeb,
    EpicExternal,
    EpicExchange,
    EpicRetry,
}

#[derive(Default)]
pub(crate) struct Login {
    step: Step,
    pub(crate) fields: Fields,
    pub(crate) expected: Option<u64>,
    pub(crate) pending: Option<u64>,
    epic_id: Option<u64>,
    error: Option<&'static str>,
}

impl Login {
    pub(crate) fn active(&self) -> bool {
        self.step != Step::Closed
    }
    pub(crate) fn started(&mut self, slot: u64, password: bool) {
        self.pending = Some(slot);
        self.error = None;
        self.step = if password { Step::Sending } else { Step::Qr };
    }
    pub(crate) fn failed(&mut self, slot: u64, message: &'static str) {
        if self.pending != Some(slot) {
            return;
        }
        self.pending = None;
        self.error = Some(message);
        self.fields.clear();
        self.step = Step::Password;
    }
    pub(crate) fn challenge(&mut self, guard: GuardKind) {
        self.fields.clear();
        self.fields.focus(Field::Code);
        self.error = None;
        self.step = match guard {
            GuardKind::EmailCode => Step::Email,
            GuardKind::DeviceCode => Step::Device,
            GuardKind::DeviceConfirmation => Step::Confirm,
        }
    }

    pub(crate) fn epic(&mut self, slot: u64) {
        *self = Self {
            step: Step::EpicWeb,
            epic_id: Some(slot),
            ..Default::default()
        };
    }
    pub(crate) fn embedded(&self, slot: u64) -> bool {
        self.step == Step::EpicWeb && self.epic_id == Some(slot)
    }
    pub(crate) fn browser(&mut self, slot: u64) -> bool {
        if self.epic_id != Some(slot) || self.step == Step::EpicExchange {
            return false;
        }
        self.step = Step::EpicExternal;
        self.error = None;
        true
    }
    pub(crate) fn exchange(&mut self, slot: u64) {
        self.epic_id = Some(slot);
        self.step = Step::EpicExchange;
        self.error = None;
    }
    pub(crate) fn exchanging(&self, slot: u64) -> bool {
        self.step == Step::EpicExchange && self.epic_id == Some(slot)
    }
    pub(crate) fn epic_error(&mut self, slot: u64, msg: &'static str) {
        if self.epic_id == Some(slot) {
            self.step = Step::EpicRetry;
            self.error = Some(msg);
        }
    }
    pub(crate) fn finish_epic(&mut self, slot: u64) {
        if self.epic_id == Some(slot) {
            *self = Default::default();
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Back,
    Submit,
    Password,
    Qr,
    Browser,
    Retry,
}

fn button(
    id: &'static str,
    text: &'static str,
    primary: bool,
    action: Action,
    stage: Step,
    cx: &mut Cx,
) -> Button {
    row()
        .w_full()
        .h(px(if primary { 49. } else { 43. }))
        .rounded(px(13.))
        .justify_center()
        .bg(rgb(if primary { WHITE } else { 0x2a2a2d }))
        .child(font(text, 15., MED, if primary { BG } else { WHITE }))
        .id(id)
        .cursor_pointer()
        .hover(move |d| d.bg(rgb(if primary { SOFT } else { 0x3a3b40 })))
        .active(|d| d.opacity(0.76))
        .on_click(cx.listener(move |a, _, _, cx| {
            cx.stop_propagation();
            if a.rt.login.step == stage {
                a.login_action(action, cx);
            }
        }))
}

impl Launcher {
    #[cfg(feature = "previews")]
    pub(crate) fn preview_login(&mut self) {
        match self.snapshot.as_deref() {
            Some("welcome-steam") => {
                self.rt.login.started(self.rt.steam.generation, false);
                self.rt.steam.busy = true;
                self.rt.steam.qr = crate::accounts::qr_image("DASH offline preview");
            }
            Some("welcome-epic" | "welcome-browser") => {
                self.rt.egs.waiting = true;
                self.rt.login.epic(self.rt.egs.generation);
                if self.snapshot.as_deref() == Some("welcome-browser") {
                    self.rt.login.browser(self.rt.egs.generation);
                }
            }
            Some("welcome-password" | "compact-welcome-password") => {
                self.rt.login.step = Step::Password
            }
            Some("welcome-guard") => self.rt.login.challenge(GuardKind::DeviceCode),
            Some("welcome-mail") => self.rt.login.challenge(GuardKind::EmailCode),
            Some("welcome-error") => {
                self.rt.login.started(self.rt.steam.generation, true);
                self.rt
                    .login
                    .failed(self.rt.steam.generation, "Проверьте имя аккаунта и пароль.");
            }
            _ => {}
        }
    }

    pub(crate) fn show_steam_login(&mut self, expected: Option<u64>, cx: &mut Cx) {
        if self.rt.login.active() {
            return;
        }
        self.popup = D::None;
        self.editing = false;
        self.rt.login = Login {
            step: Step::Password,
            expected,
            ..Default::default()
        };
        cx.notify();
    }

    fn cancel_login(&mut self, cx: &mut Cx) {
        let prompt = std::mem::take(&mut self.rt.login);
        if prompt.pending == Some(self.rt.steam.generation) && self.rt.steam.id.is_none() {
            self.disconnect_steam(cx);
        }
        if prompt.epic_id == Some(self.rt.egs.generation) && self.rt.egs.id.is_empty() {
            self.forget_epic(cx);
        }
        cx.notify();
    }

    fn login_action(&mut self, action: Action, cx: &mut Cx) {
        use Step::*;
        let stage = self.rt.login.step;
        if stage == Closed {
            return;
        }
        match action {
            Action::Back => self.cancel_login(cx),
            Action::Password => {
                let owner = self.rt.login.expected;
                self.cancel_login(cx);
                self.show_steam_login(owner, cx);
            }
            Action::Qr if stage == Password => {
                self.rt.login.fields.clear();
                self.manual_steam(None, cx);
            }
            Action::Submit if stage == Password => {
                if let Some(data) = self.rt.login.fields.take_credentials() {
                    self.manual_steam(Some(data), cx);
                } else {
                    self.rt.login.error = Some("Введите имя аккаунта и пароль.");
                }
            }
            Action::Submit if matches!(stage, Email | Device) => {
                if let Some(code) = self.rt.login.fields.take_code() {
                    if self.send_guard(code) {
                        self.rt.login.step = Sending;
                        self.rt.login.error = None;
                    } else {
                        self.rt.login.error = Some("Код уже недействителен. Войдите заново.");
                    }
                } else {
                    self.rt.login.error = Some("Введите 5 символов из Steam Guard.");
                }
            }
            Action::Browser => self.external_epic_signin(cx),
            Action::Retry => self.retry_epic_signin(cx),
            Action::Submit if stage == EpicExternal => self.paste_epic_code(cx),
            _ => {}
        }
        cx.notify();
    }

    fn login_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Cx) {
        use Step::*;
        cx.stop_propagation();
        let step = self.rt.login.step;
        if step == Closed {
            return;
        }
        let key = &e.keystroke;
        match key.key.as_str() {
            "escape" if !e.is_held => self.cancel_login(cx),
            "tab" if step == Password => {
                let f = &mut self.rt.login.fields;
                f.focus(if f.focused() == Field::Name {
                    Field::Password
                } else {
                    Field::Name
                });
            }
            "enter"
                if !e.is_held
                    && step == Password
                    && self.rt.login.fields.focused() == Field::Name =>
            {
                self.rt.login.fields.focus(Field::Password)
            }
            "enter" if !e.is_held && step == EpicRetry => self.login_action(Action::Retry, cx),
            "enter" if !e.is_held => self.login_action(Action::Submit, cx),
            "v" if !e.is_held && key.modifiers.control && step == EpicExternal => {
                self.paste_epic_code(cx)
            }
            _ if matches!(step, Password | Device | Email) => {
                if self.rt.login.fields.key(e, cx) {
                    self.rt.login.error = None;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // The Epic page is a clipped child HWND. Keep keyboard navigation and
    // the browser fallback outside its bounds so they remain accessible.
    fn epic_surface(&self, width: f32, height: f32, cx: &mut Cx) -> Div {
        let compact = width < 1040.;
        let browser_width = if compact { 136. } else { 216. };
        let buttons_end = width - WINDOW_CONTROLS - 16.;
        let action = |id, text, cmd, x, w, cx: &mut Cx| {
            rect(x, 36., w, 43.).child(button(id, text, false, cmd, Step::EpicWeb, cx))
        };
        let title = 152.;
        let panel_w = (width - 48.).max(1.);
        let panel_h = (height - 116.).max(1.);
        rect(0., 0., width, height)
            .bg(rgb(BG))
            .overflow_hidden()
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::login_key))
            .child(
                rect(0., 0., width - WINDOW_CONTROLS, 32.)
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(action("epic-back", "Назад", Action::Back, 24., 96., cx))
            .child(glyph(title, 57., "epic", 34., WHITE))
            .child(label(
                title + 44.,
                48.,
                260.,
                "Вход в Epic Games",
                19.,
                BOLD,
                WHITE,
            ))
            .child(label(
                title + 44.,
                70.,
                260.,
                "www.epicgames.com",
                13.,
                REG,
                MUTED,
            ))
            .child(action(
                "epic-browser",
                if compact {
                    "В браузере"
                } else {
                    "Открыть в браузере"
                },
                Action::Browser,
                buttons_end - browser_width,
                browser_width,
                cx,
            ))
            .child(
                panel(24., 92., panel_w, panel_h, 16.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font("Открываем Epic Games…", 16., MED, MUTED)),
            )
    }

    pub(crate) fn login_view(&self, width: f32, height: f32, cx: &mut Cx) -> Div {
        if self.rt.login.step == Step::EpicWeb {
            return self.epic_surface(width, height, cx);
        }
        use Step::*;
        let state = &self.rt.login;
        let stage = state.step;
        let store = if state.epic_id.is_some() {
            Store::Epic
        } else {
            Store::Steam
        };
        let tight = height < 635.;
        let w = (width - 64.).clamp(280., 402.);
        let title = match stage {
            Email | Device | Confirm => "Steam Guard",
            Qr => "Вход по QR-коду",
            EpicExternal | EpicRetry | EpicWeb | EpicExchange => "Вход в Epic Games",
            _ => "Вход в Steam",
        };
        let mut body = div()
            .flex()
            .flex_col()
            .items_center()
            .w(px(w))
            .gap(px(if tight { 9. } else { 13. }))
            .child(
                row()
                    .gap(px(14.))
                    .mb(px(if tight { 5. } else { 12. }))
                    .child(icon(store.icon(), 36., WHITE))
                    .child(font(title, if tight { 26. } else { 30. }, BOLD, WHITE)),
            );
        let note = |s: &'static str| {
            div()
                .w_full()
                .text_center()
                .text_color(rgb(SOFT))
                .text_size(px(15.))
                .line_height(px(22.))
                .child(s)
        };
        match stage {
            Password=>{
                body=body.child(rect(0.,0.,w,52.).relative().child(self.login_field(Field::Name,w,cx)))
                    .child(rect(0.,0.,w,52.).relative().child(self.login_field(Field::Password,w,cx)));
            }
            Qr=> {
                if let Some(code)=self.rt.steam.qr.clone(){
                    let size=if tight {172.}else{226.};
                    body=body.child(welcome::qr_code(code, size))
                        .child(note("Отсканируйте код в мобильном приложении Steam и подтвердите вход."));
                } else {body=body.child(note("Получаем QR-код…"));}
            }
            Device|Email=>{
                body=body.child(note(if stage==Email {"Введите код, который Steam отправил вам по почте."}else{"Подтвердите вход в приложении Steam или введите код из Steam Guard."}))
                    .child(rect(0.,0.,w,52.).relative().child(self.login_field(Field::Code,w,cx)));
            }
            Confirm=>body=body.child(note("Откройте Steam на телефоне и подтвердите вход.")),
            Sending=>body=body.child(note("Ожидаем ответ Steam…")),
            EpicWeb=>unreachable!(),
            EpicExternal=>body=body.child(note("Завершите вход на сайте Epic Games. На последней странице скопируйте код или весь ответ и вставьте его сюда.")),
            EpicExchange=>body=body.child(note("Подключаем аккаунт…")),
            EpicRetry|Closed=>{}
        }
        if let Some(message) = state.error.or_else(|| {
            (stage == EpicExternal)
                .then_some(self.rt.egs.error)
                .flatten()
        }) {
            body = body.child(note(message).text_color(rgb(0xffaaa5)));
        }
        let add = |id, text, main, action, cx: &mut Cx| button(id, text, main, action, stage, cx);
        body = match stage {
            Password => body
                .child(add("steam-password", "Войти", true, Action::Submit, cx))
                .child(add("steam-scan", "Войти по QR-коду", false, Action::Qr, cx)),
            Qr | Confirm => body.child(add(
                "steam-form",
                "Войти по паролю",
                false,
                Action::Password,
                cx,
            )),
            Device | Email => body
                .child(add("steam-guard", "Подтвердить", true, Action::Submit, cx))
                .child(add(
                    "steam-return",
                    "Войти заново",
                    false,
                    Action::Password,
                    cx,
                )),
            EpicWeb | EpicRetry => {
                if stage == EpicRetry {
                    body = body.child(add("epic-retry", "Повторить вход", true, Action::Retry, cx));
                }
                body.child(add(
                    "epic-browser",
                    "Открыть в браузере",
                    false,
                    Action::Browser,
                    cx,
                ))
            }
            EpicExternal => body
                .child(add("epic-code", "Вставить код", true, Action::Submit, cx))
                .child(add(
                    "epic-reopen",
                    "Повторить вход в DASH",
                    false,
                    Action::Retry,
                    cx,
                )),
            _ => body,
        };
        let back = font("Отмена", 15., MED, MUTED)
            .px(px(20.))
            .py(px(8.))
            .id("login-close")
            .cursor_pointer()
            .hover(|d| d.text_color(rgb(WHITE)))
            .on_click(cx.listener(move |a, _, _, cx| {
                if a.rt.login.step == stage {
                    a.login_action(Action::Back, cx);
                }
            }));
        rect(0., 0., width, height)
            .bg(rgb(BG))
            .overflow_hidden()
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::login_key))
            .flex()
            .items_center()
            .justify_center()
            .child(body.child(back))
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
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn epic_sign_in_returns_to_the_installed_game_and_library(cx: &mut TestAppContext) {
        use crate::view::home::GameAccess;

        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.rt.steam.id = Some(42);
            a.rt.profile_key = 42;
            let mut game = Game::new("custom", "Test", Store::Epic, (0, 0), 0, '-', "", None, 0);
            game.uid = "epic:ns:item:Fortnite".into();
            library::attach(
                &mut game,
                Launch {
                    target: Target::Epic("ns:item:Fortnite".into()),
                    dir: "D:/Epic Games/Fortnite".into(),
                    bytes: 42,
                },
            );
            a.games = vec![game];
            a.goto(P::Games);
            a.query = "fort".into();
            a.installed = true;
            a.scroll = 330.;
            a.goto(P::Game(0));
            a.scroll = 84.;
            a.target = 84.;
            a.studio.settings_tab = 2;
            let depth = a.history.len();
            let access = a.game_access(&a.games[0]);
            assert_eq!(access, GameAccess::SignIn(Store::Epic));
            let action = a.game_access_action(0, access).unwrap();
            assert!(matches!(action, A::Ui(Cmd::EpicAccount)));
            assert!(!a.rt.login.active());
            a.act(action, cx);
            assert!(a.rt.login.embedded(a.rt.egs.generation) && a.popup == D::None);
            a.login_action(Action::Back, cx);
            assert!(a.page == P::Game(0) && !a.rt.login.active() && !a.rt.egs.waiting);
            assert_eq!((a.scroll, a.target, a.history.len()), (84., 84., depth));

            // A play request without a grant still requires explicit confirmation.
            a.act(A::Run(0), cx);
            assert!(a.popup == D::Connect(Store::Epic) && !a.rt.login.active());
            a.act(A::Ui(Cmd::AddAccount(Store::Epic)), cx);
            assert!(a.rt.login.embedded(a.rt.egs.generation));
            a.login_action(Action::Back, cx);
            assert!(a.page == P::Game(0) && a.popup == D::None && !a.rt.login.active());
            assert_eq!((a.scroll, a.target, a.history.len()), (84., 84., depth));
            assert_eq!(a.studio.settings_tab, 2);
            assert!(a.rt.playing.is_empty() && a.rt.transfers.is_empty() && a.rt.opened.is_empty());
            a.go_back();
            assert!(a.page == P::Games && a.installed && a.query == "fort");
            assert_eq!(a.scroll, 330.);
        });
    }

    #[gpui::test]
    fn epic_cancel_during_play_invalidates_sign_in_and_restores_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            let (owner, _rx) = crate::accounts::epic::Epic::test_play_owner(11, "ns:item:game", false);
            a.rt.egs = owner;
            a.rt.profile_key = a.rt.selected_profile_key();
            a.begin_epic_login(cx);
            let pending = a.rt.egs.generation;
            assert!(a.rt.login.embedded(pending));
            a.rt.playing.insert("other".into());
            a.login_action(Action::Back, cx);
            assert!(!a.rt.login.active() && !a.rt.egs.waiting);
            assert_eq!(a.rt.egs.generation, 11);
            assert!(a.rt.egs.session.is_some() && a.rt.accounts.epic.is_empty());
            assert!(a.rt.playing.contains("other"));
            assert_eq!(a.rt.selected_profile_key(), a.rt.profile_key);
        });
    }

    #[gpui::test]
    fn epic_sign_in_keeps_settings_and_existing_prompts(cx: &mut TestAppContext) {
        use crate::view::home::GameAccess;

        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.rt.steam.id = Some(42);
            a.rt.profile_key = 42;
            a.act(A::Ui(Cmd::AddAccount(Store::Epic)), cx);
            let slot = a.rt.egs.generation;
            assert!(a.page == P::Settings && a.rt.login.embedded(slot));
            a.act(A::Ui(Cmd::AddAccount(Store::Epic)), cx);
            assert!(a.rt.login.embedded(slot));
            a.login_action(Action::Back, cx);
            assert!(a.page == P::Settings && !a.rt.login.active());
            assert_eq!(a.rt.steam.id, Some(42));
            a.act(A::Ui(Cmd::EpicAccount), cx);
            assert!(a.rt.login.embedded(a.rt.egs.generation));
            a.login_action(Action::Back, cx);
            assert!(a.page == P::Settings && !a.rt.login.active());

            a.games[0].sources = vec![Launch {
                target: Target::Epic("ns:item:game".into()),
                dir: "D:/Epic Games/Game".into(),
                bytes: 42,
            }];
            let prompt = |a: &Launcher, access| {
                assert!(matches!(
                    a.game_access_action(0, access),
                    Some(A::Show(D::Connect(Store::Epic)))
                ));
            };
            prompt(a, GameAccess::Missing(Store::Epic));
            a.rt.couch.active = true;
            prompt(a, GameAccess::SignIn(Store::Epic));
            a.rt.couch.active = false;
            a.games[0].sources.push(Launch {
                target: Target::Steam(42),
                dir: Default::default(),
                bytes: 0,
            });
            prompt(a, GameAccess::SignIn(Store::Epic));
        });
    }

    #[gpui::test]
    fn opening_the_form_is_local_and_cancel_does_not_unlink(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.demo = false;
            a.rt.test_welcome = true;
            a.rt.steam.id = Some(42);
            a.show_steam_login(Some(42), cx);
            a
        });
        ui.run_until_parked();
        ui.simulate_keystrokes("tab enter");
        app.update(ui, |a, _| {
            assert!(a.rt.login.step == Step::Password && a.rt.login.error.is_some());
            assert_eq!(a.rt.steam.id, Some(42));
            assert!(a.rt.opened.is_empty() && !a.rt.steam.busy);
        });
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| !a.rt.login.active() && a.rt.steam.id == Some(42)));
    }
    #[test]
    fn stale_results_cannot_change_the_new_prompt() {
        let mut state = Login::default();
        state.started(41, true);
        state.challenge(GuardKind::DeviceCode);
        assert!(state.step == Step::Device && state.fields.focused() == Field::Code);
        state.started(42, false);
        state.failed(41, "error");
        assert!(state.step == Step::Qr && state.error.is_none());
        state.epic(63);
        assert!(!state.browser(64) && state.embedded(63));
        assert!(state.browser(63) && !state.embedded(63));
        state.exchange(65);
        state.epic_error(63, "expired");
        state.finish_epic(63);
        assert!(state.step == Step::EpicExchange && state.error.is_none());
        state.finish_epic(65);
        assert!(!state.active());
    }
}
