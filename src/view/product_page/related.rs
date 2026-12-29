use super::*;
use crate::{model::recommendation_key, product_data::related::Card};
use std::collections::HashSet;

const SPACE: f32 = 14.;

// Only link a campaign named for this publisher. A discounted game alone
// does not establish that it participates in a particular promotion.
fn publisher_campaign(title: &str, publisher: &str) -> bool {
    let title = title.trim().to_lowercase();
    let publisher = publisher.trim().to_lowercase();
    !publisher.is_empty()
        && title
            .strip_prefix("распродажа издателя ")
            .or_else(|| title.strip_prefix("распродажа "))
            .or_else(|| title.strip_suffix(" publisher sale"))
            .or_else(|| title.strip_suffix(" sale"))
            .is_some_and(|name| name.trim_matches(['«', '»', '"']) == publisher)
}

fn event_row(y: f32, w: f32, title: &str, icon: &str, arrow: &str) -> Div {
    rect(0., y, w, 58.)
        .rounded(px(CORNER))
        .bg(rgb(PANEL))
        .child(glyph(18., 29., icon, 20., GREEN))
        .child(label(52., 29., w - 98., title.to_owned(), 17., MED, WHITE))
        .child(glyph(w - 34., 29., arrow, 17., SOFT))
}

#[derive(Clone, Copy)]
enum Pick<'a> {
    Steam(&'a Card),
    Library(usize),
}

#[derive(Clone, Copy, Debug)]
enum Destination {
    Steam(u32),
    Library(usize),
}

struct Grid {
    columns: usize,
    count: usize,
    width: f32,
    image: f32,
    height: f32,
    side: bool,
}

impl Grid {
    fn image_corners(&self) -> Corners<Pixels> {
        if self.side {
            Corners {
                top_left: px(CORNER),
                bottom_left: px(CORNER),
                ..Default::default()
            }
        } else {
            skeleton::top_corners(CORNER)
        }
    }

    fn new(w: f32, count: usize) -> Self {
        let columns = ((w + SPACE) / 220.).floor().clamp(1., 6.) as usize;
        let count = count.min(if columns <= 3 { columns * 2 } else { columns });
        let columns = columns.min(count).max(1);
        let width = (w + SPACE) / columns as f32 - SPACE;
        let side = width > 430.;
        let image = if side {
            (width * 0.41).min(304.)
        } else {
            width
        };
        let height = (image * 215. / 460.).round() + if side { 0. } else { 71. };
        Self {
            columns,
            count,
            width,
            image,
            height,
            side,
        }
    }

    fn extent(&self) -> f32 {
        let rows = self.count.div_ceil(self.columns) as f32;
        45. + (self.height + SPACE) * rows - SPACE + 28.
    }
}

impl Launcher {
    fn visible_related(&self, app: u32, title: &str) -> bool {
        !self.blocked(app, title)
            && (self.rt.prefs.hidden.is_empty()
                || !self
                    .games
                    .iter()
                    .any(|g| g.steam == app && self.rt.prefs.hidden.contains(&g.uid)))
    }

