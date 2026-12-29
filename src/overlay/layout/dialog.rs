use super::*;
use crate::accounts::epic_chat::MAX_CHARS;
use crate::messenger::epic::{self, Status};
use chat::{
    lobby::{Action as LobbyAction, State as Invitation},
    Command, Dialog,
};

const WARNING: u32 = 0xffc28d;
const MESSAGE_WIDTH: f32 = 0.86;

pub(super) struct HeaderHint(pub(super) SharedString);

impl Render for HeaderHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(8.))
            .max_w(px(256.))
            .rounded(px(9.))
            .bg(rgb(HOVER))
            .text_size(px(13.))
            .text_color(rgb(WHITE))
            .shadow_md()
            .child(self.0.clone())
    }
}

fn notifications(app: &Launcher, dialog: &Dialog, cx: &Context<Panel>) -> Option<Stateful<Div>> {
    let target = dialog.target.clone();
    let slot = target.slot;
    let crate::social_actions::Action::Mute(change) = app.friend_mute_action(slot)? else {
        return None;
    };
    let (symbol, hint) = app.notification_icon(slot);
    let ticket = dialog.ticket;
    Some(
        row()
            .flex_none()
            .size(px(36.))
            .justify_center()
            .rounded(px(9.))
            .bg(rgb(SURFACE))
            .child(icon(symbol, 18.).text_color(rgb(if app.friend_muted(slot) {
                DIM
            } else {
                WHITE
            })))
            .debug_selector(|| "dialog-notifications".into())
            .id(format!(
                "overlay-notify-{ticket}-{}",
                app.friend_stars_version()
            ))
            .role(Role::Button)
            .aria_label(format!("{hint} · {}", app.friend_label(slot)))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(HOVER)))
            .active(|style| style.bg(rgb(0x3d3d3d)))
            .tooltip(move |_, cx| cx.new(|_| HeaderHint(hint.into())).into())
            .on_click(cx.listener(move |panel, event: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if event.click_count() == 1 {
                    panel.toggle_chat_notifications(ticket, &target, change, w, cx);
                }
            })),
    )
}

fn voice_button(dialog: &Dialog, wide: bool, cx: &Context<Panel>) -> Stateful<Div> {
    let hint = "Позвонить через Steam";
    button(
        "dialog-call",
        row()
            .h(px(36.))
            .flex_none()
            .justify_center()
            .bg(rgb(0x23392e))
            .when(!wide, |d| d.w(px(36.)))
            .child(icon("phone", 19.).text_color(rgb(0x94e6b6)))
            .when(wide, |d| {
                d.gap(px(7.))
                    .px(px(11.))
                    .child(title("Позвонить", 13., 0xc3f5d6))
            }),
        Intent::Dialog(dialog.ticket, Command::Call),
        cx,
    )
    .role(Role::Button)
    .aria_label(hint)
    .debug_selector(|| "dialog-call".into())
    .tooltip(move |_, cx| cx.new(|_| HeaderHint(hint.into())).into())
}

struct CallLayout {
    compact: bool,
    width: f32,
    padding: f32,
    gap: f32,
    avatar: f32,
    button: f32,
}

impl CallLayout {
    fn new(width: f32, height: f32) -> Self {
        let compact = height < 320. || width < 288.;
        let (padding, gap, avatar, button) = if height < 136. {
            (4., 4., 32., 32.)
        } else if height < 185. || width < 260. {
            (8., 6., 42., 38.)
        } else if compact {
            (14., 12., 42., 38.)
        } else {
            (20., 18., 80., 44.)
        };
        Self {
            compact,
            width: width.min(360.),
            padding,
            gap,
            avatar,
            button,
        }
    }

    fn inner(&self) -> f32 {
        self.width - 2. * (self.padding + 1.)
    }

