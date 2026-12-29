use super::*;
use crate::wishlist::{Action, Key};

#[derive(Clone, Copy)]
struct WishHint(&'static str, &'static str);

impl Render for WishHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(13.))
            .py(px(9.))
            .rounded(px(9.))
            .bg(rgb(HOVER))
            .shadow_md()
            .child(font(format!("{} · {}", self.0, self.1), 14., MED, WHITE))
    }
}

// Leave space for Back even with two independent storefront buttons.
fn wish_width(right: f32, count: f32) -> f32 {
    if right >= 276. + count * 193. {
        184.
    } else if right >= 143. + count * 115. {
        106.
    } else {
        67.
    }
}

fn wish_button(
    id: impl Into<SharedString>,
    store: Store,
    bounds: [f32; 3],
    control: (&'static str, bool, Action),
    cx: &mut Cx,
) -> Button {
    let [x, y, width] = bounds;
    let (label, saved, action) = control;
    let provider = if store == Store::Local {
        "DASH"
    } else {
        store.label()
    };
    let (symbol, color, verb) = match action {
        Action::Wait => ("clock", WHITE, "Синхронизация"),
        Action::Retry => ("refresh", WHITE, "Обновить список"),
        _ if saved => ("heart_on", 0xffa0ab, "Убрать из желаемого"),
        _ => ("heart", WHITE, "Добавить в желаемое"),
    };
    let hint = WishHint(verb, provider);
    let mut button = rect(x, y, width, 37.)
        .rounded(px(10.))
        .bg(rgb(0x313131))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .child(icon(symbol, 17., color));
    if width >= 176. {
        if matches!(action, Action::Wait | Action::Retry) && store != Store::Local {
            button = button.child(icon(store.icon(), 16., SOFT));
        }
        button = button.child(font(label, 14., MED, WHITE));
    } else if store == Store::Local {
        button = button.child(font(
            provider,
            if width < 90. { 11. } else { 14. },
            MED,
            WHITE,
        ));
    } else {
        button = button.child(icon(store.icon(), 16., SOFT));
        if width >= 100. {
            button = button.child(font(
                if store == Store::Epic {
                    "Epic"
                } else {
                    "Steam"
                },
                13.,
                MED,
                WHITE,
            ));
        }
    }
    let button = if action == Action::Wait {
        button.id(ElementId::Name(id.into())).opacity(0.65)
    } else {
        click(id, button, A::Ui(Cmd::Wish(action)), cx).hover(|style| style.bg(rgb(0x424242)))
    };
    button.tooltip(move |_, cx| cx.new(|_| hint).into())
}

fn offer(store: Store, price: Option<&str>, sale: u32, width: f32, x: f32, y: f32) -> Div {
    let discount = price.is_some() && sale > 0;
    let mut line = rect(x, y - 11., width, 22.)
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(store.icon(), 16., SOFT));
    if width >= 276. {
        line = line.child(font(store.label(), 13., MED, SOFT).w(px(75.)).flex_none());
    }
    if discount && width >= 192. {
        line = line.child(
            font(format!("-{sale}%"), 12., BOLD, GREEN)
                .rounded(px(6.))
                .bg(rgba(0xa2da8a20))
                .px(px(6.))
                .py(px(2.))
                .flex_none(),
        );
    }
    line.child(
        font(
            price.unwrap_or("Уточнить цену").to_owned(),
            14.,
            MED,
            if price.is_some() { WHITE } else { MUTED },
        )
        .truncate(),
    )
}

