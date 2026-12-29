use super::super::*;
use crate::profile::editor::style::{palette, Action, Phase, State, PER_PAGE};

const BLUE: u32 = 0x67c1f5;
const GAP: f32 = 8.;

fn control(
    tile: Div,
    id: impl Into<SharedString>,
    s: &State,
    action: Action,
    cx: &mut Cx,
) -> Button {
    let stamp = s.token;
    tile.id(ElementId::Name(id.into()))
        .cursor_pointer()
        .active(|el| el.opacity(0.82))
        .on_click(cx.listener(move |me, _, _, cx| {
            cx.stop_propagation();
            me.style_action(stamp, action, cx);
        }))
}

fn button(
    x: f32,
    y: f32,
    w: f32,
    text: &'static str,
    action: Action,
    s: &State,
    cx: &mut Cx,
) -> Button {
    let primary = matches!(action, Action::Review | Action::Save);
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
    control(tile, format!("profile-style-{text}"), s, action, cx).hover(move |el| {
        el.bg(if primary {
            rgba(0x238edbff)
        } else {
            rgba(0xffffff29)
        })
    })
}

fn columns(w: f32, badges: bool) -> usize {
    if badges {
        if w >= 530. {
            2
        } else {
            1
        }
    } else if w >= 510. {
        3
    } else {
        2
    }
}

fn tinted(w: f32, h: f32, theme: &str) -> Div {
    let mut tile = rect(0., 0., w, h).rounded(px(4.)).overflow_hidden();
    if let Some((accent, panel, opacity)) = palette(theme) {
        tile = tile.bg(rgba(panel << 8 | u32::from(opacity))).child(fade(
            w,
            h,
            120.,
            accent << 8 | 0x80,
            accent << 8,
            1.,
        ));
    } else {
        tile = tile
            .bg(rgba(0xffffff0f))
            .child(glyph(14., h / 2., "steam", 20., SOFT));
    }
    tile
}

fn theme_name(s: &State, id: &str) -> String {
    s.themes
        .available
        .iter()
        .find(|t| t.id == id)
        .map_or_else(|| id.to_owned(), |t| t.title.clone())
}

fn previous_choice(s: &State, badges: bool) -> Option<String> {
    if !badges {
        return (s.theme() != s.original_theme()).then(|| theme_name(s, s.original_theme()));
    }
    Some(match s.current {
        None => "Без любимого значка".into(),
        Some(key) => s
            .items
            .iter()
            .find(|row| row.favorite_key == Some(key))
            .map_or_else(|| "Значок вне списка".into(), |row| row.badge.title.clone()),
    })
}

fn swatch(width: f32, id: &str) -> Div {
    let panel = tinted(width, 52., id);
    if palette(id).is_none() {
        return panel;
    }
    let left = (width * 0.13).round();
    let inner = width - 2. * left;
    let column = (inner * 0.65).round();
    let card = rect(left, 6., inner, 46.)
        .rounded_t(px(2.))
        .bg(rgba(0x0000003a))
        .child(rect(6., 5., 16., 16.).rounded(px(1.)).bg(rgba(0xffffff60)))
        .child(rect(27., 7., column - 35., 4.).bg(rgba(0xffffff80)))
        .child(rect(27., 15., column - 45., 2.).bg(rgba(0xffffff44)))
        .child(rect(6., 26., column - 9., 20.).bg(rgba(0x0000004a)))
        .child(rect(column + 2., 26., inner - column - 8., 20.).bg(rgba(0xffffff26)));
    panel.child(card)
}

fn badge_preview(s: &State, w: f32) -> Div {
    let badge = s.badge().and_then(|key| {
        s.items
            .iter()
            .enumerate()
            .find(|(_, item)| item.favorite_key == Some(key))
    });
    let mut d = rect(0., 0., w, 100.).rounded(px(5.)).bg(rgba(0x0000004d));
    if let Some((index, row)) = badge {
        let detail = [&row.badge.detail, &row.xp]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ");
        d = d
            .child(rect(12., 14., 72., 72.).child(visitor::badge_art(&row.badge, index % 4, 72.)))
            .child(label(
                100.,
                38.,
                w - 114.,
                row.badge.title.clone(),
                18.,
                MED,
                WHITE,
            ))
            .child(label(100., 65., w - 114., detail, 14., REG, SOFT));
    } else {
        let title = if s.badge().is_some() {
            "Текущий значок вне списка"
        } else {
            "Без любимого значка"
        };
        d = d.child(glyph(22., 50., "trophy", 34., MUTED)).child(label(
            76.,
            50.,
            w - 90.,
            title,
            17.,
            REG,
            SOFT,
        ));
    }
    d
}