    fn launch_width(&self) -> f32 {
        (self.inner() * 0.56).round()
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn outgoing_call_keeps_microphone_notice_and_two_actions_in_view() {
    for width in [216., 260., 288., 300., 330., 430., 710.] {
        for height in [106., 136., 170., 185., 236., 274., 320., 560.] {
            let l = CallLayout::new(width, height);
            assert!(l.width <= width);
            assert!(l.inner() - l.launch_width() - 8. >= 72.);
            assert!(l.launch_width() >= if l.inner() >= 202. { 112. } else { 88. });
            let person = if l.compact {
                l.avatar
            } else {
                // Service caption, framed avatar, display name and two gaps.
                18. + l.avatar + 12. + 29. + 24.
            };
            let content = person + 18. + l.button + 2. * l.gap;
            assert!(content + 2. * (l.padding + 1.) <= height);
        }
    }
}

fn confirm_call(
    app: &Launcher,
    dialog: &Dialog,
    started: Instant,
    width: f32,
    height: f32,
    cx: &Context<Panel>,
) -> Div {
    let ticket = dialog.ticket;
    let i = dialog.target.slot;
    let layout = CallLayout::new(width, height);
    let name = app.friend_label(i);
    let caption = row()
        .gap(px(6.))
        .child(icon("steam", 14.).text_color(rgb(SOFT)))
        .child(small("Звонок через Steam").text_color(rgb(SOFT)));
    let avatar = app.avatar(i, layout.avatar, false);
    let heading = title(name.clone(), if layout.compact { 17. } else { 21. }, WHITE)
        .max_w_full()
        .min_w_0();
    let person = if layout.compact {
        row()
            .w_full()
            .gap(px(12.))
            .child(avatar)
            .child(
                column()
                    .flex_1()
                    .when(layout.avatar >= 42., |d| d.child(caption))
                    .child(heading),
            )
    } else {
        column()
            .w_full()
            .items_center()
            .gap(px(12.))
            .child(caption)
            .child(
                row()
                    .size(px(layout.avatar + 12.))
                    .rounded_full()
                    .justify_center()
                    .border_1()
                    .border_color(rgb(0x49705c))
                    .bg(rgb(0x26382e))
                    .child(avatar),
            )
            .child(heading)
    };
    let consent = row()
        .w_full()
        .justify_center()
        .gap(px(7.))
        .when(layout.inner() >= 250., |d| {
            d.child(icon("mic", 16.).text_color(rgb(SOFT)))
        })
        .child(
            small(if layout.inner() < 228. {
                "Включится микрофон."
            } else {
                "При звонке включится микрофон."
            })
            .text_color(rgb(SOFT)),
        );
    let cancel = button_rounded(
        "overlay-cancel-call",
        row()
            .h(px(layout.button))
            .flex_1()
            .min_w_0()
            .justify_center()
            .bg(rgb(0x34363a))
            .child(title("Отмена", 14., WHITE)),
        12.,
        Intent::Dialog(ticket, Command::CancelCall(started)),
        cx,
    )
    .role(Role::Button)
    .aria_label("Отменить звонок")
    .debug_selector(|| "overlay-cancel-call".into());
    let launch = row()
        .id(format!("overlay-start-call-{ticket}"))
        .debug_selector(|| "overlay-start-call".into())
        .role(Role::Button)
        .aria_label(format!("Позвонить через Steam и включить микрофон · {name}"))
        .justify_center()
        .gap(px(7.))
        .h(px(layout.button))
        .w(px(layout.launch_width()))
        .flex_none()
        .bg(rgb(0x93e2ac))
        .rounded(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0xaaf2c1)))
        .active(|s| s.bg(rgb(0x7acc98)))
        .when(layout.inner() >= 202., |d| {
            d.child(icon("phone", 18.).text_color(rgb(0x102619)))
        })
        .child(title("Позвонить", 14., 0x102619))
        .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
            cx.stop_propagation();
            if e.click_count() == 1 {
                panel.dialog_command(ticket, Command::ConfirmCall(started), w, cx);
            }
        }));
    column()
        .flex_1()
        .w_full()
        .overflow_hidden()
        .items_center()
        .justify_center()
        .child(
            column()
                .debug_selector(|| "overlay-call-prompt".into())
                .w(px(layout.width))
                .max_w_full()
                .p(px(layout.padding))
                .gap(px(layout.gap))
                .rounded(px(18.))
                .border_1()
                .border_color(rgb(0x35383b))
                .bg(rgb(0x202124))
                .items_center()
                .child(person)
                .child(consent)
                .child(row().w_full().gap(px(8.)).child(cancel).child(launch)),
        )
}

