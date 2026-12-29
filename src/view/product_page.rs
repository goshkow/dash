//! Store pages and library pages share the game, ownership and download queue.
//! A purchase or installation can change while the gallery remains open.
use super::*;
use crate::{
    product_data::{picture_key, Details, Media},
    video::Control,
};
use gpui::StyledImage;
use motion::smooth;
mod addons;
mod checkout;
mod editorial;
mod languages;
mod ratings;
mod related;
mod relevance;
mod skeleton;
mod specs;
pub(crate) use skeleton::skeleton as loading_tile;
use skeleton::{media_tile, skeleton};

// A refreshed catalog may have assigned the same giveaway index to another
// product. Revalidate the actual offer and account when the button is pressed.
#[derive(PartialEq, Eq)]
struct EpicClaim {
    profile: u64,
    session: u64,
    region: library::Region,
    steam: u32,
    deadline: u64,
    url: String,
    items: Vec<String>,
}

fn price_card(store: Store, data: &Details, w: f32) -> (Div, f32) {
    let count = data.discounts.len().min(4);
    let height = 65. + count as f32 * 32.;
    let mut card = panel(0., 0., w, height, CORNER)
        .child(glyph(20., 30., store.icon(), 19., SOFT))
        .child(label(
            50.,
            30.,
            w * 0.42 - 30.,
            store.label(),
            17.,
            BOLD,
            WHITE,
        ));
    if let Some(low) = &data.historical_low {
        card = card.child(
            label(
                w * 0.42,
                30.,
                w * 0.58 - 20.,
                format!("Минимум   {low}"),
                15.5,
                MED,
                GREEN,
            )
            .text_align(TextAlign::Right),
        );
    }
    let track = (w - 289.).max(0.);
    for (n, price) in data.discounts.iter().take(count).enumerate() {
        let cy = 64. + 32. * n as f32;
        let tone = if price.low {
            GREEN
        } else if n == 0 {
            WHITE
        } else {
            SOFT
        };
        card = card
            .child(label(20., cy, 94., price.date.clone(), 14., REG, SOFT))
            .child(
                label(w - 164., cy, 144., price.label.clone(), 15., MED, tone)
                    .text_align(TextAlign::Right),
            );
        if track >= 50. {
            let mut row = rect(111., cy - 3., track, 6.)
                .rounded(px(3.))
                .bg(rgba(0xffffff12));
            if price.ratio > 0. {
                row = row.child(
                    rect(0., 0., (price.ratio * track).clamp(2., track), 6.)
                        .rounded(px(3.))
                        .bg(rgb(if price.low { GREEN } else { 0x858790 })),
                );
            }
            card = card.child(row);
        }
    }
    (card, height)
}

/// Carry overflow into the lower sections and align the reader action with its visible row.
#[derive(Default)]
struct SummaryRest<'a> {
    tags: Vec<&'a str>,
    about: Option<&'a str>,
    review_target: Option<[f32; 4]>,
}

/// Borrow the already resolved edition. Never copy prices, ownership, reviews
/// or player counts between stores when filling missing descriptive fields.
#[derive(Clone, Copy)]
pub(crate) struct ProductSources<'a> {
    pub(super) main: &'a Details,
    epic: Option<&'a Details>,
}

impl<'a> From<&'a Details> for ProductSources<'a> {
    fn from(main: &'a Details) -> Self {
        Self { main, epic: None }
    }
}

impl<'a> ProductSources<'a> {
    pub(crate) fn field(self, value: fn(&Details) -> &str) -> &'a str {
        let primary = value(self.main).trim();
        if primary.is_empty() {
            self.epic.map(value).unwrap_or("").trim()
        } else {
            primary
        }
    }

    fn source(self, populated: fn(&Details) -> bool) -> &'a Details {
        if populated(self.main) {
            self.main
        } else {
            self.epic.unwrap_or(self.main)
        }
    }

    fn description(self) -> &'a Details {
        self.source(|d| !d.paragraphs.is_empty() || !d.description.trim().is_empty())
    }

    pub(crate) fn tags(self) -> &'a [String] {
        let data = self.source(|d| !d.tags.is_empty() || !d.genres.is_empty());
        if data.tags.is_empty() {
            &data.genres
        } else {
            &data.tags
        }
    }

    fn languages(self) -> &'a Details {
        self.source(|d| {
            !d.language_matrix.is_empty() || !d.languages.is_empty() || !d.audio.is_empty()
        })
    }

    pub(crate) fn media(self) -> &'a [Media] {
        &self.source(|d| !d.media.is_empty()).media
    }

    fn specifications(self) -> (&'a Details, Store) {
        // A Windows build can have different requirements in different stores.
        // Keep both configurations from one supplier, even for one-sided data.
        let data =
            self.source(|d| !d.minimum.trim().is_empty() || !d.recommended.trim().is_empty());
        let epic = self.epic.is_some_and(|e| std::ptr::eq(e, data));
        (data, if epic { Store::Epic } else { Store::Steam })
    }
}

fn remaining_description<'a>(
    data: &'a Details,
    summary: &'a str,
    clipped: bool,
) -> Option<&'a str> {
    let text = if data.description.trim().is_empty() {
        summary
    } else {
        &data.description
    };
    let displayed = match data.paragraphs.as_slice() {
        [] => text,
        [crate::article_data::Paragraph::Text(body)] => body,
        _ => return Some(text),
    };
    (clipped || !summary.split_whitespace().eq(displayed.split_whitespace())).then_some(text)
}

