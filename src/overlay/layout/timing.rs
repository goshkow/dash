use super::*;
use clock::{Command, Watch, PRESETS};

const AMBER: u32 = 0xffc980;

impl Panel {
    pub(in crate::overlay) fn time(&self, app: &Launcher, cx: &Context<Self>) -> Div {
        let clocks = clock::read(app, &self.session);
        let local = jiff::Zoned::now();
        let wall = format!(
            "{:02}:{:02}:{:02}",
            local.hour(),
            local.minute(),
            local.second()
        );
        let elapsed = clock::session_seconds(app, &self.session)
            .map(hms)
            .unwrap_or_else(|| "—".into());
        let label = if app.demo || app.rt.playing.contains(&self.session.uid) {
            "Текущий сеанс"
        } else {
            "В игре при открытом DASH"
        };
        let metric = |key: &'static str, text| {
            column()
                .flex_1()
                .gap(px(2.))
                .child(small(key))
                .child(title(text, 21., WHITE))
        };
        let info = row()
            .w_full()
            .flex_none()
            .px(px(12.))
            .py(px(4.))
            .gap(px(14.))
            .child(metric("Местное время", wall))
            .child(div().w(px(1.)).h(px(34.)).bg(rgb(0x3c3c3e)))
            .child(metric(label, elapsed));

        let now = Instant::now();
        let remaining = clocks.remaining(now);
        let done = remaining.is_zero();
        let mut presets = row().gap(px(5.));
        if clocks.can_select(now) {
            for minutes in PRESETS {
                presets = presets.child(filter(
                    ("minutes", minutes as usize),
                    format!("{minutes} мин"),
                    minutes == clocks.minutes,
                    Intent::Clock(Command::Select(minutes)),
                    cx,
                ));
            }
        } else {
            let state = if clocks.timer.running() {
                "Идёт отсчёт"
            } else {
                "На паузе"
            };
            presets = presets
                .h(px(28.))
                .child(small(format!("{state}  ·  {} мин", clocks.minutes)));
        }
        let timer = card()
            .child(
                row()
                    .justify_between()
                    .child(row().gap(px(7.)).child(icon("clock", 16.)).child(title(
                        "Таймер",
                        15.,
                        WHITE,
                    )))
                    .child(presets),
            )
            .child(meter(
                1. - remaining.as_secs_f32() / clocks.limit().as_secs_f32(),
            ))
            .child(controls(
                "timer",
                clocks.timer,
                remaining.as_secs_f64().ceil() as u64,
                done,
                Command::ToggleTimer,
                Command::ResetTimer,
                cx,
            ));
        let watch = card()
            .child(row().gap(px(7.)).child(icon("history", 16.)).child(title(
                "Секундомер",
                15.,
                WHITE,
            )))
            .child(controls(
                "watch",
                clocks.stopwatch,
                clocks.stopwatch.elapsed(now).as_secs(),
                false,
                Command::ToggleWatch,
                Command::ResetWatch,
                cx,
            ));

        column().flex_1().child(
            column()
                .flex_1()
                .gap(px(11.))
                .id("time-body")
                .track_scroll(&self.pad.time)
                .overflow_y_scroll()
                .child(info)
                .child(timer)
                .child(watch),
        )
    }
}

fn card() -> Div {
    column()
        .flex_none()
        .p(px(14.))
        .gap(px(11.))
        .bg(rgb(SURFACE))
        .rounded(px(13.))
}

fn controls(
    id: &'static str,
    watch: Watch,
    seconds: u64,
    done: bool,
    toggle: Command,
    reset: Command,
    cx: &Context<Panel>,
) -> Div {
    let (label, glyph) = if done {
        ("Ещё раз", "play")
    } else if watch.running() {
        ("Пауза", "pause")
    } else if watch.idle() {
        ("Старт", "play")
    } else {
        ("Продолжить", "play")
    };
    let color = if done {
        AMBER
    } else if watch.running() {
        GREEN
    } else {
        WHITE
    };
    let value = if done {
        title("Время вышло", 19., color)
    } else {
        title(hms(seconds), 24., color)
    };
    let primary = row()
        .gap(px(7.))
        .justify_center()
        .w(px(132.))
        .h(px(36.))
        .bg(rgb(PRIMARY))
        .child(icon(glyph, 13.))
        .child(title(label, 14., WHITE));
    let secondary = row()
        .justify_center()
        .h(px(36.))
        .px(px(9.))
        .child(title("Сбросить", 14., DIM));
    let bar = row()
        .w_full()
        .gap(px(6.))
        .child(value.flex_1())
        .child(button((id, 0usize), primary, Intent::Clock(toggle), cx));
    if watch.idle() {
        bar.child(secondary.opacity(0.5))
    } else {
        bar.child(button((id, 1usize), secondary, Intent::Clock(reset), cx))
    }
}

