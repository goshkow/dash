use super::*;
use crate::messenger::epic;

// Pointer events belong to the exact opening of the dialog, including Send.
fn action(chat: &Chat, key: Pad, node: Div, cx: &mut Cx) -> Button {
    control(
        format!("tv-chat-{}-{key:?}", chat.ticket),
        node,
        Press::Chat(chat.ticket, ChatCommand::Button(key)),
        cx,
    )
}

fn shortcut(key: Pad, hints: Hints, s: f32, primary: bool) -> Div {
    let text = match key {
        Pad::Start => "Ctrl+Enter",
        Pad::Back => "F1",
        Pad::LB => "Tab",
        Pad::RB => "Shift+Tab",
        Pad::X => "⌫",
        Pad::Y => "Space",
        _ => return cap(key, hints, s, primary),
    };
    if hints != Hints::Keyboard {
        return cap(key, hints, s, primary);
    }
    prompts::keycap(text, s, primary)
}

struct Timeline {
    width: f32,
    s: f32,
    zone: jiff::tz::TimeZone,
    today: jiff::civil::Date,
}

impl Timeline {
    fn earlier(&self, app: &Launcher, chat: &Chat, filtered: bool, cx: &mut Cx) -> Div {
        let s = self.s;
        let focus = chat.earlier_focus == Some(filtered);
        let key = if focus { Pad::Back } else { Pad::LT };
        let title = if filtered {
            "Ещё с фильтрами Epic"
        } else {
            "Предыдущие сообщения"
        };
        let shown = chat.earlier_shown.clone();
        let button = row()
            .relative()
            .rounded(px(11. * s))
            .gap(px(10. * s))
            .px(px(15. * s))
            .h(px(42. * s))
            .bg(if focus {
                rgba(0xffffff29)
            } else {
                rgba(0xffffff10)
            })
            .border_1()
            .border_color(if focus {
                rgba(0xd1e9ffff)
            } else {
                rgba(0xffffff24)
            })
            .child(cap(key, app.couch_hints(), s, false))
            .child(font(title, 17. * s, MED, if focus { WHITE } else { ICE }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        if bounds.is_contained_within(&w.content_mask().bounds) {
                            shown.set(Some((filtered, focus)));
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        row()
            .w_full()
            .h(px(58. * s))
            .justify_center()
            .child(control(
                format!("tv-chat-earlier-{}-{filtered}", chat.ticket),
                button,
                Press::Chat(chat.ticket, ChatCommand::Earlier(filtered)),
                cx,
            ))
    }

    fn message_row(&self, app: &Launcher, chat: &Chat, n: usize, cx: &mut Cx) -> Div {
        let s = self.s;
        if n == 0 {
            if let Some(filtered) = chat.earlier() {
                return self.earlier(app, chat, filtered, cx);
            }
            let title = if chat.loading() {
                "Загружаем переписку…"
            } else if let Some(error) = chat.thread.error {
                error
            } else if chat.thread.more {
                "Выше есть ещё сообщения"
            } else {
                ""
            };
            return row()
                .w_full()
                .h(px(if title.is_empty() { 1. } else { 38. * s }))
                .justify_center()
                .child(font(title, 15. * s, MED, SILVER));
        }
        let (body, own, timestamp, steam) = if chat.is_epic() {
            let Some(m) = chat.epic.as_ref().and_then(|h| h.rows.get(n - 1)) else {
                return div();
            };
            (&m.text, m.sent, m.timestamp, None)
        } else {
            let Some(m) = chat
                .thread
                .rows
                .get(n - 1)
                .filter(|m| m.steamid == chat.target.peer.1)
            else {
                return div();
            };
            (&m.message, m.from_local, u64::from(m.timestamp), Some(m))
        };
        let stamp = jiff::Timestamp::from_second(timestamp as i64)
            .ok()
            .filter(|_| timestamp != 0)
            .map(|t| t.to_zoned(self.zone.clone()))
            .map(|t| {
                t.strftime(if t.date() == self.today {
                    "%H:%M"
                } else {
                    "%d.%m   %H:%M"
                })
                .to_string()
            });
        let row = div()
            .flex()
            .w_full()
            .pb(px(10. * s))
            .when(own, |r| r.justify_end());
        let max_width = self.width * 0.88;
        if let Some(invite) = steam.and_then(|m| {
            crate::messenger::compact_invite(app, m, max_width.min(420. * s), s, stamp.clone())
        }) {
            return row.child(invite);
        }
        let message = div()
            .max_w(px(max_width))
            .rounded(px(17. * s))
            .px(px(17. * s))
            .pt(px(9. * s))
            .pb(px(7. * s))
            .bg(if own {
                rgba(0x385979ed)
            } else {
                rgba(0xffffff13)
            })
            .child(
                div()
                    .text_size(px(18. * s))
                    .line_height(px(24. * s))
                    .text_color(rgb(WHITE))
                    .child(body.clone()),
            )
            .when_some(stamp, |d, time| {
                d.child(
                    font(time, 13. * s, MED, if own { 0xd4e5f7 } else { SILVER })
                        .text_align(TextAlign::Right),
                )
            });
        row.child(message)
    }
}

impl Launcher {
    pub(super) fn couch_chat_view(&self, l: Layout, chat: &Chat, cx: &mut Cx) -> Div {
        let Some(i) = chat.index(self) else {
            return rect(0., 0., l.w, l.h).bg(rgb(NIGHT));
        };
        let s = l.scale.min(l.h / 760.).min(l.w / 1270.);
        let hints = self.couch_hints();
        let store = chat.target.peer.0;
        let width = l.w - l.pad * 2.;
        let gutter = 58. * s;
        let compose = (width - gutter) * 0.55;
        let history = width - gutter - compose;
        let body = 516. * s;
        let top = (l.h - body) * 0.5;
        let mut view = rect(0., 0., l.w, l.h)
            .bg(rgb(NIGHT))
            .overflow_hidden()
            .child(rect(0., 0., l.w, l.h).bg(linear_gradient(
                132.,
                linear_color_stop(rgb(0x233349), 0.),
                linear_color_stop(rgb(NIGHT), 0.72),
            )));
        let header = rect(l.pad, 34. * s, width, 48. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(
                row()
                    .gap(px(21. * s))
                    .child(
                        svg()
                            .path("dash-srez.svg")
                            .w(px(95. * s))
                            .h(px(23. * s))
                            .text_color(rgb(WHITE)),
                    )
                    .child(div().w(px(1.)).h(px(22. * s)).bg(rgba(0xffffff4a)))
                    .child(font("Сообщения", 21. * s, MED, WHITE)),
            )
            .child(
                row()
                    .gap(px(10. * s))
                    .child(icon(store.icon(), 22. * s, ICE))
                    .child(font(store.label(), 18. * s, MED, WHITE)),
            );
        view = view.child(header);
        if chat.prompt() {
            return self.couch_epic_prompt(view, chat, i, s, hints, cx);
        }
        let (status, color) = if !chat.is_epic() && self.peer_typing(chat.target.peer) {
            ("Печатает…".to_owned(), ICE)
        } else {
            self.contact_status(i)
        };
        let contact = rect(0., 0., history, 72. * s)
            .flex()
            .items_center()
            .gap(px(17. * s))
            .child(
                div()
                    .size(px(59. * s))
                    .relative()
                    .flex_none()
                    .child(self.avatar(i, 59. * s, true)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(3. * s))
                    .child(font(self.rt.contacts[i].name.clone(), 25. * s, BOLD, WHITE).truncate())
                    .child(font(status, 16. * s, MED, color).truncate()),
            );
        let mut pane = rect(l.pad, top, history, body)
            .child(contact)
            .child(rect(0., 86. * s, history, 1.).bg(rgba(0xffffff24)));
        let timeline_h = body - 100. * s;
        let timeline = rect(0., 100. * s, history, timeline_h).overflow_hidden();
        let waiting = chat.waiting_for_history();
        if waiting {
            pane = pane.child(timeline.child(epic::loading_rows(
                history,
                timeline_h,
                s,
                self.motion && chat.shown,
            )));
        } else if chat.epic.as_ref().map_or_else(
            || chat.thread.rows.is_empty(),
            |h| h.rows.is_empty() && h.more().is_none(),
        ) {
            let (title, hint) = if chat.loading() {
                ("Загружаем переписку…", store.label())
            } else if let Some(reason) = chat.thread.error {
                (reason, "Проверьте подключение к Steam")
            } else {
                (
                    "Нет недавних сообщений",
                    "Напишите другу, чтобы начать диалог",
                )
            };
            pane = pane.child(
                timeline
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(9. * s))
                    .child(icon(store.icon(), 32. * s, ICE))
                    .child(font(title, 21. * s, MED, WHITE))
                    .child(font(hint, 16. * s, MED, SILVER)),
            );
        } else {
            let zone = jiff::tz::TimeZone::system();
            let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
            let style = Timeline {
                width: history,
                s,
                zone,
                today,
            };
            let ticket = chat.ticket;
            pane = pane.child(
                timeline.child(
                    gpui::list(
                        chat.thread.scroll.clone(),
                        cx.processor(move |app, n: usize, _, cx| {
                            app.rt
                                .couch
                                .chat
                                .as_ref()
                                .filter(|c| c.ticket == ticket && c.index(app).is_some())
                                .map_or_else(div, |c| style.message_row(app, c, n, cx))
                                .into_any_element()
                        }),
                    )
                    .size_full(),
                ),
            );
        }
        let mut footer = rect(l.pad, l.h - 105. * s, width, 56. * s)
            .flex()
            .items_center()
            .justify_between();
        let left = if waiting {
            row().child(font("Загружаем переписку…", 17. * s, MED, SILVER))
        } else {
            row()
                .gap(px(11. * s))
                .child(action(chat, Pad::LT, cap(Pad::LT, hints, s, false), cx))
                .child(action(chat, Pad::RT, cap(Pad::RT, hints, s, false), cx))
                .child(font("История", 17. * s, MED, WHITE))
        };
        let mut left = row().gap(px(32. * s)).child(left);
        let pending = if chat.is_epic() {
            None
        } else {
            self.pending_message(chat.target.peer)
        };
        if let Some(epic) = &chat.epic {
            if epic.ready() && chat.earlier_focus.is_none() {
                let refresh = row()
                    .gap(px(10. * s))
                    .child(shortcut(Pad::Back, hints, s, false))
                    .child(font("Обновить", 17. * s, MED, WHITE));
                left = left.child(control(
                    format!("tv-chat-refresh-{}", chat.ticket),
                    refresh,
                    Press::Chat(chat.ticket, ChatCommand::Refresh),
                    cx,
                ));
            }
        } else if let Some(label) = if pending.is_some_and(|p| p.error.is_some()) {
            Some("Вернуть текст")
        } else if chat.other_draft() {
            Some("Другой черновик")
        } else if chat.thread.error.is_some() && !chat.loading() {
            Some("Повторить загрузку")
        } else if chat.thread.read_error {
            Some("Отметить прочитанным")
        } else {
            None
        } {
            left = left.child(action(
                chat,
                Pad::Back,
                row()
                    .gap(px(10. * s))
                    .child(shortcut(Pad::Back, hints, s, false))
                    .child(font(label, 17. * s, MED, WHITE)),
                cx,
            ));
        }
        let blocked = chat.draft.text.trim().is_empty()
            || pending.is_some()
            || chat
                .epic
                .as_ref()
                .is_some_and(|h| !h.ready() || !epic::allowed_text(&chat.draft.text));
        let send = row()
            .h(px(54. * s))
            .rounded_full()
            .bg(rgb(WHITE))
            .gap(px(12. * s))
            .pl(px(18. * s))
            .pr(px(26. * s))
            .when(blocked, |r| r.opacity(0.52))
            .child(shortcut(Pad::Start, hints, s, true))
            .child(font("Отправить", 20. * s, MED, NIGHT));
        // A mouse press during loading must not turn into Send on mouse-up.
        let send = if blocked && chat.is_epic() {
            send.into_any_element()
        } else {
            action(chat, Pad::Start, send, cx).into_any_element()
        };
        let back = row()
            .gap(px(10. * s))
            .child(cap(Pad::B, hints, s, false))
            .child(font("Назад", 17. * s, MED, WHITE));
        footer = footer.child(left).child(
            row()
                .gap(px(33. * s))
                .when(hints != Hints::Keyboard, |r| {
                    r.child(action(
                        chat,
                        Pad::A,
                        row()
                            .gap(px(10. * s))
                            .child(cap(Pad::A, hints, s, false))
                            .child(font("Ввод", 17. * s, MED, WHITE)),
                        cx,
                    ))
                })
                .child(action(chat, Pad::B, back, cx))
                .child(send),
        );
        view = view.child(pane).child(footer);
        let board = rect(l.w - l.pad - compose, top, compose, body);
        view.child(self.chat_keyboard(chat, board, compose, s, cx))
    }

    fn couch_epic_prompt(
        &self,
        view: Div,
        chat: &Chat,
        i: usize,
        s: f32,
        hints: Hints,
        cx: &mut Cx,
    ) -> Div {
        let history = chat.epic.as_ref();
        let filter = history.is_some_and(epic::History::needs_filter);
        let (heading, detail, label) = match history.map(|h| &h.status) {
            None => ("Личные сообщения", "DASH запросит последние сообщения у Epic Games. История останется в памяти до закрытия диалога.", "Загрузить переписку"),
            Some(epic::Status::Unavailable(reason)) if filter => ("Фильтры Epic Games", *reason, "Показать с фильтрами Epic"),
            Some(epic::Status::Unavailable(reason)) => ("Переписка недоступна", *reason, "Повторить"),
            Some(epic::Status::Unconfirmed(_)) => ("Отправка не подтверждена", "Черновик сохранён. Обновите историю и проверьте, дошло ли сообщение, прежде чем отправить его снова.", "Проверить историю"),
            _ => ("Загружаем переписку…", "Проверяем доступ к сообщениям", ""),
        };
        let mut actions = row().gap(px(30. * s)).child(action(
            chat,
            Pad::B,
            row()
                .gap(px(10. * s))
                .child(cap(Pad::B, hints, s, false))
                .child(font("Назад", 18. * s, MED, WHITE)),
            cx,
        ));
        if !label.is_empty() {
            let (button, command) = if filter {
                (Pad::Back, ChatCommand::Filter)
            } else {
                (Pad::A, ChatCommand::Load)
            };
            let primary = row()
                .h(px(56. * s))
                .px(px(23. * s))
                .rounded_full()
                .bg(rgb(WHITE))
                .gap(px(11. * s))
                .child(cap(button, hints, s, true))
                .child(font(label, 19. * s, BOLD, NIGHT));
            actions = actions.child(control(
                format!("tv-chat-load-{}-{button:?}", chat.ticket),
                primary,
                Press::Chat(chat.ticket, command),
                cx,
            ));
        }
        let card = div()
            .w(px(660. * s))
            .px(px(49. * s))
            .py(px(45. * s))
            .rounded(px(32. * s))
            .border_1()
            .border_color(rgba(0xffffff1c))
            .bg(rgba(0xffffff09))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .relative()
                    .size(px(86. * s))
                    .child(self.avatar(i, 86. * s, true)),
            )
            .child(
                font(self.rt.contacts[i].name.clone(), 20. * s, MED, ICE)
                    .max_w(px(548. * s))
                    .truncate()
                    .mt(px(12. * s)),
            )
            .child(font(heading, 31. * s, BOLD, WHITE).mt(px(23. * s)))
            .child(
                div()
                    .w_full()
                    .mt(px(10. * s))
                    .text_center()
                    .text_color(rgb(SILVER))
                    .text_size(px(19. * s))
                    .line_height(px(28. * s))
                    .child(detail),
            )
            .when_some(chat.hint, |d, hint| {
                d.child(font(hint, 16. * s, MED, 0xffcd90).mt(px(9. * s)))
            })
            .child(actions.mt(px(34. * s)));
        view.flex().items_center().justify_center().child(card)
    }

    fn chat_keyboard(&self, chat: &Chat, mut board: Div, w: f32, s: f32, cx: &mut Cx) -> Div {
        let hints = self.couch_hints();
        let ticket = chat.ticket;
        let field = rect(0., 0., w, 76. * s)
            .flex()
            .items_center()
            .px(px(20. * s))
            .gap(px(18. * s))
            .bg(rgba(0x050b135f))
            .border_1()
            .border_color(rgba(0xffffff45))
            .rounded(px(17. * s))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |a, e: &MouseDownEvent, _, cx| {
                    a.couch_chat_command(ticket, ChatCommand::Place(e.position.x), cx);
                }),
            )
            .child(div().flex_1().min_w_0().h_full().child(chat.draft.field(
                "Сообщение…",
                true,
                23. * s,
            )))
            .child(
                font(
                    format!("{} / {}", chat.units(), chat.limit()),
                    14. * s,
                    MED,
                    if chat.units() > chat.limit() {
                        0xffcd90
                    } else {
                        SILVER
                    },
                )
                .flex_none(),
            );
        board = board.child(field);
        let gap = 8. * s;
        let kw = (w + gap) / Chat::COLS as f32 - gap;
        for (n, c) in chat.keys().enumerate() {
            let x = (n % Chat::COLS) as f32 * (kw + gap);
            let y = (103. + (n / Chat::COLS) as f32 * 64.) * s;
            let key = letter_key([x, y, kw, 56. * s], s, c.to_string(), chat.key == n);
            board = board.child(control(
                format!("tv-chat-key-{ticket}-{n}"),
                key,
                Press::Chat(ticket, ChatCommand::Key(n)),
                cx,
            ));
        }
        let mut actions = rect(0., 431. * s, w, 47. * s)
            .flex()
            .items_center()
            .justify_between();
        for (key, label) in [
            (
                Pad::LB,
                if chat.latin {
                    "Русский"
                } else {
                    "English"
                },
            ),
            (
                Pad::RB,
                if chat.upper {
                    "Строчные"
                } else {
                    "Заглавные"
                },
            ),
            (Pad::Y, "Пробел"),
            (Pad::X, "Стереть"),
        ] {
            actions = actions.child(action(
                chat,
                key,
                row()
                    .gap(px(8. * s))
                    .child(shortcut(key, hints, s, false))
                    .child(font(label, 16. * s, MED, WHITE)),
                cx,
            ));
        }
        let (note, color) = if let Some(h) = &chat.epic {
            if matches!(&h.status, epic::Status::Sending(_)) {
                ("Отправляем…".to_owned(), ICE)
            } else if let Some(hint) = chat.hint {
                (hint.to_owned(), ICE)
            } else if chat.waiting_for_history() {
                (String::new(), SILVER)
            } else if h.stale() {
                (
                    "Нет связи. Показаны последние сообщения".to_owned(),
                    0xffcd90,
                )
            } else {
                ("Переписка за последние 30 дней".to_owned(), SILVER)
            }
        } else if let Some(item) = self.pending_message(chat.target.peer) {
            let status = item.error.unwrap_or("Отправляем");
            (
                format!("{status}   ·   {}", item.body),
                if item.error.is_some() { 0xffcd90 } else { ICE },
            )
        } else if let Some(hint) = chat.hint {
            (hint.into(), ICE)
        } else {
            (String::new(), SILVER)
        };
        board
            .child(actions)
            .child(label(0., 500. * s, w, note, 15. * s, MED, color))
    }
}