impl Launcher {
    pub(crate) fn product_sources(&self, i: usize) -> Option<ProductSources<'_>> {
        let main = self.product_details(i)?;
        let epic = (self.stores(i).1 && self.region.includes(Store::Epic))
            .then(|| {
                self.rt
                    .epic_products
                    .get(&self.epic_cache_key(i))
                    .map(AsRef::as_ref)
            })
            .flatten();
        Some(ProductSources { main, epic })
    }

    // Click dispatch, playback and rendering must resolve the same gallery.
    pub(crate) fn desktop_product_media(&self, i: usize) -> &[Media] {
        self.product_sources(i).map_or(&[], ProductSources::media)
    }

    fn store_summary<'a>(
        &self,
        sources: impl Into<ProductSources<'a>>,
        summary: &'a str,
        w: f32,
        gallery_height: Option<f32>,
        cx: &mut Cx,
    ) -> (Div, f32, SummaryRest<'a>) {
        let sources = sources.into();
        let data = sources.main;
        let compact = w < 360.;
        let pad = if compact { 16. } else { 20. };
        let body = w - 2. * pad;
        let mut section = rect(0., 0., w, 0.);
        let mut intro = rect(0., 0., w, 0.)
            .bg(rgb(PANEL))
            .rounded(px(CORNER))
            .overflow_hidden();
        let tags = sources.tags();
        let mut unique = Vec::new();
        for tag in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
            if !unique.contains(&tag) {
                unique.push(tag);
                if unique.len() == 15 {
                    break;
                }
            }
        }
        let (stats, stats_h, mut review_target) = ratings::overview(data, w, cx);
        let stats_space = if stats_h > 0. { stats_h + 14. } else { 0. };
        let has_summary = !summary.trim().is_empty();
        let has_body = !unique.is_empty() || has_summary;
        let mut clipped = false;
        let mut y = 0.;
        if let Some(height) = gallery_height {
            let hh = (w * 215. / 460.).round();
            // The product image is optional. Leave enough room for at least
            // two lines next to galleries without a thumbnail strip.
            let minimum = if has_summary { pad * 2. - 2. + 46. } else { 0. };
            // Some listings use the store header as the gallery poster. Keep
            // the layout stable when advancing to the next trailer or shot.
            let header = sources.field(|d| &d.header);
            let media = sources.media();
            let repeats_poster = media.is_empty()
                || media
                    .iter()
                    .any(|m| m.thumbnail == header || m.url == header);
            if !header.is_empty() && !repeats_poster && hh + minimum + stats_space <= height {
                intro = intro.child(skeleton::asset_tile(
                    picture_key(header),
                    Feature,
                    w,
                    hh,
                    if has_body {
                        skeleton::top_corners(CORNER)
                    } else {
                        Corners::all(px(CORNER))
                    },
                    self.motion,
                    false,
                ));
                y = hh;
            }
        }
        // Move whole tag rows to the details section before sacrificing
        // synopsis lines or pushing the purchase row below a short gallery.
        let rows = gallery_height.map_or(2, |height| {
            let text_h = if has_summary { pad - 2. + 69. } else { 0. };
            let room = height - y - pad - text_h - stats_space;
            if room < 43. {
                0
            } else if compact || room < 79. {
                1
            } else {
                2
            }
        });
        let (rack, rack_h) = if !unique.is_empty() && rows > 0 {
            let mut rack = rect(pad, 0., body, 0.);
            let mut occupied = 0.;
            let mut line = 0;
            let mut shown = 0;
            for &tag in unique.iter().take(5) {
                let width = chip_width(tag, body, cx);
                if occupied > 0. && occupied + width > body {
                    if line + 1 == rows {
                        break;
                    }
                    occupied = 0.;
                    line += 1;
                }
                rack = rack.child(
                    rect(occupied, line as f32 * 36., width, 29.)
                        .rounded(px(9.))
                        .bg(rgba(0xffffff12))
                        .child(label(
                            9.,
                            14.5,
                            width - 18.,
                            tag.to_owned(),
                            14.,
                            MED,
                            BRIGHT,
                        )),
                );
                shown += 1;
                occupied += width + 7.;
            }
            unique.drain(..shown);
            let height = line as f32 * 36. + 29.;
            (rack.h(px(height)), height + 14.)
        } else {
            (div(), 0.)
        };
        if has_summary {
            y += pad - 2.;
            // Keep the side column close to the height of the actual gallery,
            // including the thumbnail strip only when it is on screen.
            let limit = gallery_height.map_or(9, |height| {
                let room = height - y - pad - rack_h - stats_space;
                (room / 23.).floor().clamp(2., 6.) as usize
            });
            let (summary, n, shortened) = summary_lines(summary, body, limit, cx);
            clipped = shortened;
            intro = intro.child(
                paragraph(&summary, body, 16., 23., n, BRIGHT)
                    .left(px(pad))
                    .top(px(y)),
            );
            y += n as f32 * 23.;
        }
        if rack_h > 0. {
            intro = intro.child(rack.top(px(y + 14.)));
            y += rack_h;
        }
        if has_summary || rack_h > 0. {
            y += pad;
        }
        if y > 0. {
            section = section.child(intro.h(px(y)));
        }

        if stats_h > 0. {
            if y > 0. {
                y += 14.;
            }
            if let Some(target) = &mut review_target {
                target[1] += y;
            }
            section = section.child(stats.top(px(y)));
            y += stats_h;
        }
        let rest = SummaryRest {
            tags: unique,
            review_target,
            about: remaining_description(sources.description(), summary, clipped),
        };
        (section.h(px(y)), y, rest)
    }

    fn product_facts(
        &self,
        steam: u32,
        sources: ProductSources<'_>,
        w: f32,
        cx: &Cx,
    ) -> (Div, f32) {
        let info = self.rt.info.get(&steam);
        let developer = sources.field(|d| &d.developer);
        let developer = if developer.is_empty() {
            info.map_or("", |s| s.studio.as_str())
        } else {
            developer
        };
        let release = sources.field(|d| &d.release);
        let release = if release.is_empty() {
            info.map_or("", |s| s.released.as_str())
        } else {
            release
        };
        let publisher = sources.field(|d| &d.publisher);
        let same = !developer.is_empty() && developer == publisher;
        let facts = [
            ("Дата выхода", release),
            (
                if same {
                    "Разработчик и издатель"
                } else {
                    "Разработчик"
                },
                developer,
            ),
            ("Издатель", if same { "" } else { publisher }),
            ("Геймпад", sources.main.controller.as_deref().unwrap_or("")),
        ];
        let visible = facts
            .into_iter()
            .filter(|(_, s)| !s.trim().is_empty())
            .collect::<Vec<_>>();
        if visible.is_empty() {
            return (div(), 0.);
        }
        let mut cols = visible.len().min((w / 232.).floor() as usize).max(1);
        if cols == 3 && visible.len() == 4 {
            cols = 2;
        }
        let mut card = panel(0., 0., w, 0., CORNER);
        let mut y = 0.;
        for row in visible.chunks(cols) {
            let col = (w - 2.) / row.len() as f32;
            let body = col - 40.;
            let row_h = row
                .iter()
                .map(|(_, v)| lines(v, body, 16., MED, cx))
                .max()
                .unwrap_or(1);
            let h = 61. + row_h as f32 * 22.;
            if y > 0. {
                card = card.child(rect(20., y, w - 40., 1.).bg(rgb(EDGE)));
            }
            for (n, (heading, value)) in row.iter().enumerate() {
                let x = n as f32 * col;
                if n != 0 {
                    card = card.child(rect(x, y + 18., 1., h - 36.).bg(rgb(EDGE)));
                }
                card = card
                    .child(label(x + 20., y + 25., body, *heading, 14., REG, SOFT))
                    .child(
                        paragraph(value, body, 16., 22., row_h, WHITE)
                            .font_weight(MED)
                            .left(px(x + 20.))
                            .top(px(y + 42.)),
                    );
            }
            y += h;
        }
        (card.h(px(y)), y)
    }

    fn epic_options(
        &self,
        i: usize,
        facts: &crate::epic_product::Facts,
        w: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let platforms = facts.platforms.join(", ");
        let fields = [
            ("Платформы", platforms.as_str()),
            ("Нужен аккаунт", facts.account.as_deref().unwrap_or("")),
            ("Возраст", facts.age.as_deref().unwrap_or("")),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .collect::<Vec<_>>();
        let editions = facts
            .editions
            .iter()
            .filter(|e| !self.blocked(0, &e.title))
            .collect::<Vec<_>>();
        if fields.is_empty() && editions.len() < 2 {
            return (div(), 0.);
        }
        let mut d = rect(0., 0., w, 0.)
            .child(glyph(0., 14., "epic", 23., WHITE))
            .child(label(34., 14., w - 34., "Epic Games", 22., BOLD, WHITE));
        let mut y = 44.;
        if !fields.is_empty() {
            let cols = fields.len().min(if w >= 812. {
                3
            } else if w >= 570. {
                2
            } else {
                1
            });
            let mut info = panel(0., y, w, 1., CORNER);
            let mut top = 0.;
            for group in fields.chunks(cols) {
                let width = w / group.len() as f32;
                if top > 0. {
                    info = info.child(rect(20., top, w - 40., 1.).bg(rgb(EDGE)));
                }
                let mut h = 76f32;
                for (n, (name, value)) in group.iter().enumerate() {
                    let x = width * n as f32;
                    let count = lines(value, width - 40., 16., REG, cx).max(1);
                    info = info
                        .child(label(
                            x + 20.,
                            23. + top,
                            width - 40.,
                            *name,
                            14.,
                            REG,
                            MUTED,
                        ))
                        .child(
                            paragraph(value, width - 40., 16., 22., count, WHITE)
                                .left(px(x + 20.))
                                .top(px(top + 37.)),
                        );
                    if n > 0 {
                        info = info.child(rect(x, 18. + top, 1., 40.).bg(rgba(0xffffff15)));
                    }
                    h = h.max(54. + 22. * count as f32);
                }
                top += h;
            }
            d = d.child(info.h(px(top)));
            y += top + 12.;
        }
        if editions.len() >= 2 {
            let cols = if w >= 790. { 2 } else { 1 };
            for (row, group) in editions.chunks(cols).enumerate() {
                let cw = (w + 12.) / group.len() as f32 - 12.;
                let mut cards = Vec::new();
                let mut height = 80f32;
                for (col, e) in group.iter().enumerate() {
                    let title_lines = lines(&e.title, cw - 80., 17., BOLD, cx).max(1);
                    let body = summary_lines(&e.description, cw - 40., 3, cx);
                    let by = 49. + 23. * title_lines as f32;
                    height = height.max(
                        by + if body.1 == 0 {
                            14.
                        } else {
                            22. * body.1 as f32 + 20.
                        },
                    );
                    let mut tile = panel(col as f32 * (cw + 12.), y, cw, 1., CORNER)
                        .child(label(
                            20.,
                            22.,
                            cw - 80.,
                            if e.current {
                                "Открыто сейчас"
                            } else {
                                "Другое издание"
                            },
                            14.,
                            REG,
                            MUTED,
                        ))
                        .child(
                            paragraph(&e.title, cw - 80., 17., 23., title_lines, WHITE)
                                .font_weight(BOLD)
                                .top(px(36.))
                                .left(px(20.)),
                        );
                    if body.1 > 0 {
                        tile = tile.child(
                            paragraph(&body.0, cw - 40., 16., 22., body.1, SOFT)
                                .top(px(by))
                                .left(px(20.)),
                        );
                    }
                    cards.push((tile, e));
                }
                let priced = cards
                    .iter()
                    .any(|(_, e)| facts.edition_price(self, e).is_some());
                let footer = height;
                if priced {
                    height += 54.;
                }
                for (col, (mut tile, e)) in cards.into_iter().enumerate() {
                    if priced {
                        tile = tile.child(rect(20., footer, cw - 40., 1.).bg(rgba(0xffffff15)));
                        if let Some(price) = facts.edition_price(self, e) {
                            let mid = footer + 27.;
                            let mut x = 20.;
                            if price.discount > 0 {
                                tile = tile.child(
                                    rect(x, mid - 14., 62., 28.)
                                        .rounded(px(8.))
                                        .bg(rgba(0xa6eb7130))
                                        .child(
                                            label(
                                                0.,
                                                14.,
                                                62.,
                                                format!("-{}%", price.discount),
                                                15.,
                                                BOLD,
                                                GREEN,
                                            )
                                            .text_align(TextAlign::Center),
                                        ),
                                );
                                x += 74.;
                            }
                            let available = cw - x - 20.;
                            let current = if price.original.is_some() && available >= 228. {
                                available * 0.52
                            } else {
                                available
                            };
                            if let Some(old) =
                                price.original.as_ref().filter(|_| current < available)
                            {
                                tile = tile.child(
                                    label(
                                        x,
                                        mid,
                                        available - current - 8.,
                                        old.clone(),
                                        15.,
                                        REG,
                                        MUTED,
                                    )
                                    .line_through(),
                                );
                            }
                            tile = tile.child(
                                label(
                                    cw - 20. - current,
                                    mid,
                                    current,
                                    price.label.clone(),
                                    18.,
                                    BOLD,
                                    WHITE,
                                )
                                .text_align(TextAlign::Right),
                            );
                        } else {
                            tile = tile.child(label(
                                20.,
                                footer + 27.,
                                cw - 40.,
                                "Цена недоступна",
                                14.,
                                REG,
                                MUTED,
                            ));
                        }
                    }
                    let tile = tile.h(px(height));
                    if e.current {
                        d = d.child(tile.border_color(rgba(0xffffff55)).child(glyph(
                            cw - 38.,
                            29.,
                            "check",
                            18.,
                            WHITE,
                        )));
                    } else {
                        let action = studio::Product::Edition(i, self.edition_key(i, &e.slug));
                        d = d.child(
                            click(
                                format!("edition-{row}-{col}"),
                                tile.child(glyph(cw - 37., 29., "right", 17., SOFT)),
                                A::Ui(Cmd::Product(action)),
                                cx,
                            )
                            .hover(|s| s.bg(rgb(HOVER))),
                        );
                    }
                }
                y += height + 12.;
            }
        }
        (d.h(px(y)), y + 16.)
    }

    fn product_sections(
        &self,
        i: usize,
        sources: ProductSources<'_>,
        rest: SummaryRest<'_>,
        w: f32,
        show_facts: bool,
        (scroll, h): (f32, f32),
        cx: &mut Cx,
    ) -> (Div, f32, Option<f32>) {
        let steam = self.stores(i).0;
        let data = sources.main;
        let mut d = rect(0., 0., w, 0.);
        let mut y = 0.;
        let steam_prices = self
            .rt
            .product_data
            .get(&steam)
            .filter(|_| steam != 0)
            .map(AsRef::as_ref);
        let epic_prices = sources.epic;
        let prices = [(Store::Steam, steam_prices), (Store::Epic, epic_prices)];
        let mut visible = prices
            .iter()
            .filter_map(|(store, data)| {
                let item = (*data)?;
                (item.discounts.len() >= 2 && item.historical_low.is_some())
                    .then_some((*store, item))
            })
            .peekable();
        if visible.peek().is_some() {
            d = d
                .child(label(
                    0.,
                    y + 14.,
                    w - 210.,
                    "История цен",
                    22.,
                    BOLD,
                    WHITE,
                ))
                .child(
                    label(w - 208., y + 16., 208., "По данным DASH", 14., REG, MUTED)
                        .text_align(TextAlign::Right),
                );
            y += 46.;
            let split = w >= 916. && visible.clone().count() == 2;
            let col = if split { (w - GAP) * 0.5 } else { w };
            let mut bottom = y;
            for (n, (store, prices)) in visible.enumerate() {
                let (card, height) = price_card(store, prices, col);
                let x = if split { n as f32 * (col + GAP) } else { 0. };
                d = d.child(card.left(px(x)).top(px(y)));
                bottom = bottom.max(y + height + GAP);
                if !split {
                    y = bottom;
                }
            }
            y = bottom;
        }
        let epic_facts = epic_prices
            .filter(|_| self.region.includes(Store::Epic))
            .and_then(|d| d.epic_facts.as_ref());
        let steam_offers = steam > 0 && self.region.includes(Store::Steam);
        // A short synopsis may be completely covered by the overview. Don't
        // leave a vacant main column alongside the facts in that case.
        let has_main = rest.about.is_some()
            || !data.editorial.0.is_empty()
            || !data.notices.is_empty()
            || (steam_offers && (!data.dlc.is_empty() || !data.editions.is_empty()))
            || epic_facts.is_some()
            || self
                .rt
                .news
                .get(&steam)
                .is_some_and(|items| !items.is_empty())
            || self.product_loading(i);
        let side = if w >= 910. && has_main {
            (w * 0.306).clamp(298., 476.)
        } else {
            w
        };
        let (interest, ih, examples) = if self.product_loading(i) {
            (div(), 0., vec![])
        } else {
            self.relevance_panel(i, data, side, cx)
        };
        let (facts, fh) = if show_facts {
            self.product_facts(steam, sources, side, cx)
        } else {
            (div(), 0.)
        };
        let (features, gh) = self.feature_panel(data, &rest.tags, side, cx);
        let languages = sources.languages();
        let from_epic = sources.epic.is_some_and(|e| std::ptr::eq(e, languages));
        let (language, lh) = self.language_table(languages, from_epic, side, cx);
        let mut rail = rect(0., 0., side, 0.);
        let mut ry = 0.;
        for (box_, height) in [(interest, ih), (facts, fh), (features, gh), (language, lh)] {
            if height > 0. {
                rail = rail.child(box_.top(px(ry)));
                ry += height + 16.;
            }
        }
        let split = side < w && ry > 0.;
        let full = w;
        let rail_y = y;
        let w = if split { full - side - GAP } else { w };
        if split {
            d = d.child(rail.left(px(w + GAP)).top(px(y)).h(px(ry)));
        } else if ry > 0. {
            d = d.child(rail.top(px(y)).h(px(ry)));
            y += ry + 6.;
        }
        if self.product_loading(i) {
            let placeholder = skeleton(w, 90., CORNER, self.motion);
            d = d.child(placeholder.top(px(y)));
            y += 112.;
        }
        let (editions, eh) = self.edition_list(i, data, w, cx);
        if eh > 0. {
            d = d.child(editions.top(px(y)));
            y += eh;
        }
        if let Some(facts) = epic_facts {
            let (options, height) = self.epic_options(i, facts, w, cx);
            d = d.child(options.top(px(y)));
            y += height;
            let (addons, height) = self.epic_addons(i, facts, w, cx);
            if height > 0. {
                d = d.child(addons.top(px(y)));
                y += height;
            }
        }
        if steam_offers && !data.dlc.is_empty() {
            d = d.child(
                click(
                    "store-extras",
                    panel(0., y, w, 65., CORNER)
                        .child(glyph(20., 32., "steam", 19., SOFT))
                        .child(label(
                            51.,
                            32.,
                            w - 144.,
                            "Дополнительный контент",
                            17.,
                            MED,
                            WHITE,
                        ))
                        .child(
                            label(
                                w - 104.,
                                32.,
                                52.,
                                data.dlc.len().to_string(),
                                16.,
                                MED,
                                SOFT,
                            )
                            .text_align(TextAlign::Right),
                        )
                        .child(glyph(w - 34., 32., "right", 16., SOFT)),
                    A::Extras(crate::extras::Action::Open(steam)),
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
            y += 65. + GAP;
        }
        for (n, (title, text)) in data.notices.iter().enumerate() {
            let width = w - 72.;
            let count = lines(text, width, 15., REG, cx);
            let height = 65. + count as f32 * 22.;
            d = d.child(
                panel(0., y, w, height, CORNER)
                    .child(glyph(
                        20.,
                        27.,
                        if n == 0 { "info" } else { "steam" },
                        18.,
                        SOFT,
                    ))
                    .child(label(51., 27., width, *title, 16., MED, WHITE))
                    .child(
                        paragraph(text, width, 15., 22., count, SOFT)
                            .left(px(51.))
                            .top(px(45.)),
                    ),
            );
            y += height + GAP;
        }
        let (stories, nh) = self.product_stories(steam, w, (scroll - y, h), cx);
        if nh > 0. {
            d = d.child(stories.top(px(y)));
            y += nh;
        }
        let (mut desc, mut dh) = self.editorial_section(i, data, w, (scroll - y, h), cx);
        if let Some(about) = rest.about.filter(|_| dh == 0.) {
            (desc, dh) = product_description(
                sources.description(),
                about,
                w,
                (scroll - y, h),
                &mut self.rt.product_layout.borrow_mut(),
                cx,
            );
        }
        if dh > 0. {
            d = d.child(desc.top(px(y)));
            y += dh + 28.;
        }
        let w = full;
        if split {
            y = y.max(rail_y + ry + 12.);
        }
        let (requirements, provider) = sources.specifications();
        let (specs, sh) = specs::requirements(requirements, provider, w, &self.studio, cx);
        if sh > 0. {
            d = d.child(specs.top(px(y)));
            y += sh;
        }
        let (related, rh) = self.related_section(i, data, &examples, w, (scroll - y, h), cx);
        if rh > 0. {
            d = d.child(related.top(px(y)));
            y += rh;
        }
        let (reviews, review_height) = self.player_reviews(i, data, w, cx);
        let reviews_y = (review_height > 0.).then_some(y);
        if reviews_y.is_some() {
            d = d.child(reviews.top(px(y)));
            y += review_height;
        }
        (d.h(px(y)), y, reviews_y)
    }

    pub(super) fn product_page(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let g = &self.games[i];
        let (steam, epic) = self.stores(i);
        let empty = Details::default();
        let sources = self.product_sources(i).unwrap_or_else(|| (&empty).into());
        let data = sources.main;
        let info = self.rt.info.get(&steam);
        let title = sources.field(|d| &d.title);
        let title = if title.is_empty() {
            g.title.as_str()
        } else {
            title
        };
        let summary = sources.field(|d| &d.summary);
        let summary = if summary.is_empty() {
            info.map(|v| v.description.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    self.rt
                        .shop
                        .as_ref()?
                        .listings()
                        .find(|o| {
                            if steam != 0 {
                                o.id == steam
                            } else {
                                o.epic && o.name.eq_ignore_ascii_case(&g.title)
                            }
                        })
                        .map(|o| o.intro.as_str())
                })
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| sources.description().description.as_str())
        } else {
            summary
        };
        // Bound text and media width on ultrawide displays. The banner and
        // fullscreen viewer still extend all the way to the window edges.
        let gutter = (store_padding(w + 2. * self.studio.pad) - self.studio.pad).max(0.);
        let w = w - gutter * 2.;
        let gallery = Gallery::new(w);
        let top = self.studio.inset[1];
        let pad = self.studio.pad + gutter;
        let full = w + 2. * pad;
        let hh = motion::banner_height(full, h);
        let mut d = rect(gutter, 0., w, h);
        if self.scroll < hh {
            if !self.studio.flight.is_some_and(|f| f.game == i) {
                d = d.child(
                    self.game_scene(
                        g,
                        full,
                        hh + top,
                        smooth(self.scroll / (hh * 0.93)) * 0.94,
                        1.,
                        self.scroll,
                    )
                    .top(px(-top))
                    .left(px(-pad)),
                );
            }
            d = d.child(
                fade(full, hh + top, 180., 0x121417b0, 0x18181800, 1.)
                    .top(px(-top))
                    .left(px(-pad)),
            );
        }
        let start = if top > 0. { 20. } else { 36. };
        d = d.child(
            click(
                "back",
                rect(0., start, 104., 37.)
                    .rounded_full()
                    .bg(rgba(0x101010bd))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .child(icon("back", 17., WHITE))
                    .child(font("Назад", 14., MED, WHITE)),
                A::Back,
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
        );
        let short = w < 520.;
        let controls = if steam > 0 {
            let width = if short { 40. } else { 158. };
            d = d.child(btn(
                "page-community",
                w - width,
                start,
                width,
                37.,
                if short { "" } else { "Сообщество" },
                "people",
                A::Ui(Cmd::Community(i)),
                cx,
            ));
            width
        } else if epic {
            let width = if short { 40. } else { 156. };
            d = d.child(btn(
                "page-epic",
                w - width,
                start,
                width,
                37.,
                if short { "" } else { "Epic Games" },
                "external",
                A::Ui(Cmd::External(Route::Epic(i))),
                cx,
            ));
            width
        } else {
            0.
        };
        let controls = if !g.owned && (steam > 0 || epic) {
            let (buttons, used) = self.product_wish_buttons(i, w - controls, start, cx);
            d = d.child(buttons);
            controls + used
        } else {
            controls
        };
        let controls = if w > controls + 203. {
            d = d.child(btn(
                "hide-product",
                w - controls - 48.,
                start,
                39.,
                37.,
                "",
                "eye-off",
                A::Ui(Cmd::Game(i, GameAction::Hide)),
                cx,
            ));
            controls + 48.
        } else {
            controls
        };
        let crumb = sources
            .source(|d| !d.genres.is_empty())
            .genres
            .first()
            .map_or_else(
                || "Магазин".into(),
                |genre| format!("Магазин   /   {genre}"),
            );
        let trail = w - controls - 141.;
        if trail >= 70. {
            d = d.child(label(
                122.,
                start + 18.,
                trail,
                if trail < 156. {
                    "Магазин".into()
                } else {
                    crumb
                },
                14.,
                MED,
                SOFT,
            ));
        }
        let title_y = start + 54.;
        let title_size = (w * 0.026).clamp(23., 33.);
        let line_h = (title_size * 1.28).ceil();
        let edge = line_h - 3.;
        let title_x = edge + 13.;
        let title_lines = lines(title, w - title_x, title_size, BOLD, cx).clamp(1, 2);
        d = d
            .child(
                rect(0., title_y + 2., edge, edge)
                    .rounded(px(7.))
                    .bg(rgb(PANEL))
                    .child(picture(g.key, art::Kind::AppIcon(steam), edge, edge, 7.)),
            )
            .child(
                paragraph(title, w - title_x, title_size, line_h, title_lines, WHITE)
                    .font_weight(BOLD)
                    .left(px(title_x))
                    .top(px(title_y)),
            );
        let top_y = title_y + line_h * title_lines as f32 + 18.;
        let loading = self.product_loading(i);
        let media = sources.media();
        let index = self.studio.media_index.min(media.len().saturating_sub(1));
        let large = !media.is_empty()
            && (self.studio.media_zoom
                || (self.rt.video.matches(i, index) && self.rt.video.fullscreen));
        let mut gallery_end = top_y + gallery.height;
        if !large && self.scroll < gallery_end {
            d = d.child(
                self.gallery_surface(i, sources, index, gallery.width, gallery.height, false, cx)
                    .top(px(top_y)),
            );
        }
        if loading {
            let step = gallery.thumb + 8.;
            for n in 0..gallery.columns {
                d = d.child(
                    skeleton(gallery.thumb, gallery.strip(), 9., self.motion)
                        .left(px(41. + n as f32 * step))
                        .top(px(gallery_end + 12.)),
                );
            }
            gallery_end += gallery.strip() + 12.;
        } else if media.len() > 1 {
            if !large && self.scroll < gallery_end + gallery.strip() + 12. {
                d = d.child(
                    self.media_strip(i, gallery, media, index, cx)
                        .top(px(gallery_end + 12.)),
                );
            }
            gallery_end += gallery.strip() + 12.;
        }
        let stacked = gallery.side == 0.;
        let side_w = if stacked { w } else { gallery.side };
        let (summary_box, height, rest) = if loading {
            let (card, height) = self.pending_summary(side_w, stacked);
            (card, height, SummaryRest::default())
        } else {
            self.store_summary(
                sources,
                summary,
                side_w,
                (!stacked).then_some(gallery_end - top_y),
                cx,
            )
        };
        let mut y = if stacked {
            gallery_end
        } else {
            gallery_end.max(top_y + height)
        } + GAP;
        d = d.child(self.store_offers(i, w, cx).top(px(y)));
        y += 111.;
        let side_x = if stacked { 0. } else { gallery.width + GAP };
        let side_y = if stacked { y } else { top_y };
        d = d.child(summary_box.left(px(side_x)).top(px(side_y)));
        if stacked && height > 0. {
            y += height + GAP;
        }
        let room = gallery_end - top_y - height - 14.;
        let facts = (!stacked && room >= 82.)
            .then(|| self.product_facts(steam, sources, side_w, cx))
            .filter(|(_, h)| *h > 0. && *h <= room);
        let review_target = rest.review_target;
        let (sections, body_h, reviews_y) = self.product_sections(
            i,
            sources,
            rest,
            w,
            facts.is_none(),
            (self.scroll - y, h),
            cx,
        );
        let mut next_side_y = side_y + height + 14.;
        if let Some((facts, facts_h)) = facts {
            d = d.child(facts.left(px(side_x)).top(px(side_y + height + 14.)));
            next_side_y += facts_h + 14.;
        }
        if !stacked {
            if let Some(card) = ratings::trend(data, side_w, gallery_end - next_side_y) {
                d = d.child(card.left(px(side_x)).top(px(next_side_y)));
            }
        }
        if let (Some(anchor), Some([rx, ry, rw, rh])) = (reviews_y, review_target) {
            let dest = y + anchor - 16.;
            d = d.child(
                rect(side_x + rx, side_y + ry, rw, rh)
                    .debug_selector(|| "product-reviews".into())
                    .id("product-reviews")
                    .rounded(px(CORNER))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0a)))
                    .on_click(cx.listener(move |a, _, _, cx| {
                        a.target = dest.clamp(0., a.limit);
                        cx.notify();
                    })),
            );
        }
        d = d.child(sections.top(px(y)));
        y += body_h;
        if large {
            // The overlay follows the viewport, not the scroll offset of the product.
            let clearance = if self.rt.prefs.top_nav {
                0.
            } else {
                CAPTION_HEIGHT
            };
            d = d.child(
                rect(-pad, self.scroll + clearance, full, h - clearance)
                    .bg(rgb(0x080808))
                    .occlude()
                    .child(self.gallery_surface(i, sources, index, full, h - clearance, true, cx)),
            );
        }
        (d, y + 40.)
    }

    fn additional_epic_claim(&self, i: usize) -> Option<(usize, EpicClaim)> {
        use super::home::GameAccess;
        let game = self.games.get(i)?;
        let owns_epic = |g: &Game| {
            g.sources.iter().any(|s| {
                matches!(s.target, Target::Epic(_)) && (self.demo || self.account_owns(&s.target))
            })
        };
        if !self.visible(game)
            || game.steam == 0
            || (self.rt.session != 0 && self.rt.selected_profile_key() != self.rt.profile_key)
            || !self.region.includes(Store::Epic)
            || !self.region.includes(Store::Steam)
            || !game
                .sources
                .iter()
                .any(|s| s.target == Target::Steam(game.steam))
            || !self.demo
                && (!matches!(
                    self.source_access(&Target::Steam(game.steam)),
                    GameAccess::Ready | GameAccess::Owner
                ) || self.rt.egs.session.is_none()
                    || self.rt.egs.library.is_none())
            || owns_epic(game)
        {
            return None;
        }
        let index = self.epic_giveaway(i)?;
        let page = self.rt.shop.as_ref()?;
        let gift = page.epic.get(index)?;
        let slug = gift.url.strip_prefix("https://store.epicgames.com/ru/p/")?;
        let known_slug = self.epic_product_slug(i);
        if slug.is_empty()
            || !slug
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || gift.steam != game.steam
            || self.blocked(gift.steam, &gift.title)
            || (!known_slug.is_empty() && known_slug != slug)
            || !game.accepts_offer(gift.steam, &gift.epic_items, slug)
            || self.games.iter().any(|g| {
                (g.owns_epic_item(&gift.epic_items) || g.owned && g.epic_slug == slug)
                    && owns_epic(g)
            })
        {
            return None;
        }
        if known_slug.is_empty()
            && game.epic_items.is_empty()
            && page.epic.iter().any(|other| {
                other.steam == game.steam
                    && other.ends > library::now()
                    && (other.url != gift.url || other.epic_items != gift.epic_items)
            })
        {
            return None;
        }
        Some((
            index,
            EpicClaim {
                profile: self.rt.profile_key,
                session: self.rt.egs.generation,
                region: self.region,
                steam: game.steam,
                deadline: gift.ends,
                url: gift.url.clone(),
                items: gift.epic_items.clone(),
            },
        ))
    }

    fn open_epic_claim(&mut self, i: usize, expected: &EpicClaim, cx: &mut Cx) {
        if self.page != P::Game(i) || self.popup != D::None || !self.on_store_product(i) {
            return;
        }
        if let Some((index, current)) = self.additional_epic_claim(i) {
            if &current == expected {
                self.browse_external(Route::Free(index), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn product_sale_tile(
        &self,
        i: usize,
        store: Store,
        amount: &str,
        width: f32,
        cx: &Cx,
    ) -> Option<Div> {
        use super::browse::{short_cost, text_width};
        let quote = self.product_deal(i, store, amount);
        if quote.sale == 0 || width < 82. {
            return None;
        }
        let current = short_cost(amount);
        let old = quote.previous.map(short_cost);
        let cw = text_width(&current, 15., BOLD, cx);
        let ow = old.as_deref().map_or(0., |s| text_width(s, 13., REG, cx));
        let badge = if quote.sale == 100 { 49. } else { 43. };
        let ratio = ((width - 7.) / (cw + ow).max(1.)).min(1.);
        let stack = old.is_some() && ratio < 0.81;
        let (bx, by) = if stack {
            (0., 24.)
        } else {
            (width - badge, 2.)
        };
        let mut tile = rect(0., 0., width, 48.)
            .child(glyph(0., 12., store.icon(), 15., SOFT))
            .child(
                rect(bx, by, badge, 20.)
                    .rounded(px(6.))
                    .bg(rgb(0xb6ed89))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font(format!("−{}%", quote.sale), 12., BOLD, 0x182313)),
            );
        if text_width(store.label(), 13., MED, cx) + 26. <= bx {
            tile = tile.child(label(21., 12., bx - 25., store.label(), 13., MED, SOFT));
        }
        let mut start = 0.;
        if let Some(old) = old {
            let (x, y, w, scale) = if stack {
                start = badge + 5.;
                (22., 12., width - 22., ((width - 22.) / ow).min(1.))
            } else {
                start = ow * ratio + 6.;
                (0., 36., start - 2., ratio)
            };
            tile =
                tile.child(label(x, y, w, old, (13. * scale).max(10.), REG, MUTED).line_through());
        }
        let fit = ((width - start) / cw.max(1.)).min(1.);
        Some(tile.child(label(
            start,
            36.,
            width - start,
            current,
            (15. * fit).max(10.),
            BOLD,
            WHITE,
        )))
    }

    fn store_offers(&self, i: usize, w: f32, cx: &mut Cx) -> Div {
        let g = &self.games[i];
        let wide = w >= 915.;
        let button_h = if wide { 49. } else { 43. };
        let action_w = if wide { 150. } else { 132. };
        let offset = if g.owned {
            action_w + 2. * button_h + 68.
        } else {
            action_w + 41.
        };
        let mut bar = panel(0., 0., w, 85., 16.).child(self.actions(
            i,
            18.,
            (85. - button_h) * 0.5,
            wide,
            cx,
        ));
        if let Some(stage) = self.rt.steam_launch_status(&g.uid) {
            return bar.child(label(
                offset,
                42.,
                (w - offset - 15.).max(0.),
                stage,
                16.,
                MED,
                WHITE,
            ));
        }
        let prices = self.product_prices(i);
        let (best, usd) = self.rt.rates.compare(&prices, self.region);
        let mut order = (0..prices.len()).collect::<Vec<_>>();
        if best == Some(1) {
            order.reverse();
        }
        let span = ((w - offset - 15.) / prices.len().max(1) as f32).min(186.);
        for (n, j) in order.into_iter().enumerate() {
            let (name, amount) = &prices[j];
            let mut cost = amount.to_owned();
            if span >= 173. && prices.len() > 1 && !cost.contains('$') {
                if let Some(dollars) = usd[j].filter(|d| *d > 0.) {
                    cost.push_str(&format!(" ≈ {:.2} $", dollars));
                }
            }
            let x = offset + span * n as f32;
            if g.owned && amount == "Бесплатно" {
                let claim_tile = |store: Store| {
                    let name = if store == Store::Epic && span < 132. {
                        "Epic"
                    } else {
                        store.label()
                    };
                    rect(x + 5., 11., (span - 10.).max(0.), 63.)
                        .rounded(px(11.))
                        .overflow_hidden()
                        .bg(rgba(0xffffff0b))
                        .child(glyph(11., 20., store.icon(), 16., SOFT))
                        .child(label(34., 20., span - 46., name, 13., MED, SOFT))
                        .child(label(11., 43., span - 27., "Получить", 15., BOLD, WHITE))
                        .when(span >= 135., |tile| {
                            tile.child(glyph(span - 33., 42., "right", 14., SOFT))
                        })
                };
                if *name == "Steam" {
                    if let Some(cmd) = self.additional_steam_claim(i) {
                        bar = bar.child(
                            click("add-steam-owner", claim_tile(Store::Steam), A::Ui(cmd), cx)
                                .hover(|s| s.bg(rgba(0xffffff1b))),
                        );
                        continue;
                    }
                } else if let Some((_, claim)) = self.additional_epic_claim(i) {
                    bar = bar.child(
                        claim_tile(Store::Epic)
                            .id("add-epic-owner")
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff1b)))
                            .active(|s| s.opacity(0.72))
                            .on_click(cx.listener(move |a, _, _, cx| {
                                cx.stop_propagation();
                                a.open_epic_claim(i, &claim, cx);
                            })),
                    );
                    continue;
                }
            }
            bar = bar.child(rect(x, 19., 1., 45.).bg(rgba(0xffffff15)));
            let store = if *name == "Steam" {
                Store::Steam
            } else {
                Store::Epic
            };
            if let Some(tile) = self.product_sale_tile(i, store, amount, span - 30., cx) {
                bar = bar.child(tile.left(px(x + 17.)).top(px(18.)));
                continue;
            }
            bar = bar
                .child(glyph(
                    x + 17.,
                    31.,
                    if *name == "Steam" { "steam" } else { "epic" },
                    16.,
                    SOFT,
                ))
                .child(label(x + 39., 31., span - 42., *name, 13., MED, SOFT))
                .child(label(x + 17., 54., span - 19., cost, 15., BOLD, WHITE));
        }
        if g.owned && w - offset - span * prices.len() as f32 > 172. {
            use super::home::GameAccess;
            let (icon, caption, color) = match self.game_access(g) {
                GameAccess::Ready => ("check", "В библиотеке", GREEN),
                GameAccess::Repair(_) => ("info", "Нет файла запуска", SOFT),
                GameAccess::Checking if self.can_wait_for_steam(g) && !self.rt.starting.contains(&g.uid) =>
                    ("check", "Установлена", GREEN),
                GameAccess::Checking => ("clock", "Проверка…", SOFT),
                GameAccess::SignIn(_) => ("lock", "Нужен вход", SOFT),
                GameAccess::Retry => ("info", "Нет данных", SOFT),
                GameAccess::Missing(_) => ("lock", "Нет лицензии", SOFT),
                GameAccess::Source => ("gear", "Другой источник", SOFT),
                GameAccess::Owner => ("gear", "Выбор аккаунта", SOFT),
            };
            bar = bar
                .child(glyph(w - 160., 42., icon, 17., color))
                .child(label(w - 135., 42., 127., caption, 15., MED, color));
        }
        bar
    }
}