fn message(
    app: &Launcher,
    dialog: &Dialog,
    playing: Option<usize>,
    n: usize,
    width: f32,
    zone: &jiff::tz::TimeZone,
    today: jiff::civil::Date,
    cx: &Context<Panel>,
) -> Div {
    if dialog.target.peer.0 == Store::Epic {
        let Some(history) = &dialog.epic else {
            return div();
        };
        if n == 0 {
            // Keep the list and the header height stable while a page arrives.
            let head = row().w_full().h(px(38.)).justify_center();
            if let Some(filtered) = history.more() {
                let label = if filtered {
                    "Ещё с фильтрами Epic"
                } else {
                    "Предыдущие сообщения"
                };
                return head.child(button(
                    if filtered {
                        "epic-earlier-filtered"
                    } else {
                        "epic-earlier"
                    },
                    row()
                        .h(px(29.))
                        .px(px(10.))
                        .child(title(label, 13., ACCENT)),
                    Intent::Dialog(dialog.ticket, Command::EpicEarlier { filtered }),
                    cx,
                ));
            }
            return head.child(small(if matches!(&history.status, Status::Loading(_)) {
                "Загружаем сообщения…"
            } else if history.rows.is_empty() {
                "Здесь пока нет сообщений"
            } else {
                "Последние сообщения"
            }));
        }
        let Some(m) = history.rows.get(n - 1) else {
            return div();
        };
        let divider = local_date(m.timestamp, zone).filter(|date| {
            let prev = n
                .checked_sub(2)
                .and_then(|i| history.rows.get(i))
                .and_then(|p| local_date(p.timestamp, zone));
            prev != Some(*date)
        });
        // Epic messages are plain text. Steam-specific markup must never
        // construct an invitation or a clickable action in an Epic dialog.
        return with_date(
            divider,
            today,
            bubble(&m.text, m.sent, stamp(m.timestamp, zone, today)),
        );
    }
    let thread = &dialog.thread;
    if n == 0 {
        // Keep the first row's height fixed so prepending a page preserves the anchor.
        let head = row().w_full().h(px(38.)).justify_center();
        return if dialog.page.is_some() {
            head.child(small("Загружаем историю…"))
        } else if thread.more || thread.error.is_some() {
            let label = thread.error.map_or_else(
                || "Загрузить предыдущие".to_owned(),
                |why| format!("{why} · Повторить"),
            );
            head.child(button(
                "earlier",
                row().h(px(29.)).px(px(10.)).child(title(
                    label,
                    13.,
                    if thread.error.is_some() {
                        WARNING
                    } else {
                        ACCENT
                    },
                )),
                Intent::Dialog(dialog.ticket, Command::Older),
                cx,
            ))
        } else if thread.rows.is_empty() {
            head.child(small("Здесь пока нет сообщений"))
        } else {
            head
        };
    }
    let Some(m) = thread
        .rows
        .get(n - 1)
        .filter(|m| m.steamid == dialog.target.peer.1)
    else {
        return div();
    };
    let stamp = stamp(m.timestamp as u64, zone, today);
    let divider = local_date(m.timestamp as u64, zone).filter(|date| {
        let prev = n
            .checked_sub(2)
            .and_then(|i| thread.rows.get(i))
            .and_then(|p| local_date(p.timestamp as u64, zone));
        prev != Some(*date)
    });
    let card_width = (width * MESSAGE_WIDTH).floor();
    if let Some(card) = crate::messenger::compact_invite(
        app,
        m,
        card_width,
        1.,
        stamp.as_deref().map(invite_clock),
    ) {
        let join = playing
            .filter(|_| dialog.invite.can_check())
            .and_then(|i| app.overlay_join_target(i, dialog.target.peer.1, m));
        let join_button = || {
            row()
                .absolute()
                .bottom(px(9.))
                .right(px(10.))
                .max_w(px((card_width - 76.).max(0.)))
                .px(px(11.))
                .h(px(30.))
                .gap(px(7.))
                .bg(rgb(PRIMARY))
                .child(icon("steam", 15.))
                .child(title(
                    if width >= 364. {
                        "Присоединиться через Steam"
                    } else {
                        "Войти в лобби"
                    },
                    13.,
                    WHITE,
                ))
        };
        let card = if let Some(lobby) = join {
            let stamp = (m.timestamp, m.ordinal);
            card.child(
                button(
                    format!(
                        "join-{}-{}-{}-{}",
                        dialog.ticket,
                        m.timestamp,
                        m.ordinal,
                        lobby.id()
                    ),
                    join_button(),
                    Intent::Dialog(
                        dialog.ticket,
                        Command::Lobby(LobbyAction::Join(stamp, lobby)),
                    ),
                    cx,
                )
                .role(Role::Button)
                .aria_label("Присоединиться через Steam"),
            )
        } else {
            #[cfg(feature = "previews")]
            let card = card.when(
                app.demo && app.snapshot.as_deref() == Some("overlay-join"),
                |c| c.child(join_button().rounded(px(9.))),
            );
            card
        };
        return with_date(divider, today, message_line(m.from_local).child(card));
    }
    with_date(divider, today, bubble(&m.message, m.from_local, stamp))
}

