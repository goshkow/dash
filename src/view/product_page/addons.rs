//! An Epic add-on has its own offer, image and entitlements. Don't turn it
//! into a second launchable game or route its purchase to the base edition.
use super::*;
use crate::epic_product::{product_slug, Addon, Facts};
use gpui::{Animation, AnimationExt};
use std::time::Duration;

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    profile: u64,
    session: u64,
    region: library::Region,
    root: String,
    namespace: String,
    id: String,
    slug: String,
}

impl Selection {
    fn new(a: &Launcher, i: usize, item: &Addon) -> Self {
        Self {
            profile: a.rt.profile_key,
            session: a.rt.egs.generation,
            region: a.region,
            root: a.epic_product_slug(i).to_owned(),
            namespace: item.namespace.clone(),
            id: item.id.clone(),
            slug: item.slug.clone(),
        }
    }

    fn destination(&self, a: &Launcher, i: usize) -> Option<String> {
        if a.page != P::Game(i)
            || !a.on_store_product(i)
            || !a.stores(i).1
            || a.studio.flight.is_some()
            || product_slug(&self.root) != Some(self.root.as_str())
        {
            return None;
        }
        let name = a.epic_cache_key(i);
        let facts = a.rt.epic_products.get(&name)?.epic_facts.as_ref()?;
        let item = facts
            .visible_addons(a)
            .find(|row| *self == Self::new(a, i, row))?;
        if a.blocked(0, &item.title) || a.rt.egs.has_catalog_items(&item.namespace, &item.items) {
            return None;
        }
        if self.slug.is_empty() {
            facts.addon_price(a, item)?;
            Some(format!(
                "https://store.epicgames.com/ru/all-dlc/{}",
                self.root
            ))
        } else if product_slug(&self.slug) == Some(self.root.as_str()) && self.slug.contains("--") {
            Some(format!("https://store.epicgames.com/ru/p/{}", self.slug))
        } else {
            None
        }
    }
}