fn picker(mut d: Div, s: &State, badges: bool, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
    let cols = columns(w, badges);
    let width = ((w + GAP) / cols as f32).floor() - GAP;
    let height = if badges { 64. } else { 86. };
    let start = s.page * PER_PAGE;
    let count = s.count().saturating_sub(start).min(PER_PAGE);
    if count == 0 {
        let hint = if badges {
            "Нет доступных значков"
        } else {
            "Steam не предоставил список тем"
        };
        return (
            d.child(label(0., y + 20., w, hint, 15., REG, SOFT)),
            y + 48.,
        );
    }
    for offset in 0..count {
        let i = start + offset;
        let x = (offset % cols) as f32 * (width + GAP);
        let top = y + (offset / cols) as f32 * (height + GAP);
        let mut tile = rect(x, top, width, height)
            .rounded(px(5.))
            .bg(rgba(0xffffff0d))
            .overflow_hidden();
        let selected = if badges {
            let Some(item) = s.items.get(i) else { continue };
            tile = tile
                .child(rect(8., 10., 44., 44.).child(visitor::badge_art(&item.badge, i % 4, 44.)))
                .child(label(
                    62.,
                    22.,
                    width - 94.,
                    item.badge.title.clone(),
                    15.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    62.,
                    44.,
                    width - 94.,
                    item.badge.detail.clone(),
                    13.,
                    REG,
                    SOFT,
                ));
            item.favorite_key == s.badge()
        } else {
            let Some(theme) = s.themes.available.get(i) else {
                continue;
            };
            tile = tile.child(swatch(width, &theme.id)).child(label(
                10.,
                68.,
                width - 20.,
                theme.title.clone(),
                14.,
                MED,
                WHITE,
            ));
            theme.id == s.theme()
        };
        if selected {
            tile = tile.border_1().border_color(rgb(BLUE)).child(
                rect(width - 30., 8., 22., 22.)
                    .rounded_full()
                    .bg(rgb(0x1d7abc))
                    .child(glyph(4., 11., "check", 14., WHITE)),
            );
        }
        d = d.child(
            control(tile, format!("profile-style-{i}"), s, Action::Pick(i), cx)
                .hover(|el| el.bg(rgba(0xffffff20))),
        );
    }
    let end = y + (height + GAP) * count.div_ceil(cols) as f32;
    (d, end)
}

fn pager(mut d: Div, s: &State, w: f32, y: f32, cx: &mut Cx) -> Div {
    let pages = s.count().div_ceil(PER_PAGE);
    if pages <= 1 {
        return d;
    }
    d = d.child(
        label(
            w - 181.,
            y + 18.,
            88.,
            format!("{} / {pages}", s.page + 1),
            14.,
            MED,
            SOFT,
        )
        .text_align(TextAlign::Right),
    );
    for (name, x, next) in [
        ("left", w - 80., s.page.checked_sub(1)),
        ("right", w - 36., (s.page + 1 < pages).then_some(s.page + 1)),
    ] {
        let tile = rect(x, y, 36., 36.)
            .rounded(px(4.))
            .bg(rgba(0xffffff18))
            .child(glyph(10., 18., name, 16., WHITE));
        d = if let Some(n) = next {
            d.child(
                control(
                    tile,
                    format!("profile-style-{name}"),
                    s,
                    Action::Page(n),
                    cx,
                )
                .hover(|el| el.bg(rgba(0xffffff29))),
            )
        } else {
            d.child(tile.opacity(0.34))
        };
    }
    d
}

impl Launcher {
    pub(super) fn theme_panel(&self, w: f32, cx: &mut Cx) -> (Div, f32) {
        self.style_panel(w, false, cx)
    }

    pub(super) fn badge_panel(&self, w: f32, cx: &mut Cx) -> (Div, f32) {
        self.style_panel(w, true, cx)
    }

    fn theme_preview(&self, s: &State, w: f32) -> Div {
        let owner = self.rt.steam.id.unwrap_or_default();
        let h = 100.;
        let mut tile = rect(0., 0., w, h)
            .rounded(px(5.))
            .overflow_hidden()
            .bg(rgb(0x152332));
        if let Some(bg) = self.profile_media(owner, Slot::Background, w, h, 0.) {
            tile = tile.child(bg);
        }
        let photo = self.steam_portrait(owner, 64.).unwrap_or_else(|| {
            rect(0., 0., 64., 64.)
                .bg(rgba(0x00000044))
                .child(glyph(16., 32., "person", 32., SOFT))
        });
        let name = if self.rt.steam.name.is_empty() {
            format!("Steam · {owner}")
        } else {
            self.rt.steam.name.clone()
        };
        let subtitle = if palette(s.theme()).is_some() {
            theme_name(s, s.theme())
        } else {
            format!("{} · Цвета недоступны", theme_name(s, s.theme()))
        };
        tile.child(tinted(w, h, s.theme()))
            .child(fade(w, h, 90., 0x00000066, 0x00000000, 1.))
            .child(rect(18., 18., 64., 64.).child(photo))
            .child(label(102., 37., w - 120., name, 21., MED, WHITE))
            .child(label(102., 66., w - 120., subtitle, 15., REG, WHITE))
    }