fn local_date(timestamp: u64, zone: &jiff::tz::TimeZone) -> Option<jiff::civil::Date> {
    if timestamp == 0 {
        return None;
    }
    jiff::Timestamp::from_second(timestamp.try_into().ok()?)
        .ok()
        .map(|t| t.to_zoned(zone.clone()).date())
}

fn with_date(date: Option<jiff::civil::Date>, today: jiff::civil::Date, row_el: Div) -> Div {
    match date {
        Some(d) => column()
            .w_full()
            .child(crate::messenger::date_divider(d, today))
            .child(row_el),
        None => row_el,
    }
}

fn stamp(timestamp: u64, zone: &jiff::tz::TimeZone, today: jiff::civil::Date) -> Option<String> {
    jiff::Timestamp::from_second(timestamp.try_into().ok()?)
        .ok()
        .filter(|_| timestamp != 0)
        .map(|t| t.to_zoned(zone.clone()))
        .map(|t| {
            t.strftime(if t.date() == today {
                "%H:%M"
            } else {
                "%d.%m.%Y   %H:%M"
            })
            .to_string()
        })
}

// A divider already labels the day. An invitation can still be actionable
// just after midnight, when the full date would collide with the join button.
fn invite_clock(stamp: &str) -> String {
    stamp.rsplit_once(' ').map_or(stamp, |(_, time)| time).to_owned()
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn invitation_clock_keeps_space_for_join_across_midnight() {
    let today = jiff::civil::date(1970, 1, 2);
    for (timestamp, clock) in [(86_340, "23:59"), (86_460, "00:01")] {
        let label = stamp(timestamp, &jiff::tz::TimeZone::UTC, today).unwrap();
        assert_eq!(invite_clock(&label), clock);
    }
}

fn message_line(sent: bool) -> Div {
    row().w_full().pb(px(7.)).when(sent, |d| d.justify_end())
}

fn bubble(text: &str, sent: bool, stamp: Option<String>) -> Div {
    let body = div()
        .text_size(px(15.))
        .line_height(px(20.))
        .text_color(rgb(WHITE))
        .child(text.to_owned());
    let bg = if sent { SENT_BUBBLE } else { SURFACE };
    let time_color = if sent { SOFT } else { DIM };
    message_line(sent).child(crate::messenger::chat_bubble(
        body,
        bg,
        relative(MESSAGE_WIDTH),
        stamp.map(|time| (time, time_color)),
    ))
}

fn epic_loading() -> Div {
    let mut list = column()
        .w_full()
        .flex_1()
        .overflow_hidden()
        .justify_end()
        .debug_selector(|| "overlay-epic-loading".into());
    // Keep the composer and Esc reachable even in a short game window.
    for (sent, width, line) in [(false, 0.61, 0.74), (true, 0.49, 0.71), (false, 0.76, 0.83)] {
        let tint = if sent { 0x4a4a4a } else { BORDER };
        let bubble = column()
            .w(relative(width))
            .h(relative(0.84))
            .justify_center()
            .overflow_hidden()
            .rounded(px(13.))
            .bg(rgb(if sent { SELECTED } else { SURFACE }))
            .px(px(13.))
            .gap(px(4.))
            .child(
                div()
                    .w(relative(line))
                    .h(px(7.))
                    .rounded_full()
                    .bg(rgb(tint)),
            )
            .child(
                row()
                    .justify_end()
                    .child(div().w(px(32.)).h(px(4.)).rounded_full().bg(rgb(tint))),
            );
        list = list.child(
            row()
                .w_full()
                .flex_1()
                .min_h_0()
                .max_h(px(48.))
                .when(sent, |d| d.justify_end())
                .child(bubble),
        );
    }
    list
}

fn epic_prompt(dialog: &Dialog, available: bool, height: f32, cx: &Context<Panel>) -> Option<Div> {
    let filtered = dialog.needs_filter();
    let (heading, detail, action) = match dialog.epic.as_ref().map(|h| &h.status) {
        Some(Status::Ready | Status::Polling(_) | Status::Sending(_)) => return None,
        Some(Status::Loading(_)) if dialog.epic.as_ref().is_some_and(|h| !h.rows.is_empty()) => return None,
        Some(Status::Loading(_)) => return Some(epic_loading()),
        Some(Status::Unavailable(reason)) if filtered => (
            "Фильтры чата Epic", *reason, Some("Показать с фильтрами Epic"),
        ),
        Some(Status::Unavailable(reason)) => (
            "Переписка недоступна", *reason, Some("Повторить"),
        ),
        Some(Status::Unconfirmed(reason)) => (
            "Проверьте отправку", *reason, Some("Обновить переписку"),
        ),
        None if !available => (
            "Чат Epic Games", "Подключите Epic Games и дождитесь обновления списка друзей.", None,
        ),
        None => (
            "Чат Epic Games",
            "Загрузите недавние сообщения, чтобы писать другу прямо во время игры. История останется в памяти до закрытия чата.",
            Some("Загрузить переписку"),
        ),
    };
    let card = column()
        .w_full()
        .max_w(px(358.))
        .flex_none()
        .gap(px(if height < 375. { 6. } else { 12. }))
        .p(px(if height < 375. { 10. } else { 18. }))
        .bg(rgb(SURFACE))
        .rounded(px(15.))
        .child(
            row()
                .gap(px(10.))
                .child(icon("epic", 22.))
                .child(title(heading, 16., WHITE)),
        )
        .child(
            div()
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(rgb(DIM))
                .child(detail),
        )
        .when_some(action.filter(|_| available), |d, label| {
            d.child(
                button(
                    if filtered {
                        "epic-filter-consent"
                    } else {
                        "epic-request"
                    },
                    row()
                        .w_full()
                        .h(px(36.))
                        .justify_center()
                        .bg(rgb(PRIMARY))
                        .child(title(label, 14., WHITE)),
                    Intent::Dialog(dialog.ticket, Command::EpicHistory { filtered }),
                    cx,
                )
                .debug_selector(|| "overlay-epic-request".into()),
            )
        });
    Some(
        column().w_full().flex_1().overflow_hidden().child(
            column()
                .id(("overlay-epic-prompt", dialog.ticket))
                .size_full()
                .items_center()
                .overflow_y_scroll()
                .when(height >= 440., |d| d.justify_center())
                .child(card),
        ),
    )
}

fn epic_status(dialog: &Dialog, cx: &Context<Panel>) -> Div {
    let h = dialog.epic.as_ref();
    let (label, color) = if let Some(hint) = dialog.hint {
        (hint, WARNING)
    } else if h.is_some_and(epic::History::stale) {
        ("Связь прервана", WARNING)
    } else if h.is_some_and(|h| matches!(&h.status, Status::Sending(_))) {
        ("Отправляем…", ACCENT)
    } else if h.is_some_and(|h| matches!(&h.status, Status::Loading(_))) {
        ("Загружаем сообщения…", ACCENT)
    } else if dialog.epic_ready() {
        ("Enter для отправки", DIM)
    } else {
        ("Черновик", DIM)
    };
    row()
        .w_full()
        .h(px(33.))
        .gap(px(8.))
        .flex_none()
        .child(small(label).flex_1().min_w_0().text_color(rgb(color)))
        .when(dialog.epic_ready(), |d| {
            d.child(button(
                "epic-refresh",
                row()
                    .h(px(27.))
                    .px(px(6.))
                    .gap(px(5.))
                    .child(icon("refresh", 13.).text_color(rgb(ACCENT)))
                    .child(title("Обновить · F5", 13., ACCENT)),
                Intent::Dialog(dialog.ticket, Command::EpicHistory { filtered: false }),
                cx,
            ))
        })
        .child(
            small(format!(
                "{} / {MAX_CHARS}",
                dialog.draft.editor.text.trim().encode_utf16().count()
            ))
            .flex_none(),
        )
}

fn status(app: &Launcher, dialog: &Dialog, available: bool, cx: &Context<Panel>) -> Div {
    let pending = app.pending_message(dialog.target.peer);
    let mut line = row().w_full().h(px(33.)).gap(px(7.)).flex_none();
    let (label, action, color) = if let Some(item) = pending {
        if let Some(error) = item.error {
            (error, Some(("Вернуть текст", Command::Restore)), WARNING)
        } else {
            ("Отправляем…", None, DIM)
        }
    } else if !available {
        (
            "Чат Steam недоступен. Проверьте подключение.",
            None,
            WARNING,
        )
    } else if !dialog.draft.others.is_empty() {
        (
            "Сохранён ещё один черновик",
            Some(("Показать", Command::Swap)),
            ACCENT,
        )
    } else if let Some(hint) = dialog.hint {
        (hint, None, WARNING)
    } else if dialog.thread.read_error {
        (
            "Не удалось отметить прочитанным",
            Some(("Повторить", Command::RetryRead)),
            WARNING,
        )
    } else if app.peer_typing(dialog.target.peer) {
        ("Собеседник печатает…", None, ACCENT)
    } else {
        ("Enter для отправки", None, DIM)
    };
    line = line.child(small(label).flex_1().min_w_0().text_color(rgb(color)));
    if let Some((caption, command)) = action {
        line.child(button(
            "dialog-recover",
            row()
                .flex_none()
                .h(px(28.))
                .px(px(8.))
                .child(title(caption, 13., ACCENT)),
            Intent::Dialog(dialog.ticket, command),
            cx,
        ))
    } else {
        line.child(
            small(format!(
                "{} / 512",
                dialog.draft.editor.text.chars().count()
            ))
            .flex_none(),
        )
    }
}

fn input(
    dialog: &Dialog,
    enabled: bool,
    invite: bool,
    width: f32,
    focused: bool,
    cx: &Context<Panel>,
) -> Div {
    let ticket = dialog.ticket;
    let editor = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(if focused { 0x585858 } else { BORDER }))
        .rounded(px(12.))
        .px(px(12.))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |panel, e: &MouseDownEvent, w, cx| {
                panel.dialog_command(
                    ticket,
                    Command::Place(e.position.x, e.modifiers.shift),
                    w,
                    cx,
                );
            }),
        )
        .child(dialog.draft.editor.field("Сообщение…", focused, 15.));
    let compact = width < if invite { 384. } else { 314. };
    let send = row()
        .justify_center()
        .flex_none()
        .w(px(if compact { 42. } else { 100. }))
        .h_full()
        .rounded(px(12.))
        .bg(rgb(if enabled { WHITE } else { 0x343434 }))
        .when(compact, |d| {
            d.child(icon("up", 19.).text_color(rgb(if enabled { BG } else { DIM })))
        })
        .when(!compact, |d| {
            d.child(title("Отправить", 14., if enabled { BG } else { DIM }))
        });
    let bar = row()
        .h(px(42.))
        .w_full()
        .gap(px(9.))
        .flex_none()
        .debug_selector(|| "overlay-chat-input".into())
        .when(invite, |b| {
            b.child(
                button(
                    "dialog-invite",
                    row()
                        .flex_none()
                        .h_full()
                        .gap(px(6.))
                        .px(px(10.))
                        .bg(rgb(SELECTED))
                        .child(icon("game", 17.).text_color(rgb(ACCENT)))
                        .when(width >= 343., |d| d.child(title("В игру", 14., ACCENT))),
                    Intent::Dialog(ticket, Command::Lobby(LobbyAction::Check)),
                    cx,
                )
                .role(Role::Button)
                .aria_label("Пригласить в игру")
                .tooltip(|_, cx| {
                    cx.new(|_| HeaderHint("Пригласить в игру · Ctrl I".into()))
                        .into()
                }),
            )
        })
        .child(editor);
    if enabled {
        let action = Intent::Dialog(ticket, Command::Send(dialog.revision));
        bar.child(
            send.id(format!("dialog-send-{ticket}-{}", dialog.revision))
                .role(Role::Button)
                .aria_label("Отправить сообщение")
                .debug_selector(|| "overlay-chat-send".into())
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0xdcdcdc)))
                .active(|s| s.bg(rgb(0xc8c8c8)))
                .on_click(
                    cx.listener(move |panel, _, window, cx| panel.activate(&action, window, cx)),
                ),
        )
    } else {
        bar.child(send)
    }
}

