//! Store products share game IDs and navigation history with the library,
//! but keep media, reviews and regional offers separate from installed copies.
use super::*;
use std::sync::Arc;
use std::time::Duration;
mod history;
pub(crate) use history::StoreHistory;

impl Launcher {
    /// An Epic row id is a position, not a Steam AppID. Only cross stores
    /// through an explicit catalog link, never by similar display names.
    fn offer_steam_id(&self, offer: &library::network::Offer, epic: bool) -> Option<u32> {
        let id = if epic {
            let item = self.rt.shop.as_ref()?.epic_sales.get(offer.id as usize)?;
            if item.offer.name != offer.name {
                return None;
            }
            item.steam?
        } else {
            offer.id
        };
        (!matches!(id, 0 | u32::MAX)).then_some(id)
    }

    pub(crate) fn offer_description<'a>(
        &'a self,
        offer: &'a library::network::Offer,
        epic: bool,
    ) -> Option<&'a str> {
        let readable = |s: &&str| !s.is_empty() && !s.eq_ignore_ascii_case(offer.name.trim());
        let intro = offer.intro.trim();
        if readable(&intro) {
            return Some(intro);
        }
        if epic {
            let item = self.rt.shop.as_ref()?.epic_sales.get(offer.id as usize)?;
            if item.offer.name != offer.name {
                return None;
            }
            let key = Self::epic_details_key(&offer.name, &item.slug);
            if let Some(summary) = self
                .rt
                .epic_products
                .get(&key)
                .map(|details| details.summary.trim())
                .filter(readable)
            {
                return Some(summary);
            }
        }
        let id = self.offer_steam_id(offer, epic)?;
        self.rt
            .product_data
            .get(&id)
            .map(|d| d.summary.trim())
            .filter(readable)
            .or_else(|| {
                self.rt
                    .info
                    .get(&id)
                    .map(|d| d.description.trim())
                    .filter(readable)
            })
            .or_else(|| {
                self.rt
                    .shop_blurbs
                    .as_ref()
                    .filter(|(revision, _)| *revision == self.rt.shop_revision)?
                    .1
                    .get(&id)
                    .map(|s| s.trim())
                    .filter(readable)
            })
    }

    pub(crate) fn fill_shop_blurbs(&mut self, cx: &mut Cx) {
        let revision = self.rt.shop_revision;
        if self.demo
            || cfg!(any(test, feature = "previews"))
            || self.rt.shop_refresh
            || !self.region.includes(Store::Steam)
            || self
                .rt
                .shop_blurbs
                .as_ref()
                .is_some_and(|(key, _)| *key == revision)
        {
            return;
        }
        let Some(index) = self.rt.shop_index.get() else {
            return;
        };
        let ids = index
            .personal_offers()
            .take(6)
            .filter(|(offer, epic)| self.offer_description(offer, *epic).is_none())
            .filter_map(|(offer, epic)| self.offer_steam_id(offer, epic))
            .collect::<Vec<_>>();
        self.rt.shop_blurbs = Some((revision, Default::default()));
        if ids.is_empty() {
            return;
        }
        let region = self.region;
        let profile = self.rt.profile_key;
        let job = cx
            .background_executor()
            .spawn(async move { library::network::short_descriptions(&ids, region.steam()) });
        cx.spawn(async move |weak, cx| {
            let rows = job.await;
            if rows.is_empty() {
                return;
            }
            let _ = weak.update(cx, |app, cx| {
                if app.rt.shop_revision == revision
                    && app.rt.profile_key == profile
                    && app.region == region
                {
                    app.rt.shop_blurbs = Some((revision, rows));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl crate::runtime::Runtime {
    pub(crate) fn current_product_request(&self, key: &str, started: Instant) -> bool {
        self.current_quote(started) && self.product_pending.get(key) == Some(&started)
    }

    fn request_product(&mut self, key: &str, cached: bool) -> Option<Instant> {
        const LIMIT: usize = 64;
        let ttl = Duration::from_secs(if cached { 600 } else { 60 });
        if self
            .product_pending
            .get(key)
            .is_some_and(|t| self.current_quote(*t) && t.elapsed() < ttl)
        {
            return None;
        }
        // Keep the large galleries and their request keys bounded together.
        if self.product_pending.len() >= LIMIT && !self.product_pending.contains_key(key) {
            if let Some(old) = self
                .product_pending
                .iter()
                .min_by_key(|(_, t)| **t)
                .map(|(k, _)| k.clone())
            {
                self.product_pending.remove(&old);
                self.product_loading.remove(&old);
                if let Some(id) = old.strip_prefix("s-").and_then(|v| v.parse::<u32>().ok()) {
                    self.product_data.remove(&id);
                } else if let Some(name) = old.strip_prefix("e-") {
                    self.epic_products.remove(name);
                }
            }
        }
        let started = Instant::now();
        self.product_loading.insert(key.to_owned());
        self.product_pending.insert(key.to_owned(), started);
        Some(started)
    }
}

impl Launcher {
    pub fn on_store_product(&self, i: usize) -> bool {
        let Some(g) = self.games.get(i) else {
            return false;
        };
        if self
            .studio
            .article_turn
            .is_some_and(|f| f.old == P::Game(i))
        {
            return self.rt.article.from_store;
        }
        if self.studio.flight.is_some_and(|f| {
            f.game == i && f.closing && matches!(f.old, P::Shop | P::Wishlist | P::Sale(_))
        }) {
            return true;
        }
        self.page == P::Game(i)
            && (!g.owned
                || self
                    .history
                    .iter()
                    .rev()
                    .take_while(|(p, _, _)| matches!(p, P::Game(_)))
                    .scan(P::Game(i), |last, (p, _, _)| {
                        Some(std::mem::replace(last, *p) == *p)
                    })
                    .any(|same| same)
                || self
                    .history
                    .iter()
                    .rev()
                    .find(|(p, _, _)| !matches!(p, P::Game(_)))
                    .is_some_and(|(p, _, _)| {
                        matches!(p, P::Shop | P::Wishlist | P::Sale(_))
                            || self.from_profile_games(*p)
                    }))
    }
    pub(crate) fn epic_product_slug(&self, i: usize) -> &str {
        let game = &self.games[i];
        let value = if game.epic_slug.is_empty() {
            self.rt
                .matches
                .get(&game.uid)
                .and_then(Option::as_ref)
                .map_or("", |p| p.1.as_str())
        } else {
            &game.epic_slug
        };
        value.trim().trim_end_matches("/home")
    }

    pub(crate) fn edition_key(&self, i: usize, slug: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        (
            &self.games[i].uid,
            self.epic_product_slug(i),
            slug,
            self.rt.profile_key,
            self.region,
        )
            .hash(&mut h);
        h.finish()
    }

    pub(crate) fn epic_edition(
        &self,
        i: usize,
        token: u64,
    ) -> Option<&crate::epic_product::Edition> {
        let current = if self.rt.couch.active {
            self.couch_checkout(i).is_some()
        } else {
            self.page == P::Game(i) && self.on_store_product(i)
        };
        if !current
            || self.games.get(i).is_none_or(|g| self.hidden(g))
            || !self.region.includes(Store::Epic)
        {
            return None;
        }
        self.rt
            .epic_products
            .get(&self.epic_cache_key(i))?
            .epic_facts
            .as_ref()?
            .editions
            .iter()
            .find(|e| {
                !e.current
                    && !e.slug.is_empty()
                    && self.edition_key(i, &e.slug) == token
                    && !self.blocked(0, &e.title)
            })
    }
    fn epic_details_key(title: &str, slug: &str) -> String {
        let slug = slug.trim().trim_end_matches("/home");
        if slug.is_empty() {
            format!("title:{}", title.trim().to_lowercase())
        } else {
            format!("slug:{}", slug.to_ascii_lowercase())
        }
    }
    pub(crate) fn epic_cache_key(&self, i: usize) -> String {
        Self::epic_details_key(&self.games[i].title, self.epic_product_slug(i))
    }

    pub(crate) fn epic_product_quote(
        &self,
        title: &str,
        slug: &str,
    ) -> Option<&product_data::Details> {
        self.rt
            .epic_products
            .get(&Self::epic_details_key(title, slug))
            .map(Arc::as_ref)
            .filter(|data| {
                // A media preview has no price decision. Keep the independently
                // verified catalog quote until the final response replaces it.
                !data.epic_preview
                    && (data.epic_quote_rejected
                        || data.epic_price.is_some()
                        || self.epic_session_price(data).is_some())
            })
    }

    // An existing Steam library entry can retain a localized title after
    // opening the linked Epic offer. Use only its unambiguous edition.
    pub(crate) fn linked_epic_price(&self, game: &Game, slug: &str) -> Option<&str> {
        let page = self.rt.shop.as_ref()?;
        if page.region != self.region
            || !self.region.includes(Store::Epic)
            || matches!(game.steam, 0 | u32::MAX)
            || slug.is_empty()
            || page
                .epic_prices
                .contains_key(&model::normalize(&game.title))
        {
            return None;
        }
        let mut matches = page.epic_sales.iter().filter(|row| {
            row.steam == Some(game.steam)
                && row
                    .slug
                    .trim_end_matches("/home")
                    .eq_ignore_ascii_case(slug)
                && (game.epic_items.is_empty() || row.epic_items == game.epic_items)
        });
        let row = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let quote = page.epic_prices.get(&model::normalize(&row.offer.name))?;
        if quote.slug.is_empty() {
            return None;
        }
        quote.current(&row.offer.name, slug, library::now())
    }

    pub fn product_details(&self, i: usize) -> Option<&product_data::Details> {
        self.games.get(i)?;
        let (steam, epic) = self.stores(i);
        if steam > 0 {
            if let Some(data) = self.rt.product_data.get(&steam) {
                return Some(data);
            }
        }
        if !epic {
            return None;
        }
        self.rt
            .epic_products
            .get(&self.epic_cache_key(i))
            .map(AsRef::as_ref)
    }
    pub fn refresh_online(&mut self, cx: &mut Cx) {
        let P::Game(i) = self.page else {
            return;
        };
        if self.demo || cfg!(test) || !self.on_store_product(i) {
            return;
        }
        let (steam, _) = self.stores(i);
        if steam == 0
            || !self.rt.product_data.contains_key(&steam)
            || self.rt.product_loading.contains(&format!("s-{steam}"))
            || self
                .rt
                .product_live
                .is_some_and(|(id, at)| id == steam && at.elapsed() < Duration::from_secs(60))
        {
            return;
        }
        self.rt.product_live = Some((steam, Instant::now()));
        let job = cx
            .background_executor()
            .spawn(async move { product_data::current_players(steam) });
        cx.spawn(async move |weak, cx| {
            let Some(online) = job.await else {
                return;
            };
            let _ = weak.update(cx, |app, cx| {
                if let Some(data) = app.rt.product_data.get_mut(&steam) {
                    Arc::make_mut(data).players = Some(online);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub fn refresh_product(&mut self, cx: &mut Cx) {
        let P::Game(i) = self.page else { return };
        if self.on_store_product(i) {
            self.load_product_details(i, cx);
            let steam = self.stores(i).0;
            if steam != 0 && !self.demo && !cfg!(test) {
                self.refresh_product_friends(steam, cx);
            }
        }
    }

    fn show_steam_preview(&mut self, steam: u32, preview: product_data::Details) -> bool {
        // A provisional response must not hide a completed Epic page. In
        // particular the final Steam response still needs the active gallery
        // to preserve a selected screenshot or playing trailer.
        if self.rt.product_data.contains_key(&steam)
            || matches!(self.page, P::Game(i) if self.product_details(i).is_some()
                && self.stores(i).0 == steam)
        {
            return false;
        }
        self.rt.product_data.insert(steam, Arc::new(preview));
        true
    }

    fn show_epic_preview(&mut self, name: &str, mut preview: product_data::Details) -> bool {
        // A fast CMS response can populate the gallery while the much larger
        // regional layout is still in flight. Never accept prices from a preview.
        if self.rt.epic_products.contains_key(name) {
            return false;
        }
        preview.epic_preview = true;
        preview.epic_quote_rejected = true;
        preview.epic_price = None;
        preview.epic_expires = None;
        self.rt
            .epic_products
            .insert(name.to_owned(), Arc::new(preview));
        true
    }

    pub(crate) fn load_product_details(&mut self, i: usize, cx: &mut Cx) {
        if self.demo || cfg!(test) || i >= self.games.len() {
            return;
        }
        let (steam, epic) = self.stores(i);
        let game = &self.games[i];
        let region = self.region;
        let profile = self.rt.profile_key;
        let name = self.epic_cache_key(i);
        let title = game.title.clone();
        let slug = self.epic_product_slug(i).to_owned();
        for source in [Store::Steam, Store::Epic] {
            let (key, cached) = match source {
                Store::Steam if steam != 0 => (
                    format!("s-{steam}"),
                    self.rt.product_data.contains_key(&steam),
                ),
                Store::Epic if epic => (
                    format!("e-{name}"),
                    self.rt
                        .epic_products
                        .get(&name)
                        .is_some_and(|d| !d.epic_preview),
                ),
                _ => continue,
            };
            let Some(started) = self.rt.request_product(&key, cached) else {
                if source == Store::Epic && cached {
                    self.load_edition_prices(&name, cx);
                }
                continue;
            };
            let title = title.clone();
            let slug = slug.clone();
            let name = name.clone();
            let (send, first) = tokio::sync::oneshot::channel();
            let send = (!cached).then_some(send);
            let job = cx.background_executor().spawn(async move {
                // This worker owns the one-shot sender. A panic drops it and
                // unblocks the receiver without retaining a partial request.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    if source == Store::Steam {
                        product_data::fetch_page(steam, region, send)
                    } else {
                        epic_product::fetch_page(&slug, &title, region, send)
                    }
                }))
                .unwrap_or(None)
                .map(Arc::new)
            });
            cx.spawn(async move |weak, cx| {
                if let Ok(preview) = first.await {
                    let _ = weak.update(cx, |app, cx| {
                        if app.region == region
                            && app.rt.profile_key == profile
                            && app.rt.current_product_request(&key, started)
                            && match source {
                                Store::Steam=>app.show_steam_preview(steam, preview),
                                Store::Epic=>app.show_epic_preview(&name,preview),
                                Store::Local=>false,
                            }
                        {
                            cx.notify();
                        }
                    });
                }
                let details = job.await;
                let _ = weak.update(cx, |app, cx| {
                    if app.region != region
                        || app.rt.profile_key != profile
                        || !app.rt.current_product_request(&key, started)
                    {
                        return;
                    }
                    app.rt.product_loading.remove(&key);
                    if let Some(data) = details {
                        app.save_product_details(source, steam, name.clone(), data);
                        if source == Store::Epic {
                            app.load_edition_prices(&name, cx);
                        }
                        if source == Store::Steam {
                            app.product_statistics(steam, started, cx);
                            if matches!(app.page,P::Game(n) if app.on_store_product(n) && app.stores(n).0==steam) {
                                app.enrich_product(steam, started, cx);
                            }
                        }
                    } else {
                        if source == Store::Steam && !cached {
                            app.rt.product_data.remove(&steam);
                        }
                        crate::native::log(if source == Store::Steam {
                            "Steam не вернул страницу магазина"
                        } else {
                            "Не удалось загрузить страницу Epic Games"
                        });
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
    pub(crate) fn product_loading(&self, i: usize) -> bool {
        let (steam, epic) = self.stores(i);
        self.product_details(i).is_none()
            && ((steam > 0 && self.rt.product_loading.contains(&format!("s-{steam}")))
                || (epic
                    && self
                        .rt
                        .product_loading
                        .contains(&format!("e-{}", self.epic_cache_key(i)))))
    }

    fn product_statistics(&mut self, steam: u32, started: Instant, cx: &mut Cx) {
        let Some(data) = self.rt.product_data.get(&steam) else {
            return;
        };
        let ids = data.tag_ids.clone();
        let region = self.region;
        let profile = self.rt.profile_key;
        let key = format!("s-{steam}");
        if matches!(self.page,P::Game(i) if self.on_store_product(i) && self.stores(i).0==steam) {
            // Avoid a second concurrent player-count request from refresh_online.
            self.rt.product_live = Some((steam, Instant::now()));
        }
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(|| product_data::Statistics::fetch(steam, &ids)).ok()
        });
        cx.spawn(async move |weak, cx| {
            let Some(stats) = job.await else { return };
            let _ = weak.update(cx, |app, cx| {
                if app.region != region
                    || app.rt.profile_key != profile
                    || !app.rt.current_product_request(&key, started)
                {
                    return;
                }
                if let Some(data) = app.rt.product_data.get_mut(&steam) {
                    stats.apply(Arc::make_mut(data));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn enrich_product(&mut self, steam: u32, started: Instant, cx: &mut Cx) {
        let Some(data) = self.rt.product_data.get(&steam) else {
            return;
        };
        let related = data.related.clone();
        let region = self.region;
        let profile = self.rt.profile_key;
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(|| {
                product_data::related::enrich(steam, region.steam(), &related)
            })
            .ok()
        });
        cx.spawn(async move |weak, cx| {
            let Some(related) = job.await else { return };
            let _ = weak.update(cx, |app, cx| {
                if app.region != region
                    || app.rt.profile_key != profile
                    || !app
                        .rt
                        .current_product_request(&format!("s-{steam}"), started)
                {
                    return;
                }
                if let Some(data) = app.rt.product_data.get_mut(&steam) {
                    Arc::make_mut(data).related = related;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_product_details(
        &mut self,
        source: Store,
        steam: u32,
        name: String,
        mut data: Arc<product_data::Details>,
    ) {
        if let P::Game(i) = self.page {
            if self.games.get(i).is_some() {
                let current = if source == Store::Steam {
                    self.stores(i).0 == steam
                } else {
                    self.epic_cache_key(i) == name
                        && self.stores(i).1
                        && self
                            .rt
                            .product_data
                            .get(&self.stores(i).0)
                            .is_none_or(|d| d.media.is_empty())
                };
                if current && source == Store::Steam {
                    self.rt.product_live = data.players.map(|_| (steam, Instant::now()));
                }
                // A price refresh should not change an open screenshot or interrupt a trailer.
                if current
                    && (self.rt.video.matches(i, self.studio.media_index)
                        || self.studio.media_zoom
                        || self.studio.media_index != 0
                        || data.media.is_empty())
                {
                    let old = self.desktop_product_media(i);
                    if !old.is_empty() {
                        Arc::make_mut(&mut data).media = old.to_vec();
                    }
                }
            }
        }
        if source == Store::Steam {
            if let Some(old) = self.rt.product_data.get(&steam) {
                // A regional price refresh should not blank the review panel
                // while optional endpoints are still responding.
                let page = Arc::make_mut(&mut data);
                if page.reviews.is_none() {
                    page.reviews.clone_from(&old.reviews);
                    page.steamdb_rating = old.steamdb_rating;
                }
                if page.local_reviews.is_none() && page.preview_comments.is_empty() {
                    page.local_reviews.clone_from(&old.local_reviews);
                    page.preview_comments.clone_from(&old.preview_comments);
                }
                if page.recent.is_none() {
                    page.recent.clone_from(&old.recent);
                }
                if page.tags.is_empty() && page.tag_ids == old.tag_ids {
                    page.tags.clone_from(&old.tags);
                }
                page.players = page.players.or(old.players);
            }
            Arc::make_mut(&mut data).merge_steam_quote(
                self.rt.product_data.get(&steam).map(Arc::as_ref),
                library::now(),
            );
            if crate::product::paid_label(&data.price) {
                self.rt
                    .prices
                    .insert((steam, self.region), Some(data.price.clone()));
            } else if data.has_steam_quote() {
                self.rt.prices.remove(&(steam, self.region));
            }
            self.rt.product_data.insert(steam, data);
        } else {
            if data.epic_price.is_none() && !data.epic_quote_rejected {
                if let Some(old) = self
                    .rt
                    .epic_products
                    .get(&name)
                    .filter(|old| !old.epic_preview)
                    .filter(|old| match (&old.epic_facts, &data.epic_facts) {
                        (Some(a), Some(b)) => a.prices.same_offer(&b.prices),
                        (None, None) => true,
                        _ => false,
                    })
                {
                    let next = Arc::make_mut(&mut data);
                    next.epic_price.clone_from(&old.epic_price);
                    next.epic_expires = old.epic_expires;
                    next.epic_quote_rejected = old.epic_quote_rejected;
                    next.historical_low.clone_from(&old.historical_low);
                    next.discounts.clone_from(&old.discounts);
                }
            }
            self.rt.epic_products.insert(name, data);
        }
    }

    pub fn select_media(&mut self, n: usize, play: bool, cx: &mut Cx) {
        let P::Game(i) = self.page else { return };
        let Some(m) = self.desktop_product_media(i).get(n) else {
            return;
        };
        let play = play && m.video;
        let urls = video::movie_sources(m).to_vec();
        let large = self.studio.media_zoom || self.rt.video.fullscreen;
        self.control_video(video::Control::Stop, cx);
        self.studio.media_zoom = large && !play;
        self.studio.media_prev = self.studio.media_index;
        self.studio.media_index = n;
        self.studio.media_fade = if self.motion && self.studio.media_prev != n {
            0.
        } else {
            1.
        };
        if play {
            self.play_trailer(i, n, urls, cx);
            self.rt.video.fullscreen = large;
        }
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub fn preview_product(&mut self) {
        use product_data::{Details, Media, Review};
        let i = self.index("cyberpunk");
        let id = self.games[i].steam;
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.ends_with("store-check"))
        {
            self.goto(P::Shop);
            let id = std::env::var("DASH_PREVIEW_STEAM")
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                // The default public fixture should work in markets that
                // do not list Cyberpunk. Explicit IDs never change markets.
                .unwrap_or(730);
            if let Some(mut details) = product_data::fetch(id, self.region) {
                details.related =
                    product_data::related::enrich(id, self.region.steam(), &details.related);
                self.rt
                    .news
                    .insert(id, library::network::game_news(id, self.region.steam()));
                self.rt.results.rows = vec![library::search::Match {
                    title: details.title.clone(),
                    steam: Some((id, details.price.clone())),
                    ..Default::default()
                }];
                self.rt.product_data.insert(id, Arc::new(details));
                self.open_product(Product::Search(0));
                if let Some(offset) = std::env::var("DASH_PREVIEW_SCROLL")
                    .ok()
                    .and_then(|v| v.parse::<u32>().ok())
                {
                    self.scroll = offset as f32;
                    self.target = self.scroll;
                }
            } else {
                panic!("Steam product {id} unavailable for the requested preview");
            }
            return;
        }
        let media = [
            "cyberpunk",
            "cyberpunk-shot0",
            "cyberpunk-shot1",
            "cyberpunk-shot2",
        ]
        .into_iter()
        .enumerate()
        .map(|(n, key)| Media {
            title: format!("Обзор игры {}", n + 1),
            thumbnail: key.into(),
            url: key.into(),
            video: n == 0,
            ..Default::default()
        })
        .collect();
        let data=Details{title:self.games[i].title.clone(),header:"cyberpunk".into(),summary:"Исследуйте ночной город в роли наёмника Ви и выберите свой путь в мире будущего.".into(),
        description:"Вас ждёт Найт-Сити, мегаполис, где власть, роскошь и модификации тела ценятся выше всего.".into(),
        release:"10 декабря 2020 г.".into(),developer:"CD PROJEKT RED".into(),publisher:"CD PROJEKT RED".into(),
        reviews:Some(Review{label:"Очень положительные".into(),positive:90000,total:100000,rating:90.}),recent:Some(Review{label:"Очень положительные".into(),positive:920,total:1000,rating:92.}),
        price:"599 ₴".into(),tags:vec!["Ролевые игры".into(),"Открытый мир".into(),"Будущее".into()],players:Some(45000),steamdb_rating:Some(89.32),media,..Default::default()};
        let mut data = data;
        let mut include_steam = true;
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.ends_with("price-trends"))
        {
            let mut epic = Details {
                epic_price: Some("19,99 $".into()),
                ..Default::default()
            };
            for (store, item, quotes) in [
                (
                    Store::Steam,
                    &mut data,
                    [
                        (1199, "1 199 ₴", 0),
                        (719, "719 ₴", 40),
                        (1199, "1 199 ₴", 0),
                        (599, "599 ₴", 50),
                    ],
                ),
                (
                    Store::Epic,
                    &mut epic,
                    [
                        (3999, "39,99 $", 0),
                        (1599, "15,99 $", 60),
                        (3999, "39,99 $", 0),
                        (1999, "19,99 $", 50),
                    ],
                ),
            ] {
                let rows = quotes
                    .into_iter()
                    .enumerate()
                    .map(|(n, (price, label, sale))| product_data::Quote {
                        time: 1_791_633_600
                            + n as u64 * 1_814_400
                            + if store == Store::Epic { 86_400 } else { 0 },
                        price,
                        label: label.into(),
                        sale,
                    })
                    .collect::<Vec<_>>();
                item.summarize_prices(&rows);
            }
            self.rt
                .epic_products
                .insert(self.epic_cache_key(i), Arc::new(epic));
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.ends_with("epic-editions") || s.ends_with("epic-addons"))
        {
            use crate::epic_product::{Edition, Facts};
            self.games[i].epic_slug = "cyberpunk-2077".into();
            let mut epic = Details {
                epic_price: Some("19,99 $".into()),
                epic_facts: Some(Facts {
                    platforms: vec!["Windows".into(), "macOS".into()],
                    age: Some("PEGI 18".into()),
                    account: Some("Epic Games".into()),
                    prices: Facts::sample_prices(self.region),
                    addons: if self
                        .snapshot
                        .as_deref()
                        .is_some_and(|s| s.ends_with("epic-addons"))
                    {
                        vec![crate::epic_product::Addon{
                            expires:None,
                            namespace:"example".into(), id:"phantom".into(),
                            slug:"cyberpunk-2077--phantom-liberty".into(),
                            title:"Cyberpunk 2077: Призрачная свобода".into(),
                            description:"Отправляйтесь в Пёсий город вместе с агентом Соломоном Ридом. Вас ждут новая сюжетная линия, оружие и способности.".into(),
                            image:Some("cyberpunk-shot1".into()),season:false,items:vec![],
                        }]
                    } else {
                        Vec::new()
                    },
                    editions: vec![
                        Edition {
                            id: "base".into(),
                            title: "Cyberpunk 2077".into(),
                            description: "Основная игра".into(),
                            slug: "cyberpunk-2077".into(),
                            current: true,
                        },
                        Edition {
                            id: "ultimate".into(),
                            title: "Cyberpunk 2077: Ultimate Edition".into(),
                            description: "Основная игра и дополнение «Призрачная свобода»".into(),
                            slug: "cyberpunk-2077--ultimate".into(),
                            current: false,
                        },
                    ],
                }),
                ..Default::default()
            };
            let mode = std::env::var("DASH_PREVIEW_STORE_EDGE").unwrap_or_default();
            if matches!(mode.as_str(), "epic-only" | "epic-mixed") {
                include_steam = mode == "epic-mixed";
                if !include_steam {
                    self.games[i].store = Store::Epic;
                    self.games[i].steam = 0;
                    self.rt.matches.remove(&self.games[i].uid);
                }
                epic.title = data.title.clone();
                epic.summary = std::mem::take(&mut data.summary);
                epic.description = epic.summary.clone();
                epic.header = std::mem::take(&mut data.header);
                epic.media = std::mem::take(&mut data.media);
                epic.genres = vec!["Ролевые игры".into()];
                epic.tags = std::mem::take(&mut data.tags);
                epic.developer = std::mem::take(&mut data.developer);
                epic.publisher = std::mem::take(&mut data.publisher);
                epic.release = std::mem::take(&mut data.release);
                epic.languages = vec!["Русский".into(), "Английский".into(), "Польский".into()];
                epic.minimum =
                    "ОС: Windows 10\nОперативная память: 12 ГБ\nМесто на диске: 70 ГБ".into();
                epic.recommended =
                    "ОС: Windows 10\nОперативная память: 16 ГБ\nМесто на диске: 70 ГБ, SSD".into();
            }
            self.rt
                .epic_products
                .insert(self.epic_cache_key(i), Arc::new(epic));
        }
        if include_steam {
            self.rt.product_data.insert(id, Arc::new(data));
            if self.snapshot.as_ref().is_some_and(|s| s.ends_with("epic-editions")) {
                self.sample_controller_offers(i);
            }
            self.rt
                .prices
                .insert((id, self.region), Some("599 ₴".into()));
        }
        self.goto(P::Shop);
        self.goto(P::Game(i));
    }
}

#[cfg(test)]
mod cache_tests {
    use super::{Arc, Duration, Instant};
    use crate::{library, product_data, Launcher, Store, P};
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn recommendation_text_is_bound_to_the_listing_and_current_catalog(cx: &mut TestAppContext) {
        use gpui::prelude::*;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let mut offer = library::network::Offer {
                id: 12,
                name: "Orbit".into(),
                intro: "  ORBIT ".into(),
                epic: true,
                tags: vec![],
                poster: None,
                cover: "",
                cost: String::new(),
                sale: 0,
            };
            a.rt.shop_revision = 7;
            a.rt.shop_blurbs = Some((7, [(12, "A story from Steam".into())].into()));
            assert_eq!(
                a.offer_description(&offer, false),
                Some("A story from Steam")
            );
            assert_eq!(a.offer_description(&offer, true), None);
            a.rt.shop_revision += 1;
            assert_eq!(a.offer_description(&offer, false), None);
            offer.intro = "  Local description ".into();
            assert_eq!(a.offer_description(&offer, true), Some("Local description"));
            a.rt.info.insert(
                12,
                library::network::GameInfo {
                    description: "From game page".into(),
                    ..Default::default()
                },
            );
            offer.intro.clear();
            assert_eq!(a.offer_description(&offer, false), Some("From game page"));
        });
    }

    #[test]
    #[ignore = "Read-only public Steam and Epic product timing, no credentials"]
    fn public_product_first_content() {
        let region = library::Region::test_market("us");
        for pass in 1..=2 {
            std::thread::scope(|scope| {
                let mut tasks = Vec::new();
                for shop in [Store::Epic, Store::Steam] {
                    tasks.push(scope.spawn(move || {
                        let clock = Instant::now();
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        let fetch = std::thread::spawn(move || {
                            if shop == Store::Epic {
                                crate::epic_product::fetch_page(
                                    "cyberpunk-2077",
                                    "Cyberpunk 2077",
                                    region,
                                    Some(tx),
                                )
                            } else {
                                product_data::fetch_page(1091500, region, Some(tx))
                            }
                        });
                        let preview = rx.blocking_recv().ok();
                        let first = clock.elapsed();
                        if let Some(data) = &preview {
                            assert!(!data.media.is_empty() || !data.summary.trim().is_empty());
                            if shop == Store::Epic {
                                assert!(data.epic_price.is_none() && data.epic_quote_rejected);
                            }
                        }
                        let d = fetch.join().unwrap().expect("public store product");
                        let total = clock.elapsed();
                        assert!(!d.media.is_empty() && !d.title.trim().is_empty());
                        eprintln!(
                            "pass={pass} shop={shop:?} first_ms={} total_ms={} media={} partial={}",
                            if preview.is_some() { first } else { total }.as_millis(),
                            total.as_millis(),
                            d.media.len(),
                            preview.is_some()
                        );
                    }));
                }
                for job in tasks {
                    job.join().unwrap();
                }
            });
        }
    }

    #[gpui::test]
    fn partial_metadata_cannot_perpetuate_a_steam_giveaway(cx: &mut TestAppContext) {
        use crate::{free_license::Offer, studio::Cmd};
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::for_store(Store::Steam);
            let i = a.index("cs2");
            let id = a.games[i].steam;
            let now = library::now();
            let live = Offer::Giveaway {
                package: 50,
                ends: now + 3600,
            };
            let expired = Offer::Giveaway {
                package: 50,
                ends: now,
            };
            let free = |offer| product_data::Details {
                price: "Бесплатно".into(),
                steam_free: Some(offer),
                ..Default::default()
            };
            let save = |a: &mut Launcher, data| {
                a.save_product_details(Store::Steam, id, String::new(), Arc::new(data));
            };
            let claim = |a: &Launcher| matches!(a.steam_offer_cmd(i, id), Cmd::FreeLicense(_));
            let cost = |a: &Launcher| a.product_prices(i).remove(0).1;
            a.rt.shop = Some(library::network::Storefront {
                region: a.region,
                gift_terms: [(id, live)].into(),
                ..Default::default()
            });
            assert!(claim(a));
            save(a, free(live));
            save(a, product_data::Details::default());
            assert_eq!(a.rt.product_data[&id].steam_free, Some(live));
            assert!(claim(a) && cost(a) == "Бесплатно");
            assert!(!a.rt.prices.contains_key(&(id, a.region)));

            // Metadata can arrive after the deadline and an older catalog can
            // still advertise an offer with a different end time.
            a.rt.product_data.insert(id, Arc::new(free(expired)));
            a.rt.prices.insert((id, a.region), Some("Бесплатно".into()));
            save(a, product_data::Details::default());
            assert_eq!(cost(a), "Уточнить цену");
            assert!(!claim(a) && a.rt.product_data[&id].steam_quote_rejected);
            assert!(!a.rt.prices.contains_key(&(id, a.region)));
            save(a, free(Offer::FreeGame));
            assert!(claim(a));
            save(
                a,
                product_data::Details {
                    price: "490 ₴".into(),
                    ..Default::default()
                },
            );
            save(a, product_data::Details::default());
            assert_eq!(cost(a), "490 ₴");
            assert!(!claim(a));
            assert_eq!(a.steam_price(id, Some("Бесплатно")), "490 ₴");
            assert_eq!(
                a.rt.rates
                    .compare(
                        &[("Steam", cost(a)), ("Epic Games", "Бесплатно".into())],
                        a.region
                    )
                    .0,
                Some(1)
            );
            a.rt.product_data.clear();
            a.rt.shop.take();
            for label in [
                "Бесплатно",
                "-100% · Бесплатно",
                "Free",
                "0,00 ₴",
                "-100% · 8 USD",
            ] {
                a.rt.prices.insert((id, a.region), Some(label.into()));
                assert_eq!(a.steam_price(id, Some(label)), "Уточнить цену");
                assert!(!claim(a));
            }
        });
    }

    #[test]
    fn delayed_product_cannot_replace_the_latest_request() {
        let mut rt = crate::runtime::Runtime::default();
        let first = Instant::now() - Duration::from_secs(605);
        rt.product_pending.insert("s-73".into(), first);
        assert!(rt.current_product_request("s-73", first));
        let latest = rt.request_product("s-73", true).unwrap();
        assert!(!rt.current_product_request("s-73", first));
        assert!(!rt.current_product_request("s-74", latest));
        assert!(rt.current_product_request("s-73", latest));
    }

    #[gpui::test]
    fn localized_steam_entry_keeps_the_exact_epic_price_during_preview(cx: &mut TestAppContext) {
        use crate::library::network::{EpicPrice, EpicSale, Offer, Storefront};
        use crate::studio::Product;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games.clear();
            a.region = library::Region::test_market("us");
            let steam = Offer {
                id: 42,
                name: "Орбита".into(),
                intro: String::new(),
                epic: true,
                tags: vec![],
                poster: None,
                cover: "",
                cost: "Уточнить".into(),
                sale: 0,
            };
            let epic = EpicSale {
                offer: Offer {
                    id: 0,
                    name: "Orbit".into(),
                    cost: "9 USD".into(),
                    ..steam.clone()
                },
                steam: Some(42),
                slug: "orbit/home".into(),
                epic_items: vec!["studio:base".into()],
                rank: 0,
                score: 0,
            };
            let price = EpicPrice {
                title: epic.offer.name.clone(),
                slug: "orbit".into(),
                label: epic.offer.cost.clone(),
                ends: None,
            };
            a.rt.shop = Some(Storefront {
                region: a.region,
                best: vec![steam],
                epic_sales: vec![epic.clone()],
                epic_prices: [("orbit".into(), price)].into(),
                ..Default::default()
            });
            let i = a.resolve_product(Product::Steam(42)).unwrap();
            assert_eq!(a.resolve_product(Product::Epic(0)), Some(i));
            assert_eq!(a.games[i].title, "Орбита");
            assert_eq!(a.epic_product_slug(i), "orbit");
            assert_eq!(
                a.product_prices(i),
                [
                    ("Steam", "Уточнить цену".to_owned()),
                    ("Epic Games", "9 USD".to_owned())
                ]
            );
            let key = a.epic_cache_key(i);
            assert!(a.show_epic_preview(&key, product_data::Details::default()));
            assert_eq!(a.shop_epic_price("Orbit", "orbit"), Some("9 USD"));
            assert_eq!(a.game_epic_price(i), Some("9 USD"));
            a.rt.prices.insert((42, a.region), Some("12 USD".into()));
            a.games[i].epic_slug = "orbit--gold".into();
            assert_eq!(a.game_epic_price(i), None);
            a.games[i].epic_slug = "orbit".into();
            a.games[i].epic_items = vec!["studio:other".into()];
            assert_eq!(a.game_epic_price(i), None);
            a.games[i].epic_items.clone_from(&epic.epic_items);
            a.rt.shop.as_mut().unwrap().epic_sales.push(epic);
            assert_eq!(a.game_epic_price(i), None);
            let page = a.rt.shop.as_mut().unwrap();
            page.epic_sales.pop();
            page.epic_prices.get_mut("orbit").unwrap().ends = Some(1);
            assert_eq!(a.game_epic_price(i), None);
            let page = a.rt.shop.as_mut().unwrap();
            page.epic_prices.get_mut("orbit").unwrap().ends = None;
            a.region = library::Region::test_market("ca");
            assert_eq!(a.game_epic_price(i), None);
            a.region = library::Region::test_market("us");
            assert_eq!(a.game_epic_price(i), Some("9 USD"));
            a.save_product_details(
                Store::Epic,
                0,
                key,
                Arc::new(product_data::Details {
                    epic_quote_rejected: true,
                    ..Default::default()
                }),
            );
            assert_eq!(
                a.product_prices(i),
                [
                    ("Steam", "12 USD".to_owned()),
                    ("Epic Games", "Уточнить цену".to_owned())
                ]
            );
        });
    }

    #[gpui::test]
    fn epic_media_is_visible_before_quotes_without_poisoning_final_prices(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            a.games[i].epic_slug = "example-edition".into();
            let name = a.epic_cache_key(i);
            a.page = P::Game(i);
            a.rt.product_data.remove(&a.games[i].steam);
            let preview = || product_data::Details {
                media: vec![product_data::Media {
                    url: "first-frame".into(),
                    ..Default::default()
                }],
                epic_price: Some("1 USD".into()),
                ..Default::default()
            };
            assert!(a.show_epic_preview(&name, preview()));
            let d = a.product_details(i).unwrap();
            assert!(d.epic_preview && d.epic_quote_rejected && d.epic_price.is_none());
            assert_eq!(d.media[0].url, "first-frame");
            assert!(a.game_epic_price(i).is_none());
            a.save_product_details(
                Store::Epic,
                0,
                name.clone(),
                Arc::new(product_data::Details::default()),
            );
            let d = a.product_details(i).unwrap();
            assert!(!d.epic_preview && !d.epic_quote_rejected);
            assert_eq!(d.media[0].url, "first-frame");
            a.save_product_details(
                Store::Epic,
                0,
                name.clone(),
                Arc::new(product_data::Details {
                    epic_price: Some("39 USD".into()),
                    ..Default::default()
                }),
            );
            assert!(!a.show_epic_preview(&name, preview()));
            assert_eq!(a.game_epic_price(i), Some("39 USD"));
        });
    }

    #[gpui::test]
    fn late_epic_gallery_survives_refresh_on_a_steam_page_without_media(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = crate::runtime::Runtime::preview();
            a.region = library::Region::test_market("us");
            let i = a.index("cyberpunk");
            let steam = a.games[i].steam;
            a.games[i].epic_slug = "cyberpunk-2077".into();
            a.page = P::Game(i);
            let key = a.epic_cache_key(i);
            a.rt.product_data
                .insert(steam, Arc::new(product_data::Details::default()));
            let gallery = |urls: &[&str]| {
                Arc::new(product_data::Details {
                    media: urls
                        .iter()
                        .map(|&url| product_data::Media {
                            url: url.into(),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                })
            };
            a.save_product_details(
                Store::Epic,
                steam,
                key.clone(),
                gallery(&["first", "chosen"]),
            );
            a.select_media(1, false, cx);
            assert_eq!(a.studio.media_index, 1);
            a.studio.media_zoom = true;
            a.save_product_details(Store::Epic, steam, key, gallery(&["replacement"]));
            assert_eq!(a.desktop_product_media(i)[1].url, "chosen");
            assert!(a.studio.media_zoom);
            assert!(a.rt.product_data[&steam].media.is_empty());
        });
    }

    #[gpui::test]
    fn late_steam_preview_keeps_the_open_epic_gallery_until_the_final_quote(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let i = a.index("cyberpunk");
            let steam = a.games[i].steam;
            a.games[i].epic_slug = "shared-game".into();
            a.page = P::Game(i);
            let name = a.epic_cache_key(i);
            let media = |url: &str| product_data::Media {
                url: url.into(),
                ..Default::default()
            };
            a.save_product_details(
                Store::Epic,
                steam,
                name.clone(),
                Arc::new(product_data::Details {
                    media: vec![media("front"), media("chosen")],
                    epic_price: Some("18 USD".into()),
                    ..Default::default()
                }),
            );
            a.studio.media_index = 1;
            a.studio.media_zoom = true;
            let preview = || product_data::Details {
                media: vec![media("temporary")],
                ..Default::default()
            };
            assert!(!a.show_steam_preview(steam, preview()));
            assert_eq!(a.product_details(i).unwrap().media[1].url, "chosen");
            assert!(a.show_steam_preview(steam + 1, preview()));
            a.save_product_details(
                Store::Steam,
                steam,
                name,
                Arc::new(product_data::Details {
                    price: "14 USD".into(),
                    media: vec![media("replacement")],
                    ..Default::default()
                }),
            );
            assert!(!a.show_steam_preview(steam, preview()));
            assert_eq!(a.steam_price(steam, None), "14 USD");
            assert_eq!(a.game_epic_price(i), Some("18 USD"));
            assert!(a.studio.media_zoom && a.studio.media_index == 1);
            assert_eq!(a.product_details(i).unwrap().media[1].url, "chosen");
        });
    }

    #[gpui::test]
    fn edition_click_binds_to_one_page_and_region_even_with_the_same_title(
        cx: &mut TestAppContext,
    ) {
        use crate::epic_product::{Edition, Facts};
        use crate::studio::Product;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = true;
            a.region = library::Region::for_store(Store::Epic);
            a.games = library::catalog();
            a.games.truncate(1);
            a.games[0].title = "Orbit".into();
            a.games[0].epic_slug = "orbit".into();
            a.games[0].steam = 42;
            a.games[0].owned = false;
            a.page = P::Game(0);
            let name = a.epic_cache_key(0);
            a.rt.epic_products.insert(
                name,
                Arc::new(product_data::Details {
                    epic_price: Some("9 USD".into()),
                    epic_facts: Some(Facts {
                        editions: vec![
                            Edition {
                                title: "Orbit".into(),
                                slug: "orbit".into(),
                                current: true,
                                ..Default::default()
                            },
                            Edition {
                                title: "Orbit".into(),
                                slug: "orbit--special".into(),
                                ..Default::default()
                            },
                        ],
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            );
            let id = a.edition_key(0, "orbit--special");
            let action = Product::Edition(0, id);
            let idx = a.resolve_product(action).unwrap();
            assert_ne!(idx, 0);
            assert_eq!(a.epic_product_slug(idx), "orbit--special");
            assert_eq!(a.stores(idx), (0, true));
            assert_eq!(a.game_epic_price(idx), None);
            assert_eq!(a.game_epic_price(0), Some("9 USD"));
            assert_eq!(a.epic_product_slug(0), "orbit");
            a.history.push((P::Shop, 0., None));
            a.games[idx].owned = true;
            a.goto(P::Game(idx));
            assert!(a.on_store_product(idx));
            assert!(a.resolve_product(action).is_none());
            a.page = P::Game(0);
            a.region = library::Region::for_store(Store::Steam);
            assert!(a.resolve_product(action).is_none());
        });
    }

    #[gpui::test]
    fn edition_change_cannot_reuse_epic_gallery_price_history_or_request(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::for_store(Store::Epic);
            a.games = library::catalog();
            a.games[0].store = Store::Epic;
            a.games[0].title = "Orbit".into();
            a.games[0].epic_slug = "orbit".into();
            let first = a.epic_cache_key(0);
            assert!(a.rt.request_product(&format!("e-{first}"), false).is_some());
            a.save_product_details(
                Store::Epic,
                0,
                first.clone(),
                Arc::new(product_data::Details {
                    epic_price: Some("19 USD".into()),
                    historical_low: Some("12 USD".into()),
                    ..Default::default()
                }),
            );
            assert_eq!(a.game_epic_price(0), Some("19 USD"));
            a.games[0].epic_slug = "orbit-special".into();
            a.games[0].title = "Orbit Standard Edition".into();
            let second = a.epic_cache_key(0);
            assert_ne!(first, second);
            assert!(a.product_details(0).is_none() && a.game_epic_price(0).is_none());
            assert!(a
                .rt
                .request_product(&format!("e-{second}"), false)
                .is_some());
            a.save_product_details(
                Store::Epic,
                0,
                second,
                Arc::new(product_data::Details::default()),
            );
            assert!(a.product_details(0).unwrap().historical_low.is_none());
            assert!(a.game_epic_price(0).is_none());
            a.games[0].epic_slug = "orbit/home".into();
            assert_eq!(a.game_epic_price(0), Some("19 USD"));
        });
    }

    #[gpui::test]
    fn epic_refresh_keeps_the_open_gallery_and_confirmed_price(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::for_store(Store::Epic);
            a.games = library::catalog();
            a.games[0].store = Store::Epic;
            a.page = P::Game(0);
            let name = a.epic_cache_key(0);
            a.studio.media_index = 1;
            a.studio.media_zoom = true;
            a.rt.epic_products.insert(
                name.clone(),
                Arc::new(product_data::Details {
                    media: vec![product_data::Media::default(); 2],
                    epic_price: Some("14 USD".into()),
                    ..Default::default()
                }),
            );
            a.save_product_details(
                Store::Epic,
                0,
                name.clone(),
                Arc::new(product_data::Details {
                    media: vec![product_data::Media::default()],
                    ..Default::default()
                }),
            );
            let details = a.product_details(0).unwrap();
            assert!(a.studio.media_zoom && a.studio.media_index == 1);
            assert_eq!(details.media.len(), 2);
            assert_eq!(details.epic_price.as_deref(), Some("14 USD"));
            a.save_product_details(
                Store::Epic,
                0,
                name,
                Arc::new(product_data::Details {
                    epic_price: Some("9 USD".into()),
                    ..Default::default()
                }),
            );
            let details = a.product_details(0).unwrap();
            assert_eq!(details.media.len(), 2);
            assert_eq!(details.current_epic_price(), Some("9 USD"));
            let name = a.epic_cache_key(0);
            a.save_product_details(
                Store::Epic,
                0,
                name,
                Arc::new(product_data::Details {
                    epic_quote_rejected: true,
                    ..Default::default()
                }),
            );
            assert!(a.product_details(0).unwrap().current_epic_price().is_none());
            assert!(a.game_epic_price(0).is_none());
        });
    }

    #[test]
    fn galleries_are_bounded_and_stale_responses_expire() {
        let mut rt = crate::runtime::Runtime::default();
        for i in 1..=140 {
            let key = format!("s-{i}");
            assert!(rt.request_product(&key, false).is_some());
            rt.product_data.insert(i, Arc::default());
            assert!(rt.request_product(&key, true).is_none());
        }
        assert!(rt.product_pending.len() <= 64 && rt.product_data.len() <= 64);
        assert!(!rt.product_data.contains_key(&1));
        assert!(rt.product_data.contains_key(&140));
        let old = Instant::now() - Duration::from_secs(660);
        rt.product_pending.insert("s-140".into(), old);
        assert!(rt.request_product("s-140", true).is_some());
        assert_ne!(rt.product_pending.get("s-140"), Some(&old));
    }
}
