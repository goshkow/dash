use super::*;

struct Frame {
    s: f32,
    w: f32,
    left: f32,
    right: f32,
    top: f32,
    hints: Hints,
    ticket: u64,
}

impl Frame {
    fn new(l: Layout, hints: Hints, ticket: u64) -> Self {
        let s = l.scale.min(l.w / 1290.).min(l.h / 764.);
        let w = l.w - l.pad * 2.;
        let left = w * 0.435;
        Self {
            s,
            w,
            left,
            right: w - left - 65. * s,
            top: (l.h - 542. * s) * 0.5,
            hints,
            ticket,
        }
    }

    fn button(&self, key: Pad, node: Div, cx: &mut Cx) -> Button {
        control(
            format!("tv-wish-{}-{key:?}", self.ticket),
            node,
            Press::Wish(self.ticket, WishPress::Button(key)),
            cx,
        )
    }

    fn key(&self, key: Pad, cx: &mut Cx) -> Button {
        self.button(key, cap(key, self.hints, self.s, false), cx)
    }
}

fn cover(item: &WishTile, width: f32, height: f32, radius: f32) -> Div {
    let node = row()
        .w(px(width))
        .h(px(height))
        .rounded(px(radius))
        .bg(rgb(0x252b35))
        .justify_center()
        .overflow_hidden();
    if let Some(key) = item.art {
        node.child(picture(key, Small, width, height, radius))
    } else {
        node.child(icon(item.symbol(), height * 0.35, SILVER))
    }
}

fn quote(item: &(String, u32), store: Store, f: &Frame) -> Div {
    let s = f.s;
    let (price, sale) = item;
    let known = !price.trim().is_empty();
    let mut value = row().gap(px(12. * s));
    if known && (1..=100).contains(sale) {
        value = value.child(
            row()
                .h(px(28. * s))
                .px(px(11. * s))
                .rounded(px(7. * s))
                .bg(rgb(0xbde9a6))
                .child(font(format!("-{sale}%"), 16. * s, BOLD, NIGHT)),
        );
    }
    let amount = if known {
        price.clone()
    } else {
        "Цена не указана".into()
    };
    row()
        .w(px(f.left))
        .h(px(44. * s))
        .justify_between()
        .child(
            row()
                .gap(px(11. * s))
                .child(icon(store.icon(), 22. * s, WHITE))
                .child(font(store.label(), 19. * s, MED, SILVER)),
        )
        .child(
            value.child(
                font(
                    amount,
                    if known { 22. * s } else { 18. * s },
                    MED,
                    if known { WHITE } else { SILVER },
                )
                .max_w(px(f.left * 0.48))
                .truncate(),
            ),
        )
}

fn focus(f: &Frame, item: &WishTile, progress: f32) -> Div {
    let s = f.s;
    let h = 270. * s;
    let node = rect(0., 8. * s * (1. - progress), f.left, 542. * s)
        .child(cover(item, f.left, h, 18. * s))
        .child(
            rect(0., 294. * s, f.left, 30. * s)
                .flex()
                .items_center()
                .gap(px(10. * s))
                .child(icon("heart_on", 18. * s, ICE))
                .child(font(item.origin(), 18. * s, MED, ICE)),
        )
        .child(
            rect(0., 333. * s, f.left, 90. * s)
                .overflow_hidden()
                .line_clamp(2)
                .text_size(px(33. * s))
                .line_height(px(42. * s))
                .font_weight(BOLD)
                .text_color(rgb(WHITE))
                .child(display_text(item.title().to_owned())),
        )
        .child(rect(0., 434. * s, f.left, 1.).bg(rgba(0xffffff29)));
    let mut prices = rect(0., 446. * s, f.left, 96. * s)
        .flex()
        .flex_col()
        .justify_center();
    if let Some(steam) = &item.steam {
        prices = prices.child(quote(steam, Store::Steam, f));
    }
    if let Some(epic) = &item.epic {
        prices = prices.child(quote(epic, Store::Epic, f));
    }
    node.child(prices)
}

fn tiles(f: &Frame, list: &WishBrowser, cx: &mut Cx) -> Div {
    let s = f.s;
    let w = f.right;
    let mut area = rect(f.w - w, 0., w, 542. * s);
    for (line, n) in list.visible().enumerate() {
        let item = &list.rows[n];
        let selected = n == list.index;
        let dx = if selected { 4. * s * list.progress } else { 0. };
        let tint = if selected { NIGHT } else { WHITE };
        let soft = if selected { 0x4c5664 } else { SILVER };
        let value = item
            .steam
            .iter()
            .chain(item.epic.iter())
            .filter(|(price, _)| !price.is_empty())
            .map(|(_, sale)| *sale)
            .filter(|sale| (1..=100).contains(sale))
            .max();
        let text = w - (if value.is_some() { 271. } else { 194. }) * s;
        let mut tile = rect(-dx, line as f32 * 92. * s, w + dx * 2., 82. * s)
            .rounded(px(14. * s))
            .bg(if selected {
                rgba(0xf6faffff)
            } else {
                rgba(0xffffff10)
            })
            .child(rect(9. * s, 9. * s, 132. * s, 64. * s).child(cover(
                item,
                132. * s,
                64. * s,
                9. * s,
            )))
            .child(label(
                160. * s,
                28. * s,
                text,
                item.title().to_owned(),
                20. * s,
                MED,
                tint,
            ))
            .child(glyph(160. * s, 56. * s, item.symbol(), 16. * s, soft))
            .child(label(
                185. * s,
                56. * s,
                text,
                item.origin(),
                16. * s,
                REG,
                soft,
            ));
        if let Some(sale) = value {
            tile = tile.child(
                label(
                    w - 91. * s,
                    41. * s,
                    72. * s,
                    format!("-{sale}%"),
                    18. * s,
                    BOLD,
                    if selected { 0x187852 } else { GREEN },
                )
                .text_align(TextAlign::Right),
            );
        }
        area = area.child(control(
            format!("tv-wish-row-{}-{n}", list.ticket),
            tile,
            Press::Wish(list.ticket, WishPress::Pick(n)),
            cx,
        ));
    }
    area
}

