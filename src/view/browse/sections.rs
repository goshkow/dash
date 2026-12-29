use super::*;

// Keep these store lists separate from the Steam tag IDs. They open in the
// same explorer as a genre, with the original provider order and actions.
pub(super) const PLAYED: u32 = u32::MAX - 3;
pub(super) const FREE: u32 = u32::MAX - 2;
pub(super) const RECENT: u32 = u32::MAX - 1;
pub(super) const NEXT: u32 = u32::MAX;
const GAP: f32 = 16.;

pub(crate) const ALL_GAMES: u32 = u32::MAX - 4;
pub(super) const PERSONAL: u32 = u32::MAX - 5;
pub(super) const DEALS: u32 = u32::MAX - 6;
pub(super) const RELEASES: u32 = u32::MAX - 7;
const PER_PAGE: usize = 12;

const RANKS: [(u32, &str); 4] = [
    (PLAYED, "Популярное сейчас"),
    (RECENT, "Новинки"),
    (FREE, "Бесплатные игры"),
    (NEXT, "Скоро выйдут"),
];

/// The label and the round arrow are two targets for the same collection.
/// Carousels keep their own left/right controls for moving between slides.
pub(super) fn heading(
    tag: u32,
    title: &'static str,
    x: f32,
    mid: f32,
    w: f32,
    size: f32,
    cx: &mut Cx,
) -> Button {
    let width = (text_width(title, size, BOLD, cx).ceil() + 4.).min(w);
    let tile =
        rect(x, mid - 20., width, 40.).child(label(0., 20., width, title, size, BOLD, WHITE));
    click(
        format!("section-title-{tag}"),
        tile,
        A::Ui(Cmd::Explore(Some(tag as usize))),
        cx,
    )
    .debug_selector(move || format!("section-title-{tag}").into())
    .hover(|s| s.opacity(0.75))
}

struct Collection<'a> {
    title: &'static str,
    entries: Vec<(&'a Offer, bool, A)>,
}

impl Collection<'_> {
    fn pages(&self) -> usize {
        self.entries.len().div_ceil(PER_PAGE).max(1)
    }
}

fn section_title(tag: u32) -> &'static str {
    match tag {
        ALL_GAMES => "Все игры",
        PERSONAL => "Стоит попробовать",
        DEALS => "Распродажа",
        RELEASES => "Крупные релизы",
        _ => TOPICS
            .iter()
            .chain(&RANKS)
            .find_map(|&(id, name)| (id == tag).then_some(name))
            .unwrap_or("Подборка"),
    }
}

fn pager(page: usize, pages: usize, id: &'static str, w: f32, mid: f32, cx: &mut Cx) -> Div {
    let mut bar = rect(w - 234., mid - 19., 234., 38.).child(
        label(
            0.,
            19.,
            132.,
            format!("{}  /  {}", page + 1, pages),
            15.,
            MED,
            SOFT,
        )
        .text_align(TextAlign::Right),
    );
    for (x, icon, to) in [
        (148., "left", page.checked_sub(1)),
        (196., "right", (page + 1 < pages).then_some(page + 1)),
    ] {
        bar = if let Some(to) = to {
            bar.child(
                round(
                    format!("section-{id}-{icon}"),
                    x,
                    0.,
                    38.,
                    icon,
                    A::Ui(Cmd::ExplorePage(to)),
                    cx,
                )
                .debug_selector(move || format!("section-{id}-{icon}").into()),
            )
        } else {
            bar.child(
                rect(x, 0., 38., 38.)
                    .rounded_full()
                    .bg(rgba(0xffffff0a))
                    .child(glyph(10., 19., icon, 18., MUTED)),
            )
        };
    }
    bar
}

impl Launcher {
    /// Resolve by collection id every frame. Feed refreshes can reorder the
    /// topics array, or temporarily remove an entire topic while loading.
    fn collection(&self, tag: u32) -> Collection<'_> {
        let mut result = Collection {
            title: section_title(tag),
            entries: Vec::new(),
        };
        let Some(page) = self.rt.shop.as_ref().filter(|p| p.region == self.region) else {
            return result;
        };
        let index = self.shop_index(page);
        let row = |i: usize| {
            let item = &index.pool[i];
            (&item.offer, item.epic(), item.action())
        };
        match tag {
            ALL_GAMES => {
                result.entries.extend(index.all.iter().copied().map(row));
                result.entries.extend(
                    index
                        .extra
                        .iter()
                        .map(|item| (&item.offer, item.epic(), item.action())),
                );
            }
            PERSONAL => {
                if let Some(&first) = index.personal.first() {
                    result.title = index.pool[first].personal_heading();
                }
                result
                    .entries
                    .extend(index.personal.iter().copied().map(row));
            }
            DEALS => {
                result.entries.extend(
                    index
                        .deals
                        .iter()
                        .filter(|(_, epic, o)| current_sale(self, page, o, *epic) > 0)
                        .map(|(action, epic, o)| (o, *epic, *action)),
                );
            }
            RELEASES => {
                let dates = library::network::release_window(library::now());
                result.entries.extend(
                    page.chart
                        .iter()
                        .filter(|r| {
                            dates.contains(&r.released) && !index.hidden.contains(&r.offer.id)
                        })
                        .map(|r| (&r.offer, false, self.market_action(&r.offer))),
                );
            }
            _ => {
                if let Some(topic) = index.topics.iter().find(|t| t.tag == tag) {
                    result.title = topic.name;
                    result
                        .entries
                        .extend(topic.items.iter().copied().map(row).filter(
                            |(o, epic, _)| match tag {
                                1 => current_sale(self, page, o, *epic) > 0,
                                FREE => quote(self, page, o, *epic).current == "Бесплатно",
                                _ => true,
                            },
                        ));
                }
            }
        }
        result
    }

    pub(crate) fn explore_pages(&self, tag: usize) -> usize {
        self.collection(tag as u32).pages()
    }

    pub(super) fn collection_page(&self, tag: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let group = self.collection(tag as u32);
        let pages = group.pages();
        let current = self.studio.explore_page.min(pages - 1);
        let entries = &group.entries;
        let mut d = rect(0., 0., w, h)
            .child(
                btn(
                    "section-back",
                    0.,
                    24.,
                    116.,
                    42.,
                    "Назад",
                    "left",
                    A::Back,
                    cx,
                )
                .debug_selector(|| "section-back".into()),
            )
            .child(label(
                0.,
                108.,
                w,
                group.title,
                if w < 780. { 27. } else { 32. },
                BOLD,
                WHITE,
            ));
        if self.region.includes(Store::Steam) {
            d = d.child(btn(
                "section-cart",
                w - 126.,
                24.,
                126.,
                42.,
                "Корзина",
                "bag",
                A::Show(D::Cart),
                cx,
            ));
        }
        if entries.is_empty() {
            if self.rt.shop_refresh || self.rt.shop.as_ref().is_some_and(|s| !s.complete) {
                return (d.child(self.loading_rows(0., 160., w, 3)), h);
            }
            return (
                d.child(label(
                    0.,
                    164.,
                    w,
                    "В этой подборке пока нет доступных игр",
                    16.,
                    REG,
                    SOFT,
                ))
                .child(btn(
                    "section-retry",
                    0.,
                    198.,
                    144.,
                    42.,
                    "Обновить",
                    "refresh",
                    A::Ui(Cmd::RefreshStore),
                    cx,
                )),
                h,
            );
        }
        let start = current * PER_PAGE;
        let end = (start + PER_PAGE).min(entries.len());
        let shown = &entries[start..end];
        let count = if pages > 1 {
            format!("{}–{} из {}", start + 1, end, entries.len())
        } else {
            model::count(entries.len())
        };
        d = d.child(label(0., 151., w - 240., count, 15., MED, SOFT));
        if pages > 1 {
            d = d.child(pager(current, pages, "top", w, 148., cx));
        }
        let Some(page) = self.rt.shop.as_ref() else {
            return (d, h);
        };
        let cols = search::result_columns(w).min(shown.len());
        let rows = shown.len().div_ceil(cols);
        let mut top = 190.;
        let t = motion::smooth(self.studio.tab_enter);
        for r in 0..rows {
            let range = deal_range(r, rows, shown.len());
            let cw = (w + GAP) / range.len() as f32 - GAP;
            let single = range.len() == 1;
            let (height, art) = if single {
                let (_, height, art) = Self::recommendation_size(cw, false);
                (height, art)
            } else {
                let image = (cw * 0.53).round().min(318.);
                (image + 128., [0., 0., cw, image])
            };
            if top + height >= self.scroll - 80. && top < self.scroll + h + 80. {
                for (col, i) in range.enumerate() {
                    let (offer, epic, action) = shown[i];
                    let card = if single {
                        self.recommendation(page, offer, epic, cw, height, art, cx)
                    } else {
                        self.offer_panel(page, offer, epic, cw, height, art, cx)
                    }
                    .left(px(col as f32 * (cw + GAP)))
                    .top(px(top + 8. * (1. - t)))
                    .opacity(t);
                    d = d.child(
                        self.shop_art_click(
                            format!("section-{tag}-{}", start + i),
                            card,
                            action,
                            cx,
                            art,
                        )
                        .hover(|s| s.bg(rgb(HOVER))),
                    );
                }
            }
            top += height + 20.;
        }
        if top + 50. > h {
            d = d.child(btn(
                "section-back-bottom",
                0.,
                top,
                116.,
                42.,
                "Назад",
                "left",
                A::Back,
                cx,
            ));
            if pages > 1 {
                d = d.child(pager(current, pages, "bottom", w, top + 21., cx));
            }
            top += 52.;
        }
        (d, (top + 20.).max(h))
    }
}

