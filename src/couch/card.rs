//! A product stays attached to its original listing, even when the two feeds
//! refresh independently. A catalog index alone is never a checkout target.
use super::*;
use crate::product_data::{picture_key, Media};
#[cfg(any(test, feature = "previews"))]
use crate::product_data::Details;
use crate::wishlist::Action as WishAction;
use library::network::Storefront;
pub(super) mod gallery;

pub(crate) struct Listing {
    pub offer: Offer,
    pub source: Product,
    region: library::Region,
    slug: String,
    epic_items: Vec<String>,
    steam: Option<u32>,
}

impl Listing {
    pub(crate) fn epic_quote<'a>(&self, app: &'a Launcher) -> Option<(&'a str, u32)> {
        let Product::Epic(n) = self.resolve(app)? else {
            return None;
        };
        let row = app.rt.shop.as_ref()?.epic_sales.get(n)?;
        let offer = &row.offer;
        let price = app
            .epic_listing_price(&offer.name, &row.slug, Some(&offer.cost))
            .filter(|s| !s.trim().is_empty())?;
        let sale = if price == offer.cost
            && (1..100).contains(&offer.sale)
            && crate::product::paid_label(price)
        {
            offer.sale
        } else {
            0
        };
        Some((price, sale))
    }

    pub fn sale(&self, app: &Launcher) -> u32 {
        if self.store() == Store::Steam {
            let offer = &self.offer;
            if offer.sale == 0 || !self.available(app) {
                return 0;
            }
            // Product details can replace a cached catalog quote while the
            // shelf is still visible. The discount belongs to that quote only.
            if offer.sale == 100 && offer.cost == "Бесплатно" {
                app.couch_steam_sale(offer.id, offer.sale)
            } else if offer.sale < 100
                && crate::product::paid_label(&offer.cost)
                && app.steam_price(offer.id, Some(&offer.cost)) == offer.cost
            {
                offer.sale
            } else {
                0
            }
        } else {
            self.epic_quote(app).map_or(0, |(_, sale)| sale)
        }
    }

    pub fn from_shop(offer: Offer, source: Product, shop: &Storefront) -> Option<Self> {
        let (slug, steam, epic_items) = match source {
            Product::Steam(id) if id != 0 => (String::new(), Some(id), Vec::new()),
            Product::Epic(n) => {
                let row = shop.epic_sales.get(n)?;
                (row.slug.clone(), row.steam, row.epic_items.clone())
            }
            _ => return None,
        };
        Some(Self {
            offer,
            source,
            region: shop.region,
            slug,
            epic_items,
            steam,
        })
    }

    pub fn store(&self) -> Store {
        match self.source {
            Product::Epic(_) => Store::Epic,
            _ => Store::Steam,
        }
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        self.store() == other.store()
            && self.slug == other.slug
            && self.epic_items == other.epic_items
            && self.steam == other.steam
            && self.offer.name == other.offer.name
    }

    // Keep a press tied to the painted edition across GPUI frames. An Epic row
    // number can refer to an entirely different listing after a refresh.
    pub(crate) fn control_key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (
            self.region,
            self.store(),
            &self.slug,
            &self.epic_items,
            self.steam,
            &self.offer.name,
        )
            .hash(&mut h);
        h.finish()
    }

    // Only the cursor can follow a better quote to the other seller. A first
    // Epic snapshot may acquire its Steam link when the Steam list arrives.
    pub(super) fn focus_match<'a>(
        &'a self,
        page: Option<&Storefront>,
    ) -> impl Fn(&Self) -> bool + 'a {
        let steam = self.steam.or_else(|| {
            page?
                .epic_sales
                .iter()
                .find(|row| {
                    row.slug == self.slug
                        && row.epic_items == self.epic_items
                        && row.offer.name == self.offer.name
                })?
                .steam
        });
        move |next| {
            if self.region != next.region {
                return false;
            }
            if !steam.is_some_and(|id| id != 0 && next.steam == Some(id)) {
                return self.same(next);
            }
            self.store() != next.store()
                || (self.slug == next.slug
                    && self.epic_items == next.epic_items
                    && self.offer.name == next.offer.name)
        }
    }

    pub fn available(&self, app: &Launcher) -> bool {
        self.region == app.region
            && app
                .rt
                .shop
                .as_ref()
                .is_some_and(|p| p.region == self.region)
            && self.region.includes(self.store())
            && !app.blocked(self.steam.unwrap_or_default(), &self.offer.name)
    }

    pub(super) fn resolve(&self, app: &Launcher) -> Option<Product> {
        if !self.available(app) {
            return None;
        }
        let page = app.rt.shop.as_ref()?;
        match self.source {
            Product::Steam(id) => page
                .gifts
                .iter()
                .chain(page.listings())
                .find(|row| row.id == id)
                .filter(|row| row.name == self.offer.name)
                .map(|_| self.source),
            Product::Epic(n) => {
                let matches = |row: &library::network::EpicSale| {
                    row.slug == self.slug
                        && row.epic_items == self.epic_items
                        && row.steam == self.steam
                        && row.offer.name == self.offer.name
                };
                if page.epic_sales.get(n).is_some_and(matches) {
                    Some(self.source)
                } else {
                    page.epic_sales.iter().position(matches).map(Product::Epic)
                }
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shot {
    pub full: (&'static str, art::Kind),
    pub thumb: (&'static str, art::Kind),
    pub trailer: Option<usize>,
}

fn next_gallery() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn same_media(a: &Media, b: &Media) -> bool {
    a.video == b.video
        && a.url == b.url
        && a.thumbnail == b.thumbnail
        && a.sources == b.sources
        && a.title == b.title
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Depth {
    Shelf,
    Personal,
    Store,
    Overview,
    Editions,
    Reviews,
}

impl Depth {
    fn position(self) -> f32 {
        match self {
            Self::Shelf => 0.,
            Self::Personal | Self::Store => 1.,
            Self::Overview => 2.,
            Self::Editions => 3.,
            Self::Reviews => 4.,
        }
    }
}

pub(crate) struct ProductCard {
    pub index: usize,
    pub home: bool,
    // Viewport heights from the shelf. Input follows the destination, so
    // reversing a transition never loses the reading position or the shot.
    pub reveal: f32,
    pub opening_origin: Option<StoreOrigin>,
    pub(super) depth: Depth,
    travel: Option<(f32, Instant)>,
    // A transition, a changed offer or a new selection invalidates old clicks.
    pub page_token: u64,
    pub catalogue: Option<Box<Sheet>>,
    pub edition: usize,
    edition_focus: Option<basket::EditionFocus>,
    pub edition_scroll: f32,
    sliding: Option<(f32, Instant)>,
    pub review: usize,
    pub review_page: usize,
    painted_page: Rc<Cell<Option<(u64, usize)>>>,
    pub ticket: u64,
    // Both destinations belong to the same painted frame. A late Epic
    // response must never turn a chooser into an immediate Steam change.
    painted_wish: Rc<Cell<Option<((u64, u64), WishAction, Option<WishAction>)>>>,
    // Gallery tickets change with media. Checkout belongs to this opening of the page.
    pub(super) opening: u64,
    // Personal page → store → edition. Browsing other editions replaces
    // only the last page, so comparison cannot grow a stack of galleries.
    return_page: Option<Box<ProductCard>>,
    pub background: &'static str,
    pub shots: Vec<Shot>,
    pub current: usize,
    film: gallery::Film,
    pub zoom: bool,
    pub story: Vec<String>,
    per_page: usize,
    pub story_scroll: f32,
    pub(super) story_line: usize,
    scrolling: Option<(f32, Instant)>,
    listing: Option<Rc<Listing>>,
    // The catalog can learn an AppID while the open game stays Epic-only.
    late_epic_link: Option<u32>,
    pub(super) wish: Option<super::wishes::WishIdentity>,
    uid: String,
    steam: u32,
    slug: String,
    items: Vec<String>,
    profile: u64,
    region: library::Region,
    media: Vec<Media>,
    text: (String, String),
    measure: (f32, f32),
}

impl ProductCard {
    pub fn wish_stamp(&self) -> (u64, u64) {
        (self.ticket, self.page_token)
    }

    pub fn on_wish_paint(
        &self,
        command: WishAction,
        secondary: Option<WishAction>,
    ) -> impl FnOnce() + 'static {
        let target = self.painted_wish.clone();
        let stamp = self.wish_stamp();
        let ready = self.overview() && self.travel.is_none() && !self.home && !self.zoom;
        move || {
            if ready {
                target.set(Some((stamp, command, secondary)));
            }
        }
    }

    fn new(app: &Launcher, index: usize, listing: Option<Rc<Listing>>) -> Self {
        let game = &app.games[index];
        let background = listing
            .as_ref()
            .map_or(game.key, |l| l.offer.poster.unwrap_or(l.offer.cover));
        Self {
            index,
            home: false,
            reveal: Depth::Overview.position(),
            opening_origin: None,
            depth: Depth::Overview,
            travel: None,
            page_token: next_gallery(),
            catalogue: None,
            edition: 0,
            edition_focus: None,
            edition_scroll: 0.,
            sliding: None,
            review: 0,
            review_page: 0,
            painted_page: Default::default(),
            ticket: next_gallery(),
            painted_wish: Default::default(),
            opening: next_gallery(),
            return_page: None,
            background,
            listing,
            late_epic_link: None,
            wish: None,
            uid: game.uid.clone(),
            steam: game.steam,
            slug: game.epic_slug.clone(),
            items: game.epic_items.clone(),
            profile: app.rt.profile_key,
            region: app.region,
            current: 0,
            film: Default::default(),
            zoom: false,
            shots: vec![],
            media: vec![],
            story: vec![],
            text: Default::default(),
            measure: (0., 0.),
            per_page: 1,
            story_scroll: 0.,
            story_line: 0,
            scrolling: None,
        }
    }

    pub(super) fn valid(&self, app: &Launcher) -> bool {
        let Some(g) = app.games.get(self.index) else {
            return false;
        };
        self.region == app.region
            && self.profile == app.rt.profile_key
            && g.uid == self.uid
            && g.steam == self.steam
            && g.epic_slug == self.slug
            && g.epic_items == self.items
            && !app.hidden(g)
            && (!self.home
                || (app.couch_valid()
                    && matches!(app.rt.couch.focused(), Some(Entry::Game(i, uid))
                        if *i == self.index && *uid == self.uid)))
            && self
                .wish
                .as_ref()
                .is_none_or(|wish| wish.valid_product(app, g))
            && self.listing.as_ref().is_none_or(|l| {
                l.resolve(app).is_some()
                    && l.steam.is_none_or(|s| {
                        if g.steam != 0 || self.late_epic_link != Some(s) {
                            return g.steam == s;
                        }
                        let route = app.stores(self.index).0;
                        route == 0 || route == s
                    })
                    && (l.slug.is_empty() || l.slug == g.epic_slug)
                    && (l.epic_items.is_empty() || l.epic_items == g.epic_items)
            })
    }

    // A provider link can be added to the same Epic edition. Only keep the
    // reading position. The old listing, actions and checkout remain invalid.
    fn relink_epic(mut self, app: &Launcher) -> Option<Self> {
        let old = self.listing.as_ref()?;
        if old.store() != Store::Epic
            || old.steam.is_some()
            || !old.available(app)
            || old.slug.trim().is_empty()
            || old.epic_items.is_empty()
            || old.epic_items.iter().any(|id| id.trim().is_empty())
            || old.slug != self.slug
            || old.epic_items != self.items
        {
            return None;
        }
        let page = app.rt.shop.as_ref()?;
        let mut matches = page.epic_sales.iter().enumerate().filter(|(_, row)| {
            row.slug == old.slug
                && row.epic_items == old.epic_items
                && row.offer.name == old.offer.name
        });
        let (n, row) = matches.next()?;
        let id = row.steam.filter(|&id| id != 0)?;
        let game = app.games.get(self.index)?;
        if matches.next().is_some()
            || game.uid != self.uid
            || (self.steam != 0 && self.steam != game.steam)
        {
            return None;
        }
        self.listing = Some(Rc::new(Listing::from_shop(
            row.offer.clone(),
            Product::Epic(n),
            page,
        )?));
        self.late_epic_link = Some(id);
        self.steam = game.steam;
        self.edition = 0;
        self.edition_focus = None;
        self.sliding = None;
        self.valid(app).then_some(self)
    }

    pub fn trailer(&self) -> Option<usize> {
        self.shots.get(self.current)?.trailer
    }

    pub fn store_listing(&self) -> Option<&Listing> {
        self.listing.as_deref()
    }

    // The library's preferred installation can belong to a different
    // storefront than the offer that opened this page.
    pub(crate) fn seller(&self, app: &Launcher) -> Store {
        let installed = app.games[self.index].store;
        if self.home {
            return installed;
        }
        match app.stores(self.index) {
            (0, true) => Store::Epic,
            (1.., false) => Store::Steam,
            (1.., true) => self.store_listing().map_or_else(
                || if installed == Store::Epic { Store::Epic } else { Store::Steam },
                Listing::store,
            ),
            _ => installed,
        }
    }

    pub fn matches_store_focus(&self, state: &State) -> bool {
        match (self.store_listing(), state.focused()) {
            (Some(source), Some(Entry::Offer(current))) => source.same(current),
            (None, _) if state.wishes.is_some() => self.wish.is_some(),
            (None, Some(Entry::Game(i, uid))) => self.index == *i && self.uid == *uid,
            _ => false,
        }
    }

    pub fn overview(&self) -> bool {
        self.depth == Depth::Overview
    }

    pub fn editions(&self) -> bool {
        self.depth == Depth::Editions
    }

    fn select_edition(&mut self, n: usize) {
        self.edition = n;
        // The confirmation sheet can temporarily own the entire catalogue.
        // Keep only the identity needed to restore visual selection.
        self.edition_focus = self.catalogue.as_ref()
            .and_then(|sheet| sheet.basket.as_ref())
            .and_then(|basket| basket.rows.get(n))
            .and_then(|(_, row)| row.focus.clone());
    }

    pub fn on_page_paint(&self, editions: bool, pages: usize) -> impl FnOnce() + 'static {
        let target = self.painted_page.clone();
        let token = self.page_token;
        let depth = if editions {
            Depth::Editions
        } else {
            Depth::Reviews
        };
        let current = self.depth == depth && self.travel.is_none() && self.sliding.is_none();
        move || {
            if current {
                target.set(Some((token, pages)));
            }
        }
    }

    fn painted_pages(&self) -> Option<usize> {
        self.painted_page
            .get()
            .filter(|(token, _)| *token == self.page_token)
            .map(|(_, pages)| pages)
    }

    fn move_to(&mut self, depth: Depth, motion: bool) {
        // Detach callbacks queued by the old frame. A return to the same
        // screenshot must wait for a newly painted wishlist action.
        self.painted_wish = Default::default();
        self.page_token = next_gallery();
        self.depth = depth;
        self.travel = motion.then(|| (self.reveal, Instant::now()));
        if !motion {
            self.reveal = depth.position();
        }
    }

    fn animate_depth(&mut self, motion: bool) {
        if let Some((from, at)) = self.sliding.filter(|_| motion) {
            let t = ease_out(at.elapsed().as_secs_f32(), 0.24);
            self.edition_scroll = from + (self.edition as f32 - from) * t;
            if t >= 1. {
                self.sliding = None;
            }
        } else {
            self.edition_scroll = self.edition as f32;
            self.sliding = None;
        }
        let target = self.depth.position();
        if let Some((from, at)) = self.travel.filter(|_| motion) {
            let t = ease_out(at.elapsed().as_secs_f32(), 0.38);
            if t < 1. && from != target {
                self.reveal = from + (target - from) * t;
                return;
            }
        }
        self.reveal = target;
        // During travel the outgoing and incoming pages can both be visible.
        // Discard clicks captured on either layer before landing.
        if self.travel.take().is_some() {
            self.page_token = next_gallery();
        }
    }

    fn load_shots(&mut self, media: &[Media]) {
        if self.media.len() == media.len()
            && self.media.iter().zip(media).all(|(a, b)| same_media(a, b))
        {
            return;
        }
        let old = self.shots.get(self.current).copied();
        let old_clip = self.trailer().and_then(|n| self.media.get(n));
        self.ticket = next_gallery();
        self.shots.clear();
        for (index, m) in media.iter().enumerate() {
            let image = |url: &str| {
                if url.is_empty() {
                    return None;
                }
                let key = picture_key(url);
                (key != "custom").then_some(key)
            };
            if m.video {
                if video::playable(m) {
                    // Movies can share the same thumbnail. Preserve their original
                    // media index, including when a poster is missing.
                    let poster = image(&m.thumbnail).unwrap_or(self.background);
                    self.shots.push(Shot {
                        full: (poster, art::Kind::Hero),
                        thumb: (poster, art::Kind::Small),
                        trailer: Some(index),
                    });
                }
                continue;
            }
            let thumb = image(&m.thumbnail);
            let Some(full) = image(&m.url).or(thumb) else {
                continue;
            };
            if !self
                .shots
                .iter()
                .any(|shot| shot.trailer.is_none() && shot.full.0 == full)
            {
                self.shots.push(Shot {
                    full: (full, art::Kind::Hero),
                    thumb: (thumb.unwrap_or(full), art::Kind::Small),
                    trailer: None,
                });
            }
        }
        self.current = self
            .shots
            .iter()
            .position(|s| match s.trailer {
                Some(n) => old_clip.is_some_and(|clip| same_media(clip, &media[n])),
                None => old.is_some_and(|last| last.trailer.is_none() && last.full == s.full),
            })
            .unwrap_or_default();
        self.media = media.to_vec();
        self.film.reconcile(self.current, &self.shots);
        self.zoom &= !self.shots.is_empty() && self.trailer().is_none();
    }

    fn load_content(&mut self, app: &Launcher, geometry: (f32, f32, usize), cx: &Cx) {
        let sources = app.product_sources(self.index);
        self.load_shots(sources.map_or(&[], |d| d.media()));
        self.load_story(
            sources.map_or("", |d| d.field(|page| &page.summary)),
            sources.map_or("", |d| d.field(|page| &page.description)),
            geometry,
            cx,
        );
    }

    // Break only at the text system's measured UTF-8 boundaries. The selected
    // line, rather than a fixed character count, survives a viewport resize.
    fn load_story(
        &mut self,
        summary: &str,
        desc: &str,
        (width, size, rows): (f32, f32, usize),
        cx: &Cx,
    ) {
        let summary = if summary.is_empty() {
            self.listing.as_ref().map_or("", |l| l.offer.intro.trim())
        } else {
            summary
        };
        self.per_page = rows.max(1);
        if self.measure != (width, size) || self.text.0 != summary || self.text.1 != desc {
            self.text = (summary.to_owned(), desc.to_owned());
            self.measure = (width, size);
            self.story.clear();
            let mut wrapper = cx
                .text_system()
                .line_wrapper(gpui::font("Segoe UI"), px(size));
            let intro = if desc.starts_with(summary) {
                ""
            } else {
                summary
            };
            for raw in intro.lines().chain(desc.lines()) {
                let line = raw.trim();
                if line.is_empty() {
                    continue;
                }
                let mut start = 0;
                let parts = [LineFragment::text(line)];
                for end in wrapper
                    .wrap_line(
                        &parts,
                        px((width - 10.).max(40.)),
                        IndentAdjustment::NoIndent,
                    )
                    .map(|b| b.ix)
                    .chain(std::iter::once(line.len()))
                {
                    if let Some(part) = line.get(start..end) {
                        if !part.trim().is_empty() {
                            self.story.push(part.trim().to_owned());
                        }
                        start = end;
                    }
                }
            }
        }
        let last = self.story.len().saturating_sub(self.per_page);
        self.story_line = self.story_line.min(last);
    }

    fn scroll_story(&mut self, button: Pad) {
        let step = if matches!(button, Pad::LT | Pad::RT) {
            self.per_page
        } else {
            1
        };
        let last = self.story.len().saturating_sub(self.per_page);
        let next = if matches!(button, Pad::Up | Pad::LT) {
            self.story_line.saturating_sub(step)
        } else {
            (self.story_line + step).min(last)
        };
        if next != self.story_line {
            self.story_line = next;
            self.scrolling = Some((self.story_scroll, Instant::now()));
        }
    }

    fn animate_story(&mut self, motion: bool) {
        let target = self.story_line as f32;
        if let Some((from, at)) = self.scrolling.filter(|_| motion) {
            let t = ease_out(at.elapsed().as_secs_f32(), 0.18);
            if t < 1. {
                let last = self.story.len().saturating_sub(self.per_page) as f32;
                self.story_scroll = (from + (target - from) * t).clamp(0., last);
                return;
            }
        }
        self.scrolling = None;
        self.story_scroll = target;
    }

    fn select(&mut self, index: usize, forward: bool) {
        if index != self.current && index < self.shots.len() {
            self.film
                .retarget(self.current, index, self.shots.len(), forward);
            self.current = index;
            self.ticket = next_gallery();
            if self.trailer().is_some() {
                self.zoom = false;
            }
        }
    }
}

impl Launcher {
    pub(crate) fn couch_steam_sale(&self, id: u32, sale: u32) -> u32 {
        if sale >= 100 {
            match self.steam_terms(id) {
                Some(crate::free_license::Offer::Giveaway { ends, .. })
                    if ends > library::now() =>
                {
                    100
                }
                _ => 0,
            }
        } else {
            sale
        }
    }

    // Validate the selected item against the live product on start and on
    // every delivered frame. An index alone may refer to another trailer
    // after a refresh, even if the game itself didn't change.
    pub(crate) fn couch_clip(&self, ticket: u64) -> Option<(usize, usize, &Media)> {
        let state = &self.rt.couch;
        if !state.active || state.sheet.is_some() || self.popup != D::None {
            return None;
        }
        let card = state.card.as_ref()?;
        if card.ticket != ticket
            || card.zoom
            || card.travel.is_some()
            || !matches!(card.depth, Depth::Overview | Depth::Personal)
            || !card.valid(self)
        {
            return None;
        }
        let index = card.trailer()?;
        let current = self.desktop_product_media(card.index).get(index)?;
        (current.video && same_media(card.media.get(index)?, current))
            .then_some((card.index, index, current))
    }

    pub(super) fn stop_couch_trailer(&mut self, cx: &mut Cx) {
        if self.rt.video.couch.is_some() {
            self.control_video(video::Control::Stop, cx);
            if let Some(card) = self.rt.couch.card.as_mut() {
                card.ticket = next_gallery();
            }
        }
    }

    pub(crate) fn couch_seek(&mut self, ticket: u64, fraction: f64, cx: &mut Cx) {
        if self.rt.video.couch != Some(ticket) || !fraction.is_finite() {
            return;
        }
        if !self.couch_trailer_current() {
            self.stop_couch_trailer(cx);
            return;
        }
        let player = &self.rt.video;
        if player.duration > 0. && player.error.is_none() {
            self.control_video(video::Control::Seek(fraction.clamp(0., 1.)), cx);
        }
    }

    pub(super) fn couch_trailer_input(&mut self, ticket: u64, key: Pad, cx: &mut Cx) {
        if self.rt.video.couch != Some(ticket) {
            return;
        }
        if !self.couch_trailer_current() {
            self.stop_couch_trailer(cx);
            return;
        }
        let player = &self.rt.video;
        match key {
            Pad::B | Pad::Back => self.stop_couch_trailer(cx),
            Pad::LB | Pad::RB | Pad::Start => {
                self.stop_couch_trailer(cx);
                self.couch_product_input(key, cx);
            }
            Pad::A if player.error.is_some() => self.play_couch_trailer(ticket, cx),
            _ if player.error.is_some() => (),
            Pad::A | Pad::X => {
                self.couch_accepted();
                self.control_video(
                    if key == Pad::A {
                        video::Control::Toggle
                    } else {
                        video::Control::Mute
                    },
                    cx,
                );
            }
            Pad::Left | Pad::Right | Pad::LT | Pad::RT if player.duration > 0. => {
                let delta = if matches!(key, Pad::Left | Pad::LT) {
                    -10.
                } else {
                    10.
                };
                self.couch_seek(ticket, (player.elapsed + delta) / player.duration, cx);
            }
            _ => (),
        }
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_product(&mut self, cx: &mut Cx) {
        if self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.ends_with("console-personal"))
        {
            self.preview_awards();
            self.goto(P::Home);
            self.toggle_couch(cx);
            self.couch_input(Pad::Down, cx);
            return;
        }
        let i = self.index("cyberpunk");
        let home = self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.ends_with("console-detail"));
        self.games[i].owned = home;
        if home {
            self.games[i].stamp = library::now();
        } else {
            self.games[i].drive = '-';
        }
        self.region = library::Region::default();
        let epic_only = self.snapshot.as_deref().is_some_and(|s| {
            s.ends_with("couch-product") || s.ends_with("console-editions")
        }) && std::env::var("DASH_PREVIEW_EPIC_ONLY").as_deref() == Ok("1");
        if epic_only {
            self.region.restrict(false, true);
            self.games[i].steam = 0;
            self.games[i].epic_slug = "cyberpunk-2077".into();
        }
        let id = self.games[i].steam;
        let name = self.games[i].title.clone();
        let movie = matches!(
            self.snapshot.as_deref(),
            Some("couch-trailer" | "compact-couch-trailer")
        );
        let mut details = Details {
            media: if movie { vec![Media {
                title: "Трейлер игрового процесса".into(),
                url: "https://video.steamstatic.com/demo/trailer.mp4".into(),
                thumbnail: "cyberpunk".into(), video: true, ..Default::default()
            }] } else { Vec::new() },
            title: name.clone(),
            developer: "CD PROJEKT RED".into(),
            release: "10 декабря 2020 г.".into(),
            controller: Some("Полная поддержка".into()),
            tags: vec!["Ролевая игра".into(), "Открытый мир".into()],
            summary: "Исследуйте Найт-Сити в роли наёмника Ви. Выбирайте импланты, собирайте команду и ищите способ спасти собственную жизнь.".into(),
            description: "История меняется вместе с вашими решениями. Выполняйте заказы в разных районах города, знакомьтесь с его жителями и решайте, кому доверять. Между заданиями можно улучшить машину, подобрать оружие и найти новые маршруты среди небоскрёбов.".into(),
            players: (!epic_only).then_some(45_238),
            steamdb_rating: (!epic_only).then_some(89.32),
            price: if epic_only { String::new() } else { "599 ₴".into() },
            ..Default::default()
        };
        let offer = Offer {
            id,
            name: name.clone(),
            cost: if epic_only { "19,99 $".into() } else { details.price.clone() },
            sale: if epic_only { 67 } else { 0 },
            poster: Some("cyberpunk"),
            intro: details.summary.clone(),
            cover: "cyberpunk",
            tags: vec![],
            epic: true,
        };
        let mut page = Storefront {
            region: self.region,
            complete: true,
            ..Default::default()
        };
        if epic_only {
            details.media = (0..3).map(|n| Media {
                url: format!("cyberpunk-shot{n}"),
                ..Default::default()
            }).collect();
            let key = self.epic_cache_key(i);
            self.rt.epic_products.insert(key, std::sync::Arc::new(details));
            self.sample_controller_epic_offers(i);
            page.epic_sales.push(library::network::EpicSale {
                slug: self.games[i].epic_slug.clone(),
                epic_items: vec![],
                steam: None,
                score: 0,
                rank: 0,
                offer,
            });
        } else {
            self.rt.product_data.insert(id, std::sync::Arc::new(details));
            page.offers.push(offer);
            page.epic_prices.insert(model::normalize(&name), library::network::EpicPrice {
                title: name,
                label: "649 ₴".into(),
                ..Default::default()
            });
        }
        self.rt.shop = Some(page);
        self.toggle_couch(cx);
        if home {
            self.couch_input(Pad::Down, cx);
            self.couch_input(Pad::Down, cx);
        } else {
            self.couch_tab(Tab::Store, cx);
            self.couch_input(Pad::A, cx);
        }
        if let Some(card) = self.rt.couch.card.as_mut() {
            // Bundled pictures of the same game, exclusively for offline previews.
            if movie {
                card.animate_depth(false);
                if let Some(shot) = card.shots.first_mut() {
                    shot.full = ("cyberpunk", art::Kind::News(1));
                    self.rt.video = video::Player::still(card.index, 0, card.ticket);
                }
                return;
            }
            if !epic_only {
                card.shots = (0..3)
                .map(|n| {
                    let photo = ("cyberpunk", art::Kind::News(n));
                    Shot {
                        full: photo,
                        thumb: photo,
                        trailer: None,
                    }
                })
                .collect();
            }
            card.zoom = self.snapshot.as_deref() == Some("couch-gallery");
        }
        if self.demo
            && matches!(
                self.snapshot.as_deref(),
                Some("couch-product" | "compact-couch-product")
            )
        {
            match std::env::var("DASH_PREVIEW_PRODUCT").as_deref() {
                Ok("editions") => self.preview_couch_sections(i, false, cx),
                Ok("reviews") => self.preview_couch_sections(i, true, cx),
                _ => {}
            }
        }
    }

    #[cfg(feature = "previews")]
    fn preview_couch_sections(&mut self, i: usize, reviews: bool, cx: &mut Cx) {
        if !self.region.includes(Store::Steam) {
            self.couch_input(Pad::Down, cx);
            self.couch_input(if reviews { Pad::Down } else { Pad::Right }, cx);
            if let Some(card) = self.rt.couch.card.as_mut() {
                card.animate_depth(false);
            }
            return;
        }
        self.sample_controller_offers(i);
        self.games[i].epic_slug = "cyberpunk-2077".into();
        self.sample_controller_epic_offers(i);
        let steam = self.stores(i).0;
        let data = std::sync::Arc::make_mut(self.rt.product_data.entry(steam).or_default());
        let score = |total, positive| crate::product_data::Review {
            total,
            positive,
            rating: 100. * positive as f64 / total as f64,
            ..Default::default()
        };
        data.reviews = Some(score(627_200, 558_208));
        data.recent = Some(score(7_500, 7_050));
        data.local_reviews = Some(score(48_200, 43_862));
        data.preview_comments = [
            (true, "После сюжетного задания я отправился домой пешком и на полпути понял, что уже два часа просто гуляю по Найт-Сити. У каждого района свой ритм и свой свет. Особенно запомнились ночные поездки под дождём и разговоры с попутчиками.", 5210, 94),
            (true, "Второе прохождение начал с другим набором имплантов и нашёл совершенно новые пути через знакомые локации.", 8420, 27),
            (false, "Сюжет и атмосфера понравились, но на моём компьютере часто приходится снижать качество графики.", 394, 11),
        ].into_iter().enumerate().map(|(n, (recommended, text, minutes, helpful))| crate::reviews::Review {
            id: n as u64 + 1,
            recommended,
            text: text.into(),
            minutes,
            helpful,
            date: "12 ноября".into(),
            ..Default::default()
        }).collect();
        self.couch_input(Pad::Down, cx);
        self.couch_input(if reviews { Pad::Down } else { Pad::Right }, cx);
        if let Some(card) = self.rt.couch.card.as_mut() {
            card.animate_depth(false);
        }
    }

    pub(super) fn open_couch_product(
        &mut self,
        index: usize,
        listing: Option<Rc<Listing>>,
        cx: &mut Cx,
    ) {
        if self.games.get(index).is_none_or(|g| self.hidden(g)) {
            return;
        }
        self.stop_couch_trailer(cx);
        let mut card = ProductCard::new(self, index, listing);
        if !card.valid(self) {
            self.notice("Предложение изменилось. Выберите игру ещё раз.");
            return;
        }
        card.load_shots(self.desktop_product_media(index));
        if self.motion {
            card.reveal = Depth::Store.position();
            card.move_to(Depth::Overview, self.motion);
        }
        self.rt.couch.card = Some(card);
        self.couch_load_offer(index, cx);
        self.refresh_wishlist(cx);
    }

    pub(super) fn open_couch_game_store(&mut self, index: usize, cx: &mut Cx) {
        if !self.couch_valid()
            || !matches!(self.rt.couch.focused(), Some(Entry::Game(i, _)) if *i == index)
            || self
                .rt
                .couch
                .card
                .as_ref()
                .is_some_and(|c| !c.home || c.index != index || !c.valid(self))
        {
            return;
        }
        let parent = self.rt.couch.card.take();
        self.open_couch_product(index, None, cx);
        if let Some(parent) = parent {
            if let Some(card) = self.rt.couch.card.as_mut() {
                // This was already a full-screen page. A shelf expansion here
                // would flash the underlying grid before showing the store.
                card.animate_depth(false);
                card.return_page = Some(Box::new(parent));
            } else if parent.valid(self) {
                self.restore_couch_page(parent);
            }
        }
    }

    pub(super) fn open_couch_edition(&mut self, game: usize, token: u64, cx: &mut Cx) {
        let Some(index) = self
            .resolve_product(Product::Edition(game, token))
            .filter(|&j| j != game)
        else {
            self.notice("Список изданий изменился. Откройте предложения ещё раз.");
            return;
        };
        let Some(mut page) = self.rt.couch.card.take() else {
            return;
        };
        let parent = if page
            .return_page
            .as_ref()
            .is_some_and(|p| p.home && p.index == page.index)
        {
            Box::new(page)
        } else {
            page.return_page.take().unwrap_or_else(|| Box::new(page))
        };
        if index == parent.index && parent.valid(self) {
            self.restore_couch_page(*parent);
            return;
        }
        self.open_couch_product(index, None, cx);
        if let Some(card) = self.rt.couch.card.as_mut() {
            card.animate_depth(false);
            card.return_page = Some(parent);
        } else if parent.valid(self) {
            self.restore_couch_page(*parent);
        }
    }

    fn restore_couch_page(&mut self, mut parent: ProductCard) {
        parent.ticket = next_gallery();
        parent.opening = next_gallery();
        parent.page_token = next_gallery();
        parent.catalogue = None;
        self.rt.couch.card = Some(parent);
        self.bind_couch_action();
    }

    pub(super) fn open_home_game(&mut self, index: usize, cx: &mut Cx) {
        let mut card = ProductCard::new(self, index, None);
        card.home = true;
        card.background = self.games[index].library_art(art::Kind::Hero);
        if card.valid(self) {
            card.reveal = Depth::Shelf.position();
            card.move_to(Depth::Personal, self.motion);
            card.load_shots(self.desktop_product_media(index));
            self.rt.couch.card = Some(card);
            self.bind_couch_action();
            self.couch_load_offer(index, cx);
            if self.has_couch_awards(index) && !self.demo && self.public_game(&self.games[index]) {
                self.fetch_game_achievements(index, cx);
            }
        }
    }

    pub(super) fn check_couch_product(&mut self) -> bool {
        if self.rt.couch.card.as_ref().is_some_and(|c| !c.valid(self)) {
            let card = self.rt.couch.card.take();
            if self
                .rt
                .couch
                .sheet
                .as_ref()
                .is_some_and(|s| s.product || s.wish_choices())
            {
                self.rt.couch.sheet = None;
            }
            if let Some(card) = card.and_then(|c| c.relink_epic(self)) {
                self.restore_couch_page(card);
            } else {
                self.rt.couch.revision = None;
            }
            // Drop the input that discovered the change, even after a rebind.
            return false;
        }
        true
    }

    fn prepare_store_return(&mut self, card: &mut ProductCard, w: f32, h: f32) {
        if card.reveal < Depth::Overview.position() {
            if card.depth != Depth::Store {
                if card.opening_origin.is_none() {
                    card.opening_origin = self.couch_product_origin(card, w, h);
                }
                return;
            }
            if card.opening_origin.is_some() {
                // B interrupted the expansion. Reverse to the same tile, then
                // resume the unfinished scroll from the last painted offsets.
                if card.travel.is_none() {
                    let state = &mut self.rt.couch;
                    state.shelf_from = Some((state.shelf_scroll, state.shelf_col));
                    state.scroll_from = Some((state.scroll_row, state.header_collapse));
                    state.changed = Some(Instant::now());
                }
                return;
            }
        }
        // The opaque product hides the scroll. Lay out the destination here,
        // including changes in the catalogue or viewport before closing.
        card.opening_origin = None;
        let (cols, lines) = self.couch_grid(w, h);
        let state = &mut self.rt.couch;
        state.changed = None;
        state.tab_changed = None;
        state.advance_tab(false);
        state.progress = 1.;
        state.shelf_from = None;
        state.update_scroll(cols, lines);
    }

    pub(super) fn prepare_couch_product(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        self.check_couch_product();
        self.refresh_couch_editions();
        let Some(mut card) = self.rt.couch.card.take() else {
            return false;
        };
        let motion = self.motion && w.is_window_active();
        card.animate_depth(motion);
        let size = w.viewport_size();
        if !card.home && self.rt.couch.wishes.is_none() {
            self.prepare_store_return(&mut card, size.width.into(), size.height.into());
        }
        if card.depth == Depth::Shelf && card.travel.is_none() {
            self.bind_couch_action();
            return false;
        }
        if card.depth == Depth::Store && card.travel.is_none() {
            if self.couch_wishes_visible() {
                self.refresh_wishlist(cx);
            }
            return false;
        }
        if card.home {
            card.background = self.games[card.index].library_art(art::Kind::Hero);
        }
        let geometry = self.couch_story_layout(size.width.into(), size.height.into(), card.home);
        let data = self.product_details(card.index);
        card.review = card
            .review
            .min(data.map_or(0, |d| d.preview_comments.len().saturating_sub(1)));
        card.load_content(self, geometry, cx);
        card.animate_story(motion);
        self.remember_art(card.background, w, cx);
        if self.prepare_gallery(&mut card, motion, w, cx)
            || card.travel.is_some()
            || card.sliding.is_some()
            || card.scrolling.is_some()
        {
            w.request_animation_frame();
        }
        self.rt.couch.card = Some(card);
        true
    }

    pub(crate) fn couch_select_shot(&mut self, ticket: u64, n: usize, cx: &mut Cx) {
        if self.rt.couch.sheet.is_some() || self.rt.video.couch.is_some() {
            return;
        }
        if let Some(card) = self
            .rt
            .couch
            .card
            .as_mut()
            .filter(|c| c.ticket == ticket && c.overview() && c.travel.is_none() && !c.zoom)
        {
            card.select(n, n > card.current);
            cx.notify();
        }
    }

    pub(crate) fn couch_card_wish(
        &mut self,
        stamp: (u64, u64),
        command: WishAction,
        secondary: Option<WishAction>,
        cx: &mut Cx,
    ) {
        if !self.rt.couch.active
            || self.popup != D::None
            || self.rt.couch.sheet.is_some()
            || self.rt.video.couch.is_some()
            || !self.check_couch_product()
        {
            return;
        }
        let Some(card) = self.rt.couch.card.as_ref() else {
            return;
        };
        let i = card.index;
        if card.wish_stamp() == stamp
            && card.painted_wish.get() == Some((stamp, command, secondary))
            && card.overview()
            && card.travel.is_none()
            && !card.home
            && !card.zoom
            && !self.games[i].owned
            && self.wish_control(i).2 == command
            && self.wish_secondary(i).map(|w| w.2) == secondary
        {
            card.painted_wish.set(None);
            if secondary.is_some() {
                self.choose_card_wish(i);
            } else {
                self.couch_accepted();
                self.wish_action(command, cx);
            }
        }
        cx.notify();
    }

    fn refresh_couch_editions(&mut self) {
        let Some(card) = self.rt.couch.card.as_ref().filter(|c| c.editions()) else {
            return;
        };
        if card.catalogue.as_ref().is_some_and(|s| {
            s.controller_game(self) == Some(card.index)
                && s.basket.as_ref().is_some_and(|b| b.current(self))
        }) {
            return;
        }
        let sheet = self.couch_editions(card.index, card.opening);
        let selected = card.edition_focus.as_ref()
            .and_then(|key| sheet.basket.as_ref()?.focused_row(key))
            .unwrap_or_default();
        if let Some(card) = self.rt.couch.card.as_mut() {
            card.page_token = next_gallery();
            card.catalogue = Some(Box::new(sheet));
            card.select_edition(selected);
            card.edition_scroll = selected as f32;
            card.sliding = None;
        }
    }

    // The card only opens the bound, unpainted confirmation sheet. Its normal
    // paint and price checks still apply before any store or basket action.
    fn preview_couch_edition(&mut self, row: Option<usize>) {
        let Some(card) = self.rt.couch.card.as_ref().filter(|c| c.editions()) else {
            return;
        };
        if card.painted_pages().is_none() || card.sliding.is_some() || card.travel.is_some() {
            return;
        }
        let Some(sheet) = card.catalogue.as_ref() else {
            return;
        };
        let Some(basket) = sheet.basket.as_ref() else {
            return;
        };
        let n = row.unwrap_or(card.edition);
        let Some(&(choice, _)) = basket.rows.get(n) else {
            return;
        };
        if sheet.controller_game(self) != Some(card.index) || !basket.current(self) {
            self.refresh_couch_editions();
            self.notice("Предложения изменились. Проверьте цену и выберите издание ещё раз.");
            return;
        }
        if let Some(card) = self.rt.couch.card.as_mut() {
            card.select_edition(n);
            let Some(mut next) = card.catalogue.take() else {
                return;
            };
            next.selected = choice;
            card.edition_scroll = n as f32;
            card.page_token = next_gallery();
            self.rt.couch.sheet = Some(*next);
        }
    }

    fn current_product_page(&mut self, token: u64) -> bool {
        self.rt.couch.active
            && self.popup == D::None
            && self.rt.couch.sheet.is_none()
            && self.rt.video.couch.is_none()
            && self.check_couch_product()
            && self
                .rt
                .couch
                .card
                .as_ref()
                .is_some_and(|card| card.page_token == token && !card.zoom && card.travel.is_none())
    }

    pub(crate) fn couch_story_press(&mut self, token: u64, button: Pad, cx: &mut Cx) {
        if self.current_product_page(token) {
            if let Some(card) = self.rt.couch.card.as_mut().filter(|c| c.overview()) {
                card.scroll_story(button);
                cx.notify();
            }
        }
    }

    pub(crate) fn couch_product_press(
        &mut self,
        token: u64,
        button: Pad,
        row: Option<usize>,
        cx: &mut Cx,
    ) {
        if !self.current_product_page(token) {
            return;
        }
        if let Some(n) = row {
            if button == Pad::A {
                self.preview_couch_edition(Some(n));
                cx.notify();
            }
        } else {
            self.couch_input(button, cx);
        }
    }

    fn couch_section_input(&mut self, button: Pad, cx: &mut Cx) {
        let Some(card) = self.rt.couch.card.as_ref() else {
            return;
        };
        let count = if card.editions() {
            card.catalogue
                .as_ref()
                .and_then(|s| s.basket.as_ref())
                .map_or(0, |b| b.rows.len())
        } else {
            self.product_details(card.index)
                .map_or(0, |d| d.preview_comments.len())
        };
        let Some(card) = self.rt.couch.card.as_mut() else {
            return;
        };
        let pages = card.painted_pages().unwrap_or(1).max(1);
        if !card.editions() && card.painted_pages().is_some() {
            card.review_page = card.review_page.min(pages - 1);
        }
        match button {
            Pad::Down | Pad::RT if card.editions() => card.move_to(Depth::Reviews, self.motion),
            Pad::Down | Pad::RT if card.review_page + 1 < pages => {
                card.review_page += 1;
            }
            Pad::Up | Pad::LT if !card.editions() && card.review_page > 0 => {
                card.review_page -= 1;
            }
            Pad::Up | Pad::LT | Pad::B | Pad::Back => {
                let depth = if card.editions() {
                    Depth::Overview
                } else {
                    Depth::Editions
                };
                card.move_to(depth, self.motion);
                self.refresh_couch_editions();
            }
            Pad::Left | Pad::Right | Pad::LB | Pad::RB if count > 1 => {
                let index = if card.editions() {
                    card.edition
                } else {
                    card.review
                };
                let forward = matches!(button, Pad::Right | Pad::RB);
                let n = if forward {
                    (index + 1) % count
                } else {
                    (index + count - 1) % count
                };
                card.page_token = next_gallery();
                if card.editions() {
                    card.select_edition(n);
                    let start = |i: usize| i.saturating_sub(1).min(count.saturating_sub(3));
                    card.sliding = (index.abs_diff(n) == 1 && start(index) != start(n))
                        .then(|| (card.edition_scroll, Instant::now()));
                } else {
                    card.review = n;
                    card.review_page = 0;
                }
            }
            Pad::A if card.editions() => self.preview_couch_edition(None),
            Pad::Start => self.couch_options(),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn couch_product_input(&mut self, button: Pad, cx: &mut Cx) {
        let Some(card) = self.rt.couch.card.as_mut() else {
            return;
        };
        let i = card.index;
        let len = card.shots.len();
        match button {
            Pad::A | Pad::X | Pad::Y if card.travel.is_some() => return,
            _ if matches!(card.depth, Depth::Editions | Depth::Reviews) => {
                self.couch_section_input(button, cx);
                return;
            }
            _ if card.depth == Depth::Store => return,
            Pad::Down | Pad::RT if card.depth == Depth::Shelf => {
                card.move_to(Depth::Personal, self.motion);
            }
            _ if card.depth == Depth::Shelf => return,
            Pad::Down | Pad::RT if card.depth == Depth::Personal && !card.zoom => {
                card.move_to(Depth::Overview, self.motion);
            }
            Pad::Down if !card.zoom => {
                card.move_to(Depth::Editions, self.motion);
                self.refresh_couch_editions();
            }
            Pad::Left | Pad::LB | Pad::Right | Pad::RB if len > 1 => {
                if card.depth == Depth::Personal && !card.zoom {
                    card.move_to(Depth::Overview, self.motion);
                }
                let step = if matches!(button, Pad::Left | Pad::LB) {
                    len - 1
                } else {
                    1
                };
                card.select(
                    (card.current + step) % len,
                    matches!(button, Pad::Right | Pad::RB),
                );
            }
            Pad::A | Pad::B | Pad::Back | Pad::X if card.zoom => {
                card.zoom = false;
            }
            Pad::B | Pad::Up | Pad::LT if card.depth == Depth::Personal && !card.zoom => {
                if self.motion && card.reveal > 0. {
                    card.move_to(Depth::Shelf, self.motion);
                } else {
                    self.rt.couch.card = None;
                    self.bind_couch_action();
                }
            }
            Pad::B | Pad::Up | Pad::LT
                if card.home && !card.zoom && (button != Pad::LT || card.story_line == 0) =>
            {
                card.move_to(Depth::Personal, self.motion);
            }
            Pad::Back if card.home => {
                if self.has_couch_awards(i) {
                    self.open_couch_awards(i, cx);
                } else {
                    self.couch_product_input(Pad::B, cx);
                }
            }
            Pad::B | Pad::Back => {
                if self.motion && card.reveal > 1. && card.return_page.is_none() {
                    card.move_to(Depth::Store, self.motion);
                    cx.notify();
                    return;
                }
                let parent = card.return_page.take();
                self.rt.couch.card = None;
                if let Some(parent) = parent.filter(|p| p.valid(self)) {
                    self.restore_couch_page(*parent);
                } else if self.couch_wishes_visible() {
                    self.refresh_wishlist(cx);
                }
            }
            Pad::X if card.trailer().is_some() => {
                let ticket = card.ticket;
                self.play_couch_trailer(ticket, cx);
            }
            Pad::X if len > 0 => {
                card.zoom = true;
            }
            Pad::Y if card.home && !card.zoom => {
                self.rt.couch.sheet = Some(self.couch_game_sheet(i));
            }
            Pad::A if card.home && !card.zoom => self.couch_activate(false, cx),
            Pad::Y if !card.zoom && !self.games[i].owned => {
                if let Some((stamp, command, secondary)) = card.painted_wish.get() {
                    self.couch_card_wish(stamp, command, secondary, cx);
                }
            }
            Pad::A if !card.zoom => {
                let sheet = self.couch_prices(i);
                if !sheet.choices.is_empty() {
                    self.rt.couch.sheet = Some(sheet);
                } else {
                    self.notice("Предложений в этом регионе пока нет.");
                }
            }
            Pad::LT | Pad::RT if !card.zoom => card.scroll_story(button),
            Pad::Start => self.couch_options(),
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;
    use library::network::EpicSale;

    fn preview_store(a: &mut Launcher, cx: &mut Cx, filter: usize) {
        a.region = library::Region::for_store(Store::Steam);
        a.preview_storefront();
        a.begin_couch(cx);
        a.rt.couch.filters[Tab::Store as usize] = filter;
        a.couch_tab(Tab::Store, cx);
        a.rt.couch.store_slide = None;
        a.motion = true;
    }

    #[gpui::test]
    fn store_expansion_captures_clicked_row_and_lands_at_settled_focus(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            preview_store(a, cx, 0);
            let (w, h) = (1920., 1080.);
            let item = a.rt.couch.shelves[1].items[0].clone();
            a.rt.couch.shelf_col = 3.;
            a.couch_open_shelf(1, 0, &item, cx);
            let mut card = a.rt.couch.card.take().unwrap();
            assert_eq!(a.rt.couch.shelf(), Some((1, 0)));
            assert_eq!(a.rt.couch.shelf_col, 0.);
            a.prepare_store_return(&mut card, w, h);
            let start = card.opening_origin.unwrap();
            let lead = if a.rt.couch.shelves[1].deal_stack() {
                art::Kind::Hero
            } else {
                art::Kind::Feature
            };
            assert!(start.kind == lead);
            assert!(start.frame[1] > h * 0.5);
            card.reveal = 1.65;
            a.prepare_store_return(&mut card, w, h);
            assert_eq!(card.opening_origin.unwrap().frame, start.frame);
            card.animate_depth(false);
            a.prepare_store_return(&mut card, w, h);
            assert_eq!(a.rt.couch.shelf_scroll, 1.);
            assert!(card.opening_origin.is_none());
            card.move_to(Depth::Store, true);
            card.reveal = 1.4;
            a.prepare_store_return(&mut card, w, h);
            let end = a.couch_product_origin(&card, w, h).unwrap().frame;
            assert!(end[1] < start.frame[1]);
            let (cols, lines) = a.couch_grid(w, h);
            a.rt.couch.update_scroll(cols, lines);
            assert_eq!(a.couch_product_origin(&card, w, h).unwrap().frame, end);
        });
    }

    #[gpui::test]
    fn store_quick_right_then_open_finishes_horizontal_scroll_behind_product(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            preview_store(a, cx, 0);
            for button in [Pad::Right, Pad::A] {
                a.couch_input(button, cx);
            }
            let mut card = a.rt.couch.card.take().unwrap();
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            a.prepare_store_return(&mut card, 1280., 720.);
            let first = &a.rt.couch.shelves[0];
            let kind = if first.deal_stack() {
                art::Kind::Small
            } else if first.suggestions() || first.items.len() <= 2 {
                art::Kind::Feature
            } else {
                art::Kind::Cover
            };
            assert!(card.opening_origin.unwrap().kind == kind);
            assert_eq!(a.rt.couch.shelf_col, 0.);
            card.animate_depth(false);
            a.prepare_store_return(&mut card, 1280., 720.);
            assert_eq!(a.rt.couch.shelf_col, 1.);
            assert!(a.rt.couch.shelf_from.is_none());
        });
    }

    #[gpui::test]
    fn store_interrupted_expansion_reverses_before_resuming_scroll(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            preview_store(a, cx, 0);
            let item = a.rt.couch.shelves[1].items[0].clone();
            a.couch_open_shelf(1, 0, &item, cx);
            let mut card = a.rt.couch.card.take().unwrap();
            let (w, h) = (1280., 720.);
            a.prepare_store_return(&mut card, w, h);
            let start = card.opening_origin.unwrap().frame;
            card.reveal = 1.4;
            card.move_to(Depth::Store, true);
            a.prepare_store_return(&mut card, w, h);
            assert_eq!(a.couch_product_origin(&card, w, h).unwrap().frame, start);
            card.animate_depth(false);
            a.prepare_store_return(&mut card, w, h);
            let (cols, lines) = a.couch_grid(w, h);
            let state = &mut a.rt.couch;
            for progress in [0., 0.5, 1.] {
                state.progress = progress;
                state.update_scroll(cols, lines);
                assert_eq!(state.shelf_scroll, progress);
            }
        });
    }

    #[gpui::test]
    fn store_expired_sale_does_not_shrink_into_another_offer(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            preview_store(a, cx, 1);
            assert!(a.rt.couch.rows.len() > 1);
            a.couch_input(Pad::A, cx);
            let mut card = a.rt.couch.card.take().unwrap();
            a.prepare_store_return(&mut card, 1280., 720.);
            assert!(card.opening_origin.is_some());
            let listing = card.store_listing().unwrap();
            let id = listing.offer.id;
            a.rt.prices.insert((id, a.region), Some("41 USD".into()));
            a.rt.shop_generation += 1;
            a.couch_refresh_rows();
            assert!(listing.resolve(a).is_some());
            assert!(
                matches!(a.rt.couch.focused(), Some(Entry::Offer(next)) if !next.same(listing))
            );
            assert!(a.couch_product_origin(&card, 1280., 720.).is_none());
            card.animate_depth(false);
            a.prepare_store_return(&mut card, 1280., 720.);
            card.move_to(Depth::Store, true);
            card.reveal = 1.5;
            a.prepare_store_return(&mut card, 1280., 720.);
            assert!(a.couch_product_origin(&card, 1280., 720.).is_none());
        });
    }

    #[gpui::test]
    fn two_wish_destinations_open_a_bound_sheet_and_never_fall_back_to_another_store(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.preview_dual_wish(cx);
            a.motion = false;
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            let remove = a.wish_control(i).2;
            let add = a.wish_secondary(i).unwrap().2;
            assert!(matches!(remove, WishAction::Change { add: false, .. }));
            assert!(matches!(add, WishAction::Epic { game:Some(game), add:true, .. } if game == i));
            let paint = |a: &Launcher| {
                a.rt.couch
                    .card
                    .as_ref()
                    .unwrap()
                    .on_wish_paint(remove, Some(add))()
            };
            paint(a);
            a.couch_input(Pad::Y, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert!(sheet.wish_choices());
            assert_eq!(sheet.choices.len(), 2);
            assert!(matches!(sheet.choices[0].2, Order::Act(A::Ui(Cmd::Wish(c))) if c == remove));
            assert!(matches!(sheet.choices[1].2, Order::Act(A::Ui(Cmd::Wish(c))) if c == add));
            assert_eq!(sheet.choices[1].0, "epic");
            a.couch_input(Pad::B, cx);
            paint(a);
            a.rt.epic_products.clear();
            assert!(a.wish_secondary(i).is_none());
            a.couch_input(Pad::Y, cx);
            assert!(a.rt.couch.sheet.is_none());
            assert_eq!(a.rt.prefs.wishlist.len(), 1);
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn gamepad_and_late_mouse_click_never_invert_wishlist_action(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.games[i].owned = false;
            a.motion = false;
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            let stamp = card.wish_stamp();
            let add = a.wish_control(i).2;
            assert!(matches!(
                add,
                crate::wishlist::Action::Change { add: true, .. }
            ));
            card.on_wish_paint(add, None)();
            let g = &a.games[i];
            a.rt.prefs.wishlist.push(crate::wishlist::Saved {
                title: g.title.clone(),
                steam: g.steam,
                slug: g.epic_slug.clone(),
                epic: false,
            });
            let remove = a.wish_control(i).2;
            assert!(matches!(
                remove,
                crate::wishlist::Action::Change { add: false, .. }
            ));
            a.couch_input(Pad::Y, cx);
            assert_eq!(a.rt.prefs.wishlist.len(), 1);
            a.rt.couch
                .card
                .as_ref()
                .unwrap()
                .on_wish_paint(remove, None)();
            a.couch_card_wish(stamp, add, None, cx);
            assert_eq!(a.rt.prefs.wishlist.len(), 1);
            a.couch_input(Pad::Y, cx);
            assert!(a.rt.prefs.wishlist.is_empty());
            a.couch_input(Pad::Y, cx);
            assert!(a.rt.prefs.wishlist.is_empty());
        });
    }

    #[gpui::test]
    fn returning_from_editions_needs_a_fresh_stationary_frame(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.games[i].owned = false;
            let (_, ticket) = clip_card(a, cx);
            a.motion = true;
            let add = a.wish_control(i).2;
            let card = a.rt.couch.card.as_ref().unwrap();
            let original = card.wish_stamp();
            let late = card.on_wish_paint(add, None);
            card.on_wish_paint(add, None)();
            assert!(card.painted_wish.get().is_some());

            a.couch_input(Pad::Down, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            card.animate_depth(false);
            assert_eq!(card.reveal, 3.);
            assert!(card.painted_wish.get().is_none());
            a.couch_input(Pad::B, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert!(card.overview() && card.travel.is_some());
            let in_flight = card.on_wish_paint(add, None);
            card.on_wish_paint(add, None)();
            assert!(card.painted_wish.get().is_none());
            assert!(a.couch_clip(ticket).is_none());
            for key in [Pad::Y, Pad::X, Pad::A] {
                a.couch_input(key, cx);
            }
            assert!(a.rt.couch.sheet.is_none() && a.rt.video.couch.is_none());
            assert!(a.rt.prefs.wishlist.is_empty() && a.rt.opened.is_empty());

            let card = a.rt.couch.card.as_mut().unwrap();
            card.animate_depth(false);
            late();
            in_flight();
            assert!(card.painted_wish.get().is_none());
            assert_eq!(card.ticket, ticket);
            assert_ne!(card.wish_stamp(), original);
            a.couch_input(Pad::Y, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            card.on_wish_paint(add, None)();
            a.couch_card_wish(original, add, None, cx);
            assert!(a.rt.prefs.wishlist.is_empty());
            a.couch_input(Pad::Y, cx);
            assert_eq!(a.rt.prefs.wishlist.len(), 1);
        });
    }

    #[gpui::test]
    fn motion_disabled_returns_immediately_but_still_revokes_the_old_wish(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            let i = a.index("cyberpunk");
            a.games[i].owned = false;
            a.sample_controller_offers(i);
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            card.on_wish_paint(a.wish_control(i).2, None)();
            for key in [Pad::Down, Pad::B, Pad::Y] {
                a.couch_input(key, cx);
            }
            let card = a.rt.couch.card.as_ref().unwrap();
            assert!(card.overview() && card.travel.is_none());
            assert!(a.rt.prefs.wishlist.is_empty());
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.as_ref().is_some_and(|s| s.product));
            assert!(a.rt.opened.is_empty());
        });
    }

    fn clip_card(a: &mut Launcher, cx: &mut Cx) -> (usize, u64) {
        a.motion = false;
        let i = a.index("cyberpunk");
        let id = a.games[i].steam;
        a.rt.product_data.insert(
            id,
            std::sync::Arc::new(Details {
                media: vec![
                    Media {
                        video: true,
                        url: "file:///untrusted.mp4".into(),
                        ..Default::default()
                    },
                    Media {
                        title: "Трейлер".into(),
                        video: true,
                        thumbnail: "cyberpunk".into(),
                        url: "https://video.steamstatic.com/test.mp4".into(),
                        sources: vec!["https://video.steamstatic.com/test.mp4".into()],
                        ..Default::default()
                    },
                    Media {
                        url: "cyberpunk".into(),
                        ..Default::default()
                    },
                    Media {
                        video: true,
                        url: "https://media-cdn.epicgames.com/test.m3u8".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
        );
        a.begin_couch(cx);
        a.open_couch_product(i, None, cx);
        let card = a.rt.couch.card.as_ref().unwrap();
        assert_eq!(card.shots.len(), 3);
        assert_eq!(card.trailer(), Some(1));
        assert!(a.rt.video.couch.is_none());
        (i, card.ticket)
    }

    #[gpui::test]
    fn trailer_only_starts_on_explicit_play_and_back_keeps_images_and_product(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (i, old) = clip_card(a, cx);
            a.couch_input(Pad::RB, cx);
            assert!(a.rt.couch.card.as_ref().unwrap().trailer().is_none());
            a.play_couch_trailer(old, cx);
            assert!(a.rt.video.couch.is_none());
            a.couch_input(Pad::X, cx);
            assert!(a.rt.couch.card.as_ref().unwrap().zoom);
            a.couch_input(Pad::Right, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!(card.trailer(), Some(3));
            assert!(!card.zoom && a.rt.video.couch.is_none());
            a.couch_input(Pad::X, cx);
            // Stream::start refuses native decoding in tests. Exercise the
            // visible failure and retry path without touching any network.
            assert!(a.rt.video.matches(i, 3) && a.rt.video.muted && a.rt.video.error.is_some());
            assert!(a.couch_trailer_current());
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none() && a.rt.video.error.is_some());
            a.couch_input(Pad::B, cx);
            assert!(a.rt.video.couch.is_none());
            assert_eq!(a.rt.couch.card.as_ref().unwrap().trailer(), Some(3));
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.card.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn trailer_controls_seek_pause_and_stop_before_changing_gallery_or_leaving(
        cx: &mut TestAppContext,
    ) {
        use video::Control;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (i, ticket) = clip_card(a, cx);
            a.rt.video = video::Player::still(i, 1, ticket);
            let controls = a.rt.video.capture_controls();
            a.couch_input(Pad::A, cx);
            a.couch_input(Pad::X, cx);
            a.couch_input(Pad::LT, cx);
            a.couch_input(Pad::Right, cx);
            a.couch_seek(ticket, f64::NAN, cx);
            a.couch_seek(ticket, 4., cx);
            a.couch_input(Pad::RB, cx);
            assert!(matches!(controls.try_recv(), Ok(Control::Toggle)));
            assert!(matches!(controls.try_recv(), Ok(Control::Mute)));
            for expected in [24. / 138., 44. / 138., 1.] {
                assert!(
                    matches!(controls.try_recv(), Ok(Control::Seek(t)) if (t-expected).abs() < 1e-8)
                );
            }
            assert!(matches!(controls.try_recv(), Ok(Control::Stop)));
            assert_eq!(a.rt.couch.card.as_ref().unwrap().current, 1);
            assert!(a.rt.video.couch.is_none() && a.rt.couch.sheet.is_none());
            a.couch_input(Pad::LB, cx);
            let next = a.rt.couch.card.as_ref().unwrap().ticket;
            a.rt.video = video::Player::still(i, 1, next);
            let controls = a.rt.video.capture_controls();
            a.couch_seek(ticket, 0.1, cx);
            a.couch_tab(Tab::Library, cx);
            assert!(matches!(controls.try_recv(), Ok(Control::Stop)));
            assert!(a.rt.video.couch.is_none() && a.rt.couch.card.is_none());
            let (i, ticket) = clip_card(a, cx);
            a.rt.video = video::Player::still(i, 1, ticket);
            let controls = a.rt.video.capture_controls();
            a.end_couch(cx);
            assert!(matches!(controls.try_recv(), Ok(Control::Stop)));
        });
    }

    #[gpui::test]
    fn trailer_rejects_replaced_sources_region_edition_or_profile_before_unmute(
        cx: &mut TestAppContext,
    ) {
        for case in 0..6 {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            app.update(cx, |a, cx| {
                let (i, ticket) = clip_card(a, cx);
                a.rt.video = video::Player::still(i, 1, ticket);
                let controls = a.rt.video.capture_controls();
                let id = a.games[i].steam;
                match case {
                    0 => a.region = library::Region::for_store(Store::Epic),
                    1 => a.games[i].uid.push_str("-other"),
                    2 => a.games[i].epic_items.push("other:edition".into()),
                    3 => a.rt.profile_key = a.rt.profile_key.wrapping_add(1),
                    4 => {
                        std::sync::Arc::make_mut(a.rt.product_data.get_mut(&id).unwrap()).media[1]
                            .sources[0] = "https://video.steamstatic.com/replaced.mp4".into()
                    }
                    _ => {
                        a.rt.prefs.hidden.insert(a.games[i].uid.clone());
                    }
                }
                assert!(!a.couch_trailer_current());
                a.couch_input(Pad::X, cx);
                assert!(matches!(controls.try_recv(), Ok(video::Control::Stop)));
                assert!(a.rt.video.couch.is_none() && a.rt.couch.sheet.is_none());
                a.play_couch_trailer(ticket, cx);
                assert!(a.rt.video.couch.is_none() && a.rt.opened.is_empty());
            });
        }
    }

    #[gpui::test]
    fn trailer_compact_and_wide_keyboard_controls_keep_the_card(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            let (i, ticket) = clip_card(&mut a, cx);
            a.rt.video = video::Player::still(i, 1, ticket);
            a
        });
        let controls = app.update(ui, |a, _| a.rt.video.capture_controls());
        ui.simulate_resize(size(px(800.), px(480.)));
        ui.simulate_keystrokes("right x");
        ui.simulate_resize(size(px(1376.), px(774.)));
        ui.simulate_keystrokes("enter escape");
        assert!(matches!(controls.try_recv(), Ok(video::Control::Seek(_))));
        assert!(matches!(controls.try_recv(), Ok(video::Control::Mute)));
        assert!(matches!(controls.try_recv(), Ok(video::Control::Toggle)));
        assert!(matches!(controls.try_recv(), Ok(video::Control::Stop)));
        assert!(app.read_with(ui, |a, _| a.rt.video.couch.is_none()
            && a.rt
                .couch
                .card
                .as_ref()
                .is_some_and(|c| c.trailer() == Some(1))
            && a.rt.couch.sheet.is_none()
            && a.rt.opened.is_empty()));
    }

    fn paint_section(a: &mut Launcher, pages: usize) -> u64 {
        let card = a.rt.couch.card.as_mut().unwrap();
        card.animate_depth(false);
        card.on_page_paint(card.editions(), pages)();
        card.page_token
    }

    #[gpui::test]
    fn vertical_product_pages_preserve_story_shot_and_last_review(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (i, _) = clip_card(a, cx);
            let steam = a.stores(i).0;
            let data = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
            data.preview_comments = vec![Default::default(), Default::default()];
            a.couch_input(Pad::Right, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            let ticket = card.ticket;
            card.story = (0..100).map(|i| i.to_string()).collect();
            card.per_page = 5;
            a.couch_input(Pad::RT, cx);
            a.couch_input(Pad::Down, cx);
            let token = paint_section(a, 1);
            a.couch_input(Pad::Down, cx);
            a.couch_product_press(token, Pad::A, Some(0), cx);
            assert!(a.rt.couch.sheet.is_none());
            a.couch_input(Pad::Right, cx);
            paint_section(a, 3);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Up, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!(card.reveal, 4.);
            assert_eq!((card.review, card.review_page), (1, 1));
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.card.as_ref().unwrap().editions());
            a.couch_input(Pad::Up, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert!(card.overview());
            assert_eq!((card.ticket, card.current, card.story_line), (ticket, 1, 5));
            assert!(a.rt.opened.is_empty() && a.rt.video.couch.is_none());
        });
    }

    #[gpui::test]
    fn edition_needs_current_price_then_a_separately_painted_sheet(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_controller_offers(i);
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            a.couch_input(Pad::Down, cx);
            let old = paint_section(a, 1);
            a.couch_input(Pad::Right, cx);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none());
            paint_section(a, 1);
            a.couch_product_press(old, Pad::A, Some(0), cx);
            assert!(a.rt.couch.sheet.is_none());
            a.couch_input(Pad::A, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(
                sheet.choices[sheet.selected].1,
                "Cyberpunk 2077: Ultimate Edition"
            );
            assert!(!sheet.visible(sheet.selected));
            a.couch_input(Pad::A, cx);
            assert!(a.cart_review().is_none() && a.rt.opened.is_empty());
            a.couch_input(Pad::B, cx);
            a.refresh_couch_editions();
            let token = paint_section(a, 1);
            let steam = a.stores(i).0;
            let data = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
            data.editions[0].price = "800 ₴".into();
            a.couch_product_press(token, Pad::A, Some(0), cx);
            assert_ne!(a.rt.couch.card.as_ref().unwrap().page_token, token);
            assert!(
                a.rt.couch.sheet.is_none() && a.cart_review().is_none() && a.rt.opened.is_empty()
            );
        });
    }

    #[gpui::test]
    fn gamepad_keeps_the_exact_edition_across_repricing_reorder_and_back(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            let i = a.index("cyberpunk");
            let steam = a.stores(i).0;
            a.sample_controller_offers(i);
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Right, cx);
            let old = paint_section(a, 1);
            let data = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
            data.editions[1].price = "800 ₴".into();
            a.refresh_couch_editions();
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!(card.edition, 1);
            assert_ne!(card.page_token, old);
            a.couch_product_press(old, Pad::A, Some(1), cx);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none());

            paint_section(a, 1);
            a.couch_input(Pad::A, cx);
            let id = a.rt.couch.sheet.as_ref().unwrap().id;
            let data = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
            data.editions.swap(1, 2);
            a.sync_couch_basket();
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_ne!(sheet.id, id);
            assert_eq!(sheet.selected, 2);
            assert_eq!(sheet.choices[2].1, "Cyberpunk 2077: Ultimate Edition");
            assert!(!sheet.visible(2));
            a.couch_input(Pad::B, cx);
            a.refresh_couch_editions();
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!((card.edition, card.edition_scroll), (2, 2.));

            // A replacement with the same title must not inherit focus.
            let data = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
            data.editions[2].package += 100;
            a.refresh_couch_editions();
            assert_eq!(a.rt.couch.card.as_ref().unwrap().edition, 0);
            assert!(a.rt.opened.is_empty() && a.cart_review().is_none());
        });
    }

    #[gpui::test]
    fn leaving_the_store_disables_actions_until_the_last_frame(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = true;
            let i = a.index("cyberpunk");
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            assert_eq!(a.rt.couch.card.as_ref().unwrap().reveal, 1.);
            let token = paint_section(a, 1);
            a.couch_input(Pad::B, cx);
            a.couch_product_press(token, Pad::A, None, cx);
            a.couch_input(Pad::A, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!(card.depth, Depth::Store);
            assert!(a.couch_checkout(i).is_none());
            assert!(a.rt.couch.sheet.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn compact_and_tv_sections_keep_the_same_selection_after_reading(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut view = Launcher::new(handle, Instant::now());
            view.motion = false;
            let i = view.index("cyberpunk");
            view.sample_controller_offers(i);
            let steam = view.stores(i).0;
            let data = std::sync::Arc::make_mut(view.rt.product_data.get_mut(&steam).unwrap());
            data.preview_comments = vec![crate::reviews::Review {
                id: 1,
                text: "Длинный отзыв о городе и его жителях. ".repeat(120),
                ..Default::default()
            }];
            view.begin_couch(cx);
            view.open_couch_product(i, None, cx);
            view
        });
        for (w, h) in [(920., 560.), (1920., 1080.)] {
            ui.simulate_resize(size(px(w), px(h)));
            ui.simulate_keystrokes("down right");
            ui.simulate_keystrokes("down");
            assert!(app.read_with(ui, |a, _| {
                let c = a.rt.couch.card.as_ref().unwrap();
                c.reveal == 4. && c.painted_pages().is_some_and(|n| n > 1)
            }));
            ui.simulate_keystrokes("down");
            assert!(app.read_with(ui, |a, _| a.rt.couch.card.as_ref().unwrap().review_page > 0));
            ui.simulate_keystrokes("escape");
            ui.simulate_keystrokes("enter");
            assert!(
                app.read_with(ui, |a, _| a.rt.couch.sheet.as_ref().is_some_and(|sheet| {
                    sheet.choices[sheet.selected].1 == "Cyberpunk 2077: Ultimate Edition"
                }))
            );
            ui.simulate_keystrokes("escape left escape");
            assert!(app.read_with(ui, |a, _| {
                a.rt.couch
                    .card
                    .as_ref()
                    .is_some_and(|c| c.overview() && c.edition == 0)
                    && a.rt.opened.is_empty()
            }));
        }
    }

    #[gpui::test]
    fn home_story_scrolls_lines_then_pages_and_returns_to_the_same_game(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.begin_couch(cx);
            let original = a.rt.couch.focused().unwrap().clone();
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.card.as_ref().unwrap().depth, Depth::Personal);
            a.couch_input(Pad::Down, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            assert_eq!(card.depth, Depth::Overview);
            card.story = (0..9).map(|i| format!("Line {i}")).collect();
            card.per_page = 3;
            card.animate_depth(false);
            let token = card.page_token;
            for (key, first) in [
                (Pad::Down, 1.),
                (Pad::RT, 4.),
                (Pad::RT, 6.),
                (Pad::Down, 6.),
                (Pad::LT, 3.),
                (Pad::Up, 2.),
                (Pad::LT, 0.),
            ] {
                if matches!(key, Pad::Up | Pad::Down) {
                    a.couch_story_press(token, key, cx);
                } else {
                    a.couch_input(key, cx);
                }
                let card = a.rt.couch.card.as_mut().unwrap();
                card.animate_story(false);
                assert_eq!(card.story_scroll, first);
            }
            a.couch_input(Pad::Up, cx);
            assert_eq!(a.rt.couch.card.as_ref().unwrap().depth, Depth::Personal);
            a.couch_input(Pad::Up, cx);
            assert!(a.rt.couch.card.is_none());
            assert!(a.rt.couch.focused().unwrap().same(&original));
        });
    }

    #[gpui::test]
    fn home_back_preserves_zoom_selection_and_reading_position(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = true;
            a.begin_couch(cx);
            a.couch_input(Pad::Down, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            card.animate_depth(false);
            assert_eq!(card.reveal, 1.);
            card.shots = (0..2)
                .map(|n| {
                    let photo = ("arc", art::Kind::News(n));
                    Shot {
                        full: photo,
                        thumb: photo,
                        trailer: None,
                    }
                })
                .collect();
            card.story = vec!["One".into(), "Two".into()];
            card.per_page = 1;
            a.couch_input(Pad::Down, cx);
            a.rt.couch.card.as_mut().unwrap().animate_depth(false);
            a.couch_input(Pad::Right, cx);
            let ticket = a.rt.couch.card.as_ref().unwrap().ticket;
            for key in [Pad::RT, Pad::X, Pad::B, Pad::B] {
                a.couch_input(key, cx);
            }
            let card = a.rt.couch.card.as_mut().unwrap();
            assert_eq!(card.depth, Depth::Personal);
            assert!(!card.zoom);
            assert_eq!((card.current, card.story_line, card.ticket), (1, 1, ticket));
            a.couch_input(Pad::Down, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            card.animate_depth(false);
            assert_eq!((card.reveal, card.current, card.story_line), (2., 1, 1));
            a.couch_input(Pad::B, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            card.animate_depth(false);
            assert_eq!(card.reveal, 1.);
            a.couch_input(Pad::Up, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!(card.depth, Depth::Shelf);
            assert_eq!(card.travel.unwrap().0, 1.);
            // Reverse before the outgoing frame finishes.
            a.couch_input(Pad::Down, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert_eq!(card.depth, Depth::Personal);
            assert_eq!(card.ticket, ticket);
        });
    }

    #[gpui::test]
    fn personal_achievements_and_description_return_to_the_same_game(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut view = Launcher::new(handle, Instant::now());
            view.rt = runtime::Runtime::preview();
            view.motion = false;
            view
        });
        for (w, h) in [(920., 560.), (1920., 1080.)] {
            ui.simulate_resize(size(px(w), px(h)));
            ui.simulate_keystrokes("f11 down");
            let ticket = app.read_with(ui, |a, _| a.rt.couch.card.as_ref().unwrap().ticket);
            ui.simulate_click(point(px(w * 0.15), px(h * 0.74)), Modifiers::default());
            assert!(app.read_with(ui, |a, _| a.rt.couch.awards.is_some()));
            ui.simulate_keystrokes("escape down");
            assert!(app.read_with(ui, |a, _| a
                .rt
                .couch
                .card
                .as_ref()
                .is_some_and(|c| c.reveal == 2. && c.ticket == ticket)));
            ui.simulate_keystrokes("escape");
            assert!(app.read_with(ui, |a, _| a
                .rt
                .couch
                .card
                .as_ref()
                .is_some_and(|c| c.reveal == 1. && c.ticket == ticket)));
            ui.simulate_keystrokes("up f11");
            assert!(app.read_with(ui, |a, _| !a.rt.couch.active && a.rt.opened.is_empty()));
        }
    }

    #[gpui::test]
    fn screenshots_skip_invalid_video_and_preserve_story_and_focus(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let image = |url: &str| Media {
                url: url.into(),
                ..Default::default()
            };
            let data = std::sync::Arc::new(Details {
                media: vec![
                    Media {
                        video: true,
                        ..image("arc")
                    },
                    image("cyberpunk"),
                    image("cyberpunk"),
                    image("not-a-fixture"),
                    Media {
                        thumbnail: "rdr2".into(),
                        ..Default::default()
                    },
                ],
                description: "Ночной город\nПервая глава\nВторая глава\nПоследняя глава".into(),
                ..Default::default()
            });
            a.rt.product_data.insert(a.games[i].steam, data.clone());
            a.begin_couch(cx);
            a.couch_input(Pad::Right, cx);
            let previous = a.rt.couch.index();
            a.open_couch_product(i, None, cx);
            let card = a.rt.couch.card.as_mut().unwrap();
            card.load_story(&data.summary, &data.description, (540., 20., 2), cx);
            assert_eq!(card.story.len(), 4);
            assert_eq!(card.per_page, 2);
            assert_eq!(card.shots.len(), 2);
            assert_eq!(card.shots[1].full.0, "rdr2");
            card.animate_depth(false);
            let token = card.page_token;
            a.couch_story_press(token, Pad::Down, cx);
            for key in [Pad::X, Pad::LB, Pad::B, Pad::A] {
                a.couch_input(key, cx);
            }
            assert!(a.rt.couch.sheet.as_ref().is_some_and(|s| s.product));
            a.couch_input(Pad::B, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            assert!(!card.zoom && card.story_line == 1 && card.current == 1);
            a.motion = false;
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.index(), previous);
            assert!(a.rt.couch.active && a.rt.couch.card.is_none() && a.rt.opened.is_empty());
        });
    }

    fn edition(slug: &str) -> EpicSale {
        EpicSale {
            epic_items: vec![],
            slug: slug.into(),
            steam: None,
            score: 0,
            rank: 0,
            offer: Offer {
                id: 0,
                name: "DASH edition".into(),
                cost: "14 USD".into(),
                sale: 0,
                tags: Vec::new(),
                cover: "arc",
                intro: String::new(),
                epic: true,
                poster: None,
            },
        }
    }

    #[gpui::test]
    fn late_steam_link_keeps_only_the_exact_epic_card_and_discards_old_input(
        cx: &mut TestAppContext,
    ) {
        for case in [
            "link",
            "enriched",
            "item",
            "slug",
            "uid",
            "steam",
            "duplicate",
        ] {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            app.update(cx, |a, cx| {
                a.motion = false;
                a.region = library::Region::default();
                let mut row = edition("dash-original");
                row.epic_items = vec!["dash:original".into()];
                a.rt.shop = Some(Storefront {
                    region: a.region,
                    epic_sales: vec![row],
                    ..Default::default()
                });
                a.begin_couch(cx);
                a.couch_tab(Tab::Store, cx);
                a.couch_input(Pad::A, cx);
                let card = a.rt.couch.card.as_ref().unwrap();
                let (i, token, opening) = (card.index, card.page_token, card.opening);
                let old = card.listing.clone().unwrap();
                a.couch_input(Pad::A, cx);
                let sheet = a.rt.couch.sheet.as_ref().unwrap();
                sheet.simulate_paint();
                let sheet_id = sheet.id;

                let rows = &mut a.rt.shop.as_mut().unwrap().epic_sales;
                rows[0].steam = Some(920042);
                match case {
                    "enriched" => a.games[i].steam = 920042,
                    "item" => rows[0].epic_items[0] = "dash:replacement".into(),
                    "slug" => rows[0].slug = "dash-replacement".into(),
                    "uid" => a.games[i].uid.push_str("-other"),
                    "steam" => a.games[i].steam = 920043,
                    "duplicate" => rows.push(rows[0].clone()),
                    _ => {}
                }
                a.rt.shop_revision += 1;
                assert!(old.resolve(a).is_none());
                a.couch_input(Pad::A, cx);
                assert!(a.rt.couch.sheet.is_none() && a.rt.opened.is_empty());
                if !matches!(case, "link" | "enriched") {
                    assert!(a.rt.couch.card.is_none(), "{case}");
                    return;
                }
                let card = a.rt.couch.card.as_ref().unwrap();
                assert_eq!(card.index, i);
                assert_ne!(card.opening, opening);
                assert_ne!(card.page_token, token);
                assert!(matches!(
                    card.store_listing().unwrap().resolve(a),
                    Some(Product::Epic(0))
                ));
                a.couch_sheet_pick(sheet_id, Some(0), cx);
                a.couch_product_press(token, Pad::A, None, cx);
                assert!(a.rt.couch.sheet.is_none() && a.rt.opened.is_empty());
                a.couch_input(Pad::A, cx);
                assert_ne!(a.rt.couch.sheet.as_ref().unwrap().id, sheet_id);
                assert!(a.rt.opened.is_empty());
            });
        }
    }

    #[gpui::test]
    fn epic_page_preserves_the_seller_and_fills_empty_steam_fields(cx: &mut TestAppContext) {
        for mixed in [false, true] {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            app.update(cx, |a, cx| {
                a.motion = false;
                a.region = library::Region::test_market("US");
                a.region.restrict(mixed, true);
                let i = a.index("cyberpunk");
                let steam = a.games[i].steam;
                a.games[i].store = Store::Steam;
                a.games[i].epic_slug = "cyberpunk-2077".into();
                let mut sale = edition("cyberpunk-2077");
                sale.steam = mixed.then_some(steam);
                sale.offer.name = a.games[i].title.clone();
                a.rt.shop = Some(Storefront {
                    region: a.region,
                    complete: true,
                    epic_sales: vec![sale],
                    ..Default::default()
                });
                let shop = a.rt.shop.as_ref().unwrap();
                let listing = Listing::from_shop(
                    shop.epic_sales[0].offer.clone(), Product::Epic(0), shop,
                ).unwrap();
                a.rt.product_data.insert(steam, std::sync::Arc::new(Details {
                    summary: "  ".into(),
                    ..Default::default()
                }));
                let key = a.epic_cache_key(i);
                a.rt.epic_products.insert(key, std::sync::Arc::new(Details {
                    summary: "Обзор Epic".into(),
                    description: "История игры".into(),
                    media: vec![
                        Media {
                            video: true,
                            url: "https://media-cdn.epicgames.com/test.m3u8".into(),
                            ..Default::default()
                        },
                        Media { url: "cyberpunk-shot1".into(), ..Default::default() },
                    ],
                    ..Default::default()
                }));
                a.begin_couch(cx);
                a.open_couch_product(i, Some(Rc::new(listing)), cx);
                let mut card = a.rt.couch.card.take().unwrap();
                assert_eq!(card.seller(a), Store::Epic);
                assert_eq!(card.shots.len(), 2);
                card.load_content(a, (520., 20., 4), cx);
                assert_eq!(card.story, ["Обзор Epic", "История игры"]);
                assert_eq!(card.shots[1].full.0, "cyberpunk-shot1");
                let ticket = card.ticket;
                a.rt.couch.card = Some(card);
                assert!(a.couch_clip(ticket).is_some());

                let primary = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
                primary.summary = "Обзор Steam".into();
                primary.media = vec![Media { url: "arc".into(), ..Default::default() }];
                assert_eq!(a.couch_clip(ticket).is_none(), mixed);
                let mut card = a.rt.couch.card.take().unwrap();
                card.load_content(a, (520., 20., 4), cx);
                assert_eq!(card.story[0], if mixed { "Обзор Steam" } else { "Обзор Epic" });
                assert_eq!(card.story[1], "История игры");
                assert_eq!(card.shots.len(), if mixed { 1 } else { 2 });
                assert_eq!(card.seller(a), Store::Epic);
                card.listing = None;
                assert_eq!(card.seller(a), if mixed { Store::Steam } else { Store::Epic });
                card.home = true;
                assert_eq!(card.seller(a), Store::Steam);
                assert!(a.rt.opened.is_empty() && a.rt.video.couch.is_none());
            });
        }
    }

    #[gpui::test]
    fn epic_reordering_never_opens_another_edition(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.rt.shop = Some(Storefront {
                region: a.region,
                complete: true,
                epic_sales: vec![edition("original"), edition("other")],
                ..Default::default()
            });
            a.begin_couch(cx);
            a.couch_tab(Tab::Store, cx);
            a.rt.shop.as_mut().unwrap().epic_sales.swap(0, 1);
            a.couch_input(Pad::A, cx);
            let i = a.rt.couch.card.as_ref().unwrap().index;
            assert_eq!(a.games[i].epic_slug, "original");
            a.couch_input(Pad::A, cx);
            assert!(a
                .rt
                .couch
                .sheet
                .as_ref()
                .unwrap()
                .choices
                .iter()
                .all(|(icon, _, _)| *icon == "epic"));
            a.rt.shop.as_mut().unwrap().epic_sales.pop();
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none() && a.rt.couch.card.is_none());
            assert!(a.rt.opened.is_empty() && a.history.is_empty());
        });
    }

    #[gpui::test]
    fn hidden_or_changed_game_cannot_keep_a_checkout_open(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.begin_couch(cx);
            let i = a.index("cyberpunk");
            a.open_couch_product(i, None, cx);
            a.couch_input(Pad::A, cx);
            a.rt.prefs.hidden.insert(a.games[i].uid.clone());
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none() && a.rt.couch.card.is_none());
            a.rt.prefs.hidden.clear();
            a.open_couch_product(i, None, cx);
            a.games[i].steam += 1;
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.card.is_none() && a.rt.opened.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn compact_product_supports_keyboard_zoom_and_two_prices(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut view = Launcher::new(handle, Instant::now());
            view.motion = false;
            view.preview_couch_product(cx);
            view
        });
        ui.simulate_resize(size(px(920.), px(600.)));
        ui.simulate_keystrokes("x right");
        assert!(app.read_with(ui, |a, _| a
            .rt
            .couch
            .card
            .as_ref()
            .is_some_and(|c| c.zoom && c.current == 1)));
        ui.simulate_keystrokes("escape enter");
        assert!(app.read_with(ui, |a, _| a
            .rt
            .couch
            .sheet
            .as_ref()
            .is_some_and(|s| s.choices.len() == 2)));
        ui.simulate_keystrokes("escape escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Store
            && a.rt.couch.card.is_none()
            && a.rt.opened.is_empty()));
    }
}
