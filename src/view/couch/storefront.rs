//! The preview and the controller browser use the same priced listings.
use super::*;
use crate::couch::{StoreOrigin, StoreShelf};
use crate::view::browse::{bound_quote, offer_genres, offer_summary, short_cost, text_width, Quote};

const SECTIONS: f32 = 56.;
const CAPTION: f32 = 67.;
const DEAL_GAP: f32 = 12.;

struct Track {
    left: f32,
    start: usize,
    count: usize,
    cw: f32,
    ch: f32,
    x0: f32,
    banners: bool,
    stack: bool,
}

impl Track {
    fn deal_y(&self, index: usize, s: f32) -> f32 {
        ((index - 1) as f32 - self.x0) * (self.ch + DEAL_GAP * s)
    }

    fn deal_thumb(&self, s: f32) -> [f32; 4] {
        let pad = 7. * s;
        let h = (self.ch - pad * 2.).max(1.);
        [pad, (h * 2.1).min(self.cw * 0.34), h, 8. * s]
    }
}

// Artwork may enter the side gutter, but captions, price tags and hit targets
// belong to the readable part of the track. Anchor the ramp to the viewport,
// not the moving image, and keep its paint inside the image's corner radius.
#[derive(Clone, Copy)]
struct Edge {
    left: bool,
    spill: f32,
    reach: f32,
}

impl Edge {
    fn new(x: f32, w: f32, left: f32, right: f32, before: f32, after: f32) -> Self {
        if x < left {
            Self {
                left: true,
                spill: left - x,
                reach: before,
            }
        } else {
            Self {
                left: false,
                spill: (x + w - right).max(0.),
                reach: after,
            }
        }
    }

    fn detail(self, w: f32) -> f32 {
        let visible = 1. - self.spill / w;
        motion::smooth((visible - 0.24) / 0.52)
    }

    fn mask(self, w: f32, h: f32, r: f32) -> Option<Div> {
        if self.spill < 0.01 || self.reach < 0.01 {
            return None;
        }
        let shade = |distance: f32| {
            let alpha = (distance / self.reach).clamp(0., 1.);
            rgba((NIGHT << 8) | (alpha * 255.).round() as u32)
        };
        let start = ((self.spill - self.reach) / w).clamp(0., 1.);
        let end = (self.spill / w).min(1.);
        Some(rect(0., 0., w, h).rounded(px(r)).bg(linear_gradient(
            if self.left { 90. } else { 270. },
            linear_color_stop(shade(self.spill), start),
            linear_color_stop(shade(self.spill - w), end),
        )))
    }
}

#[derive(Clone, Copy)]
pub(super) struct StoreLayout {
    l: Layout,
    catalog_pad: f32,
    pub(super) cols: usize,
    pitch: f32,
    width: f32,
    height: f32,
    feature_cols: usize,
    wide_cols: usize,
}

impl StoreLayout {
    pub(super) fn travel(home: Layout) -> f32 {
        home.home_bottom() + 13. * home.scale
    }

    pub(super) fn new(l: Layout) -> Self {
        let l = Layout::new(l.w, l.h, Tab::Home);
        // The lead and its posters keep Home's full frame on both sides
        // of the transition. Only subsequent shelves use the catalog grid.
        let catalog_pad = l.catalog_pad();
        let pitch = ((l.h - (102. + SECTIONS) * l.scale) * 0.5).max(1.);
        let width = l.w - catalog_pad * 2.;
        let target = ((pitch - (65. + CAPTION) * l.scale) / 1.5).max(1.);
        let cols = ((width + l.gap) / (target + l.gap)).ceil().clamp(1., 40.) as usize;
        let cw = ((width + l.gap) / cols as f32 - l.gap).max(1.);
        let preview = (l.h - Self::travel(l) - (146. + CAPTION) * l.scale).max(1.) / 1.5;
        let feature_cols = ((l.w - 2. * l.pad) * 0.52 / (preview + l.gap))
            .round()
            .clamp(1., 20.) as usize;
        let wide_cols = ((width + l.gap) / (pitch * 1.19 + l.gap))
            .round()
            .clamp(1., 16.) as usize;
        Self {
            l,
            catalog_pad,
            cols,
            pitch,
            width: cw,
            height: cw * 1.5,
            feature_cols,
            wide_cols,
        }
    }

    fn pad(self, row: usize) -> f32 {
        if row == 0 {
            self.l.pad
        } else {
            self.catalog_pad
        }
    }

    pub(super) fn columns(&self, row: usize, shelf: &StoreShelf) -> usize {
        if shelf.deal_stack() {
            4
        } else if shelf.suggestions() {
            // Leave overflow at three games so Right always traverses
            // a real carousel. Singles and pairs fill the reading width.
            shelf.items.len().saturating_sub(1).clamp(2, 3)
        } else if shelf.items.len() <= 2 {
            2
        } else if row == 0 {
            self.feature_cols + 1
        } else if shelf.banners || shelf.items.len() < self.cols {
            self.wide_cols
        } else {
            self.cols
        }
    }

    fn body_height(self, open: f32) -> f32 {
        let full = self.pitch - 65. * self.l.scale;
        let preview = self.l.h - Self::travel(self.l) - 146. * self.l.scale;
        (preview + (full - preview) * open).max(1.)
    }

