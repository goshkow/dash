use super::pages::money;
use super::*;
use fixtures::OFFERS;
use gpui::StyledImage;
use library::network::{Offer, Storefront};
use std::collections::{HashMap, HashSet};
#[cfg(any(test, feature = "previews"))]
mod preview;
mod search;
mod sections;
pub(crate) use search::SearchFilters;
pub(crate) use sections::{bound_quote, short_cost, text_width, Quote, ALL_GAMES};

impl Launcher {
    // Keep an Epic capsule (including the no-poster fallback) or Steam
    // portrait exactly as the catalog drew it during the transition.
    pub(super) fn shop_poster(&self, game: &Game, w: f32, h: f32, r: f32) -> Div {
        let row = self.rt.shop_index.get().and_then(|index| {
            index.pool.iter().find(|row| {
                (game.steam != 0 && row.steam_id == Some(game.steam))
                    || (!game.epic_slug.is_empty()
                        && row.epic_index.is_some_and(|n| {
                            self.rt
                                .shop
                                .as_ref()
                                .and_then(|s| s.epic_sales.get(n))
                                .is_some_and(|o| o.slug == game.epic_slug)
                        }))
            })
        });
        row.map_or_else(
            || poster(game, w, h, r),
            |row| sections::portrait(&row.offer, w, h, r),
        )
    }

    pub(super) fn shop_click(&self, id: String, tile: Div, action: A, cx: &mut Cx) -> Button {
        self.bound_shop_click(id, tile, action, cx, None)
    }

    fn shop_art_click(
        &self,
        id: String,
        tile: Div,
        action: A,
        cx: &mut Cx,
        artwork: [f32; 4],
    ) -> Button {
        self.bound_shop_click(id, tile, action, cx, Some(artwork))
    }

    fn bound_shop_click(
        &self,
        mut id: String,
        tile: Div,
        action: A,
        cx: &mut Cx,
        artwork: Option<[f32; 4]>,
    ) -> Button {
        use std::{
            fmt::Write,
            hash::{DefaultHasher, Hash, Hasher},
        };
        let source = match action {
            A::Ui(Cmd::Product(source) | Cmd::ProductAt(source, _)) => source,
            A::Ui(Cmd::External(Route::Free(n))) => studio::Product::Free(n),
            _ => return click(id, tile, action, cx),
        };
        let Some(target) = crate::product::ShopProduct::bind(self, source) else {
            return tile.id(ElementId::Name(id.into()));
        };
        // A new game in the same slot must not inherit the previous mouse-down.
        // The hash is for GPUI state only. Dispatch checks all identity fields.
        let mut state = DefaultHasher::new();
        target.hash(&mut state);
        write!(&mut id, "-{:x}", state.finish()).unwrap();
        let (page, popup) = (self.page, self.popup);
        bound_click(id, tile, action, cx, artwork, move |app| {
            if app.page != page || app.popup != popup {
                return None;
            }
            let current = target.resolve(app)?;
            Some(A::Ui(match (action, current) {
                (A::Ui(Cmd::ProductAt(_, from)), _) => Cmd::ProductAt(current, from),
                (A::Ui(Cmd::Product(_)), _) => Cmd::Product(current),
                (A::Ui(Cmd::External(Route::Free(_))), studio::Product::Free(n)) => {
                    Cmd::External(Route::Free(n))
                }
                _ => return None,
            }))
        })
    }
}

// Product ids from different stores can coincide numerically. Keep the route
// attached to the offer throughout sorting, filtering and pagination.
pub(crate) struct CatalogRow {
    pub(crate) offer: Offer,
    pub(crate) product: studio::Product,
    key: String,
    label: String,
    steam_id: Option<u32>,
    epic_index: Option<usize>,
    pub(crate) ranks: [Option<usize>; 3],
    score: i32,
}
// A family is a hint for spacing on discovery surfaces only. It must never
// affect ownership, price comparisons or the product opened on a click.
fn series_hint(title: &str) -> Option<String> {
    let mut parts = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let first = parts.next()?;
    let first = if first.eq_ignore_ascii_case("the") {
        parts.next()?
    } else {
        first
    };
    let second = parts.next()?;
    if first.chars().count() + second.chars().count() < 6 || second.chars().all(char::is_numeric) {
        return None;
    }
    Some(format!("{first} {second}").to_lowercase())
}

fn space_series(order: &mut [usize], pool: &[CatalogRow]) {
    let mut repeats = HashMap::<String, usize>::new();
    // Keep a second title in range for the next shuffle. Reserve room for
    // other series in both the six hero slots and the randomized card row.
    let mut adjusted = vec![0; pool.len()];
    for (rank, &index) in order.iter().enumerate() {
        let delay = series_hint(&pool[index].offer.name).map_or(0, |key| {
            let count = repeats.entry(key).or_default();
            *count += 1;
            (*count - 1) * 16
        });
        adjusted[index] = rank + delay;
    }
    order.sort_by_key(|&i| adjusted[i]);
}

impl CatalogRow {
    pub(crate) fn personal_heading(&self) -> &'static str {
        if self.score == 0 {
            "Стоит попробовать"
        } else {
            "Для вас"
        }
    }

    // A permanently free game belongs on the free shelf even if the other
    // store is promoting a paid package or a temporary giveaway.
    fn prefer_epic(steam: &Offer, epic: &Offer, region: library::Region) -> bool {
        let priority = |offer: &Offer| {
            let free = offer.cost == "Бесплатно";
            (
                free && offer.sale == 0,
                free,
                crate::product::paid_label(&offer.cost),
            )
        };
        let a = priority(steam);
        let b = priority(epic);
        if a != b || !a.2 {
            return b > a;
        }
        // Compare payable prices, never percentages of different list prices.
        // For incomparable offers keep the first seller and show both quotes.
        match crate::product::Rates::catalog_order(&steam.cost, &epic.cost, region) {
            Some(std::cmp::Ordering::Greater) => true,
            Some(std::cmp::Ordering::Equal) => epic.sale > steam.sale,
            _ => false,
        }
    }

    fn combined_rank(
        &self,
        page: &Storefront,
        steam: &HashMap<u32, usize>,
        epic: &HashMap<String, usize>,
    ) -> Option<usize> {
        let a = self.steam_id.and_then(|id| steam.get(&id));
        let b = self
            .epic_index
            .and_then(|n| page.epic_sales.get(n))
            .and_then(|row| epic.get(&model::normalize(&row.offer.name)));
        a.into_iter().chain(b).copied().min()
    }

    pub(crate) fn played_rank(&self, page: &Storefront) -> Option<usize> {
        self.combined_rank(page, &page.played, &page.epic_played)
    }

    pub(crate) fn free_rank(&self, page: &Storefront) -> Option<usize> {
        if self.offer.sale != 0 || self.offer.cost != "Бесплатно" {
            return None;
        }
        self.combined_rank(page, &page.free_rank, &page.epic_free_rank)
    }

    pub(crate) fn reason<'a>(&self, page: &'a Storefront, app: &Launcher) -> Option<&'a str> {
        if self
            .steam_id
            .is_some_and(|id| page.steam_ranks.contains_key(&id))
        {
            return Some("По вашим интересам в Steam");
        }
        self.epic_index
            .and_then(|_| page.epic_reasons.get(&self.key))
            .filter(|reason| {
                app.games
                    .iter()
                    .any(|g| g.epic_licenses().any(|key| key == reason.item) && app.public_game(g))
            })
            .map(|r| r.text.as_str())
    }

    fn epic(&self) -> bool {
        matches!(self.product, studio::Product::Epic(_))
    }
    fn action(&self) -> A {
        A::Ui(Cmd::Product(self.product))
    }
    fn tab_order(&self, tab: usize) -> Option<usize> {
        match tab {
            0 => Some(0),
            1..=3 => self.ranks[tab - 1],
            4 if self.offer.sale > 0 => Some(100usize.saturating_sub(self.offer.sale as usize)),
            _ => None,
        }
    }
}

pub(crate) fn catalog(
    page: &Storefront,
    only: Option<Store>,
    hidden: &HashSet<u32>,
    blocked: impl Fn(u32, &str) -> bool,
) -> Vec<CatalogRow> {
    let mut steam_ranks: HashMap<u32, [Option<usize>; 3]> = HashMap::new();
    for (tab, group) in [&page.best, &page.coming, &page.new]
        .into_iter()
        .enumerate()
    {
        for (i, o) in group.iter().enumerate() {
            steam_ranks.entry(o.id).or_default()[tab].get_or_insert(i);
        }
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut ids = HashMap::new();
    let mut steam = Vec::new();
    let mut epic = Vec::new();
    if only != Some(Store::Epic) {
        // Extra pages are appended below the ranked shelf to keep scroll stable.
        for o in page.editorial() {
            if o.id == 0
                || hidden.contains(&o.id)
                || blocked(o.id, &o.name)
                || ids.contains_key(&o.id)
            {
                continue;
            }
            let key = model::normalize(&o.name);
            if key.is_empty() || seen.contains_key(&key) {
                continue;
            }
            ids.insert(o.id, steam.len());
            seen.insert(key.clone(), steam.len());
            steam.push(CatalogRow {
                key,
                label: format!("steam:{}", o.id),
                offer: o.clone(),
                product: studio::Product::Steam(o.id),
                steam_id: Some(o.id),
                epic_index: None,
                score: page.weight(o).saturating_add(
                    page.steam_ranks
                        .get(&o.id)
                        .map_or(0, |p| 100 - 2 * (*p).min(32) as i32),
                ),
                ranks: steam_ranks.get(&o.id).copied().unwrap_or_default(),
            });
        }
    }
    if only != Some(Store::Steam) {
        let mut keys = HashSet::new();
        for (n, item) in page.epic_sales.iter().enumerate() {
            let o = &item.offer;
            let id = item.steam.unwrap_or_default();
            if (id != 0 && hidden.contains(&id)) || blocked(id, &o.name) {
                continue;
            }
            let key = model::normalize(&o.name);
            if key.is_empty() || !keys.insert(key.clone()) {
                continue;
            }
            let ranks = page.epic_sections.get(&key).copied().unwrap_or_default();
            let score = item.score.max(page.weight(o));
            // A linked AppID survives localization. Do not associate a second
            // edition with this price just because its marketing name matches.
            if let Some(&i) = ids.get(&id).or_else(|| seen.get(&key)) {
                let row = &mut steam[i];
                if row.epic_index.is_some() || id != 0 && row.steam_id != Some(id) {
                    continue;
                }
                row.epic_index = Some(n);
                row.score = row.score.max(score);
                for (rank, epic_rank) in row.ranks.iter_mut().zip(ranks) {
                    if let Some(epic_rank) = epic_rank {
                        *rank = Some(rank.map_or(epic_rank, |r| r.min(epic_rank)))
                    }
                }
                let mut tags = row.offer.tags.clone();
                tags.extend(&o.tags);
                tags.sort_unstable();
                tags.dedup();
                // Keep the selected price, badge and click target together.
                if CatalogRow::prefer_epic(&row.offer, o, page.region) {
                    let previous = std::mem::replace(&mut row.offer, o.clone());
                    row.offer.poster = row.offer.poster.or(previous.poster);
                    if row.offer.intro.is_empty() {
                        row.offer.intro = previous.intro
                    }
                    row.product = studio::Product::Epic(n);
                    row.offer.id = n as u32;
                }
                row.offer.epic = true;
                row.offer.tags = tags;
            } else {
                let mut offer = o.clone();
                offer.id = n as u32;
                epic.push(CatalogRow {
                    label: format!("epic:{key}"),
                    steam_id: item.steam.filter(|&id| id > 0 && only != Some(Store::Epic)),
                    epic_index: Some(n),
                    key,
                    offer,
                    product: studio::Product::Epic(n),
                    score,
                    ranks,
                });
            }
        }
    }
    // Preserve each platform's relative ranking. A larger inventory should not
    // push all recommendations from a smaller library below the fold.
    steam.sort_by_key(|r| std::cmp::Reverse(r.score));
    epic.sort_by_key(|r| std::cmp::Reverse(r.score));
    let mut result = Vec::with_capacity(steam.len() + epic.len());
    let mut a = steam.into_iter();
    let mut b = epic.into_iter();
    while a.len() + b.len() > 0 {
        result.extend(a.next());
        result.extend(b.next());
    }
    result
}
type Deal = (A, bool, Offer);
struct GiveawayCard<'a> {
    title: &'a str,
    store: Store,
    ends: u64,
    also_steam: Option<u64>,
    product: Option<studio::Product>,
    file: Option<std::path::PathBuf>,
    key: Option<&'static str>,
}

fn gift_date(at: u64, upcoming: bool) -> String {
    let prefix = if upcoming {
        "Откроется"
    } else {
        "До"
    };
    i64::try_from(at)
        .ok()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map(|t| {
            format!(
                "{prefix} {}",
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%d.%m · %H:%M")
            )
        })
        .unwrap_or_else(|| "Срок уточняется".into())
}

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

    fn take_for_frame(&mut self, enabled: bool) -> Option<(&'static str, art::Kind)> {
        if !enabled {
            return None;
        }
        self.queued.pop_front()
    }
}

// Rebuild the ranking only on store, library or filter changes.
pub(crate) struct ShopIndex {
    topics: Vec<Topic>,
    warm: std::cell::RefCell<WarmArt>,
    hidden: std::collections::HashSet<u32>,
    deals: Vec<Deal>,
    featured_sales: Vec<Offer>,
    biggest_cut: Option<Offer>,
    epic_deal: Option<usize>,
    pool: Vec<CatalogRow>,
    all: Vec<usize>,
    extra: Vec<CatalogRow>,
    personal: Vec<usize>,
    personal_keys: Vec<(String, u64)>,
}

impl ShopIndex {
    pub(crate) fn personal_offers(&self) -> impl Iterator<Item = (&Offer, bool)> {
        self.personal.iter().map(|&i| {
            let item = &self.pool[i];
            (&item.offer, item.epic())
        })
    }
}

pub(crate) fn offer_genres(offer: &Offer) -> String {
    let mut names = Vec::new();
    for &tag in &offer.tags {
        if let Some(&(_, label)) = TOPICS.iter().find(|&&(id, _)| id > 1 && id == tag) {
            if !names.contains(&label) {
                names.push(label);
            }
        }
        if names.len() == 3 {
            break;
        }
    }
    names.join("  ·  ")
}

