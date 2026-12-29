use super::*;
use crate::{extras::Item, view::product_page::paragraph};

fn key(a: &Addons, button: Pad, node: Div, cx: &mut Cx) -> Button {
    control(
        format!("tv-dlc-{}-{button:?}", a.ticket),
        node,
        Press::Addon(a.ticket, DlcPress::Button(button)),
        cx,
    )
}

fn art(item: &Item, w: f32, h: f32, r: f32, s: f32) -> Div {
    let tile = rect(0., 0., w, h)
        .rounded(px(r))
        .overflow_hidden()
        .bg(rgb(0x2a303d));
    if let Some(name) = item.art {
        tile.child(picture(name, Small, w, h, r))
    } else {
        let side = (32. * s).min(h * 0.52);
        tile.child(glyph((w - side) * 0.5, h * 0.5, "steam", side, SILVER))
    }
}

fn price(item: &Item) -> String {
    match (&item.price, item.discount) {
        (Some(text), 0) => text.clone(),
        (Some(text), sale) => format!("-{sale}%   {text}"),
        _ => "Цена в Steam".into(),
    }
}

struct AddonLayout {
    scale: f32,
    top: f32,
    height: f32,
    left: f32,
    right: f32,
    banner: f32,
    first: usize,
    rows: usize,
    pitch: f32,
}

impl AddonLayout {
    fn new(l: Layout, cursor: usize, total: usize) -> Self {
        let s = l.scale.min(l.h / 570.).min(l.w / 1000.);
        let w = l.w - l.pad * 2.;
        let top = 112. * s;
        let height = l.h - top - 98. * s;
        let left = (w * 0.565).min(height * 1.48);
        let list = height - 32. * s;
        let rows = (list / (92. * s)).floor().clamp(1., 6.) as usize;
        Self {
            scale: s,
            top,
            height,
            left,
            right: w - left - 42. * s,
            banner: (left / 2.14).min(height * 0.565),
            first: cursor
                .saturating_sub(rows / 2)
                .min(total.saturating_sub(rows)),
            rows,
            pitch: (list / rows as f32).min(111. * s),
        }
    }
}

impl Launcher {
    pub(super) fn couch_addons_view(&self, l: Layout, a: &Addons, cx: &mut Cx) -> Div {
        let game = &self.games[a.index()];
        let cat = &a.catalog;
        let hints = self.couch_hints();
        let layout = AddonLayout::new(l, a.cursor, cat.items.len());
        let s = layout.scale;
        let w = l.w - l.pad * 2.;
        let top = layout.top;
        let height = layout.height;
        let mut view = rect(0., 0., l.w, l.h).bg(rgb(NIGHT)).overflow_hidden();
        let background_key = if self.rt.couch.card.as_ref().is_some_and(|c| !c.home) {
            game.key
        } else {
            game.library_art(Soft)
        };
        if background_key != "custom" {
            view = view
                .child(
                    picture(background_key, Soft, l.w, l.h, 0.)
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(0.25),
                )
                .child(fade(l.w, l.h, 25., 0x101217ee, 0x10121733, 0.84));
        }
        let title = rect(l.pad, 18. * s, w, 70. * s)
            .child(
                rect(0., 6. * s, 95. * s, 23. * s).child(
                    svg()
                        .path("dash-srez.svg")
                        .size_full()
                        .text_color(rgb(WHITE)),
                ),
            )
            .child(rect(118. * s, 5. * s, 1., 25. * s).bg(rgba(0xffffff47)))
            .child(label(
                142. * s,
                17. * s,
                170. * s,
                "Дополнения",
                21. * s,
                MED,
                WHITE,
            ))
            .child(glyph(0., 55. * s, "steam", 21. * s, SILVER))
            .child(label(
                31. * s,
                55. * s,
                w - 305. * s,
                game.title.clone(),
                19. * s,
                MED,
                SILVER,
            ));
        view = view.child(title);
        if a.pages() > 1 {
            let arrow = |k, enabled: bool, cx: &mut Cx| {
                let icon = cap(k, hints, s, false);
                if enabled && cat.busy.is_none() {
                    key(a, k, icon, cx).into_any_element()
                } else {
                    icon.opacity(0.3).into_any_element()
                }
            };
            view = view.child(
                rect(l.pad, 26. * s, w, 48. * s)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(18. * s))
                    .child(arrow(Pad::LB, cat.page > 0, cx))
                    .child(font(
                        format!("{} / {}", cat.page + 1, a.pages()),
                        18. * s,
                        MED,
                        WHITE,
                    ))
                    .child(arrow(Pad::RB, cat.page + 1 < a.pages(), cx)),
            );
        }