impl Launcher {
    pub(super) fn product_wish_buttons(
        &self,
        i: usize,
        right: f32,
        y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let primary = self.wish_control(i);
        let second = self.wish_secondary(i);
        let count = if second.is_some() { 2. } else { 1. };
        let width = wish_width(right, count);
        let used = count * (width + 9.);
        let buttons = rect(right - used, y, used - 9., 37.)
            .child(wish_button(
                "product-wish",
                self.wish_primary_store(i).unwrap_or(Store::Local),
                [0., 0., width],
                primary,
                cx,
            ))
            .when_some(second, |d, command| {
                d.child(wish_button(
                    "product-wish-epic",
                    Store::Epic,
                    [width + 9., 0., width],
                    command,
                    cx,
                ))
            });
        (buttons, used)
    }
    pub(super) fn wishlist_page(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.wishlist;
        let (keys, pages) = self.wish_keys();
        let (epic_loaded, epic_busy, epic_failed) = self.epic_wish_status();
        let page = s.page.min(pages.saturating_sub(1));
        let compact = w < 710.;
        let mut d = rect(0., 0., w, h)
            .child(btn("wish-back", 0., 40., 40., 40., "", "back", A::Back, cx))
            .child(label(57., 59., w - 203., "Желаемое", 29., BOLD, WHITE))
            .child(btn(
                "wish-reload",
                w - 121.,
                40.,
                121.,
                40.,
                if s.busy || s.pending() || epic_busy {
                    "Загрузка"
                } else {
                    "Обновить"
                },
                "",
                A::Ui(Cmd::Wish(Action::Retry)),
                cx,
            ));
        let status = if s.failed && epic_failed {
            "Steam и Epic не ответили. Закладки DASH доступны."
        } else if epic_failed {
            "Не удалось получить список Epic Games. Попробуйте обновить позже."
        } else if s.failed {
            "Steam не ответил. Нажмите «Обновить»."
        } else if s.busy && epic_busy {
            "Обновляем списки Steam и Epic Games"
        } else if s.busy {
            "Обновляем список Steam"
        } else if epic_busy {
            "Обновляем список Epic Games"
        } else if s.loaded && epic_loaded {
            "Steam, Epic Games и закладки DASH"
        } else if epic_loaded {
            "Желаемое из Epic Games и закладки DASH"
        } else if s.loaded {
            "Желаемое из Steam и закладки DASH"
        } else {
            "Закладки этого профиля в DASH"
        };
        let (status, error) = self
            .epic_wish_message()
            .filter(|_| !s.failed)
            .unwrap_or((status, s.failed || epic_failed));
        d = d.child(label(
            0.,
            110.,
            w - 8.,
            status,
            15.,
            MED,
            if error { 0xffbc8a } else { MUTED },
        ));
        let mut y = 148.;
        if pages > 1 {
            d = d.child(label(
                0.,
                y + 18.,
                w - 122.,
                format!("Страница {} из {pages}", page + 1),
                15.,
                MED,
                SOFT,
            ));
            for (id, x, to) in [
                ("left", w - 89., page.saturating_sub(1)),
                ("right", w - 40., (page + 1).min(pages - 1)),
            ] {
                d = d.child(
                    btn(
                        format!("wish-{id}"),
                        x,
                        y,
                        40.,
                        36.,
                        "",
                        id,
                        A::Ui(Cmd::Wish(Action::Page(to))),
                        cx,
                    )
                    .opacity(if to == page { 0.4 } else { 1. }),
                );
            }
            y += 54.;
        }
        let columns = if w > 1130. { 2 } else { 1 };
        let gap = 16.;
        let width = (w + gap) / columns as f32 - gap;
        let small = width < 565.;
        let ph = 111.;
        let pw = (width * 0.32).min(193.);
        let controls = if small { 67. } else { 106. };
        let mut shown = 0usize;
        let mut absent = false;
        for key in keys {
            let Some(row) = self.wish_entry(key) else {
                absent = true;
                continue;
            };
            let x = (shown % columns) as f32 * (width + gap);
            let top = y + (shown / columns) as f32 * (ph + gap);
            shown += 1;
            if top + ph < self.scroll - 20. || top > self.scroll + h + 28. {
                continue;
            }
            let steam = row.game.steam;
            let name = &row.game.title;
            let both = steam != 0 && row.game.epic;
            let tx = pw + 15.;
            let info = width - tx - controls - 34.;
            let mut card = rect(0., 0., width - controls - 24., ph)
                .rounded(px(14.))
                .child(label(
                    tx,
                    if both { 24. } else { 37. },
                    info,
                    name.clone(),
                    if small { 16. } else { 18. },
                    BOLD,
                    WHITE,
                ));
            if let Some(art) = row.art {
                card = card.child(picture(art, Small, pw, ph, 13.));
            } else {
                card = card.child(
                    rect(0., 0., pw, ph)
                        .rounded(px(13.))
                        .bg(rgb(HOVER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(if steam > 0 { "steam" } else { "epic" }, 33., MUTED)),
                );
            }
            if steam != 0 {
                card = card.child(offer(
                    Store::Steam,
                    if row.steam_unavailable {
                        Some("Недоступно")
                    } else {
                        row.price.as_deref()
                    },
                    row.sale,
                    info,
                    tx,
                    if both { 56. } else { 73. },
                ));
            }
            if row.game.epic {
                let (price, sale) = match self.wish_epic_offer(key, &row.game) {
                    Some((_, price, sale)) => (price, sale),
                    None => (self.shop_epic_price(name, &row.game.slug), 0),
                };
                card = card.child(offer(
                    Store::Epic,
                    price,
                    sale,
                    info,
                    tx,
                    if both { 85. } else { 73. },
                ));
            }
            let store = match key {
                Key::Steam(_) => Store::Steam,
                Key::Local(_) => Store::Local,
                Key::Epic(_) => Store::Epic,
            };
            let second = self.wish_secondary_drop(key);
            let start = (ph - if second.is_some() { 81. } else { 37. }) / 2.;
            let left = width - controls - 12.;
            // Each heart owns one list. Do not nest the controls in the tile:
            // a click on a heart must never bubble into the product transition.
            let tile = rect(x, top, width, ph)
                .rounded(px(14.))
                .bg(rgb(PANEL))
                .child(
                    anchored_click(
                        format!("wish-game-{key:?}"),
                        card,
                        A::Ui(Cmd::Product(studio::Product::Wish(key))),
                        cx,
                        row.art.map(|_| [0., 0., pw, ph]),
                    )
                    .hover(|style| style.bg(rgb(HOVER))),
                )
                .child(wish_button(
                    format!("wish-drop-{key:?}"),
                    store,
                    [left, start, controls],
                    ("", true, self.wish_drop(key)),
                    cx,
                ))
                .when_some(second, |d, command| {
                    d.child(wish_button(
                        format!("wish-drop-epic-{key:?}"),
                        Store::Epic,
                        [left, start + 44., controls],
                        ("", true, command),
                        cx,
                    ))
                });
            d = d.child(tile);
        }
        y += shown.div_ceil(columns) as f32 * (ph + gap);
        if absent || shown == 0 {
            let text = if s.pending() || s.busy || epic_busy {
                "Загружаем игры…"
            } else if absent {
                "Часть игр недоступна в магазине."
            } else if s.failed || epic_failed {
                "Часть списков недоступна"
            } else if compact {
                "Нажмите на сердце на странице игры"
            } else {
                "Нажмите на сердце в магазине, чтобы сохранить игру здесь."
            };
            d = d.child(
                rect(0., y, w, 150.)
                    .rounded(px(15.))
                    .bg(rgb(PANEL))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(13.))
                    .child(icon("heart", 26., MUTED))
                    .child(font(text, 15., MED, SOFT)),
            );
            y += 150.;
        }
        (d, y + 40.)
    }
}