// Collapse marketing aliases only within a collection. The cards still use
// the original edition, store and price, even for a localized Epic title.
#[derive(Default)]
pub(super) struct Unique {
    apps: HashSet<u32>,
    names: HashSet<String>,
}

impl Unique {
    pub(super) fn insert(&mut self, page: &Storefront, row: &CatalogRow) -> bool {
        let slug = row
            .epic_index
            .and_then(|n| page.epic_sales.get(n))
            .map_or("", |r| r.slug.as_str());
        self.insert_offer(&row.offer, row.steam_id, slug)
    }

    pub(super) fn insert_offer(&mut self, offer: &Offer, steam: Option<u32>, slug: &str) -> bool {
        let name = model::recommendation_key(&offer.name);
        let slug = (!slug.is_empty())
            .then(|| model::recommendation_key(slug.trim_end_matches("/home")))
            .filter(|s| !s.is_empty());
        if steam.is_some_and(|id| self.apps.contains(&id))
            || self.names.contains(&name)
            || slug.as_ref().is_some_and(|s| self.names.contains(s))
        {
            return false;
        }
        self.apps.extend(steam);
        self.names.insert(name);
        self.names.extend(slug);
        true
    }
}

pub(super) fn ranked_topics(page: &Storefront, pool: &[CatalogRow]) -> Vec<Topic> {
    let mut topics = Vec::new();
    for (tag, name) in RANKS {
        let mut rows = pool
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let rank = match tag {
                    PLAYED => row.played_rank(page),
                    FREE => row.free_rank(page),
                    RECENT => row.ranks[2],
                    _ => row.ranks[1],
                };
                rank.map(|rank| (rank, i))
            })
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            rows.sort_unstable();
            let mut unique = Unique::default();
            topics.push(Topic {
                tag,
                name,
                art: None,
                items: rows
                    .into_iter()
                    .map(|(_, i)| i)
                    .filter(|&i| unique.insert(page, &pool[i]))
                    .collect(),
            });
        }
    }
    topics
}

pub(super) fn portrait(o: &Offer, w: f32, h: f32, r: f32) -> Div {
    let mut tile = rect(0., 0., w, h)
        .rounded(px(r))
        .bg(rgb(PANEL))
        .overflow_hidden();
    if let Some(key) = o.poster {
        tile = tile.child(cover_image(key, o.name.clone(), w, h, r));
    } else {
        tile = tile.child(picture(o.cover, Small, w, h, r));
    }
    tile.child(cover_outline(w, h, r))
}

pub(super) fn more(topic: &Topic, x: f32, y: f32, cx: &mut Cx) -> Button {
    let tag = topic.tag;
    round(
        format!("all-{}", topic.tag),
        x,
        y - 18.,
        36.,
        "right",
        A::Ui(Cmd::Explore(Some(topic.tag as usize))),
        cx,
    )
    .debug_selector(move || format!("section-more-{tag}").into())
}

pub(super) fn strip_columns(w: f32, wide: bool) -> usize {
    if wide {
        ((w + GAP) / 300.).floor().clamp(2., 6.) as usize
    } else {
        ((w + GAP) / 178.).floor().clamp(3., 9.) as usize
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Quote<'a> {
    pub(crate) current: &'a str,
    pub(crate) previous: Option<&'a str>,
    pub(crate) sale: u32,
}

impl Launcher {
    /// Prices are identified by store and edition, never inferred from a percentage.
    /// The product response can be more recent than the front page or arrive first.
    pub(crate) fn product_deal<'a>(
        &'a self,
        i: usize,
        store: Store,
        current: &'a str,
    ) -> Quote<'a> {
        let plain = Quote {
            current,
            previous: None,
            sale: 0,
        };
        if !self.region.includes(store) {
            return plain;
        }
        if store == Store::Steam && crate::product::paid_label(current) {
            let id = self.stores(i).0;
            if let Some(data) = self
                .rt
                .product_data
                .get(&id)
                .filter(|d| !d.title.trim().is_empty())
            {
                // Prices alone do not identify packages. A bundle, free license
                // or an edition with its own title must never decorate the base game.
                let now = library::now();
                let mut packages = data.editions.iter().filter(|e| {
                    e.bundle == 0
                        && !e.free_package
                        && e.title.trim() == data.title.trim()
                        && e.url(id, self.region.steam(), now).is_some()
                });
                if let Some(package) = packages.next() {
                    if packages.next().is_some()
                        || package.price != current
                        || !(1..=99).contains(&package.discount)
                    {
                        return plain;
                    }
                    return Quote {
                        current,
                        previous: package
                            .original
                            .as_deref()
                            .filter(|v| *v != current && crate::product::paid_label(v)),
                        sale: u32::from(package.discount),
                    };
                }
            }
        }
        if store == Store::Epic {
            let slug = self.epic_product_slug(i);
            if let Some(data) = self.epic_product_quote(&self.games[i].title, slug) {
                if data.epic_quote_rejected || self.epic_session_price(data) != Some(current) {
                    return plain;
                }
                if let Some(price) = data
                    .epic_facts
                    .as_ref()
                    .and_then(|f| f.current_price(self, slug))
                {
                    if price.label != current || !(1..=99).contains(&price.discount) {
                        return plain;
                    }
                    return Quote {
                        current,
                        previous: price
                            .original
                            .as_deref()
                            .filter(|v| *v != current && crate::product::paid_label(v)),
                        sale: price.discount as u32,
                    };
                }
            }
        }
        let Some(page) = self.rt.shop.as_ref().filter(|p| p.region == self.region) else {
            return plain;
        };
        // A product can have a second seller. Bind each amount to its
        // own package or slug before decorating the checkout price.
        let offer = if store == Store::Steam {
            let id = self.stores(i).0;
            page.sale
                .iter()
                .chain(page.listings())
                .find(|o| id > 0 && o.id == id && o.cost == current && o.sale > 0)
        } else {
            let slug = self.epic_product_slug(i);
            let game = &self.games[i];
            page.epic_sales
                .iter()
                .find(|row| {
                    !slug.is_empty()
                        && row.slug.trim_end_matches("/home") == slug
                        && (game.epic_items.is_empty() || game.epic_items == row.epic_items)
                        && row.offer.cost == current
                })
                .map(|row| &row.offer)
        };
        if let Some(offer) = offer {
            bound_quote(self, page, offer, store == Store::Epic, current)
        } else {
            plain
        }
    }
}

