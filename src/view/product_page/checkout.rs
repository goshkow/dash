use super::*;
use crate::cart::live_offer_url;

impl Launcher {
    pub(super) fn edition_list(&self, i: usize, data: &Details, w: f32, cx: &mut Cx) -> (Div, f32) {
        let now = library::now();
        if !self.region.includes(Store::Steam) {
            return (div(), 0.);
        }
        let steam = self.stores(i).0;
        let offers = data
            .editions
            .iter()
            .filter(|e| {
                !self.blocked(steam, &e.title) && e.url(steam, self.region.steam(), now).is_some()
            })
            .collect::<Vec<_>>();
        if offers.is_empty() {
            return (div(), 0.);
        }
        let mut d = rect(0., 0., w, 0.).child(label(
            0.,
            18.,
            if offers.len() > 4 { w - 160. } else { w },
            if offers.len() > 1 || offers[0].free_package {
                "Издания и комплекты"
            } else {
                "Купить в Steam"
            },
            22.,
            BOLD,
            WHITE,
        ));
        let expand = self.studio.product_editions;
        if offers.len() > 4 {
            d = d.child(
                rect(w - 146., 0., 146., 36.)
                    .rounded(px(11.))
                    .bg(rgb(PANEL))
                    .id("more-editions")
                    .cursor_pointer()
                    .child(
                        label(
                            0.,
                            18.,
                            146.,
                            if expand {
                                "Свернуть".to_owned()
                            } else {
                                format!("Показать все ({})", offers.len())
                            },
                            14.,
                            MED,
                            WHITE,
                        )
                        .text_align(TextAlign::Center),
                    )
                    .hover(|a| a.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |a, _, _, cx| {
                        a.studio.product_editions = !expand;
                        cx.notify();
                    })),
            );
        }
        // The purchase bar owns the primary action. Keep editions together so
        // names, discounts and prices can be scanned down the same columns.
        let mut list = panel(0., 50., w, 0., CORNER)
            .overflow_hidden()
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(0x282a2d), 0.),
                linear_color_stop(rgb(PANEL), 1.),
            ));
        let w = w - 2.;
        let mut y = 0.;
        let profile = self.rt.profile_key;
        let session = self.rt.session;
        let cart = self.cart_owner();
        for (n, item) in offers
            .iter()
            .take(if expand { usize::MAX } else { 4 })
            .enumerate()
        {
            let small = w < 730.;
            let x = if small { 18. } else { w - 346. };
            let text_w = if small { w - 38. } else { x - 34. };
            let count = lines(&item.title, text_w, 18., BOLD, cx).max(1);
            let split = 17. + count as f32 * 24.;
            let height = split + if small { 98. } else { 46. };
            let mid = if small { height - 37. } else { height * 0.5 };
            let category = if item.free_package {
                "Отдельная лицензия Steam"
            } else if item.bundle != 0 {
                "Комплект"
            } else {
                "Steam"
            };
            let badge = if item.discount > 0 {
                if let Some(hours) = item
                    .expires
                    .and_then(|v| v.checked_sub(now))
                    .map(|s| s.div_ceil(3600))
                {
                    if hours >= 48 {
                        format!("{category}   ·   Скидка ещё {} дн.", hours / 24)
                    } else {
                        format!("{category}   ·   Скидка ещё {hours} ч")
                    }
                } else {
                    format!("{category}   ·   Специальная цена")
                }
            } else {
                category.to_owned()
            };
            let mut tile = rect(0., y, w, height)
                .when(n > 0, |row| {
                    row.child(rect(18., 0., w - 36., 1.).bg(rgba(0xffffff16)))
                })
                .child(
                    paragraph(&item.title, text_w, 18., 24., count, WHITE)
                        .font_weight(BOLD)
                        .left(px(18.))
                        .top(px(15.)),
                )
                .child(glyph(18., split + 15., "steam", 16., SOFT))
                .child(label(
                    42.,
                    split + 15.,
                    text_w - 24.,
                    badge,
                    14.,
                    MED,
                    if item.discount > 0 { SOFT } else { MUTED },
                ));
            let price_w = w - 177. - x;
            let discount = if item.discount > 0 { 69. } else { 0. };
            if discount > 0. {
                tile = tile.child(
                    rect(x, mid - 15., 62., 30.)
                        .rounded(px(8.))
                        .bg(rgba(0xa6eb7130))
                        .child(
                            label(
                                0.,
                                15.,
                                62.,
                                format!("-{}%", item.discount),
                                15.,
                                BOLD,
                                GREEN,
                            )
                            .text_align(TextAlign::Center),
                        ),
                );
            }
            if let Some(was) = &item.original {
                tile = tile.child(
                    label(
                        x + discount,
                        mid - 11.,
                        price_w - discount,
                        was.clone(),
                        13.,
                        REG,
                        MUTED,
                    )
                    .line_through()
                    .text_align(TextAlign::Right),
                );
            }
            tile = tile.child(
                label(
                    x + discount,
                    mid + if item.original.is_some() { 10. } else { 0. },
                    price_w - discount,
                    item.price.clone(),
                    17.,
                    BOLD,
                    WHITE,
                )
                .text_align(TextAlign::Right),
            );
            let edition = (*item).clone();
            let owner = cart
                .clone()
                .filter(|_| crate::cart::edition_item(&edition).is_some());
            let button = rect(w - 158., mid - 21., 140., 42.)
                .rounded_full()
                .bg(rgba(0xffffff18))
                .border_1()
                .border_color(rgba(0xffffff10))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(icon(
                    if owner.is_some() { "bag" } else { "external" },
                    17.,
                    WHITE,
                ))
                .child(font(
                    if owner.is_some() {
                        "В корзину"
                    } else {
                        "В Steam"
                    },
                    15.,
                    MED,
                    WHITE,
                ))
                .id(("buy-edition", n))
                .cursor_pointer()
                .hover(|btn| btn.bg(rgba(0xffffff2c)))
                .active(|b| b.opacity(0.74))
                .on_click(cx.listener(move |a, _, _, cx| {
                    if let Some(owner) = owner.clone() {
                        a.review_edition(owner, i, edition.clone(), cx);
                    } else if let Some(url) = live_offer_url(a, i, &edition, profile, session) {
                        a.open_link(url, cx);
                    } else {
                        a.notice("Предложение изменилось. Проверьте цену в магазине.");
                    }
                    cx.notify();
                }));
            list = list.child(tile.child(button));
            y += height;
        }
        d = d.child(list.h(px(y + 2.)));
        let height = 50. + y + 2.;
        (d.h(px(height)), height + GAP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_data::editions::Edition;
    use ::core::prelude::v1::test;
    #[gpui::test]
    fn edition_checkout_follows_exact_active_offer(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            a.goto(P::Shop);
            a.goto(P::Game(i));
            let steam = a.stores(i).0;
            let item = Edition {
                app: steam,
                country: a.region.steam().to_ascii_lowercase(),
                package: 100,
                price: "$10".into(),
                ..Default::default()
            };
            a.rt.product_data.insert(
                steam,
                std::sync::Arc::new(Details {
                    editions: vec![item.clone()],
                    ..Default::default()
                }),
            );
            let url = |a: &Launcher| live_offer_url(a, i, &item, a.rt.profile_key, a.rt.session);
            assert!(url(a).is_some_and(|s| s.contains("/sub/100/")));
            a.games[i].owned = false;
            assert!(url(a).is_some_and(|s| s.contains("/sub/100/")));
            assert!(live_offer_url(a, i, &item, a.rt.profile_key ^ 1, a.rt.session).is_none());
            a.rt.product_data.remove(&steam);
            assert!(url(a).is_none());
        });
    }
}
