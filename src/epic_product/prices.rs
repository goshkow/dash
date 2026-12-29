//! Edition comparison uses the exact offer IDs from the regional CMS. Missing
//! public prices are requested together after the gallery has been published.
//! Session-specific results never enter the public layout or price history.
mod addons;
use super::{text, CatalogCache, Details, Edition, Facts, Store};
use crate::{accounts, library, Cx, Launcher};
use egs_api::{
    api::types::price::{OfferPrice, PriceResponse},
    EpicGames,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub(crate) struct Price {
    pub label: String,
    pub original: Option<String>,
    pub discount: u64,
    expires: Option<i64>,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct Prices {
    country: String,
    namespace: String,
    current: String,
    currency: String,
    slugs: HashMap<String, String>,
    // A confirmed preorder can still be saved even without a current price.
    wish_slug: String,
    public: HashMap<String, Price>,
    session: Option<Session>,
    catalog: Option<addons::Current>,
}

#[derive(Debug, Clone)]
struct Session {
    owner: String,
    login: Weak<EpicGames>,
    at: Instant,
    quotes: HashMap<String, Price>,
    pending: Option<Instant>,
    retry_at: Option<Instant>,
    failures: u8,
}

impl Session {
    fn current(&self, owner: &str, api: &Arc<EpicGames>, now: Instant) -> bool {
        self.owner == owner
            && self.login.ptr_eq(&Arc::downgrade(api))
            && now.saturating_duration_since(self.at) < Duration::from_secs(600)
    }
}

pub(super) fn valid_key(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 96
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn money(amount: i64, decimals: Option<i32>, currency: &str) -> Option<String> {
    let decimals = match (currency, decimals) {
        ("USD" | "EUR" | "UAH", None) => 2,
        (_, Some(n @ 0..=4)) => n as usize,
        _ => return None,
    };
    let divisor = 10_i64.pow(decimals as u32);
    let whole = amount / divisor;
    let part = amount % divisor;
    let symbol = match currency {
        "USD" => "$",
        "UAH" => "₴",
        "EUR" => "€",
        _ => currency,
    };
    Some(if part == 0 {
        format!("{whole} {symbol}")
    } else {
        format!("{whole},{part:0decimals$} {symbol}")
    })
}

impl Price {
    fn valid(&self, now: i64) -> bool {
        self.expires.is_none_or(|t| t > now)
    }

    fn from_service(row: &OfferPrice, currency: &str, now: i64) -> Option<Self> {
        let p = row.current_price.as_ref()?;
        let amount = p.discount_price?;
        let original = p.original_price?;
        // A zero in this API can be an upcoming item. Only public, released
        // offers with storefront availability can display a free price.
        if amount <= 0
            || original < amount
            || p.currency_code.as_deref() != Some(currency)
            || p.voucher_discount.unwrap_or(0) != 0
        {
            return None;
        }
        let parse = |s: &str| s.parse::<jiff::Timestamp>().ok().map(|t| t.as_second());
        if let Some(start) = row.effective_date.as_deref() {
            if parse(start)? > now {
                return None;
            }
        }
        let expires = match row.expiry_date.as_deref() {
            Some(s) => Some(parse(s)?),
            None => None,
        };
        let decimals = p.currency_info.as_ref().and_then(|v| v.decimals);
        let price = Self {
            label: money(amount, decimals, currency)?,
            original: if amount < original {
                Some(money(original, decimals, currency)?)
            } else {
                None
            },
            discount: if amount < original {
                (((original - amount) as f64 / original as f64) * 100.)
                    .round()
                    .clamp(1., 99.) as u64
            } else {
                0
            },
            expires,
        };
        price.valid(now).then_some(price)
    }
}

impl Prices {
    pub(super) fn new(page: &Value, country: &str, editions: &[Edition], product: &str) -> Self {
        let offer = &page["offer"];
        let current = text(&offer["id"]);
        let namespace = text(&offer["namespace"]);
        if !valid_key(current) || !valid_key(namespace) {
            return Self::default();
        }
        let mut slugs = HashMap::new();
        for e in editions {
            if !valid_key(&e.id) || slugs.insert(e.id.clone(), e.slug.clone()).is_some() {
                return Self::default();
            }
        }
        slugs
            .entry(current.into())
            .or_insert_with(|| product.into());
        Self {
            current: current.into(),
            country: country.to_owned(),
            currency: match country {
                "US" => "USD",
                "UA" => "UAH",
                _ => "",
            }
            .into(),
            namespace: namespace.into(),
            wish_slug: slugs[current].clone(),
            slugs,
            ..Default::default()
        }
    }

    pub(super) fn track_addon(
        &mut self,
        item: &super::Addon,
        quote: Option<&super::RegionalPrice>,
        expires: Option<i64>,
    ) -> bool {
        if self.namespace != item.namespace
            || self.slugs.contains_key(&item.id)
            || self.slugs.values().any(|slug| slug == &item.slug)
        {
            return false;
        }
        self.slugs.insert(item.id.clone(), item.slug.clone());
        if let Some(q) = quote.filter(|q| q.currency == self.currency) {
            let price = Price {
                label: q.label.clone(),
                original: q.original.clone(),
                discount: q.sale,
                expires,
            };
            if price.valid(library::now() as i64) {
                self.public.insert(item.id.clone(), price);
            }
        }
        true
    }

    /// Only the edition actually opened in the current territory can
    /// authorize a wishlist action. Never match a title or a price.
    pub(crate) fn wishlist_offer(&self, slug: &str, country: &str) -> Option<(&str, &str)> {
        if slug.is_empty()
            || !self.country.eq_ignore_ascii_case(country)
            || self.current.is_empty()
            || self.namespace.is_empty()
            || !self.wish_slug.eq_ignore_ascii_case(slug)
        {
            return None;
        }
        Some((&self.namespace, &self.current))
    }

    pub(crate) fn same_offer(&self, other: &Self) -> bool {
        !self.current.is_empty()
            && self.current == other.current
            && self.namespace == other.namespace
            && self.country == other.country
            && (self.currency.is_empty()
                || other.currency.is_empty()
                || self.currency == other.currency)
    }

    pub(super) fn apply_catalog(&mut self, cache: &CatalogCache) {
        let lock = cache.current.lock().unwrap_or_else(|e| e.into_inner());
        let Some(market) = lock.as_ref().filter(|m| m.fresh_for(&self.country)) else {
            return;
        };
        if let Some(row) = market.offers.get(&self.wish_slug) {
            if row.namespace != self.namespace
                || row.id != self.current
                || (!row.preorder && row.price.is_none())
            {
                self.wish_slug.clear();
            }
        }
        if self.currency.is_empty() {
            let Some(price) = market.offers.values().find_map(|o| o.price.as_ref()) else {
                return;
            };
            self.currency.clone_from(&price.currency);
        }
        let now = library::now() as i64;
        // A missing listing can be looked up by ID. An explicit conflict, a
        // preorder or an expired promotion must not be reintroduced by it.
        self.slugs.retain(|id, slug| {
            let Some(row) = market.offers.get(slug.as_str()) else {
                return true;
            };
            if row.namespace != self.namespace || &row.id != id {
                return false;
            }
            let Some(price) = row.price.as_ref().filter(|p| p.currency == self.currency) else {
                return false;
            };
            let quote = Price {
                label: price.label.clone(),
                original: price.original.clone(),
                discount: price.sale,
                expires: row.sale_end,
            };
            if !quote.valid(now) {
                return false;
            }
            self.public.insert(id.clone(), quote);
            true
        });
    }

    pub(super) fn reject_current(&mut self, preorder: bool) {
        if !preorder {
            self.wish_slug.clear();
        }
        self.slugs.remove(&self.current);
    }

    fn due(&self, owner: &str, api: &Arc<EpicGames>, now: Instant) -> Vec<String> {
        let session = self.session.as_ref().filter(|s| s.current(owner, api, now));
        if session.is_some_and(|s| {
            s.retry_at.is_some_and(|t| t > now)
                || s.pending
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(12))
        }) {
            return vec![];
        }
        let time = library::now() as i64;
        self.missing()
            .into_iter()
            .filter(|id| {
                !session
                    .and_then(|s| s.quotes.get(id))
                    .is_some_and(|p| p.valid(time))
            })
            .collect()
    }

    fn begin(&mut self, owner: &str, api: &Arc<EpicGames>, now: Instant) {
        if let Some(session) = self.session.as_mut().filter(|s| s.current(owner, api, now)) {
            session.pending = Some(now);
            return;
        }
        self.session = Some(Session {
            owner: owner.to_owned(),
            login: Arc::downgrade(api),
            at: now,
            quotes: HashMap::new(),
            pending: Some(now),
            retry_at: None,
            failures: 0,
        });
    }

    fn complete(
        &mut self,
        sent: Instant,
        ids: &[String],
        response: PriceResponse,
        now: Instant,
    ) -> bool {
        let mut quotes = self.parse(response, library::now() as i64);
        quotes.retain(|id, _| ids.contains(id));
        let Some(session) = self.session.as_mut().filter(|s| s.pending == Some(sent)) else {
            return false;
        };
        session.pending = None;
        if quotes.len() < ids.len() {
            let delay = 15u64 << session.failures.min(4);
            session.retry_at = Some(now + Duration::from_secs(delay));
            session.failures = session.failures.saturating_add(1);
        } else {
            session.retry_at = None;
            session.failures = 0;
        }
        let changed = !quotes.is_empty();
        session.quotes.extend(quotes);
        changed
    }

    fn missing(&self) -> Vec<String> {
        if self.currency.is_empty() {
            return vec![];
        }
        self.slugs
            .keys()
            .filter(|k| !self.public.contains_key(*k))
            .cloned()
            .collect()
    }

    fn parse(&self, response: PriceResponse, now: i64) -> HashMap<String, Price> {
        let mut prices = HashMap::new();
        let mut seen = std::collections::HashSet::new();
        for row in response.offers {
            let id = &row.offer_id;
            if row
                .namespace
                .as_deref()
                .is_some_and(|ns| ns != self.namespace)
                || !self.slugs.contains_key(id)
                || self.public.contains_key(id)
            {
                continue;
            }
            if !seen.insert(id.clone()) {
                prices.remove(id);
                continue;
            }
            if let Some(quote) = Price::from_service(&row, &self.currency, now) {
                prices.insert(id.clone(), quote);
            }
        }
        prices
    }

    fn price<'a>(&'a self, app: &Launcher, id: &str) -> Option<&'a Price> {
        if !app.region.includes(Store::Epic)
            || !app.region.epic().eq_ignore_ascii_case(&self.country)
        {
            return None;
        }
        let now = library::now() as i64;
        if let Some(public) = self.public.get(id) {
            return public.valid(now).then_some(public);
        }
        let session = self.session.as_ref()?;
        if !session.current(&app.rt.egs.id, app.rt.egs.session.as_ref()?, Instant::now()) {
            return None;
        }
        session.quotes.get(id).filter(|q| q.valid(now))
    }
}

