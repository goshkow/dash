use super::super::*;
use crate::profile::editor::modifier::{Action, Phase, State, PER_PAGE};
use dash_cm::profile_modifier::Modifier;
use gpui::{App, ObjectFit, Window};

const BLUE: u32 = 0x67c1f5;
const GAP: f32 = 8.;

fn control(tile: Div, id: String, state: &State, action: Action, cx: &mut Cx) -> Button {
    let stamp = state.token;
    tile.id(ElementId::Name(id.into()))
        .cursor_pointer()
        .active(|el| el.opacity(0.82))
        .on_click(cx.listener(move |me, _, _, cx| {
            cx.stop_propagation();
            me.modifier_action(stamp, action, cx);
        }))
}

fn button(
    x: f32,
    y: f32,
    w: f32,
    text: &'static str,
    action: Action,
    state: &State,
    cx: &mut Cx,
) -> Button {
    let primary = matches!(action, Action::Confirm | Action::Review);
    let tile = rect(x, y, w, 36.)
        .rounded(px(4.))
        .bg(if primary {
            rgba(0x1977beff)
        } else {
            rgba(0xffffff16)
        })
        .flex()
        .justify_center()
        .items_center()
        .child(font(text, 14., MED, WHITE));
    control(tile, format!("modifier-{text}"), state, action, cx).hover(move |el| {
        el.bg(if primary {
            rgba(0x238edbff)
        } else {
            rgba(0xffffff29)
        })
    })
}

fn artwork(item: &Modifier, demo: bool, w: f32, h: f32, preview: bool) -> Div {
    let tile = rect(0., 0., w, h)
        .rounded(px(4.))
        .overflow_hidden()
        .bg(rgba(0x0000004d));
    if let Some(url) = &item.picture {
        let key = (url.clone(), false);
        let image =
            img(move |window: &mut Window, cx: &mut App| wardrobe::cached(&key, window, cx));
        return tile.child(
            art::framed(image, w, h, 4.)
                .object_fit(ObjectFit::Contain)
                .id(format!("modifier-art-{}-{preview}", item.id)),
        );
    }
    if demo {
        let key = match item.appid {
            1091500 => "cyberpunk",
            367520 => "hollow-knight",
            _ => "rdr2",
        };
        return tile.child(picture(key, Small, w, h, 4.));
    }
    tile.child(glyph(w / 2. - 16., h / 2., "steam", 32., SOFT))
}

fn preview(state: &State, w: f32) -> Div {
    let tile = rect(0., 0., w, 112.).rounded(px(5.)).bg(rgba(0x0000004d));
    let Some(item) = state.preview() else {
        return tile
            .child(glyph(22., 56., "steam", 36., SOFT))
            .child(label(
                78.,
                43.,
                w - 90.,
                "Обычное оформление",
                17.,
                MED,
                WHITE,
            ))
            .child(label(
                78.,
                70.,
                w - 90.,
                "Игровой профиль не выбран",
                14.,
                REG,
                SOFT,
            ));
    };
    let width = (w * 0.36).min(202.);
    let left = width + 14.;
    let active = state.data.active.is_some();
    tile.child(artwork(item, state.demo, width, 112., true))
        .child(label(
            left,
            29.,
            w - left - 10.,
            if active {
                "Активный профиль"
            } else {
                "Предпросмотр"
            },
            14.,
            MED,
            BLUE,
        ))
        .child(label(
            left,
            60.,
            w - left - 10.,
            item.title.clone(),
            17.,
            MED,
            WHITE,
        ))
        .child(label(
            left,
            86.,
            w - left - 10.,
            if state.demo {
                "Пример оформления"
            } else {
                "Steam"
            },
            13.,
            REG,
            SOFT,
        ))
}