    fn open_related(&mut self, owner: usize, target: Destination, cx: &mut Cx) {
        if self.page != P::Game(owner) || !self.on_store_product(owner) {
            return;
        }
        match target {
            Destination::Steam(app) => {
                let Some(title) = self
                    .product_details(owner)
                    .and_then(|d| d.related.title(app))
                else {
                    return;
                };
                if self.visible_related(app, &title) && self.stores(owner).0 != app {
                    self.act(A::Ui(Cmd::Product(studio::Product::Steam(app))), cx);
                }
            }
            Destination::Library(i) => {
                if self.games.get(i).is_some_and(|g| self.public_game(g)) && i != owner {
                    self.goto(P::Game(i));
                    self.update_page(cx);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn related_section(
        &self,
        i: usize,
        data: &Details,
        examples: &[usize],
        w: f32,
        (scroll, h): (f32, f32),
        cx: &mut Cx,
    ) -> (Div, f32) {
        let mut d = rect(0., 0., w, 0.);
        let mut y = 0.;
        let (steam, epic) = self.stores(i);
        let now = library::now();
        let related = &data.related;
        let shop = self
            .rt
            .shop
            .as_ref()
            .filter(|p| p.region == self.region && p.complete);
        if steam != 0
            && related.sale_end.is_some_and(|t| t > now)
            && shop.is_some_and(|p| {
                p.seasonal
                    && p.listings()
                        .find(|o| o.id == steam)
                        .is_some_and(|o| o.sale > 0)
            })
        {
            let link = event_row(y, w, "Сезонная распродажа Steam", "tag", "right");
            d = d.child(
                click("related-season", link, A::Go(P::Sale(Store::Steam)), cx)
                    .hover(|s| s.bg(rgb(HOVER))),
            );
            y += 58. + GAP;
        }
        if let Some(page) = shop.filter(|p| epic && !p.events.is_empty()) {
            if let Some(details) = self.rt.epic_products.get(&self.epic_cache_key(i)) {
                if let Some((n, event)) = page
                    .events
                    .iter()
                    .enumerate()
                    .find(|(_, e)| publisher_campaign(&e.0, &details.publisher))
                {
                    let event = event.clone();
                    let link = event_row(y, w, &event.0, "epic", "external");
                    d = d.child(
                        link.id("related-publisher")
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .on_click(cx.listener(move |a, _, _, cx| {
                                cx.stop_propagation();
                                if a.page == P::Game(i)
                                    && a.rt.shop.as_ref().is_some_and(|page| {
                                        page.region == a.region
                                            && page.events.get(n) == Some(&event)
                                    })
                                {
                                    a.act(A::Ui(Cmd::External(Route::Publisher(n))), cx);
                                }
                            })),
                    );
                    y += 58. + GAP;
                }
            }
        }
        let mut names = HashSet::from([
            recommendation_key(&self.games[i].title),
            recommendation_key(&data.title),
        ]);
        let mut apps = HashSet::from([steam]);
        for &id in examples {
            let game = &self.games[id];
            names.insert(recommendation_key(&game.title));
            apps.insert(game.steam);
        }
        let mut series = vec![];
        let mut similar = vec![];
        if steam > 0 {
            for (list, out) in [
                (&related.series, &mut series),
                (&related.similar, &mut similar),
            ] {
                for card in list {
                    if !apps.contains(&card.app)
                        && self.visible_related(card.app, &card.title)
                        && names.insert(recommendation_key(&card.title))
                    {
                        apps.insert(card.app);
                        out.push(Pick::Steam(card));
                    }
                }
            }
        }
        let local = similar.is_empty();
        if local && self.page == P::Game(i) {
            for j in self.recommendations(0) {
                let g = &self.games[j];
                if self.public_game(g)
                    && (g.steam == 0 || !apps.contains(&g.steam))
                    && g.store != Store::Local
                    && names.insert(recommendation_key(&g.title))
                {
                    apps.insert(g.steam);
                    similar.push(Pick::Library(j));
                    if similar.len() == 6 {
                        break;
                    }
                }
            }
        }
        let heading = if local {
            "Похожие игры из библиотеки"
        } else {
            "Похожие игры"
        };
        for (title, items) in [(related.heading.as_str(), series), (heading, similar)] {
            if items.is_empty() {
                continue;
            }
            let mut grid = Grid::new(w, items.len());
            let (left, ih) = if grid.side {
                (grid.image + 18., grid.height)
            } else {
                (15., grid.height - 71.)
            };
            let text_w = grid.width - left - 15.;
            // In a series, the distinguishing part of a name is often its suffix.
            // Reserve a second line only if one of the visible games needs it.
            let wrapped = items.iter().take(grid.count).any(|item| {
                let name = match item {
                    Pick::Steam(card) => &card.title,
                    Pick::Library(j) => &self.games[*j].title,
                };
                lines(name, text_w, 16., MED, cx) > 1
            });
            let title_lines = if wrapped { 2 } else { 1 };
            if wrapped && !grid.side {
                grid.height += 21.;
            }
            let title_h = title_lines as f32 * 21.;
            let title_y = if grid.side {
                (ih - title_h - 26.) * 0.5
            } else {
                ih + 13.
            };
            if y + grid.extent() >= scroll && y <= scroll + h {
                d = d.child(label(0., y + 14., w, title.to_owned(), 22., BOLD, WHITE));
                for (n, item) in items.into_iter().take(grid.count).enumerate() {
                    let x = (n % grid.columns) as f32 * (grid.width + SPACE);
                    let top = y + 45. + (n / grid.columns) as f32 * (grid.height + SPACE);
                    let (key, name, price, store_icon, target) = match item {
                        Pick::Steam(card) => (
                            picture_key(&card.header),
                            card.title.as_str(),
                            card.price(now),
                            "steam",
                            Destination::Steam(card.app),
                        ),
                        Pick::Library(j) => {
                            let g = &self.games[j];
                            (
                                g.key,
                                g.title.as_str(),
                                "В библиотеке",
                                g.store.icon(),
                                Destination::Library(j),
                            )
                        }
                    };
                    let tile = rect(x, top, grid.width, grid.height)
                        .rounded(px(CORNER))
                        .overflow_hidden()
                        .bg(rgb(PANEL))
                        .child(skeleton::asset_tile(
                            key,
                            Small,
                            grid.image,
                            ih,
                            grid.image_corners(),
                            self.motion,
                            false,
                        ))
                        .child(
                            paragraph(name, text_w, 16., 21., title_lines, WHITE)
                                .font_weight(MED)
                                .left(px(left))
                                .top(px(title_y)),
                        )
                        .child(
                            rect(left, title_y + title_h + 4., text_w, 22.)
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(icon(store_icon, 15., MUTED))
                                .child(
                                    font(
                                        if price.is_empty() { "Steam" } else { price }.to_owned(),
                                        14.,
                                        MED,
                                        SOFT,
                                    )
                                    .min_w_0()
                                    .truncate(),
                                )
                                .child(icon("right", 15., MUTED)),
                        );
                    d = d.child(
                        tile.id(ElementId::Name(format!("related-{i}-{target:?}").into()))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .active(|s| s.opacity(0.82))
                            .on_click(cx.listener(move |a, _, _, cx| {
                                cx.stop_propagation();
                                a.open_related(i, target, cx);
                            })),
                    );
                }
            }
            y += grid.extent();
        }
        (d.h(px(y)), y)
    }
}

#[cfg(test)]
mod tests {
    use super::{publisher_campaign, Card, Destination, Grid, CORNER, SPACE};
    use crate::{product_data::Details, runtime::Runtime, Launcher, P};
    use gpui::px;
    use gpui::{AppContext, TestAppContext};
    use std::{sync::Arc, time::Instant};

    #[core::prelude::v1::test]
    fn publisher_names_must_match_the_actual_campaign() {
        assert!(publisher_campaign(
            "Распродажа издателя «North Games»",
            "North Games"
        ));
        assert!(publisher_campaign(
            "North Games Publisher Sale",
            "North Games"
        ));
        assert!(!publisher_campaign(
            "Распродажа издателя North Games",
            "North"
        ));
        assert!(!publisher_campaign("Зимняя распродажа", "North Games"));
        assert!(!publisher_campaign("Распродажа издателя", ""));
    }

    #[core::prelude::v1::test]
    fn grids_keep_headers_wide_at_all_product_widths() {
        for w in [312., 455., 768., 1024., 1440., 1920.] {
            for count in 1..=12 {
                let grid = Grid::new(w, count);
                let corners = grid.image_corners();
                assert_eq!(corners.top_left, px(CORNER));
                assert_eq!(corners.top_right, px(if grid.side { 0. } else { CORNER }));
                assert_eq!(corners.bottom_left, px(if grid.side { CORNER } else { 0. }));
                assert_eq!(corners.bottom_right, px(0.));
                let used = (grid.width + SPACE) * grid.columns as f32 - SPACE;
                let art_h = grid.height - if grid.side { 0. } else { 71. };
                assert!((used - w).abs() < 0.1);
                assert!((art_h - grid.image * 215. / 460.).abs() <= 0.5);
                assert!(grid.count <= count && grid.extent() >= grid.height + 70.);
            }
        }
    }

    #[gpui::test]
    fn shelf_skips_games_already_shown_with_playtime(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            let i = a.index("cyberpunk");
            let other = a.index("elden-ring");
            let mut data = Details::default();
            let mut same_app = Card::default();
            same_app.app = a.games[other].steam;
            same_app.title = "Localised title".into();
            let mut same_title = Card::default();
            same_title.app = 10000004;
            same_title.title = format!("{} Deluxe Edition", a.games[other].title);
            data.related.similar = vec![same_app, same_title];
            let area = (0., 600.);
            assert!(a.related_section(i, &data, &[], 960., area, cx).1 > 0.);
            assert_eq!(a.related_section(i, &data, &[other], 960., area, cx).1, 0.);
        });
    }

    #[gpui::test]
    fn hidden_or_stale_cards_never_open_and_back_restores_the_product(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            let i = a.index("cyberpunk");
            let mut data = Details::default();
            let mut card = Card::default();
            card.title = "Discovery fixture".into();
            card.app = 10000004;
            let target = Destination::Steam(card.app);
            data.related.similar.push(card);
            a.rt.product_data.insert(a.games[i].steam, Arc::new(data));
            a.goto(P::Shop);
            a.goto(P::Game(i));
            a.scroll = 380.;
            a.rt.blocked_apps.insert(10000004);
            a.open_related(i, target, cx);
            a.rt.blocked_apps.remove(&10000004);
            a.open_related(i, Destination::Steam(10000003), cx);
            assert!(a.page == P::Game(i));
            a.open_related(i, target, cx);
            let P::Game(j) = a.page else {
                panic!("expected related game")
            };
            assert!(a.games[j].steam == 10000004 && a.on_store_product(j));
            a.go_back();
            assert!(a.page == P::Game(i) && a.scroll == 380. && a.rt.opened.is_empty());
        });
    }
}