impl Facts {
    pub(crate) fn addon_price<'a>(
        &'a self,
        app: &Launcher,
        item: &super::Addon,
    ) -> Option<&'a Price> {
        if item.namespace != self.prices.namespace || !item.valid_at(library::now() as i64) {
            return None;
        }
        if item.slug.is_empty() {
            self.prices.active_catalog(app)?.price(&item.id)
        } else {
            self.prices.price(app, &item.id)
        }
    }

    pub(crate) fn current_price(&self, app: &Launcher, slug: &str) -> Option<&Price> {
        let (_, id) = self.prices.wishlist_offer(slug, app.region.epic())?;
        self.prices.price(app, id)
    }

    pub(crate) fn edition_price<'a>(
        &'a self,
        app: &Launcher,
        edition: &Edition,
    ) -> Option<&'a Price> {
        self.prices.price(app, &edition.id)
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn sample_prices(region: library::Region) -> Prices {
        Prices {
            current: "base".into(),
            namespace: "example".into(),
            wish_slug: "cyberpunk-2077".into(),
            slugs: [
                ("base".into(), "cyberpunk-2077".into()),
                ("ultimate".into(), "cyberpunk-2077--ultimate".into()),
            ]
            .into(),
            country: region.epic().to_ascii_uppercase(),
            public: [
                (
                    "phantom".into(),
                    Price {
                        label: "20,99 $".into(),
                        original: Some("29,99 $".into()),
                        discount: 30,
                        expires: None,
                    },
                ),
                (
                    "base".into(),
                    Price {
                        label: "19,99 $".into(),
                        original: Some("59,99 $".into()),
                        discount: 67,
                        expires: None,
                    },
                ),
                (
                    "ultimate".into(),
                    Price {
                        label: "34,99 $".into(),
                        original: Some("79,99 $".into()),
                        discount: 56,
                        expires: None,
                    },
                ),
            ]
            .into(),
            ..Default::default()
        }
    }
}