    fn track(self, shelf: &StoreShelf, n: usize, position: f32, open: f32) -> Track {
        let l = self.l;
        let width = l.w - self.pad(n) * 2.;
        let len = shelf.items.len();
        let columns = self.columns(n, shelf).min(len).max(1);
        let stack = shelf.deal_stack();
        let wide = shelf.suggestions() || len <= 2;
        let start = usize::from((n == 0 && !wide) || stack);
        let count = columns - start;
        let banners = wide || (n != 0 && (shelf.banners || len < self.cols));
        let h = self.body_height(open);
        let (cw, ch) = if stack {
            let ch = (h + DEAL_GAP * l.scale) / count as f32 - DEAL_GAP * l.scale;
            (width * 0.41, ch.max(1.))
        } else if banners {
            (((width + l.gap) / columns as f32 - l.gap).max(1.), h)
        } else if n == 0 {
            let cw = ((h - CAPTION * l.scale) / 1.5)
                .clamp(1., (width / columns as f32 - l.gap).max(1.));
            (cw, cw * 1.5)
        } else {
            (self.width, self.height)
        };
        let left = if stack {
            self.pad(n) + width - cw
        } else if n == 0 && !wide {
            l.pad + (width - count as f32 * (cw + l.gap)).max(1.) + l.gap
        } else {
            self.pad(n)
        };
        let x0 = offset(position - start as f32, len.saturating_sub(start), count);
        Track {
            left,
            start,
            count,
            cw,
            ch,
            x0,
            banners,
            stack,
        }
    }
}

fn offset(selected: f32, len: usize, cols: usize) -> f32 {
    (selected - if cols > 1 { 1. } else { 0. }).clamp(0., len.saturating_sub(cols) as f32)
}

// Keep the discount and both amounts together. A long regional quote takes
// two baselines in the same 40-pixel band as a single, centered amount.
pub(super) fn quote_line(
    q: Quote<'_>,
    store: Option<Store>,
    width: f32,
    s: f32,
    light: bool,
    cx: &Cx,
) -> Div {
    let fg = if light { NIGHT } else { WHITE };
    let muted = if light { 0x47566b } else { SILVER };
    let gap = 7. * s;
    let mut available = width;
    let mut line = row().h(px(40. * s)).gap(px(gap)).flex_none();
    if let Some(store) = store {
        available -= 18. * s + gap;
        line = line.child(icon(store.icon(), 18. * s, fg));
    }
    if q.sale > 0 {
        let w = if q.sale == 100 { 57. } else { 49. } * s;
        available -= w + gap;
        line = line.child(
            row()
                .flex_none()
                .w(px(w))
                .h(px(24. * s))
                .justify_center()
                .rounded(px(7. * s))
                .bg(rgb(0xb6ed89))
                .child(font(format!("-{}%", q.sale), 14. * s, BOLD, NIGHT)),
        );
    }
    let current = short_cost(match q.current {
        "" | "Уточнить" | "Уточнить цену" => "Цена уточняется",
        p => p,
    });
    let cw = text_width(&current, 17. * s, BOLD, cx);
    let fit = |w: f32| (available / w).clamp(0.01, 1.);
    let amount = font(current, 17. * s * fit(cw), BOLD, fg)
        .flex_none()
        .line_height(px(21. * s));
    if let Some(previous) = q.previous {
        let old = short_cost(previous);
        let ow = text_width(&old, 14. * s, REG, cx);
        let was = font(old, 14. * s * fit(ow), REG, muted)
            .flex_none()
            .line_height(px(18. * s))
            .line_through();
        if ow + gap + cw > available {
            return line.child(div().flex().flex_col().items_start().child(was).child(amount));
        }
        line = line.child(was);
    }
    line.child(amount)
}

impl Launcher {
    pub(super) fn couch_store_origin(&self, l: Layout) -> Option<StoreOrigin> {
        let state = &self.rt.couch;
        let (row, col) = state.shelf()?;
        let f = StoreLayout::new(l);
        let l = f.l;
        let open = state.store_slide.as_ref().map_or(1., |slide| slide.open);
        let track = f.track(&state.shelves[row], row, state.shelf_col, open);
        let scroll = state
            .shelf_scroll
            .clamp(0., state.shelves.len().saturating_sub(2) as f32);
        let y = (61. + SECTIONS * open) * l.scale
            + StoreLayout::travel(l) * (1. - open)
            + (row as f32 - scroll) * f.pitch
            + if row == 0 {
                0.
            } else {
                f.body_height(open) - f.body_height(1.)
            };
        let r = 13. * l.scale;
        if col < track.start {
            let pad = f.pad(row);
            return Some(StoreOrigin {
                frame: [pad, y, track.left - pad - l.gap, f.body_height(open), r],
                kind: Hero,
            });
        }
        if track.stack {
            let [pad, w, h, r] = track.deal_thumb(l.scale);
            return Some(StoreOrigin {
                frame: [track.left + pad, y + track.deal_y(col, l.scale) + pad, w, h, r],
                kind: Small,
            });
        }
        let x = track.left + ((col - track.start) as f32 - track.x0) * (track.cw + l.gap);
        Some(StoreOrigin {
            frame: [x, y, track.cw, track.ch, r],
            kind: if track.banners {
                art::Kind::Feature
            } else {
                Cover
            },
        })
    }

    pub(super) fn tv_quote<'a>(&'a self, listing: &'a Listing) -> Quote<'a> {
        let missing = Quote { current: "Уточнить цену", previous: None, sale: 0 };
        let Some(page) = self.rt.shop.as_ref().filter(|_| listing.available(self)) else {
            return missing;
        };
        let offer = &listing.offer;
        if listing.store() == Store::Steam {
            let price = self.steam_price(offer.id, Some(&offer.cost));
            return bound_quote(self, page, offer, false, price);
        }
        let Some((price, sale)) = listing.epic_quote(self) else {
            return if self.updating_epic_prices() {
                Quote { current: "Обновляем цену…", ..missing }
            } else {
                missing
            };
        };
        let mut q = bound_quote(self, page, offer, true, price);
        // The same Epic edition may have moved or changed discount since
        // this tile was built. Never restore an expired or stale badge.
        if q.sale != sale {
            q.sale = sale;
            q.previous = None;
        }
        q
    }