const GAP: f32 = 22.;
const CORNER: f32 = 14.;
const REVIEW_LINK: f32 = 46.;
const LINK: u32 = 0x9acfff;

/// Retain measurements only for the open product. A new response may change
/// its description without changing the app id or the available width.
#[derive(Default)]
pub(crate) struct DescriptionLayout {
    editorial: editorial::Layout,
    source: std::sync::Weak<Vec<crate::article_data::Paragraph>>,
    metrics: (u32, Vec<usize>),
}
fn product_description(
    data: &Details,
    about: &str,
    w: f32,
    viewport: (f32, f32),
    cache: &mut DescriptionLayout,
    cx: &Cx,
) -> (Div, f32) {
    let main = w;
    let mut section = rect(0., 0., w, 0.);
    let mut h = 0.;
    if !data.paragraphs.is_empty() {
        let source = std::sync::Arc::downgrade(&data.paragraphs);
        if !cache.source.ptr_eq(&source) {
            cache.source = source;
            cache.metrics = Default::default();
        }
        section = section.child(label(0., 14., main, "Об игре", 22., BOLD, WHITE));
        (section, h) = super::article::reader_text(
            section,
            (0., 42., main),
            viewport,
            true,
            &data.paragraphs,
            &mut cache.metrics,
            cx,
        );
    } else if !about.trim().is_empty() {
        let n = lines(about, main, 16., REG, cx);
        section = section
            .child(label(0., 14., main, "Об игре", 22., BOLD, WHITE))
            .child(paragraph(about, main, 16., 24., n, BRIGHT).top(px(42.)));
        h = 42. + n as f32 * 24.;
    }
    (section.h(px(h)), h)
}