pub(super) fn epic_card_price<'a>(
    app: &'a Launcher,
    page: &'a Storefront,
    o: &'a Offer,
) -> Option<&'a str> {
    let row = page
        .epic_sales
        .get(o.id as usize)
        .filter(|sale| page.region == app.region && sale.offer.name == o.name)?;
    app.epic_listing_price(&o.name, &row.slug, (o.sale == 0).then_some(o.cost.as_str()))
}

fn quote<'a>(app: &'a Launcher, page: &'a Storefront, o: &'a Offer, epic: bool) -> Quote<'a> {
    let price = if epic {
        epic_card_price(app, page, o).unwrap_or("Уточнить")
    } else {
        app.steam_price(o.id, Some(&o.cost))
    };
    bound_quote(app, page, o, epic, price)
}

/// Callers resolve the exact edition first. A cached discount must never follow
/// a different quote or market. Only a store can supply the crossed-out price.
pub(crate) fn bound_quote<'a>(
    app: &'a Launcher,
    page: &'a Storefront,
    o: &'a Offer,
    epic: bool,
    current: &'a str,
) -> Quote<'a> {
    let available = page.region == app.region
        && app
            .region
            .includes(if epic { Store::Epic } else { Store::Steam });
    let current = if !available {
        "Уточнить"
    } else if !epic
        && current == "Уточнить цену"
        && o.sale == 0
        && o.cost == "Скоро"
        && !app
            .rt
            .product_data
            .get(&o.id)
            .is_some_and(|d| d.has_steam_quote())
    {
        &o.cost
    } else {
        current
    };
    let valid = available
        && current == o.cost
        && match o.sale {
            1..=99 => crate::product::paid_label(current),
            100 => {
                !epic
                    && current == "Бесплатно"
                    && matches!(
                        app.steam_terms(o.id),
                        Some(crate::free_license::Offer::Giveaway { .. })
                    )
            }
            _ => false,
        };
    let previous = if !valid {
        None
    } else if epic {
        page.epic_original.get(&model::normalize(&o.name))
    } else {
        page.steam_original.get(&o.id)
    };
    Quote {
        current,
        previous: previous
            .map(String::as_str)
            .filter(|p| *p != current && crate::product::paid_label(p)),
        sale: if valid { o.sale } else { 0 },
    }
}

pub(super) fn current_sale(app: &Launcher, page: &Storefront, o: &Offer, epic: bool) -> u32 {
    if o.sale == 0 {
        return 0;
    }
    quote(app, page, o, epic).sale
}

pub(crate) fn short_cost(s: &str) -> String {
    let mut label = s
        .trim()
        .replace("UAH", "₴")
        .replace("KZT", "₸")
        .replace("USD", "$")
        .replace("грн", "₴");
    // Only trim the fractional part at the end of the number. A global
    // replacement can change thousands separators in localized prices.
    if let Some((i, _)) = label.rmatch_indices(|c: char| c.is_ascii_digit()).next() {
        let amount = &label[..=i];
        if amount.ends_with(".00") || amount.ends_with(",00") {
            label.replace_range(i - 2..=i, "");
        }
    }
    label
}

const PRICE_H: f32 = 40.;
pub(super) const CAPTION_H: f32 = 90.;

pub(crate) fn text_width(value: &str, size: f32, weight: FontWeight, cx: &Cx) -> f32 {
    let text = cx.text_system();
    let mut font = gpui::font("Segoe UI");
    font.weight = weight;
    let face = text.resolve_font(&font);
    value
        .chars()
        .map(|ch| {
            text.advance(face, px(size), ch)
                .map_or(size, |s| f32::from(s.width))
        })
        .sum::<f32>()
        .ceil()
        + 4.
}

impl Launcher {
    /// All collection cards use the same price order. On narrow posters the
    /// previous and current amounts stack, leaving both currency symbols intact.
    pub(super) fn card_price(
        &self,
        page: &Storefront,
        offer: &Offer,
        epic: bool,
        width: f32,
        cx: &Cx,
    ) -> Div {
        self.quote_line(quote(self, page, offer, epic), epic, width, cx)
    }

    pub(super) fn quote_line(&self, q: Quote<'_>, epic: bool, width: f32, cx: &Cx) -> Div {
        self.price_row(q, epic, width, false, cx)
    }