fn footer(f: &Frame, list: &WishBrowser, top: f32, manage: bool, cx: &mut Cx) -> Div {
    let s = f.s;
    let mut nav = row().gap(px(14. * s));
    if list.rows.len() > list.visible().len() {
        nav = nav.child(f.key(Pad::LT, cx)).child(f.key(Pad::RT, cx));
    }
    if list.pages > 1 {
        nav = nav
            .child(f.key(Pad::LB, cx))
            .child(font(
                format!("Страница {} из {}", list.page + 1, list.pages),
                17. * s,
                MED,
                SILVER,
            ))
            .child(f.key(Pad::RB, cx));
    }
    let mut actions = row().gap(px(24. * s));
    if !list.loading {
        actions =
            actions.child(f.button(Pad::X, hint_node(Pad::X, "Обновить", f.hints, s, false), cx));
    }
    if manage {
        actions =
            actions.child(f.button(Pad::Y, hint_node(Pad::Y, "Убрать", f.hints, s, false), cx));
    }
    if list.focused().is_some() {
        actions =
            actions.child(f.button(Pad::A, hint_node(Pad::A, "Об игре", f.hints, s, true), cx));
    }
    actions = actions.child(f.button(Pad::B, hint_node(Pad::B, "Назад", f.hints, s, false), cx));
    rect(0., top, f.w, 56. * s)
        .flex()
        .items_center()
        .justify_between()
        .child(nav)
        .child(actions)
}

impl Launcher {
    pub(super) fn couch_wishes_view(&self, l: Layout, list: &WishBrowser, cx: &mut Cx) -> Div {
        let f = Frame::new(l, self.couch_hints(), list.ticket);
        let s = f.s;
        let state = &self.rt.wishlist;
        let (epic, _, failed) = self.epic_wish_status();
        let message = self.epic_wish_message();
        let note = if let Some((note, _)) = message {
            note
        } else if list.loading {
            "Обновляем желаемое…"
        } else if state.failed && failed {
            "Steam и Epic Games не ответили"
        } else if state.failed {
            "Steam не ответил"
        } else if failed {
            "Epic Games не ответила"
        } else if list.missing && !list.rows.is_empty() {
            "Некоторые игры недоступны"
        } else if epic && state.loaded {
            "Steam, Epic Games и закладки DASH"
        } else if epic {
            "Epic Games и закладки DASH"
        } else if state.loaded {
            "Steam и закладки DASH"
        } else {
            "Закладки DASH"
        };
        let mut view = rect(0., 0., l.w, l.h).overflow_hidden().bg(rgb(NIGHT));
        if let Some(key) = list.focused().and_then(|r| r.art) {
            view = view
                .child(
                    picture(key, Soft, l.w, l.h, 0.)
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(0.20),
                )
                .child(fade(l.w, l.h, 90., 0x10121740, 0x101217cd, 0.97))
                .child(fade(l.w, l.h, 0., 0x101217ea, 0x10121720, 0.70));
        }
        let header = rect(l.pad, 34. * s, f.w, 48. * s)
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
                    .child(font("Желаемое", 21. * s, MED, WHITE)),
            )
            .child(
                font(
                    note,
                    17. * s,
                    MED,
                    if message.is_some_and(|(_, err)| err) {
                        0xffc089
                    } else {
                        SILVER
                    },
                )
                .max_w(px(f.w * 0.61))
                .truncate(),
            );
        let mut content = rect(l.pad, 0., f.w, l.h);
        if let Some(item) = list.focused() {
            content = content.child(
                rect(0., f.top, f.w, 542. * s)
                    .child(focus(&f, item, list.progress))
                    .child(tiles(&f, list, cx)),
            );
        } else {
            let (title, detail) = if list.loading {
                ("Загружаем игры…", "")
            } else if failed || state.failed || list.missing {
                ("Нет доступных игр", "Попробуйте обновить список")
            } else {
                (
                    "Список пока пуст",
                    "Добавляйте игры в желаемое на странице игры в магазине",
                )
            };
            content = content.child(
                rect(0., l.h / 2. - 86. * s, f.w, 172. * s)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(16. * s))
                    .child(icon("heart", 50. * s, ICE))
                    .child(font(title, 30. * s, BOLD, WHITE))
                    .child(font(detail, 19. * s, REG, SILVER)),
            );
        }
        let manage = list.focused().is_some_and(|item| item.can_manage(self));
        view.child(header)
            .child(content.child(footer(&f, list, l.h - 88. * s, manage, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn wish_cards_leave_space_for_both_quotes_and_the_footer() {
        for (w, h) in [
            (800., 450.),
            (800., 600.),
            (1376., 774.),
            (1920., 1080.),
            (3440., 1440.),
        ] {
            let f = Frame::new(Layout::new(w, h, Tab::Store), Hints::Xbox, 1);
            assert!(f.top > 82. * f.s);
            assert!(f.left >= 490. * f.s && f.right > 560. * f.s);
            assert!(f.top + (5. * 92. + 82.) * f.s < h - 88. * f.s);
        }
    }
}
