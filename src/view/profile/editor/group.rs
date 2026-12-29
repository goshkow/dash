use super::super::*;
use crate::profile::editor::group::{Action, Item, Phase, State, PER_PAGE};
use crate::view::product_page::{lines, paragraph};

const BLUE: u32 = 0x67c1f5;
const FIELDS: [&str; 3] = ["Страна", "Регион", "Город"];

fn clickable(d: Div, s: &State, action: Action, enabled: bool, cx: &mut Cx) -> Button {
    let stamp = s.token;
    let d = d.id(format!("profile-group-{action:?}"));
    if !enabled {
        return d.opacity(0.45);
    }
    d.cursor_pointer()
        .hover(|style| style.bg(rgba(0x67c1f546)))
        .active(|style| style.opacity(0.75))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.group_action(stamp, action, cx);
        }))
}

fn button(
    s: &State,
    [x, y, w]: [f32; 3],
    text: &'static str,
    action: Action,
    cx: &mut Cx,
) -> Button {
    let primary = matches!(action, Action::Review | Action::Save | Action::Retry);
    let enabled = match action {
        Action::Reset | Action::Review => s.dirty(),
        Action::Save => !s.demo,
        Action::Hide => !s.draft[s.field].code.is_empty(),
        _ => true,
    };
    let d = rect(x, y, w, 38.)
        .rounded(px(6.))
        .bg(if primary {
            rgb(0x1571b7)
        } else {
            rgba(0xffffff16)
        })
        .child(label(0., 19., w, text, 14., MED, WHITE).text_align(TextAlign::Center));
    clickable(d, s, action, enabled, cx)
}

fn group_image(row: &Item, side: f32) -> Div {
    if !row.image.is_empty() {
        return visitor::artwork(&row.image, side, side, false);
    }
    rect(0., 0., side, side)
        .rounded(px(5.))
        .bg(rgb(0x274159))
        .child(glyph(side * 0.22, side * 0.5, "people", side * 0.56, BLUE))
}

fn search(s: &State, y: f32, w: f32, cx: &mut Cx) -> Div {
    let hint = if !s.location {
        "Поиск по моим группам"
    } else {
        ["Страна или код (RU, US)", "Поиск региона", "Поиск города"][s.field]
    };
    let stamp = s.token;
    let field = rect(0., 0., w, 38.)
        .id("profile-group-search")
        .rounded(px(5.))
        .bg(rgba(0x00000055))
        .border_1()
        .border_color(if s.focused {
            rgb(BLUE)
        } else {
            rgba(0xffffff22)
        })
        .cursor_text()
        .child(glyph(11., 18., "search", 16., SOFT))
        .child(rect(36., 3., w - 68., 30.).child(s.search.field(hint, s.focused, 14.)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                if app.popup == D::None && app.group_matches(stamp) {
                    let state = &mut app.rt.decorations.editor.group;
                    state.focused = true;
                    state.search.place(e.position.x, e.modifiers.shift);
                    cx.stop_propagation();
                    cx.notify();
                }
            }),
        )
        .when(s.focused, |el| {
            el.on_mouse_down_out(cx.listener(move |app, _, _, cx| {
                if app.group_matches(stamp) {
                    app.rt.decorations.editor.group.focused = false;
                    cx.notify();
                }
            }))
        });
    rect(0., y, w, 38.)
        .child(field)
        .when(!s.search.text.is_empty(), |d| {
            let clear = rect(w - 33., 3., 30., 32.)
                .rounded(px(4.))
                .occlude()
                .child(glyph(7., 16., "x", 16., SOFT));
            d.child(clickable(clear, s, Action::ClearSearch, true, cx))
        })
}