    fn style_panel(&self, w: f32, badges: bool, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.decorations.editor.style;
        let mut d = rect(0., 0., w, 0.);
        if matches!(s.phase, Phase::Loading | Phase::Offline) {
            let note = if s.phase == Phase::Loading {
                "Загрузка данных Steam…"
            } else {
                s.notice.unwrap_or("Данные Steam недоступны")
            };
            d = d.child(label(0., 19., w, note, 16., REG, SOFT));
            if s.phase == Phase::Offline {
                d = d.child(button(0., 46., 128., "Обновить", Action::Retry, s, cx));
            }
            return (d.h(px(96.)), 96.);
        }
        let preview = if badges {
            badge_preview(s, w)
        } else {
            self.theme_preview(s, w)
        };
        d = d.child(preview.id("profile-style-preview"));
        let mut y = 116.;
        if matches!(s.phase, Phase::Review | Phase::Saving) {
            let account = self.rt.steam.id.unwrap_or_default();
            d = d.child(label(
                0.,
                y + 10.,
                w,
                format!("Профиль Steam · {account}"),
                14.,
                MED,
                BLUE,
            ));
            y += 28.;
            if let Some(previous) = previous_choice(s, badges) {
                d = d.child(label(
                    0.,
                    y + 10.,
                    w,
                    format!("Сейчас · {previous}"),
                    14.,
                    REG,
                    SOFT,
                ));
                y += 28.;
            }
            if !badges && s.hide_awards() != s.themes.hide_profile_awards {
                if let Some(hide) = s.hide_awards() {
                    let status = if hide {
                        "Награды профиля будут скрыты"
                    } else {
                        "Награды профиля будут видны"
                    };
                    d = d.child(label(0., y + 10., w, status, 14., REG, SOFT));
                    y += 28.;
                }
            }
            y += 8.;
            if s.phase == Phase::Saving {
                d = d.child(label(0., y + 18., w, "Сохраняем в Steam…", 15., MED, BLUE));
            } else {
                d = d
                    .child(button(
                        0.,
                        y,
                        181.,
                        "Сохранить в Steam",
                        Action::Save,
                        s,
                        cx,
                    ))
                    .child(button(190., y, 96., "Назад", Action::Back, s, cx));
            }
            y += 46.;
            return (d.h(px(y)), y);
        }
        if let Some(note) = s.notice.or(s.limited) {
            d = d.child(label(
                0.,
                y + 10.,
                w,
                note,
                14.,
                REG,
                if s.notice.is_some() { GREEN } else { SOFT },
            ));
            y += 29.;
        }
        if badges {
            if s.badge().is_some() {
                d = d.child(button(0., y, 142., "Убрать значок", Action::Remove, s, cx));
            } else {
                d = d.child(label(0., y + 18., w - 186., "Мои значки", 16., MED, WHITE));
            }
        } else {
            let mut tick = rect(0., 9., 18., 18.)
                .rounded(px(3.))
                .bg(rgba(0x00000066))
                .border_1()
                .border_color(rgba(0xffffff44));
            if s.hide_awards() == Some(true) {
                tick = tick
                    .bg(rgb(0x1977be))
                    .child(glyph(2., 9., "check", 14., WHITE));
            }
            let toggle = rect(0., y, 230., 36.).child(tick).child(label(
                28.,
                18.,
                202.,
                "Скрыть награды профиля",
                14.,
                REG,
                WHITE,
            ));
            d = if s.hide_awards().is_some() {
                d.child(control(
                    toggle,
                    "style-hide-awards",
                    s,
                    Action::ToggleAwards,
                    cx,
                ))
            } else {
                d.child(toggle.opacity(0.45))
            };
            if w < 425. && s.count() > PER_PAGE {
                y += 40.;
            }
        }
        d = pager(d, s, w, y, cx);
        (d, y) = picker(d, s, badges, w, y + 46., cx);
        y += 6.;
        if s.demo {
            d = d.child(label(
                0.,
                y + 18.,
                w - 120.,
                "Только предпросмотр",
                14.,
                REG,
                SOFT,
            ));
        }
        if s.dirty() {
            let x = if s.demo { w - 108. } else { w - 250. };
            d = d.child(button(x, y, 108., "Сбросить", Action::Reset, s, cx));
            if !s.demo {
                d = d.child(button(
                    w - 132.,
                    y,
                    132.,
                    "Проверить",
                    Action::Review,
                    s,
                    cx,
                ));
            }
        } else if !s.demo {
            d = d.child(button(w - 112., y, 112., "Обновить", Action::Retry, s, cx));
        }
        y += 44.;
        (d.h(px(y)), y)
    }
}