/// A separate non-activating DASH popup. System toasts in the Windows backend
/// register the application in the user's registry, which this feature avoids.
#[derive(Clone)]
enum Reminder {
    Timer(u8),
    Message(Instant, Shortcut),
    Call(alerts::CallNotice),
    Capture(Result<(u32, u32), &'static str>),
    Hidden,
}

impl Reminder {
    fn occupies_chat_slot(&self) -> bool {
        matches!(self, Self::Message(..) | Self::Call(_))
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn timers_and_captures_leave_the_chat_corner_available() {
    assert!(!Reminder::Timer(5).occupies_chat_slot());
    assert!(!Reminder::Capture(Ok((1920, 1080))).occupies_chat_slot());
    assert!(!Reminder::Hidden.occupies_chat_slot());
    assert!(Reminder::Message(Instant::now(), Shortcut::ShiftTab).occupies_chat_slot());
}

impl Render for Reminder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match self {
            Self::Timer(minutes) => reminder_card(
                "clock",
                AMBER,
                "Время вышло",
                format!("DASH   ·   Таймер на {minutes} мин"),
            ),
            Self::Message(_, shortcut) => message_card(*shortcut),
            Self::Call(call) => reminder_card(
                "phone",
                GREEN,
                "Входящий звонок",
                format!("{}   ·   Открыть оверлей для ответа", call.shortcut.label()),
            ),
            Self::Capture(Ok((w, h))) => reminder_card(
                "camera",
                GREEN,
                "Снимок сохранён",
                format!("DASH   ·   PNG   ·   {w} × {h}"),
            ),
            Self::Capture(Err(reason)) => {
                reminder_card("camera", DANGER_FG, "Снимок не сохранён", *reason)
            }
            Self::Hidden => div().size_full(),
        }
    }
}

fn reminder_card(
    symbol: &str,
    tint: u32,
    text: &'static str,
    detail: impl Into<SharedString>,
) -> Div {
    row()
        .size_full()
        .rounded(px(13.))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(0x464649))
        .font_family("Segoe UI")
        .gap(px(14.))
        .px(px(18.))
        .child(
            row_center(42.)
                .rounded(px(13.))
                .child(icon(symbol, 22.).text_color(rgb(tint))),
        )
        .child(
            column()
                .flex_1()
                .gap(px(3.))
                .child(title(text, 17., WHITE))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(15.))
                        .text_color(rgb(DIM))
                        .max_h(px(45.))
                        .overflow_hidden()
                        .child(detail.into()),
                ),
        )
}

pub(in crate::overlay) fn message_card(shortcut: Shortcut) -> Div {
    reminder_card(
        "chat",
        ACCENT,
        "Новое сообщение",
        format!("{}   ·   Открыть чат", shortcut.label()),
    )
}

pub(in crate::overlay) fn remind(game: Surface, minutes: u8, cx: &mut Cx) {
    show(game, Reminder::Timer(minutes), cx);
}

pub(in crate::overlay) fn notify_capture(
    foreground: Surface,
    result: Result<(u32, u32), &'static str>,
    cx: &mut Cx,
) {
    let previous = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Reminder>())
        .find(|popup| matches!(popup.read(cx), Ok(Reminder::Capture(_))));
    if let Some(popup) = previous {
        let _ = popup.update(cx, |_, window, _| window.remove_window());
    }
    show(foreground, Reminder::Capture(result), cx);
}

pub(in crate::overlay) fn notify_message(
    game: Surface,
    ticket: Instant,
    shortcut: Shortcut,
    cx: &mut Cx,
) -> bool {
    if cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Reminder>())
        .any(|popup| matches!(popup.read(cx), Ok(card) if card.occupies_chat_slot()))
    {
        return false;
    }
    show(game, Reminder::Message(ticket, shortcut), cx)
}