fn choices(mut d: Div, s: &State, mut y: f32, w: f32, cx: &mut Cx) -> (Div, f32) {
    let cols = if w >= 530. { 2 } else { 1 };
    let width = (w + 8.) / cols as f32 - 8.;
    let start = s.page * PER_PAGE;
    let page = &s.results[start..s.results.len().min(start + PER_PAGE)];
    for (n, &index) in page.iter().enumerate() {
        let item = &s.choices()[index];
        let selected = item.code == s.draft[s.field].code;
        let x = (n % cols) as f32 * (width + 8.);
        let top = y + (n / cols) as f32 * 46.;
        let mut row = rect(x, top, width, 40.)
            .rounded(px(5.))
            .bg(rgba(if selected { 0x2884bd66 } else { 0xffffff0c }));
        let left = if !s.location {
            row = row.child(rect(6., 6., 28., 28.).child(group_image(item, 28.)));
            44.
        } else if s.field == 0 {
            row = row.child(label(11., 20., 26., item.code.clone(), 12., MED, BLUE));
            42.
        } else {
            12.
        };
        row = row.child(label(
            left,
            20.,
            width - left - 32.,
            item.name.clone(),
            14.,
            REG,
            WHITE,
        ));
        if selected {
            row = row.child(glyph(width - 26., 20., "check", 16., BLUE));
        }
        d = d.child(clickable(row, s, Action::Pick(index), true, cx));
    }
    if page.is_empty() {
        let msg = if !s.search.text.is_empty() {
            "Ничего не найдено"
        } else if !s.location {
            "Вы пока не состоите в группах Steam"
        } else {
            "В Steam нет доступных вариантов"
        };
        d = d.child(label(0., y + 20., w, msg, 14., REG, MUTED));
        y += 46.;
    } else {
        y += page.len().div_ceil(cols) as f32 * 46.;
    }
    let pages = s.results.len().div_ceil(PER_PAGE);
    if pages > 1 {
        d = d.child(label(
            0.,
            y + 17.,
            w - 94.,
            format!(
                "{} из {}  ·  Найдено {}",
                s.page + 1,
                pages,
                s.results.len()
            ),
            13.,
            REG,
            SOFT,
        ));
        for (x, icon, n) in [
            (w - 84., "left", s.page.wrapping_sub(1)),
            (w - 38., "right", s.page + 1),
        ] {
            let arrow = rect(x, y, 38., 34.)
                .rounded(px(5.))
                .bg(rgba(0xffffff16))
                .child(glyph(11., 17., icon, 16., WHITE));
            d = d.child(clickable(arrow, s, Action::Page(n), n < pages, cx));
        }
        y += 42.;
    }
    (d, y + 8.)
}

