//! The call prompt exists only inside an already open overlay. Rendering
//! it never creates a window, switches games or starts the media engine.
use super::*;
use crate::voice::State as CallState;

use layout::{column, icon, row, small, title};

pub(super) fn bar_width(viewport: f32) -> f32 {
    // At 720 px keep 200 px per side for the timer and the return button.
    (viewport - 438.).clamp(276., 384.)
}

#[derive(Clone, Copy)]
enum Control {
    Mic(bool),
    Headphones(bool),
    End { live: bool },
}

fn duration_text(seconds: u64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

impl Panel {
    pub(super) fn active_call_strip(
        &self,
        app: &Launcher,
        width: f32,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !app.demo && !clock::attached(app, &self.session, self.game) {
            return None;
        }
        let call = app.overlay_call_for_game(&self.session.uid, cx);
        #[cfg(feature = "previews")]
        let call = call.or_else(|| {
            if !app.demo || std::env::var("DASH_PREVIEW_CALL").as_deref() != Ok("live") {
                return None;
            }
            let index = app
                .rt
                .contacts
                .iter()
                .position(|f| f.store == Store::Steam)?;
            let since = Instant::now().checked_sub(Duration::from_secs(83))?;
            Some((
                0,
                index,
                CallState::Live {
                    since,
                    muted: false,
                },
            ))
        });
        let Some((id, index, state)) = call else {
            let error = app.overlay_call_error()?;
            return Some(
                layout::row()
                    .w_full()
                    .h(px(52.))
                    .when(!self.workspace.active, |d| d.mb(px(8.)))
                    .flex_none()
                    .gap(px(10.))
                    .px(px(12.))
                    .rounded(px(11.))
                    .bg(rgb(layout::DANGER_BG))
                    .child(crate::messenger::headset(layout::DANGER_FG))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(13.))
                            .line_height(px(17.))
                            .text_color(rgb(layout::DANGER_FG))
                            .child(error),
                    ),
            );
        };
        let compact = width < 354.;
        let deafened = app.overlay_deafened(id, cx);
        let speaking = !deafened && app.overlay_speaking(id, cx);
        #[cfg(feature = "previews")]
        let speaking = speaking || (app.demo && id == 0);
        let (status, mute, accent) = match state {
            CallState::Starting => ("Соединение…".to_owned(), None, 0x9ccbff),
            CallState::Calling => ("Вызов…".to_owned(), None, 0x9ccbff),
            CallState::Live { since, muted } => {
                let timer = duration_text(since.elapsed().as_secs());
                let (label, tint) = if deafened {
                    ("Без звука", 0xffb5bc)
                } else if muted {
                    ("Микрофон выкл.", 0xffd18a)
                } else {
                    ("На связи", 0x7be6ad)
                };
                let text = if compact {
                    timer
                } else {
                    format!("{label}  ·  {timer}")
                };
                (text, Some(muted), tint)
            }
            _ => return None,
        };
        let side = if width < 290. { 32. } else { 36. };
        let button = |action: Control| {
            let (key, glyph, hint, bg, fg, hover) = match action {
                Control::Mic(true) => (
                    "voice-mic",
                    "mic",
                    "Выключить микрофон",
                    0x35373f,
                    WHITE,
                    0x484b55,
                ),
                Control::Mic(false) if deafened => (
                    "voice-mic",
                    "mic-off",
                    "Сначала верните звук в наушниках",
                    0x382a30,
                    0xe59a9f,
                    0x382a30,
                ),
                Control::Mic(false) => (
                    "voice-mic",
                    "mic-off",
                    "Включить микрофон",
                    0x532c34,
                    0xffa4ae,
                    0x673742,
                ),
                Control::Headphones(true) => (
                    "voice-headphones",
                    "headphones",
                    "Выключить звук звонка и микрофон",
                    0x35373f,
                    WHITE,
                    0x484b55,
                ),
                Control::Headphones(false) => (
                    "voice-headphones",
                    "headphones-off",
                    "Вернуть звук звонка",
                    0x532c34,
                    0xffa4ae,
                    0x673742,
                ),
                Control::End { live } => (
                    "voice-end",
                    "phone-end",
                    if live {
                        "Завершить звонок"
                    } else {
                        "Отменить вызов"
                    },
                    0xc53546,
                    WHITE,
                    0xe44759,
                ),
            };
            let disabled = deafened && matches!(action, Control::Mic(_));
            row()
                .id(key)
                .debug_selector(move || key.into())
                .role(Role::Button)
                .aria_label(hint)
                .size(px(side))
                .flex_none()
                .justify_center()
                .rounded_full()
                .bg(rgb(bg))
                .hover(move |d| d.bg(rgb(hover)))
                .tooltip(move |_, cx| cx.new(|_| workspace::DockTip(hint.into())).into())
                .child(icon(glyph, 18.).text_color(rgb(fg)))
                .when(!disabled, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
                            cx.stop_propagation();
                            if e.click_count() != 1 {
                                return;
                            }
                            match action {
                                Control::Mic(muted) => {
                                    panel.active_call_action(id, Some(muted), w, cx)
                                }
                                Control::Headphones(off) => {
                                    panel.active_call_deafen(id, off, w, cx)
                                }
                                Control::End { live } => {
                                    // A late Cancel must never hang up a call that was just answered.
                                    if panel.call_target(id, w, cx).is_some_and(|(_, state)| {
                                        live == matches!(state, CallState::Live { .. })
                                    }) {
                                        panel.active_call_action(id, None, w, cx);
                                    }
                                }
                            }
                        }))
                })
        };
        let identity = row()
            .id("voice-peer")
            .debug_selector(|| "voice-peer".into())
            .role(Role::Button)
            .aria_label(format!("Открыть чат · {}", app.friend_label(index)))
            .flex_1()
            .min_w_0()
            .h(px(42.))
            .gap(px(8.))
            .rounded(px(11.))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(0x32353b)))
            .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if e.click_count() == 1 {
                    panel.active_call_chat(id, w, cx);
                }
            }))
            .when(width >= 248., |d| {
                d.child(
                    row()
                        .size(px(38.))
                        .flex_none()
                        .rounded_full()
                        .justify_center()
                        .border_2()
                        // A quiet stream must not look like continuous speech.
                        .border_color(rgb(if speaking { 0x68e49e } else { 0x51535e }))
                        .child(app.avatar(index, 30., false)),
                )
            })
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(title(app.friend_label(index), 14., WHITE))
                    .child(small(status).text_color(rgb(accent)).text_size(px(12.))),
            );
        let mut bar = row()
            .debug_selector(|| "active-game-call".into())
            .w_full()
            .h(px(52.))
            .flex_none()
            .when(!self.workspace.active, |d| d.mb(px(8.)))
            .gap(px(6.))
            .px(px(7.))
            .border_1()
            .border_color(rgb(0x464850))
            .rounded(px(18.))
            .bg(rgba(0x1b1c22fc))
            .occlude()
            .child(identity);
        if let Some(muted) = mute {
            bar = bar
                .child(button(Control::Mic(!muted && !deafened)))
                .child(button(Control::Headphones(!deafened)));
        }
        let bar = bar.child(button(Control::End {
            live: mute.is_some(),
        }));
        if workspace::should_animate(app) {
            Some(
                div()
                    .w_full()
                    .flex_none()
                    .child(bar.relative().with_animation(
                        ("voice-strip", id),
                        Animation::new(Duration::from_millis(170)),
                        |d, p| {
                            let t = (1. - p).powi(3);
                            d.opacity(1. - t * 0.9).top(px(-5. * t))
                        },
                    )),
            )
        } else {
            Some(bar)
        }
    }

    fn call_target(&self, id: u64, w: &Window, cx: &App) -> Option<(usize, CallState)> {
        if !cfg!(any(test, feature = "previews"))
            && (!w.is_window_active()
                || !self.game.visible()
                || !Surface::of(w).is_some_and(Surface::visible_foreground))
        {
            return None;
        }
        let app = self.owner.read(cx);
        self.session.game(app)?;
        if !clock::attached(app, &self.session, self.game) {
            return None;
        }
        let (current, i, state) = app.overlay_call_for_game(&self.session.uid, cx)?;
        (current == id).then_some((i, state))
    }

    pub(super) fn active_call_chat(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some((i, _)) = self.call_target(id, w, cx) else {
            return;
        };
        let target = chat::Target::new(self.owner.read(cx), i);
        if self.workspace.active {
            self.activate(&Intent::OpenWin(workspace::Win::Friends), w, cx);
        } else if self.chat.dialog.is_none() {
            self.activate(&Intent::Tab(Tab::Friends), w, cx);
        }
        if let Some(dialog) = &self.chat.dialog {
            if dialog.target.peer != target.peer {
                self.switch_chat(dialog.ticket, &target, w, cx);
            }
        } else {
            self.open_chat(&target, w, cx);
        }
    }

    pub(super) fn active_call_deafen(
        &mut self,
        id: u64,
        off: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.call_target(id, w, cx),
            Some((_, CallState::Live { .. }))
        ) && self.owner.read(cx).overlay_deafened(id, cx) != off
            && Launcher::deafen_overlay_call(&self.owner, id, off, cx)
        {
            cx.notify();
        }
    }

    pub(super) fn active_call_action(
        &mut self,
        id: u64,
        mute: Option<bool>,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, state)) = self.call_target(id, w, cx) else {
            return;
        };
        if let Some(next) = mute {
            if self.owner.read(cx).overlay_deafened(id, cx)
                || !matches!(state, CallState::Live {muted, ..} if muted != next)
            {
                return;
            }
        }
        if Launcher::control_overlay_call(&self.owner, id, mute, cx) {
            cx.notify();
        }
    }

    pub(super) fn call_banner(
        &self,
        app: &Launcher,
        width: f32,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (index, token) = app.incoming_alert()?;
        if !app.demo && !clock::attached(app, &self.session, self.game) {
            return None;
        }
        let compact = width < 360.;
        let card_w = (width - 24.).clamp(206., 364.);
        let button = |answer: bool| {
            let (id, name, symbol, bg, hover) = if answer {
                ("call-answer", "Ответить", "phone", 0x18784f, 0x208c5e)
            } else {
                ("call-decline", "Отклонить", "phone-end", 0xb93146, 0xdf4659)
            };
            row()
                .id(id)
                .role(Role::Button)
                .aria_label(name)
                .debug_selector(move || id.into())
                .gap(px(7.))
                .justify_center()
                .rounded(px(13.))
                .flex_1()
                .min_w_0()
                .h(px(42.))
                .bg(rgb(bg))
                .hover(move |d| d.bg(rgb(hover)))
                .cursor_pointer()
                .child(icon(symbol, 18.))
                .when(card_w >= 285., |d| d.child(title(name, 14., WHITE)))
                .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
                    cx.stop_propagation();
                    if e.click_count() == 1 {
                        panel.reply_to_call(token, answer, w, cx);
                    }
                }))
        };
        let name = app.friend_label(index);
        let card = column()
            .id(format!("overlay-ring-{token}"))
            .debug_selector(|| "overlay-incoming-call".into())
            .role(Role::Alert)
            .aria_label(format!("Входящий звонок Steam · {name}"))
            .aria_description("При ответе DASH включит микрофон")
            .absolute()
            .right(px(12.))
            .top(px(if self.workspace.active { 80. } else { 52. }))
            .w(px(card_w))
            .p(px(15.))
            .gap(px(13.))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .border_1()
            .border_color(rgb(0x484b55))
            .rounded(px(20.))
            .bg(rgba(0x1b1c22fe))
            .shadow_lg()
            .child(
                row()
                    .w_full()
                    .gap(px(13.))
                    .child(
                        row()
                            .size(px(52.))
                            .flex_none()
                            .rounded_full()
                            .justify_center()
                            .border_2()
                            .border_color(rgb(0x68dba6))
                            .child(app.avatar(index, 44., false)),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                small(if compact {
                                    "Звонок Steam"
                                } else {
                                    "Входящий звонок Steam"
                                })
                                .text_color(rgb(0x81e8b6)),
                            )
                            .child(title(name, 18., WHITE)),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(rgb(layout::SOFT))
                    .child("При ответе DASH включит микрофон."),
            )
            .child(
                row()
                    .w_full()
                    .gap(px(10.))
                    .child(button(false))
                    .child(button(true)),
            );
        Some(if workspace::should_animate(app) {
            card.with_animation(
                ("ring", token),
                Animation::new(Duration::from_millis(170)),
                |d, p| {
                    let t = (1. - p).powi(3);
                    d.opacity(1. - t).right(px(12. - 10. * t))
                },
            )
            .into_any_element()
        } else {
            card.into_any_element()
        })
    }

    pub(super) fn reply_to_call(
        &mut self,
        token: u64,
        accept: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cfg!(any(test, feature = "previews"))
            && (!w.is_window_active()
                || !self.game.visible()
                || !Surface::of(w).is_some_and(Surface::visible_foreground))
        {
            return;
        }
        let handled = self.owner.update(cx, |app, cx| {
            let Some((index, current)) = app.incoming_alert() else {
                return false;
            };
            if self.session.game(app).is_none()
                || !clock::attached(app, &self.session, self.game)
                || current != token
            {
                return false;
            }
            if !accept {
                return app.reply_incoming(token, false, cx);
            }
            app.connect_overlay_call(app.peer(index), &self.session.uid, Some(token), cx)
                .is_ok()
        });
        // The global controls are already visible. Keep the current guide,
        // conversation and keyboard focus intact while answering.
        if !handled {
            return;
        }
        cx.notify();
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::{Launcher, Panel, Session, Store, Surface};
    use crate::runtime;
    use gpui::{point, prelude::*, px, size, Modifiers};
    use std::time::Instant;

    #[test]
    fn overlay_call_layout_keeps_controls_clear_of_game_actions() {
        for viewport in [720., 768., 1024., 1280., 1366., 1920., 3840.] {
            let middle = super::bar_width(viewport);
            let edge = (viewport * 0.019).round().clamp(16., 36.);
            let remaining = (viewport - middle) / 2. - edge;
            assert!(remaining >= if viewport < 1390. { 195. } else { 398. });
            assert!(middle >= 276. && middle <= 456.);
        }
        assert_eq!(super::duration_text(72), "01:12");
        assert_eq!(super::duration_text(3601), "1:00:01");
    }

    #[gpui::test]
    fn stale_click_is_ignored_and_answer_keeps_the_game_in_front(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let (session, index) = owner.update(cx, |app, _| {
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            let i = app
                .rt
                .contacts
                .iter()
                .position(|f| f.store == Store::Steam)
                .unwrap();
            app.rt.contacts[i].id = 41;
            (
                Session {
                    profile: app.rt.profile_key,
                    uid: app.games[0].uid.clone(),
                    store: Store::Steam,
                },
                i,
            )
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(400.)));
        let ring = |app: &mut Launcher, cx: &mut gpui::Context<Launcher>| {
            let token = app.preview_incoming(index);
            cx.notify();
            token
        };
        let stale = owner.update(ui, ring);
        let current = owner.update(ui, ring);
        assert_ne!(stale, current);
        let handle = ui.update(|w, cx| {
            panel.update(cx, |panel, cx| {
                panel.reply_to_call(stale, true, w, cx);
                panel.session.profile ^= 1;
                panel.reply_to_call(current, false, w, cx);
                panel.session.profile ^= 1;
            });
            w.window_handle().downcast::<Panel>().unwrap()
        });
        assert_eq!(
            owner.read_with(ui, |a, _| a.incoming_alert()),
            Some((index, current))
        );
        ui.run_until_parked();
        ui.simulate_click(point(px(181.), px(181.)), Modifiers::default());
        assert!(owner.read_with(ui, |a, _| a.incoming_alert().is_none()));
        assert!(handle.update(ui, |_, _, _| ()).is_ok());

        owner.update(ui, ring);
        ui.run_until_parked();
        ui.simulate_click(point(px(355.), px(181.)), Modifiers::default());
        assert!(handle.update(cx, |_, _, _| ()).is_ok());
        assert!(owner.read_with(cx, |a, _| a.incoming_alert().is_none()));
        cx.update(|cx| {
            let (id, i, _) = owner.read(cx).overlay_steam_call(cx).unwrap();
            assert_eq!(i, index);
            assert!(Launcher::control_overlay_call(&owner, id, Some(true), cx));
            assert!(Launcher::control_overlay_call(&owner, id, None, cx));
            assert!(!Launcher::control_overlay_call(&owner, id, Some(false), cx));
        });
        cx.run_until_parked();
        assert!(owner.read_with(cx, |a, cx| a.overlay_steam_call(cx).is_none()));
    }
}
