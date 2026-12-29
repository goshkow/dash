use super::*;
use art::{picture, Kind};
pub(super) mod awards;
mod dialog;
mod downloads;
mod guides;
mod photos;
mod timing;
#[cfg(feature = "previews")]
pub(super) use timing::message_card;
pub(super) use timing::{notify_call, notify_capture, notify_message, remind};

pub(super) use crate::view::{BRIGHT, EDGE as BORDER, GREEN, HOVER, MUTED as DIM, SOFT};

pub(super) const STAR: u32 = 0xffd184;
pub(super) const SURFACE: u32 = 0x262626;
pub(super) const ACCENT: u32 = BRIGHT;
pub(super) const SELECTED: u32 = 0x343434;
pub(super) const PRIMARY: u32 = 0x424244;
pub(super) const SENT_BUBBLE: u32 = 0x363636;
pub(super) const DANGER_BG: u32 = 0x472328;
pub(super) const DANGER_FG: u32 = 0xffb3b3;
pub(super) const DANGER_EDGE: u32 = 0x7a343d;

fn empty_friends(rt: &crate::runtime::Runtime) -> &'static str {
    if rt.loading || rt.steam_busy || rt.epic_busy || rt.steam.busy || rt.egs.busy {
        "Загружаем друзей…"
    } else if rt.live || rt.epic_live || rt.steam.connected() || rt.egs.friends {
        "В списке пока нет друзей"
    } else if rt.epic_error.is_some() || rt.steam.error.is_some() || rt.egs.error.is_some() {
        "Не удалось загрузить друзей"
    } else if rt.steam.id.is_some()
        || rt.egs.session.is_some()
        || rt.user != 0
        || !rt.egs.id.is_empty()
    {
        "Список друзей пока недоступен"
    } else {
        "Войдите в Steam или Epic Games в DASH"
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn empty_roster_distinguishes_login_loading_error_and_connected_users() {
    let mut rt = crate::runtime::Runtime::default();
    assert!(empty_friends(&rt).starts_with("Войдите"));
    rt.epic_busy = true;
    assert!(empty_friends(&rt).starts_with("Загружаем"));
    rt.epic_busy = false;
    rt.epic_error = Some("offline");
    assert!(empty_friends(&rt).starts_with("Не удалось"));
    rt.epic_error = None;
    rt.steam.id = Some(42);
    assert!(empty_friends(&rt).ends_with("недоступен"));
    rt.live = true;
    assert_eq!(empty_friends(&rt), "В списке пока нет друзей");
    rt.live = false;
    rt.epic_live = true;
    assert_eq!(empty_friends(&rt), "В списке пока нет друзей");
}

pub(super) fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub(super) fn column() -> Div {
    div().flex().flex_col().min_w_0().min_h_0()
}

pub(super) fn title(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.38).ceil()))
        .text_color(rgb(color))
        .font_weight(FontWeight::SEMIBOLD)
        .truncate()
        .child(text.into())
}

pub(super) fn small(text: impl Into<SharedString>) -> Div {
    title(text, 13., DIM).font_weight(FontWeight::NORMAL)
}

pub(super) fn icon(name: &str, size: f32) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .text_color(rgb(WHITE))
        .flex_none()
        .size(px(size))
}

pub(super) fn game_icon(game: &Game, store: Store, tint: u32) -> AnyElement {
    let kind = Kind::AppIcon(game.steam);
    if game.custom_art(kind) {
        picture(game.library_art(kind), kind, 16., 16., 3.).into_any_element()
    } else {
        icon(store.icon(), 14.)
            .text_color(rgb(tint))
            .into_any_element()
    }
}

pub(super) fn button_rounded(
    id: impl Into<ElementId>,
    content: Div,
    radius: f32,
    action: Intent,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    content
        .id(id)
        .cursor_pointer()
        .rounded(px(radius))
        .hover(|style| style.bg(rgb(HOVER)))
        .active(|style| style.bg(rgb(0x3d3d3d)))
        .on_click(cx.listener(move |panel, _, window, cx| panel.activate(&action, window, cx)))
}

pub(super) fn button(
    id: impl Into<ElementId>,
    content: Div,
    action: Intent,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    button_rounded(id, content, 9., action, cx)
}