    fn price_row(&self, q: Quote<'_>, epic: bool, width: f32, trailing: bool, cx: &Cx) -> Div {
        let icon = if epic { "epic" } else { "steam" };
        let mut line = rect(0., 0., width, PRICE_H).child(glyph(0., 20., icon, 16., SOFT));
        let mut x: f32 = 22.;
        if epic && matches!(q.current, "Уточнить" | "Уточнить цену") && self.updating_epic_prices()
        {
            return line.child(
                product_page::loading_tile(60., 12., 5., self.motion)
                    .left(px(x))
                    .top(px(14.)),
            );
        }
        let current = short_cost(match q.current {
            "" | "Уточнить цену" | "Уточнить" => "Цена уточняется",
            p => p,
        });
        let size = if width >= 225. { 16. } else { 14. };
        let current_w = text_width(&current, size, MED, cx);
        let previous = q.previous.map(|s| {
            let old = short_cost(s);
            let width = text_width(&old, 13., REG, cx);
            (old, width)
        });
        let badge = if q.sale == 100 { 52. } else { 46. };
        if trailing {
            let block = current_w
                + previous.as_ref().map_or(0., |(_, w)| w + 6.)
                + if q.sale > 0 { badge + 7. } else { 0. };
            x = x.max(width - block);
            let source = if epic { "Epic Games" } else { "Steam" };
            if x >= 32. + text_width(source, 14., MED, cx) {
                line = line.child(label(23., 20., x - 30., source, 14., MED, SOFT));
            }
        }
        if q.sale > 0 {
            line = line.child(
                rect(x, 8., badge, 24.)
                    .rounded(px(7.))
                    .bg(rgb(0xb6ed89))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font(format!("-{}%", q.sale), 13., BOLD, 0x182313)),
            );
            x += badge + 7.;
        }
        let space = (width - x).max(1.);
        let size = (size * (space / current_w).min(1.)).max(11.);
        let mut mid = 20.;
        if let Some((old, old_w)) = previous {
            let split = old_w + 6. + current_w > space;
            line = line.child(
                label(
                    x,
                    if split { 10. } else { mid },
                    old_w.min(space),
                    old,
                    (13. * (space / old_w).min(1.)).max(11.),
                    REG,
                    MUTED,
                )
                .line_through(),
            );
            if split {
                mid = 29.;
            } else {
                x += old_w + 6.;
            }
        }
        line.child(label(x, mid, width - x, current, size, MED, WHITE))
    }

    pub(super) fn card_caption(
        &self,
        page: &Storefront,
        o: &Offer,
        epic: bool,
        w: f32,
        cx: &Cx,
    ) -> Div {
        let lines = product_page::lines(&o.name, w, 16., MED, cx).clamp(1, 2);
        rect(0., 0., w, CAPTION_H)
            .child(
                product_page::paragraph(&o.name, w, 16., 20., lines, WHITE)
                    .top(px(10.))
                    .font_weight(MED),
            )
            .child(
                self.price_row(quote(self, page, o, epic), epic, w, w >= 320., cx)
                    .top(px(10. + lines as f32 * 20.)),
            )
    }
}

/// A fixed-height feature and a single, equally tall list. Page capacity
/// follows the available height, so the final batch fills the same footprint.
#[derive(Debug)]
struct Layout {
    hero: f32,
    image: f32,
    column: f32,
    x: f32,
    height: f32,
}

impl Layout {
    const ROW_GAP: f32 = 12.;

    fn new(w: f32, count: usize) -> Self {
        let gap = (w * 0.02).clamp(GAP, 32.);
        let hero = match count {
            0 | 1 => w,
            2 => ((w - gap) * 0.53).round(),
            _ => (w * 0.59).round().min(w - gap - 246.),
        };
        let image = (hero * 0.54).round().clamp(170., 565.);
        let x = (hero + gap).min(w);
        Self {
            hero,
            image,
            column: w - x,
            x,
            height: image + 120.,
        }
    }

    fn capacity(&self) -> usize {
        let min_h = if self.column >= 450. { 99. } else { 120. };
        let rows = ((self.height + Self::ROW_GAP) / (min_h + Self::ROW_GAP)).floor();
        (1 + rows as usize).clamp(3, DEALS_PER_PAGE)
    }

    fn row_height(&self, rows: usize) -> f32 {
        (self.height + Self::ROW_GAP) / rows.max(1) as f32 - Self::ROW_GAP
    }
}

pub(super) fn panel_art(w: f32, h: f32) -> [f32; 4] {
    if w < 300. && h > 200. {
        return [0., 0., w, h - 120.];
    }
    let width = if w >= 416. {
        (w * 0.41).min(h * 2.15)
    } else {
        (h * 0.66).min(w - 168.)
    };
    [0., 0., width.round(), h]
}

fn chart_columns(index: &ShopIndex) -> Vec<(&Topic, Vec<usize>)> {
    let mut used = HashSet::new();
    [0, RECENT, NEXT]
        .into_iter()
        .filter_map(|tag| {
            let topic = index.topics.iter().find(|t| t.tag == tag)?;
            let rows = topic
                .items
                .iter()
                .copied()
                .filter(|&i| used.insert(i))
                .take(5)
                .collect::<Vec<_>>();
            (!rows.is_empty()).then_some((topic, rows))
        })
        .collect()
}