        let target = Target::Steam(cat.parent);
        let licenses = self.extra_licenses(cat.parent);
        let preferred = self.rt.preferred_owner(&target);
        let installed = self.installed_parent(cat.parent).is_some();
        let account =
            preferred.and_then(|owner| self.rt.all_steam().find(|p| p.generation == owner));
        let base = if installed {
            "Игра установлена"
        } else if preferred.is_some() {
            "Игра не установлена"
        } else {
            "Нужна основная игра"
        };
        let label_for = |item: &Item| a.license(self, &licenses, item.id);

        if cat.busy.is_some() {
            let block = rect(l.pad, top, w, height)
                .overflow_hidden()
                .child(self.loading_rows(0., 0., w, (height / 84.).floor().max(1.) as usize));
            view = view.child(block);
        } else if let Some(item) = cat.items.get(a.cursor) {
            let left = layout.left;
            let banner_h = layout.banner;
            let right = layout.right;
            let title_y = banner_h + 27. * s;
            let name_h = 38. * s;
            let count =
                crate::view::product_page::lines(&item.name, left, 30. * s, BOLD, cx).clamp(1, 2);
            let meta_y = title_y + count as f32 * name_h + 20. * s;
            let story_y = meta_y + 30. * s;
            let label_kind = if item.soundtrack {
                "Саундтрек"
            } else {
                "Дополнение"
            };
            let license = label_for(item);
            let label_state = license.map(str::to_owned).unwrap_or_else(|| price(item));
            let color = if license.is_some() || item.discount > 0 {
                GREEN
            } else {
                WHITE
            };
            let mut detail = rect(l.pad, top + (1. - a.focus) * 9. * s, left, height)
                .overflow_hidden()
                .opacity(0.62 + 0.38 * a.focus)
                .child(art(item, left, banner_h, 19. * s, s))
                .child(
                    paragraph(&item.name, left, 30. * s, name_h, count, WHITE)
                        .font_weight(BOLD)
                        .top(px(title_y)),
                )
                .child(label(
                    0.,
                    meta_y,
                    157. * s,
                    label_kind,
                    18. * s,
                    MED,
                    SILVER,
                ))
                .child(label(
                    164. * s,
                    meta_y,
                    left - 164. * s,
                    label_state,
                    18. * s,
                    MED,
                    color,
                ));
            let lines = ((height - story_y) / (25. * s)).floor().max(0.) as usize;
            if lines > 0 && !item.blurb.is_empty() {
                detail = detail.child(
                    paragraph(&item.blurb, left, 18. * s, 25. * s, lines, SILVER).top(px(story_y)),
                );
            }
            view = view.child(detail);

            let side = l.pad + w - right;
            let first = layout.first;
            let rh = layout.pitch;
            let width = (right * 0.32).min((rh - 29. * s) * 2.1);
            let img_h = width / 2.1;
            let text_x = width + 30. * s;
            let tw = right - text_x - 16. * s;
            view = view
                .child(label(
                    side,
                    top + 9. * s,
                    right - 96. * s,
                    "Содержимое",
                    17. * s,
                    MED,
                    SILVER,
                ))
                .child(
                    label(
                        side + right - 96. * s,
                        top + 9. * s,
                        96. * s,
                        format!("{} / {}", a.cursor + 1, cat.items.len()),
                        17. * s,
                        MED,
                        SILVER,
                    )
                    .text_right(),
                );
            for (n, item) in cat.items.iter().enumerate().skip(first).take(layout.rows) {
                let selected = n == a.cursor;
                let license = label_for(item);
                let col = if selected { NIGHT } else { WHITE };
                let price_col = if selected {
                    0x343b47
                } else if license.is_some() || item.discount > 0 {
                    GREEN
                } else {
                    SILVER
                };
                let mid = (rh - 10. * s) * 0.5;
                let node = rect(
                    side,
                    top + 32. * s + (n - first) as f32 * rh,
                    right,
                    2. * mid,
                )
                .rounded(px(15. * s))
                .bg(if selected {
                    rgb(WHITE).into()
                } else {
                    rgba(0xffffff12)
                })
                .child(
                    art(item, width, img_h, 9. * s, s)
                        .left(px(13. * s))
                        .top(px(mid - img_h / 2.)),
                )
                .child(label(
                    text_x,
                    mid - 13. * s,
                    tw,
                    item.name.clone(),
                    18. * s,
                    MED,
                    col,
                ))
                .child(label(
                    text_x,
                    mid + 14. * s,
                    tw,
                    license.map(str::to_owned).unwrap_or_else(|| price(item)),
                    16. * s,
                    MED,
                    price_col,
                ));
                view = view.child(control(
                    format!("tv-dlc-row-{}-{}", a.ticket, item.id),
                    node,
                    Press::Addon(a.ticket, DlcPress::Pick(n)),
                    cx,
                ));
            }
        } else {
            let (title, note) = if cat.failed {
                (
                    "Дополнения не загрузились",
                    "Проверьте подключение и повторите попытку.",
                )
            } else if !licenses.is_empty() && cat.ids.is_empty() {
                (
                    "Нет предложений в Steam",
                    "Лицензии на дополнения сохранились в вашей библиотеке.",
                )
            } else if !cat.ids.is_empty() {
                (
                    "Нет доступных позиций",
                    "На этой странице нет предложений для вашего региона.",
                )
            } else {
                (
                    "Пока нет дополнений",
                    "В этом регионе Steam не показал дополнительных материалов.",
                )
            };
            view = view.child(
                rect(l.pad, top, w, height)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12. * s))
                    .child(icon(
                        if cat.failed { "refresh" } else { "plus" },
                        46. * s,
                        ICE,
                    ))
                    .child(font(title, 26. * s, BOLD, WHITE))
                    .child(font(note, 18. * s, REG, SILVER)),
            );
        }

        let mut buttons = row().gap(px(26. * s));
        if cat.busy.is_none() {
            buttons = buttons.child(key(
                a,
                Pad::X,
                hint_node(
                    Pad::X,
                    if cat.failed {
                        "Повторить"
                    } else {
                        "Обновить"
                    },
                    hints,
                    s,
                    false,
                ),
                cx,
            ));
        }
        if a.verifier(self).is_some() {
            buttons = buttons.child(key(
                a,
                Pad::Y,
                hint_node(Pad::Y, "Проверить файлы", hints, s, false),
                cx,
            ));
        }
        if cat
            .items
            .get(a.cursor)
            .is_some_and(|v| self.can_checkout_extra(cat, v.id))
        {
            buttons = buttons.child(key(
                a,
                Pad::A,
                hint_node(Pad::A, "В Steam", hints, s, true),
                cx,
            ));
        }
        buttons = buttons.child(key(
            a,
            Pad::B,
            hint_node(Pad::B, "Назад", hints, s, false),
            cx,
        ));
        let mut context = div().flex().flex_col().min_w_0().flex_1();
        if let Some(name) = account.map(|p| p.name.clone()).filter(|v| !v.is_empty()) {
            context = context.child(font(name, 17. * s, MED, WHITE).truncate());
        }
        view.child(
            rect(l.pad, l.h - 77. * s, w, 60. * s)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16. * s))
                .child(context.child(font(base, 16. * s, REG, SILVER).truncate()))
                .child(buttons),
        )
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn selected_addon_and_two_line_title_fit_between_header_and_controller_hints() {
    for (w, h) in [
        (800., 480.),
        (960., 660.),
        (1280., 720.),
        (1920., 1080.),
        (3440., 1440.),
        (3840., 2160.),
    ] {
        let viewport = Layout::new(w, h, Tab::Library);
        for cursor in 0..crate::extras::SIZE {
            let l = AddonLayout::new(viewport, cursor, crate::extras::SIZE);
            let s = l.scale;
            assert!((l.first..l.first + l.rows).contains(&cursor));
            let bottom = l.top + 32. * s + l.rows as f32 * l.pitch;
            assert!(bottom <= h - 77. * s && l.pitch >= 92. * s - 0.01);
            assert!(l.banner + (27. + 76. + 20. + 30.) * s <= l.height);
            assert!(l.right * 0.68 - 46. * s >= 180. * s);
        }
    }
}