fn chip(
    name: &'static str,
    text: &'static str,
    action: Intent,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    button(
        text,
        row()
            .flex_none()
            .justify_center()
            .gap(px(7.))
            .h(px(36.))
            .px(px(11.))
            .bg(rgb(SURFACE))
            .child(icon(name, 15.))
            .child(title(text, 13., WHITE)),
        action,
        cx,
    )
}

fn blank(name: &'static str, message: &'static str) -> Div {
    column()
        .flex_1()
        .gap(px(12.))
        .items_center()
        .justify_center()
        .text_color(rgb(DIM))
        .child(
            row_center(48.)
                .rounded(px(15.))
                .child(icon(name, 22.).text_color(rgb(DIM))),
        )
        .child(
            div()
                .max_w(px(310.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_align(TextAlign::Center)
                .child(message),
        )
}

fn filter(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    action: Intent,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let body = row()
        .h(px(28.))
        .px(px(9.))
        .justify_center()
        .bg(rgb(if active { SELECTED } else { SURFACE }))
        .child(title(label, 13., if active { ACCENT } else { DIM }));
    button(id, body, action, cx)
}

fn meter(value: f32) -> Div {
    meter_color(value, ACCENT)
}

pub(super) fn meter_color(value: f32, color: u32) -> Div {
    div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .bg(rgb(0x383838))
        .child(
            div()
                .h_full()
                .w(relative(value.clamp(0., 1.)))
                .rounded_full()
                .bg(rgb(color)),
        )
}

pub(super) fn hms(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn session_time(app: &Launcher, game: &Game, panel: &Panel) -> String {
    let total = if game.time > 0 {
        format!("Всего {}", duration(game.time))
    } else {
        "В игре".into()
    };
    if panel.tab == Tab::Time || (!app.rt.playing.contains(&game.uid) && !app.demo) {
        return total;
    }
    match clock::session_seconds(app, &panel.session) {
        Some(seconds) => format!("Сеанс {}    ·    {total}", hms(seconds)),
        None => total,
    }
}

impl Panel {
    fn header(
        &self,
        app: &Launcher,
        game: &Game,
        width: f32,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let now = jiff::Zoned::now();
        let clock = format!("{:02}:{:02}", now.hour(), now.minute());
        let show_time = self.reading.open || self.album.open() || self.tab != Tab::Time;
        let clocks = clock::read(app, &self.session);
        let remaining = clocks.remaining(Instant::now());
        let timer = show_time && !clocks.timer.idle();
        let bar = row()
            .w_full()
            .gap(px(8.))
            .h(px(48.))
            .child(
                row()
                    .flex_1()
                    .h_full()
                    .gap(px(9.))
                    .child(icon("game", 21.))
                    .child(title("DASH", 15., WHITE).font_weight(FontWeight::BOLD))
                    .when(show_time && (!timer || width >= 408.), |d| {
                        d.child(small(clock).ml(px(5.)))
                    })
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .when(timer, |d| {
                let (glyph, label, tint) = if remaining.is_zero() {
                    ("clock", "Время вышло".to_owned(), 0xffc980)
                } else {
                    let running = clocks.timer.running();
                    (
                        if running { "clock" } else { "pause" },
                        hms(remaining.as_secs_f64().ceil() as u64),
                        if running { ACCENT } else { DIM },
                    )
                };
                d.child(button(
                    "timer-alert",
                    row()
                        .h(px(30.))
                        .gap(px(6.))
                        .px(px(8.))
                        .bg(rgb(SURFACE))
                        .child(icon(glyph, 14.).text_color(rgb(tint)))
                        .child(title(label, 13., tint)),
                    Intent::Tab(Tab::Time),
                    cx,
                ))
            })
            .child(button(
                "resume",
                row()
                    .h(px(32.))
                    .gap(px(10.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .bg(rgb(SURFACE))
                    .child(title("В игру", 14., WHITE))
                    .child(
                        small(app.rt.prefs.overlay_shortcut.label())
                            .px(px(7.))
                            .py(px(2.))
                            .bg(rgb(0x36363a))
                            .rounded(px(5.)),
                    ),
                Intent::Resume,
                cx,
            ));
        if self.reading.article.is_some() || self.chat.dialog.is_some() || self.album.open() {
            return column().w_full().flex_none().child(bar);
        }
        let meta = column()
            .flex_1()
            .gap(px(if compact { 1. } else { 4. }))
            .child(
                row()
                    .gap(px(6.))
                    .child(game_icon(game, self.session.store, ACCENT))
                    .child(
                        title(self.session.store.label(), 13., ACCENT)
                            .flex_1()
                            .min_w_0(),
                    )
                    .when(!self.reading.open && self.album_owner(app).is_some(), |d| {
                        d.child(button(
                            "album-open",
                            row()
                                .flex_none()
                                .h(px(24.))
                                .px(px(8.))
                                .gap(px(6.))
                                .bg(rgba(0x202023e8))
                                .child(icon("grid", 13.))
                                .child(title("Снимки", 13., WHITE))
                                .child(small("F4")),
                            self.album.action(album::Command::Open),
                            cx,
                        ))
                    }),
            )
            .child(title(
                game.title.clone(),
                if compact { 17. } else { 21. },
                WHITE,
            ))
            .child(small(session_time(app, game, self)).text_color(rgb(0xd2d5db)));
        let height = if compact { 80. } else { 102. };
        let hero = game.library_art(Kind::Hero);
        let cover = game.library_art(Kind::Cover);
        let card = row()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .gap(px(13.))
            .px(px(12.))
            .rounded(px(13.))
            .overflow_hidden()
            .bg(rgb(SURFACE))
            .when(hero != "custom", |d| {
                d.child(
                    picture(hero, Kind::Hero, width, height, 13.)
                        .absolute()
                        .inset_0(),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(13.))
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(rgba(0x202125fa), 0.32),
                            linear_color_stop(rgba(0x14151960), 1.),
                        )),
                )
            })
            .when(cover != "custom", |d| {
                d.child(picture(
                    cover,
                    Kind::Cover,
                    if compact { 42. } else { 54. },
                    height - 20.,
                    7.,
                ))
            })
            .child(meta);
        column().w_full().flex_none().child(bar).child(card)
    }

    fn tabs(&self, app: &Launcher, width: f32, cx: &Context<Self>) -> Div {
        let narrow = width < 399.;
        let mut tabs = row().flex_none().h(px(48.)).gap(px(2.)).justify_between();
        for (index, (tab, text)) in TABS.iter().copied().enumerate() {
            let active = !self.reading.open && tab == self.tab;
            let unread = tab == Tab::Friends && app.rt.messenger.total_unread() != 0;
            let body = row()
                .px(px(if narrow { 4. } else { 8. }))
                .h(px(33.))
                .gap(px(5.))
                .min_w_0()
                .when(active, |d| d.bg(rgb(HOVER)))
                .child(title(
                    text,
                    if narrow { 13. } else { 14. },
                    if active { WHITE } else { DIM },
                ))
                .when(unread, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .rounded_full()
                            .bg(rgb(ACCENT)),
                    )
                });
            tabs = tabs.child(button(("tab", index), body, Intent::Tab(tab), cx));
        }
        tabs
    }

    fn friend_search(&self, unread: usize, cx: &Context<Self>) -> Div {
        let state = &self.friends;
        let focused = state.focused && self.chat_in_front();
        let filled = !state.editor.text.is_empty();
        let search = row()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .h(px(34.))
            .pl(px(10.))
            .pr(px(6.))
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { BORDER }))
            .rounded(px(9.))
            .bg(rgb(SURFACE))
            .cursor_text()
            .child(icon("search", 15.).text_color(rgb(DIM)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(30.))
                    .child(state.editor.field("Имя или игра", focused, 14.)),
            )
            .when(!filled && !state.focused, |d| {
                d.child(
                    small("Ctrl K")
                        .flex_none()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(rgb(SELECTED)),
                )
            })
            .when(filled, |d| {
                d.child(button(
                    "clear-friend-query",
                    row().justify_center().size(px(24.)).child(icon("x", 14.)),
                    Intent::ClearFriendQuery,
                    cx,
                ))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|panel, event: &MouseDownEvent, _, cx| {
                    panel.friends.focused = true;
                    panel
                        .friends
                        .editor
                        .place(event.position.x, event.modifiers.shift);
                    cx.notify();
                }),
            )
            .when(state.focused, |d| {
                d.on_mouse_down_out(cx.listener(|panel, _, _, cx| {
                    panel.friends.focused = false;
                    cx.notify();
                }))
            });
        row()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .h(px(43.))
            .child(search)
            .when(unread > 0 || state.unread_only, |d| {
                d.child(filter(
                    "friends-unread",
                    format!("Новые · {unread}"),
                    state.unread_only,
                    Intent::FriendsUnread(!state.unread_only),
                    cx,
                ))
            })
    }

    pub(in crate::overlay) fn friends(
        &mut self,
        app: &Launcher,
        game: &Game,
        cx: &Context<Self>,
    ) -> Div {
        let rows = self.friends.render_rows(app, game);
        self.friends.check_selection(app, &rows);
        if rows.total == 0 {
            return column()
                .flex_1()
                .w_full()
                .overflow_hidden()
                .items_center()
                .child(blank("people", empty_friends(&app.rt)))
                .child(chip("people", "К друзьям", Intent::Friends, cx));
        }
        let together = rows.same.len();
        let summary = if self.friends.editor.text.trim().is_empty()
            && !self.friends.unread_only
            && !self.friends.in_game
        {
            format!("В сети · {}", rows.online)
        } else {
            format!("Найдено · {}", rows.order.len())
        };
        let head = row()
            .gap(px(8.))
            .h(px(36.))
            .flex_none()
            .when(together > 0 || self.friends.in_game, |d| {
                d.child(filter(
                    "friends-in-game",
                    format!("В этой игре · {together}"),
                    self.friends.in_game,
                    Intent::FriendsInGame(!self.friends.in_game),
                    cx,
                ))
            })
            .child(small(summary).flex_1().min_w_0())
            .child(button(
                "all-friends",
                row()
                    .h(px(30.))
                    .px(px(7.))
                    .gap(px(5.))
                    .child(small("Все друзья"))
                    .child(icon("external", 13.).text_color(rgb(DIM))),
                Intent::Friends,
                cx,
            ));
        let body = column()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(head)
            .child(self.friend_search(rows.unread, cx));
        if rows.order.is_empty() {
            let hint = if self.friends.unread_only && rows.unread == 0 {
                "Нет непрочитанных сообщений"
            } else if self.friends.in_game && together == 0 {
                "Друзья вышли из игры"
            } else {
                "По этому запросу никого не нашли"
            };
            return body.child(blank("search", hint));
        }
        let view = cx.entity();
        let list = uniform_list("overlay-friends", rows.order.len(), move |range, _, cx| {
            view.update(cx, |panel, cx| {
                let app = panel.owner.read(cx);
                range
                    .filter_map(|row| {
                        let i = *rows.order.get(row)?;
                        app.rt.contacts.get(i)?;
                        let selected = panel
                            .friends
                            .selected
                            .as_ref()
                            .is_some_and(|t| t.slot == i && t.current(app));
                        Some(friend(app, panel, i, rows.same.contains(&i), selected, cx))
                    })
                    .collect()
            })
        })
        .track_scroll(&self.friends.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        body.child(list)
    }

    pub(in crate::overlay) fn note_list(&self, app: &Launcher, cx: &Context<Self>) -> Div {
        let notes = &self.notes;
        let items = app
            .rt
            .prefs
            .overlay_notes
            .get(&self.session.uid)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let full = items.len() >= MAX_NOTES;
        let enabled = !full && !notes.editor.text.trim().is_empty();
        let field = row()
            .flex_1()
            .min_w_0()
            .h(px(40.))
            .px(px(10.))
            .rounded(px(9.))
            .border_1()
            .border_color(rgb(if enabled { ACCENT } else { 0x505054 }))
            .bg(rgb(SURFACE))
            .cursor_text()
            .child(notes.editor.field(
                "Новая заметка…",
                !self.workspace.active || self.workspace.top() == Some(workspace::Win::Notes),
                15.,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|panel, event: &MouseDownEvent, _, cx| {
                    panel.notes.deleting = None;
                    panel
                        .notes
                        .editor
                        .place(event.position.x, event.modifiers.shift);
                    cx.notify();
                }),
            );
        let save = row()
            .h(px(40.))
            .flex_none()
            .px(px(13.))
            .gap(px(7.))
            .rounded(px(9.))
            .bg(rgb(if enabled { PRIMARY } else { SURFACE }))
            .child(icon("plus", 15.))
            .child(title("Добавить", 14., WHITE));
        let bar = row().w_full().flex_none().gap(px(9.)).child(field);
        let bar = if enabled {
            bar.child(button("note-add", save, Intent::SaveNote, cx))
        } else {
            bar.child(save.opacity(0.55))
        };
        let hint = notes.message.unwrap_or(if full {
            "Уже есть 48 заметок. Удалите ненужную."
        } else {
            "Enter для сохранения на этом ПК"
        });
        let area = column().flex_1().gap(px(9.)).child(bar).child(
            row()
                .flex_none()
                .gap(px(8.))
                .child(small(hint).min_w_0().flex_1())
                .child(
                    small(format!(
                        "{} / {NOTE_LIMIT}",
                        notes.editor.text.chars().count()
                    ))
                    .flex_none(),
                ),
        );
        if items.is_empty() {
            return area.child(blank(
                "list",
                "Здесь можно сохранить код, маршрут или подсказку к игре.",
            ));
        }
        let mut list = column()
            .flex_1()
            .gap(px(8.))
            .id("overlay-notes")
            .track_scroll(&self.pad.notes)
            .overflow_y_scroll();
        for (index, text) in items.iter().take(MAX_NOTES).enumerate() {
            let deleting = notes.confirming(index, text);
            let line = column()
                .p(px(12.))
                .flex_none()
                .gap(px(8.))
                .bg(rgb(SURFACE))
                .rounded(px(10.))
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(21.))
                        .overflow_hidden()
                        .child(text.clone()),
                )
                .child(
                    row()
                        .justify_between()
                        .child(button(
                            ("note-secondary", index),
                            small(if deleting {
                                "Отмена · Esc"
                            } else {
                                "Копировать"
                            })
                            .px(px(6.))
                            .py(px(3.)),
                            if deleting {
                                Intent::CancelDelete
                            } else {
                                Intent::CopyNote(text.clone())
                            },
                            cx,
                        ))
                        .child(button(
                            ("delete", index),
                            small(if deleting {
                                "Удалить навсегда?"
                            } else {
                                "Удалить"
                            })
                            .px(px(6.))
                            .py(px(3.))
                            .when(deleting, |d| d.text_color(rgb(0xffaaaa))),
                            Intent::DeleteNote(index, text.clone()),
                            cx,
                        )),
                );
            list = list.child(line);
        }
        area.child(list)
    }
}