#[cfg(test)]
mod tests {
    use super::{wish_width, Launcher, P};
    use crate::wishlist::Saved;
    use gpui::{point, px, size, TestAppContext};

    #[test]
    fn both_storefronts_fit_beside_back_and_community() {
        for width in [360., 425., 519., 520., 603., 721., 819., 920., 1510.] {
            let right = width - if width < 520. { 40. } else { 158. };
            for count in [1., 2.] {
                let button = wish_width(right, count);
                assert!(right - count * (button + 9.) >= 113.);
            }
        }
    }

    #[gpui::test]
    fn bookmark_heart_does_not_open_the_game(cx: &mut TestAppContext) {
        for (width, top) in [(920., false), (1440., true)] {
            let (app, ui) = cx.add_window_view(|window, cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                let mut a = Launcher::new(focus, std::time::Instant::now());
                a.snapshot = None;
                a.motion = false;
                a.rt.prefs.top_nav = top;
                a.rt.prefs.wishlist = vec![Saved {
                    title: "Test title".into(),
                    slug: "test-title".into(),
                    steam: 0,
                    epic: true,
                }];
                a.goto(P::Wishlist);
                a
            });
            ui.simulate_resize(size(px(width), px(730.)));
            ui.run_until_parked();
            let button = app.read_with(ui, |a, _| {
                assert_eq!(a.wish_keys().0.len(), 1);
                let [side, top] = a.studio.inset;
                let w = a.studio.page_width - 2. * a.studio.pad;
                let card = if w > 1130. { (w - 16.) / 2. } else { w };
                point(px(side + a.studio.pad + card - 58.), px(top + 203.))
            });
            ui.simulate_click(button, Default::default());
            app.read_with(ui, |a, _| {
                assert!(a.page == P::Wishlist);
                assert!(a.rt.prefs.wishlist.is_empty() && a.rt.opened.is_empty());
            });
        }
    }
}