impl Launcher {
    pub(super) fn store_strip(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        y: f32,
        tag: u32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref() else {
            return (d, y);
        };
        let index = self.shop_index(page);
        let Some(topic) = index.topics.iter().find(|t| t.tag == tag) else {
            return (d, y);
        };
        if topic.items.is_empty() {
            return (d, y);
        }
        if topic.items.len() == 1 || topic.items.len() == 2 && w >= 1024. {
            let (cw, height, art) = Self::recommendation_size(w, topic.items.len() == 2);
            let end = y + 42. + height + 58.;
            if y > self.scroll + h + 100. || end < self.scroll {
                return (d, end);
            }
            d = d
                .child(heading(tag, topic.name, 0., y, w - 42., 24., cx))
                .child(more(topic, w - 36., y, cx));
            for (slot, &i) in topic.items.iter().enumerate() {
                let item = &index.pool[i];
                let tile = self
                    .recommendation(page, &item.offer, item.epic(), cw, height, art, cx)
                    .left(px(slot as f32 * (cw + 20.)))
                    .top(px(y + 42.));
                d = d.child(
                    self.shop_art_click(
                        format!("strip-{tag}-{slot}"),
                        tile,
                        item.action(),
                        cx,
                        art,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            return (d, end);
        }
        let cols = strip_columns(w, tag == FREE).min(topic.items.len());
        let cw = (w + GAP) / cols as f32 - GAP;
        let wide = tag == FREE || cw > 295.;
        let ph = (cw * if wide { 0.55 } else { 1.49 }).round();
        let end = y + 42. + ph + CAPTION_H + 44.;
        if y > self.scroll + h + 100. || end < self.scroll {
            return (d, end);
        }
        d = d
            .child(heading(tag, topic.name, 0., y, w - 42., 24., cx))
            .child(more(topic, w - 36., y, cx));
        if let Some(&next) = topic.items.get(cols) {
            // A hint of the next cover in the outside margin. Keep the title,
            // price and hit target entirely inside the actual collection.
            let span = (self.studio.pad - GAP - 6.).min(cw * 0.45);
            if span >= 22. {
                let offer = &index.pool[next].offer;
                let image = if wide {
                    Self::offer_banner(offer, cw, ph)
                } else {
                    portrait(offer, cw, ph, 14.)
                };
                d = d.child(
                    rect(w + GAP, y + 42., span, ph)
                        .overflow_hidden()
                        .child(image.opacity(0.75))
                        .child(fade(span, ph, 90., 0x18181800, 0x181818ff, 0.96)),
                );
            }
        }
        for (n, &i) in topic.items.iter().take(cols).enumerate() {
            let row = &index.pool[i];
            let o = &row.offer;
            let tile = rect((cw + GAP) * n as f32, y + 42., cw, ph + CAPTION_H)
                .child(if wide {
                    Self::offer_banner(o, cw, ph)
                } else {
                    portrait(o, cw, ph, 14.)
                })
                .child(self.card_caption(page, o, row.epic(), cw, cx).top(px(ph)));
            d = d.child(
                self.shop_art_click(
                    format!("strip-{tag}-{n}"),
                    tile,
                    row.action(),
                    cx,
                    [0., 0., cw, ph],
                )
                .hover(|s| s.opacity(0.82)),
            );
        }
        (d, end)
    }

    pub(super) fn store_charts(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref() else {
            return (d, y);
        };
        let index = self.shop_index(page);
        let columns = chart_columns(index);
        let Some(tallest) = columns.iter().map(|(_, rows)| rows.len()).max() else {
            return (d, y);
        };
        if columns.len() == 1 || w < 660. {
            return columns.into_iter().fold((d, y), |(d, y), (topic, _)| {
                self.store_strip(d, w, h, y, topic.tag, cx)
            });
        }
        let gap = (w * 0.016).clamp(14., 26.);
        let width = (w + gap) / columns.len() as f32 - gap;
        let compact = width < 300.;
        let row_h = if compact {
            (width * 0.50).round() + 120.
        } else {
            (width * 0.28).round().clamp(128., 152.)
        };
        let step = row_h + 14.;
        let rows_shown = tallest.min(if compact { 3 } else { 5 });
        let bottom = y + 42. + step * rows_shown as f32 - 14.;
        let end = bottom + 65.;
        if y > self.scroll + h + 100. || bottom < self.scroll {
            return (d, end);
        }
        for (col, (topic, rows)) in columns.into_iter().enumerate() {
            let x = col as f32 * (width + gap);
            d = d
                .child(heading(
                    topic.tag,
                    topic.name,
                    x,
                    y,
                    width - 41.,
                    (width * 0.073).clamp(17., 23.),
                    cx,
                ))
                .child(more(topic, x + width - 36., y, cx));
            for (n, i) in rows.into_iter().take(rows_shown).enumerate() {
                let top = y + 42. + step * n as f32;
                if top > self.scroll + h + 80. || top + row_h < self.scroll - 80. {
                    continue;
                }
                let item = &index.pool[i];
                let art = panel_art(width, row_h);
                let card = self
                    .offer_panel(page, &item.offer, item.epic(), width, row_h, art, cx)
                    .left(px(x))
                    .top(px(top));
                d = d.child(
                    self.shop_art_click(
                        format!("top-{}-{n}", topic.tag),
                        card,
                        item.action(),
                        cx,
                        art,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
        }
        (d, end)
    }

    pub(super) fn offer_panel(
        &self,
        page: &Storefront,
        offer: &Offer,
        epic: bool,
        w: f32,
        h: f32,
        art: [f32; 4],
        cx: &Cx,
    ) -> Div {
        let [_, _, pw, ph] = art;
        let stacked = pw == w;
        let gap = if w < 320. {
            10.
        } else if w < 480. {
            14.
        } else {
            18.
        };
        let x = if stacked { gap } else { pw + gap };
        let top = if stacked { ph } else { 0. };
        let text = w - x - gap;
        let room = h - top;
        let size = if stacked && w > 450. {
            23.
        } else {
            (text * 0.072).clamp(16., 20.)
        };
        let line = (size * 1.22).ceil();
        let summary = self
            .offer_description(offer, epic)
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| offer_genres(offer));
        let desc_size: f32 = if text < 225. { 13. } else { 15. };
        let desc_line = desc_size + 4.;
        let reserve = if summary.is_empty() {
            0.
        } else {
            desc_line + 4.
        };
        let limit = if room >= 2. * line + reserve + PRICE_H + 12. {
            2
        } else {
            1
        };
        let lines = product_page::lines(&offer.name, text, size, BOLD, cx).clamp(1, limit);
        let title_h = lines as f32 * line;
        let spare = (room - title_h - PRICE_H - 12.).max(0.);
        let max_lines = ((spare / desc_line) as usize).min(3);
        let (brief, desc_lines, _) = if summary.is_empty() || max_lines == 0 {
            (String::new(), 0, false)
        } else {
            let genres = if max_lines == 1 {
                offer_genres(offer)
            } else {
                String::new()
            };
            let short = if genres.is_empty() { &summary } else { &genres };
            product_page::summary_lines(short, text * 16. / desc_size, max_lines, cx)
        };
        let used = title_h
            + if desc_lines == 0 {
                0.
            } else {
                4. + desc_lines as f32 * desc_line
            };
        let title_top = top + ((room - PRICE_H - used) * 0.5).round().max(5.);
        let mut tile = rect(0., 0., w, h)
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .child(if stacked {
                Self::offer_banner(offer, pw, ph)
            } else if pw > ph {
                rect(0., 0., pw, ph)
                    .rounded(px(12.))
                    .bg(rgb(PANEL))
                    .child(picture(offer.cover, Small, pw, ph, 12.))
                    .child(cover_outline(pw, ph, 12.))
            } else {
                portrait(offer, pw, ph, 12.)
            })
            .child(
                product_page::paragraph(&offer.name, text, size, line, lines, WHITE)
                    .left(px(x))
                    .top(px(title_top))
                    .font_weight(BOLD),
            );
        if desc_lines > 0 {
            tile = tile.child(
                product_page::paragraph(&brief, text, desc_size, desc_line, desc_lines, SOFT)
                    .left(px(x))
                    .top(px(title_top + title_h + 4.))
                    .font_weight(REG),
            );
        }
        let price = self.price_row(quote(self, page, offer, epic), epic, text, true, cx);
        tile.child(price.left(px(x)).top(px(h - PRICE_H - 4.)))
    }

    pub(super) fn discount_shelf(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        y: f32,
        page: &Storefront,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let index = self.shop_index(page);
        let mut deals: Vec<_> = index
            .deals
            .iter()
            .filter(|(_, epic, o)| current_sale(self, page, o, *epic) > 0)
            .collect();
        let layout = Layout::new(w, deals.len());
        let size = layout.capacity();
        if deals.len() != index.deals.len() || size != DEALS_PER_PAGE {
            mix_deals(&mut deals, size, |row| row.1);
        }
        let filters = self.region.single().is_none();
        if deals.is_empty() && (!filters || self.shop_filter.is_none()) {
            return (d, y);
        }
        let pages = deals.len().div_ceil(size).max(1);
        let current = deal_offset(deals.len(), size, self.studio.deals_page) / size;
        let controls = if pages > 1 { 100. } else { 0. };
        let height = if deals.is_empty() { 55. } else { layout.height };
        let end = y + 48. + height + 66.;
        if y > self.scroll + h + 100. || end < self.scroll {
            return (d, end);
        }
        d = d.child(heading(
            DEALS,
            "Распродажа",
            0.,
            y,
            w - controls - if filters { 290. } else { 0. },
            if w < 760. { 22. } else { 25. },
            cx,
        ));
        if filters {
            d = d.child(self.filters(w - 274. - controls, y - 18., false, cx));
        }
        if deals.is_empty() {
            return (
                d.child(label(
                    0.,
                    y + 58.,
                    w,
                    "Сейчас нет скидок в этом магазине",
                    16.,
                    REG,
                    MUTED,
                )),
                end,
            );
        }
        if pages > 1 {
            for (n, arrow, to, step) in [
                (0, "left", (current + pages - 1) % pages, -1),
                (1, "right", (current + 1) % pages, 1),
            ] {
                d = d.child(round(
                    format!("deals-{n}"),
                    w - 84. + n as f32 * 46.,
                    y - 19.,
                    38.,
                    arrow,
                    A::Ui(Cmd::DealsPage(to, step)),
                    cx,
                ));
            }
            if page.complete && self.scroll == self.target && self.studio.deals_motion.offset == 0.
            {
                let mut warm = index.warm.borrow_mut();
                let next = &deals[deal_range((current + 1) % pages, pages, deals.len())];
                let row = layout.row_height(next.len() - 1);
                for (n, (_, _, o)) in next.iter().enumerate() {
                    if n == 0 || next.len() == 2 {
                        warm.add(o.cover, Feature);
                    } else if panel_art(layout.column, row)[2] > row {
                        warm.add(o.cover, Small);
                    } else if let Some(key) = o.poster {
                        warm.add(key, Cover);
                    } else {
                        warm.add(o.cover, Small);
                    }
                }
            }
        }
        let t = motion::smooth(self.studio.filter_enter);
        let cursor = current as f32
            + if pages > 1 {
                self.studio.deals_motion.offset
            } else {
                0.
            };
        let mut viewport = rect(0., y + 48. + (1. - t) * 6., w, height)
            .overflow_hidden()
            .opacity(t);
        for p in (cursor.floor() as i32)..=(cursor.ceil() as i32) {
            let batch = p.rem_euclid(pages as i32) as usize;
            let mut group = rect(((p as f32 - cursor) * (w + 20.)).round(), 0., w, height);
            let items = &deals[deal_range(batch, pages, deals.len())];
            let row_h = layout.row_height(items.len() - 1);
            for (n, &&(action, epic, ref o)) in items.iter().enumerate() {
                let name = format!("deal-{epic}-{}", o.id);
                if n == 0 || items.len() == 2 {
                    let (left, pw) = if n == 0 {
                        (0., layout.hero)
                    } else {
                        (layout.x, layout.column)
                    };
                    let ph = layout.image;
                    let hero = self
                        .offer_panel(page, o, epic, pw, height, [0., 0., pw, ph], cx)
                        .left(px(left));
                    group = group.child(
                        self.shop_art_click(name, hero, action, cx, [0., 0., pw, ph])
                            .hover(|s| s.opacity(0.85)),
                    );
                } else {
                    let art = panel_art(layout.column, row_h);
                    let row = self
                        .offer_panel(page, o, epic, layout.column, row_h, art, cx)
                        .left(px(layout.x))
                        .top(px((n - 1) as f32 * (row_h + Layout::ROW_GAP)));
                    group = group.child(
                        self.shop_art_click(name, row, action, cx, art)
                            .hover(|s| s.bg(rgb(HOVER))),
                    );
                }
            }
            viewport = viewport.child(group);
        }
        let viewport = moving_edges(viewport, w, height, cursor, (w * 0.068).clamp(36., 96.));
        (d.child(viewport), end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn collections_use_the_requested_feed_and_keep_their_title_when_empty(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.motion = false;
            a.preview_storefront();
            let page = a.rt.shop.as_mut().unwrap();
            page.coming = page.offers.clone();
            let index = a.shop_index(a.rt.shop.as_ref().unwrap());
            for tag in [0, PLAYED, FREE, RECENT, NEXT, 122, 1] {
                let expected = index.topics.iter().find(|t| t.tag == tag).unwrap();
                let section = a.collection(tag);
                assert_eq!(section.title, expected.name);
                assert!(!section.entries.is_empty(), "{}", expected.name);
                assert!(section.entries.iter().all(|(item, epic, _)| {
                    expected.items.iter().any(|&i| {
                        let source = &index.pool[i];
                        source.epic() == *epic && source.offer.id == item.id
                    })
                }));
            }
            assert_eq!(a.collection(PERSONAL).entries.len(), index.personal.len());
            assert!(!a.collection(DEALS).entries.is_empty());
            a.command(Cmd::Tag(21978), cx);
            assert_eq!(a.studio.explore, Some(21978));
            let empty = a.collection(21978);
            assert_eq!(empty.title, "Виртуальная реальность");
            assert!(empty.entries.is_empty());
            assert_eq!(empty.pages(), 1);
            assert_eq!(a.browse(680., 480., cx).1, 480.);
            assert!(!a.in_store_search() && !a.editing);
        });
    }

    #[gpui::test]
    fn collection_pages_have_stable_scroll_extents_at_different_widths(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.motion = false;
            a.preview_storefront();
            let tag = ALL_GAMES as usize;
            a.command(Cmd::Explore(Some(tag)), cx);
            let pages = a.explore_pages(tag);
            assert!(pages >= 2);
            for width in [540., 780., 1120., 1680.] {
                for page in 0..pages {
                    a.command(Cmd::ExplorePage(page), cx);
                    assert_eq!((a.studio.explore, a.studio.explore_page), (Some(tag), page));
                    assert_eq!(a.scroll, 0.);
                    let height = a.browse(width, 420., cx).1;
                    assert!(height >= 420.);
                    a.scroll = height - 420.;
                    assert_eq!(a.browse(width, 420., cx).1, height);
                }
                a.command(Cmd::ExplorePage(pages), cx);
                assert_eq!(a.studio.explore_page, pages - 1);
            }
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn chart_title_and_arrow_open_the_same_list_and_back_restores_the_shelf(
        cx: &mut TestAppContext,
    ) {
        use gpui::{point, px, size};
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = crate::runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.motion = false;
            a.goto(P::Shop);
            a.preview_storefront();
            a
        });
        ui.simulate_resize(size(px(1200.), px(720.)));
        ui.run_until_parked();
        let y = (0..24)
            .find_map(|step| {
                let y = step as f32 * 420.;
                app.update(ui, |a, cx| {
                    a.scroll = y.min(a.limit);
                    a.target = a.scroll;
                    cx.notify();
                });
                ui.run_until_parked();
                let bounds = ui.debug_bounds("section-title-0")?;
                (bounds.origin.y > px(80.) && bounds.origin.y < px(640.))
                    .then(|| app.read_with(ui, |a, _| a.scroll))
            })
            .expect("visible bestsellers heading");
        for id in ["section-title-0", "section-more-0"] {
            for target in [id, "section-back"] {
                let b = ui.debug_bounds(target).expect("visible store button");
                ui.simulate_click(
                    point(
                        b.origin.x + b.size.width * 0.5,
                        b.origin.y + b.size.height * 0.5,
                    ),
                    Default::default(),
                );
                ui.run_until_parked();
                app.read_with(ui, |a, _| {
                    assert!(!a.in_store_search() && !a.editing);
                    if target == id {
                        assert_eq!(a.studio.explore, Some(0));
                        assert_eq!(a.scroll, 0.);
                    } else {
                        assert_eq!(a.studio.explore, None);
                        assert_eq!((a.scroll, a.target), (y, y));
                    }
                });
            }
        }
    }

    #[test]
    fn compact_prices_preserve_cents_and_thousands_separators() {
        for (price, expected) in [
            ("1 299,00 UAH", "1 299 ₴"),
            ("19,999.00 KZT", "19,999 ₸"),
            ("$1,299.00", "$1,299"),
            ("1.299,90 €", "1.299,90 €"),
            ("349,50₴", "349,50₴"),
            ("Бесплатно", "Бесплатно"),
        ] {
            assert_eq!(short_cost(price), expected);
        }
    }

    #[gpui::test]
    fn three_rankings_stay_together_and_do_not_repeat_entries(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.preview_storefront();
            let page = a.rt.shop.as_mut().unwrap();
            page.coming = page.offers.clone();
            let columns = chart_columns(a.shop_index(a.rt.shop.as_ref().unwrap()));
            let mut used = HashSet::new();
            assert!(columns
                .iter()
                .map(|(topic, _)| topic.tag)
                .eq([0, RECENT, NEXT]));
            for (_, entries) in columns {
                assert!(!entries.is_empty() && entries.len() <= 5);
                assert!(entries.into_iter().all(|i| used.insert(i)));
            }
            for width in [680., 790., 960., 1680.] {
                let height = a.store_charts(div(), width, 800., 0., cx).1;
                assert!((500.0..=940.0).contains(&height));
                a.scroll = 1400.;
                assert_eq!(a.store_charts(div(), width, 800., 0., cx).1, height);
                a.scroll = 0.;
            }
        });
    }

    #[test]
    fn discount_grid_fits_every_batch_and_breakpoint() {
        for width in 540..=2560 {
            let w = width as f32;
            for count in 1usize..=25 {
                let layout = Layout::new(w, count);
                assert!(layout.hero > 0. && layout.hero <= w);
                assert_eq!(layout.image + 120., layout.height);
                if count == 1 {
                    assert_eq!(layout.hero, w);
                    continue;
                }
                assert!(layout.x >= layout.hero + GAP);
                assert!((layout.x + layout.column - w).abs() < 0.01);
                let pages = count.div_ceil(layout.capacity());
                for p in 0..pages {
                    let rows = deal_range(p, pages, count).len() - 1;
                    assert!(rows > 0);
                    let h = layout.row_height(rows);
                    assert!(h >= 99. - 0.01);
                    assert!(
                        (rows as f32 * (h + Layout::ROW_GAP) - Layout::ROW_GAP - layout.height)
                            .abs()
                            < 0.01
                    );
                    if rows > 1 {
                        assert!(layout.column - panel_art(layout.column, h)[2] >= 167.);
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn complete_shelves_keep_page_height_while_scrolling(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.preview_storefront();
            a.studio.catalog_limit = 100;
            for (w, h) in [(620., 600.), (950., 720.), (1470., 940.)] {
                a.scroll = 0.;
                let height = a.below_spotlight(div(), w, h, 120., cx).1;
                assert!(height > 3. * h, "width {w}, page height {height}");
                for position in [0.23, 0.5, 0.75, 1.] {
                    a.scroll = position * (height - h);
                    let shifted = a.below_spotlight(div(), w, h, 120., cx).1;
                    assert!((height - shifted).abs() < 1.);
                }
            }
        });
    }

    #[gpui::test]
    fn ranks_keep_both_providers_and_skip_giveaways_and_hidden_games(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.preview_storefront();
            let page = a.rt.shop.as_mut().unwrap();
            let epic = page
                .epic_sales
                .iter()
                .position(|r| r.offer.name == "Overwatch")
                .unwrap();
            page.epic_played.insert("overwatch".into(), 0);
            let id = crate::steam_data::app_id("cs2");
            let hidden = crate::steam_data::app_id("apex");
            page.offers.iter_mut().find(|o| o.id == id).unwrap().sale = 100;
            let pool = catalog(page, None, &HashSet::from([hidden]), |_, _| false);
            let topics = ranked_topics(page, &pool);
            let free = topics.iter().find(|t| t.tag == FREE).unwrap();
            let played = topics.iter().find(|t| t.tag == PLAYED).unwrap();
            assert!(free
                .items
                .iter()
                .all(|&i| pool[i].offer.sale == 0 && pool[i].offer.cost == "Бесплатно"));
            assert!(free.items.iter().any(|&i| pool[i].epic_index == Some(epic)));
            assert!(played
                .items
                .iter()
                .any(|&i| pool[i].epic_index == Some(epic)));
            assert!(played
                .items
                .iter()
                .all(|&i| pool[i].steam_id != Some(hidden)));
            assert!(played
                .items
                .windows(2)
                .all(|pair| pool[pair[0]].played_rank(page) <= pool[pair[1]].played_rank(page)));
        });
    }

    #[gpui::test]
    fn product_uses_current_epic_edition_without_catalog_and_rejects_mismatches(
        cx: &mut TestAppContext,
    ) {
        use crate::{epic_product::Facts, product_data::Details};
        use std::sync::Arc;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.region = library::Region::default();
            a.preview_storefront();
            a.rt.shop = None;
            let i = a.index("cyberpunk");
            a.games[i].epic_slug = "cyberpunk-2077".into();
            let key = a.epic_cache_key(i);
            let current = "19,99 $";
            let data = Arc::new(Details {
                epic_price: Some(current.into()),
                epic_facts: Some(Facts {
                    prices: Facts::sample_prices(a.region),
                    ..Default::default()
                }),
                ..Default::default()
            });
            a.rt.epic_products.insert(key.clone(), data.clone());
            let q = a.product_deal(i, Store::Epic, current);
            assert_eq!((q.sale, q.previous), (67, Some("59,99 $")));
            assert_eq!(a.product_deal(i, Store::Epic, "17 $").sale, 0);
            assert_eq!(a.product_deal(i, Store::Steam, current).sale, 0);
            a.games[i].epic_slug.push_str("--ultimate");
            a.rt.epic_products.insert(a.epic_cache_key(i), data);
            assert_eq!(a.product_deal(i, Store::Epic, current).sale, 0);
            a.games[i].epic_slug = "cyberpunk-2077".into();
            a.region.restrict(true, false);
            assert_eq!(a.product_deal(i, Store::Epic, current).sale, 0);
        });
    }

    #[gpui::test]
    fn steam_base_discount_never_comes_from_a_bundle_or_a_different_package(
        cx: &mut TestAppContext,
    ) {
        use crate::product_data::Details;
        use std::sync::Arc;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.region = library::Region::default();
            a.preview_storefront();
            let i = a.index("cyberpunk");
            let id = a.stores(i).0;
            a.rt.shop = None;
            a.rt.product_data.insert(
                id,
                Arc::new(Details {
                    title: "Cyberpunk 2077".into(),
                    price: "599 ₴".into(),
                    ..Default::default()
                }),
            );
            a.sample_controller_offers(i);
            let q = a.product_deal(i, Store::Steam, "599 ₴");
            assert_eq!((q.sale, q.previous), (60, Some("1 499 ₴")));
            assert_eq!(a.product_deal(i, Store::Steam, "1 199 ₴").sale, 0);
            let data = Arc::make_mut(a.rt.product_data.get_mut(&id).unwrap());
            let mut copy = data.editions[0].clone();
            copy.package += 1000;
            data.editions.push(copy);
            assert_eq!(a.product_deal(i, Store::Steam, "599 ₴").sale, 0);
            let data = Arc::make_mut(a.rt.product_data.get_mut(&id).unwrap());
            data.editions.pop();
            data.editions[0].expires = Some(1);
            assert_eq!(a.product_deal(i, Store::Steam, "599 ₴").sale, 0);
        });
    }

    #[gpui::test]
    fn discounts_keep_exact_store_routes_and_verified_original_prices(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.preview_storefront();
            let page = a.rt.shop.as_ref().unwrap();
            let index = a.shop_index(page);
            assert_eq!(index.deals.len(), DEALS_PER_PAGE);
            for (action, epic, offer) in &index.deals {
                match *action {
                    A::Ui(Cmd::Product(studio::Product::Epic(i))) if *epic => {
                        assert_eq!(page.epic_sales[i].offer.name, offer.name);
                    }
                    A::Ui(Cmd::Product(studio::Product::Steam(id))) if !*epic => {
                        assert_eq!(offer.id, id);
                    }
                    _ => panic!("unexpected store route"),
                }
                let q = quote(a, page, offer, *epic);
                assert_eq!(q.current, offer.cost);
                assert_eq!(q.sale, offer.sale);
                assert!(q.previous.is_some());
            }
            let steam = index.deals.iter().find(|row| !row.1).unwrap().2.clone();
            let epic = index.deals.iter().find(|row| row.1).unwrap().2.clone();
            a.rt.prices
                .insert((steam.id, a.region), Some("$4.30".into()));
            let q = quote(a, a.rt.shop.as_ref().unwrap(), &steam, false);
            assert!(q.previous.is_none() && q.sale == 0);
            assert_eq!(
                current_sale(a, a.rt.shop.as_ref().unwrap(), &steam, false),
                0
            );
            a.rt.shop.as_mut().unwrap().epic_prices.clear();
            let q = quote(a, a.rt.shop.as_ref().unwrap(), &epic, true);
            assert!(q.previous.is_none() && q.sale == 0);
            assert_eq!(current_sale(a, a.rt.shop.as_ref().unwrap(), &epic, true), 0);

            let mut upcoming = steam;
            upcoming.cost = "Скоро".into();
            upcoming.sale = 0;
            a.rt.prices.clear();
            let page = a.rt.shop.as_ref().unwrap();
            assert_eq!(quote(a, page, &upcoming, false).current, "Скоро");
            upcoming.cost = "Бесплатно".into();
            // A plain label is not a live free-license offer.
            assert_ne!(quote(a, page, &upcoming, false).current, "Бесплатно");
        });
    }

    #[gpui::test]
    fn desktop_and_controller_prices_follow_only_the_live_epic_edition(cx: &mut TestAppContext) {
        use crate::{couch::Listing, product_data::Details};
        use std::sync::Arc;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.preview_storefront();
            a.games.clear();
            let page = a.rt.shop.as_mut().unwrap();
            let n = page
                .epic_sales
                .iter()
                .position(|r| (1..100).contains(&r.offer.sale))
                .unwrap();
            let offer = page.epic_sales[n].offer.clone();
            let slug = "orbit--gold";
            page.epic_sales[n].slug = format!("{slug}/home");
            let title = model::normalize(&offer.name);
            page.epic_prices.get_mut(&title).unwrap().slug = slug.into();
            let product = studio::Product::Epic(n);
            let listing = Listing::from_shop(offer.clone(), product, page).unwrap();
            let i = a.resolve_product(product).unwrap();
            let key = a.epic_cache_key(i);
            let check = |a: &Launcher, expected: Option<&str>, cut: u32| {
                let page = a.rt.shop.as_ref().unwrap();
                let q = quote(a, page, &offer, true);
                assert_eq!(q.current, expected.unwrap_or("Уточнить"));
                assert_eq!(q.sale, cut);
                assert_eq!(q.previous.is_some(), cut > 0);
                assert_eq!(a.shop_epic_price(&offer.name, slug), expected);
                assert_eq!(a.epic_price(&offer.name), expected);
                assert_eq!(a.game_epic_price(i), expected);
                assert_eq!(listing.epic_quote(a), expected.map(|price| (price, cut)));
                assert_eq!(listing.sale(a), cut);
            };
            let price = |value: &str| Details {
                epic_price: Some(value.into()),
                ..Default::default()
            };
            a.rt.epic_products
                .insert("slug:orbit".into(), Arc::new(price("1 USD")));
            check(a, Some(&offer.cost), offer.sale);
            a.rt.epic_products
                .insert(key.clone(), Arc::new(price("17 USD")));
            check(a, Some("17 USD"), 0);
            a.rt.epic_products.insert(
                key.clone(),
                Arc::new(Details {
                    epic_expires: Some(1),
                    ..price("17 USD")
                }),
            );
            check(a, None, 0);
            a.rt.epic_products.insert(
                key.clone(),
                Arc::new(Details {
                    epic_quote_rejected: true,
                    ..Default::default()
                }),
            );
            check(a, None, 0);
            a.rt.epic_products.insert(key, Arc::new(Details::default()));
            check(a, Some(&offer.cost), offer.sale);

            let page = a.rt.shop.as_mut().unwrap();
            page.epic_prices.clear();
            let next = (n + 1) % page.epic_sales.len();
            page.epic_sales.swap(n, next);
            assert_eq!(
                listing.epic_quote(a),
                Some((offer.cost.as_str(), offer.sale))
            );
            a.region = library::Region::for_store(Store::Steam);
            assert_eq!(listing.epic_quote(a), None);
            assert_eq!(listing.sale(a), 0);
            assert_eq!(a.shop_epic_price(&offer.name, slug), None);
            assert_eq!(a.game_epic_price(i), None);
        });
    }

    #[gpui::test]
    fn giveaway_badges_require_live_terms_even_before_the_next_timer_tick(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.preview_storefront();
            let mut item = a.rt.shop.as_ref().unwrap().offers[0].clone();
            item.sale = 100;
            item.cost = "Бесплатно".into();
            a.rt.shop
                .as_mut()
                .unwrap()
                .steam_original
                .insert(item.id, "699 ₴".into());
            let at = library::now();
            for (end, expected) in [(at + 3600, 100), (at - 1, 0)] {
                a.rt.shop.as_mut().unwrap().gift_terms.insert(
                    item.id,
                    crate::free_license::Offer::Giveaway {
                        package: 2,
                        ends: end,
                    },
                );
                assert_eq!(
                    current_sale(a, a.rt.shop.as_ref().unwrap(), &item, false),
                    expected
                );
                let value = quote(a, a.rt.shop.as_ref().unwrap(), &item, false);
                assert_eq!(value.previous, (expected == 100).then_some("699 ₴"));
                assert_eq!(value.current == "Бесплатно", expected == 100);
            }
        });
    }

    #[gpui::test]
    fn localized_cards_share_a_shelf_slot_without_changing_their_store(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.preview_storefront();
            let page = a.rt.shop.as_mut().unwrap();
            page.epic_sales[0].slug = "cyberpunk-2077/home".into();
            let pool = catalog(page, None, &HashSet::new(), |_, _| false);
            let first = pool
                .iter()
                .find(|r| r.offer.name == "Cyberpunk 2077")
                .unwrap();
            let alias = pool.iter().find(|r| r.epic_index == Some(0)).unwrap();
            let mut shown = Unique::default();
            assert!(shown.insert(page, first));
            assert!(!shown.insert(page, alias));
            assert!(alias.epic() && !first.epic());
            assert!(Unique::default().insert(page, alias));
        });
    }
}