#[derive(Clone, Copy)]
struct Gallery {
    width: f32,
    height: f32,
    columns: usize,
    thumb: f32,
    side: f32,
}
impl Gallery {
    fn new(w: f32) -> Self {
        let side = if w >= 844. {
            (w * 0.306).clamp(286., 550.)
        } else {
            0.
        };
        let width = if side > 0. { w - side - GAP } else { w };
        let columns = (width / 136.).round().clamp(4., 7.) as usize;
        let thumb = (width - 82. - (columns - 1) as f32 * 8.) / columns as f32;
        Self {
            width,
            height: (width * 9. / 16.).round(),
            columns,
            thumb,
            side,
        }
    }
    fn strip(&self) -> f32 {
        (self.thumb * 9. / 16.).round()
    }
    fn visible(&self, index: usize, len: usize) -> std::ops::Range<usize> {
        let start = index
            .saturating_sub(self.columns / 2)
            .min(len.saturating_sub(self.columns));
        start..(start + self.columns).min(len)
    }
}

pub(super) fn count(value: u64) -> String {
    let source = value.to_string();
    let mut formatted = String::new();
    for (i, c) in source.chars().enumerate() {
        if i > 0 && (source.len() - i) % 3 == 0 {
            formatted.push('\u{202f}')
        }
        formatted.push(c);
    }
    formatted
}
fn clock(t: f64) -> String {
    let secs = t.max(0.) as u64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn chip_width(tag: &str, limit: f32, cx: &Cx) -> f32 {
    let text = cx.text_system();
    let mut font = gpui::font("Segoe UI");
    font.weight = MED;
    let face = text.resolve_font(&font);
    let width: f32 = tag
        .chars()
        .take(90)
        .map(|c| {
            text.advance(face, px(14.), c)
                .map_or(14., |s| f32::from(s.width))
        })
        .sum();
    (width.ceil() + 22.).min(limit)
}

pub(super) fn lines(text: &str, width: f32, size: f32, weight: FontWeight, cx: &Cx) -> usize {
    let mut face = gpui::font("Segoe UI");
    face.weight = weight;
    let mut wrapper = cx.text_system().line_wrapper(face, px(size));
    text.split('\n')
        .map(|line| {
            wrapper
                .wrap_line(
                    &[LineFragment::text(line)],
                    px((width - 5.).max(32.)),
                    IndentAdjustment::NoIndent,
                )
                .count()
                + 1
        })
        .sum()
}
// Keep the capsule text compact. Native line_clamp alone clips through
// long words without showing that more text is available below.
pub(super) fn summary_lines(input: &str, w: f32, limit: usize, cx: &Cx) -> (String, usize, bool) {
    let text = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return (text, 0, false);
    }
    let mut wrapper = cx
        .text_system()
        .line_wrapper(gpui::font("Segoe UI"), px(16.));
    let end = wrapper
        .wrap_line(
            &[LineFragment::text(&text)],
            px((w - 10.).max(40.)),
            IndentAdjustment::NoIndent,
        )
        .nth(limit.saturating_sub(1))
        .map(|b| b.ix);
    let Some(end) = end.and_then(|end| text.get(..end)) else {
        let n = lines(&text, w, 16., REG, cx);
        return (text, n, false);
    };
    let mut brief = end.trim_end();
    loop {
        let display = format!("{brief}…");
        let n = lines(&display, w, 16., REG, cx);
        if n <= limit || brief.is_empty() {
            return (display, n, true);
        }
        brief = if let Some((head, _)) = brief.rsplit_once(' ') {
            head
        } else {
            &brief[..brief.char_indices().next_back().map_or(0, |(i, _)| i)]
        };
    }
}
pub(super) fn paragraph(
    text: &str,
    w: f32,
    size: f32,
    line: f32,
    number: usize,
    color: u32,
) -> Div {
    rect(0., 0., w, number as f32 * line)
        .text_size(px(size))
        .line_height(px(line))
        .text_color(rgb(color))
        .line_clamp(number)
        .child(display_text(text.to_owned()))
}