impl Launcher {
    fn group_preview(&self, w: f32, y: f32, s: &State, original: bool, cx: &Cx) -> (Button, f32) {
        let selected = if original { &s.original } else { &s.draft };
        let first = &selected[0];
        let name = if first.code.is_empty() {
            if s.location {
                "Не указано"
            } else {
                "Группа не выбрана"
            }
            .to_owned()
        } else {
            selected
                .iter()
                .rev()
                .filter(|row| !row.code.is_empty())
                .map(|row| row.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let subtitle = if original || !s.dirty() {
            "Сейчас в профиле"
        } else {
            "Предпросмотр"
        };
        let photo = if s.location {
            self.steam_portrait(self.rt.steam.id.unwrap_or_default(), 50.)
                .unwrap_or_else(|| {
                    rect(0., 0., 50., 50.)
                        .rounded(px(4.))
                        .bg(rgb(0x274159))
                        .child(glyph(12., 25., "person", 26., BLUE))
                })
        } else {
            group_image(first, 50.)
        };
        let flag = s.location && !first.image.is_empty();
        let left = if flag { 104. } else { 80. };
        let width = w - left - 14.;
        let count = lines(&name, width, 16., REG, cx).max(1);
        let h = 80. + (count - 1) as f32 * 21.;
        let mut d = rect(0., y, w, h)
            .rounded(px(6.))
            .bg(rgb(0x152332))
            .child(rect(15., 15., 50., 50.).child(photo))
            .child(label(80., 25., w - 94., subtitle, 13., MED, BLUE));
        if flag {
            d = d.child(rect(80., 45., 16., 11.).child(visitor::artwork(
                &first.image,
                16.,
                11.,
                true,
            )));
        }
        let id = if original {
            "group-before"
        } else {
            "group-after"
        };
        let name = paragraph(&name, width, 16., 21., count, WHITE)
            .left(px(left))
            .top(px(40.));
        (d.child(name).id(id), h)
    }

    pub(super) fn group_panel(&self, w: f32, location: bool, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.decorations.editor.group;
        let mut d = rect(0., 0., w, 0.);
        if s.phase == Phase::Failed {
            let title = if s.dirty() {
                "Сбросить и обновить"
            } else {
                "Повторить"
            };
            d = d
                .child(
                    rect(0., 0., w, 62.)
                        .text_color(rgb(SOFT))
                        .text_size(px(14.))
                        .child(s.notice.unwrap_or("Данные Steam недоступны")),
                )
                .child(button(s, [0., 66., 184.], title, Action::Retry, cx));
            return (d.h(px(104.)), 104.);
        }
        if s.location != location || (s.phase == Phase::Loading && s.field == 0) {
            return (
                rect(0., 0., w, 46.).child(label(
                    0.,
                    20.,
                    w,
                    "Загружаем данные Steam…",
                    15.,
                    MED,
                    SOFT,
                )),
                46.,
            );
        }
        let review = matches!(s.phase, Phase::Review | Phase::Saving);
        let mut y = 0.;
        if review {
            let (before, h) = self.group_preview(w, 0., s, true, cx);
            d = d.child(before);
            y += h + 8.;
        }
        let (preview, h) = self.group_preview(w, y, s, false, cx);
        d = d.child(preview);
        y += h + 14.;
        if review {
            let account = self.rt.steam.id.unwrap_or_default();
            d = d.child(label(
                0.,
                y + 12.,
                w,
                format!("Профиль Steam · {account}"),
                14.,
                MED,
                BLUE,
            ));
            if s.saving() {
                d = d.child(label(
                    0.,
                    y + 51.,
                    w,
                    "Сохраняем и проверяем в Steam…",
                    15.,
                    MED,
                    SOFT,
                ));
            } else {
                let msg = if s.demo {
                    "В деморежиме сохранение недоступно"
                } else if location {
                    "Изменить местоположение в профиле?"
                } else {
                    "Сменить основную группу?"
                };
                d = d
                    .child(label(0., y + 37., w, msg, 15., REG, WHITE))
                    .child(button(
                        s,
                        [w - 104., y + 64., 104.],
                        "Назад",
                        Action::Back,
                        cx,
                    ))
                    .child(button(
                        s,
                        [0., y + 64., 180.],
                        "Сохранить в Steam",
                        Action::Save,
                        cx,
                    ));
            }
            return (d.h(px(y + 102.)), y + 102.);
        }
        if location {
            let fw = (w - 16.) / 3.;
            for (i, title) in FIELDS.into_iter().enumerate() {
                let item = &s.draft[i];
                let value = if item.code.is_empty() {
                    "Не указано".to_owned()
                } else {
                    item.name.clone()
                };
                let field = rect(i as f32 * (fw + 8.), y, fw, 58.)
                    .rounded(px(5.))
                    .bg(rgba(if i == s.field { 0x2884bd66 } else { 0xffffff10 }))
                    .child(label(10., 17., fw - 20., title, 12., MED, BLUE))
                    .child(label(10., 39., fw - 20., value, 14., REG, WHITE));
                d = d.child(clickable(
                    field,
                    s,
                    Action::Field(i),
                    s.enabled(i) && s.phase == Phase::Ready,
                    cx,
                ));
            }
            y += 68.;
            if s.phase == Phase::Loading || s.missing() {
                let note = s.notice.unwrap_or("Загружаем варианты…");
                d = d.child(label(0., y + 18., w, note, 14., REG, SOFT));
                if s.phase == Phase::Ready {
                    d = d.child(button(
                        s,
                        [0., y + 46., 128.],
                        "Повторить",
                        Action::Retry,
                        cx,
                    ));
                }
                return (d.h(px(y + 86.)), y + 86.);
            }
            d = d.child(button(
                s,
                [w - 114., y, 114.],
                "Не указывать",
                Action::Hide,
                cx,
            ));
        }
        d = d.child(search(s, y, if location { w - 122. } else { w }, cx));
        (d, y) = choices(d, s, y + 48., w, cx);
        if let Some(msg) = s.notice {
            d = d.child(
                rect(0., y, w, 46.)
                    .text_size(px(14.))
                    .text_color(rgb(if s.saved { GREEN } else { SOFT }))
                    .child(msg),
            );
            y += 46.;
        }
        d = d
            .child(button(
                s,
                [w - 274., y, 110.],
                "Сбросить",
                Action::Reset,
                cx,
            ))
            .child(button(
                s,
                [w - 156., y, 156.],
                "Продолжить",
                Action::Review,
                cx,
            ));
        (d.h(px(y + 38.)), y + 38.)
    }
}