fn invitation(
    app: &Launcher,
    dialog: &Dialog,
    game: &Game,
    height: f32,
    cx: &Context<Panel>,
) -> Option<Div> {
    let ticket = dialog.ticket;
    let dismiss = |t| {
        button(
            "invite-cancel",
            row().h(px(30.)).px(px(9.)).child(small("Отмена")),
            Intent::Dialog(ticket, Command::Lobby(LobbyAction::Dismiss(t))),
            cx,
        )
    };
    let strip = row()
        .w_full()
        .my(px(5.))
        .p(px(8.))
        .gap(px(8.))
        .flex_none()
        .rounded(px(12.))
        .bg(rgb(SURFACE));
    let buttons = match dialog.invite {
        Invitation::Idle => return None,
        Invitation::Checking(t) => {
            return Some(
                strip
                    .child(icon("steam", 17.).text_color(rgb(ACCENT)))
                    .child(small("Ищем ваше лобби…").flex_1())
                    .child(dismiss(t)),
            )
        }
        Invitation::Sending(_) => {
            return Some(
                strip
                    .child(icon("steam", 17.).text_color(rgb(ACCENT)))
                    .child(small("Отправляем приглашение…")),
            )
        }
        Invitation::Notice(t, ok, text) => {
            return Some(
                strip
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(px(17.))
                            .text_color(rgb(if ok { GREEN } else { WARNING }))
                            .child(text),
                    )
                    .child(button(
                        "invite-dismiss",
                        row().size(px(26.)).justify_center().child(icon("x", 13.)),
                        Intent::Dialog(ticket, Command::Lobby(LobbyAction::Dismiss(t))),
                        cx,
                    )),
            )
        }
        Invitation::Review(t, lobby) => Some((t, lobby)),
        #[cfg(feature = "previews")]
        Invitation::Example => None,
    };
    let accept =
        row()
            .h(px(30.))
            .px(px(13.))
            .bg(rgb(PRIMARY))
            .child(title("Пригласить", 14., WHITE));
    let actions = row().justify_end().gap(px(7.)).w_full();
    let actions = if let Some((t, lobby)) = buttons {
        actions.child(dismiss(t)).child(button(
            "invite-submit",
            accept,
            Intent::Dialog(ticket, Command::Lobby(LobbyAction::Invite(t, lobby))),
            cx,
        ))
    } else {
        actions
            .child(dismiss(Instant::now()))
            .child(accept.rounded(px(9.)))
    };
    let mut details = row().gap(px(10.)).w_full().min_w_0();
    let banner = game.library_art(Kind::Small);
    if height >= 305. && banner != "custom" {
        details = details.child(crate::art::invite_picture(banner, 86., 42., 7.));
    }
    let card = column()
        .w_full()
        .my(px(5.))
        .gap(px(8.))
        .flex_none()
        .p(px(10.))
        .rounded(px(13.))
        .bg(rgb(SELECTED))
        .child(
            details.child(
                column()
                    .flex_1()
                    .gap(px(2.))
                    .child(title(format!("В лобби · {}", game.title), 15., WHITE))
                    .when(height >= 305., |d| {
                        d.child(
                            small(format!("Друг · {}", app.friend_label(dialog.target.slot)))
                                .text_color(rgb(ACCENT)),
                        )
                    }),
            ),
        )
        .child(actions);
    if app.motion && !app.demo {
        Some(
            div()
                .flex_none()
                .w_full()
                .child(card.relative().with_animation(
                    "lobby-review",
                    Animation::new(Duration::from_millis(140)),
                    |d, t| {
                        let dy = (1. - t).powi(3);
                        d.opacity(1. - dy).top(px(6. * dy))
                    },
                )),
        )
    } else {
        Some(card)
    }
}