fn media_art(m: &Media, small: bool) -> &'static str {
    if (small || m.video || m.url.is_empty()) && !m.thumbnail.is_empty() {
        picture_key(&m.thumbnail)
    } else if !m.video && !m.url.is_empty() {
        picture_key(&m.url)
    } else {
        "custom"
    }
}

// Use the very same bounds as the poster and video. A short, independently
// positioned overlay can snap one pixel above the bottom at fractional DPI.
fn trailer_shade(w: f32, h: f32, corner: f32, depth: f32) -> Div {
    let h = h.max(1.);
    rect(0., 0., w, h).rounded(px(corner)).bg(linear_gradient(
        0.,
        linear_color_stop(rgba(0x070809ff), 1. / h),
        linear_color_stop(rgba(0x07080900), (depth / h).min(1.)),
    ))
}
#[cfg(any(test, feature = "previews"))]
impl Launcher {
    pub(crate) fn preview_epic_claim(&mut self) {
        #[cfg(feature = "previews")]
        self.preview_product();
        let i = self.index("cyberpunk");
        let game = &mut self.games[i];
        let steam = game.steam;
        game.sources = vec![Launch {
            target: Target::Steam(steam),
            bytes: 0,
            dir: Default::default(),
        }];
        game.owned = true;
        let deadline = library::now() + 3600;
        self.rt.shop = Some(library::network::Storefront {
            region: self.region,
            epic: vec![library::network::FreeGame {
                steam,
                title: game.title.clone(),
                url: "https://store.epicgames.com/ru/p/cyberpunk-2077".into(),
                ends: deadline,
                image: None,
                epic_items: vec!["sample:base".into()],
            }],
            next_offer_change: Some(deadline),
            ..Default::default()
        });
        self.goto(P::Shop);
        self.open_product(studio::Product::Free(0));
    }
}