fn row_center(side: f32) -> Div {
    row()
        .justify_center()
        .flex_none()
        .size(px(side))
        .rounded(px(8.))
        .bg(rgb(SURFACE))
}

fn identity(app: &Launcher, i: usize, name: String, (status, color): (String, u32)) -> Div {
    let f = &app.rt.contacts[i];
    row()
        .gap(px(9.))
        .min_w_0()
        .flex_1()
        .h_full()
        .pl(px(6.))
        .child(app.avatar(i, 38., true))
        .child(
            column()
                .flex_1()
                .gap(px(2.))
                .child(title(name, 15., WHITE))
                .child(
                    row()
                        .gap(px(6.))
                        .text_color(rgb(DIM))
                        .child(icon(f.store.icon(), 13.).text_color(rgb(DIM)))
                        .child(small(status).min_w_0().flex_1().text_color(rgb(color))),
                ),
        )
}

fn friend_star(app: &Launcher, i: usize, name: &str, cx: &Context<Panel>) -> Option<Stateful<Div>> {
    let crate::social_actions::Action::Star(change) = app.friend_star_action(i)? else {
        return None;
    };
    let target = chat::Target::new(app, i);
    let (store, id) = target.peer;
    let (symbol, ink, hint) = if app.friend_starred(i) {
        ("star_on", STAR, "Убрать из избранного DASH")
    } else {
        ("star", DIM, "Добавить в избранное DASH")
    };
    Some(
        row()
            .flex_none()
            .size(px(32.))
            .justify_center()
            .rounded(px(9.))
            .child(icon(symbol, 18.).text_color(rgb(ink)))
            .id(format!(
                "overlay-star-{}-{id}-{i}-{}",
                store.icon(),
                app.friend_stars_version()
            ))
            .role(Role::Button)
            .aria_label(format!("{hint} · {name}"))
            .tooltip(move |_, cx| cx.new(|_| dialog::HeaderHint(hint.into())).into())
            .cursor_pointer()
            .hover(|style| style.bg(rgb(HOVER)))
            .active(|style| style.bg(rgb(0x3d3d3d)))
            .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if e.click_count() == 1 {
                    panel.toggle_friend_star(&target, change, w, cx);
                }
            })),
    )
}