pub(in crate::overlay) fn notify_call(game: Surface, call: alerts::CallNotice, cx: &mut Cx) {
    // The bottom corner has only one slot. Timers and screenshots use the top.
    for popup in cx.windows().into_iter().filter_map(|w| w.downcast::<Reminder>()) {
        if matches!(popup.read(cx), Ok(card) if card.occupies_chat_slot()) {
            let _ = popup.update(cx, |_, window, _| window.remove_window());
        }
    }
    show(game, Reminder::Call(call), cx);
}

fn show(game: Surface, kind: Reminder, cx: &mut Cx) -> bool {
    let options = match kind {
        Reminder::Timer(_) | Reminder::Capture(_) => game.reminder_options(),
        Reminder::Message(..) | Reminder::Call(_) => game.message_options(),
        Reminder::Hidden => None,
    };
    let Some(options) = options else { return false };
    let owner = cx.weak_entity();
    let card = kind.clone();
    let opening = cx.open_window(options, move |window, cx| {
        let valid = Surface::make_passive(window)
            && match card {
                Reminder::Timer(_) | Reminder::Capture(_) => game.visible_foreground(),
                Reminder::Message(ticket, _) => {
                    ticket.elapsed() < alerts::OPEN_WITHIN
                        && owner.upgrade().is_some_and(|app| {
                            app.read(cx).overlay_alert_game(ticket, cx) == Some(game)
                        })
                }
                Reminder::Call(ref call) => owner
                    .upgrade()
                    .is_some_and(|app| call.current(app.read(cx), game, cx)),
                Reminder::Hidden => false,
            };
        if !valid {
            window.remove_window();
        }
        // GPUI draws once during creation even if removal was requested.
        cx.new(|_| if valid { card } else { Reminder::Hidden })
    });
    cx.spawn(async move |owner, cx| {
        if let Ok(popup) = opening.await {
            let start = Instant::now();
            // Opening can resolve even after validation requested removal.
            // A hidden or discarded popup must never redirect the next hotkey.
            let surface = popup
                .update(cx, |view, window, _| match view {
                    Reminder::Message(..) | Reminder::Call(_) => Surface::of(window),
                    _ => None,
                })
                .ok()
                .flatten();
            // End the hint on the same GPUI notification as an answer or
            // cancellation. The existing popup loop also covers lost Win32
            // focus, which doesn't necessarily notify the main DASH view.
            let _watch = if let Reminder::Call(call) = &kind {
                popup.update(cx, |_, window, cx| {
                    let app = owner.upgrade()?;
                    let call = call.clone();
                    Some(window.observe(&app, cx, move |app, window, cx| {
                        if !call.current(app.read(cx), game, cx) {
                            window.remove_window();
                        }
                    }))
                }).ok().flatten()
            } else {
                None
            };
            while matches!(kind, Reminder::Call(_)) || start.elapsed() < alerts::VISIBLE {
                let active = match kind {
                    Reminder::Timer(_) | Reminder::Capture(_) => game.visible_foreground(),
                    Reminder::Hidden => false,
                    Reminder::Call(ref call) => {
                        surface.is_some_and(Surface::visible)
                            && owner
                                .update(cx, |app, cx| call.current(app, game, cx))
                                .unwrap_or(false)
                    }
                    Reminder::Message(ticket, _) => {
                        surface.is_some_and(Surface::visible)
                            && owner
                                .update(cx, |app, cx| {
                                    if app.overlay_alert_game(ticket, cx) != Some(game) {
                                        return false;
                                    }
                                    app.overlay_message_shown(ticket, start, cx);
                                    true
                                })
                                .unwrap_or(false)
                    }
                };
                if !active {
                    break;
                }
                let interval = if matches!(kind, Reminder::Timer(_)) {
                    500
                } else {
                    200
                };
                cx.background_executor()
                    .timer(Duration::from_millis(interval))
                    .await;
            }
            let _ = popup.update(cx, |_, window, _| window.remove_window());
        }
        if let Reminder::Message(ticket, _) = kind {
            let _ = owner.update(cx, |app, cx| app.dismiss_overlay_alert(ticket, cx));
        }
    })
    .detach();
    true
}