#[cfg(test)]
mod tests {
    use super::{clock, count, Gallery, GAP, REVIEW_LINK};
    use crate::{
        product_data::{Details, Media},
        runtime::Runtime,
        Launcher, P,
    };
    use gpui::{point, px, Modifiers, TestAppContext};
    use std::{sync::Arc, time::Instant};

    #[gpui::test]
    fn unlicensed_epic_install_does_not_hide_a_matching_giveaway(cx: &mut TestAppContext) {
        use crate::accounts::epic::{GameLicense, Library};
        use crate::model::{Launch, Target};
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.rt = Runtime::preview();
            a.preview_epic_claim();
            a.demo = false;
            let i = a.index("cyberpunk");
            let _rx = a.rt.steam.test_update_catalog(a.games[i].steam, 1);
            a.rt.egs.id = "a".repeat(32);
            a.rt.egs.session = Some(Arc::new(egs_api::EpicGames::new()));
            let mut catalog = Library {
                id: a.rt.egs.id.clone(),
                ..Default::default()
            };
            let app = "sample:base:win".to_owned();
            crate::library::attach(
                &mut a.games[i],
                Launch {
                    target: Target::Epic(app.clone()),
                    bytes: 5,
                    dir: "D:/Games/Fixture".into(),
                },
            );
            a.rt.accounts.invalidate_owners();
            assert!(a.additional_epic_claim(i).is_none());
            a.rt.egs.library = Some(Arc::new(catalog.clone()));
            assert!(a.additional_epic_claim(i).is_some());
            catalog.games.push(GameLicense {
                app,
                title: "Test".into(),
                ..Default::default()
            });
            a.rt.egs.library = Some(Arc::new(catalog));
            a.rt.accounts.invalidate_owners();
            assert!(a.additional_epic_claim(i).is_none());
        });
    }

    #[gpui::test]
    fn steam_owner_can_manually_open_a_live_epic_giveaway_only(cx: &mut TestAppContext) {
        use crate::model::{Launch, Target};
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            a.preview_epic_claim();
            let i = a.index("cyberpunk");
            assert!(a.on_store_product(i));
            assert!(a.rt.opened.is_empty());
            let (_, claim) = a.additional_epic_claim(i).expect("live Epic giveaway");
            let old = a.rt.shop.as_ref().unwrap().epic[0].clone();
            a.rt.shop.as_mut().unwrap().epic[0].url.push_str("-deluxe");
            a.open_epic_claim(i, &claim, cx);
            a.rt.shop.as_mut().unwrap().epic[0] = old.clone();
            a.rt.egs.generation += 1;
            a.open_epic_claim(i, &claim, cx);
            let (_, current) = a.additional_epic_claim(i).unwrap();
            a.rt.shop.as_mut().unwrap().epic[0].ends += 600;
            a.open_epic_claim(i, &current, cx);
            a.rt.shop.as_mut().unwrap().epic[0].ends = crate::library::now();
            a.open_epic_claim(i, &current, cx);
            a.rt.shop.as_mut().unwrap().epic[0] = old;
            let uid = a.games[i].uid.clone();
            a.rt.prefs.hidden.insert(uid.clone());
            a.open_epic_claim(i, &current, cx);
            a.rt.prefs.hidden.remove(&uid);
            assert!(a.rt.opened.is_empty());
            a.open_epic_claim(i, &current, cx);
            assert_eq!(
                a.rt.opened,
                ["https://store.epicgames.com/ru/p/cyberpunk-2077"]
            );
            assert_eq!(a.games[i].sources.len(), 1);
            crate::library::attach(
                &mut a.games[i],
                Launch {
                    target: Target::Epic("sample:base:win".into()),
                    bytes: 0,
                    dir: Default::default(),
                },
            );
            assert!(a.additional_epic_claim(i).is_none());
            a.open_epic_claim(i, &current, cx);
            assert_eq!(a.rt.opened.len(), 1);
        });
    }

    #[gpui::test]
    fn overview_only_repeats_a_description_when_it_was_shortened(cx: &mut TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let mut data = Details {
                summary: "Игра в открытом мире.".into(),
                description: "Игра   в открытом мире.\n".into(),
                tags: ["A", "B", "A", "C", "D", "E", "F", "  ", "G"]
                    .map(str::to_owned)
                    .to_vec(),
                ..Default::default()
            };
            let (_, _, rest) = a.store_summary(&data, &data.summary, 420., Some(620.), cx);
            assert!(rest.about.is_none());
            assert_eq!(rest.tags, ["F", "G"]);
            data.header = "cyberpunk".into();
            data.media = vec![Media {
                thumbnail: data.header.clone(),
                url: "trailer".into(),
                title: String::new(),
                sources: vec![],
                video: true,
            }];
            let repeated = a
                .store_summary(&data, &data.summary, 420., Some(620.), cx)
                .1;
            data.header = "cyberpunk-shot1".into();
            let distinct = a
                .store_summary(&data, &data.summary, 420., Some(620.), cx)
                .1;
            assert!(distinct > repeated + 180.);
            data.summary = "Длинное описание игры. ".repeat(120);
            data.description.clear();
            data.header = "custom".into();
            data.players = Some(245);
            let (_, h, rest) = a.store_summary(&data, &data.summary, 286., Some(415.), cx);
            assert!(h <= 415.);
            assert_eq!(rest.about, Some(data.summary.as_str()));
        });
    }

    #[gpui::test]
    fn product_metrics_fit_short_galleries_and_keep_every_tag(cx: &mut TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let data = Details {
                header: "cyberpunk".into(),
                media: vec![Media {
                    title: "Трейлер".into(),
                    thumbnail: "cyberpunk-shot1".into(),
                    video: true,
                    url: String::new(),
                    sources: vec![],
                }],
                summary: "Длинное описание игры. ".repeat(24),
                tags: [
                    "Ролевые игры",
                    "Открытый мир",
                    "Будущее",
                    "Крафт",
                    "Приключения",
                    "Инди",
                ]
                .map(str::to_owned)
                .to_vec(),
                steamdb_rating: Some(89.32),
                players: Some(1_200_345),
                reviews: Some(crate::product_data::Review {
                    total: 1_000_000,
                    positive: 900_000,
                    rating: 90.,
                    label: "Очень положительные".into(),
                }),
                ..Details::default()
            };
            for width in [844., 912., 1024., 1176., 1300., 1600., 1840.] {
                let gallery = Gallery::new(width);
                for available in [gallery.height, gallery.height + gallery.strip() + 12.] {
                    let (_, h, rest) =
                        a.store_summary(&data, &data.summary, gallery.side, Some(available), cx);
                    assert!(
                        h <= available,
                        "sidebar {width} needs {h}, available {available}"
                    );
                    let [x, y, w, rh] = rest.review_target.unwrap();
                    assert!(
                        x >= 0. && y >= 0. && x + w <= gallery.side + 0.01 && y + rh <= h + 0.01
                    );
                    assert_eq!(rest.about, Some(data.summary.as_str()));
                    assert!(rest.tags.contains(&"Инди"));
                    if width == 844. && available > gallery.height {
                        assert_eq!(rest.tags.len(), data.tags.len());
                    }
                }
            }
        });
    }

    #[gpui::test]
    fn review_link_handles_partial_statistics_and_stacked_overview(cx: &mut TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |_, cx| {
            let mut data = Details {
                steamdb_rating: Some(f64::NAN),
                ..Default::default()
            };
            assert_eq!(super::ratings::overview(&data, 286., cx).1, 0.);
            data.players = Some(0);
            let (_, player_h, action) = super::ratings::overview(&data, 286., cx);
            assert!(player_h > 0. && action.is_none());
            data.recent = Some(crate::product_data::Review {
                total: 4,
                positive: 3,
                rating: 75.,
                label: "В основном положительные".into(),
            });
            let (_, height, action) = super::ratings::overview(&data, 286., cx);
            assert_eq!(action, Some([0., player_h, 286., REVIEW_LINK]));
            assert_eq!(height, player_h + REVIEW_LINK);
            assert!(super::ratings::trend(&data, 286., 144.).is_none());
            data.reviews = data.recent.clone();
            assert!(super::ratings::trend(&data, 286., 144.).is_some());
            assert!(super::ratings::trend(&data, 286., 143.).is_none());
            data.reviews = data.recent.take();
            data.steamdb_rating = Some(73.48);
            let (_, height, action) = super::ratings::overview(&data, 630., cx);
            assert_eq!(height, player_h);
            assert_eq!(action, Some([420., 0., 210., player_h]));
        });
    }

    #[gpui::test]
    fn description_resizes_and_invalidates_without_retaining_a_product(cx: &mut TestAppContext) {
        use crate::article_data::Paragraph::*;
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let mut data = Details {
                paragraphs: vec![
                    Heading("Режимы".into()),
                    Text("История города. ".repeat(120)),
                    Bullet("С друзьями".into()),
                ]
                .into(),
                ..Default::default()
            };
            let mut layout = a.rt.product_layout.borrow_mut();
            let measure = |data: &Details, w, layout: &mut super::DescriptionLayout| {
                super::product_description(data, "", w, (0., 420.), layout, cx).1
            };
            let narrow = measure(&data, 490., &mut layout);
            let wide = measure(&data, 1090., &mut layout);
            assert!(narrow > wide && wide > 200.);
            assert_eq!(layout.metrics.1.len(), 3);
            data.paragraphs = vec![Text("Новый ответ".into())].into();
            assert!(layout.source.upgrade().is_none());
            assert!(measure(&data, 1090., &mut layout) < wide);
            assert_eq!(layout.metrics.1, [1]);
        });
    }

    #[gpui::test]
    fn review_summary_scrolls_inside_the_product(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = Runtime::preview();
            a.motion = false;
            a.snapshot = None;
            a.rt.prefs.top_nav = true;
            let i = a.index("cyberpunk");
            let data = Details {
                summary: "Игра в открытом мире.".into(),
                description: "Длинное описание игры. ".repeat(120),
                steamdb_rating: Some(84.32),
                players: Some(54_000),
                reviews: Some(crate::product_data::Review {
                    total: 100_000,
                    positive: 86_000,
                    rating: 86.,
                    label: "Очень положительные".into(),
                }),
                ..Details::default()
            };
            a.rt.product_data.insert(a.games[i].steam, Arc::new(data));
            a.goto(P::Shop);
            a.goto(P::Game(i));
            a
        });
        ui.simulate_resize(gpui::size(px(1280.), px(820.)));
        ui.run_until_parked();
        let at = app.update(ui, |a, cx| {
            let i = a.index("cyberpunk");
            let data = a.product_details(i).unwrap();
            let w = a.studio.page_width - 2. * a.studio.pad;
            let gallery = Gallery::new(w);
            let side = gallery.side;
            let (_, h, _) = a.store_summary(data, &data.summary, side, Some(gallery.height), cx);
            let card_y =
                a.studio.inset[1] + 20. + 54. + ((w * 0.026).clamp(23., 33.) * 1.28).ceil() + 18.;
            point(
                px(1280. - a.studio.pad - side * 0.5),
                px(card_y + h - REVIEW_LINK * 0.5),
            )
        });
        ui.simulate_click(at, Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| {
            a.page == P::Game(a.index("cyberpunk"))
                && a.target > 0.
                && a.target <= a.limit
                && a.rt.opened.is_empty()
        }));
    }

    #[gpui::test]
    fn desktop_epic_details_fill_gaps_without_replacing_steam_reviews_or_build(
        cx: &mut TestAppContext,
    ) {
        use crate::model::Store;
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            a.region = crate::library::Region::test_market("us");
            let i = a.index("cyberpunk");
            a.games[i].epic_slug = "cyberpunk-2077".into();
            let steam = a.games[i].steam;
            a.goto(P::Shop);
            a.goto(P::Game(i));
            let epic = Arc::new(Details {
                summary: "Краткое описание".into(),
                description: "Полное описание".into(),
                developer: "CD PROJEKT RED".into(),
                genres: vec!["Ролевые игры".into()],
                languages: vec!["Русский".into()],
                minimum: "OS: Windows".into(),
                recommended: "OS: Windows".into(),
                media: ["cyberpunk-shot1", "cyberpunk-shot2"]
                    .map(|url| Media {
                        url: url.into(),
                        thumbnail: url.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            });
            let key = a.epic_cache_key(i);
            a.rt.epic_products.insert(key.clone(), epic.clone());
            let primary = Details {
                summary: "   ".into(),
                players: Some(0),
                steamdb_rating: Some(89.32),
                ..Default::default()
            };
            a.rt.product_data.insert(steam, Arc::new(primary));
            let page = a.product_sources(i).unwrap();
            assert_eq!(page.field(|d| &d.summary), epic.summary);
            assert_eq!(page.field(|d| &d.developer), epic.developer);
            assert_eq!(page.description().description, epic.description);
            assert_eq!(page.tags(), epic.genres.as_slice());
            assert_eq!(page.languages().languages, epic.languages);
            assert_eq!(page.specifications().1, Store::Epic);
            assert_eq!(page.main.steamdb_rating, Some(89.32));
            assert_eq!(page.main.players, Some(0));
            for w in [630., 1190.] {
                assert!(a.product_page(i, w, 490., cx).1 > 490.);
            }
            a.command(crate::studio::Cmd::Media(1), cx);
            assert_eq!(a.studio.media_index, 1);
            assert_eq!(a.desktop_product_media(i)[1].url, "cyberpunk-shot2");
            let steam_data = Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
            steam_data.minimum = "OS: Windows 10".into();
            steam_data.summary = "Из Steam".into();
            let page = a.product_sources(i).unwrap();
            assert_eq!(page.field(|d| &d.summary), "Из Steam");
            let (specs, provider) = page.specifications();
            assert_eq!(provider, Store::Steam);
            assert!(specs.recommended.is_empty());
            a.rt.product_data.remove(&steam);
            a.games[i].steam = 0;
            let page = a.product_sources(i).unwrap();
            assert_eq!(page.specifications().1, Store::Epic);
            assert!(page.main.players.is_none() && page.main.steamdb_rating.is_none());
            assert_eq!(page.media().len(), 2);
            a.games[i].epic_slug = "cyberpunk-2077--ultimate".into();
            assert!(a.desktop_product_media(i).is_empty());
        });
    }

    #[gpui::test]
    fn screenshot_zoom_next_and_back_stay_on_product(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = Runtime::preview();
            a.motion = false;
            a.snapshot = None;
            a.rt.prefs.top_nav = true;
            let i = a.index("cyberpunk");
            let media = ["cyberpunk", "rdr2"]
                .into_iter()
                .map(|name| Media {
                    url: name.into(),
                    thumbnail: name.into(),
                    ..Default::default()
                })
                .collect();
            a.rt.product_data.insert(
                a.games[i].steam,
                Arc::new(Details {
                    media,
                    ..Default::default()
                }),
            );
            a.goto(P::Shop);
            a.goto(P::Game(i));
            a
        });
        ui.simulate_resize(gpui::size(px(1280.), px(820.)));
        ui.run_until_parked();
        let (page, top) = app.read_with(ui, |a, _| (a.page, a.studio.inset[1]));
        ui.simulate_click(point(px(350.), px(310.)), Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.studio.media_zoom));
        ui.simulate_click(
            point(px(1280. - 37.), px((820. + top) / 2.)),
            Modifiers::default(),
        );
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.studio.media_index == 1 && a.studio.media_zoom));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == page && !a.studio.media_zoom));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Shop));
    }

    #[test]
    fn responsive_gallery_preserves_image_ratio_and_selection() {
        for width in [570., 690., 843., 844., 954., 1218., 1560., 2140.] {
            let g = Gallery::new(width);
            assert!((g.height - g.width * 9. / 16.).abs() <= 0.5);
            assert_eq!(g.side > 0., width >= 844.);
            assert!(g.side == 0. || (g.width + g.side + GAP - width).abs() < 0.1);
            for len in [0, 1, 3, 5, 12, 96] {
                for index in 0..len {
                    let range = g.visible(index, len);
                    assert!(range.contains(&index) && range.end <= len);
                    let rail = (g.thumb + 8.) * range.len() as f32 - 8.;
                    assert!(rail + 80. <= g.width);
                }
            }
        }
    }

    #[gpui::test]
    fn trailer_gradients_share_the_rounded_stage_bottom(cx: &mut TestAppContext) {
        use gpui::{rgb, size, Corners, ParentElement, Styled};
        let ui = cx.add_empty_window();
        let (w, h) = (803.75, 452.);
        for depth in [78., 98.] {
            ui.draw(point(px(0.4), px(0.6)), size(px(w), px(h)), |_, _| {
                super::rect(0., 0., w, h)
                    .rounded(px(super::CORNER))
                    .bg(rgb(0x0f1012))
                    .child(super::trailer_shade(w, h, super::CORNER, depth))
            });
            ui.update(|window, _| {
                let quads = window.painted_quads();
                let radius = Corners::all(px(super::CORNER).scale(window.scale_factor()));
                let stage = quads
                    .iter()
                    .find(|q| q.background == rgb(0x0f1012).into() && q.corner_radii == radius)
                    .unwrap();
                assert!(quads.iter().any(|q| {
                    q.background != stage.background
                        && q.bounds == stage.bounds
                        && q.corner_radii == radius
                        && q.content_mask.bounds.bottom() >= stage.bounds.bottom()
                }));
            });
        }
    }

    #[test]
    fn counts_and_video_clock() {
        assert_eq!(count(0), "0");
        assert_eq!(count(1_234_567), "1\u{202f}234\u{202f}567");
        assert_eq!(clock(138.9), "2:18");
        assert_eq!(clock(-1.), "0:00");
    }
}
fn seek_bar(w: f32, y: f32, fraction: f64, cx: &mut Cx) -> impl IntoElement {
    // Use painted client coordinates. A fullscreen video or a changed sidebar
    // must not change where a click on the playhead lands.
    let origin = std::rc::Rc::new(std::cell::Cell::new(0f32));
    let painted = origin.clone();
    let done = w * (fraction.clamp(0., 1.) as f32);
    rect(16., y, w, 18.)
        .id("trailer-seek")
        .cursor_pointer()
        .child(rect(0., 7., w, 4.).rounded_full().bg(rgba(0xffffff54)))
        .child(rect(0., 7., done, 4.).rounded_full().bg(rgb(WHITE)))
        .child(rect(done - 4., 5., 8., 8.).rounded_full().bg(rgb(WHITE)))
        .child(
            canvas(
                |_, _, _| {},
                move |b, _, _, _| painted.set(b.origin.x.into()),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let at = ((f32::from(e.position.x) - origin.get()) / w).clamp(0., 1.);
                app.act(A::Ui(Cmd::Video(Control::Seek(at as f64))), cx);
            }),
        )
}