impl Panel {
    fn chat_shortcuts(&self, app: &Launcher, dialog: &Dialog, cx: &Context<Self>) -> Option<Div> {
        let shortcuts = dialog
            .shortcuts
            .get_or_init(|| self.chat.shortcuts(app, &dialog.target));
        let mut current = shortcuts.iter().filter(|t| t.current(app)).peekable();
        if current.peek().is_none() {
            return None;
        }
        let ticket = dialog.ticket;
        Some(
            row()
                .w_full()
                .h(px(47.))
                .flex_none()
                .gap(px(7.))
                .px(px(5.))
                .child(small("Чаты").pr(px(3.)))
                .children(current.cloned().map(|target| {
                    let i = target.slot;
                    let (store, id) = target.peer;
                    let name = format!(
                        "{} · {}",
                        app.friend_label(i),
                        if store == Store::Steam {
                            "Steam"
                        } else {
                            "Epic Games"
                        }
                    );
                    let unread = app.rt.messenger.unread(store, id) > 0;
                    row()
                        .size(px(34.))
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(if unread { ACCENT } else { SURFACE }))
                        .child(app.avatar(i, 28., true))
                        .id(format!("overlay-switch-{ticket}-{}-{id}", store.icon()))
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(HOVER)).border_color(rgb(WHITE)))
                        .tooltip(move |_, cx| cx.new(|_| HeaderHint(name.clone().into())).into())
                        .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
                            cx.stop_propagation();
                            if e.click_count() == 1 {
                                panel.switch_chat(ticket, &target, w, cx);
                            }
                        }))
                })),
        )
    }

    pub(in crate::overlay) fn dialog_view(
        &self,
        app: &Launcher,
        dialog: &Dialog,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Div {
        if let Some(started) = dialog.call_prompt {
            return confirm_call(app, dialog, started, width, height, cx);
        }
        let ticket = dialog.ticket;
        let peer = dialog.target.peer;
        let playing = self.steam_dialog_game(app, dialog);
        let head = row()
            .w_full()
            .h(px(58.))
            .flex_none()
            .gap(px(6.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(button(
                "dialog-back",
                row()
                    .gap(px(2.))
                    .px(px(6.))
                    .h(px(33.))
                    .bg(rgb(SURFACE))
                    .child(icon("left", 15.))
                    .when(width >= 379., |d| d.child(small("Esc"))),
                Intent::Dialog(ticket, Command::Back),
                cx,
            ))
            .child(identity(
                app,
                dialog.target.slot,
                app.friend_label(dialog.target.slot),
                self.friends.status(app, &dialog.target),
            ))
            .when(
                width >= 365. && app.friend_starred(dialog.target.slot),
                |d| d.child(icon("star_on", 16.).text_color(rgb(STAR))),
            )
            .when(
                peer.0 == Store::Steam
                    && dialog.invite.can_check()
                    && app.incoming_alert().is_none()
                    && app.overlay_steam_call(cx).is_none()
                    && !(cfg!(feature = "previews") && app.demo
                        && std::env::var("DASH_PREVIEW_CALL").as_deref() == Ok("live")),
                |d| d.child(voice_button(dialog, width >= 456., cx)),
            )
            .children(notifications(app, dialog, cx))
            .child(
                if width >= 372. {
                    chip(
                        "expand",
                        "В окно",
                        Intent::Dialog(ticket, Command::Window),
                        cx,
                    )
                } else {
                    let hint = "Открыть в отдельном окне";
                    button(
                        "dialog-window",
                        row()
                            .flex_none()
                            .size(px(36.))
                            .bg(rgb(SURFACE))
                            .justify_center()
                            .child(icon("expand", 16.)),
                        Intent::Dialog(ticket, Command::Window),
                        cx,
                    )
                    .role(Role::Button)
                    .aria_label(hint)
                    .tooltip(move |_, cx| cx.new(|_| HeaderHint(hint.into())).into())
                }
                .debug_selector(|| "dialog-detach".into()),
            );
        let scroll = dialog.thread.scroll.clone();
        scroll.set_scroll_handler(cx.listener(move |_, _: &ListScrollEvent, w, cx| {
            // GPUI still holds a mutable borrow of the list during this callback.
            cx.on_next_frame(w, |_, _, cx| cx.notify());
        }));
        let tail = scroll.is_following_tail();
        let zone = jiff::tz::TimeZone::system();
        let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
        let history = gpui::list(
            scroll,
            cx.processor(move |panel, n: usize, w, cx| {
                let app = panel.owner.read(cx);
                let width = panel.window_inner_width(workspace::Win::Friends, w);
                panel
                    .chat
                    .dialog
                    .as_ref()
                    .filter(|d| d.ticket == ticket && d.target.current(app))
                    .map_or_else(div, |d| {
                        message(app, d, playing, n, width, &zone, today, cx)
                    })
                    .into_any_element()
            }),
        )
        .size_full();
        let timeline = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .w_full()
            .child(history)
            .when(!tail, |d| {
                d.child(div().absolute().bottom(px(6.)).right(px(5.)).child(chip(
                    "down",
                    if app.rt.messenger.unread(peer.0, peer.1) > 0 {
                        "Новые"
                    } else {
                        "В конец"
                    },
                    Intent::Dialog(ticket, Command::Tail),
                    cx,
                )))
            });
        let (timeline, enabled, line) = if peer.0 == Store::Epic {
            let available = app.demo || epic::available(app, peer);
            (
                epic_prompt(dialog, available, height, cx).unwrap_or(timeline),
                available && dialog.epic_ready() && epic::allowed_text(&dialog.draft.editor.text),
                epic_status(dialog, cx),
            )
        } else {
            let available = app.demo || app.can_message(peer);
            (
                timeline,
                available
                    && app.pending_message(peer).is_none()
                    && !dialog.draft.editor.text.trim().is_empty(),
                status(app, dialog, available, cx),
            )
        };
        column()
            .w_full()
            .flex_1()
            .overflow_hidden()
            .pb(px(10.))
            .child(head)
            .when(
                width >= 355. && height >= 410. && dialog.can_switch(),
                |d| d.children(self.chat_shortcuts(app, dialog, cx)),
            )
            .child(timeline)
            .when_some(
                playing.and_then(|i| invitation(app, dialog, &app.games[i], height, cx)),
                |d, card| d.child(card),
            )
            .child(div().h(px(6.)).flex_none())
            .child(input(
                dialog,
                enabled,
                playing.is_some() && dialog.invite.can_check(),
                width,
                self.chat_in_front(),
                cx,
            ))
            .child(line)
    }
}