fn picker(mut d: Div, s: &State, w: f32, mut y: f32, cx: &mut Cx) -> (Div, f32) {
    let pages = s.data.items.len().div_ceil(PER_PAGE);
    if pages > 1 {
        d = d.child(label(
            0.,
            y + 18.,
            w - 200.,
            format!("{} из {pages}", s.page + 1),
            14.,
            REG,
            SOFT,
        ));
        if s.page > 0 {
            d = d.child(button(
                w - 188.,
                y,
                90.,
                "Назад",
                Action::Page(s.page - 1),
                s,
                cx,
            ));
        }
        if s.page + 1 < pages {
            d = d.child(button(
                w - 90.,
                y,
                90.,
                "Далее",
                Action::Page(s.page + 1),
                s,
                cx,
            ));
        }
        y += 46.;
    }
    let columns = if w >= 510. { 3 } else { 2 };
    let width = (w + GAP) / columns as f32 - GAP;
    let start = s.page * PER_PAGE;
    let count = s.data.items.len().saturating_sub(start).min(PER_PAGE);
    for offset in 0..count {
        let index = start + offset;
        let item = &s.data.items[index];
        let x = (offset % columns) as f32 * (width + GAP);
        let top = y + (offset / columns) as f32 * (124. + GAP);
        let mut tile = rect(x, top, width, 124.)
            .rounded(px(4.))
            .bg(rgba(0xffffff0d))
            .child(artwork(item, s.demo, width, 90., false))
            .child(label(
                9.,
                107.,
                width - 18.,
                item.title.clone(),
                14.,
                MED,
                WHITE,
            ));
        if s.selected == Some(index) {
            tile = tile.border_1().border_color(rgb(BLUE)).child(
                rect(width - 30., 8., 22., 22.)
                    .rounded_full()
                    .bg(rgb(0x1d7abc))
                    .child(glyph(4., 11., "check", 14., WHITE)),
            );
        }
        d = d.child(
            control(
                tile,
                format!("modifier-tile-{index}"),
                s,
                Action::Pick(index),
                cx,
            )
            .hover(|el| el.bg(rgba(0xffffff20))),
        );
    }
    (d, y + count.div_ceil(columns) as f32 * (124. + GAP))
}

impl Launcher {
    pub(super) fn modifier_panel(&self, w: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.decorations.editor.modifier;
        let mut d = rect(0., 0., w, 0.);
        if matches!(s.phase, Phase::Offline | Phase::Loading) {
            let note = if s.phase == Phase::Loading {
                "Загружаем игровые профили…"
            } else {
                s.notice.unwrap_or("Данные Steam недоступны")
            };
            d = d.child(label(0., 19., w, note, 16., REG, SOFT));
            if s.phase == Phase::Offline {
                d = d.child(button(0., 46., 128., "Повторить", Action::Retry, s, cx));
            }
            return (d.h(px(96.)), 96.);
        }
        let active = s.data.active.is_some();
        d = d.child(preview(s, w).id("modifier-preview"));
        let mut y = 124.;
        if matches!(s.phase, Phase::Review | Phase::Saving) {
            let question = if active {
                "Отключить игровой профиль?"
            } else {
                "Применить игровой профиль?"
            };
            d = d
                .child(label(0., y + 12., w, question, 16., MED, WHITE))
                .child(label(
                    0.,
                    y + 39.,
                    w,
                    format!("Профиль Steam · {}", self.rt.steam.id.unwrap_or_default()),
                    14.,
                    MED,
                    BLUE,
                ));
            y += 62.;
            if s.saving() {
                d = d.child(label(
                    0.,
                    y + 18.,
                    w,
                    "Ждём подтверждения Steam…",
                    14.,
                    REG,
                    SOFT,
                ));
            } else {
                let confirm = if active {
                    "Да, отключить"
                } else {
                    "Да, применить"
                };
                d = d
                    .child(button(0., y, 158., confirm, Action::Confirm, s, cx))
                    .child(button(166., y, 98., "Назад", Action::Back, s, cx));
            }
            y += 46.;
            return (d.h(px(y)), y);
        }
        if let Some(note) = s.notice {
            d = d.child(label(0., y + 11., w, note, 14., MED, GREEN));
            y += 28.;
        }
        let hint = if active {
            "Чтобы выбрать другой, отключите текущий."
        } else if s.data.items.is_empty() {
            "Нет доступных игровых профилей Steam."
        } else {
            "Игровой профиль заменяет обычную тему."
        };
        d = d.child(label(0., y + 10., w, hint, 14., REG, SOFT));
        y += 33.;
        if active {
            d = d.child(button(0., y, 150., "Отключить", Action::Disable, s, cx));
            y += 46.;
        } else if !s.data.items.is_empty() {
            if s.dirty() {
                d = d
                    .child(button(0., y, 150., "Применить", Action::Review, s, cx))
                    .child(button(158., y, 98., "Сбросить", Action::Back, s, cx));
                y += 46.;
            }
            (d, y) = picker(d, s, w, y, cx);
        }
        (d.h(px(y)), y)
    }
}