    pub(super) fn tv_product_quote<'a>(
        &'a self,
        i: usize,
        store: Store,
        current: &'a str,
    ) -> Quote<'a> {
        let quote = self.product_deal(i, store, current);
        let resolved = if store == Store::Epic {
            self.epic_product_quote(&self.games[i].title, self.epic_product_slug(i)).is_some()
        } else {
            self.rt.product_data.get(&self.stores(i).0).is_some_and(|d| !d.editions.is_empty())
        };
        if quote.sale > 0 || resolved || !self.region.includes(store) {
            return quote;
        }
        if let Some(listing) = self.rt.couch.card.as_ref()
            .filter(|card| card.index == i)
            .and_then(ProductCard::store_listing)
            .filter(|listing| listing.store() == store)
        {
            let quote = self.tv_quote(listing);
            if quote.current == current && quote.sale > 0 {
                return quote;
            }
        }
        quote
    }

    pub(super) fn tv_offer_price(&self, listing: &Listing, width: f32, s: f32, cx: &Cx) -> Div {
        rect(0., 0., width, 40. * s)
            .child(quote_line(self.tv_quote(listing), None, width, s, false, cx))
    }

    pub(super) fn tv_poster(&self, listing: &Listing, w: f32, h: f32, r: f32, s: f32) -> Div {
        let offer = &listing.offer;
        let mut tile = rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(rgb(0x232834));
        // A poster key can exist before the publisher has supplied a file.
        // Keep the entire landscape capsule and a readable title in that case.
        let name = offer.name.clone();
        let fallback = offer.cover;
        let capsule = move || {
            rect(0., 0., w, h)
                .rounded(px(r))
                .overflow_hidden()
                .child(fade(w, h, 140., 0x40668ba0, 0x101217ee, 0.95).rounded(px(r)))
                .child(
                    picture(fallback, Small, (w - 12. * s).max(1.), h * 0.5, 6. * s)
                        .with_fallback(move || {
                            glyph(w * 0.5 - 22. * s, h * 0.25, "game", 32. * s, ICE)
                                .into_any_element()
                        })
                        .absolute()
                        .left(px(6. * s))
                        .top(px(h * 0.1))
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    label(
                        8. * s,
                        h * 0.68,
                        w - 16. * s,
                        name.clone(),
                        16. * s,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Center),
                )
                .into_any_element()
        };
        tile = if let Some(key) = offer.poster {
            tile.child(
                picture(key, Cover, w, h, r)
                    .with_loading(move || {
                        fade(w, h, 140., 0x40668b60, 0x101217ee, 0.95)
                            .rounded(px(r))
                            .into_any_element()
                    })
                    .with_fallback(capsule),
            )
        } else {
            tile.child(capsule())
        };
        tile.child(cover_outline(w, h, r))
    }

    pub(super) fn tv_banner(
        &self,
        listing: &Listing,
        w: f32,
        h: f32,
        r: f32,
        s: f32,
        lead: bool,
        cx: &Cx,
    ) -> Div {
        self.store_banner(listing, w, h, r, s, lead, 1., cx)
    }

    fn tv_offer_blurb(&self, listing: &Listing) -> String {
        let offer = &listing.offer;
        self.offer_description(offer, listing.store() == Store::Epic)
            .filter(|text| !text.trim().is_empty())
            .map_or_else(|| offer_summary(offer), str::to_owned)
    }

    fn tv_deal_subtitle(&self, listing: &Listing, width: f32, s: f32, cx: &Cx) -> String {
        let mut genres = offer_genres(&listing.offer);
        while text_width(&genres, 15. * s, MED, cx) > width {
            let Some(end) = genres.rfind("  ·  ") else { break };
            genres.truncate(end);
        }
        if !genres.is_empty() {
            return genres;
        }
        let summary = self.tv_offer_blurb(listing);
        if summary.is_empty() {
            return listing.store().label().to_owned();
        }
        product_page::summary_lines(&summary, width / s, 1, cx).0
    }

    fn store_banner(
        &self,
        listing: &Listing,
        w: f32,
        h: f32,
        r: f32,
        s: f32,
        lead: bool,
        detail: f32,
        cx: &Cx,
    ) -> Div {
        let offer = &listing.offer;
        let key = offer.poster.unwrap_or(offer.cover);
        let fallback = offer.cover;
        let large = !lead && w >= 460. * s;
        let single = large && w > 800. * s;
        let inset = (if lead || large { 28. } else { 21. } * s).min(w * 0.1);
        let logo_w = w * 0.55;
        let logo_h = h * 0.42;
        let mark = rect(inset, h * 0.265, logo_w, logo_h);
        let dark = lead && art::dark_logo(key);
        let heading = if lead {
            mark.child(shelf::couch_mark(Some(key), &offer.name, logo_w, logo_h, s))
        } else if large {
            let summary = self.tv_offer_blurb(listing);
            let text_w = (w - inset * 2.).min(575. * s);
            let limit = if single { 3 } else { 2 };
            let (summary, lines, _) = product_page::summary_lines(&summary, text_w / s, limit, cx);
            let body_y = h - (67. + lines as f32 * 22.) * s;
            let title_size = (if single { 34. } else { 29. }) * s;
            let natural = text_width(&offer.name, title_size, BOLD, cx);
            let size = (title_size * (text_w / natural).min(1.)).max(21. * s);
            rect(0., 0., w, h)
                .child(label(inset, body_y - 27. * s, text_w, offer.name.clone(), size, BOLD, WHITE))
                .when(lines != 0, |content| {
                    content.child(
                        rect(inset, body_y, text_w, 22. * lines as f32 * s)
                            .overflow_hidden()
                            .text_size(px(16. * s))
                            .line_height(px(22. * s))
                            .line_clamp(lines)
                            .text_color(rgb(0xe4e9f2))
                            .child(display_text(summary)),
                    )
                })
        } else {
            // A wordmark can be absent, transparent, or unreadable at TV
            // distance. Always typeset the name above the price on short cards.
            let size = ((w - 2. * inset) / (offer.name.chars().count().max(1) as f32 * 0.56))
                .clamp(18. * s, 25. * s);
            label(
                inset,
                h - 78. * s,
                w - inset * 2.,
                offer.name.clone(),
                size,
                BOLD,
                WHITE,
            )
        };
        let price_s = s * if lead || large { 1.24 } else { 1.04 };
        let price_w = w - inset * 2.;
        let tile = rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(rgb(0x202632))
            .child(
                picture(key, if lead || single { Hero } else { art::Kind::Feature }, w, h, r).with_fallback(
                    move || {
                        picture(fallback, Small, w, h, r)
                            .with_fallback(move || {
                                fade(w, h, 125., 0x426e9bff, 0x27253fff, 0.95)
                                    .rounded(px(r))
                                    .into_any_element()
                            })
                            .into_any_element()
                    },
                ),
            )
            .child(
                fade(
                    w,
                    h,
                    90.,
                    if dark { 0x080b1212 } else if large { 0x080b12eb } else { 0x080b12bc },
                    0x080b1200,
                    0.8,
                )
                .rounded(px(r)),
            )
            .child(
                fade(
                    w,
                    h,
                    0.,
                    0x080b12fa,
                    0x080b1200,
                    if lead { 0.74 } else { 0.92 },
                )
                .rounded(px(r)),
            )
            .child(heading.opacity(detail))
            .child(
                rect(inset, h - 61. * s, price_w, 40. * price_s)
                    .child(quote_line(
                        self.tv_quote(listing),
                        Some(listing.store()),
                        price_w,
                        price_s,
                        false,
                        cx,
                    ))
                    .opacity(detail),
            );
        tile.child(cover_outline(w, h, r))
    }

    pub(super) fn deal_thumbnail(&self, listing: &Listing, w: f32, h: f32, r: f32) -> Div {
        let cover = listing.offer.cover;
        let key = listing.offer.poster.unwrap_or(cover);
        rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(rgb(0x273340))
            .child(picture(cover, Small, w, h, r).with_fallback(move || {
                picture(key, art::Kind::Feature, w, h, r).into_any_element()
            }))
    }

    fn tv_store_sections(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let s = l.scale;
        let h = 40. * s;
        let filter_w = 222. * s;
        let left = l.pad + filter_w + l.gap;
        let width = (l.w - left - l.pad).max(1.);
        let button = control(
            "tv-store-sections",
            rect(l.pad, 0., filter_w, h)
                .rounded(px(h * 0.5))
                .bg(rgba(0xffffff17))
                .border_1()
                .border_color(rgba(0xffffff26))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(11. * s))
                .child(icon("filter", 18. * s, ICE))
                .child(font("Фильтры и жанры", 17. * s, MED, WHITE)),
            Press::Button(Pad::Y),
            cx,
        );
        // The highlight follows the same interpolated position as the rows.
        // A keyboard or pad can jump to any section via the same filter sheet.
        let gutter = 13. * s;
        let spans: Vec<_> = state.shelves.iter()
            .map(|section| text_width(section.title, 17. * s, MED, cx) + gutter * 2.)
            .collect();
        let gap = 7. * s;
        let mut total = 0.;
        let mut center = 0.;
        for (i, &w) in spans.iter().enumerate() {
            let t = (1. - (i as f32 - state.shelf_scroll).abs()).max(0.);
            center += t * (total + w * 0.5);
            total += w + gap;
        }
        let mut rail = rect(left, 0., width, h).overflow_hidden();
        let mut x = -(center - width * 0.5).clamp(0., (total - gap - width).max(0.));
        for (i, (section, w)) in state.shelves.iter().zip(spans).enumerate() {
            let title = section.title;
            if x >= width {
                break;
            }
            // Fade only in the pill's padding, before a glyph is clipped.
            let clipped = (-x).max(x + w - width).max(0.);
            if clipped < gutter {
                let t = (1. - (i as f32 - state.shelf_scroll).abs()).max(0.);
                let visible = motion::smooth(1. - clipped / gutter);
                rail = rail.child(
                    rect(x, 0., w, h)
                        .id(ElementId::Name(title.into()))
                        .cursor_pointer()
                        .rounded(px(h * 0.5))
                        .opacity(visible)
                        .hover(|style| style.bg(rgba(0xffffff10)))
                        .child(
                            rect(0., 0., w, h)
                                .rounded(px(h * 0.5))
                                .bg(rgba(0xb9dbff35))
                                .opacity(t),
                        )
                        .child(
                            label(0., h * 0.5, w, title, 17. * s, MED, WHITE)
                                .text_align(TextAlign::Center)
                                .opacity(0.76 + 0.24 * t),
                        )
                        .on_click(cx.listener(move |a, _, _, cx| {
                            cx.stop_propagation();
                            a.couch_gesture(None, |app| app.couch_store_section(title, cx));
                        })),
                );
            }
            x += w + gap;
        }
        rect(0., 14. * s, l.w, h).child(button).child(rail)
    }

    pub(super) fn couch_storefront(&self, l: Layout, open: f32, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let s = l.scale;
        let f = StoreLayout::new(l);
        let width = l.w - 2. * l.pad;
        let nav = if state.shelves.is_empty() {
            0.
        } else {
            SECTIONS * s * open
        };
        let h = l.h - 77. * s - nav;
        let mut body = rect(0., nav, l.w, h).overflow_hidden();
        let top = 14. * s + StoreLayout::travel(l) * (1. - open);
        let Some(first) = state.shelves.first() else {
            if state.tab == Tab::Store {
                return body.child(self.couch_empty(l, cx).top(px(l.h * 0.31 + top - 14. * s)));
            }
            let text = if self.rt.shop_refresh {
                "Загружаем предложения…"
            } else {
                "Открыть магазин"
            };
            return body.child(control(
                "tv-store-empty",
                rect(l.pad, top + 47. * s, width, f.body_height(open))
                    .rounded(px(16. * s))
                    .bg(rgba(0xffffff0e))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(15. * s))
                    .child(icon("bag", 32. * s, ICE))
                    .child(font(text, 22. * s, MED, WHITE)),
                self.select_entry(state.index(), &Entry::Shortcut(Tab::Store)),
                cx,
            ));
        };
        let returning = state.store_slide.as_ref().and_then(|slide| slide.returning);
        let cursor = state.shelf().or(returning);
        let (row, col) = cursor.unwrap_or_default();
        let scroll = if cursor.is_some() {
            state
                .shelf_scroll
                .clamp(0., state.shelves.len().saturating_sub(2) as f32)
        } else {
            0.
        };
        // B can return from arbitrarily deep in the catalog. Move just the
        // visible rows down and reveal Home above, without racing through intervening games.
        let deep = state.deep_store_return();
        let y0 = if deep {
            14. * s + l.h * (1. - open)
        } else {
            top
        };
        if deep {
            let y = 14. * s + StoreLayout::travel(l) - l.h * open;
            body = body.child(
                self.tv_store_row(f, first, 0, 0., None, 0., cx)
                    .id("tv-store-return-preview")
                    .top(px(y)),
            );
        }
        let mix = if deep { 1. } else { open };
        let first_visible = scroll.floor() as usize;
        let visible = 2 + usize::from(scroll.fract() > 0.);
        let mut bottom_mask = None;
        for (n, shelf) in state
            .shelves
            .iter()
            .enumerate()
            .skip(first_visible)
            .take(visible)
        {
            let y = y0
                + (n as f32 - scroll) * f.pitch
                + if n > 0 {
                    f.body_height(mix) - f.body_height(1.)
                } else {
                    0.
                };
            if y >= h || (n > 0 && open == 0.) {
                break;
            }
            let active = (row == n && cursor.is_some()).then_some(col);
            let mut position = if active.is_some() {
                state.shelf_col
            } else {
                shelf.selected as f32
            };
            if n == 0 && cursor.is_none() {
                position = 0.;
            }
            let strip = self.tv_store_row(f, shelf, n, position, active, mix, cx);
            let clipped = y + 47. * s + f.body_height(mix) - h;
            if clipped > 0. {
                // Never dim the previous price line as a new row starts to enter.
                bottom_mask = Some(((h - y).min(72. * s), (clipped / (18. * s)).min(1.)));
            }
            body = body.child(strip.top(px(y)));
        }
        if let Some((depth, opacity)) = bottom_mask {
            body = body.child(shelf::bottom_fade(l.w, depth + 2., h - depth).opacity(opacity));
        }
        let mut scene = rect(0., 0., l.w, h + nav).overflow_hidden().child(body);
        if open > 0.5 {
            scene = scene.child(
                self.tv_store_sections(l, cx)
                    .top(px(y0 + nav - SECTIONS * s))
                    .opacity(2. * open - 1.),
            );
        }
        scene
    }

    fn tv_store_row(
        &self,
        f: StoreLayout,
        shelf: &StoreShelf,
        n: usize,
        position: f32,
        selected: Option<usize>,
        open: f32,
        cx: &mut Cx,
    ) -> Div {
        let l = f.l;
        let s = l.scale;
        let pad = f.pad(n);
        let width = l.w - 2. * pad;
        let track = f.track(shelf, n, position, open);
        let Track {
            left,
            start,
            count,
            cw,
            ch,
            x0,
            banners,
            stack,
        } = track;
        let feature = n == 0;
        let h = f.body_height(open);
        let y = 47. * s;
        let r = 13. * s;
        let state = &self.rt.couch;
        let focus = |i| {
            let before = state.previous == shelf.start + i && state.tab == Tab::Store;
            let after = selected == Some(i);
            open * match (before, after) {
                (true, false) => 1. - state.progress,
                (false, true) => state.progress,
                (true, true) => 1.,
                _ => 0.,
            }
        };
        let mut strip = rect(0., 0., l.w, y + h).child(label(
            pad,
            19. * s,
            width * 0.67,
            shelf.title,
            25. * s,
            MED,
            WHITE,
        ));
        if feature && open < 0.5 {
            strip = strip.child(
                rect(l.pad + width * 0.65, 0., width * 0.35, 40. * s)
                    .opacity(1. - 2. * open)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(hint(
                        Pad::Down,
                        "Открыть магазин",
                        self.couch_hints(),
                        s,
                        false,
                        cx,
                    )),
            );
        }
        if start > 0 {
            let Some(lead) = shelf.items.first() else {
                return strip;
            };
            let lead_w = left - pad - l.gap;
            let mut tile = rect(pad, y, lead_w, h);
            let t = focus(0);
            if t > 0. {
                tile = tile.child(glow(lead_w, h, r, s).opacity(t));
            }
            tile = tile.child(self.tv_banner(lead, lead_w, h, r, s, true, cx));
            strip = strip.child(control(
                if feature { "tv-store-lead" } else { "tv-deal-lead" },
                tile,
                Press::Shelf(n, 0, Rc::clone(lead)),
                cx,
            ));
        }
        if count == 0 {
            return strip;
        }
        if stack {
            let [inset, tw, th, tr] = track.deal_thumb(s);
            let text_x = inset + tw + 16. * s;
            let text_w = cw - text_x - 14. * s;
            let price_w = (text_w * 0.47).clamp(138. * s, 183. * s);
            let price_x = text_x + text_w - price_w;
            let meta_w = text_w - price_w - 32. * s;
            let meta_y = ch * 0.5 + 15. * s;
            let bleed = 7. * s;
            let mut list = rect(left - bleed, y - bleed, cw + 2. * bleed, h + 2. * bleed)
                .overflow_hidden();
            for (i, listing) in shelf.items.iter().enumerate()
                .skip(start + x0.floor() as usize).take(count + 1)
            {
                let dy = track.deal_y(i, s);
                let visible = ((h - dy).min(ch + dy) / ch).clamp(0., 1.);
                if visible <= 0. {
                    continue;
                }
                let t = focus(i);
                let metadata = self.tv_deal_subtitle(listing, meta_w, s, cx);
                let price = quote_line(self.tv_quote(listing), None, price_w, 0.92 * s, false, cx)
                    .w(px(price_w))
                    .justify_end();
                let tile = rect(bleed, bleed + dy, cw, ch)
                    .opacity(visible)
                    .when(t > 0., |tile| tile.child(glow(cw, ch, r, s).opacity(t)))
                    .child(rect(0., 0., cw, ch)
                        .rounded(px(r))
                        .bg(rgb(if selected == Some(i) { 0x273446 } else { 0x1b2029 })))
                    .child(self.deal_thumbnail(listing, tw, th, tr)
                        .left(px(inset))
                        .top(px(inset)))
                    .child(label(text_x, ch * 0.5 - 18. * s, text_w,
                        listing.offer.name.clone(), 21. * s, BOLD, WHITE))
                    .child(glyph(text_x, meta_y, listing.store().icon(), 17. * s, SILVER))
                    .child(label(text_x + 23. * s, meta_y, meta_w,
                        metadata, 15. * s, MED, SILVER))
                    .child(rect(price_x, meta_y - 18.4 * s, price_w, 36.8 * s).child(price));
                list = if visible < 0.5 {
                    list.child(tile)
                } else {
                    list.child(control(
                        format!("tv-store-{n}-{i}"),
                        tile,
                        Press::Shelf(n, i, Rc::clone(listing)),
                        cx,
                    ))
                };
            }
            return strip.child(list);
        }
        let first = (x0.floor() as usize).saturating_sub(1) + start;
        let reach = if feature {
            l.pad
        } else {
            (pad * 0.72).min(78. * s).min(cw * 0.7)
        };
        let right = l.w - pad;
        let inset = if feature { l.gap * 0.5 } else { reach };
        let rail_w = right - left + inset + reach;
        let mut rail = rect(left - inset, 0., rail_w, y + h + 14. * s).overflow_hidden();
        for (i, listing) in shelf.items.iter().enumerate().skip(first).take(count + 3) {
            let x = inset + ((i - start) as f32 - x0) * (cw + l.gap);
            if x + cw <= 0. || x >= rail_w {
                continue;
            }
            let edge = Edge::new(x, cw, inset, rail_w - reach, inset, reach);
            let detail = edge.detail(cw);
            let active = selected == Some(i);
            let mut tile = rect(0., 0., cw, h);
            let t = focus(i);
            if t > 0. {
                tile = tile.child(glow(cw, ch, r, s).opacity(t * detail));
            }
            if banners {
                tile = tile.child(self.store_banner(listing, cw, ch, r, s, false, detail, cx));
            } else {
                tile = tile
                    .child(self.tv_poster(listing, cw, ch, r, s))
                    .child(glyph(0., ch + 18. * s, listing.store().icon(), 16. * s, SILVER)
                        .opacity(detail))
                    .child(
                        label(
                            22. * s,
                            ch + 18. * s,
                            cw - 22. * s,
                            listing.offer.name.clone(),
                            16. * s,
                            MED,
                            if active { WHITE } else { SILVER },
                        )
                        .opacity(detail),
                    )
                    .child(
                        self.tv_offer_price(listing, cw, s * 0.94, cx)
                            .top(px(ch + 29. * s))
                            .opacity(detail),
                    );
            }
            let opacity = 1. - 0.08 * (open - t);
            let frame = rect(x, y, cw, h)
                .child(tile.opacity(opacity))
                .children(edge.mask(cw, ch, r));
            rail = if detail < 0.5 {
                rail.child(frame)
            } else {
                rail.child(control(
                    format!("tv-store-{n}-{i}"),
                    frame,
                    Press::Shelf(n, i, Rc::clone(listing)),
                    cx,
                ))
            };
        }
        strip.child(rail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[gpui::test]
    fn replacing_the_lead_between_mouse_down_and_up_cancels_the_click(cx: &mut TestAppContext) {
        use gpui::{point, size, Modifiers, MouseButton::Left};
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a.region = library::Region::default();
            a.preview_storefront();
            a.begin_couch(cx);
            a.couch_tab(Tab::Store, cx);
            a.rt.couch.store_slide = None;
            a
        });
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.run_until_parked();
        let center = app.read_with(ui, |a, _| {
            let layout = Layout::new(1280., 720., Tab::Store);
            let [x, y, w, h, _] = a.couch_store_origin(layout).unwrap().frame;
            point(px(x + w * 0.5), px(y + h * 0.5))
        });
        ui.simulate_mouse_down(center, Left, Modifiers::default());
        let replacement = app.update(ui, |a, cx| {
            let state = &mut a.rt.couch;
            state.shelves[0].items.swap(0, 1);
            state.rows.swap(0, 1);
            cx.notify();
            state.shelves[0].items[0].control_key()
        });
        ui.run_until_parked();
        ui.simulate_mouse_up(center, Left, Modifiers::default());
        assert!(app.read_with(ui, |a, _| a.rt.couch.card.is_none()));
        ui.simulate_click(center, Modifiers::default());
        app.read_with(ui, |a, _| {
            let listing = a.rt.couch.card.as_ref().unwrap().store_listing().unwrap();
            assert_eq!(listing.control_key(), replacement);
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn store_origins_remain_inside_the_rails_including_the_last_row(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.region = library::Region::default();
            a.preview_storefront();
            a.begin_couch(cx);
            a.couch_tab(Tab::Store, cx);
            a.rt.couch.store_slide = None;
            let l = Layout::new(1920., 1080., Tab::Store);
            let rows = a.rt.couch.shelves.len();
            assert!(rows >= 3);
            for n in 0..rows {
                let shelf = &a.rt.couch.shelves[n];
                let len = shelf.items.len();
                let title = shelf.title;
                a.couch_store_section(title, cx);
                for col in 0..len {
                    if col > 0 {
                        a.couch_input(Pad::Right, cx);
                    }
                    assert_eq!(a.rt.couch.shelf(), Some((n, col)));
                    a.rt.couch.shelf_scroll = n as f32;
                    a.rt.couch.shelf_col = col as f32;
                    let origin = a.couch_store_origin(l).unwrap();
                    if a.rt.couch.shelves[n].deal_stack() {
                        assert!(origin.kind == if col == 0 { Hero } else { Small });
                    }
                    let [x, y, w, h, r] = origin.frame;
                    let pad = StoreLayout::new(l).pad(n);
                    assert!(x >= pad - 0.1 && x + w <= l.w - pad + 0.1);
                    assert!(y > SECTIONS * l.scale && y + h <= l.h - 77. * l.scale);
                    assert!(w.min(h) > r * 2.);
                }
            }
        });
    }

    #[gpui::test]
    fn tv_descriptions_follow_the_seller_even_for_a_shared_numeric_id(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::default();
            a.preview_storefront();
            let page = a.rt.shop.as_ref().unwrap();
            let mut offer = page.epic_sales[1].offer.clone();
            offer.id = 1;
            offer.epic = true;
            offer.intro.clear();
            offer.tags.clear();
            let steam = Listing::from_shop(offer.clone(), studio::Product::Steam(1), page).unwrap();
            let epic = Listing::from_shop(offer, studio::Product::Epic(1), page).unwrap();
            a.rt.product_data.insert(1, std::sync::Arc::new(crate::product_data::Details {
                summary: "Steam description".to_owned(),
                ..Default::default()
            }));
            assert_eq!(a.tv_offer_blurb(&steam), "Steam description");
            assert!(a.tv_offer_blurb(&epic).is_empty());
        });
    }

    #[gpui::test]
    fn recommendations_fill_the_row_until_there_are_enough_to_scroll(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::default();
            a.preview_storefront();
            let page = a.rt.shop.as_ref().unwrap();
            let offer = page.sale.first().unwrap();
            let item = Rc::new(
                Listing::from_shop(offer.clone(), studio::Product::Steam(offer.id), page).unwrap()
            );
            for (w, h) in [(900., 540.), (1920., 1080.), (3440., 1440.)] {
                let f = StoreLayout::new(Layout::new(w, h, Tab::Store));
                for len in 1..=5 {
                    let shelf = StoreShelf {
                        title: "Стоит попробовать",
                        banners: true,
                        start: 0,
                        selected: 0,
                        items: vec![Rc::clone(&item); len],
                    };
                    for row in [0, 1] {
                        let t = f.track(&shelf, row, (len - 1) as f32, 1.);
                        assert!(t.banners && !t.stack && t.start == 0);
                        assert_eq!(t.count == len, len <= 2);
                        assert_eq!(t.x0, (len - t.count) as f32);
                        if len <= 2 {
                            assert!(t.cw >= 460. * f.l.scale);
                        }
                        let end = t.left + (t.cw + f.l.gap) * t.count as f32 - f.l.gap;
                        assert!((end - (w - f.pad(row))).abs() < 0.1);
                    }
                }
            }
        });
    }

    #[gpui::test]
    fn deal_stack_keeps_a_single_lead_and_every_selected_thumb_in_bounds(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::default();
            a.preview_storefront();
            let page = a.rt.shop.as_ref().unwrap();
            let offer = page.sale.first().unwrap();
            let item = Rc::new(
                Listing::from_shop(offer.clone(), studio::Product::Steam(offer.id), page).unwrap()
            );
            for (w, h) in [(900., 540.), (1280., 720.), (1920., 1080.), (3440., 1440.)] {
                let f = StoreLayout::new(Layout::new(w, h, Tab::Store));
                let s = f.l.scale;
                for len in [3, 4, 16] {
                    let shelf = StoreShelf {
                        title: "Большие скидки",
                        banners: true,
                        start: 0,
                        selected: 0,
                        items: vec![Rc::clone(&item); len],
                    };
                    for row in [0, 1] {
                        let pad = f.pad(row);
                        let mut x = None;
                        for col in 1..len {
                            let t = f.track(&shelf, row, col as f32, 1.);
                            assert!(t.stack && t.start == 1 && t.count <= 3);
                            assert!(t.left - pad - f.l.gap > t.cw);
                            assert_eq!(*x.get_or_insert(t.left), t.left);
                            assert!((t.left + t.cw - (w - pad)).abs() < 0.1);
                            let y = t.deal_y(col, s);
                            assert!(y >= 0. && y + t.ch <= f.body_height(1.) + 0.1);
                            let [inset, tw, th, _] = t.deal_thumb(s);
                            assert!(tw + inset + 250. * s < t.cw);
                            assert!(th > 47. * s && th + inset * 2. <= t.ch + 0.1);
                        }
                    }
                }
            }
        });
    }

    #[gpui::test]
    fn new_steam_quote_removes_both_the_discount_and_the_previous_price(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::default();
            a.preview_storefront();
            let page = a.rt.shop.as_ref().unwrap();
            let offer = page
                .sale
                .iter()
                .find(|o| (1..100).contains(&o.sale))
                .unwrap();
            let id = offer.id;
            let listing =
                Listing::from_shop(offer.clone(), studio::Product::Steam(id), page).unwrap();
            let q = a.tv_quote(&listing);
            assert_eq!(q.sale, offer.sale);
            assert_eq!(q.previous, page.steam_original.get(&id).map(String::as_str));
            assert!(q.previous.is_some());
            let i = a.games.iter().position(|g| g.steam == id).unwrap();
            let product = a.tv_product_quote(i, Store::Steam, q.current);
            assert_eq!((product.sale, product.previous), (q.sale, q.previous));
            let old = a.rt.shop.as_mut().unwrap().steam_original.remove(&id).unwrap();
            let q = a.tv_quote(&listing);
            assert_eq!(q.sale, listing.offer.sale);
            assert!(q.previous.is_none());
            a.rt.shop.as_mut().unwrap().steam_original.insert(id, old);
            a.rt.prices.insert((id, a.region), Some("41 USD".into()));
            let q = a.tv_quote(&listing);
            assert_eq!(q.current, "41 USD");
            assert_eq!(q.sale, 0);
            assert!(q.previous.is_none());
            let product = a.tv_product_quote(i, Store::Steam, q.current);
            assert!(product.sale == 0 && product.previous.is_none());
        });
    }

    #[test]
    fn overflow_shades_only_the_unfocused_edge_and_releases_the_price() {
        let edge = |x| Edge::new(x, 100., 40., 380., 40., 40.);
        for x in [40., 160., 280.] {
            assert_eq!(edge(x).detail(100.), 1.);
            assert!(edge(x).mask(100., 150., 8.).is_none());
        }
        let mut previous = 1.;
        for d in 1..=125 {
            let a = edge(40. - d as f32);
            let b = edge(280. + d as f32);
            assert!(a.left && !b.left);
            assert!(a.mask(100., 150., 8.).is_some());
            assert_eq!(a.spill, b.spill);
            let opacity = a.detail(100.);
            assert!(opacity <= previous && previous - opacity < 0.04);
            previous = opacity;
        }
        assert_eq!(previous, 0.);
    }

    #[::core::prelude::v1::test]
    fn two_complete_store_shelves_fit_above_the_controls() {
        for (w, h) in [
            (900., 540.),
            (1280., 720.),
            (1920., 1080.),
            (2560., 1440.),
            (2560., 1080.),
            (3840., 2160.),
        ] {
            let l = Layout::new(w, h, Tab::Store);
            let f = StoreLayout::new(l);
            assert_eq!(f.pad(0), l.pad);
            assert!(f.pad(1) > l.pad);
            assert_eq!(f.pad(1), f.pad(2));
            assert_eq!(f.pad(1), l.product_column(false).pad);
            let bottom =
                (14. + SECTIONS) * l.scale + f.pitch + 47. * l.scale + f.height + CAPTION * l.scale;
            assert!(bottom < h - 77. * l.scale);
            assert!((f.height - 1.5 * f.width).abs() < 0.1);
            let mut last_top = h;
            for frame in 0..=20 {
                let open = frame as f32 / 20.;
                let top =
                    (14. + SECTIONS * open) * l.scale + StoreLayout::travel(f.l) * (1. - open);
                let bottom = top + 47. * l.scale + f.body_height(open);
                assert!(top < last_top && bottom <= h - 77. * l.scale);
                let side = (f.body_height(open) - CAPTION * l.scale) / 1.5;
                let lead = w - l.pad * 2. - f.feature_cols as f32 * (side + l.gap);
                assert!(lead > w * 0.3);
                last_top = top;
            }
            for len in [1, f.cols, f.cols + 1, 150] {
                for col in 0..len {
                    let offset = offset(col as f32, len, f.cols);
                    let x = f.pad(1) + (col as f32 - offset) * (f.width + l.gap);
                    assert!(x >= f.pad(1) && x + f.width <= w - f.pad(1) + 0.1);
                }
            }
        }
    }
}