impl Launcher {
    fn gallery_surface(
        &self,
        i: usize,
        sources: ProductSources<'_>,
        index: usize,
        w: f32,
        h: f32,
        large: bool,
        cx: &mut Cx,
    ) -> Div {
        let media = sources.media();
        let player = &self.rt.video;
        let current = media.get(index);
        let movie = current.is_some_and(|m| m.video);
        let loaded = movie && player.matches(i, index);
        let live = loaded && player.error.is_none();
        let corner = if large { 0. } else { CORNER };
        let mut stage = rect(0., 0., w, h)
            .rounded(px(corner))
            .bg(rgb(0x0f1012))
            .overflow_hidden();
        let image = |m: &Media| {
            skeleton::asset_tile(
                media_art(m, false),
                Hero,
                w,
                h,
                corner,
                self.motion,
                !m.video || large,
            )
        };
        if let Some(frame) = player.frame.as_ref().filter(|_| live) {
            stage = stage.child(
                art::framed(img(frame.clone()), w, h, corner).object_fit(ObjectFit::Contain),
            );
        } else if live || self.product_loading(i) {
            stage = stage.child(skeleton(w, h, corner, self.motion));
            if !live {
                return stage;
            }
        } else if let Some(item) = current {
            let progress = smooth(self.studio.media_fade);
            let prev = media
                .get(self.studio.media_prev)
                .filter(|_| self.motion && self.studio.media_prev != index && progress < 1.);
            if let Some(last) = prev {
                stage = stage.child(image(last));
            }
            stage = stage.child(image(item).opacity(if prev.is_some() { progress } else { 1. }));
        } else if !sources.field(|d| &d.header).is_empty() {
            return stage.child(skeleton::asset_tile(
                picture_key(sources.field(|d| &d.header)),
                Feature,
                w,
                h,
                corner,
                self.motion,
                true,
            ));
        } else {
            let message = if self.product_details(i).is_some() {
                "Для этой игры нет медиа"
            } else {
                "Галерея недоступна"
            };
            return stage.child(
                label(0., h * 0.5, w, message, 16., MED, MUTED).text_align(TextAlign::Center),
            );
        }
        let toggle = A::Ui(Cmd::Video(Control::Toggle));
        let expand = if live {
            A::Ui(Cmd::Video(Control::Fullscreen))
        } else {
            A::Ui(Cmd::MediaZoom)
        };
        let action = if live {
            toggle
        } else if movie {
            A::Ui(Cmd::Trailer(index))
        } else {
            expand
        };
        stage = stage.child(click("gallery-screen", rect(0., 0., w, h), action, cx));
        if live {
            stage = stage.child(trailer_shade(w, h, corner, 98.));
            let controls = rect(0., h - 98., w, 98.)
                .child(round(
                    "trailer-play",
                    12.,
                    54.,
                    34.,
                    if player.playing { "pause" } else { "play" },
                    toggle,
                    cx,
                ))
                .child(round(
                    "trailer-sound",
                    54.,
                    54.,
                    34.,
                    if player.muted { "volume-off" } else { "volume" },
                    A::Ui(Cmd::Video(Control::Mute)),
                    cx,
                ))
                .child(label(
                    101.,
                    71.,
                    137.,
                    format!("{}  /  {}", clock(player.elapsed), clock(player.duration)),
                    13.,
                    MED,
                    WHITE,
                ))
                .child(round(
                    "trailer-size",
                    w - 47.,
                    54.,
                    34.,
                    if large { "x" } else { "expand" },
                    expand,
                    cx,
                ));
            let timeline = if player.duration > 0. {
                player.elapsed / player.duration
            } else {
                0.
            };
            stage = stage.child(controls.child(seek_bar(w - 32., 38., timeline, cx)));
            if player.buffering || player.frame.is_none() {
                stage = stage.child(
                    rect(w / 2. - 77., h / 2. - 18., 154., 36.)
                        .rounded_full()
                        .bg(rgba(0x101010d9))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font("Загрузка видео…", 14., MED, WHITE)),
                );
            }
        } else if movie {
            let start = rect(w / 2. - 32., h / 2. - 32., 64., 64.)
                .rounded_full()
                .border_1()
                .border_color(rgba(0xffffff4a))
                .bg(rgba(0x080808b3))
                .child(glyph(20., 32., "play", 26., WHITE));
            stage = stage
                .child(click("gallery-play", start, action, cx).hover(|s| s.bg(rgba(0x282828ed))));
            let caption = if loaded {
                player.error.unwrap_or("Повторить")
            } else {
                &media[index].title
            };
            stage = stage.child(trailer_shade(w, h, corner, 78.)).child(label(
                18.,
                h - 26.,
                w - 36.,
                caption.to_owned(),
                14.,
                MED,
                WHITE,
            ));
            if large {
                stage = stage.child(round(
                    "close-trailer",
                    w - 54.,
                    16.,
                    38.,
                    "x",
                    if self.studio.media_zoom {
                        A::Ui(Cmd::MediaZoom)
                    } else {
                        A::Ui(Cmd::Video(Control::Fullscreen))
                    },
                    cx,
                ))
            }
        } else {
            stage = stage.child(round(
                "screen-size",
                w - 52.,
                if large { 16. } else { h - 52. },
                38.,
                if large { "x" } else { "expand" },
                expand,
                cx,
            ));
        }
        if large && media.len() > 1 {
            for (id, x, icon, n) in [
                (
                    "screen-prev",
                    16.,
                    "left",
                    (index + media.len() - 1) % media.len(),
                ),
                ("screen-next", w - 58., "right", (index + 1) % media.len()),
            ] {
                stage = stage.child(round(
                    id,
                    x,
                    h / 2. - 21.,
                    42.,
                    icon,
                    A::Ui(Cmd::Media(n)),
                    cx,
                ));
            }
        }
        stage
    }

    fn media_strip(
        &self,
        _i: usize,
        layout: Gallery,
        media: &[Media],
        index: usize,
        cx: &mut Cx,
    ) -> Div {
        let w = layout.width;
        let h = layout.strip();
        let window = layout.visible(index, media.len());
        let prev = self.studio.media_prev.min(media.len() - 1);
        let before = layout.visible(prev, media.len());
        // Move at most one screen of thumbnails. Wrapping to the first image
        // should never instantiate every screenshot in a long catalogue.
        let t =
            if self.motion && prev != index && before.start.abs_diff(window.start) < layout.columns
            {
                smooth(self.studio.media_fade)
            } else {
                1.
            };
        let start = motion::mix(before.start as f32, window.start as f32, t);
        let visible = if t < 1. {
            before.start.min(window.start)..before.end.max(window.end)
        } else {
            window.clone()
        };
        let step = layout.thumb + 8.;
        let clip = step * window.len() as f32 - 8.;
        let mut track = rect((w - clip) / 2., 0., clip, h).overflow_hidden();
        for n in visible {
            let item = &media[n];
            let x = (n as f32 - start) * step;
            let selected = if n == index {
                t
            } else if n == prev {
                1. - t
            } else {
                0.
            };
            let mut tile = rect(x, 0., layout.thumb, h)
                .rounded(px(9.))
                .overflow_hidden()
                .bg(rgb(PANEL))
                .child(
                    skeleton::asset_tile(
                        media_art(item, true),
                        Small,
                        layout.thumb,
                        h,
                        9.,
                        self.motion,
                        false,
                    )
                    .opacity(0.8 + selected * 0.2),
                );
            if item.video {
                tile = tile.child(
                    rect(layout.thumb / 2. - 12., h / 2. - 12., 24., 24.)
                        .bg(rgba(0x000000bb))
                        .rounded_full()
                        .child(glyph(6.5, 12., "play", 12., WHITE)),
                );
            }
            tile = tile.child(
                rect(0., 0., layout.thumb, h)
                    .rounded(px(9.))
                    .border_2()
                    .border_color(rgba(0xffffff00 | (15. + selected * 221.) as u32)),
            );
            let cmd = if item.video {
                Cmd::Trailer(n)
            } else {
                Cmd::Media(n)
            };
            track = track.child(
                click(format!("gallery-thumb-{n}"), tile, A::Ui(cmd), cx).hover(|s| s.opacity(0.9)),
            );
        }
        let track = super::browse::moving_edges(track, clip, h, start, layout.thumb * 0.42);
        let mut strip = rect(0., 0., w, h).child(track);
        for (id, x, icon, n) in [
            (
                "media-prev",
                0.,
                "left",
                (index + media.len() - 1) % media.len(),
            ),
            ("media-next", w - 32., "right", (index + 1) % media.len()),
        ] {
            strip = strip.child(round(
                id,
                x,
                (h - 32.) / 2.,
                32.,
                icon,
                A::Ui(Cmd::Media(n)),
                cx,
            ));
        }
        strip
    }
}
