use super::pages::money;
use super::*;
use fixtures::OFFERS;
use gpui::StyledImage;
use library::network::{Offer, Storefront};
type Deal = (bool, bool, Offer, A);
#[derive(Default)]
struct WarmArt {
    queued: std::collections::VecDeque<(&'static str, art::Kind)>,
    requested: std::collections::HashSet<(&'static str, art::Kind)>,
}
impl WarmArt {
    fn add(&mut self, key: &'static str, kind: art::Kind) {
        if self.requested.insert((key, kind)) {
            self.queued.push_back((key, kind));
        }
    }
}
// Rebuild the ranking only on store, library or filter changes.
pub(crate) struct ShopIndex {
    topics: Vec<Topic>,
    warm: std::cell::RefCell<WarmArt>,
    hidden: std::collections::HashSet<u32>,
    deals: Vec<Deal>,
    featured_sales: Vec<usize>,
    biggest_cut: u32,
    epic_deal: Option<usize>,
    pool: Vec<Offer>,
    personal: Vec<usize>,
    keys: Vec<(String, u64)>,
    reserved: std::collections::HashSet<u32>,
    labels: std::collections::HashMap<u32, String>,
}

fn deal_page_size(w: f32) -> usize {
    if w >= 1110. {
        5
    } else {
        4
    }
}
fn deal_offset(len: usize, size: usize, page: usize) -> usize {
    page.min(len.saturating_sub(1) / size) * size
}
// Distribute the remainder between pages so the last slide also gets a feature.
fn deal_range(page: usize, pages: usize, len: usize) -> std::ops::Range<usize> {
    (page * len).div_ceil(pages)..((page + 1) * len).div_ceil(pages)
}
const GENRES: [&str; 6] = [
    "Все жанры",
    "Шутеры",
    "RPG",
    "Приключения",
    "Хоррор",
    "Инди",
];
fn genre(g: &Game) -> usize {
    match g.key {
        "cs2" | "arc" | "finals" | "overwatch" | "apex" | "deadlock" => 1,
        "witcher" | "cyberpunk" | "elden-ring" | "kcd" | "hogwarts" => 2,
        "gta" | "rdr2" | "mafia" | "tsushima" | "rust" => 3,
        "forest" | "outlast" | "dbd" | "aw2" | "alan-wake" | "dying-light" => 4,
        "hades" | "hollow-knight" => 5,
        _ => g
            .tags
            .iter()
            .find_map(|t| {
                Some(match t {
                    1663 | 1774 | 3814 | 620519 => 1,
                    122 | 4231 | 4434 => 2,
                    21 | 1695 | 1742 => 3,
                    1667 | 3978 | 1721 | 4026 => 4,
                    492 => 5,
                    _ => return None,
                })
            })
            .unwrap_or(0),
    }
}
pub(super) fn similarity(a: &Game, b: &Game) -> f32 {
    if a.uid == b.uid || (a.steam != 0 && a.steam == b.steam) {
        return 0.;
    }
    // Broad store labels such as multiplayer or action aren't enough by themselves.
    let mut matches = 0;
    let mut weight = 0.;
    for (n, t) in a.tags.iter().enumerate() {
        if matches!(
            *t,
            19 | 21 | 4182 | 3859 | 597 | 492 | 113 | 4106 | 1742 | 3839 | 599 | 1775 | 493 | 4136
        ) {
            continue;
        }
        if let Some(m) = b.tags.iter().position(|v| v == t) {
            matches += 1;
            weight += 40. / (4. + (m + n) as f32);
        }
    }
    let family = genre(a);
    let known = family != 0 && family == genre(b);
    let arena = |g: &Game| {
        matches!(g.key, "deadlock" | "overwatch" | "apex" | "finals")
            || g.tags.iter().any(|t| matches!(*t, 620519 | 1718))
    };
    let related = arena(a) && arena(b);
    if !known && !related && matches < 2 {
        return 0.;
    }
    if family == 5 && matches < 2 && !related {
        return 0.;
    }
    weight + if known { 6. } else { 0. } + if related { 14. } else { 0. }
}
// Both edges use the fractional position, including on an interrupted reverse scroll.
fn rank_visibility(lane: f32, columns: usize) -> f32 {
    motion::smooth(((lane + 1.).min(columns as f32 - lane) / 0.84).clamp(0., 1.))
}
#[core::prelude::v1::test]
fn chart_numbers_fade_at_both_ends() {
    assert_eq!(rank_visibility(-1., 3), 0.);
    assert_eq!(rank_visibility(3., 3), 0.);
    for i in 0..3 {
        assert_eq!(rank_visibility(i as f32, 3), 1.);
    }
    for tick in 1..=100 {
        let t = tick as f32 / 100.;
        let alpha = rank_visibility(-t, 3);
        assert!(alpha <= rank_visibility(-t + 0.01, 3) + 0.00001);
        assert!((alpha - rank_visibility(2. + t, 3)).abs() < 0.00001);
    }
}
impl Launcher {
    // Start just one adjacent asset per idle frame, outside layout and paint.
    pub(crate) fn warm_store(&self, w: &mut Window, cx: &mut Cx) {
        if self.page != P::Shop
            || self.editing
            || !self.store_query.is_empty()
            || self.studio.flight.is_some()
            || self.target != self.scroll
            || self.studio.chart_motion.offset != 0.
            || self.studio.deals_motion.offset != 0.
        {
            return;
        }
        let Some(index) = self.rt.shop_index.get() else {
            return;
        };
        let mut warm = index.warm.borrow_mut();
        if let Some(key) = warm.queued.pop_front() {
            let _ = w.get_asset::<art::Art>(&key, cx);
            if !warm.queued.is_empty() {
                w.request_animation_frame();
            }
        }
    }

    pub(super) fn offer_banner(o: &library::network::Offer, w: f32, h: f32) -> Div {
        let cover = o.cover;
        let key = o.poster.unwrap_or(cover);
        let stage = rect(0., 0., w, h)
            .overflow_hidden()
            .rounded(px(14.))
            .bg(rgb(PANEL));
        if o.poster.is_none() || !art::has_logo(key) {
            return stage.child(picture(key, Feature, w, h, 14.));
        }
        // A store capsule and a library background + transparent logo are
        // alternative compositions. Never draw both titles, even during a fade.
        let background = img(move |win: &mut Window, cx: &mut App| {
            let photo = win.use_asset::<art::Art>(&(key, Feature), cx);
            let mark = win.use_asset::<art::Art>(&(key, Logo), cx);
            if matches!(mark, Some(Err(_))) || matches!(photo, Some(Err(_))) {
                return win.use_asset::<art::Art>(&(cover, Feature), cx);
            }
            photo
        });
        let logo = img(move |win: &mut Window, cx: &mut App| {
            if matches!(win.get_asset::<art::Art>(&(key, Feature), cx), Some(Ok(_))) {
                win.use_asset::<art::Art>(&(key, Logo), cx)
            } else {
                None
            }
        });
        let (mw, mh) = (w * 0.64, h * 0.43);
        stage
            .child(
                art::framed(background, w, h, 14.)
                    .absolute()
                    .top_0()
                    .left_0(),
            )
            .child(
                art::framed(logo, mw, mh, 0.)
                    .object_fit(ObjectFit::Contain)
                    .absolute()
                    .left(px((w - mw) * 0.5))
                    .top(px((h - mh) * 0.52)),
            )
    }
    fn price_line(
        &self,
        x: f32,
        mid: f32,
        width: f32,
        o: &library::network::Offer,
        epic_first: bool,
    ) -> Div {
        let steam = if epic_first {
            self.rt
                .shop
                .as_ref()
                .and_then(|p| {
                    p.epic_sales
                        .get(o.id as usize)?
                        .steam
                        .and_then(|id| p.listings().find(|r| r.id == id))
                })
                .map(|s| s.cost.as_str())
        } else {
            Some(o.cost.as_str())
        };
        let epic = if epic_first {
            Some(o.cost.as_str())
        } else {
            self.epic_price(&o.name).or(o.epic.then_some("Уточнить"))
        };
        let mut line = rect(x, mid - 11., width, 22.);
        let count = steam.is_some() as usize + epic.is_some() as usize;
        let slot = (width / count.max(1) as f32).min(145.);
        for (i, (icon, price)) in steam
            .map(|v| ("steam", v))
            .into_iter()
            .chain(epic.map(|v| ("epic", v)))
            .enumerate()
        {
            let at = i as f32 * slot;
            let cost = price
                .replace(".00 ", " ")
                .replace(",00 ", " ")
                .replace(",00₴", " ₴")
                .replace(",00₸", " ₸")
                .replace(".00₴", " ₴")
                .replace("UAH", "₴")
                .replace("KZT", "₸")
                .replace("USD", "$");
            line = line.child(glyph(at, 11., icon, 15., SOFT)).child(label(
                at + 20.,
                11.,
                slot - 21.,
                cost,
                if slot < 101. { 12. } else { 14. },
                MED,
                SOFT,
            ));
        }
        line
    }
    pub(super) fn spotlight_thumbnail(&self, key: u64, game: &Game, w: f32, h: f32, r: f32) -> Div {
        let t = super::motion::smooth(
            self.studio
                .store_reveal
                .get(&key)
                .copied()
                .unwrap_or_default(),
        );
        let title = game.title.clone();
        let fallback = move || {
            label(
                6.,
                h * 0.56,
                w - 12.,
                title.clone(),
                (w * 0.085).clamp(11., 16.),
                BOLD,
                WHITE,
            )
            .text_align(TextAlign::Center)
            .into_any_element()
        };
        let mut layer = rect(0., 0., w, h).rounded(px(r)).overflow_hidden();
        if thumbnail_has_title(game) {
            return layer.child(
                picture(game.key, Small, w, h, r)
                    .with_loading(fallback.clone())
                    .with_fallback(fallback),
            );
        }
        if game.key != "custom" {
            layer = layer.child(picture(game.key, Small, w, h, r));
        }
        let dark = art::dark_logo(game.key);
        let shade = if dark { 0xfffdf248 } else { 0x06060968 };
        layer = layer.child(
            rect(0., 0., w, h)
                .rounded(px(r))
                .bg(rgba(shade))
                .opacity(1. - 0.30 * t),
        );
        if !art::has_logo(game.key) {
            return layer.child(fallback());
        }
        // Use the same cropped, contrast-tested asset as the hero. A fixed
        // contain box keeps the mark centred even before its ratio is known.
        let (mw, mh) = (w * (0.71 + 0.035 * t), h * (0.54 + 0.025 * t));
        layer = layer.child(
            picture(game.key, Logo, mw, mh, 0.)
                .with_loading(fallback.clone())
                .with_fallback(fallback)
                .absolute()
                .left(px((w - mw) * 0.5))
                .top(px((h - mh) * 0.5 + h * (0.045 - 0.045 * t))),
        );
        layer
    }
    pub(super) fn hover_title(&mut self, key: u64, over: bool, cx: &mut Cx) {
        if over {
            self.studio.store_hover = Some(key);
            self.studio.store_reveal.entry(key).or_default();
        } else if self.studio.store_hover == Some(key) {
            self.studio.store_hover = None;
        }
        cx.notify();
    }
    fn recommendations(&self, filter: usize) -> Vec<usize> {
        // Scrolling and hover redraw a page many times between library changes.
        if let Some((page, genre, revision, len, at, ids)) =
            self.rt.recommendations.borrow().as_ref()
        {
            if *page == self.page
                && *genre == filter
                && *revision == self.rt.revision
                && *len == self.games.len()
                && at.elapsed().as_secs() < 10
                && ids.iter().all(|&id| {
                    !self.hidden(&self.games[id])
                        && !self.rt.prefs.private.contains(&self.games[id].uid)
                })
            {
                return ids.clone();
            }
        }
        let mut weights = [0.; 6];
        let context = match self.page {
            P::Game(i) => Some(i),
            _ => None,
        };
        if context.is_none() {
            for g in self.games.iter().filter(|g| self.public_game(g)) {
                let score = (g.time as f32 / 60.).sqrt() + if g.favorite { 6. } else { 0. };
                if genre(g) != 0 {
                    weights[genre(g)] += score;
                }
            }
        }
        let mut interests = std::collections::HashMap::<u32, f32>::new();
        if context.is_none() {
            for g in self
                .games
                .iter()
                .filter(|g| self.public_game(g) && (g.time > 0 || g.favorite))
            {
                for (rank, t) in g.tags.iter().take(10).enumerate() {
                    *interests.entry(*t).or_default() += ((g.time as f32 / 60.).sqrt()
                        + if g.favorite { 5. } else { 0. })
                        / (rank + 1) as f32;
                }
            }
        }
        let mut candidates: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(i, g)| {
                Some(*i) != context
                    && !self.hidden(g)
                    && (genre(g) > 0 || g.owned || !g.tags.is_empty())
                    && !self.rt.prefs.private.contains(&g.uid)
                    && (context.is_some() || self.demo || self.page == P::Shop || g.owned)
                    && (filter == 0 || filter == genre(g))
            })
            .filter_map(|(i, g)| {
                if let Some(id) = context {
                    let relevance = similarity(&self.games[id], g);
                    return (relevance > 0.).then_some((
                        i,
                        relevance
                            + if g.owned { 2. } else { 0. }
                            + self.players(g).count().min(3) as f32,
                    ));
                }
                let rank = weights[genre(g)]
                    + g.tags
                        .iter()
                        .take(10)
                        .filter_map(|t| interests.get(t))
                        .sum::<f32>()
                    + self.players(g).count() as f32 * 3.
                    + if g.installed() { 3. } else { 0. }
                    + if g.favorite { 4. } else { 0. }
                    - (g.time as f32 / 60.).sqrt();
                Some((i, rank))
            })
            .collect();
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
        let ids: Vec<_> = candidates.into_iter().map(|(i, _)| i).collect();
        *self.rt.recommendations.borrow_mut() = Some((
            self.page,
            filter,
            self.rt.revision,
            self.games.len(),
            Instant::now(),
            ids.clone(),
        ));
        ids
    }

    pub(super) fn picks(&self, mut d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let discovery = self.page == P::Shop;
        let filter = if discovery { self.studio.genre } else { 0 };
        let ids = self.recommendations(filter);
        let cols = (w / 176.).floor().clamp(4., 8.) as usize;
        let gap = 16.;
        let cw = (w + gap) / cols as f32 - gap;
        if ids.is_empty() && filter == 0 {
            return (d, y);
        }
        let title = match self.page {
            P::Game(_) => "Похожие игры",
            P::Shop => "Для вас",
            _ => "Во что поиграть",
        };
        d = d
            .child(label(0., y, w - 235., title, 23., BOLD, WHITE))
            .child(label(
                0.,
                y + 33.,
                w - 223.,
                if matches!(self.page, P::Game(_)) {
                    "По общим жанрам, тегам и игровым механикам"
                } else {
                    "Учитываем любимые жанры, время в играх и активность друзей"
                },
                15.,
                REG,
                MUTED,
            ))
            .child(btn(
                "next-picks",
                w - 203.,
                y - 15.,
                203.,
                40.,
                "Другие варианты",
                "shuffle",
                A::Suggest,
                cx,
            ));
        let mut top = y + 71.;
        if discovery {
            let mut x = 0.;
            for (j, name) in GENRES.iter().enumerate() {
                let size = [127., 102., 76., 152., 101., 80.][j];
                d = d.child(chip(
                    format!("genre{j}"),
                    x,
                    top,
                    size,
                    name,
                    filter == j,
                    A::Ui(Cmd::Genre(j)),
                    cx,
                ));
                x += size + 9.;
            }
            top += 60.;
        }
        let pool: Vec<_> = ids
            .iter()
            .map(|&i| {
                let g = &self.games[i];
                let build = self
                    .transfer_for(g)
                    .map_or(0, |n| self.rt.transfers[n].build);
                (
                    if g.steam > 0 {
                        format!("steam:{}", g.steam)
                    } else {
                        model::normalize(&g.title)
                    },
                    build,
                )
            })
            .collect();
        let mut exhausted = self.exhausted_selection(&pool, false);
        if top < self.scroll + h && top + cw * 1.5 > self.scroll {
            let chosen = self.draw_suggestions(&pool, cols, false);
            exhausted = chosen.is_empty();
            if chosen.is_empty() {
                d = d.child(self.exhausted(w, top));
            }
            for (n, (index, opacity)) in chosen.into_iter().enumerate() {
                d = d.child(
                    self.card(
                        ids[index],
                        n as f32 * (cw + gap),
                        top + 16. * (1. - opacity),
                        cw,
                        cx,
                    )
                    .opacity(opacity),
                );
            }
        }
        let height = if exhausted {
            130.
        } else {
            cw * 1.5 + if discovery { 93. } else { 112. }
        };
        (d, top + height)
    }

    fn store_header(&self, w: f32, cx: &mut Cx) -> Div {
        let width = (w - 210.).min(385.);
        rect(0., 42., w, 41.)
            .child(label(0., 19., w - width - 24., "Магазин", 30., BOLD, WHITE))
            .child(self.search_field(w - width, 0., width, cx))
    }
    pub(super) fn store_shade(image: Div, w: f32, h: f32) -> Div {
        image
            .child(fade(w, h, 0., 0x181818ff, 0x18181800, 0.44))
            .child(fade(w, h, 180., 0x111111c9, 0x11111100, 0.37))
    }
    pub(super) fn browse(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        if !self.store_query.is_empty()
            || self.editing
            || (self.studio.flight.is_some() && self.studio.from_search)
        {
            return self.store_results(w, h, cx);
        }
        let pad = self.studio.pad;
        let full = w + 2. * pad;
        let hh = (full * 0.317).clamp(330., (h * 0.465).clamp(351., 540.));
        let Some(id) = self.spotlight() else {
            let d = rect(0., 0., w, h).child(self.store_header(w, cx));
            let (d, y) = self.promotions(d, w, 127., cx);
            let (d, y) = self.release_chart(d, w, h, y, cx);
            let (d, y) = self.live_offers(d, w, h, y, cx);
            return self.market_shelves(d, w, h, y, cx);
        };
        let gap = 14.;
        let tw = (w + gap) / 6. - gap;
        let th = tw * 0.514;
        if self.scroll > hh + th + 25. {
            return self.below_spotlight(rect(0., 0., w, h), w, h, hh + th + 62., cx);
        }
        let g = &self.games[id];
        let action = A::Ui(Cmd::Open(id, [-pad, -self.scroll, full, hh]));
        let top = self.studio.inset[1];
        let banner_h = hh + top;
        let mut hero = rect(0., 0., full, hh)
            .when(!self.sharing_banner(), |d| {
                d.child(
                    Self::store_shade(self.rotating_banner(g, full, banner_h, 0.), full, banner_h)
                        .top(px(-top)),
                )
            })
            .child(self.rotating_logo(g, pad, hh * 0.298, w * 0.39, hh * 0.294))
            .child(label(
                pad,
                hh * 0.66,
                w * 0.7,
                format!(
                    "Для вас    ·    {}    ·    {}    ·    {}",
                    g.title,
                    GENRES[genre(g)],
                    if self.stores(id).0 > 0 && self.stores(id).1 {
                        "Steam + Epic Games"
                    } else {
                        g.store.label()
                    }
                ),
                16.,
                MED,
                WHITE,
            ))
            .child(
                rect(pad, hh * 0.752, 172., 47.)
                    .rounded_full()
                    .bg(rgb(WHITE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(font("Об игре", 16., BOLD, BG))
                    .child(icon("arrow", 19., BG)),
            );
        if g.owned {
            hero = hero
                .child(glyph(pad + 193., hh * 0.752 + 23., "check", 17., SOFT))
                .child(label(
                    pad + 218.,
                    hh * 0.752 + 23.,
                    172.,
                    "В библиотеке",
                    15.,
                    MED,
                    SOFT,
                ));
        }
        let mut d = rect(0., 0., w, h).child(rect(-pad, 0., full, hh).child(click(
            "spotlight",
            hero,
            action,
            cx,
        )));
        d = d.child(self.store_header(w, cx));
        for (n, item) in self.spotlights().into_iter().enumerate() {
            let game = &self.games[item];
            let hot = id == item;
            let x = (tw + gap) * n as f32;
            let tile = rect(x, hh - 13., tw, th)
                .rounded(px(11.))
                .bg(rgb(PANEL))
                .child(self.spotlight_thumbnail(n as u64, game, tw, th, 11.))
                .child(if hot {
                    rect(0., 0., tw, th)
                        .rounded(px(11.))
                        .border_1()
                        .border_color(rgba(0xffffff99))
                } else {
                    cover_outline(tw, th, 11.)
                });
            d = d.child(
                click(
                    format!("spot{n}"),
                    tile,
                    A::Ui(Cmd::Open(item, [x, hh - 13. - self.scroll, tw, th])),
                    cx,
                )
                .on_hover(cx.listener(move |app, inside: &bool, _, cx| {
                    app.hover_title(n as u64, *inside, cx)
                })),
            );
        }
        self.below_spotlight(d, w, h, hh + th + 62., cx)
    }
    fn below_spotlight(&self, d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let (d, y) = self.promotions(d, w, y, cx);
        let (d, y) = self.release_chart(d, w, h, y, cx);
        let (d, y) = if self.demo {
            self.picks(d, w, h, y, cx)
        } else {
            (d, y)
        };
        let (d, y) = if self.demo {
            self.offers(d, w, h, y, cx)
        } else {
            self.live_offers(d, w, h, y, cx)
        };
        let (d, y) = self.discovery(d, w, h, y, false, cx);
        let (d, y) = self.market_shelves(d, w, h, y, cx);
        (d, y + 32.)
    }

    fn store_results(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let data = &self.rt.results;
        let mut d = rect(0., 0., w, h)
            .child(label(
                0.,
                62.,
                w - 192.,
                "Поиск в магазине",
                30.,
                BOLD,
                WHITE,
            ))
            .child(self.search_field(0., 108., w - 144., cx))
            .child(btn(
                "close-store",
                w - 133.,
                108.,
                133.,
                40.,
                "К витрине",
                "left",
                A::Back,
                cx,
            ));
        if self.store_query.trim().chars().count() < 2 {
            let t = motion::smooth(self.studio.tab_enter);
            let (body, end) = self.discovery(
                rect(0., (1. - t) * 9., w, h).opacity(t),
                w,
                h,
                205.,
                true,
                cx,
            );
            return (d.child(body), end);
        }
        if self.rt.searching {
            return (d.child(self.loading_rows(0., 195., w, 4)), h);
        }
        let query = crate::model::normalize(&self.store_query);
        let info = if self.store_query.trim().chars().count() < 2 {
            "Введите хотя бы два символа для поиска в Steam и Epic Games".to_owned()
        } else {
            let exact = self
                .games
                .iter()
                .find(|g| g.matches_name(&self.store_query));
            let matches = |r: &library::search::Match| {
                !self.blocked(r.steam.as_ref().map_or(0, |(id, _)| *id), &r.title)
                    && (crate::model::normalize(&r.title) == query
                        || exact.is_some_and(|g| g.matches_name(&r.title)))
            };
            let steam = if !data.steam_ok {
                "нет ответа"
            } else if data.rows.iter().any(|r| r.steam.is_some() && matches(r)) {
                "найдено"
            } else {
                "нет точного совпадения"
            };
            let epic = if data.rows.iter().any(|r| r.epic && matches(r)) {
                "найдено"
            } else if !data.epic_ok {
                "нет ответа"
            } else {
                "нет точного совпадения"
            };
            format!("Steam  ·  {steam}         Epic Games  ·  {epic}")
        };
        d = d.child(label(0., 196., w, info, 15., MED, SOFT));
        let mut y = 233.;
        for (n, item) in data.rows.iter().enumerate() {
            let game = self.games.iter().find(|g| {
                item.steam.as_ref().is_some_and(|(id, _)| *id == g.steam)
                    || g.matches_name(&item.title)
            });
            if self.blocked(0, &item.title)
                || game.is_some_and(|g| self.hidden(g))
                || item
                    .steam
                    .as_ref()
                    .is_some_and(|(id, _)| self.rt.hidden_steam.contains(id))
            {
                continue;
            }
            if y + 115. >= self.scroll && y < self.scroll + h + 32. {
                let pic = if w < 800. { 98. } else { 170. };
                let mut row = rect(0., y, w, 99.).rounded(px(13.)).bg(rgb(PANEL));
                if let Some(g) = game.filter(|g| g.key != "custom") {
                    row = row.child(picture(g.key, Small, pic, 99., 12.));
                } else if !item.image.is_empty() {
                    let key = art::remote(
                        format!(
                            "store-{}-{}",
                            crate::model::normalize(&item.title),
                            item.image
                        ),
                        [String::new(), item.image.clone(), String::new()],
                    );
                    row = row.child(picture(key, Small, pic, 99., 12.));
                }
                let space = w - pic - 72.;
                row = row.child(label(
                    pic + 18.,
                    34.,
                    space,
                    item.title.clone(),
                    17.,
                    BOLD,
                    WHITE,
                ));
                let mut prices = Vec::new();
                if let Some((_, cost)) = &item.steam {
                    prices.push(format!("Steam  ·  {cost}"));
                }
                if item.epic {
                    prices.push(format!(
                        "Epic Games  ·  {}",
                        self.epic_price(&item.title).unwrap_or("Уточнить")
                    ));
                }
                let note = prices.join("      ");
                row = row.child(label(pic + 18., 66., space, note, 14., MED, SOFT));
                row = row.child(glyph(w - 41., 49., "right", 18., SOFT));
                d = d.child(
                    click(
                        format!("result-{n}"),
                        row,
                        A::Ui(Cmd::Product(studio::Product::Search(n))),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            y += 113.;
        }
        if !query.is_empty() {
            d = d.child(label(
                0.,
                y + 24.,
                w,
                "Каталог Epic по данным Ephellon. Наличие и цена уточняются в клиенте.",
                14.,
                REG,
                MUTED,
            ));
        }
        (d, y + 85.)
    }
    fn promotions(&self, mut d: Div, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        if self.demo {
            return (d, y);
        }
        let Some(page) = self
            .rt
            .shop
            .as_ref()
            .filter(|s| s.complete || !s.offers.is_empty())
        else {
            return (d.child(self.loading_rows(0., y - 17., w, 2)), y + 192.);
        };
        let idx = self.shop_index(page);
        let hero = self.spotlight().map(|i| self.games[i].steam);
        let pick = idx
            .featured_sales
            .iter()
            .map(|&i| &idx.pool[i])
            .find(|o| Some(o.id) != hero)
            .or_else(|| idx.featured_sales.first().map(|&i| &idx.pool[i]));
        let free = page
            .epic
            .iter()
            .find(|f| f.ends > library::now() && !self.blocked(0, &f.title));
        let deal = idx.epic_deal.map(|i| &page.epic_sales[i]);
        let epic = deal.is_some() || free.is_some() || !page.events.is_empty();
        if pick.is_none() && !epic {
            return (d, y);
        }
        let both = pick.is_some() && epic;
        let width = if both { (w - 16.) * 0.5 } else { w };
        let hh = 140.;
        if y + hh < self.scroll - 15. {
            return (d, y + hh + 32.);
        }
        if let Some(o) = pick {
            let max = idx.biggest_cut;
            let banner = rect(0., y - 13., width, hh)
                .bg(rgb(PANEL))
                .rounded(px(15.))
                .overflow_hidden()
                .child(picture(o.poster.unwrap_or(o.cover), Small, width, hh, 15.))
                .child(fade(width, hh, 90., 0x121810ff, 0x15151521, 0.94).rounded(px(15.)))
                .child(glyph(21., 31., "steam", 19., WHITE))
                .child(label(
                    50.,
                    31.,
                    width - 63.,
                    if page.seasonal && width >= 340. {
                        "STEAM   /   СЕЗОННАЯ РАСПРОДАЖА"
                    } else {
                        "STEAM"
                    },
                    13.,
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    21.,
                    73.,
                    width - 36.,
                    format!("Скидки до {max}%"),
                    if width < 300. {
                        20.
                    } else if width < 395. {
                        24.
                    } else {
                        29.
                    },
                    BOLD,
                    0xbaff72,
                ))
                .child(label(
                    22.,
                    115.,
                    width - 40.,
                    "Смотреть распродажу",
                    15.,
                    MED,
                    WHITE,
                ))
                .child(glyph(195., 115., "arrow", 18., WHITE));
            d = d.child(
                click(
                    "steam-event",
                    rounded_edges(banner, width, hh, 15.),
                    A::Go(P::Sale(Store::Steam)),
                    cx,
                )
                .hover(|s| s.opacity(0.87)),
            );
        }
        if epic {
            let x = if both { width + 16. } else { 0. };
            let width = w - x;
            let mut banner = rect(x, y - 13., width, hh)
                .bg(rgb(PANEL))
                .rounded(px(15.))
                .overflow_hidden();
            if let Some(key) = page.event_art.or_else(|| deal.map(|r| r.offer.cover)) {
                banner = banner.child(picture(key, Small, width, hh, 15.));
            } else if let Some(image) = free.and_then(|f| f.image.as_ref()) {
                banner = banner.child(art::framed(img(image.clone()), width, hh, 15.));
            }
            banner = banner
                .child(fade(width, hh, 90., 0x101117fc, 0x10101654, 0.91).rounded(px(15.)))
                .child(glyph(21., 31., "epic", 20., WHITE))
                .child(label(49., 31., width - 61., "EPIC GAMES", 13., BOLD, WHITE))
                .child(label(
                    21.,
                    73.,
                    width - 34.,
                    if deal.is_some() {
                        "Скидки и акции"
                    } else if free.is_some() {
                        "Раздача игр"
                    } else {
                        "Акции Epic"
                    },
                    if width < 300. {
                        20.
                    } else if width < 395. {
                        24.
                    } else {
                        29.
                    },
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    22.,
                    115.,
                    width - 40.,
                    page.events
                        .first()
                        .map(|e| e.0.clone())
                        .or_else(|| free.map(|f| format!("Бесплатно   ·   {}", f.title)))
                        .unwrap_or_else(|| "Смотреть распродажу".into()),
                    15.,
                    MED,
                    WHITE,
                ));
            d = d.child(
                click(
                    "epic-event",
                    rounded_edges(banner, width, hh, 15.),
                    A::Go(P::Sale(Store::Epic)),
                    cx,
                )
                .hover(|s| s.opacity(0.87)),
            );
        }
        (d, y + hh + 32.)
    }

    pub(super) fn sale_page(&self, store: Store, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let steam = store == Store::Steam;
        let mut d = rect(0., 0., w, h)
            .child(btn(
                "sales-back",
                0.,
                43.,
                42.,
                40.,
                "",
                "left",
                A::Back,
                cx,
            ))
            .child(label(
                58.,
                62.,
                w - 316.,
                if steam {
                    "Распродажа Steam"
                } else {
                    "Акции Epic Games"
                },
                if w < 820. { 24. } else { 30. },
                BOLD,
                WHITE,
            ))
            .child(btn(
                "sales-refresh",
                w - 116.,
                43.,
                116.,
                40.,
                if self.rt.shop_refresh {
                    "Загрузка…"
                } else {
                    "Обновить"
                },
                "",
                A::Ui(Cmd::RefreshStore),
                cx,
            ));
        let Some(page) = self.rt.shop.as_ref().filter(|s| s.complete) else {
            return (d.child(self.loading_rows(0., 118., w, 4)), h);
        };
        let mut start = 115.;
        if !steam {
            for (n, (title, _)) in page.events.iter().take(3).enumerate() {
                let event = rect(0., start, w, 54.)
                    .rounded(px(11.))
                    .bg(rgb(PANEL))
                    .child(glyph(20., 27., "epic", 20., WHITE))
                    .child(label(53., 27., w - 103., title.clone(), 17., MED, WHITE))
                    .child(glyph(w - 36., 27., "external", 18., SOFT));
                d = d.child(
                    click(
                        format!("publisher-{n}"),
                        event,
                        A::Ui(Cmd::External(Route::Publisher(n))),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
                start += 66.;
            }
            for (n, item) in page.epic.iter().enumerate() {
                if self.blocked(0, &item.title) || item.ends <= library::now() {
                    continue;
                }
                let hh = 109.;
                let mut tile = rect(0., start, w, hh)
                    .rounded(px(14.))
                    .bg(rgb(PANEL))
                    .overflow_hidden();
                if let Some(pic) = &item.image {
                    tile = tile.child(art::framed(img(pic.clone()), 201., hh, 14.));
                }
                tile = tile
                    .child(label(
                        223.,
                        34.,
                        w - 280.,
                        "БЕСПЛАТНО В EPIC GAMES",
                        13.,
                        BOLD,
                        GREEN,
                    ))
                    .child(label(
                        223.,
                        70.,
                        w - 280.,
                        item.title.clone(),
                        21.,
                        BOLD,
                        WHITE,
                    ))
                    .child(glyph(w - 40., 55., "right", 19., SOFT));
                d = d.child(
                    click(
                        format!("claim-{n}"),
                        tile,
                        A::Ui(Cmd::Product(studio::Product::Free(n))),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
                start += hh + 20.;
            }
            if page.epic_sales.is_empty() {
                return (
                    d.child(btn(
                        "all-epic",
                        0.,
                        start,
                        260.,
                        44.,
                        "Раздачи в Epic Games",
                        "epic",
                        A::Ui(Cmd::External(Route::Deals)),
                        cx,
                    )),
                    start + 94.,
                );
            }
        }
        let hidden = self.hidden_apps();
        let mut distinct = std::collections::HashSet::new();
        let mut offers: Vec<_> = if steam {
            page.listings()
                .filter(|o| distinct.insert(o.id))
                .filter(|o| o.sale > 0 && o.sale >= self.studio.discount && !hidden.contains(&o.id))
                .collect()
        } else {
            page.epic_sales
                .iter()
                .filter(|r| {
                    !self.blocked(r.steam.unwrap_or_default(), &r.offer.name)
                        && r.offer.sale >= self.studio.discount
                        && !r.steam.is_some_and(|id| hidden.contains(&id))
                })
                .map(|r| &r.offer)
                .collect()
        };
        let rank = |o: &library::network::Offer| {
            if steam {
                page.popular.get(&o.id).copied().unwrap_or(usize::MAX)
            } else {
                page.epic_sales[o.id as usize].rank
            }
        };
        let weight = |o: &library::network::Offer| {
            if steam {
                page.weight(o)
            } else {
                page.epic_sales[o.id as usize].score
            }
        };
        match self.studio.sale_sort {
            0 => offers.sort_by_key(|o| rank(o)),
            1 => offers.sort_by_key(|o| (std::cmp::Reverse(weight(o)), rank(o))),
            _ => offers.sort_by_key(|o| (std::cmp::Reverse(o.sale), rank(o))),
        }
        let mut x = 0.;
        for (n, (name, size)) in [
            ("Популярные", 142.),
            ("Для вас", 103.),
            ("Сначала большие скидки", 227.),
        ]
        .into_iter()
        .enumerate()
        {
            d = d.child(chip(
                format!("sale-sort-{n}"),
                x,
                start,
                size,
                name,
                self.studio.sale_sort == n,
                A::Ui(Cmd::SaleSort(n)),
                cx,
            ));
            x += size + 9.;
        }
        let filter_y = if w >= 938. { start } else { start + 52. };
        x = if w >= 938. { w - 393. } else { 0. };
        for threshold in [0, 50, 75, 90] {
            let title = if threshold == 0 {
                "Все".into()
            } else {
                format!("от {threshold}%")
            };
            d = d.child(chip(
                format!("discount-{threshold}"),
                x,
                filter_y,
                91.,
                &title,
                self.studio.discount == threshold,
                A::Ui(Cmd::SaleDiscount(threshold)),
                cx,
            ));
            x += 100.;
        }
        let top = filter_y + 72.;
        let cols = (w / 302.).floor().clamp(2., 5.) as usize;
        let cw = (w + 16.) / cols as f32 - 16.;
        let ch = cw * 353. / 616.;
        let step = ch + 90.;
        if offers.is_empty() {
            return (
                d.child(label(
                    0.,
                    top + 32.,
                    w,
                    "В этом регионе нет предложений с такой скидкой",
                    17.,
                    MED,
                    SOFT,
                )),
                h,
            );
        }
        for (n, o) in offers.iter().enumerate() {
            let y = top + (n / cols) as f32 * step;
            if y + step < self.scroll || y > self.scroll + h + 60. {
                continue;
            }
            let action = if steam {
                self.market_action(o)
            } else {
                A::Ui(Cmd::Product(studio::Product::Epic(o.id as usize)))
            };
            let t = motion::smooth(self.studio.tab_enter);
            let tile = rect(
                (n % cols) as f32 * (cw + 16.),
                y + 8. * (1. - t),
                cw,
                step - 15.,
            )
            .opacity(t)
            .bg(rgb(PANEL))
            .rounded(px(13.))
            .child(picture(o.cover, Small, cw, ch, 13.))
            .child(cover_outline(cw, ch, 13.))
            .child(label(
                14.,
                ch + 24.,
                cw - 94.,
                o.name.clone(),
                16.,
                BOLD,
                WHITE,
            ))
            .child(self.price_line(14., ch + 51., cw - 24., o, !steam))
            .child(
                label(
                    cw - 78.,
                    ch + 24.,
                    64.,
                    format!("-{}%", o.sale),
                    15.,
                    MED,
                    GREEN,
                )
                .text_align(TextAlign::Right),
            );
            d = d.child(
                click(format!("sale-{}", o.id), tile, action, cx).hover(|s| s.bg(rgb(HOVER))),
            );
        }
        (d, top + offers.len().div_ceil(cols) as f32 * step + 55.)
    }

    fn market_action(&self, offer: &library::network::Offer) -> A {
        A::Ui(Cmd::Product(studio::Product::Steam(offer.id)))
    }

    fn exhausted(&self, w: f32, y: f32) -> Div {
        panel(0., y, w, 94., 14.)
            .child(label(
                22.,
                30.,
                w - 40.,
                "Пока нет новых рекомендаций",
                18.,
                BOLD,
                WHITE,
            ))
            .child(label(
                22.,
                61.,
                w - 40.,
                "Загляните позже или выберите другую подборку.",
                15.,
                REG,
                MUTED,
            ))
    }

    fn shop_index(&self, page: &Storefront) -> &ShopIndex {
        self.rt.shop_index.get_or_init(|| {
            let hidden = self.hidden_apps();
            let owned = self
                .games
                .iter()
                .filter(|g| g.owned)
                .map(|g| g.steam)
                .collect::<std::collections::HashSet<_>>();
            let deals = self.deal_tiles(page);
            let mut used = self.showcased(page);
            used.extend(deals.iter().map(|(_, _, o, _)| model::normalize(&o.name)));
            let mut distinct = std::collections::HashSet::new();
            let mut pool: Vec<_> = page
                .listings()
                .filter(|o| !hidden.contains(&o.id) && distinct.insert(o.id))
                .cloned()
                .collect();
            pool.sort_by_cached_key(|o| std::cmp::Reverse(page.weight(o)));
            let reserved: std::collections::HashSet<_> = pool
                .iter()
                .filter(|o| used.contains(&model::normalize(&o.name)))
                .map(|o| o.id)
                .collect();
            let personal: Vec<_> = pool
                .iter()
                .enumerate()
                .filter(|(_, o)| {
                    o.poster.is_some() && !owned.contains(&o.id) && !reserved.contains(&o.id)
                })
                .map(|(i, _)| i)
                .collect();
            let labels: std::collections::HashMap<_, _> = pool
                .iter()
                .map(|o| (o.id, format!("steam:{}", o.id)))
                .collect();
            let keys = personal
                .iter()
                .map(|&i| (labels[&pool[i].id].clone(), 0))
                .collect();
            let mut featured_sales: Vec<usize> = pool
                .iter()
                .enumerate()
                .filter(|(_, o)| o.sale > 0)
                .map(|(i, _)| i)
                .collect();
            let biggest_cut = featured_sales
                .iter()
                .map(|&i| pool[i].sale)
                .max()
                .unwrap_or_default();
            featured_sales
                .sort_by_cached_key(|&i| std::cmp::Reverse((page.weight(&pool[i]), pool[i].sale)));
            featured_sales.truncate(2);
            let epic_deal = page
                .epic_sales
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    !self.blocked(r.steam.unwrap_or_default(), &r.offer.name)
                        && !r.steam.is_some_and(|id| hidden.contains(&id))
                })
                .max_by_key(|(_, r)| (r.score, r.offer.sale))
                .map(|(i, _)| i);
            ShopIndex {
                topics: self.build_topics(page, &hidden, &used),
                warm: Default::default(),
                hidden,
                deals,
                pool,
                personal,
                keys,
                reserved,
                labels,
                featured_sales,
                biggest_cut,
                epic_deal,
            }
        })
    }

    fn market_shelves(&self, mut d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref().filter(|s| s.complete) else {
            return (d, y);
        };
        let visible =
            |top: f32, height: f32| top + height > self.scroll - 80. && top < self.scroll + h + 80.;
        let mut y = y + 6.;
        let index = self.shop_index(page);
        let featured = &index.personal;
        let mut pool: Vec<_> = index.pool.iter().collect();
        let cols = if w >= 1120. {
            5
        } else if w >= 870. {
            4
        } else {
            3
        };
        let pw = (w + 16.) / cols as f32 - 16.;
        let ph = pw * 1.5;
        if featured.len() >= cols {
            let names = ["Для вас", "Стоит попробовать"];
            let title = names[usize::from(page.weight(&index.pool[featured[0]]) == 0)];
            d = d
                .child(label(0., y, w - 220., title, 24., BOLD, WHITE))
                .child(btn(
                    "next-personal",
                    w - 182.,
                    y - 20.,
                    182.,
                    40.,
                    "Ещё варианты",
                    "shuffle",
                    A::Ui(Cmd::NextMarket),
                    cx,
                ));
            y += 52.;
            let keys = &index.keys;
            let shown = visible(y, ph + 64.);
            let mut exhausted = self.exhausted_selection(&keys, true);
            if shown {
                let chosen = self.draw_suggestions(&keys, cols, true);
                exhausted = chosen.is_empty();
                if exhausted {
                    d = d.child(self.exhausted(w, y));
                }
                for (n, (which, opacity)) in chosen.into_iter().enumerate() {
                    let o = &index.pool[featured[which]];
                    let tile = rect(
                        n as f32 * (pw + 16.),
                        y + 16. * (1. - opacity),
                        pw,
                        ph + 64.,
                    )
                    .opacity(opacity)
                    .rounded(px(13.))
                    .child(
                        rect(0., 0., pw, ph)
                            .rounded(px(13.))
                            .bg(rgb(PANEL))
                            .child(cover_image(o.poster.unwrap(), o.name.clone(), pw, ph, 13.))
                            .child(cover_outline(pw, ph, 13.)),
                    )
                    .child(label(
                        2.,
                        ph + 24.,
                        pw - 4.,
                        o.name.clone(),
                        16.,
                        MED,
                        WHITE,
                    ))
                    .child(self.price_line(
                        2.,
                        ph + 50.,
                        pw - if o.sale > 0 && !o.epic { 62. } else { 4. },
                        o,
                        false,
                    ))
                    .when(o.sale > 0 && !o.epic, |tile| {
                        tile.child(
                            label(
                                pw - 61.,
                                ph + 50.,
                                59.,
                                format!("-{}%", o.sale),
                                14.,
                                MED,
                                GREEN,
                            )
                            .text_align(TextAlign::Right),
                        )
                    });
                    d = d.child(
                        click(format!("personal{n}"), tile, self.market_action(o), cx)
                            .hover(|s| s.opacity(0.82)),
                    );
                }
            }
            y += if exhausted { 136. } else { ph + 134. };
        }
        if self.studio.market_tab == 0 && self.studio.tag.is_none() {
            let proposed = self.rt.curation.borrow();
            pool.retain(|o| {
                !index.reserved.contains(&o.id)
                    && !proposed.is_presented(self.page, &index.labels[&o.id])
            });
        }
        d = d.child(label(0., y, w, "Категории", 23., BOLD, WHITE));
        y += 51.;
        let tags = [
            (1663, "Шутеры", 0x6a342e),
            (122, "RPG", 0x493670),
            (21, "Приключения", 0x654e25),
            (1667, "Хоррор", 0x47313b),
            (492, "Инди", 0x1e5348),
        ];
        let cw = (w + 13.) / 5. - 13.;
        let ch = (cw * 0.57).clamp(80., 160.);
        let mut category_art = std::collections::HashSet::new();
        for (n, &(tag, text, tint)) in tags.iter().enumerate() {
            if !visible(y, ch) {
                break;
            }
            let selected = self.studio.tag == Some(tag);
            let art = pool
                .iter()
                .find(|o| o.tags.contains(&tag) && category_art.insert(model::normalize(&o.name)))
                .map(|o| o.poster.unwrap_or(o.cover))
                .unwrap_or("custom");
            let tile = rect((cw + 13.) * n as f32, y, cw, ch)
                .rounded(px(13.))
                .bg(rgb(tint))
                .when(art != "custom", |e| {
                    e.child(picture(art, Small, cw, ch, 13.).opacity(0.51))
                })
                .child(fade(cw, ch, 0., 0x0a0a0ae8, 0x10101018, 1.).rounded(px(13.)))
                .child(
                    label(
                        4.,
                        ch * 0.55,
                        cw - 8.,
                        text,
                        if cw < 154. { 13. } else { 17. },
                        BOLD,
                        WHITE,
                    )
                    .text_align(TextAlign::Center),
                )
                .when(selected, |s| {
                    s.child(
                        rect(0., 0., cw, ch)
                            .rounded(px(13.))
                            .border_2()
                            .border_color(rgb(WHITE)),
                    )
                });
            d = d.child(
                click(format!("tag-{tag}"), tile, A::Ui(Cmd::Tag(tag)), cx)
                    .hover(|s| s.opacity(0.85)),
            );
        }
        y += ch + 72.;
        if let Some(tag) = self.studio.tag {
            pool.retain(|o| o.tags.contains(&tag));
        }
        let mut offset = 0.;
        let sections = [
            ("По интересам", 147.),
            ("Лидеры продаж", 159.),
            ("Скоро", 91.),
            ("Новинки", 111.),
            ("Скидки", 99.),
        ];
        for (j, &(caption, width)) in sections.iter().enumerate() {
            d = d.child(chip(
                format!("tab-{j}"),
                offset,
                y,
                width,
                caption,
                self.studio.market_tab == j,
                A::Ui(Cmd::MarketTab(j)),
                cx,
            ));
            offset += width + 8.;
        }
        y += 58.;
        if self.studio.market_tab != 0 {
            let source = match self.studio.market_tab {
                1 => &page.best,
                2 => &page.coming,
                3 => &page.new,
                _ => &page.offers,
            };
            pool.clear();
            pool.extend(source.iter().filter(|o| {
                !index.hidden.contains(&o.id)
                    && self.studio.tag.is_none_or(|tag| o.tags.contains(&tag))
            }));
        }
        if pool.is_empty() {
            d = d
                .child(label(
                    0.,
                    y + 24.,
                    w - 205.,
                    "Нет совпадений в этой подборке",
                    16.,
                    MED,
                    MUTED,
                ))
                .child(btn(
                    "clear-tab",
                    w - 194.,
                    y,
                    194.,
                    44.,
                    "Сбросить фильтры",
                    "x",
                    A::Ui(Cmd::MarketTab(0)),
                    cx,
                ));
            y += 78.;
        }
        if self.studio.market_tab == 0 {
            pool.extend(page.extra.iter().filter(|o| {
                !self.blocked(o.id, &o.name)
                    && self.studio.tag.is_none_or(|tag| o.tags.contains(&tag))
            }));
        }
        let has_more = pool.len() > self.studio.catalog_limit;
        let fetch_more = !self.demo
            && !cfg!(test)
            && !has_more
            && !self.rt.catalog_end
            && !self.rt.shop_refresh
            && self.studio.market_tab == 0
            && self.studio.tag.is_none();
        for o in pool.into_iter().take(self.studio.catalog_limit) {
            if visible(y, 116.) {
                let thumb = if w > 850. { 192. } else { 142. };
                let t = motion::smooth(self.studio.tab_enter);
                let mut row = rect(0., y + (1. - t) * 8., w, 108.)
                    .opacity(t)
                    .rounded(px(12.))
                    .bg(rgb(PANEL))
                    .child(picture(o.cover, Small, thumb, 108., 12.))
                    .child(label(
                        thumb + 20.,
                        30.,
                        w - thumb - 150.,
                        o.name.clone(),
                        17.,
                        BOLD,
                        WHITE,
                    ))
                    .child(label(
                        thumb + 20.,
                        56.,
                        w - thumb - 150.,
                        o.intro.clone(),
                        14.,
                        REG,
                        MUTED,
                    ))
                    .child(self.price_line(
                        thumb + 20.,
                        84.,
                        (w - thumb - 125.).min(320.),
                        o,
                        false,
                    ))
                    .child(glyph(w - 33., 54., "right", 16., SOFT));
                if o.sale > 0 {
                    row = row.child(label(
                        w - 111.,
                        54.,
                        86.,
                        format!("-{}%", o.sale),
                        14.,
                        MED,
                        GREEN,
                    ));
                }
                d = d.child(
                    click(format!("market-{}", o.id), row, self.market_action(o), cx)
                        .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            y += 120.;
        }
        if has_more || fetch_more {
            if y < self.scroll + h + 300. {
                d = d.child(self.loading_rows(0., y, w, 2));
                if !self.rt.more_pending.replace(true) {
                    let limit = self.studio.catalog_limit;
                    let tab = self.studio.market_tab;
                    let generation = self.rt.shop_generation;
                    let region = self.region;
                    let start = self.rt.catalog_offset;
                    cx.spawn(async move |weak, cx| {
                        let chunk = if fetch_more {
                            cx.background_executor()
                                .spawn(async move { library::network::more_games(region, start) })
                                .await
                        } else {
                            None
                        };
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(100))
                            .await;
                        let _ = weak.update(cx, |app, cx| {
                            app.rt.more_pending.set(false);
                            if app.rt.shop_generation != generation {
                                return;
                            }
                            if fetch_more {
                                if let Some((rows, next)) = chunk {
                                    app.rt.catalog_offset = next;
                                    app.rt.catalog_end = next <= start;
                                    if let Some(shop) = &mut app.rt.shop {
                                        let mut known = shop
                                            .listings()
                                            .map(|o| o.id)
                                            .collect::<std::collections::HashSet<_>>();
                                        shop.extra.extend(
                                            rows.into_iter().filter(|o| known.insert(o.id)),
                                        );
                                    }
                                } else {
                                    app.rt.catalog_end = true;
                                }
                                cx.notify();
                            }
                            if app.page == P::Shop
                                && app.studio.catalog_limit == limit
                                && app.studio.market_tab == tab
                            {
                                app.act(A::Ui(Cmd::MoreCatalog), cx);
                            }
                        });
                    })
                    .detach();
                }
            }
            y += 200.;
        }
        (d, y + 10.)
    }
    fn hidden_apps(&self) -> std::collections::HashSet<u32> {
        let mut ids = self.rt.blocked_apps.clone();
        ids.extend(&self.rt.hidden_steam);
        ids.extend(
            self.games
                .iter()
                .filter(|g| g.steam != 0 && self.hidden(g))
                .map(|g| g.steam),
        );
        if let Some(page) = &self.rt.shop {
            ids.extend(
                page.listings()
                    .filter(|o| o.id > 0 && self.blocked(o.id, &o.name))
                    .map(|o| o.id),
            );
        }
        ids
    }
    fn release_chart(&self, d: Div, w: f32, viewport: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref() else {
            return (d, y);
        };
        let dates = library::network::release_window(library::now());
        let hidden = &self.shop_index(page).hidden;
        let items: Vec<_> = page
            .chart
            .iter()
            .filter(|r| dates.contains(&r.released) && !hidden.contains(&r.offer.id))
            .take(10)
            .collect();
        if items.is_empty() {
            return (d, y);
        }
        let count = if w >= 1500. {
            4
        } else if w >= 910. {
            3
        } else {
            2
        };
        let pad = self.studio.pad;
        let full = w + 2. * pad;
        let gutter = (w * 0.017).clamp(16., 32.);
        let slot = (w + gutter) / count as f32;
        let pw = ((slot - gutter) * 0.693).round();
        let ph = (pw * 1.50).round();
        let top = 104.;
        let height = top + ph + 91.;
        if y + height < self.scroll - 80. || y > self.scroll + viewport + 120. {
            return (d, y + height + 55.);
        }
        let end = items.len().saturating_sub(count);
        let start = self.studio.chart.min(end);
        let last = (start + count).min(items.len());
        let cursor = (start as f32 + self.studio.chart_motion.offset).clamp(0., end as f32);
        let lo = cursor.floor() as usize;
        let hi = (cursor.ceil() as usize + count).min(items.len());
        let blend = motion::smooth(cursor.fract());
        if page.complete && self.scroll == self.target && self.studio.chart_motion.offset == 0. {
            let mut warm = self.shop_index(page).warm.borrow_mut();
            for item in items.iter().skip(last).take(count) {
                warm.add(item.offer.cover, Cover);
            }
            if let Some(item) = items.get((start + count).min(end)).filter(|_| start < end) {
                warm.add(item.offer.cover, Small);
            }
        }
        // This is a full-bleed stage. Only its inset poster sprites have radii.
        // Fade into the solid page at both ends, with no rectangular bleed behind the corners.
        let mut stage = rect(-pad, y, full, height)
            .bg(rgb(BG))
            .overflow_hidden()
            .child(
                picture(items[lo].offer.cover, Small, full, height, 0.)
                    .absolute()
                    .top_0()
                    .left_0()
                    .opacity(0.23 * (1. - blend)),
            )
            .when(blend > 0. && lo + 1 < items.len(), |d| {
                d.child(
                    picture(items[lo + 1].offer.cover, Small, full, height, 0.)
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(0.23 * blend),
                )
            })
            .child(fade(full, height, 90., 0x080808ea, 0x0b0b0b48, 1.))
            .child(fade(full, height, 180., 0x181818ff, 0x18181800, 0.27))
            .child(fade(full, height, 0., 0x181818ff, 0x18181800, 0.39))
            .child(label(
                pad,
                33.,
                w - 205.,
                "Крупные релизы",
                if w >= 980. { 32. } else { 27. },
                BOLD,
                WHITE,
            ))
            .child(glyph(pad, 67., "steam", 17., SOFT))
            .child(label(
                pad + 24.,
                67.,
                w - 210.,
                "Steam   ·   Платные игры за последние три месяца",
                14.,
                MED,
                SOFT,
            ));
        if end > 0 {
            stage = stage.child(
                label(
                    pad + w - 196.,
                    44.,
                    91.,
                    format!("{}-{}  /  {}", start + 1, last, items.len()),
                    14.,
                    MED,
                    SOFT,
                )
                .text_align(TextAlign::Right),
            );
            let prev = if start % count != 0 {
                start - start % count
            } else {
                start.saturating_sub(count)
            };
            for (right, target) in [(false, prev), (true, (start + count).min(end))] {
                let arrow = if right { "right" } else { "left" };
                let x = pad + w - if right { 40. } else { 88. };
                if start == target {
                    stage = stage.child(
                        rect(x, 24., 40., 40.)
                            .rounded_full()
                            .bg(rgba(0xffffff0a))
                            .child(glyph(11., 20., arrow, 18., 0x757575)),
                    );
                } else {
                    stage = stage.child(round(
                        format!("chart-{arrow}"),
                        x,
                        24.,
                        40.,
                        arrow,
                        A::Ui(Cmd::Chart(target)),
                        cx,
                    ));
                }
            }
        }
        let mut cards = rect(pad, top, w, ph + 68.);
        for (n, item) in items.iter().enumerate().take(hi).skip(lo) {
            let rank = n + 1;
            let alpha = rank_visibility(n as f32 - cursor, count);
            let offer = &item.offer;
            let lane = slot - gutter - pw;
            let x = ((n as f32 - cursor) * slot + lane).round();
            let number = lane * 1.36;
            let pos = (number * 0.83).round();
            let local = self
                .games
                .iter()
                .position(|g| g.steam == offer.id && g.owned);
            let action = local.map_or_else(
                || {
                    A::Ui(Cmd::ProductAt(
                        studio::Product::Steam(offer.id),
                        [x, y + top - self.scroll, pw, ph],
                    ))
                },
                |i| A::Ui(Cmd::Open(i, [x, y + top - self.scroll, pw, ph])),
            );
            let poster = rect(pos, 0., pw, ph)
                .rounded(px(15.))
                .bg(rgb(PANEL))
                .child(cover_image(offer.cover, offer.name.clone(), pw, ph, 15.))
                .child(cover_outline(pw, ph, 15.));
            let cell = rect(x - pos, 0., pos + pw, ph + 64.)
                .child(
                    rect(0., (ph - number * 1.15) * 0.54, number, number * 1.15).child(
                        img(SharedString::from(format!("ranks/{rank}.svg")))
                            .w(px(number))
                            .h(px(number * 1.15))
                            .object_fit(ObjectFit::Contain)
                            .opacity(0.87),
                    ),
                )
                .child(poster)
                .child(label(
                    pos,
                    ph + 23.,
                    pw,
                    offer.name.clone(),
                    16.,
                    MED,
                    WHITE,
                ))
                .child(label(pos, ph + 47., pw, item.date.clone(), 14., REG, SOFT));
            cards =
                cards.child(rect(0., 0., w, ph + 64.).opacity(alpha).child(
                    click(format!("rank-{rank}"), cell, action, cx).hover(|s| s.opacity(0.85)),
                ));
        }
        (d.child(stage.child(cards)), y + height + 55.)
    }

    fn showcased(&self, page: &library::network::Storefront) -> std::collections::HashSet<String> {
        self.spotlights()
            .iter()
            .map(|&i| model::normalize(&self.games[i].title))
            .chain(
                page.chart
                    .iter()
                    .take(10)
                    .map(|r| model::normalize(&r.offer.name)),
            )
            .chain(page.epic.iter().map(|r| model::normalize(&r.title)))
            .collect()
    }
    fn deal_tiles(&self, page: &Storefront) -> Vec<Deal> {
        let hidden = self.hidden_apps();
        let mut used = self.showcased(page);
        let mut offers = vec![];
        #[cfg(feature = "previews")]
        if self.snapshot.as_deref() == Some("football") {
            if let Some(o) = page
                .listings()
                .find(|o| o.name.contains("Football Manager 27"))
            {
                offers.push((false, false, o.clone(), self.market_action(o)));
                used.insert(model::normalize(&o.name));
            }
        }
        let steam = self.shop_filter != Some(Store::Epic);
        let epic = self.shop_filter != Some(Store::Steam);
        for n in 0..page
            .offers
            .len()
            .max(page.new.len())
            .max(page.epic_sales.len())
        {
            if steam {
                for (new, group) in [(false, &page.offers), (true, &page.new)] {
                    if let Some(o) = group.get(n).filter(|o| {
                        !hidden.contains(&o.id) && used.insert(model::normalize(&o.name))
                    }) {
                        offers.push((new, false, o.clone(), self.market_action(o)));
                    }
                }
            }
            if let Some(row) = page.epic_sales.get(n).filter(|r| {
                epic && !self.blocked(r.steam.unwrap_or_default(), &r.offer.name)
                    && !r.steam.is_some_and(|id| hidden.contains(&id))
                    && used.insert(model::normalize(&r.offer.name))
            }) {
                let action = A::Ui(Cmd::Product(studio::Product::Epic(n)));
                let mut offer = row.offer.clone();
                if let Some(steam) = row
                    .steam
                    .and_then(|id| page.listings().find(|o| o.id == id))
                {
                    offer.poster = steam.poster;
                }
                offers.push((false, true, offer, action));
            }
            if offers.len() >= 24 {
                break;
            }
        }
        offers
    }
    pub(super) fn giveaways(&self, mut d: Div, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref() else {
            return (d, y);
        };
        let now = library::now();
        let epic = page.epic.iter().enumerate().filter(|(_, r)| {
            r.ends > now && (self.page == P::Home || self.shop_filter != Some(Store::Steam))
        });
        let steam = page
            .gifts
            .iter()
            .filter(|_| self.page == P::Home || self.shop_filter != Some(Store::Epic));
        let mut rows = epic
            .map(|(i, f)| {
                let until = jiff::Timestamp::from_second(f.ends as i64)
                    .unwrap()
                    .to_zoned(jiff::tz::TimeZone::system());
                (
                    &f.title,
                    Store::Epic,
                    format!("До {}", until.strftime("%d.%m · %H:%M")),
                    Some(studio::Product::Free(i)),
                    f.image.clone(),
                    (f.steam > 0)
                        .then(|| art::register(format!("steam-{}", f.steam), Default::default())),
                )
            })
            .chain(steam.map(|o| {
                (
                    &o.name,
                    Store::Steam,
                    "Можно оставить навсегда".into(),
                    Some(studio::Product::Steam(o.id)),
                    None,
                    Some(o.poster.unwrap_or_else(|| {
                        art::register(format!("steam-{}", o.id), Default::default())
                    })),
                )
            }))
            .collect::<Vec<_>>();
        if self.page == P::Home {
            rows.retain(|(title, _, _, product, ..)| {
                let id = match product {
                    Some(studio::Product::Steam(id)) => *id,
                    Some(studio::Product::Free(n)) => page.epic[*n].steam,
                    _ => 0,
                };
                !self.blocked(id, title)
                    && !self
                        .games
                        .iter()
                        .any(|g| g.owned && ((id > 0 && g.steam == id) || g.matches_name(title)))
            });
        }
        rows.retain(|(title, _, _, product, ..)| {
            !self.blocked(
                if let Some(studio::Product::Steam(id)) = product {
                    *id
                } else {
                    0
                },
                title,
            )
        });
        let mystery = "Тайная игра".to_string();
        if self.page != P::Home
            && self.shop_filter != Some(Store::Steam)
            && rows.iter().any(|r| r.1 == Store::Epic)
        {
            if let Some((at, pic)) = &page.upcoming {
                if *at > now {
                    let date = jiff::Timestamp::from_second(*at as i64)
                        .unwrap()
                        .to_zoned(jiff::tz::TimeZone::system());
                    rows.push((
                        &mystery,
                        Store::Epic,
                        format!("Откроется {}", date.strftime("%d.%m · %H:%M")),
                        None,
                        pic.clone(),
                        None,
                    ));
                }
            }
        }
        if rows.is_empty() {
            return (d, y);
        }
        d = d.child(glyph(0., y, "gift", 25., WHITE)).child(label(
            36.,
            y,
            w - 40.,
            if self.page == P::Home {
                "Успейте забрать"
            } else {
                "Бесплатные раздачи"
            },
            23.,
            BOLD,
            WHITE,
        ));
        let cols = rows.len().min(if w > 1200. { 3 } else { 2 });
        let cw = (w + 18.) / cols as f32 - 18.;
        let ph = (cw * 0.55).min(360.);
        let height = ph + 116.;
        let end = y + 36. + rows.len().div_ceil(cols) as f32 * height + 24.;
        for (n, (title, store, until, product, file, key)) in rows.into_iter().enumerate() {
            let top = y + 36. + (n / cols) as f32 * height;
            let mut tile = rect((n % cols) as f32 * (cw + 18.), top, cw, height - 18.);
            let mut pic = rect(0., 0., cw, ph)
                .rounded(px(14.))
                .bg(rgb(PANEL))
                .overflow_hidden();
            let known = self
                .games
                .iter()
                .find(|g| g.matches_name(title) && g.key != "custom" && !thumbnail_has_title(g));
            let key = known.map(|g| g.key).or(key);
            if let Some(key) = key {
                let mh = ph - 32.;
                let fallback = file.clone();
                pic = pic
                    .child(
                        picture(key, Hero, cw, mh, 0.)
                            .with_fallback(move || {
                                div()
                                    .children(
                                        fallback.clone().map(|p| art::framed(img(p), cw, mh, 0.)),
                                    )
                                    .into_any_element()
                            })
                            .absolute()
                            .top_0()
                            .left_0(),
                    )
                    .child(rect(0., 0., cw, mh).bg(rgba(0x00000030)))
                    .child(
                        picture(key, Logo, cw * 0.52, mh * 0.43, 0.)
                            .absolute()
                            .left(px(cw * 0.24))
                            .top(px(mh * 0.285)),
                    );
            } else if let Some(path) = file {
                pic = pic.child(art::framed(img(path), cw, ph - 32., 0.));
            }
            let strip = rect(0., ph - 32., cw, 32.)
                .rounded_b(px(14.))
                .bg(rgb(if product.is_some() {
                    0xbaff72
                } else {
                    0x313131
                }))
                .flex()
                .items_center()
                .justify_center()
                .child(font(
                    if product.is_some() {
                        "БЕСПЛАТНО СЕЙЧАС"
                    } else {
                        "СКОРО"
                    },
                    13.,
                    BOLD,
                    if product.is_some() { BG } else { WHITE },
                ));
            tile = tile
                .child(pic)
                .child(strip)
                .child(glyph(0., ph + 24., store.icon(), 19., SOFT))
                .child(label(
                    27.,
                    ph + 24.,
                    cw - 30.,
                    title.clone(),
                    17.,
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    0.,
                    ph + 49.,
                    cw,
                    format!("{}  ·  {}", store.label(), until),
                    14.,
                    MED,
                    MUTED,
                ));
            let Some(product) = product else {
                d = d.child(tile);
                continue;
            };
            d = d.child(
                click(
                    format!("gift-{n}"),
                    tile,
                    A::Ui(Cmd::ProductAt(
                        product,
                        [
                            (n % cols) as f32 * (cw + 18.),
                            top - self.scroll,
                            cw,
                            ph - 32.,
                        ],
                    )),
                    cx,
                )
                .hover(|s| s.opacity(0.9)),
            );
        }
        (d, end)
    }
    fn live_offers(&self, mut d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let (body, y) = self.giveaways(d, w, y, cx);
        d = body;
        let page = self.rt.shop.as_ref();

        let show_steam = self.shop_filter != Some(Store::Epic);
        let mut y = y;
        if let Some(page) = page {
            let offers = &self.shop_index(page).deals;
            let per_page = deal_page_size(w);
            let start = deal_offset(offers.len(), per_page, self.studio.deals_page);
            let current = start / per_page;
            let pages = offers.len().div_ceil(per_page);
            let controls = if pages > 1 { 102. } else { 0. };
            d = d
                .child(label(
                    0.,
                    y,
                    w - 288. - controls,
                    "Скидки и новинки",
                    if w < 760. { 21. } else { 24. },
                    BOLD,
                    WHITE,
                ))
                .child(self.filters(w - 274. - controls, y - 18., false, cx));
            if pages > 1 {
                for (idx, arrow, dest) in [
                    (0, "left", (current + pages - 1) % pages),
                    (1, "right", (current + 1) % pages),
                ] {
                    d = d.child(round(
                        format!("deals-{idx}"),
                        w - 84. + idx as f32 * 46.,
                        y - 19.,
                        38.,
                        arrow,
                        A::Ui(Cmd::DealsPage(dest, if idx == 0 { -1 } else { 1 })),
                        cx,
                    ));
                }
            }
            y += 52.;
            let pages = pages.max(1);
            let wide = w >= 860. && offers.len() / pages >= 3;
            let side = if wide { (w * 0.49).floor() } else { 0. };
            let art_h = (side * 0.53).round();
            let bh = if wide {
                art_h + 77.
            } else {
                offers.len().min(per_page) as f32 * 95.
            };
            if y + bh > self.scroll - 96. && y < self.scroll + h + 155. {
                if page.complete
                    && self.scroll == self.target
                    && pages > 1
                    && self.studio.deals_motion.offset == 0.
                {
                    let mut warm = self.shop_index(page).warm.borrow_mut();
                    let next = deal_range((current + 1) % pages, pages, offers.len());
                    for (n, (_, _, offer, _)) in offers[next].iter().enumerate() {
                        if n == 0 && wide {
                            let key = offer.poster.unwrap_or(offer.cover);
                            warm.add(key, Feature);
                            if art::has_logo(key) {
                                warm.add(key, Logo);
                            }
                        } else {
                            warm.add(offer.cover, Small);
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
                if wide {
                    let pad = self.studio.pad;
                    let full = w + 2. * pad;
                    let height = bh + 56.;
                    let mut bg = rect(-pad, y - 2., full, height).overflow_hidden();
                    for p in (cursor.floor() as i32)..=(cursor.ceil() as i32) {
                        let page = p.rem_euclid(pages as i32) as usize;
                        if let Some((_, _, o, _)) =
                            offers[deal_range(page, pages, offers.len())].first()
                        {
                            bg = bg.child(
                                picture(o.poster.unwrap_or(o.cover), Small, full, height, 0.)
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .opacity(0.12 * (1. - (p as f32 - cursor).abs())),
                            );
                        }
                    }
                    d = d.child(
                        bg.child(fade(full, height, 180., 0x181818ff, 0x18181800, 0.43))
                            .child(fade(full, height, 0., 0x181818ff, 0x18181800, 0.55)),
                    );
                }
                let mut viewport = rect(0., y + (1. - t) * 6., w, bh)
                    .overflow_hidden()
                    .opacity(t);
                for p in (cursor.floor() as i32)..=(cursor.ceil() as i32) {
                    let id = p.rem_euclid(pages as i32) as usize;
                    let batch = &offers[deal_range(id, pages, offers.len())];
                    let mut group = rect(((p as f32 - cursor) * (w + 20.)).round(), 0., w, bh)
                        .overflow_hidden();
                    let y = 0.;
                    for (idx, &(new, epic, ref o, action)) in batch.iter().enumerate() {
                        let primary = wide && idx == 0;
                        let saving = if o.sale > 0 {
                            format!("-{}%", o.sale)
                        } else if new {
                            "Новинка".to_owned()
                        } else {
                            String::new()
                        };
                        let name = format!("deal-{epic}-{}", o.id);
                        if primary {
                            let hero = rect(0., y, side, bh)
                                .child(Self::offer_banner(o, side, art_h))
                                .child(cover_outline(side, art_h, 14.))
                                .child(label(
                                    1.,
                                    art_h + 25.,
                                    side - 88.,
                                    o.name.clone(),
                                    20.,
                                    BOLD,
                                    WHITE,
                                ))
                                .child(self.price_line(
                                    1.,
                                    art_h + 54.,
                                    (side - 78.).min(276.),
                                    o,
                                    epic,
                                ))
                                .child(
                                    label(side - 76., art_h + 25., 74., saving, 17., MED, GREEN)
                                        .text_align(TextAlign::Right),
                                );
                            group = group
                                .child(click(name, hero, action, cx).hover(|s| s.opacity(0.85)));
                            continue;
                        }
                        let nth = idx - usize::from(wide);
                        let x = if wide { side + 25. } else { 0. };
                        let rw = w - x;
                        let row_h = if wide {
                            (bh + 12.) / (batch.len() - 1) as f32
                        } else {
                            95.
                        };
                        let rh = (row_h - 12.).min(119.);
                        let pic = (rh * 1.745).round().min(rw * 0.359);
                        let tx = pic + 16.;
                        let top = y + row_h * nth as f32;
                        let row = rect(x, top, rw, rh)
                            .rounded(px(11.))
                            .child(picture(o.cover, Small, pic, rh, 10.))
                            .child(cover_outline(pic, rh, 10.))
                            .child(label(
                                tx,
                                rh * 0.5 - 14.,
                                rw - tx - 8.,
                                o.name.clone(),
                                16.,
                                MED,
                                WHITE,
                            ))
                            .child(self.price_line(
                                tx,
                                rh * 0.5 + 14.,
                                (rw - tx - 72.).min(253.),
                                o,
                                epic,
                            ))
                            .child(
                                label(
                                    rw - 69.,
                                    rh * 0.5 + 14.,
                                    65.,
                                    saving,
                                    14.,
                                    MED,
                                    if o.sale > 0 { GREEN } else { MUTED },
                                )
                                .text_align(TextAlign::Right),
                            );
                        group =
                            group.child(click(name, row, action, cx).hover(|s| s.bg(rgb(PANEL))));
                    }
                    viewport = viewport.child(group);
                }
                d = d.child(viewport);
            }
            y += bh;
            y += 70.;
        }
        if page.is_none_or(|p| !p.complete) {
            return (d.child(self.loading_rows(0., y, w, 3)), y + 280.);
        }
        if !show_steam && page.is_none_or(|p| p.epic.is_empty() && p.epic_sales.is_empty()) {
            d = d
                .child(btn(
                    "epic-top",
                    0.,
                    y,
                    246.,
                    40.,
                    "Популярное в Epic Games",
                    "epic",
                    A::Ui(Cmd::Link(0, Link::Epic)),
                    cx,
                ))
                .child(label(
                    267.,
                    y + 20.,
                    w - 278.,
                    "Нет доступных предложений в вашем регионе",
                    15.,
                    REG,
                    MUTED,
                ));
            y += 70.;
        }
        if show_steam && page.is_none_or(|p| p.offers.is_empty() && p.new.is_empty()) {
            d = d
                .child(btn(
                    "steam-sales",
                    0.,
                    y,
                    246.,
                    40.,
                    "Открыть новинки Steam",
                    "steam",
                    A::Ui(Cmd::Link(0, Link::New)),
                    cx,
                ))
                .child(label(
                    267.,
                    y + 20.,
                    w - 278.,
                    if page.is_some_and(|p| p.complete) {
                        "Витрина Steam сейчас недоступна"
                    } else {
                        "Обновляем цены и предложения…"
                    },
                    15.,
                    REG,
                    MUTED,
                ));
            y += 70.;
        }
        (d, y)
    }
    fn offers(&self, mut d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        d = d
            .child(label(
                0.,
                y,
                w - 300.,
                "Сейчас со скидкой",
                23.,
                BOLD,
                WHITE,
            ))
            .child(label(
                0.,
                y + 32.,
                w - 250.,
                "Демоцена в выбранном регионе",
                14.,
                REG,
                MUTED,
            ))
            .child(self.filters(w - 274., y - 17., false, cx));
        let mut row = y + 68.;
        for (n, &(key, price, steam, epic)) in OFFERS.iter().enumerate() {
            if self.hidden(&self.games[self.index(key)]) {
                continue;
            }
            if self.shop_filter == Some(Store::Steam) && steam == 0 {
                continue;
            }
            if row + 117. >= self.scroll && row < h + self.scroll + 40. {
                let g = &self.games[self.index(key)];
                let pw = (w * 0.172).min(222.);
                let cell = (w * 0.222).min(296.);
                let start = w - cell * 2. - 56.;
                let mut offer = rect(0., row, w, 110.)
                    .bg(rgb(PANEL))
                    .rounded(px(13.))
                    .child(
                        rect(9., 9., pw, 92.)
                            .child(picture(key, Small, pw, 92., 9.))
                            .child(cover_outline(pw, 92., 9.)),
                    )
                    .child(label(
                        pw + 32.,
                        39.,
                        start - pw - 46.,
                        g.title.clone(),
                        17.,
                        MED,
                        WHITE,
                    ))
                    .child(label(
                        pw + 32.,
                        71.,
                        start - pw - 46.,
                        GENRES[genre(g)],
                        14.,
                        REG,
                        MUTED,
                    ))
                    .child(glyph(w - 38., 55., "right", 20., SOFT));
                for (j, (store, sale)) in [(Store::Steam, steam), (Store::Epic, epic)]
                    .into_iter()
                    .enumerate()
                {
                    if self.shop_filter.is_some_and(|s| s != store) {
                        continue;
                    }
                    let x = if self.shop_filter.is_some() {
                        start + cell
                    } else {
                        start + cell * j as f32
                    };
                    offer = offer
                        .child(rect(x, 25., 1., 60.).bg(rgb(EDGE)))
                        .child(glyph(x + 21., 35., store.icon(), 17., SOFT))
                        .child(label(
                            x + 46.,
                            35.,
                            cell - 50.,
                            store.label(),
                            14.,
                            MED,
                            SOFT,
                        ));
                    if sale == 0 {
                        offer = offer.child(label(
                            x + 21.,
                            70.,
                            cell - 33.,
                            "Нет предложения",
                            15.,
                            REG,
                            MUTED,
                        ));
                        continue;
                    }
                    offer = offer
                        .child(label(
                            x + 21.,
                            70.,
                            61.,
                            format!("-{sale}%"),
                            16.,
                            MED,
                            if sale >= steam.max(epic) {
                                GREEN
                            } else {
                                MUTED
                            },
                        ))
                        .child(label(
                            x + 86.,
                            70.,
                            cell - 91.,
                            money(price * (100 - sale) / 100),
                            17.,
                            BOLD,
                            WHITE,
                        ));
                }
                d = d.child(
                    click(
                        format!("sale{n}"),
                        offer,
                        A::Go(P::Game(self.index(key))),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            row += 122.;
        }
        (d, row + 32.)
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn deadlock_ranks_arena_games_above_unrelated_titles() {
    let games = crate::fixtures::library();
    let get = |key: &str| games.iter().find(|g| g.key == key).unwrap();
    let deadlock = get("deadlock");
    assert!(similarity(deadlock, get("overwatch")) > similarity(deadlock, get("cs2")));
    assert_eq!(similarity(deadlock, get("witcher")), 0.);
    let mut other = crate::fixtures::library()
        .into_iter()
        .find(|g| g.key == "witcher")
        .unwrap();
    other.key = "custom";
    other.tags = vec![19, 3859, 4182];
    let mut a = crate::fixtures::library()
        .into_iter()
        .find(|g| g.key == "deadlock")
        .unwrap();
    a.tags = vec![1718, 3814, 19, 3859, 4182];
    assert_eq!(similarity(&a, &other), 0.);
    other.tags.extend([1718, 3814]);
    assert!(similarity(&a, &other) > 0.);
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn no_missing_or_repeated_offer_across_page_boundaries() {
    for size in [4usize, 5] {
        for len in 1usize..30 {
            let pages = len.div_ceil(size);
            let ranges: Vec<_> = (0..pages).map(|p| deal_range(p, pages, len)).collect();
            assert!(ranges.iter().all(|r| !r.is_empty() && r.len() <= size));
            assert_eq!(
                ranges.into_iter().flatten().collect::<Vec<_>>(),
                (0..len).collect::<Vec<_>>()
            );
        }
    }
}

struct Topic {
    art: Option<&'static str>,
    tag: u32,
    name: &'static str,
    items: Vec<(Offer, studio::Product)>,
}
const TOPICS: &[(u32, &str)] = &[
    (0, "Лидеры продаж"),
    (1, "Скидки и мероприятия"),
    (21978, "Виртуальная реальность"),
    (1685, "Вместе с друзьями"),
    (1695, "Открытые миры"),
    (122, "Ролевые игры"),
    (1774, "Шутеры"),
    (1667, "Хорроры"),
    (9, "Стратегии"),
    (19, "Экшен"),
    (21, "Приключения"),
    (492, "Инди"),
    (599, "Симуляторы"),
    (701, "Спорт"),
    (699, "Гонки"),
    (1662, "Выживание"),
    (1742, "Глубокий сюжет"),
    (3942, "Научная фантастика"),
    (1684, "По следам фэнтези"),
    (4106, "Для компании"),
    (1741, "С тактическим подходом"),
    (1716, "Рогалики"),
    (3964, "Головоломки"),
    (3839, "От первого лица"),
    (4182, "Для одного игрока"),
];
impl Launcher {
    fn build_topics(
        &self,
        page: &Storefront,
        hidden: &std::collections::HashSet<u32>,
        reserved: &std::collections::HashSet<String>,
    ) -> Vec<Topic> {
        let mut topics = Vec::new();
        let day = library::now() / 86400;
        for &(tag, name) in TOPICS {
            let mut items = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut push = |o: &Offer, p: studio::Product| {
                let key = model::normalize(&o.name);
                if !self.blocked(0, &o.name)
                    && seen.insert(key.clone())
                    && !self
                        .games
                        .iter()
                        .any(|g| self.hidden(g) && g.matches_name(&o.name))
                {
                    items.push((o.clone(), p))
                }
            };
            let applies = |o: &Offer| match tag {
                0 => true,
                1 => o.sale > 0,
                _ => o.tags.contains(&tag),
            };
            let mut steam = page
                .best
                .iter()
                .chain(
                    page.offers
                        .iter()
                        .chain(&page.sale)
                        .chain(&page.new)
                        .filter(|_| tag != 0),
                )
                .filter(|o| !hidden.contains(&o.id) && applies(o));
            let mut epic = page.epic_sales.iter().enumerate().filter(|(_, r)| {
                !r.steam.is_some_and(|id| hidden.contains(&id)) && applies(&r.offer)
            });
            loop {
                let (s, e) = (steam.next(), epic.next());
                if s.is_none() && e.is_none() {
                    break;
                }
                if let Some(o) = s {
                    push(o, studio::Product::Steam(o.id))
                }
                if let Some((n, r)) = e {
                    push(&r.offer, studio::Product::Epic(n))
                }
            }
            if tag > 1 {
                items.sort_by_cached_key(|(o, _)| {
                    (
                        reserved.contains(&model::normalize(&o.name)),
                        std::cmp::Reverse(page.weight(o)),
                        (o.id as u64 ^ day).wrapping_mul(11400714819323198485),
                    )
                })
            }
            if !items.is_empty() {
                topics.push(Topic {
                    art: None,
                    tag,
                    name,
                    items,
                });
            }
        }
        topics.sort_by_key(|t| {
            (
                t.tag.min(2),
                std::cmp::Reverse(page.affinity.get(&t.tag).copied().unwrap_or_default()),
                (t.tag as u64 ^ day).wrapping_mul(11400714819323198485),
            )
        });
        let mut pics = std::collections::HashSet::new();
        for topic in &mut topics {
            if let Some(n) = topic.items.iter().position(|(o, _)| pics.insert(o.cover)) {
                topic.art = Some(topic.items[n].0.cover)
            }
        }
        topics
    }
    fn discovery(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        mut y: f32,
        search: bool,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref().filter(|s| s.complete) else {
            return if search {
                (d.child(self.loading_rows(0., y, w, 3)), h)
            } else {
                (d, y)
            };
        };
        let idx = self.shop_index(page);
        let selected = if search {
            self.studio
                .explore
                .and_then(|id| idx.topics.iter().find(|t| t.tag as usize == id))
        } else {
            None
        };
        let mut used = self.showcased(page);
        used.extend(
            idx.deals
                .iter()
                .map(|(_, _, o, _)| model::normalize(&o.name)),
        );
        let mut emitted = 0;
        for topic in &idx.topics {
            let banner = search && selected.is_none();
            if selected.is_some_and(|t| t.tag != topic.tag)
                || (!search && (topic.tag < 2 || emitted >= 6))
            {
                continue;
            }
            if banner {
                let n = emitted;
                let cw = (w - 16.) * 0.5;
                let x = (n % 2) as f32 * (cw + 16.);
                let top = y + (n / 2) as f32 * 117.;
                if top + 104. > self.scroll && top < self.scroll + h + 60. {
                    let color = [0x6a2c91aa, 0x126b6caa, 0x314998aa, 0x89373eaa][n % 4];
                    let card = rect(x, top, cw, 103.)
                        .rounded(px(14.))
                        .overflow_hidden()
                        .child(picture(
                            topic.art.unwrap_or(topic.items[0].0.cover),
                            Small,
                            cw,
                            103.,
                            14.,
                        ))
                        .child(rect(0., 0., cw, 103.).bg(rgba(color)).rounded(px(14.)))
                        .child(
                            rect((cw - 246.) / 2., 30., 246., 43.)
                                .rounded_full()
                                .bg(rgba(0x101014ca))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(font(topic.name, 16., BOLD, WHITE)),
                        );
                    d = d.child(
                        click(
                            format!("browse-topic-{n}"),
                            card,
                            A::Ui(Cmd::Explore(Some(topic.tag as usize))),
                            cx,
                        )
                        .hover(|s| s.opacity(0.82)),
                    );
                }
                emitted += 1;
                continue;
            }
            let mut cols = if w > 1040. { 4 } else { 3 };
            if !search && emitted % 2 == 0 {
                cols -= 1;
            }
            let items = topic
                .items
                .iter()
                .filter(|(o, _)| search || !used.contains(&model::normalize(&o.name)))
                .take(if search { usize::MAX } else { cols })
                .collect::<Vec<_>>();
            if !search && items.len() < cols {
                continue;
            }
            let cw = (w + 16.) / cols as f32 - 16.;
            let ph = (cw * 0.55).min(290.);
            let step = ph + 79.;
            let rows = items.len().div_ceil(cols);
            let height = rows as f32 * step + 79.;
            let show = y + height > self.scroll - 60. && y < self.scroll + h + 50.;
            if show {
                let t = if self.motion {
                    motion::smooth(((self.scroll + h - y) / 100.).clamp(0., 1.))
                } else {
                    1.
                };
                let mut section = rect(0., y + 9. * (1. - t), w, height).opacity(t);
                if !search && emitted % 3 == 0 {
                    let pad = self.studio.pad;
                    let full = w + 2. * pad;
                    section = section.child(
                        rect(-pad, -40., full, height)
                            .child(picture(items[0].0.cover, Small, full, height, 0.).opacity(0.12))
                            .child(fade(full, height, 180., 0x181818ff, 0x18181800, 0.44))
                            .child(fade(full, height, 0., 0x181818ff, 0x18181800, 0.55)),
                    );
                }
                section = section.child(label(0., 0., w - 180., topic.name, 23., BOLD, WHITE));
                if search {
                    section = section.child(chip(
                        "other-topics",
                        w - 168.,
                        -19.,
                        168.,
                        "Все подборки",
                        false,
                        A::Ui(Cmd::Explore(None)),
                        cx,
                    ));
                }
                for (n, (o, p)) in items.iter().copied().enumerate() {
                    let top = 36. + (n / cols) as f32 * step;
                    if y + top + step < self.scroll || y + top > self.scroll + h + 60. {
                        continue;
                    }
                    let card = rect((n % cols) as f32 * (cw + 16.), top, cw, step - 10.)
                        .child(picture(o.cover, Small, cw, ph, 13.))
                        .child(label(0., ph + 20., cw, o.name.clone(), 16., MED, WHITE))
                        .child(self.price_line(
                            0.,
                            ph + 44.,
                            cw,
                            o,
                            matches!(p, studio::Product::Epic(_)),
                        ));
                    section = section.child(
                        click(
                            format!("topic-{}-{n}", topic.tag),
                            card,
                            A::Ui(Cmd::Product(*p)),
                            cx,
                        )
                        .hover(|s| s.opacity(0.84)),
                    );
                }
                d = d.child(section);
            }
            for (o, _) in items {
                used.insert(model::normalize(&o.name));
            }
            y += height;
            emitted += 1;
        }
        if search && selected.is_none() {
            y += emitted.div_ceil(2) as f32 * 117.;
        }
        (d, y + 15.)
    }
}

#[cfg(all(test, feature = "previews"))]
mod visibility_tests {
    use super::{library, studio, Launcher, Offer, Storefront, P};
    use gpui::{div, prelude::*};
    use std::time::Instant;
    #[gpui::test]
    fn hidden_game_skipped_in_all_shelves(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("deadlock");
            let id = a.games[i].steam;
            let name = a.games[i].title.clone();
            let steam = Offer {
                id,
                name: name.clone(),
                tags: vec![19],
                sale: 50,
                cost: "20 USD".into(),
                cover: "deadlock",
                intro: String::new(),
                epic: true,
                poster: Some("deadlock"),
            };
            let mut epic = steam.clone();
            epic.id = 0;
            a.rt.shop = Some(Storefront {
                best: vec![steam.clone()],
                offers: vec![steam.clone()],
                gifts: vec![steam.clone()],
                chart: vec![library::network::Ranked {
                    offer: steam,
                    released: library::now() - 60,
                    date: "today".into(),
                }],
                epic_sales: vec![library::network::EpicSale {
                    offer: epic,
                    steam: None,
                    rank: 0,
                    score: 0,
                    slug: "example".into(),
                }],
                complete: true,
                ..Default::default()
            });
            a.page = P::Shop;
            assert!(!a.shop_index(a.rt.shop.as_ref().unwrap()).topics.is_empty());
            a.game_action(i, studio::GameAction::Hide, cx);
            let idx = a.shop_index(a.rt.shop.as_ref().unwrap());
            assert!(
                idx.hidden.contains(&id)
                    && idx.topics.is_empty()
                    && idx.personal.is_empty()
                    && idx.pool.is_empty()
                    && idx.deals.is_empty()
                    && idx.epic_deal.is_none()
            );
            for page in [P::Home, P::Shop, P::Games, P::Game(0)] {
                a.page = page;
                assert!(!a.recommendations(0).contains(&i));
                assert_eq!(a.giveaways(div(), 990., 123., cx).1, 123.);
                assert_eq!(a.release_chart(div(), 990., 780., 123., cx).1, 123.);
                a.open_product(studio::Product::Epic(0));
                assert!(a.page == page);
            }
            a.games[i].title = "Removed".to_owned();
            a.refresh_hidden();
            assert!(a.blocked(0, &name));
        });
    }
}