impl Launcher {
    pub(super) fn epic_addons(&self, i: usize, facts: &Facts, w: f32, cx: &mut Cx) -> (Div, f32) {
        let rows: Vec<_> = facts
            .visible_addons(self)
            .filter(|item| !self.blocked(0, &item.title))
            .collect();
        if rows.is_empty() {
            return (div(), 0.);
        }
        let total = rows.len();
        let current = self.studio.product_addon.min(total - 1);
        let item = rows[current];
        let mut section = rect(0., 0., w, 0.)
            .child(glyph(0., 18., "epic", 21., WHITE))
            .child(label(
                31.,
                18.,
                w - if total > 1 { 155. } else { 32. },
                if w < 430. {
                    "Дополнения"
                } else {
                    "Дополнения Epic Games"
                },
                21.,
                BOLD,
                WHITE,
            ));
        if total > 1 {
            for (id, x, g, next) in [
                (
                    "epic-addon-prev",
                    w - 77.,
                    "left",
                    (current + total - 1) % total,
                ),
                ("epic-addon-next", w - 34., "right", (current + 1) % total),
            ] {
                section = section.child(
                    rect(x, 1., 34., 34.)
                        .rounded_full()
                        .bg(rgb(HOVER))
                        .child(glyph(9., 17., g, 16., WHITE))
                        .id(id)
                        .cursor_pointer()
                        .hover(|b| b.bg(rgb(0x484848)))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            cx.stop_propagation();
                            if a.page == P::Game(i) {
                                a.studio.product_addon = next;
                                a.studio.addon_expanded = false;
                                cx.notify();
                            }
                        })),
                );
            }
            if w > 484. {
                section = section.child(
                    label(
                        w - 157.,
                        18.,
                        65.,
                        format!("{} / {}", current + 1, total),
                        14.,
                        MED,
                        MUTED,
                    )
                    .text_align(TextAlign::Right),
                );
            }
        }
        let compact = w < 620.;
        let image_w = if item.image.is_none() {
            0.
        } else if compact {
            w - 28.
        } else {
            (w * 0.39).min(474.)
        };
        let image_h = (image_w * 0.5625).min(278.);
        let tx = if compact || image_w == 0. {
            20.
        } else {
            image_w + 34.
        };
        let ty = if compact && image_w > 0. {
            image_h + 31.
        } else {
            18.
        };
        let tw = w - tx - 20.;
        let title_lines = lines(&item.title, tw, 18., BOLD, cx).max(1);
        let (brief, count, more) = summary_lines(&item.description, tw, 3, cx);
        let expanded = self.studio.addon_expanded && more;
        let (body, count) = if expanded {
            (
                item.description.as_str(),
                lines(&item.description, tw, 16., REG, cx),
            )
        } else {
            (brief.as_str(), count)
        };
        let body_y = ty + 25. + title_lines as f32 * 23. + 6.;
        let mut card = panel(0., 0., w, 1., CORNER)
            .child(label(
                tx,
                ty + 8.,
                tw,
                if item.season {
                    "Сезонный пропуск"
                } else {
                    "Дополнение"
                },
                14.,
                MED,
                MUTED,
            ))
            .child(
                paragraph(&item.title, tw, 18., 23., title_lines, WHITE)
                    .font_weight(BOLD)
                    .left(px(tx))
                    .top(px(ty + 25.)),
            );
        if count > 0 {
            card = card.child(
                paragraph(body, tw, 16., 22., count, SOFT)
                    .left(px(tx))
                    .top(px(body_y)),
            );
        }
        let mut bottom = body_y + count as f32 * 22.;
        if more {
            card = card.child(
                label(
                    tx,
                    bottom + 15.,
                    tw,
                    if expanded {
                        "Свернуть"
                    } else {
                        "Читать дальше"
                    },
                    14.,
                    MED,
                    WHITE,
                )
                .id("epic-addon-description")
                .cursor_pointer()
                .hover(|s| s.underline())
                .on_click(cx.listener(move |a, _, _, cx| {
                    cx.stop_propagation();
                    a.studio.addon_expanded = !expanded;
                    cx.notify();
                })),
            );
            bottom += 28.;
        }
        let owned = self.rt.egs.has_catalog_items(&item.namespace, &item.items);
        let price = facts.addon_price(self, item);
        let stack = price.is_some() && tw < 328. && !owned;
        let h = (bottom + if stack { 108. } else { 70. }).max(image_h + 28.);
        if let Some(url) = item.image.as_deref() {
            card = card.child(
                skeleton::asset_tile(
                    picture_key(url),
                    Feature,
                    image_w,
                    image_h,
                    px(11.),
                    self.motion,
                    false,
                )
                .left(px(14.))
                .top(px(if compact { 14. } else { (h - image_h) / 2. })),
            );
        }
        let y = h - 35.;
        if owned {
            card = card.child(glyph(tx, y, "check", 18., GREEN)).child(label(
                tx + 26.,
                y,
                tw - 26.,
                "В библиотеке",
                16.,
                MED,
                GREEN,
            ));
        } else {
            let width = if item.slug.is_empty() { 167. } else { 145. };
            let mut buy_x = tx;
            if let Some(q) = price {
                let py = if stack { y - 42. } else { y };
                let mut x = tx;
                let end = tx + tw - if stack { 0. } else { width + 12. };
                if q.discount > 0 && end - x > 150. {
                    card = card.child(
                        rect(x, py - 14., 60., 28.)
                            .rounded(px(8.))
                            .bg(rgba(0xa6eb7130))
                            .child(
                                label(0., 14., 60., format!("-{}%", q.discount), 15., BOLD, GREEN)
                                    .text_align(TextAlign::Center),
                            ),
                    );
                    x += 70.;
                }
                if let Some(old) = q.original.as_ref().filter(|_| end - x > 192.) {
                    card =
                        card.child(label(x, py, 88., old.clone(), 15., REG, MUTED).line_through());
                    x += 90.;
                }
                card = card.child(label(x, py, end - x, q.label.clone(), 18., BOLD, WHITE));
                if !stack {
                    buy_x = tx + tw - width;
                }
            }
            let selected = Selection::new(self, i, item);
            card = card.child(
                rect(buy_x, y - 19., width, 38.)
                    .rounded(px(12.))
                    .bg(rgb(HOVER))
                    .child(label(
                        15.,
                        19.,
                        width - 47.,
                        if item.slug.is_empty() {
                            "Все дополнения"
                        } else {
                            "В Epic Games"
                        },
                        15.,
                        MED,
                        WHITE,
                    ))
                    .child(glyph(width - 29., 19., "external", 15., WHITE))
                    .id("epic-addon-shop")
                    .cursor_pointer()
                    .hover(|b| b.bg(rgb(0x474747)))
                    .on_click(cx.listener(move |a, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(link) = selected.destination(a, i) {
                            a.open_link(link, cx);
                        } else {
                            a.load_product_details(i, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let card = card.h(px(h)).top(px(49.));
        section = if self.motion && !self.demo {
            section.child(card.with_animation(
                ("epic-addon", current),
                Animation::new(Duration::from_millis(185)).with_easing(motion::smooth),
                |tile, t| tile.opacity(0.52 + 0.48 * t).top(px(49. + 7. * (1. - t))),
            ))
        } else {
            section.child(card)
        };
        (section.h(px(49. + h)), 49. + h + GAP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::{AppContext, TestAppContext};
    use std::{sync::Arc, time::Instant};

    #[gpui::test]
    fn epic_addon_checkout_revalidates_current_game_and_account(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            a.page = P::Game(i);
            a.games[i].owned = false;
            a.region = library::Region::test_market("us");
            a.games[i].epic_slug = "cyberpunk-2077".into();
            let item = Addon {
                namespace: "example".into(),
                slug: "cyberpunk-2077--phantom-liberty".into(),
                id: "phantom".into(),
                title: "Phantom Liberty".into(),
                description: String::new(),
                image: None,
                season: false,
                items: vec![],
                expires: None,
            };
            let mut pick = Selection::new(a, i, &item);
            a.rt.epic_products.insert(
                a.epic_cache_key(i),
                Arc::new(Details {
                    epic_facts: Some(Facts {
                        addons: vec![item],
                        prices: Facts::sample_prices(a.region),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            );
            assert_eq!(
                pick.destination(a, i).as_deref(),
                Some("https://store.epicgames.com/ru/p/cyberpunk-2077--phantom-liberty")
            );
            let name = a.epic_cache_key(i);
            let set_deadline = |a: &mut Launcher, end| {
                let data = Arc::make_mut(a.rt.epic_products.get_mut(&name).unwrap());
                data.epic_facts.as_mut().unwrap().addons[0].expires = end;
            };
            set_deadline(a, Some(library::now() as i64));
            let facts = a.rt.epic_products[&name].epic_facts.as_ref().unwrap();
            assert!(facts.visible_addons(a).next().is_none());
            assert!(pick.destination(a, i).is_none());
            set_deadline(a, None);
            assert!(pick.destination(a, i).is_some());
            a.page = P::Shop;
            assert_eq!(pick.destination(a, i), None);
            a.page = P::Game(i);
            a.rt.egs.generation += 1;
            assert_eq!(pick.destination(a, i), None);
            pick.session += 1;
            a.games[i].epic_slug = "control".into();
            assert_eq!(pick.destination(a, i), None);
        });
    }
}