fn friend(
    app: &Launcher,
    panel: &Panel,
    i: usize,
    same: bool,
    selected: bool,
    cx: &Context<Panel>,
) -> Div {
    let (store, id) = app.peer(i);
    let target = chat::Target::new(app, i);
    let f = &app.rt.contacts[i];
    let status = if app.peer_typing(target.peer) {
        ("Печатает…".into(), ACCENT)
    } else if panel.chat.has_draft(&target) {
        ("Черновик".into(), STAR)
    } else if same && f.playing() && !app.blocked(f.app, &f.game) {
        ("В вашей игре".into(), GREEN)
    } else {
        panel.friends.status(app, &target)
    };
    let name = app.friend_label(i);
    let star = friend_star(app, i, &name, cx);
    let label = format!("Написать · {name}");
    let unread = app.rt.messenger.unread(store, id);
    let chat = row()
        .flex_none()
        .gap(px(5.))
        .justify_center()
        .px(px(9.))
        .h(px(30.))
        .rounded(px(9.))
        .bg(rgb(if unread > 0 {
            WHITE
        } else if selected {
            PRIMARY
        } else {
            SURFACE
        }))
        .child(icon("chat", 15.).text_color(rgb(if unread > 0 { BG } else { SOFT })))
        .when(unread > 0, |d| {
            d.child(title(
                if unread > 99 {
                    "99+".to_owned()
                } else {
                    unread.to_string()
                },
                13.,
                BG,
            ))
        })
        .when(unread == 0, |d| {
            d.child(title(if selected { "↵" } else { "Чат" }, 13., WHITE))
        });
    row()
        .w_full()
        .h(px(friends::ROW_HEIGHT))
        .gap(px(3.))
        .rounded(px(9.))
        .when(selected, |d| d.bg(rgb(SELECTED)))
        .child(
            button(
                ("message", i),
                identity(app, i, name, status).pr(px(6.)).child(chat),
                Intent::Chat(target.clone()),
                cx,
            )
            .role(Role::Button)
            .aria_label(label),
        )
        .children(star)
        .child(
            button(
                ("profile", i),
                row()
                    .size(px(30.))
                    .flex_none()
                    .justify_center()
                    .child(icon("external", 14.).text_color(rgb(DIM))),
                Intent::Profile(target),
                cx,
            )
            .role(Role::Button)
            .aria_label("Открыть профиль в DASH")
            .tooltip(|_, cx| {
                cx.new(|_| dialog::HeaderHint("Профиль в DASH".into()))
                    .into()
            }),
        )
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.workspace.active = workspace::is_fullscreen(w);
        self.friends.reconcile(self.owner.read(cx));
        self.check_album(w, cx);
        self.prepare_award_badges(w, cx);
        self.prepare_chat(cx);
        self.prepare_pad(w, cx);
        self.prepare_drag(cx);
        self.watch_epic_chat(w, cx);
        self.acknowledge_overlay_chat(w, cx);
        let app = self.owner.read(cx);
        let Some(i) = self.session.game(app) else {
            return div().size_full().bg(rgb(BG));
        };
        let game = &app.games[i];
        let steam = self.guide_app(app);
        let width = album::width(w);
        let compact = f32::from(w.viewport_size().height) < 545. || width < 380.;
        if self.reading.open && steam != Some(self.reading.query.app) {
            self.reading.close();
            self.workspace.close(workspace::Win::Guides);
        }
        if self.workspace.active {
            return self.render_fullscreen(app, i, steam, w, cx);
        }
        let call = self.active_call_strip(app, width, cx);
        let dialog_height = f32::from(w.viewport_size().height)
            - if compact { 178. } else { 200. }
            - if call.is_some() { 60. } else { 0. }
            - if self.pad.visible { 53. } else { 0. };
        let (body, route) = if self.album.open() {
            let route = if self.album.gallery.selected.is_some() {
                "photo"
            } else {
                "album"
            };
            (self.photos(app, game, w, cx), route)
        } else if self.reading.open {
            let route = if self.reading.article.is_some() {
                "article"
            } else {
                "guides"
            };
            (
                self.guides_view(
                    game,
                    self.window_inner_width(workspace::Win::Guides, w),
                    self.window_inner_height(workspace::Win::Guides, w),
                    cx,
                ),
                route,
            )
        } else if let Some(dialog) = &self.chat.dialog {
            (
                self.dialog_view(
                    app,
                    dialog,
                    width,
                    dialog_height.max(1.),
                    cx,
                ),
                "dialog",
            )
        } else {
            match self.tab {
                Tab::Friends => (self.friends(app, game, cx), "friends"),
                Tab::Awards => {
                    let body = self.awards(app, i, cx);
                    (
                        body,
                        if self.achievements.reading() {
                            "award-reader"
                        } else {
                            "awards"
                        },
                    )
                }
                Tab::Notes => (self.note_list(app, cx), "notes"),
                Tab::Downloads => (self.downloads(app, cx), "downloads"),
                Tab::Time => (self.time(app, cx), "time"),
            }
        };
        // Keep the frame still. A new section gets one transition, while updates
        // to the clock, editor and message history keep the same animation ID.
        let body = if app.motion && !app.demo {
            body.relative()
                .with_animation(route, Animation::new(Duration::from_millis(150)), |d, t| {
                    let remaining = (1. - t).powi(3);
                    d.opacity(1. - 0.22 * remaining).top(px(5. * remaining))
                })
                .into_any_element()
        } else {
            body.into_any_element()
        };
        let footer = row()
            .w_full()
            .gap(px(if compact { 5. } else { 9. }))
            .pt(px(if compact { 7. } else { 12. }))
            .pb(px(if compact { 9. } else { 14. }))
            .mt(px(8.))
            .flex_none()
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(
                chip(
                    "game",
                    if compact {
                        "Игра"
                    } else {
                        "Игра в DASH"
                    },
                    Intent::Game,
                    cx,
                )
                .flex_1()
                .min_w_0(),
            )
            .when(self.tab == Tab::Downloads, |d| {
                d.child(
                    chip("download", "Все загрузки", Intent::Downloads, cx)
                        .flex_1()
                        .min_w_0(),
                )
            })
            .when(self.tab != Tab::Downloads && steam.is_some(), |d| {
                d.child(
                    chip(
                        "books-solid",
                        if compact {
                            "Гайды"
                        } else {
                            "Руководства"
                        },
                        Intent::Guide(reading::Command::Open),
                        cx,
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(
                    chip("people", "Сообщество", Intent::Community, cx)
                        .flex_1()
                        .min_w_0(),
                )
            });
        column()
            .relative()
            .size_full()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(0x414144))
            .bg(rgb(BG))
            .px(px(18.))
            .text_color(rgb(WHITE))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .capture_any_mouse_down(cx.listener(|panel, _, _, cx| panel.pad_pointer(None, cx)))
            .on_mouse_move(cx.listener(|panel, e: &MouseMoveEvent, _, cx| {
                panel.pad_pointer(Some(e.position), cx)
            }))
            .child(self.header(app, game, width, compact, cx))
            .children(call)
            .when(!self.album.open() && self.reading.article.is_none(), |d| {
                d.child(self.tabs(app, width, cx))
            })
            .child(body)
            .when(
                !self.pad.visible
                    && !self.reading.open
                    && self.chat.dialog.is_none()
                    && !self.album.open(),
                |d| d.child(footer),
            )
            .when(self.pad.visible, |d| d.child(self.pad_hints(app, width)))
            .children(self.call_banner(app, width + 38., cx))
            .children(self.exit_feedback(width + 38., cx))
            .children(self.pad_modal(app, w))
    }
}
