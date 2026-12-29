use super::product_page::{lines, paragraph};
use super::*;
use crate::extras::{Action, SIZE};

impl Launcher {
    pub(super) fn extras_page(&self, parent: u32, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.extras;
        let mut d = rect(0., 0., w, h)
            .child(btn(
                "extras-back",
                0.,
                40.,
                40.,
                40.,
                "",
                "back",
                A::Back,
                cx,
            ))
            .child(label(
                57.,
                59.,
                w - 57.,
                if w < 546. {
                    "Дополнения"
                } else {
                    "Дополнительный контент"
                },
                if w < 670. { 24. } else { 29. },
                BOLD,
                WHITE,
            ));
        if parent != s.parent || self.blocked(parent, &s.title) {
            return (d, h);
        }
        let pages = s.ids.len().div_ceil(SIZE);
        let right = if pages > 1 { 202. } else { 0. };
        d = d.child(glyph(0., 111., "steam", 17., SOFT)).child(label(
            26.,
            111.,
            w - right - 30.,
            s.title.clone(),
            16.,
            MED,
            SOFT,
        ));
        if pages > 1 {
            d = d.child(
                label(
                    w - 208.,
                    111.,
                    100.,
                    format!("{}  /  {}", s.page + 1, pages),
                    15.,
                    MED,
                    MUTED,
                )
                .text_align(TextAlign::Right),
            );
            for (id, x, to) in [
                ("left", w - 88., s.page.saturating_sub(1)),
                ("right", w - 40., (s.page + 1).min(pages - 1)),
            ] {
                d = d.child(
                    btn(
                        format!("extras-{id}"),
                        x,
                        93.,
                        40.,
                        36.,
                        "",
                        id,
                        A::Extras(Action::Page(parent, to)),
                        cx,
                    )
                    .opacity(if to == s.page || s.busy.is_some() {
                        0.38
                    } else {
                        1.
                    }),
                );
            }
        }
        let mut y = 150.;
        if s.busy.is_some() {
            return (d.child(self.loading_rows(0., y, w, 4)), h);
        }
        let licenses = self.extra_licenses(parent);
        let target = Target::Steam(parent);
        let selected = self.rt.preferred_owner(&target);
        let published = licenses.iter().find(|(slot, _)| Some(*slot) == selected);
        if let Some((owner, ids)) = published.filter(|_| self.installed_parent(parent).is_some()) {
            let keys = self
                .rt
                .transfers
                .iter()
                .find(|t| t.matches(&target) && self.rt.installs.contains(&target));
            let x = w - 188.;
            let mut section = panel(0., y, w, 82., 14.)
                .child(label(
                    18.,
                    26.,
                    x - 26.,
                    format!("Лицензии на дополнения · {}", ids.len()),
                    16.,
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    18.,
                    55.,
                    x - 26.,
                    if w >= 785. {
                        "Проверка обновит игру и скачает доступные файлы дополнений."
                    } else {
                        "Вместе с файлами игры"
                    },
                    14.,
                    REG,
                    SOFT,
                ));
            section = if let Some(t) = keys {
                section.child(btn(
                    "extra-progress",
                    x,
                    20.,
                    170.,
                    42.,
                    self.rt.installs.label(t),
                    "download",
                    A::Go(P::Downloads),
                    cx,
                ))
            } else {
                section.child(btn(
                    "extra-verify",
                    x,
                    20.,
                    170.,
                    42.,
                    "Проверить файлы",
                    "check",
                    A::Extras(Action::Verify(parent, *owner)),
                    cx,
                ))
            };
            d = d.child(section);
            y += 98.;
        }
        let first = y;
        let items = s.items.iter().filter(|v| !self.blocked(v.id, &v.name));
        let compact = w < 665.;
        let pad = 18.;
        let art_w = if compact {
            w - 2. * pad
        } else {
            (w * 0.28).clamp(194., 340.)
        };
        let art_h = art_w * 215. / 460.;
        let tx = if compact { pad } else { art_w + 2. * pad + 4. };
        let text_w = w - tx - pad;
        for v in items {
            let has_art = v.art.is_some();
            let top = if compact && has_art {
                art_h + 2. * pad
            } else {
                pad
            };
            let text_x = if !has_art { pad } else { tx };
            let tw = if !has_art { w - 2. * pad } else { text_w };
            let title_size = if compact { 18. } else { 20. };
            let lines_title = lines(&v.name, tw, title_size, BOLD, cx).min(4);
            let lines_body = if v.blurb.is_empty() {
                0
            } else {
                lines(&v.blurb, tw, 15., REG, cx)
            };
            let desc = top + lines_title as f32 * 26. + 7.;
            let buttons = (desc + lines_body as f32 * 21. + 15.).max(if compact {
                0.
            } else {
                art_h + pad - 36.
            });
            let height = buttons + 36. + pad;
            if y + height >= self.scroll - 22. && y < self.scroll + h + 40. {
                let mut row = panel(0., y, w, height, 16.).child(
                    paragraph(&v.name, tw, title_size, 26., lines_title, WHITE)
                        .font_weight(BOLD)
                        .left(px(text_x))
                        .top(px(top)),
                );
                if let Some(key) = v.art {
                    row = row.child(
                        rect(pad, pad, art_w, art_h)
                            .rounded(px(11.))
                            .overflow_hidden()
                            .bg(rgb(HOVER))
                            .child(picture(key, Small, art_w, art_h, 11.)),
                    );
                }
                if lines_body > 0 {
                    row = row.child(
                        paragraph(&v.blurb, tw, 15., 21., lines_body, SOFT)
                            .left(px(text_x))
                            .top(px(desc)),
                    );
                }
                let activated = published.is_some_and(|(_, ids)| ids.binary_search(&v.id).is_ok());
                let other = !activated
                    && licenses
                        .iter()
                        .any(|(_, ids)| ids.binary_search(&v.id).is_ok());
                let owned = activated || other || !self.rt.owners(&Target::Steam(v.id)).is_empty();
                let kind = if v.soundtrack {
                    "Саундтрек"
                } else {
                    "Дополнение"
                };
                let mut info = kind.to_string();
                if let Some(price) = v.price.as_ref().filter(|_| !owned) {
                    if v.discount > 0 {
                        info.push_str(&format!("   ·   -{}%", v.discount));
                    }
                    info.push_str(&format!("   ·   {price}"));
                }
                row = row.child(label(
                    text_x,
                    buttons + 18.,
                    tw - 141.,
                    info,
                    14.,
                    MED,
                    if v.discount > 0 && !owned {
                        GREEN
                    } else {
                        MUTED
                    },
                ));
                if owned {
                    row = row.child(
                        label(
                            w - pad - 127.,
                            buttons + 18.,
                            127.,
                            if other && selected.is_some() {
                                "Другой аккаунт"
                            } else {
                                "В библиотеке"
                            },
                            15.,
                            MED,
                            GREEN,
                        )
                        .text_align(TextAlign::Right),
                    );
                } else {
                    let text = match v.price.as_deref() {
                        Some("Бесплатно") => "Получить",
                        Some(_) => "Купить",
                        None => "В Steam",
                    };
                    row = row.child(btn(
                        format!("extras-buy-{}", v.id),
                        w - pad - 124.,
                        buttons,
                        124.,
                        36.,
                        text,
                        "steam",
                        A::Extras(Action::Checkout(parent, v.id)),
                        cx,
                    ));
                }
                d = d.child(row);
            }
            y += height + 16.;
        }
        if y == first {
            let status = if s.failed {
                "Steam не ответил"
            } else if s.ids.is_empty() {
                "У этой игры нет дополнений в Steam"
            } else {
                "На этой странице нет доступных дополнений"
            };
            d = d.child(label(0., y + 22., w, status, 16., REG, MUTED));
            if s.failed {
                d = d.child(btn(
                    "extras-reload",
                    0.,
                    y + 57.,
                    154.,
                    40.,
                    "Повторить",
                    "",
                    A::Extras(Action::Page(parent, s.page)),
                    cx,
                ))
            }
            y += 112.;
        }
        (d, y + 32.)
    }
}