impl Launcher {
    pub(crate) fn epic_session_price<'a>(&self, data: &'a Details) -> Option<&'a str> {
        data.current_epic_price().or_else(|| {
            let table = &data.epic_facts.as_ref()?.prices;
            if table.public.contains_key(&table.current) {
                return None;
            }
            table.price(self, &table.current).map(|p| p.label.as_str())
        })
    }

    // The CMS is shared between sign-ins. Its TTL must not block a new
    // account's prices, a reconnect or a retry after a transient failure.
    pub(crate) fn load_edition_prices(&mut self, name: &str, cx: &mut Cx) {
        if self.demo || cfg!(any(test, feature = "previews")) || !self.region.includes(Store::Epic)
        {
            return;
        }
        let Some(api) = self.rt.egs.session.clone() else {
            return;
        };
        let key = format!("e-{name}");
        let Some(&started) = self.rt.product_pending.get(&key) else {
            return;
        };
        if !self.rt.current_quote(started) || self.rt.product_loading.contains(&key) {
            return;
        }
        self.load_epic_addons(name, &api, started, cx);
        let Some(data) = self
            .rt
            .epic_products
            .get_mut(name)
            .filter(|d| !d.epic_preview)
        else {
            return;
        };
        let Some(prices) = data.epic_facts.as_ref().map(|facts| &facts.prices) else {
            return;
        };
        let owner = &self.rt.egs.id;
        let sent = Instant::now();
        if owner.is_empty() || !self.region.epic().eq_ignore_ascii_case(&prices.country) {
            return;
        }
        let ids = prices.due(owner, &api, sent);
        if ids.is_empty() || api.user_details().account_id.as_deref() != Some(owner.as_str()) {
            return;
        }
        let Some(service) = accounts::service() else {
            return;
        };
        let namespace = prices.namespace.clone();
        let country = prices.country.clone();
        let region = self.region;
        let profile = self.rt.profile_key;
        let login = Arc::downgrade(&api);
        let Some(facts) = Arc::make_mut(data).epic_facts.as_mut() else {
            return;
        };
        facts.prices.begin(owner, &api, sent);
        let owner = owner.clone();
        let name = name.to_owned();
        let request = ids.clone();
        let job = service.spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(7),
                api.try_offer_prices(&namespace, &request, &country),
            )
            .await
            .ok()?
            .ok()
        });
        cx.spawn(async move |weak, cx| {
            let response = job.await.ok().flatten().unwrap_or_default();
            let _ = weak.update(cx, |app, cx| {
                if app.region != region
                    || app.rt.profile_key != profile
                    || owner != app.rt.egs.id
                    || !app
                        .rt
                        .egs
                        .session
                        .as_ref()
                        .is_some_and(|s| login.ptr_eq(&Arc::downgrade(s)))
                    || !app.rt.current_product_request(&key, started)
                {
                    return;
                }
                let Some(data) = app.rt.epic_products.get_mut(&name) else {
                    return;
                };
                let Some(facts) = Arc::make_mut(data).epic_facts.as_mut() else {
                    return;
                };
                if facts.prices.complete(sent, &ids, response, Instant::now()) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use serde_json::json;

    fn sample() -> Prices {
        Prices::new(
            &json!({"offer":{"id":"base","namespace":"series"}}),
            "US",
            &[
                Edition {
                    id: "base".into(),
                    slug: "sample".into(),
                    current: true,
                    ..Default::default()
                },
                Edition {
                    id: "premium".into(),
                    slug: "sample--ultimate".into(),
                    ..Default::default()
                },
            ],
            "sample",
        )
    }

    fn quote(id: &str) -> OfferPrice {
        serde_json::from_value(json!({
            "offerId":id, "namespace":"series",
            "currentPrice":{"currencyCode":"USD","discountPrice":1450,"originalPrice":2900}
        }))
        .unwrap()
    }

    #[test]
    fn exact_regional_offer_populates_only_its_edition() {
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[{"offers":[{"offer":{
            "offerType":"EDITION","status":"ACTIVE","namespace":"series","id":"premium",
            "offerMappings":[{"pageType":"offer","pageSlug":"sample--ultimate"}],
            "price":{"totalPrice":{"currencyCode":"USD","discountPrice":1500,"originalPrice":3000,
                "fmtPrice":{"discountPrice":"15 $","originalPrice":"30 $"}}}
        }}]}]}}}});
        let cache = CatalogCache::default();
        let mut table = sample();
        cache.remember("CA", &data);
        table.apply_catalog(&cache);
        assert!(table.public.is_empty());
        cache.remember("US", &data);
        table.apply_catalog(&cache);
        assert_eq!(table.missing(), ["base"]);
        assert_eq!(table.public["premium"].label, "15 $");
        assert_eq!(table.public["premium"].original.as_deref(), Some("30 $"));
        let quotes = table.parse(
            PriceResponse {
                offers: vec![quote("premium"), quote("base")],
            },
            0,
        );
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes["base"].label, "14,50 $");
        assert_eq!(quotes["base"].discount, 50);
        let mut wrong = sample();
        wrong.namespace = "different".into();
        wrong.apply_catalog(&cache);
        assert!(wrong.public.is_empty());
        assert_eq!(wrong.missing(), ["base"]);
        assert!(!wrong.same_offer(&table));
        wrong = sample();
        wrong.slugs.insert("premium".into(), "sample--other".into());
        wrong.apply_catalog(&cache);
        assert!(wrong.public.is_empty());
        let mut no_editions = Prices::new(
            &json!({"offer":{"id":"premium","namespace":"series"}}),
            "US",
            &[],
            "sample--ultimate",
        );
        let mut rejected = no_editions.clone();
        no_editions.apply_catalog(&cache);
        assert!(no_editions.missing().is_empty());
        assert!(!no_editions.same_offer(&table));
        cache
            .current
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .offers
            .get_mut("sample--ultimate")
            .unwrap()
            .price = None;
        rejected.apply_catalog(&cache);
        assert!(rejected.missing().is_empty());
        assert!(rejected.public.is_empty());
    }

    #[test]
    fn no_cross_currency_expired_ambiguous_or_unreleased_price() {
        let table = sample();
        let base = quote("base");
        let mut euro = base.clone();
        euro.current_price.as_mut().unwrap().currency_code = Some("EUR".into());
        let mut soon = base.clone();
        soon.current_price.as_mut().unwrap().discount_price = Some(0);
        let mut coupon = base.clone();
        coupon.current_price.as_mut().unwrap().voucher_discount = Some(200);
        for offers in [
            vec![quote("other")],
            vec![base.clone(), base.clone()],
            vec![euro],
            vec![soon],
            vec![coupon],
            vec![OfferPrice {
                namespace: Some("other".into()),
                ..base.clone()
            }],
            vec![OfferPrice {
                expiry_date: Some("1970-01-01T00:00:00Z".into()),
                ..base.clone()
            }],
            vec![OfferPrice {
                effective_date: Some("1970-01-01T00:02:00Z".into()),
                ..base.clone()
            }],
            vec![OfferPrice {
                expiry_date: Some("invalid".into()),
                ..base.clone()
            }],
        ] {
            assert!(table.parse(PriceResponse { offers }, 1).is_empty());
        }
    }

    #[test]
    fn single_offer_explicitly_rejected_by_layout_never_uses_account_fallback() {
        let doc = json!({"_slug":"sample", "namespace":"series", "pages":[{
            "type":"productHome", "_slug":"home",
            "offer":{"namespace":"series","id":"base","hasOffer":true},
            "data":{"navTitle":"Sample","meta":{"platform":["Windows"]}}
        }]});
        let offer = super::super::Offer {
            namespace: "series".into(),
            id: "base".into(),
            price: None,
            ..Default::default()
        };
        let preorder = super::super::Offer {
            preorder: true,
            ..offer.clone()
        };
        let upcoming = super::super::parse("sample", &doc, Some(preorder), "US").unwrap();
        let data = upcoming.epic_facts.unwrap().prices;
        assert!(data.missing().is_empty());
        assert_eq!(
            data.wishlist_offer("sample", "us"),
            Some(("series", "base"))
        );
        assert!(data.wishlist_offer("sample--edition", "US").is_none());
        let details = super::super::parse("sample", &doc, Some(offer), "US").unwrap();
        assert!(details.epic_quote_rejected);
        let prices = details.epic_facts.unwrap().prices;
        assert!(prices.wishlist_offer("sample", "us").is_none());
        assert!(prices.missing().is_empty());
        assert!(prices
            .parse(
                PriceResponse {
                    offers: vec![quote("base")]
                },
                0
            )
            .is_empty());
        let absent = super::super::parse("sample", &doc, None, "US").unwrap();
        assert_eq!(absent.epic_facts.unwrap().prices.missing(), ["base"]);
    }

    #[test]
    fn price_retries_are_independent_from_cms_and_preserve_successful_rows() {
        let mut table = sample();
        let login = Arc::new(EpicGames::new());
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let ids = table.due("owner", &login, now);
        assert_eq!(ids.len(), 2);
        table.begin("owner", &login, now);
        assert!(table.due("owner", &login, at(1)).is_empty());
        assert!(table.complete(
            now,
            &ids,
            PriceResponse {
                offers: vec![quote("base")]
            },
            at(2)
        ));
        assert!(table.due("owner", &login, at(16)).is_empty());
        let retry = table.due("owner", &login, at(17));
        assert_eq!(retry, ["premium"]);
        table.begin("owner", &login, at(17));
        assert!(!table.complete(at(17), &retry, PriceResponse::default(), at(18)));
        assert!(table.due("owner", &login, at(47)).is_empty());
        assert_eq!(table.due("owner", &login, at(48)), ["premium"]);
        table.begin("owner", &login, at(48));
        assert!(table.complete(
            at(48),
            &retry,
            PriceResponse {
                offers: vec![quote("premium")]
            },
            at(49)
        ));
        assert!(table.due("owner", &login, at(55)).is_empty());
        assert_eq!(table.due("owner", &login, at(600)).len(), 2);
    }

    #[test]
    fn new_sign_in_bypasses_old_backoff_and_drops_late_prices() {
        let mut table = sample();
        let a = Arc::new(EpicGames::new());
        let b = Arc::new(EpicGames::new());
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let ids = table.due("A", &a, now);
        table.begin("A", &a, now);
        assert_eq!(table.due("B", &b, later).len(), 2);
        table.begin("B", &b, later);
        assert!(!table.complete(
            now,
            &ids,
            PriceResponse {
                offers: vec![quote("base")]
            },
            later
        ));
        assert!(!table.complete(later, &ids, PriceResponse::default(), later));
        assert!(table.due("B", &b, later).is_empty());
        assert_eq!(table.due("B", &Arc::new(EpicGames::new()), later).len(), 2);
        assert_eq!(table.due("A", &a, later).len(), 2);
    }

    #[gpui::test]
    fn account_prices_are_scoped_to_the_session_country_and_edition(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let api = Arc::new(EpicGames::new());
            a.rt.egs.id = "owner".into();
            a.rt.egs.session = Some(api.clone());
            a.region = library::Region::test_market("us");
            let mut prices = sample();
            let sent = Instant::now();
            prices.begin("owner", &api, sent);
            assert!(prices.complete(
                sent,
                &["base".into()],
                PriceResponse {
                    offers: vec![quote("base")]
                },
                sent
            ));
            assert!(prices.price(a, "premium").is_none());
            let key = a.index("cyberpunk");
            a.games[key].epic_slug = "sample".into();
            a.rt.epic_products.insert(
                a.epic_cache_key(key),
                Arc::new(Details {
                    epic_facts: Some(Facts {
                        prices,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            );
            assert_eq!(a.game_epic_price(key), Some("14,50 $"));
            a.region = library::Region::test_market("ca");
            assert!(a
                .epic_product_quote(&a.games[key].title, "sample")
                .is_none());
            a.region = library::Region::test_market("us");
            a.rt.egs.id = "other".into();
            assert!(a
                .epic_product_quote(&a.games[key].title, "sample")
                .is_none());
            a.rt.egs.id = "owner".into();
            a.rt.egs.session = Some(Arc::new(EpicGames::new()));
            assert!(a
                .epic_product_quote(&a.games[key].title, "sample")
                .is_none());
        });
    }

    #[test]
    #[ignore = "read-only comparison of public Epic layout prices with CMS edition IDs"]
    fn epic_public_edition_prices() {
        use super::super::{parse, storefront_get, CMS, LAYOUT};
        let data = storefront_get(LAYOUT, "/storefrontLayout?locale=ru&country=UA")
            .expect("public regional layout");
        let cache = CatalogCache::default();
        cache.remember("UA", &data);
        let mut targets = cache
            .current
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .offers
            .iter()
            .filter(|(_, offer)| offer.price.is_some())
            .filter_map(|(slug, _)| slug.split_once("--").map(|(base, _)| base.to_string()))
            .collect::<Vec<_>>();
        targets.sort();
        targets.dedup();
        for game in targets.iter().take(6) {
            let Some(doc) = storefront_get(CMS, &format!("/api/ru/content/products/{game}")) else {
                continue;
            };
            let Some(mut facts) = parse(game, &doc, cache.cached(game, "UA").flatten(), "UA")
                .and_then(|d| d.epic_facts)
            else {
                continue;
            };
            facts.prices.apply_catalog(&cache);
            for edition in facts.editions.iter().filter(|e| !e.current) {
                if let Some(price) = facts.prices.public.get(&edition.id) {
                    let direct = cache.cached(&edition.slug, "UA").flatten().unwrap();
                    assert_eq!(direct.id, edition.id);
                    assert_eq!(direct.price.as_ref().unwrap().label, price.label);
                    // The title of the base game is never sufficient for an
                    // edit. Resolve the actual selected edition in both feeds.
                    let selected = parse(&edition.slug, &doc, Some(direct.clone()), "UA")
                        .and_then(|d| d.epic_facts)
                        .expect("direct edition");
                    assert_eq!(
                        selected.prices.wishlist_offer(&edition.slug, "ua"),
                        Some((direct.namespace.as_str(), direct.id.as_str()))
                    );
                    assert!(selected.prices.wishlist_offer(game, "UA").is_none());
                    assert!(selected
                        .prices
                        .wishlist_offer(&edition.slug, "US")
                        .is_none());
                    assert_eq!(facts.prices.currency, "UAH");
                    eprintln!("{} • {} • {}", edition.slug, price.label, price.discount);
                    return;
                }
            }
        }
        panic!(
            "no comparable edition in this regional rotation ({} candidates)",
            targets.len()
        );
    }
}