pub(crate) fn offer_summary(offer: &Offer) -> String {
    let intro = offer.intro.trim();
    if intro.is_empty() || intro.eq_ignore_ascii_case(offer.name.trim()) {
        offer_genres(offer)
    } else {
        intro.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

const DEALS_PER_PAGE: usize = 7;
fn deal_offset(len: usize, size: usize, page: usize) -> usize {
    page.min(len.saturating_sub(1) / size) * size
}
// Distribute the remainder between pages so the last slide also gets a feature.
fn deal_range(page: usize, pages: usize, len: usize) -> std::ops::Range<usize> {
    (page * len).div_ceil(pages)..((page + 1) * len).div_ceil(pages)
}

// Keep the leading pick and the order within each store. Only promote an
// offer if the entire visible batch would otherwise come from one provider.
fn mix_batch<T>(items: &mut [T], count: usize, epic: impl Fn(&T) -> bool) -> bool {
    if count < 2 || items.len() <= count {
        return false;
    }
    let first = epic(&items[0]);
    let Some(other) = items.iter().position(|row| epic(row) != first) else {
        return false;
    };
    if other >= count {
        items[count / 2..=other].rotate_right(1);
    }
    true
}

fn mix_deals<T>(items: &mut [T], size: usize, epic: impl Fn(&T) -> bool) {
    let pages = items.len().div_ceil(size);
    for page in 0..pages {
        let batch = deal_range(page, pages, items.len());
        if !mix_batch(&mut items[batch.start..], batch.len(), &epic) {
            break;
        }
    }
}

fn reserve_deals(used: &mut HashSet<String>, deals: &[Deal]) {
    // Paging through a long sale must not remove the whole catalog from
    // discovery. Give the first slide lower priority on the other shelves.
    let pages = deals.len().div_ceil(DEALS_PER_PAGE).max(1);
    let first = &deals[deal_range(0, pages, deals.len())];
    used.extend(first.iter().map(|(_, _, o)| model::normalize(&o.name)));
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
fn broad_tag(id: u32) -> bool {
    matches!(
        id,
        19 | 21 | 4182 | 3859 | 597 | 492 | 113 | 4106 | 1742 | 3839 | 599 | 1775 | 493 | 4136
    )
}
pub(super) fn similarity(a: &Game, b: &Game) -> f32 {
    if a.uid == b.uid || (a.steam != 0 && a.steam == b.steam) {
        return 0.;
    }
    // Broad store labels such as multiplayer or action aren't enough by themselves.
    let mut matches = 0;
    let mut weight = 0.;
    for (n, t) in a.tags.iter().enumerate() {
        if broad_tag(*t) {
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
// Use the measured position, not the animation clock. On reversal and on
// the last frame the outermost full card regains its exact original colours.
fn edge_opacity(position: f32) -> f32 {
    let f = position.rem_euclid(1.);
    motion::smooth(f.min(1. - f) * 5.)
}
pub(super) fn moving_edges(mut strip: Div, w: f32, h: f32, position: f32, span: f32) -> Div {
    let a = edge_opacity(position);
    if a > 0. {
        let span = span.min(w * 0.15);
        for (x, angle) in [(0., 90.), (w - span, 270.)] {
            strip = strip.child(
                fade(span, h, angle, 0x181818ff, 0x18181800, 1.)
                    .left(px(x))
                    .opacity(a),
            );
        }
    }
    strip
}

#[core::prelude::v1::test]
fn store_edges_clear_at_rest_and_fade_equally_on_reversal() {
    for tick in -200..=200 {
        let x = tick as f32 / 100.;
        assert!((edge_opacity(x) - edge_opacity(-x)).abs() < 0.00001);
        if tick % 100 == 0 {
            assert_eq!(edge_opacity(x), 0.);
        }
        if tick % 100 == 50 {
            assert_eq!(edge_opacity(x), 1.);
        }
    }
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
            || self.studio.explore.is_some()
            || self.in_store_search()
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
        if let Some(key) = warm.take_for_frame(crate::allow_loading_frames(w)) {
            let _ = w.get_asset::<art::Art>(&key, cx);
            if !warm.queued.is_empty() {
                w.request_animation_frame();
            }
        }
    }

    pub(super) fn offer_banner(o: &library::network::Offer, w: f32, h: f32) -> Div {
        // Store capsules already carry branding. The optional logo slot can
        // itself be a complete opaque capsule, never composite it over this.
        let fallback = o.poster.filter(|key| *key != o.cover);
        rect(0., 0., w, h)
            .overflow_hidden()
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .child(picture(o.cover, Feature, w, h, 14.).with_fallback(move || {
                div()
                    .children(fallback.map(|key| picture(key, Feature, w, h, 14.)))
                    .into_any_element()
            }))
    }
    pub(super) fn updating_epic_prices(&self) -> bool {
        self.rt.shop_refresh
            && self.region.includes(Store::Epic)
            && self.rt.shop.as_ref().is_some_and(|page| {
                page.region == self.region && !page.complete && page.epic_prices.is_empty()
            })
    }

    fn provider_prices(
        &self,
        x: f32,
        mid: f32,
        width: f32,
        item: &library::search::Match,
        steam: Option<&str>,
        epic: Option<&str>,
        cx: &Cx,
    ) -> Div {
        let mut line = rect(x, mid - 20., width, 40.);
        let count = steam.is_some() as usize + epic.is_some() as usize;
        let slot = (width / count.max(1) as f32).min(248.);
        let mut prices = [steam.map(|v| ("steam", v)), epic.map(|v| ("epic", v))];
        if let [Some(a), Some(b)] = prices {
            let quotes = [(a.0, a.1.to_owned()), (b.0, b.1.to_owned())];
            if (b.1 == "Бесплатно" && a.1 != "Бесплатно")
                || self.rt.rates.compare(&quotes, self.region).0 == Some(1)
            {
                prices.swap(0, 1);
            }
        }
        for (i, (icon, current)) in prices.into_iter().flatten().enumerate() {
            let epic = icon == "epic";
            let mut q = Quote {
                current,
                previous: None,
                sale: 0,
            };
            // Search prices alone have no discount provenance. Match an exact
            // app or slug with the same live quote before decorating a result.
            if let Some(page) = self.rt.shop.as_ref().filter(|p| p.region == self.region) {
                let offer = if epic {
                    let slug = item.epic_slug.trim_end_matches("/home");
                    page.epic_sales
                        .iter()
                        .find(|row| {
                            !slug.is_empty()
                                && row.slug.trim_end_matches("/home") == slug
                                && row.offer.name == item.title
                                && row.offer.cost == current
                        })
                        .map(|r| &r.offer)
                } else {
                    item.steam.as_ref().and_then(|(id, _)| {
                        page.listings()
                            .find(|r| r.id == *id && r.sale > 0 && r.cost == current)
                    })
                };
                if let Some(o) = offer {
                    q = bound_quote(self, page, o, epic, current);
                }
            }
            line = line.child(
                self.quote_line(q, epic, slot - 10., cx)
                    .left(px(i as f32 * slot)),
            );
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
        let source = ArtSource::cards(self.page);
        Self::game_thumbnail(source, game, w, h, r, t)
    }

    fn game_thumbnail(source: ArtSource, game: &Game, w: f32, h: f32, r: f32, t: f32) -> Div {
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
        let banner = source.key(game, Small);
        let logo = source.key(game, Logo);
        if source.embedded_title(game) {
            return layer.child(
                picture(banner, Small, w, h, r)
                    .with_loading(fallback.clone())
                    .with_fallback(fallback),
            );
        }
        if source == ArtSource::Library && local_art_fallback(game, Small) {
            layer = layer.child(local_background(game, w, h, r));
        } else if banner != "custom" {
            layer = layer.child(picture(banner, Small, w, h, r));
        }
        let dark = art::dark_logo(logo);
        let shade = if dark { 0xfffdf248 } else { 0x06060968 };
        layer = layer.child(
            rect(0., 0., w, h)
                .rounded(px(r))
                .bg(rgba(shade))
                .opacity(1. - 0.30 * t),
        );
        if source == ArtSource::Library && local_art_fallback(game, Logo) {
            return layer.child(
                rect(w * 0.05, h * 0.06, w * 0.90, h * 0.88)
                    .child(local_mark(game, w * 0.90, h * 0.88, true)),
            );
        }
        if !art::has_logo(logo) {
            return layer.child(fallback());
        }
        // Use the same cropped, contrast-tested asset as the hero. A fixed
        // contain box keeps the mark centred even before its ratio is known.
        let (mw, mh) = (w * (0.71 + 0.035 * t), h * (0.54 + 0.025 * t));
        layer = layer.child(
            picture(logo, Logo, mw, mh, 0.)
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
    pub(super) fn recommendations(&self, filter: usize) -> Vec<usize> {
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
                    let g = &self.games[id];
                    (self.page != P::Home || g.owned)
                        && !self.hidden(g)
                        && !self.rt.prefs.private.contains(&g.uid)
                })
            {
                return ids.clone();
            }
        }
        let context = match self.page {
            P::Game(i) => Some(i),
            _ => None,
        };
        // A game should not recommend itself just because it has the most hours.
        // Downweight broad tags and subtract each candidate's own contribution.
        let weight = |g: &Game| {
            (Self::interest_weight(g) - 1) as f32 + (g.recent as f32 / 60.).sqrt().min(4.)
        };
        let mut weights = [0.; 6];
        let mut interests = HashMap::<u32, f32>::new();
        if context.is_none() {
            for g in self.games.iter().filter(|g| self.public_game(g)) {
                let score = weight(g);
                if score == 0. {
                    continue;
                }
                weights[genre(g)] += score;
                for (rank, t) in g.tags.iter().take(10).enumerate() {
                    *interests.entry(*t).or_default() += score / (rank + 1) as f32;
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
                    && (context.is_some() || self.page == P::Shop || g.owned)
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
                let own = if g.owned { weight(g) } else { 0. };
                let family = genre(g);
                let affinity = if family == 0 {
                    0.
                } else {
                    (weights[family] - own).max(0.).sqrt().min(5.)
                };
                let tags = g
                    .tags
                    .iter()
                    .take(10)
                    .enumerate()
                    .filter_map(|(n, tag)| {
                        let rank = (n + 1) as f32;
                        let others = (interests.get(tag)? - own / rank).max(0.);
                        let scale = if broad_tag(*tag) { 0.15 } else { 1. };
                        Some(scale * others.sqrt() / rank)
                    })
                    .sum::<f32>();
                let rank = affinity
                    + tags.min(10.)
                    + self.players(g).take(3).count() as f32 * 3.
                    + if g.available(None, true) { 5. } else { 0. }
                    + if g.favorite { 3. } else { 0. }
                    + if g.time == 0 { 2. } else { 0. }
                    - if self.game_in_use(g) { 20. } else { 0. };
                Some((i, rank))
            })
            .collect();
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut names = HashSet::new();
        let mut apps = HashSet::new();
        if self.page == P::Home && !self.rt.prefs.private.is_empty() {
            for g in self
                .games
                .iter()
                .filter(|g| self.rt.prefs.private.contains(&g.uid))
            {
                apps.insert(g.steam);
                names.insert(model::recommendation_key(&g.title));
            }
        }
        let ids: Vec<_> = candidates
            .into_iter()
            .map(|(i, _)| i)
            .filter(|&i| {
                if self.page != P::Home {
                    return true;
                }
                let g = &self.games[i];
                let name = model::recommendation_key(&g.title);
                (g.steam == 0 || apps.insert(g.steam)) && (name.is_empty() || names.insert(name))
            })
            .collect();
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
        let cols = (w / 176.).floor().clamp(4., 8.) as usize;
        let gap = 16.;
        let cw = (w + gap) / cols as f32 - gap;
        // Home already checked that at least one public game is available.
        // Avoid ranking the entire library while the user is still on the hero.
        let height = cw * 1.5 + if discovery { 93. } else { 112. };
        let top = y + if discovery { 131. } else { 71. };
        if self.page == P::Home && (y - 20. > self.scroll + h || top + height < self.scroll) {
            return (d, top + height);
        }
        let ids = self.recommendations(filter);
        if ids.is_empty() && filter == 0 {
            return (d, y);
        }
        let title = match self.page {
            P::Game(_) => "Похожие игры",
            P::Shop => "Для вас",
            _ => "Во что поиграть",
        };
        d = d.child(label(0., y, w - 235., title, 23., BOLD, WHITE));
        if ids.len() > 1 {
            d = d.child(btn(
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
        }
        if discovery {
            let mut x = 0.;
            for (j, name) in GENRES.iter().enumerate() {
                let size = [127., 102., 76., 152., 101., 80.][j];
                d = d.child(chip(
                    format!("genre{j}"),
                    x,
                    y + 71.,
                    size,
                    name,
                    filter == j,
                    A::Ui(Cmd::Genre(j)),
                    cx,
                ));
                x += size + 9.;
            }
        }
        let mut description = match self.page {
            P::Game(_) => "По общим жанрам, тегам и игровым механикам",
            P::Home => "Игры из вашей библиотеки",
            _ => "Учитываем любимые жанры, время в играх и активность друзей",
        }
        .to_owned();
        if top < self.scroll + h && top + cw * 1.5 > self.scroll {
            let pool: Vec<_> = ids
                .iter()
                .map(|&i| {
                    let g = &self.games[i];
                    let build = self
                        .transfer_for(g)
                        .map_or(0, |n| self.rt.transfers[n].build);
                    let key = if g.steam > 0 {
                        format!("steam:{}", g.steam)
                    } else {
                        let name = model::recommendation_key(&g.title);
                        if name.is_empty() {
                            g.uid.clone()
                        } else {
                            name
                        }
                    };
                    (key, build)
                })
                .collect();
            let chosen = self.draw_suggestions(&pool, cols, false);
            if chosen.is_empty() {
                d = d.child(self.exhausted(w, top));
            }
            if self.page == P::Home {
                if let Some(&(index, _)) = chosen.first() {
                    description = self.home_pick_reason(&self.games[ids[index]]);
                }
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
        d = d.child(label(0., y + 33., w, description, 15., REG, MUTED));
        (d, top + if ids.is_empty() { 130. } else { height })
    }

    fn store_header(&self, w: f32, cx: &mut Cx) -> Div {
        let steam = self.region.includes(Store::Steam);
        let compact = w < if steam { 760. } else { 660. };
        let heart = if compact { 41. } else { 138. };
        let cart = if compact { 41. } else { 124. };
        let buttons = heart + 10. + if steam { cart + 10. } else { 0. };
        let width = (w - 175. - buttons).clamp(120., 385.);
        let left = w - width - buttons;
        let mut d = rect(0., 42., w, 41.)
            .child(label(0., 19., left - 10., "Магазин", 30., BOLD, WHITE))
            .child(btn(
                "shop-wishes",
                left,
                0.,
                heart,
                41.,
                if compact { "" } else { "Желаемое" },
                "heart",
                A::Go(P::Wishlist),
                cx,
            ))
            .child(self.search_field(w - width, 0., width, cx));
        if left >= 416.
            && self.rt.shop.as_ref().is_some_and(|p| {
                p.region == self.region && p.epic_incomplete && p.epic_prices.is_empty()
            })
        {
            let status = if self.updating_epic_prices() {
                "Обновляем цены Epic"
            } else {
                "Нет цен Epic Games"
            };
            d = d.child(
                rect(164., 4., 211., 33.)
                    .rounded(px(11.))
                    .bg(rgba(0x101014b8))
                    .child(glyph(11., 16., "epic", 16., SOFT))
                    .child(label(35., 16., 171., status, 14., MED, WHITE)),
            );
        }
        if steam {
            d = d.child(btn(
                "shop-cart",
                left + heart + 10.,
                0.,
                cart,
                41.,
                if compact { "" } else { "Корзина" },
                "bag",
                A::Show(D::Cart),
                cx,
            ));
        }
        d
    }
    pub(super) fn store_shade(image: Div, w: f32, h: f32) -> Div {
        image
            .child(fade(w, h, 0., 0x181818ff, 0x18181800, 0.44))
            .child(fade(w, h, 180., 0x111111c9, 0x11111100, 0.37))
    }
    pub(super) fn browse(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        if let Some(tag) = self.studio.explore {
            return self.collection_page(tag, w, h, cx);
        }
        if self.in_store_search() {
            return self.store_results(w, h, cx);
        }
        let column = self.studio.pad;
        let full = w + 2. * column;
        let pad = page_padding(full);
        let hero_width = full - 2. * pad;
        let edge = pad - column;
        let hh = (full * 0.317).clamp(330., (h * 0.465).clamp(351., 540.));
        let Some(id) = self.spotlight() else {
            let d = rect(0., 0., w, h).child(self.store_header(w, cx));
            return self.below_spotlight(d, w, h, 127., cx);
        };
        let gap = 14.;
        let tw = (hero_width + gap) / 6. - gap;
        let th = tw * 0.514;
        if self.scroll > hh + th + 25. {
            return self.below_spotlight(rect(0., 0., w, h), w, h, hh + th + 62., cx);
        }
        let g = &self.games[id];
        let action = A::Ui(Cmd::Open(id, [-column, -self.scroll, full, hh]));
        let top = self.studio.inset[1];
        let banner_h = hh + top;
        let (steam, epic) = self.stores(id);
        let source = match (steam > 0, epic) {
            (true, true) => "Steam + Epic Games",
            (true, _) => "Steam",
            (_, true) => "Epic Games",
            _ => g.store.label(),
        };
        let category = genre(g);
        let reason = self
            .rt
            .spotlight_reasons
            .get(&id)
            .map(String::as_str)
            .unwrap_or("Для вас");
        let mut caption = vec![reason, source];
        if category != 0 && (w > 1100. || reason.chars().count() < 15) {
            caption.push(GENRES[category]);
        }
        let mut hero = rect(0., 0., full, hh)
            .when(!self.sharing_banner(), |d| {
                d.child(
                    Self::store_shade(self.rotating_banner(g, full, banner_h, 0.), full, banner_h)
                        .top(px(-top)),
                )
            })
            .child(self.rotating_logo(g, pad, hh * 0.298, hero_width * 0.39, hh * 0.294))
            .child(label(
                pad,
                hh * 0.66,
                hero_width * if thumbnail_has_title(g) { 0.475 } else { 0.68 },
                caption.join("    ·    "),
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
        let mut d = rect(0., 0., w, h).child(rect(-column, 0., full, hh).child(click(
            format!("spotlight-{id}"),
            hero,
            action,
            cx,
        )));
        d = d.child(self.store_header(hero_width, cx).left(px(edge)));
        for (n, item) in self.spotlights().into_iter().enumerate() {
            let game = &self.games[item];
            let hot = id == item;
            let x = edge + (tw + gap) * n as f32;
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
                    format!("spot{n}-{item}"),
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
    // A disconnected worker can leave its last partial snapshot in place until
    // the next retry. Only show loading rows while it is actually running.
    fn store_wait_or_retry(&self, d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        if self.rt.shop_refresh {
            return (d.child(self.loading_rows(0., y, w, 3)), h);
        }
        let top = y + ((h - y) * 0.3).max(28.);
        (
            d.child(
                label(0., top, w, "Не удалось загрузить витрину", 22., BOLD, WHITE)
                    .text_align(TextAlign::Center),
            )
            .child(btn(
                "retry-shop",
                (w - 160.) / 2.,
                top + 36.,
                160.,
                44.,
                "Повторить",
                "",
                A::Ui(Cmd::RefreshStore),
                cx,
            )),
            h.max(top + 108.),
        )
    }

    fn below_spotlight(&self, d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        if self.demo && self.rt.shop.is_none() {
            let (d, y) = self.picks(d, w, h, y, cx);
            return self.offers(d, w, h, y, cx);
        }
        if self.rt.shop.as_ref().is_none_or(|page| {
            (page.complete || !self.rt.shop_refresh)
                && !crate::runtime::Runtime::shop_has_games(page)
                && page
                    .upcoming
                    .as_ref()
                    .is_none_or(|(start, _)| *start <= library::now())
                && page.events.is_empty()
        }) {
            return self.store_wait_or_retry(d, w, h, y, cx);
        }
        let (d, y) = self.store_strip(d, w, h, y, sections::PLAYED, cx);
        let (d, y) = self.promotions(d, w, h, y, cx);
        let (d, y) = self.live_offers(d, w, h, y, cx);
        let (d, y) = self.giveaways(d, w, y, cx);
        let (d, y) = self.release_chart(d, w, h, y, cx);
        let (d, y) = self.market_shelves(d, w, h, y, cx);
        (d, y + 32.)
    }

    fn store_results(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let steam = self.region.includes(Store::Steam);
        let cart = if w < 592. { 41. } else { 124. };
        let back_w = 133.;
        let back = w - back_w - if steam { cart + 10. } else { 0. };
        let mut d = rect(0., 0., w, h)
            .child(label(
                0.,
                62.,
                back - 12.,
                "Поиск в магазине",
                30.,
                BOLD,
                WHITE,
            ))
            .child(self.search_field(0., 104., w, cx))
            .child(btn(
                "close-store",
                back,
                42.,
                back_w,
                41.,
                "К витрине",
                "left",
                A::Back,
                cx,
            ));
        if steam {
            d = d.child(btn(
                "search-cart",
                w - cart,
                42.,
                cart,
                41.,
                if cart == 41. { "" } else { "Корзина" },
                "bag",
                A::Show(D::Cart),
                cx,
            ));
        }
        if self.store_query.trim().chars().count() < 2 {
            let t = motion::smooth(self.studio.tab_enter);
            let Some(page) = self.rt.shop.as_ref().filter(|s| {
                s.complete || (!self.rt.shop_refresh && crate::runtime::Runtime::shop_has_games(s))
            }) else {
                return self.store_wait_or_retry(d, w, h, 188., cx);
            };
            let (body, end) = self.topic_groups(
                rect(0., (1. - t) * 9., w, h).opacity(t),
                &self.shop_index(page).topics,
                w,
                h,
                188.,
                cx,
            );
            return (d.child(body), end);
        }
        if self.rt.searching {
            return (d.child(self.loading_rows(0., 195., w, 4)), h);
        }
        self.search_list(d, w, h, cx)
    }
    fn promotions(&self, mut d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref().filter(|s| {
            s.complete || !self.rt.shop_refresh || !s.offers.is_empty() || !s.epic_sales.is_empty()
        }) else {
            return (d.child(self.loading_rows(0., y - 17., w, 2)), y + 192.);
        };
        let idx = self.shop_index(page);
        let hero = self.spotlight().map(|i| self.games[i].steam);
        let mut picks = idx
            .featured_sales
            .iter()
            .filter(|o| sections::current_sale(self, page, o, false) > 0);
        let pick = picks
            .clone()
            .find(|o| Some(o.id) != hero)
            .or_else(|| picks.next());
        let free = page
            .epic
            .iter()
            .find(|f| f.ends > library::now() && self.epic_gift_visible(f));
        let deal = idx
            .epic_deal
            .map(|i| &page.epic_sales[i])
            .filter(|r| sections::current_sale(self, page, &r.offer, true) > 0);
        let epic = self.region.includes(Store::Epic)
            && (deal.is_some() || free.is_some() || !page.events.is_empty());
        if pick.is_none() && !epic {
            return (d, y);
        }
        let both = pick.is_some() && epic;
        let width = if both { (w - 16.) * 0.5 } else { w };
        let hh = 140.;
        if y + hh < self.scroll - 15. || y > self.scroll + h + 100. {
            return (d, y + hh + 32.);
        }
        if let Some(o) = pick {
            let max = idx
                .biggest_cut
                .as_ref()
                .map_or(0, |o| sections::current_sale(self, page, o, false));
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
                    if max > 0 {
                        format!("Скидки до {max}%")
                    } else {
                        "Скидки в Steam".to_owned()
                    },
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

    fn sale_cards<'a>(&self, page: &'a Storefront, store: Store) -> Vec<&'a Offer> {
        if !self.region.includes(store) || self.region != page.region {
            return Vec::new();
        }
        let steam = store == Store::Steam;
        let hidden = self.hidden_apps();
        let mut offers: Vec<_> = if steam {
            page.listings()
                .filter(|o| {
                    o.sale >= self.studio.discount
                        && !hidden.contains(&o.id)
                        && sections::current_sale(self, page, o, false) > 0
                })
                .collect()
        } else {
            page.epic_sales
                .iter()
                .filter(|r| {
                    !self.blocked(r.steam.unwrap_or_default(), &r.offer.name)
                        && sections::current_sale(self, page, &r.offer, true) > 0
                        && r.offer.sale >= self.studio.discount
                        && !r.steam.is_some_and(|id| hidden.contains(&id))
                })
                .map(|r| &r.offer)
                .collect()
        };
        let rank = |o: &Offer| {
            if steam {
                page.popular.get(&o.id).copied().unwrap_or(usize::MAX)
            } else {
                page.epic_sales[o.id as usize].rank
            }
        };
        let weight = |o: &Offer| {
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
        let mut unique = sections::Unique::default();
        offers.retain(|o| {
            if steam {
                unique.insert_offer(o, Some(o.id), "")
            } else {
                let row = &page.epic_sales[o.id as usize];
                unique.insert_offer(o, row.steam, &row.slug)
            }
        });
        offers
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
        let Some(page) = self.rt.shop.as_ref().filter(|s| {
            s.complete
                || !self.rt.shop_refresh
                    && if steam {
                        s.listings().next().is_some()
                    } else {
                        !s.events.is_empty() || !s.epic_sales.is_empty() || !s.epic.is_empty()
                    }
        }) else {
            if self.rt.shop_refresh {
                return (d.child(self.loading_rows(0., 118., w, 4)), h);
            }
            return (
                d.child(label(0., 130., w, "Акции сейчас недоступны", 16., MED, SOFT)),
                h,
            );
        };
        let mut start = 115.;
        if !steam {
            for (n, campaign) in page.events.iter().take(3).enumerate() {
                let event = rect(0., start, w, 54.)
                    .rounded(px(11.))
                    .bg(rgb(PANEL))
                    .child(glyph(20., 27., "epic", 20., WHITE))
                    .child(label(
                        53.,
                        27.,
                        w - 103.,
                        campaign.0.clone(),
                        17.,
                        MED,
                        WHITE,
                    ))
                    .child(glyph(w - 36., 27., "external", 18., SOFT));
                let campaign = campaign.clone();
                let region = page.region;
                d = d.child(
                    bound_click(
                        format!("publisher-{n}-{}", campaign.1),
                        event,
                        A::Ui(Cmd::External(Route::Publisher(n))),
                        cx,
                        None,
                        move |app| {
                            let shop = app.rt.shop.as_ref()?;
                            if app.page != P::Sale(Store::Epic)
                                || shop.region != region
                                || app.region != region
                            {
                                return None;
                            }
                            let pos = shop.events.iter().position(|row| row == &campaign)?;
                            Some(A::Ui(Cmd::External(Route::Publisher(pos))))
                        },
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
                start += 66.;
            }
            for (n, item) in page.epic.iter().enumerate() {
                if item.ends <= library::now() || !self.epic_gift_visible(item) {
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
                    self.shop_art_click(
                        format!("claim-{n}"),
                        tile,
                        A::Ui(Cmd::Product(studio::Product::Free(n))),
                        cx,
                        [0., 0., 201., hh],
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
                start += hh + 20.;
            }
            if !page
                .epic_sales
                .iter()
                .any(|e| sections::current_sale(self, page, &e.offer, true) > 0)
            {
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
        let offers = self.sale_cards(page, store);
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
        let step = ch + sections::CAPTION_H + 20.;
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
            .child(
                self.card_caption(page, o, !steam, cw - 28., cx)
                    .left(px(14.))
                    .top(px(ch)),
            );
            d = d.child(
                self.shop_art_click(format!("sale-{}", o.id), tile, action, cx, [0., 0., cw, ch])
                    .hover(|s| s.bg(rgb(HOVER))),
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

    // Both the rotating banner and the poster shelf use the same license
    // and visibility checks, even if the cheaper offer is on another store.
    pub(crate) fn personal_order(&self, page: &Storefront, pool: &[CatalogRow]) -> Vec<usize> {
        let mut apps = HashSet::new();
        let mut licenses = HashSet::new();
        let mut slugs = HashSet::new();
        let mut names = HashSet::new();
        for game in &self.games {
            if game.owned || self.hidden(game) || self.rt.prefs.private.contains(&game.uid) {
                if game.steam != 0 {
                    apps.insert(game.steam);
                }
                licenses.extend(game.epic_licenses());
                licenses.extend(game.epic_items.iter().map(String::as_str));
                if !game.epic_slug.is_empty() {
                    slugs.insert(game.epic_slug.as_str());
                }
                names.insert(model::recommendation_key(&game.title));
                names.extend(
                    crate::fixtures::aliases(game.key)
                        .iter()
                        .map(|alias| model::recommendation_key(alias)),
                );
            }
        }
        let at = library::now();
        for item in
            page.chart
                .iter()
                .take(10)
                .map(|row| &row.offer)
                .chain(page.gifts.iter().filter(|o| {
                    matches!(
                        page.gift_terms.get(&o.id),
                        Some(term @ crate::free_license::Offer::Giveaway { .. }) if term.live(at)
                    )
                }))
        {
            apps.insert(item.id);
            names.insert(model::recommendation_key(&item.name));
        }
        let mut gifts = HashSet::new();
        for gift in page.epic.iter().filter(|gift| gift.ends > at) {
            if gift.steam != 0 {
                apps.insert(gift.steam);
            }
            names.insert(model::recommendation_key(&gift.title));
            if !gift.epic_items.is_empty() {
                gifts.insert(gift.epic_items.as_slice());
            }
        }
        let seed = at / 14400 ^ self.rt.profile_key;
        let mut ranked = Vec::new();
        for (i, row) in pool.iter().enumerate() {
            if row.ranks[1].is_some()
                || names.contains(&model::recommendation_key(&row.key))
                || row.steam_id.is_some_and(|id| apps.contains(&id))
                || row
                    .epic_index
                    .and_then(|index| page.epic_sales.get(index))
                    .is_some_and(|e| {
                        gifts.contains(e.epic_items.as_slice())
                            || slugs.contains(e.slug.as_str())
                            || e.epic_items.iter().any(|id| licenses.contains(id.as_str()))
                            || names.contains(&model::recommendation_key(&e.offer.name))
                            || (!e.slug.is_empty()
                                && names.contains(&model::recommendation_key(&e.slug)))
                    })
            {
                continue;
            }
            let noise = row
                .label
                .bytes()
                .fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(1099511628211));
            let score = row.score.clamp(0, 120) * 4
                + row.offer.sale.min(100) as i32
                + (80 - i.min(80)) as i32
                + (noise >> 58) as i32;
            ranked.push((std::cmp::Reverse(score), i));
        }
        ranked.sort_unstable();
        let mut unique = sections::Unique::default();
        let mut order: Vec<_> = ranked
            .into_iter()
            .map(|(_, i)| i)
            .filter(|&i| {
                names.insert(model::recommendation_key(&pool[i].key))
                    && unique.insert(page, &pool[i])
            })
            .collect();
        space_series(&mut order, pool);
        order
    }

    // Keep the indices used by open cards. Rebuild derived copies of offers,
    // even during a failed refresh or if a provider is still loading.
    pub(crate) fn expire_shop_offers(&mut self) -> bool {
        let at = library::now();
        if !self
            .rt
            .shop
            .as_ref()
            .and_then(|s| s.next_offer_change)
            .is_some_and(|end| end <= at)
        {
            return false;
        }
        let Some(mut page) = self.rt.shop.take() else {
            return false;
        };
        // The next refresh must not read the previous giveaway or discount
        // from the still-warm provider caches after a known boundary.
        library::network::invalidate_store();
        page.refresh_offers(at);
        page.offers_changed = true;
        self.rt.shop_index.take();
        self.rt.spotlight_ids.take();
        self.rt.shop_updated = Some(std::time::Instant::now());
        self.rt.shop_revision = self.rt.shop_revision.wrapping_add(1);
        if page.complete && page.region == self.region {
            self.prepare_spotlights(&page);
        }
        self.rt.shop = Some(page);
        true
    }

    fn shop_index(&self, page: &Storefront) -> &ShopIndex {
        self.rt.shop_index.get_or_init(|| {
            let hidden = self.hidden_apps();
            let pool = catalog(page, self.region.single(), &hidden, |id, title| {
                self.blocked(id, title)
            });
            let deals = self.deal_tiles(page, &pool, &hidden);
            let mut used = self.showcased(page);
            reserve_deals(&mut used, &deals);
            let mut seen = sections::Unique::default();
            let all = pool
                .iter()
                .enumerate()
                .filter_map(|(i, item)| seen.insert(page, item).then_some(i))
                .collect();
            let extra = page
                .extra
                .iter()
                .filter_map(|o| {
                    if !self.region.includes(Store::Steam)
                        || self.blocked(o.id, &o.name)
                        || hidden.contains(&o.id)
                    {
                        return None;
                    }
                    let key = model::normalize(&o.name);
                    if key.is_empty() {
                        return None;
                    }
                    let row = CatalogRow {
                        key,
                        label: format!("steam:{}", o.id),
                        offer: o.clone(),
                        product: studio::Product::Steam(o.id),
                        steam_id: Some(o.id),
                        epic_index: None,
                        score: 0,
                        ranks: Default::default(),
                    };
                    seen.insert(page, &row).then_some(row)
                })
                .collect();
            // Reserving a game is a ranking hint, not a permanent exclusion.
            // A small library or a seasonal sale can cover every eligible title.
            let mut personal = self.personal_order(page, &pool);
            personal
                .sort_by_key(|&i| (used.contains(&pool[i].key), pool[i].offer.poster.is_none()));
            #[cfg(feature = "previews")]
            self.preview_personal_order(&pool, &mut personal);
            let mut distinct = HashSet::new();
            let mut sales = page
                .editorial()
                .filter(|o| {
                    self.region.includes(Store::Steam)
                        && (1..100).contains(&o.sale)
                        && crate::product::paid_label(&o.cost)
                        && !hidden.contains(&o.id)
                        && !self.blocked(o.id, &o.name)
                        && distinct.insert(o.id)
                })
                .collect::<Vec<_>>();
            let biggest_cut = sales.iter().copied().max_by_key(|o| o.sale).cloned();
            sales.sort_by_cached_key(|o| std::cmp::Reverse((page.weight(o), o.sale)));
            let featured_sales = sales.into_iter().take(2).cloned().collect();
            let epic_deal = page
                .epic_sales
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    self.region.includes(Store::Epic)
                        && r.offer.sale > 0
                        && !self.blocked(r.steam.unwrap_or_default(), &r.offer.name)
                        && !r.steam.is_some_and(|id| hidden.contains(&id))
                })
                .max_by_key(|(_, r)| (r.score, r.offer.sale))
                .map(|(i, _)| i);
            ShopIndex {
                topics: self.build_topics(page, &pool, &used),
                personal_keys: personal
                    .iter()
                    .map(|&i| (pool[i].label.clone(), 0))
                    .collect(),
                warm: Default::default(),
                hidden,
                deals,
                pool,
                all,
                extra,
                personal,
                featured_sales,
                biggest_cut,
                epic_deal,
            }
        })
    }

    fn category_rows<'a>(
        &self,
        page: &Storefront,
        index: &'a ShopIndex,
        used: &HashSet<String>,
    ) -> Vec<&'a CatalogRow> {
        let tab = self.studio.market_tab;
        let tag = self.studio.tag;
        let proposed = self.rt.curation.borrow();
        let mut rows = index
            .pool
            .iter()
            .chain(index.extra.iter().filter(|_| tab == 0))
            .filter(|item| tag.is_none_or(|tag| item.offer.tags.contains(&tag)))
            .filter(|item| {
                if tab == 0 {
                    tag.is_some()
                        || (!used.contains(&item.key)
                            && !proposed.is_presented(self.page, &item.label))
                } else {
                    item.tab_order(tab).is_some()
                        && (tab != 4
                            || sections::current_sale(self, page, &item.offer, item.epic()) > 0)
                }
            })
            .collect::<Vec<_>>();
        if tab != 0 {
            rows.sort_by_key(|item| item.tab_order(tab));
        }
        // Choose the highest ranked eligible edition, including when a filter
        // removes the base game. One extra card is enough to detect pagination.
        let mut unique = sections::Unique::default();
        rows.into_iter()
            .filter(|row| unique.insert(page, row))
            .take(self.studio.catalog_limit.saturating_add(1))
            .collect()
    }

    fn recommendation(
        &self,
        page: &Storefront,
        o: &Offer,
        epic: bool,
        w: f32,
        h: f32,
        art: [f32; 4],
        cx: &Cx,
    ) -> Div {
        let [_, _, pw, ph] = art;
        let stacked = pw == w;
        let gap = if stacked {
            (w * 0.044).clamp(14., 24.)
        } else {
            (w * 0.026).clamp(18., 40.)
        };
        let x = if stacked { gap } else { pw + gap };
        let top = if stacked { ph + gap * 0.72 } else { gap };
        let text = w - x - gap;
        let size = if stacked {
            (text * 0.045).clamp(18., 24.)
        } else {
            (text * 0.066).clamp(22., 34.)
        };
        let line = (size * 1.18).ceil();
        let lines = product_page::lines(&o.name, text, size, BOLD, cx).clamp(1, 2);
        let tile = rect(0., 0., w, h)
            .rounded(px(15.))
            .bg(rgb(PANEL))
            .child(Self::offer_banner(o, pw, ph))
            .child(cover_outline(pw, ph, 14.));
        let mut content = rect(0., 0., w, h).child(
            product_page::paragraph(&o.name, text, size, line, lines, WHITE)
                .left(px(x))
                .top(px(top))
                .font_weight(BOLD),
        );
        let mut at = top + lines as f32 * line + 8.;
        let mut foot = h - if stacked { 52. } else { gap + 40. };
        let genres = offer_genres(o);
        let description = self.offer_description(o, epic);
        if !genres.is_empty() && (!stacked && foot - at > 86. || description.is_none()) {
            content = content.child(label(x, at + 10., text, genres, 14., MED, MUTED));
            at += 31.;
        }
        if let Some(copy) = description {
            let body: f32 = if stacked && w < 480. {
                14.
            } else if stacked || text < 450. {
                16.
            } else {
                18.
            };
            let leading = (body * 1.4).ceil();
            let limit = ((foot - at - 5.) / leading).floor().max(1.) as usize;
            let (brief, lines, _) = product_page::summary_lines(copy, text * 16. / body, limit, cx);
            content = content.child(
                product_page::paragraph(&brief, text, body, leading, lines, SOFT)
                    .left(px(x))
                    .top(px(at))
                    .font_weight(REG),
            );
            at += lines as f32 * leading;
        }
        if !stacked {
            // A short synopsis and its action stay together at the vertical
            // centre of the feature, even when the cover determines its height.
            let shift = ((foot - at - 24.) * 0.5).floor().max(0.);
            content = content.top(px(shift)).h(px(h - shift));
            foot -= 2. * shift;
        }
        let button = if text >= 330. {
            114.
        } else if text >= 230. {
            38.
        } else {
            0.
        };
        let price_w = if button > 0. {
            text - button - 10.
        } else {
            text
        };
        content = content.child(
            self.card_price(page, o, epic, price_w, cx)
                .left(px(x))
                .top(px(foot)),
        );
        if button > 0. {
            content = content.child(
                rect(w - gap - button, foot + 1., button, 38.)
                    .rounded_full()
                    .bg(rgba(0xffffff15))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .when(button > 38., |d| d.child(font("Об игре", 14., MED, WHITE)))
                    .child(icon("right", 16., WHITE)),
            );
        }
        tile.child(content)
    }

    fn recommendation_size(w: f32, pair: bool) -> (f32, f32, [f32; 4]) {
        if pair {
            let width = (w - 20.) / 2.;
            let image = (width * 0.47).round().clamp(144., 334.);
            (width, image + 196., [0., 0., width, image])
        } else {
            let height = (w * 0.285).round().clamp(260., 426.);
            let image = (w * 0.56).min(height * 2.2).min(w - 300.).round();
            (w, height, [0., 0., image, height])
        }
    }

    fn personal_shelf(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        y: f32,
        page: &Storefront,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let index = self.shop_index(page);
        let featured = &index.personal;
        let len = featured.len();
        if len == 0 {
            return (d, y);
        }
        let pair = len == 2 || len > 2 && w >= 660.;
        let count = if pair { 2 } else { 1 };
        let (width, height, art) = Self::recommendation_size(w, pair);
        let top = y + 44.;
        let end = top + height + 66.;
        if top + height < self.scroll - 80. || y > self.scroll + h + 80. {
            return (d, end);
        }
        let current = if len > 2 { self.studio.market % len } else { 0 };
        d = d.child(sections::heading(
            sections::PERSONAL,
            index.pool[featured[0]].personal_heading(),
            0.,
            y,
            w - 190.,
            24.,
            cx,
        ));
        if len > 2 {
            d = d
                .child(
                    label(
                        w - 192.,
                        y,
                        92.,
                        format!("{}  /  {}", current + 1, len),
                        14.,
                        MED,
                        SOFT,
                    )
                    .text_align(TextAlign::Right),
                )
                .child(
                    rect(w - 84., y - 19., 38., 38.)
                        .rounded_full()
                        .bg(rgba(0xffffff1c))
                        .border_1()
                        .border_color(rgba(0xffffff23))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("left", 18., WHITE))
                        .id("previous-personal")
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff38)))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            cx.stop_propagation();
                            a.studio.market = (a.studio.market % len + len - 1) % len;
                            cx.notify();
                        })),
                )
                .child(round(
                    "next-personal",
                    w - 38.,
                    y - 19.,
                    38.,
                    "right",
                    A::Ui(Cmd::NextMarket),
                    cx,
                ));
        }
        if top < self.scroll + h + 80. {
            // Keep the carousel order reversible. The history only receives
            // the one or two offers that are actually painted in this frame.
            let keys = (0..count)
                .map(|n| index.personal_keys[(current + n) % len].clone())
                .collect::<Vec<_>>();
            for (slot, opacity) in self.draw_suggestions(&keys, count, true) {
                let item = &index.pool[featured[(current + slot) % len]];
                let tile = self
                    .recommendation(page, &item.offer, item.epic(), width, height, art, cx)
                    .left(px(slot as f32 * (width + 20.)))
                    .top(px(top + 12. * (1. - opacity)))
                    .opacity(opacity);
                d = d.child(
                    self.shop_art_click(format!("personal{slot}"), tile, item.action(), cx, art)
                        .hover(|s| s.bg(rgb(HOVER))),
                );
            }
        }
        (d, end)
    }

    fn market_shelves(&self, d: Div, w: f32, h: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref().filter(|s| {
            s.complete || !self.rt.shop_refresh || !s.played.is_empty() || !s.epic_sales.is_empty()
        }) else {
            return (d, y);
        };
        let visible =
            |top: f32, height: f32| top + height > self.scroll - 80. && top < self.scroll + h + 80.;
        let index = self.shop_index(page);
        let (d, y) = self.personal_shelf(d, w, h, y + 6., page, cx);
        let (d, y) = self.store_charts(d, w, h, y, cx);
        let (d, y) = self.store_strip(d, w, h, y, sections::FREE, cx);
        let (mut d, mut y, used) = self.discovery(d, w, h, y, cx);
        d = d
            .child(label(0., y, w - 165., "Категории", 23., BOLD, WHITE))
            .child(btn(
                "catalog-all",
                w - 146.,
                y - 20.,
                146.,
                40.,
                "Все игры",
                "right",
                A::Ui(Cmd::Explore(Some(ALL_GAMES as usize))),
                cx,
            ));
        y += 51.;
        let tags = [
            (1774, "Шутеры", 0x6a342e),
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
            let art = index
                .pool
                .iter()
                .map(|item| &item.offer)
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
        let mut offset = 0.;
        let sections = [
            ("По интересам", 147.),
            ("Лидеры продаж", 159.),
            ("Скоро", 91.),
            ("Новинки", 111.),
            ("Скидки", 99.),
        ];
        for (j, &(caption, width)) in sections.iter().enumerate() {
            if offset + width > w && offset > 0. {
                y += 46.;
                offset = 0.;
            }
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
        let tab = self.studio.market_tab;
        let pool = self.category_rows(page, index, &used);
        if pool.is_empty() && (tab != 0 || self.studio.tag.is_some()) {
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
        let has_more = pool.len() > self.studio.catalog_limit;
        let fetch_more = page.complete
            && self.region.includes(Store::Steam)
            && self.shop_filter != Some(Store::Epic)
            && !self.demo
            && !cfg!(test)
            && !has_more
            && !self.rt.catalog_end
            && !self.rt.shop_refresh
            && self.studio.market_tab == 0
            && self.studio.tag.is_none();
        let cols = ((w + 16.) / 452.).floor().clamp(1., 3.) as usize;
        let cw = (w + 16.) / cols as f32 - 16.;
        let row_h = (cw * 0.27).round().clamp(132., 156.);
        let count = pool.len().min(self.studio.catalog_limit);
        for (n, item) in pool.into_iter().take(count).enumerate() {
            let top = y + (n / cols) as f32 * (row_h + 14.);
            if !visible(top, row_h) {
                continue;
            }
            let t = motion::smooth(self.studio.tab_enter);
            let art = sections::panel_art(cw, row_h);
            let row = self
                .offer_panel(page, &item.offer, item.epic(), cw, row_h, art, cx)
                .left(px((n % cols) as f32 * (cw + 16.)))
                .top(px(top + (1. - t) * 8.))
                .opacity(t);
            d = d.child(
                self.shop_art_click(
                    format!("market-{}", item.label),
                    row,
                    item.action(),
                    cx,
                    art,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        y += count.div_ceil(cols) as f32 * (row_h + 14.);
        if fetch_more && self.rt.catalog_failed {
            d = d
                .child(label(
                    0.,
                    y + 22.,
                    w - 164.,
                    "Не удалось загрузить ещё игры",
                    15.,
                    MED,
                    MUTED,
                ))
                .child(
                    rect(w - 150., y, 150., 44.)
                        .rounded(px(10.))
                        .bg(rgb(0x313131))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font("Повторить", 14., MED, WHITE))
                        .id("retry-catalog")
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(0x414141)))
                        .on_click(cx.listener(|app, _, _, cx| {
                            cx.stop_propagation();
                            app.rt.catalog_failed = false;
                            cx.notify();
                        })),
                );
            y += 84.;
        } else if has_more || fetch_more {
            if y < self.scroll + h + 300. {
                d = d.child(self.loading_rows(0., y, w, 2));
                if !self.rt.more_pending.replace(true) {
                    let limit = self.studio.catalog_limit;
                    let tab = self.studio.market_tab;
                    let generation = self.rt.shop_generation;
                    let region = self.region;
                    let start = self.rt.catalog_offset.max(page.catalog_start);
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
                                cx.notify();
                                return;
                            }
                            if fetch_more {
                                app.append_catalog_page(start, chunk);
                                cx.notify();
                                if app.rt.catalog_failed || app.rt.catalog_end {
                                    return;
                                }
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

    fn append_catalog_page(
        &mut self,
        start: usize,
        chunk: Option<(
            Vec<Offer>,
            usize,
            library::network::SteamTerms,
            HashMap<u32, String>,
        )>,
    ) {
        // A failed request has no cursor. Keep this page until the user retries.
        self.rt.catalog_failed = chunk.is_none();
        let Some((rows, next, terms, mut originals)) = chunk else {
            return;
        };
        self.rt.catalog_end = next <= start;
        if self.rt.catalog_end {
            return;
        }
        self.rt.catalog_offset = next;
        self.expire_shop_offers();
        if let Some(shop) = &mut self.rt.shop {
            let mut known: HashSet<_> = shop.listings().map(|o| o.id).collect();
            for row in rows.into_iter().filter(|o| known.insert(o.id)) {
                if let Some(&term) = terms.get(&row.id) {
                    shop.gift_terms.insert(row.id, term);
                }
                if let Some(original) = originals.remove(&row.id) {
                    shop.steam_original.insert(row.id, original);
                }
                shop.extra.push(row);
            }
            shop.refresh_offers(library::now());
            self.rt.shop_index.take();
            self.rt.shop_revision = self.rt.shop_revision.wrapping_add(1);
        }
    }

    pub(crate) fn hidden_apps(&self) -> std::collections::HashSet<u32> {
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
        let card_h = ph + 24. + sections::CAPTION_H;
        let height = top + card_h + 18.;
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
            .child(sections::heading(
                sections::RELEASES,
                "Крупные релизы",
                pad,
                33.,
                w - 205.,
                if w >= 980. { 32. } else { 27. },
                cx,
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
        let mut cards = rect(pad, top, w, card_h).overflow_hidden();
        for (n, item) in items.iter().enumerate().take(hi).skip(lo) {
            let rank = n + 1;
            let alpha = rank_visibility(n as f32 - cursor, count);
            let offer = &item.offer;
            let lane = slot - gutter - pw;
            let x = ((n as f32 - cursor) * slot + lane).round();
            let number = lane * 1.36;
            let pos = (number * 0.83).min(lane).round();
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
            let cell = rect(x - pos, 0., pos + pw, card_h)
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
                .child(label(pos, ph + 19., pw, item.date.clone(), 14., REG, SOFT))
                .child(
                    self.card_caption(page, offer, false, pw, cx)
                        .left(px(pos))
                        .top(px(ph + 24.)),
                );
            cards = cards.child(
                rect(0., 0., w, card_h).opacity(alpha).child(
                    self.shop_click(format!("rank-{rank}-{}", offer.id), cell, action, cx)
                        .hover(|s| s.opacity(0.85)),
                ),
            );
        }
        let cards = moving_edges(cards, w, card_h, cursor, (w * 0.072).clamp(38., 102.));
        (d.child(stage.child(cards)), y + height + 55.)
    }

    fn showcased(&self, page: &library::network::Storefront) -> std::collections::HashSet<String> {
        let at = library::now();
        self.spotlights()
            .iter()
            .map(|&i| model::normalize(&self.games[i].title))
            .chain(
                page.chart
                    .iter()
                    .take(10)
                    .map(|r| model::normalize(&r.offer.name)),
            )
            .chain(
                page.epic
                    .iter()
                    .filter(|r| r.ends > at)
                    .map(|r| model::normalize(&r.title)),
            )
            .collect()
    }
    fn deal_tiles(
        &self,
        page: &Storefront,
        pool: &[CatalogRow],
        hidden: &HashSet<u32>,
    ) -> Vec<Deal> {
        // Re-select the platform before comparing prices. A merged card may
        // otherwise keep the other store's better price after a filter change.
        let filtered;
        let pool = if let Some(store) = self.shop_filter {
            if !self.region.includes(store) {
                return Vec::new();
            }
            filtered = catalog(page, Some(store), hidden, |id, name| self.blocked(id, name));
            filtered.as_slice()
        } else {
            pool
        };
        let mut rows = pool
            .iter()
            .filter(|row| {
                (1..100).contains(&row.offer.sale) && crate::product::paid_label(&row.offer.cost)
            })
            .collect::<Vec<_>>();
        let shown = self.showcased(page);
        rows.sort_by_cached_key(|row| {
            (
                shown.contains(&row.key),
                std::cmp::Reverse(row.score),
                std::cmp::Reverse(row.offer.sale),
            )
        });
        #[cfg(feature = "previews")]
        if self.snapshot.as_deref() == Some("football") {
            if let Some(row) = pool
                .iter()
                .find(|row| row.offer.name.contains("Football Manager 27"))
            {
                rows.retain(|other| other.key != row.key);
                rows.insert(0, row);
            }
        }
        // Keep full slides on large feeds, with a matching store action
        // attached to the exact selected edition for the lifetime of the index.
        let mut unique = sections::Unique::default();
        rows.retain(|row| unique.insert(page, row));
        mix_deals(&mut rows, DEALS_PER_PAGE, |row| row.epic());
        rows.into_iter()
            .map(|row| (row.action(), row.epic(), row.offer.clone()))
            .collect()
    }
    fn epic_gift_visible(&self, gift: &library::network::FreeGame) -> bool {
        if !self.region.includes(Store::Epic) || self.blocked(gift.steam, &gift.title) {
            return false;
        }
        let slug = gift.url.rsplit('/').next().unwrap_or_default();
        !self.games.iter().any(|g| {
            if g.owns_epic_item(&gift.epic_items) {
                return self.page == P::Home || self.hidden(g);
            }
            self.page == P::Home
                && g.owned
                && ((gift.steam != 0 && g.steam == gift.steam) || g.matches_name(&gift.title))
                && g.accepts_offer(gift.steam, &gift.epic_items, slug)
        })
    }

    fn giveaway_cards<'a>(&self, page: &'a Storefront, now: u64) -> Vec<GiveawayCard<'a>> {
        let home = self.page == P::Home;
        let mut rows = Vec::new();
        let mut linked = HashMap::new();
        for (index, gift) in page.epic.iter().enumerate() {
            if gift.ends <= now || (!home && self.shop_filter == Some(Store::Steam)) {
                continue;
            }
            let visible = self.epic_gift_visible(gift);
            if gift.steam != 0 {
                linked
                    .entry(gift.steam)
                    .and_modify(|pos| *pos = None)
                    .or_insert(visible.then_some(rows.len()));
            }
            if !visible {
                continue;
            }
            rows.push(GiveawayCard {
                title: &gift.title,
                store: Store::Epic,
                ends: gift.ends,
                also_steam: None,
                product: Some(studio::Product::Free(index)),
                file: gift.image.clone(),
                key: (gift.steam != 0)
                    .then(|| art::register(format!("steam-{}", gift.steam), Default::default())),
            });
        }
        if self.region.includes(Store::Steam) && (home || self.shop_filter != Some(Store::Epic)) {
            for offer in &page.gifts {
                let Some(crate::free_license::Offer::Giveaway { ends, .. }) =
                    self.steam_terms(offer.id)
                else {
                    continue;
                };
                if ends <= now
                    || self.blocked(offer.id, &offer.name)
                    || home
                        && self.games.iter().any(|g| {
                            g.owned
                                && ((offer.id != 0 && g.steam == offer.id)
                                    || g.matches_name(&offer.name))
                        })
                {
                    continue;
                }
                // Only a unique AppID link can carry both offers into Product::Free.
                // Keep the Epic index so the account picker retains its exact items.
                if let Some(&Some(n)) = linked.get(&offer.id) {
                    if model::normalize(rows[n].title) == model::normalize(&offer.name) {
                        rows[n].also_steam = Some(ends);
                        continue;
                    }
                }
                rows.push(GiveawayCard {
                    title: &offer.name,
                    store: Store::Steam,
                    ends,
                    also_steam: None,
                    product: Some(studio::Product::Steam(offer.id)),
                    file: None,
                    key: Some(offer.poster.unwrap_or_else(|| {
                        art::register(format!("steam-{}", offer.id), Default::default())
                    })),
                });
            }
        }
        if !home && rows.iter().any(|r| r.store == Store::Epic) {
            if let Some((at, pic)) = &page.upcoming {
                if *at > now {
                    rows.push(GiveawayCard {
                        title: "Тайная игра",
                        store: Store::Epic,
                        ends: *at,
                        also_steam: None,
                        product: None,
                        file: pic.clone(),
                        key: None,
                    });
                }
            }
        }
        rows
    }

    pub(super) fn giveaways(&self, mut d: Div, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(page) = self.rt.shop.as_ref() else {
            return (d, y);
        };
        let rows = self.giveaway_cards(page, library::now());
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
        let height = ph
            + if rows.iter().any(|r| r.also_steam.is_some()) {
                139.
            } else {
                116.
            };
        let end = y + 36. + rows.len().div_ceil(cols) as f32 * height + 24.;
        for (n, row) in rows.into_iter().enumerate() {
            let GiveawayCard {
                title,
                store,
                ends,
                also_steam,
                product,
                file,
                key,
            } = row;
            let until = gift_date(ends, product.is_none());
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
            let radius = if self.page == P::Shop { 14. } else { 0. };
            if let Some(key) = key {
                let mh = ph - 32.;
                let fallback = file.clone();
                pic = pic
                    .child(
                        picture(key, Hero, cw, mh, 0.)
                            .rounded_t(px(radius))
                            .with_fallback(move || {
                                div()
                                    .children(fallback.clone().map(|p| {
                                        art::framed(img(p), cw, mh, 0.).rounded_t(px(radius))
                                    }))
                                    .into_any_element()
                            })
                            .absolute()
                            .top_0()
                            .left_0(),
                    )
                    .when(self.page != P::Shop, |d| {
                        d.child(
                            rect(0., 0., cw, mh)
                                .rounded_t(px(radius))
                                .bg(rgba(0x00000030)),
                        )
                        .child(
                            picture(key, Logo, cw * 0.52, mh * 0.43, 0.)
                                .absolute()
                                .left(px(cw * 0.24))
                                .top(px(mh * 0.285)),
                        )
                    });
            } else if let Some(path) = file {
                pic = pic.child(art::framed(img(path), cw, ph - 32., 0.).rounded_t(px(radius)));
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
            let title_x = if let Some(end) = also_steam {
                tile = tile
                    .child(glyph(24., ph + 24., Store::Steam.icon(), 19., SOFT))
                    .child(label(
                        0.,
                        ph + 71.,
                        cw,
                        format!("Steam  ·  {}", gift_date(end, false)),
                        14.,
                        MED,
                        MUTED,
                    ));
                51.
            } else {
                27.
            };
            tile = tile
                .child(pic)
                .child(strip)
                .child(glyph(0., ph + 24., store.icon(), 19., SOFT))
                .child(label(
                    title_x,
                    ph + 24.,
                    cw - title_x - 3.,
                    title.to_owned(),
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
                self.shop_click(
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
        let page = self.rt.shop.as_ref();
        let show_steam =
            self.region.includes(Store::Steam) && self.shop_filter != Some(Store::Epic);
        let mut y = y;
        if let Some(page) = page {
            (d, y) = self.discount_shelf(d, w, h, y, page, cx);
        }
        if page.is_none_or(|p| !p.complete) {
            if !self.rt.shop_refresh {
                return (
                    d.child(label(
                        0.,
                        y + 20.,
                        w - 164.,
                        "Часть витрины недоступна",
                        16.,
                        MED,
                        SOFT,
                    ))
                    .child(btn(
                        "retry-partial-shop",
                        w - 150.,
                        y,
                        150.,
                        40.,
                        "Повторить",
                        "refresh",
                        A::Ui(Cmd::RefreshStore),
                        cx,
                    )),
                    y + 72.,
                );
            }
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
                let cell = (w * 0.222).clamp(156., 296.);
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
                        .child(rect(x, 20., 1., 70.).bg(rgb(EDGE)))
                        .child(label(
                            x + 13.,
                            33.,
                            cell - 20.,
                            store.label(),
                            14.,
                            MED,
                            SOFT,
                        ));
                    let current = money((price * (100 - sale) + 50) / 100);
                    let original = money(price);
                    let quote = Quote {
                        current: if sale > 0 {
                            &current
                        } else {
                            "Нет предложения"
                        },
                        previous: (sale > 0).then_some(original.as_str()),
                        sale,
                    };
                    offer = offer.child(
                        self.quote_line(quote, store == Store::Epic, cell - 20., cx)
                            .left(px(x + 13.))
                            .top(px(49.)),
                    );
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
    for size in [4usize, 5, DEALS_PER_PAGE] {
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
    items: Vec<usize>,
}
impl Topic {
    fn preview(
        &self,
        pool: &[CatalogRow],
        reserved: &HashSet<String>,
        shown: &HashSet<usize>,
        cols: usize,
    ) -> Vec<usize> {
        // Prefer new titles, but allow a promotion to fill a gap. Never
        // recycle a title from an earlier genre preview on this page.
        let (mut items, fallback): (Vec<_>, Vec<_>) = self
            .items
            .iter()
            .copied()
            .filter(|i| !shown.contains(i))
            .partition(|&i| !reserved.contains(&pool[i].key));
        items.extend(fallback);
        mix_batch(&mut items, cols, |&i| pool[i].epic());
        items.truncate(cols);
        items
    }
}

pub(crate) const TOPICS: &[(u32, &str)] = &[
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
        pool: &[CatalogRow],
        reserved: &std::collections::HashSet<String>,
    ) -> Vec<Topic> {
        let mut topics = Vec::new();
        let day = library::now() / 86400;
        for &(tag, name) in TOPICS {
            let mut items: Vec<_> = pool
                .iter()
                .enumerate()
                .filter(|(_, r)| match tag {
                    0 => r.ranks[0].is_some(),
                    1 => r.offer.sale > 0,
                    _ => r.offer.tags.contains(&tag),
                })
                .map(|(i, _)| i)
                .collect();
            if tag == 0 {
                items.sort_by_key(|&i| pool[i].ranks[0]);
            } else if tag > 1 {
                items.sort_by_cached_key(|&i| {
                    let row = &pool[i];
                    (
                        reserved.contains(&row.key),
                        std::cmp::Reverse(row.score),
                        (row.offer.id as u64 ^ day).wrapping_mul(11400714819323198485),
                    )
                });
            }
            if !items.is_empty() {
                let mut unique = sections::Unique::default();
                items.retain(|&i| unique.insert(page, &pool[i]));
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
        topics.extend(sections::ranked_topics(page, pool));
        search::assign_covers(&mut topics, pool);
        topics
    }
    fn discovery(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        mut y: f32,
        cx: &mut Cx,
    ) -> (Div, f32, HashSet<String>) {
        let Some(page) = self.rt.shop.as_ref().filter(|s| s.complete) else {
            return (d, y, HashSet::new());
        };
        let idx = self.shop_index(page);
        let mut used = self.showcased(page);
        reserve_deals(&mut used, &idx.deals);
        {
            let proposed = self.rt.curation.borrow();
            used.extend(
                idx.personal
                    .iter()
                    .map(|&i| &idx.pool[i])
                    .filter(|row| proposed.is_presented(self.page, &row.label))
                    .map(|row| row.key.clone()),
            );
        }
        let mut emitted = 0;
        let mut shown = HashSet::new();
        for topic in &idx.topics {
            if topic.tag < 2 || topic.tag >= sections::PLAYED || emitted >= 9 {
                continue;
            }
            let posters = emitted % 3 == 1;
            let mut cols = if w > 1040. { 4 } else { 3 };
            if posters {
                cols = sections::strip_columns(w, false);
            } else if emitted % 3 == 0 {
                cols -= 1;
            }
            let items = topic.preview(&idx.pool, &used, &shown, cols);
            if items.len() < cols {
                continue;
            }
            let cw = (w + 16.) / cols as f32 - 16.;
            let ph = if posters {
                cw * 1.49
            } else {
                (cw * 0.55).min(290.)
            };
            let step = ph + sections::CAPTION_H + 12.;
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
                if emitted % 3 == 0 {
                    let pad = self.studio.pad;
                    let full = w + 2. * pad;
                    section = section.child(
                        rect(-pad, -40., full, height)
                            .child(
                                picture(idx.pool[items[0]].offer.cover, Small, full, height, 0.)
                                    .opacity(0.12),
                            )
                            .child(fade(full, height, 180., 0x181818ff, 0x18181800, 0.44))
                            .child(fade(full, height, 0., 0x181818ff, 0x18181800, 0.55)),
                    );
                }
                section = section
                    .child(sections::heading(
                        topic.tag,
                        topic.name,
                        0.,
                        0.,
                        w - 54.,
                        23.,
                        cx,
                    ))
                    .child(sections::more(topic, w - 36., 0., cx));
                for (n, &i) in items.iter().enumerate() {
                    let item = &idx.pool[i];
                    let o = &item.offer;
                    let top = 36. + (n / cols) as f32 * step;
                    if y + top + step < self.scroll || y + top > self.scroll + h + 60. {
                        continue;
                    }
                    let card = rect((n % cols) as f32 * (cw + 16.), top, cw, step - 10.)
                        .child(if posters {
                            sections::portrait(o, cw, ph, 13.)
                        } else {
                            rect(0., 0., cw, ph)
                                .rounded(px(13.))
                                .bg(rgb(PANEL))
                                .child(picture(o.cover, Small, cw, ph, 13.))
                        })
                        .child(self.card_caption(page, o, item.epic(), cw, cx).top(px(ph)));
                    section = section.child(
                        self.shop_art_click(
                            format!("topic-{}-{n}", topic.tag),
                            card,
                            item.action(),
                            cx,
                            [0., 0., cw, ph],
                        )
                        .hover(|s| s.opacity(0.84)),
                    );
                }
                d = d.child(section);
            }
            for i in items {
                shown.insert(i);
                used.insert(idx.pool[i].key.clone());
            }
            y += height;
            emitted += 1;
        }
        (d, y + 15., used)
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::{
        catalog, deal_range, library, model, series_hint, space_series, studio, HashSet, Offer,
        Store, Storefront, DEALS_PER_PAGE,
    };
    use crate::{Launcher, P};
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn store_prefetch_pauses_under_overlay_and_resumes_in_order(cx: &mut TestAppContext) {
        let desktop = cx.add_window(|_, _| gpui::Empty);
        let overlay = cx.add_window(|_, _| gpui::Empty);
        let mut warm = super::WarmArt::default();
        for key in ["first", "second"] {
            warm.add(key, super::Cover);
        }
        for (foreground, expected) in [
            (desktop, Some("first")),
            (overlay, None),
            (desktop, Some("second")),
        ] {
            foreground.update(cx, |_, w, _| w.activate_window()).unwrap();
            cx.run_until_parked();
            desktop
                .update(cx, |_, w, _| {
                    assert_eq!(
                        crate::allow_loading_frames(w),
                        foreground == desktop || cfg!(feature = "previews")
                    );
                    // Exercise the live queue even when tests enable hidden preview rendering.
                    let next = warm.take_for_frame(w.is_window_active());
                    assert_eq!(next.map(|(key, _)| key), expected);
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn stale_epic_prices_stop_shimmering_on_failure_or_market_change(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::test_market("ua");
            a.rt.shop_refresh = true;
            a.rt.shop = Some(Storefront {
                region: a.region,
                epic_incomplete: true,
                ..Default::default()
            });
            assert!(a.updating_epic_prices());
            a.rt.shop_refresh = false;
            assert!(!a.updating_epic_prices());
            a.rt.shop_refresh = true;
            a.rt.shop.as_mut().unwrap().complete = true;
            assert!(!a.updating_epic_prices());
            a.rt.shop.as_mut().unwrap().complete = false;
            a.region = library::Region::test_market("us");
            assert!(!a.updating_epic_prices());
        });
    }

    #[gpui::test]
    fn epic_gifts_check_hidden_steam_aliases_and_exact_license_items(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.page = P::Shop;
            let mut gift = library::network::FreeGame {
                steam: 42,
                title: "Orbit".into(),
                url: "https://store.epicgames.com/ru/p/orbit".into(),
                ends: library::now() + 60,
                image: None,
                epic_items: vec![],
            };
            a.rt.hidden_steam.insert(42);
            assert!(!a.epic_gift_visible(&gift));
            a.rt.hidden_steam.clear();
            a.page = P::Home;
            gift.steam = 0;
            gift.epic_items.push("ns:base".into());
            let i = library::index(
                &mut a.games,
                0,
                "Орбита",
                Store::Epic,
                "epic:ns:base:win".into(),
            );
            library::attach(
                &mut a.games[i],
                model::Launch {
                    target: model::Target::Epic("ns:base:win".into()),
                    bytes: 0,
                    dir: Default::default(),
                },
            );
            assert!(!a.epic_gift_visible(&gift));
            gift.title = a.games[i].title.clone();
            gift.epic_items.push("ns:extra".into());
            assert!(a.epic_gift_visible(&gift));
            gift.epic_items.pop();
            gift.epic_items[0] = "ns:deluxe".into();
            assert!(a.epic_gift_visible(&gift));
            gift.epic_items[0] = "ns:base".into();
            a.page = P::Shop;
            assert!(a.epic_gift_visible(&gift));
            a.rt.prefs.hidden.insert(a.games[i].uid.clone());
            assert!(!a.epic_gift_visible(&gift));
        });
    }

    fn offer(id: u32, name: &str, sale: u32) -> Offer {
        Offer {
            id,
            name: name.into(),
            sale,
            cost: "9.99 USD".into(),
            tags: vec![122],
            intro: String::new(),
            epic: false,
            poster: None,
            cover: "custom",
        }
    }
    fn fixture() -> Storefront {
        let mut page = Storefront {
            best: vec![offer(24, "Game® III", 0), offer(1, "Steam title", 20)],
            offers: vec![offer(1, "Steam title", 20)],
            ..Default::default()
        };
        for (index, (name, sale)) in [
            ("Game III Standard Edition", 40),
            ("Epic title", 0),
            ("Epic sale", 33),
        ]
        .into_iter()
        .enumerate()
        {
            let mut item = offer(index as u32, name, sale);
            item.epic = true;
            item.tags = vec![1667];
            page.epic_sections
                .insert(model::normalize(name), [Some(index), None, None]);
            page.epic_sales.push(library::network::EpicSale {
                epic_items: vec![],
                offer: item,
                steam: (index == 0).then_some(24),
                slug: String::new(),
                rank: index,
                score: if index == 1 { 5 } else { 0 },
            });
        }
        page
    }

    #[gpui::test]
    fn desktop_shop_rebinds_the_exact_listing_after_a_refresh(cx: &mut TestAppContext) {
        use crate::{product::ShopProduct, studio::Product};
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            a.games.clear();
            a.page = P::Shop;
            let mut page = fixture();
            page.epic_sales[0].slug = "game-iii".into();
            page.epic_sales[0].epic_items = vec!["ns:base".into()];
            a.rt.shop = Some(page);
            let target = ShopProduct::bind(a, Product::Epic(0)).unwrap();
            let steam = ShopProduct::bind(a, Product::Steam(24)).unwrap();
            let page = a.rt.shop.as_mut().unwrap();
            page.epic_sales.swap(0, 2);
            page.epic_sales[2].offer.cost = "4.99 USD".into();
            assert!(matches!(steam.resolve(a), Some(Product::Steam(24))));
            let current = target.resolve(a).unwrap();
            assert!(matches!(current, Product::Epic(2)));
            let game = a.resolve_product(current).unwrap();
            assert_eq!(a.games[game].epic_slug, "game-iii");
            assert_eq!(a.games[game].epic_items, ["ns:base"]);
            assert_eq!(a.stores(game), (24, true));

            let page = a.rt.shop.as_mut().unwrap();
            page.epic_sales[2].epic_items.push("ns:extra".into());
            assert!(target.resolve(a).is_none());
            a.rt.shop.as_mut().unwrap().best.clear();
            assert!(steam.resolve(a).is_none());
            a.region = library::Region::for_store(Store::Steam);
            assert!(target.resolve(a).is_none());
        });
    }

    #[gpui::test]
    fn late_steam_gift_only_inherits_a_unique_epic_app_link(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            a.games.clear();
            let mut page = fixture();
            page.gifts.push(offer(24, "Игра три", 100));
            page.epic_sales[0].slug = "game-iii".into();
            page.epic_sales[0].epic_items = vec!["ns:base".into()];
            page.epic_sales[1].steam = Some(24);
            let source = studio::Product::Steam(24);
            let first = a.resolve_from(source, Some(&page)).unwrap();
            assert_eq!(a.stores(first), (24, false));
            assert!(a.games[first].epic_slug.is_empty());
            page.epic_sales[1].steam = None;
            let linked = a.resolve_from(source, Some(&page)).unwrap();
            assert_eq!(linked, first);
            assert_eq!(a.stores(linked), (24, true));
            assert_eq!(a.games[linked].epic_slug, "game-iii");
            assert_eq!(a.games[linked].epic_items, ["ns:base"]);
        });
    }

    #[gpui::test]
    fn desktop_sale_replaced_card_does_not_inherit_mouse_down(cx: &mut TestAppContext) {
        use gpui::{point, px, size, MouseButton};
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            window.focus(&a.focus, cx);
            a.motion = false;
            a.page = P::Sale(Store::Epic);
            let mut page = Storefront {
                complete: true,
                ..Default::default()
            };
            for slug in ["orbit", "orbit-remake"] {
                page.epic.push(library::network::FreeGame {
                    title: "Orbit".into(),
                    url: format!("https://store.epicgames.com/ru/p/{slug}"),
                    steam: 0,
                    epic_items: vec![format!("ns:{slug}")],
                    ends: library::now() + 600,
                    image: None,
                });
            }
            a.rt.shop = Some(page);
            a
        });
        ui.simulate_resize(size(px(1100.), px(750.)));
        ui.run_until_parked();
        let pos = app.read_with(ui, |a, _| point(px(550.), px(a.studio.inset[1] + 170.)));
        ui.simulate_mouse_down(pos, MouseButton::Left, Default::default());
        app.update(ui, |a, cx| {
            a.rt.shop.as_mut().unwrap().epic.swap(0, 1);
            cx.notify();
        });
        ui.run_until_parked();
        ui.simulate_mouse_up(pos, MouseButton::Left, Default::default());
        assert!(app.read_with(ui, |a, _| a.page == P::Sale(Store::Epic)));
        ui.simulate_click(pos, Default::default());
        app.read_with(ui, |a, _| {
            let P::Game(i) = a.page else {
                panic!("fresh click should open the new card")
            };
            assert_eq!(a.games[i].epic_slug, "orbit-remake");
            assert_eq!(a.games[i].epic_items, ["ns:orbit-remake"]);
        });
    }

    fn promotions(steam: u32, epic: usize) -> Storefront {
        let mut page = Storefront {
            complete: true,
            ..Default::default()
        };
        for id in 1..=steam {
            page.offers.push(offer(id, &format!("Orbit {id}"), 80));
            page.steam_ranks.insert(id, id as usize);
        }
        for n in 0..epic {
            let mut item = offer(n as u32, &format!("Comet {n}"), 20);
            item.epic = true;
            let slug = format!("comet-{n}");
            page.epic_prices.insert(
                model::normalize(&item.name),
                library::network::EpicPrice {
                    title: item.name.clone(),
                    slug: slug.clone(),
                    label: item.cost.clone(),
                    ends: None,
                },
            );
            page.epic_sales.push(library::network::EpicSale {
                epic_items: vec![],
                offer: item,
                steam: None,
                slug,
                rank: n,
                score: 0,
            });
        }
        page
    }

    #[gpui::test]
    fn long_sales_and_genres_keep_both_stores_without_displacing_the_lead(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.games.clear();
            a.rt.shop = Some(promotions(31, 6));
            let page = a.rt.shop.as_ref().unwrap();
            let index = a.shop_index(page);
            let deals = &index.deals;
            assert_eq!(deals.len(), 37);
            let pages = deals.len().div_ceil(DEALS_PER_PAGE);
            for n in 0..pages {
                let batch = &deals[deal_range(n, pages, deals.len())];
                assert!(batch.iter().any(|d| d.1) && batch.iter().any(|d| !d.1));
            }
            assert_eq!(deals[0].2.name, "Orbit 1");
            for (epic, expected) in [(false, 1..32), (true, 0..6)] {
                let ids = deals.iter().filter(|d| d.1 == epic).map(|d| d.2.id);
                assert!(ids.eq(expected));
            }
            let topic = index.topics.iter().find(|t| t.tag == 122).unwrap();
            assert_eq!(topic.items.len(), 37);
            let pool = &index.pool;
            let reserved = pool.iter().map(|r| r.key.clone()).collect();
            let mut shown = HashSet::new();
            for cols in [2, 4, 7] {
                let lead = topic.items.iter().find(|i| !shown.contains(*i)).unwrap();
                let cards = topic.preview(pool, &reserved, &shown, cols);
                assert_eq!(cards.len(), cols);
                assert_eq!(cards[0], *lead);
                assert!(cards.iter().any(|&i| pool[i].epic()));
                assert!(cards.iter().any(|&i| !pool[i].epic()));
                assert!(cards.into_iter().all(|i| shown.insert(i)));
            }
            for (store, count) in [(Store::Epic, 6), (Store::Steam, 31)] {
                a.shop_filter = Some(store);
                a.rt.shop_index.take();
                let filtered = &a.shop_index(a.rt.shop.as_ref().unwrap()).deals;
                assert_eq!(filtered.len(), count);
                assert!(filtered.iter().all(|d| d.1 == (store == Store::Epic)));
            }
        });
    }

    #[gpui::test]
    fn short_personal_shelves_keep_their_height_and_only_record_visible_games(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.page = P::Shop;
            a.games.clear();
            a.region = library::Region::for_store(Store::Steam);
            for (count, w, expected) in [
                (1, 1434., 519.),
                (2, 1434., 638.),
                (2, 780., 485.),
                (3, 780., 485.),
            ] {
                let mut page = promotions(count, 0);
                page.region = a.region;
                a.rt.shop_index.take();
                a.rt.curation.borrow_mut().reset(vec![]);
                a.scroll = 1900.;
                let hidden = a.personal_shelf(gpui::div(), w, 630., 0., &page, cx).1;
                assert_eq!(hidden, expected);
                assert!(a.rt.curation.borrow().history.is_empty());
                a.scroll = 0.;
                let shown = a.personal_shelf(gpui::div(), w, 630., 0., &page, cx).1;
                assert_eq!(shown, hidden);
                assert_eq!(a.rt.curation.borrow().history.len(), count.min(2) as usize);
            }
        });
    }

    #[gpui::test]
    fn posterless_sale_rotates_every_eligible_game_across_repeated_refreshes(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.page = P::Shop;
            a.games.clear();
            let own = library::index(&mut a.games, 1, "Orbit 1", Store::Steam, "owned".into());
            a.games[own].owned = true;
            a.rt.hidden_steam.insert(2);
            let mut page = promotions(17, 0);
            a.region = library::Region::for_store(Store::Steam);
            page.region = a.region;
            a.prepare_spotlights(&page);
            a.rt.shop = Some(page);
            let index = a.shop_index(a.rt.shop.as_ref().unwrap());
            let keys = index
                .personal
                .iter()
                .map(|&i| (index.pool[i].label.clone(), 0))
                .collect::<Vec<_>>();
            assert_eq!(keys.len(), 15);
            assert!(keys.iter().all(|(k, _)| k != "steam:1" && k != "steam:2"));
            for cycle in 0..2 {
                let mut seen = HashSet::new();
                for turn in 0..5 {
                    a.studio.market = cycle * 5 + turn;
                    let cards = a.draw_suggestions(&keys, 3, true);
                    assert_eq!(cards.len(), 3);
                    assert!(cards.iter().all(|(i, _)| seen.insert(*i)));
                }
                assert_eq!(seen.len(), keys.len());
            }
            // A carousel step advances one slot, keeping the other card in view.
            a.rt.curation.borrow_mut().reset(vec![]);
            for step in (0..keys.len()).chain([0, keys.len() - 1]) {
                a.studio.market = step;
                let _ = a.market_shelves(gpui::div(), 780., 630., 0., cx);
                let history = a.rt.curation.borrow();
                for (i, (key, _)) in keys.iter().enumerate() {
                    assert_eq!(
                        history.is_presented(a.page, key),
                        i == step || i == (step + 1) % keys.len()
                    );
                }
            }
            assert_eq!(a.rt.curation.borrow().history.len(), keys.len());
        });
    }

    #[gpui::test]
    fn categories_and_sales_deduplicate_after_filtering_and_keep_the_ranked_edition(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.games.clear();
            let base = offer(1, "Orbit", 20);
            let mut edition = offer(2, "Orbit Deluxe Edition", 80);
            edition.tags = vec![1667];
            edition.cost = "4.99 USD".into();
            a.rt.shop = Some(Storefront {
                offers: vec![base.clone(), edition.clone()],
                best: vec![base, edition],
                ..Default::default()
            });
            let ids = |app: &Launcher| {
                let page = app.rt.shop.as_ref().unwrap();
                app.category_rows(page, app.shop_index(page), &HashSet::new())
                    .iter()
                    .map(|r| r.offer.id)
                    .collect::<Vec<_>>()
            };
            assert_eq!(ids(a), [1]);
            a.studio.market_tab = 1;
            assert_eq!(ids(a), [1]);
            a.studio.tag = Some(1667);
            assert_eq!(ids(a), [2]);
            a.studio.tag = None;
            a.studio.market_tab = 4;
            assert_eq!(ids(a), [2]);
            let page = a.rt.shop.as_ref().unwrap();
            a.studio.sale_sort = 2;
            let sales = a.sale_cards(page, Store::Steam);
            assert_eq!(sales.len(), 1);
            assert_eq!(sales[0].id, 2);
            assert_eq!(sales[0].cost, "4.99 USD");
            a.studio.sale_sort = 0;
            a.studio.discount = 50;
            assert_eq!(a.sale_cards(page, Store::Steam)[0].id, 2);
        });
    }

    #[test]
    fn combined_catalog_prefers_final_amount_and_routes_the_exact_seller() {
        let mut page = fixture();
        page.region = library::Region::test_market("ua");
        let shared = |page: &Storefront, only| {
            catalog(page, only, &HashSet::new(), |_, _| false)
                .into_iter()
                .find(|row| row.key == "gameiii")
                .unwrap()
        };
        page.best[0].cost = "1 099 ₴".into();
        page.best[0].sale = 20;
        page.epic_sales[0].offer.cost = "1 499,50 грн".into();
        page.epic_sales[0].offer.sale = 75;
        let low = shared(&page, None);
        assert!(matches!(low.product, studio::Product::Steam(24)));
        assert_eq!((low.offer.sale, low.offer.cost.as_str()), (20, "1 099 ₴"));
        assert_eq!(low.epic_index, Some(0));
        assert_eq!(shared(&page, Some(Store::Epic)).offer.sale, 75);

        page.epic_sales[0].offer.cost = "1 098,99 UAH".into();
        page.epic_sales[0].offer.sale = 10;
        let low = shared(&page, None);
        assert!(matches!(low.product, studio::Product::Epic(0)));
        assert_eq!(
            (low.offer.sale, low.offer.cost.as_str()),
            (10, "1 098,99 UAH")
        );
        assert_eq!(low.steam_id, Some(24));
        assert_eq!(shared(&page, Some(Store::Steam)).offer.sale, 20);
        assert_eq!(low.offer.tags, [122, 1667]);

        page.epic_sales[0].offer.sale = 99;
        for label in ["5 USD", "0 ₴", "Пробная версия на 7 дней", "Скоро"]
        {
            page.epic_sales[0].offer.cost = label.into();
            assert!(matches!(
                shared(&page, None).product,
                studio::Product::Steam(24)
            ));
        }
    }

    #[test]
    fn a_free_listing_keeps_its_rank_and_own_store_when_the_other_store_charges() {
        let mut page = fixture();
        let name = model::normalize(&page.epic_sales[0].offer.name);
        page.epic_sales[0].offer.cost = "Бесплатно".into();
        page.epic_sales[0].offer.sale = 0;
        page.epic_free_rank.insert(name, 3);
        let shared = |page: &Storefront| {
            catalog(page, None, &HashSet::new(), |_, _| false)
                .into_iter()
                .find(|row| row.steam_id == Some(24))
                .unwrap()
        };
        for sale in [0, 60] {
            page.best[0].sale = sale;
            let row = shared(&page);
            assert!(matches!(row.product, studio::Product::Epic(0)));
            assert_eq!(row.free_rank(&page), Some(3));
        }
        page.best[0].sale = 0;
        page.best[0].cost = "Бесплатно".into();
        page.free_rank.insert(24, 1);
        page.epic_sales[0].offer.cost = "5 USD".into();
        page.epic_sales[0].offer.sale = 80;
        page.epic_free_rank.clear();
        let row = shared(&page);
        assert!(matches!(row.product, studio::Product::Steam(24)));
        assert_eq!(row.free_rank(&page), Some(1));
    }

    #[gpui::test]
    fn a_failed_page_preserves_the_cursor_and_retry_deduplicates_editions(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.games.clear();
            a.rt.shop = Some(fixture());
            a.rt.catalog_offset = 100;
            let revision = a.rt.shop_revision;
            a.append_catalog_page(100, None);
            assert_eq!(a.rt.shop_revision, revision);
            assert!(a.rt.catalog_failed && !a.rt.catalog_end);
            assert_eq!(a.rt.catalog_offset, 100);
            assert!(a.rt.shop.as_ref().unwrap().extra.is_empty());
            let rows = vec![
                offer(24, "Duplicate", 0),
                offer(48, "Orbit", 50),
                offer(49, "Orbit Deluxe Edition", 0),
            ];
            let originals = std::collections::HashMap::from([
                (24, "old duplicate".to_owned()),
                (48, "9.98 USD".to_owned()),
            ]);
            a.append_catalog_page(100, Some((rows, 103, Default::default(), originals)));
            assert_eq!(a.rt.shop_revision, revision + 1);
            assert!(!a.rt.catalog_failed && !a.rt.catalog_end);
            assert_eq!(a.rt.catalog_offset, 103);
            let page = a.rt.shop.as_ref().unwrap();
            assert_eq!(page.extra.len(), 2);
            assert_eq!(page.steam_original[&48], "9.98 USD");
            assert!(!page.steam_original.contains_key(&24));
            let extra = &a.shop_index(page).extra;
            assert_eq!(extra.len(), 1);
            assert!(matches!(extra[0].product, studio::Product::Steam(48)));
            a.append_catalog_page(
                103,
                Some((vec![], 103, Default::default(), Default::default())),
            );
            assert!(a.rt.catalog_end && !a.rt.catalog_failed);
        });
    }

    #[gpui::test]
    fn interrupted_store_stops_loading_and_keeps_received_topics(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.page = P::Shop;
            a.region = library::Region::for_store(Store::Steam);
            a.rt.shop = Some(Storefront::default());
            a.rt.shop_refresh = false;
            let (_, height) = a.below_spotlight(gpui::div(), 980., 720., 127., cx);
            assert_eq!(height, 720.);
            assert!(a.rt.shop_index.get().is_none());

            let mut page = promotions(4, 0);
            page.complete = false;
            page.region = a.region;
            a.rt.shop = Some(page);
            a.rt.shop_refresh = true;
            let _ = a.store_results(980., 720., cx);
            assert!(a.rt.shop_index.get().is_none());
            let waiting = a.live_offers(gpui::div(), 980., 720., 127., cx).1;
            a.rt.shop_refresh = false;
            let stopped = a.live_offers(gpui::div(), 980., 720., 127., cx).1;
            assert!(stopped < waiting);
            a.rt.shop_index.take();
            let _ = a.store_results(980., 720., cx);
            assert!(!a.rt.shop_index.get().unwrap().topics.is_empty());
        });
    }

    #[gpui::test]
    fn empty_finished_store_has_a_retry_instead_of_catalog_filters(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            a.rt.shop = Some(Storefront {
                complete: true,
                ..Default::default()
            });
            let (_, height) = a.below_spotlight(gpui::div(), 980., 720., 127., cx);
            assert_eq!(height, 720.);
            assert!(a.rt.shop_index.get().is_none());
        });
    }

    #[gpui::test]
    fn expired_epic_sale_invalidates_cached_deals_and_keeps_other_products(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            a.demo = false;
            a.games.clear();
            a.page = P::Shop;
            let mut page = fixture();
            let now = library::now();
            for (index, end) in [(0, now - 1), (2, now + 3600)] {
                let row = &mut page.epic_sales[index];
                row.slug = format!("offer-{index}");
                row.offer.cost = format!("{} USD", 1 + index);
                page.epic_prices.insert(
                    model::normalize(&row.offer.name),
                    library::network::EpicPrice {
                        title: row.offer.name.clone(),
                        slug: row.slug.clone(),
                        label: row.offer.cost.clone(),
                        ends: Some(end),
                    },
                );
            }
            page.refresh_offers(now - 2);
            assert_eq!(page.next_offer_change, Some(now - 1));
            a.rt.shop = Some(page);
            let old = a.shop_index(a.rt.shop.as_ref().unwrap());
            assert_eq!(old.epic_deal, Some(0));
            assert!(old.deals.iter().any(|d| d.1 && d.2.cost == "1 USD"));
            a.rt.shop_refresh = true;
            let revision = a.rt.shop_revision;
            assert!(a.expire_shop_offers());
            assert!(!a.expire_shop_offers());
            assert_eq!(a.rt.shop_revision, revision + 1);
            assert!(a.rt.shop_refresh);
            let page = a.rt.shop.as_ref().unwrap();
            assert_eq!(page.next_offer_change, Some(now + 3600));
            assert!(page.offers_changed);
            assert!(!page.epic_prices.contains_key("gameiii"));
            assert_eq!(page.epic_sales[0].offer.sale, 0);
            assert_eq!(page.epic_sales[2].offer.cost, "3 USD");
            let current = a.shop_index(page);
            assert_eq!(current.epic_deal, Some(2));
            assert!(current.deals.iter().all(|d| d.2.cost != "1 USD"));
            let shared = current
                .pool
                .iter()
                .find(|r| r.steam_id == Some(24))
                .unwrap();
            assert!(matches!(shared.product, studio::Product::Steam(24)));
            assert_eq!(shared.offer.sale, 0);
            assert_eq!(shared.epic_index, Some(0));
            assert!(current.pool.iter().all(|r| r.offer.cost != "1 USD"));
        });
    }

    #[gpui::test]
    fn only_active_giveaways_reserve_recommendations_for_the_same_edition(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            a.demo = false;
            a.games.clear();
            let mut page = fixture();
            page.epic_sales[1].epic_items = vec!["ns:base".into(), "ns:deluxe".into()];
            page.epic_sales[2].epic_items = vec!["ns:base".into()];
            let pool = catalog(&page, None, &HashSet::new(), |_, _| false);
            let selections = |page: &Storefront| {
                a.personal_order(page, &pool)
                    .into_iter()
                    .filter_map(|i| pool[i].epic_index)
                    .collect::<HashSet<_>>()
            };
            page.epic.push(library::network::FreeGame {
                steam: 0,
                title: "Игра".into(),
                url: "https://store.epicgames.com/ru/p/example".into(),
                ends: library::now() + 300,
                image: None,
                epic_items: vec!["ns:base".into()],
            });
            let active = selections(&page);
            assert!(active.contains(&1));
            assert!(!active.contains(&2));
            page.epic[0].ends = library::now();
            assert!(selections(&page).contains(&2));
        });
    }

    #[gpui::test]
    fn simultaneous_giveaways_keep_both_deadlines_exact_items_and_filters(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            a.demo = false;
            a.games.clear();
            a.page = P::Shop;
            let at = library::now();
            let mut page = Storefront::default();
            page.gifts.push(offer(24, "Game III", 100));
            page.gift_terms.insert(
                24,
                crate::free_license::Offer::Giveaway {
                    package: 3,
                    ends: at + 600,
                },
            );
            let gift = library::network::FreeGame {
                steam: 24,
                title: "Game III Standard Edition".into(),
                url: "https://store.epicgames.com/ru/p/game-iii".into(),
                ends: at + 300,
                image: None,
                epic_items: vec!["ns:base".into()],
            };
            page.epic.push(gift.clone());
            a.rt.shop = Some(page.clone());
            let rows = a.giveaway_cards(&page, at);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].ends, at + 300);
            assert_eq!(rows[0].also_steam, Some(at + 600));
            let i = a.resolve_product(rows[0].product.unwrap()).unwrap();
            assert_eq!(a.stores(i), (24, true));
            assert_eq!(a.games[i].epic_items, ["ns:base"]);
            assert_eq!(
                a.product_prices(i)
                    .iter()
                    .filter(|(_, price)| price == "Бесплатно")
                    .count(),
                2
            );
            let remaining = a.giveaway_cards(&page, at + 300);
            assert!(matches!(
                remaining[0].product,
                Some(studio::Product::Steam(24))
            ));
            assert!(a.giveaway_cards(&page, at + 600).is_empty());
            a.shop_filter = Some(Store::Epic);
            assert!(a.giveaway_cards(&page, at)[0].also_steam.is_none());
            a.shop_filter = Some(Store::Steam);
            assert!(matches!(
                a.giveaway_cards(&page, at)[0].product,
                Some(studio::Product::Steam(24))
            ));
            a.shop_filter = None;
            page.epic[0].steam = 0;
            assert_eq!(a.giveaway_cards(&page, at).len(), 2);
            page.epic[0].steam = 24;
            page.epic.push(library::network::FreeGame {
                epic_items: vec!["ns:deluxe".into()],
                ..gift
            });
            assert_eq!(a.giveaway_cards(&page, at).len(), 3);
            a.rt.hidden_steam.insert(24);
            assert!(a.giveaway_cards(&page, at).is_empty());
        });
    }

    #[gpui::test]
    fn owning_a_shared_base_item_cannot_retarget_a_bundle(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.games.clear();
            let base = library::index(
                &mut a.games,
                0,
                "Orbit",
                Store::Epic,
                "epic:ns:base:win".into(),
            );
            let asset = |name| model::Launch {
                target: model::Target::Epic(format!("ns:{name}:win")),
                bytes: 0,
                dir: Default::default(),
            };
            library::attach(&mut a.games[base], asset("base"));
            a.games[base].epic_slug = "orbit-base".into();
            let mut page = fixture();
            let sale = &mut page.epic_sales[1];
            sale.offer.name = "Orbit".into();
            sale.slug = "orbit-complete".into();
            sale.epic_items = vec!["ns:base".into(), "ns:extra".into()];
            let complete = a
                .resolve_from(studio::Product::Epic(1), Some(&page))
                .unwrap();
            assert_ne!(base, complete);
            assert!(!a.games[complete].owned);
            assert_eq!(a.games[complete].epic_slug, "orbit-complete");
            assert_eq!(a.games[base].epic_slug, "orbit-base");
            assert!(a.games[base].epic_items.is_empty());
            library::attach(&mut a.games[base], asset("extra"));
            assert_eq!(
                model::epic_license_index(&a.games, &page.epic_sales[1].epic_items),
                Some(base)
            );
        });
    }

    #[gpui::test]
    fn epic_search_keeps_the_clicked_edition_through_catalog_reorders(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.games.clear();
            let mut page = fixture();
            page.best[0].name = "Orbit".into();
            page.epic_sales[0].slug = "orbit-remake".into();
            let hit = |slug: &str| library::search::Match {
                title: "Orbit".into(),
                epic: true,
                epic_slug: slug.to_owned(),
                ambiguous: true,
                ..Default::default()
            };
            a.rt.results.rows = vec![hit("orbit-classic"), hit("orbit-remake")];
            let clicked = crate::product::ShopProduct::bind(a, studio::Product::Search(0)).unwrap();
            let first = a
                .resolve_from(studio::Product::Search(0), Some(&page))
                .unwrap();
            let second = a
                .resolve_from(studio::Product::Search(1), Some(&page))
                .unwrap();
            assert_ne!(a.games[first].uid, a.games[second].uid);
            assert_eq!(a.games[first].steam, 0);
            assert_eq!(a.games[second].steam, 0);
            assert_eq!(a.epic_product_slug(first), "orbit-classic");
            assert_eq!(a.epic_product_slug(second), "orbit-remake");
            a.rt.results.rows.swap(0, 1);
            assert!(matches!(
                clicked.resolve(a),
                Some(studio::Product::Search(1))
            ));
            assert_eq!(
                a.resolve_from(studio::Product::Search(0), Some(&page)),
                Some(second)
            );

            // A unique product page can supply the Steam link even when
            // Steam search itself timed out.
            page.epic_sales[0].slug = "third-game".into();
            a.rt.results.rows.push(library::search::Match {
                title: "Третья игра".into(),
                epic: true,
                epic_slug: "third-game".into(),
                ..Default::default()
            });
            let linked = a
                .resolve_from(studio::Product::Search(2), Some(&page))
                .unwrap();
            assert_eq!(a.stores(linked), (24, true));
        });
    }

    #[gpui::test]
    fn recommendations_follow_real_licenses_and_open_both_offers(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.games.clear();
            let mut page = fixture();
            page.steam_ranks.insert(24, 0);
            page.epic_sales[0].epic_items.push("ns:shared".into());
            page.epic_sales[0].slug = "game-iii".into();
            page.epic_sales[0].offer.name = "Игра три".into();
            page.epic_sales[1].epic_items.push("different:owned".into());
            let owned = library::index(
                &mut a.games,
                0,
                "Уже куплено",
                Store::Epic,
                "epic:owned".into(),
            );
            library::attach(
                &mut a.games[owned],
                model::Launch {
                    target: model::Target::Epic("different:owned:artifact".into()),
                    bytes: 0,
                    dir: Default::default(),
                },
            );
            a.rt.hidden_steam.insert(1);
            a.prepare_spotlights(&page);
            let banner = a.spotlights();
            assert_eq!(banner.len(), 2);
            let g = &a.games[banner[0]];
            assert_eq!(g.steam, 24);
            assert_eq!(g.epic_items, ["ns:shared"]);
            assert_eq!(g.epic_slug, "game-iii");
            assert_eq!(
                a.rt.spotlight_reasons[&banner[0]],
                "По вашим интересам в Steam"
            );
            assert!(banner
                .iter()
                .all(|&id| !a.games[id].owned && a.games[id].title != "Epic title"));
            assert_eq!(
                a.resolve_from(studio::Product::Epic(0), Some(&page)),
                Some(banner[0])
            );
            a.rt.prefs.private.insert(a.games[banner[0]].uid.clone());
            a.prepare_spotlights(&page);
            assert_eq!(a.spotlights().len(), 1);
            a.prepare_spotlights(&Storefront::default());
            assert!(a.spotlights().is_empty());
        });
    }

    #[gpui::test]
    fn personal_shelves_exclude_owned_edition_and_its_localized_alias(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            let mut page = fixture();
            page.epic_sales[1].offer.name = "Ведьмак 3: Дикая Охота - Обновлённое издание".into();
            page.epic_sales[2].offer.name = "The Witcher 3".into();
            let pool = catalog(&page, None, &HashSet::new(), |_, _| false);
            let visible = a.personal_order(&page, &pool);
            assert!(visible
                .iter()
                .all(|&i| pool[i].epic_index.is_none_or(|j| j == 0)));
            assert_eq!(visible.len(), 2);
        });
    }

    #[test]
    fn related_titles_are_spaced_without_losing_any_release() {
        let mut pool = catalog(&fixture(), None, &HashSet::new(), |_, _| false);
        assert!(pool.len() >= 4);
        for (row, title) in pool.iter_mut().zip([
            "KINGDOM HEARTS III",
            "Kingdom Hearts HD 2.8",
            "Kingdom Hearts - Melody",
            "Another World",
        ]) {
            row.offer.name = title.into();
        }
        let mut order = vec![0, 1, 2, 3];
        space_series(&mut order, &pool);
        assert_eq!(order, [0, 3, 1, 2]);
        assert_eq!(
            series_hint("The Last of Us"),
            series_hint("Last of Us - Part II")
        );
        assert_eq!(series_hint("DREDGE"), None);
    }

    #[test]
    fn fully_loaded_catalog_survives_a_partial_provider_failure() {
        let mut rt = crate::runtime::Runtime::default();
        let mut page = fixture();
        page.complete = true;
        rt.shop = Some(page.clone());
        page.epic_sales.clear();
        assert!(!rt.accept_shop_snapshot(&page));
        let mut epic = fixture();
        epic.best.clear();
        epic.offers.clear();
        epic.complete = true;
        assert!(!rt.accept_shop_snapshot(&epic));
        rt.shop = None;
        assert!(rt.accept_shop_snapshot(&epic));
    }

    #[test]
    fn both_sources_are_routed_and_genres_combined() {
        let page = fixture();
        let rows = catalog(&page, None, &HashSet::new(), |_, _| false);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].offer.name, "Epic title");
        assert_eq!(rows.iter().filter(|r| r.tab_order(4).is_some()).count(), 3);
        let shared = rows.iter().find(|row| row.key == "gameiii").unwrap();
        assert_eq!(shared.offer.tags, vec![122, 1667]);
        assert_eq!(shared.offer.sale, 40);
        assert!(matches!(shared.product, studio::Product::Epic(0)));
        assert!(rows
            .iter()
            .any(|r| matches!(r.product, studio::Product::Steam(1))));
        assert!(rows
            .iter()
            .any(|r| matches!(r.product, studio::Product::Epic(1))));
    }
    #[test]
    fn one_connected_store_and_hidden_titles() {
        let page = fixture();
        let steam = catalog(&page, Some(Store::Steam), &HashSet::new(), |_, _| false);
        assert_eq!(steam.len(), 2);
        assert!(steam.iter().all(|r| !r.epic()));
        let epic = catalog(&page, Some(Store::Epic), &HashSet::new(), |_, _| false);
        assert_eq!(epic.len(), 3);
        assert!(epic.iter().all(|r| r.epic()));
        let hidden = catalog(&page, None, &HashSet::from([24]), |_, name| {
            name == "Epic sale"
        });
        assert_eq!(hidden.len(), 2);
        assert!(hidden.iter().all(|row| row.offer.name.ends_with("title")));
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
                    epic_items: vec![],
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
