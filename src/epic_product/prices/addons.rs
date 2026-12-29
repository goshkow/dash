//! DLC that only the logged-in Epic catalog supplies. Never promote these
//! quotes or offers to the shared regional cache.
use super::*;
use crate::{
    epic_product::{addons::catalog, product_slug, Addon},
    P,
};

#[derive(Debug, Clone)]
pub(super) struct Current {
    owner: String,
    login: Weak<EpicGames>,
    sent: Instant,
    ttl: Duration,
    items: Vec<Addon>,
    prices: HashMap<String, Price>,
}

impl Current {
    fn new(owner: &str, api: &Arc<EpicGames>, sent: Instant) -> Self {
        Self {
            owner: owner.to_owned(),
            login: Arc::downgrade(api),
            sent,
            ttl: Duration::from_secs(60),
            items: Vec::new(),
            prices: HashMap::new(),
        }
    }

    fn alive(&self, owner: &str, api: &Arc<EpicGames>) -> bool {
        self.owner == owner
            && self.login.ptr_eq(&Arc::downgrade(api))
            && self.sent.elapsed() < self.ttl
    }

    pub(super) fn price(&self, id: &str) -> Option<&Price> {
        self.prices
            .get(id)
            .filter(|p| p.valid(library::now() as i64))
    }
}

impl Prices {
    pub(in crate::epic_product) fn base(&self, slug: &str, country: &str) -> bool {
        self.country.eq_ignore_ascii_case(country)
            && self.wish_slug == slug
            && self.slugs.get(&self.current).is_some_and(|s| s == slug)
            && product_slug(slug) == Some(slug)
    }

    pub(super) fn active_catalog(&self, app: &Launcher) -> Option<&Current> {
        let session = self.catalog.as_ref()?;
        (app.region.includes(Store::Epic)
            && self.country.eq_ignore_ascii_case(app.region.epic())
            && session.alive(&app.rt.egs.id, app.rt.egs.session.as_ref()?)
            && app.rt.current_quote(session.sent))
        .then_some(session)
    }

    fn finish_catalog(
        &mut self,
        sent: Instant,
        owner: &str,
        api: &Arc<EpicGames>,
        mut rows: Vec<Addon>,
        response: PriceResponse,
    ) -> bool {
        let Some(active) = self
            .catalog
            .as_mut()
            .filter(|s| s.sent == sent && s.alive(owner, api))
        else {
            return false;
        };
        let mut table = Prices {
            namespace: self.namespace.clone(),
            currency: self.currency.clone(),
            ..Default::default()
        };
        let mut repeated = std::collections::HashSet::new();
        for row in &rows {
            if row.namespace == self.namespace
                && row.slug.is_empty()
                && valid_key(&row.id)
                && !self.slugs.contains_key(&row.id)
                && table.slugs.insert(row.id.clone(), String::new()).is_some()
            {
                repeated.insert(row.id.clone());
            }
        }
        let now = library::now() as i64;
        let mut quotes = table.parse(response, now);
        quotes.retain(|id, _| !repeated.contains(id));
        rows.retain_mut(|row| {
            if row.namespace != self.namespace || !row.slug.is_empty() {
                return false;
            }
            let Some(quote) = quotes.get_mut(&row.id) else {
                return false;
            };
            row.limit_expiry(quote.expires);
            quote.expires = row.expires;
            row.valid_at(now)
        });
        quotes.retain(|_, quote| quote.valid(now));
        active.prices = quotes;
        active.items = rows;
        active.ttl = Duration::from_secs(600);
        !active.items.is_empty()
    }
}

impl Facts {
    pub(crate) fn visible_addons(&self, app: &Launcher) -> impl Iterator<Item = &Addon> {
        let rows: &[Addon] = if !app.region.includes(Store::Epic)
            || !self.prices.country.eq_ignore_ascii_case(app.region.epic())
        {
            &[]
        } else if !self.addons.is_empty() {
            &self.addons
        } else {
            self.prices
                .active_catalog(app)
                .map_or(&[][..], |c| c.items.as_slice())
        };
        // A declared CMS offer may have received a shorter-lived account
        // quote after the public metadata was attached.
        let session = self.prices.session.as_ref().filter(|s| {
            app.rt
                .egs
                .session
                .as_ref()
                .is_some_and(|api| s.current(&app.rt.egs.id, api, Instant::now()))
        });
        let now = library::now() as i64;
        rows.iter().filter(move |item| {
            item.valid_at(now)
                && self
                    .prices
                    .public
                    .get(&item.id)
                    .or_else(|| session.and_then(|s| s.quotes.get(&item.id)))
                    .is_none_or(|p| p.valid(now))
        })
    }
}

impl Launcher {
    pub(super) fn load_epic_addons(
        &mut self,
        name: &str,
        api: &Arc<EpicGames>,
        started: Instant,
        cx: &mut Cx,
    ) {
        let Some(slug) = name.strip_prefix("slug:") else {
            return;
        };
        if !matches!(self.page,P::Game(n) if self.games.get(n).is_some() && self.on_store_product(n) && self.epic_cache_key(n)==name)
        {
            return;
        }
        let owner = self.rt.egs.id.clone();
        let profile = self.rt.profile_key;
        let region = self.region;
        let Some(data) = self
            .rt
            .epic_products
            .get_mut(name)
            .filter(|d| !d.epic_preview && !d.epic_quote_rejected)
        else {
            return;
        };
        let Some(facts) = data.epic_facts.as_ref() else {
            return;
        };
        if !facts.addons.is_empty()
            || !facts.prices.base(slug, region.epic())
            || facts.prices.currency.is_empty()
            || owner.is_empty()
            || facts
                .prices
                .catalog
                .as_ref()
                .is_some_and(|s| s.alive(&owner, api))
            || api.user_details().account_id.as_deref() != Some(&owner)
        {
            return;
        }
        let Some(service) = accounts::service() else {
            return;
        };
        let ns = facts.prices.namespace.clone();
        let base = facts.prices.current.clone();
        let country = facts.prices.country.clone();
        let sent = Instant::now();
        let Some(updated) = Arc::make_mut(data).epic_facts.as_mut() else {
            return;
        };
        updated.prices.catalog = Some(Current::new(&owner, api, sent));
        let client = api.clone();
        let name = name.to_owned();
        let slug = slug.to_owned();
        let job = service.spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(9),
                catalog::fetch(&client, &ns, &base, &slug, &country),
            )
            .await
            .ok()
            .flatten()
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Some((rows, response))) = job.await else {
                return;
            };
            let _ = weak.update(cx, |app, cx| {
                if app.rt.profile_key != profile
                    || app.region != region
                    || app.rt.egs.id != owner
                    || !app
                        .rt
                        .current_product_request(&format!("e-{name}"), started)
                {
                    return;
                }
                let Some(api) = app.rt.egs.session.as_ref() else {
                    return;
                };
                if api.user_details().account_id.as_deref() != Some(&owner) {
                    return;
                }
                let Some(data) = app.rt.epic_products.get_mut(&name) else {
                    return;
                };
                if let Some(facts) = Arc::make_mut(data).epic_facts.as_mut() {
                    if facts
                        .prices
                        .finish_catalog(sent, &owner, api, rows, response)
                    {
                        cx.notify();
                    }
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

    fn item(id: &str) -> Addon {
        Addon {
            namespace: "test".into(),
            slug: String::new(),
            id: id.into(),
            items: vec!["right".to_string()],
            title: "Season".into(),
            description: String::new(),
            image: None,
            season: true,
            expires: None,
        }
    }

    fn quote(id: &str, currency: &str) -> OfferPrice {
        serde_json::from_value(json!({"offerId":id,"namespace":"test","currentPrice":{"currencyCode":currency,"discountPrice":100,"originalPrice":200}})).unwrap()
    }

    #[test]
    fn account_addon_and_price_share_the_earliest_deadline() {
        let api = Arc::new(EpicGames::new());
        let t = Instant::now();
        let mut prices = Prices::new(
            &json!({"offer":{"id":"root","namespace":"test"}}),
            "US",
            &[],
            "sample",
        );
        prices.catalog = Some(Current::new("me", &api, t));
        let now = library::now() as i64;
        let early = now + 60;
        let expiry = "2090-01-01T00:00:00Z";
        let later = expiry.parse::<jiff::Timestamp>().unwrap().as_second();
        let mut timed = quote("b", "USD");
        timed.expiry_date = Some(expiry.into());
        assert!(prices.finish_catalog(
            t,
            "me",
            &api,
            vec![
                Addon {
                    expires: Some(early),
                    ..item("a")
                },
                Addon {
                    expires: Some(later + 60),
                    ..item("b")
                },
                Addon {
                    expires: Some(now),
                    ..item("expired")
                },
            ],
            PriceResponse {
                offers: vec![quote("a", "USD"), timed, quote("expired", "USD")]
            },
        ));
        let current = prices.catalog.unwrap();
        assert_eq!(current.items.len(), 2);
        assert!(current.price("expired").is_none());
        for (row, end) in current.items.iter().zip([early, later]) {
            assert_eq!(row.expires, Some(end));
            let price = current.price(&row.id).unwrap();
            assert_eq!(price.expires, Some(end));
            assert!(!row.valid_at(end) && !price.valid(end));
        }
    }

    #[gpui::test]
    fn catalog_never_resurfaces_after_account_change_or_duplicate_prices(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let api = Arc::new(EpicGames::new());
            a.rt.egs.id = "me".into();
            a.rt.egs.session = Some(api.clone());
            a.region = library::Region::test_market("us");
            let mut prices = Prices::new(
                &json!({"offer":{"id":"root","namespace":"test"}}),
                "US",
                &[],
                "sample",
            );
            let t = Instant::now();
            prices.catalog = Some(Current::new("me", &api, t));
            assert!(prices.base("sample", "US"));
            assert!(!prices.base("sample--ultimate", "US"));
            let complete = |prices: &mut Prices, who: &str, login: &Arc<EpicGames>| {
                prices.finish_catalog(
                    t,
                    who,
                    login,
                    vec![
                        item("root"),
                        item("a"),
                        item("b"),
                        item("c"),
                        item("d"),
                        item("d"),
                    ],
                    PriceResponse {
                        offers: vec![
                            quote("root", "USD"),
                            quote("a", "USD"),
                            quote("b", "UAH"),
                            quote("c", "USD"),
                            quote("c", "USD"),
                            quote("d", "USD"),
                        ],
                    },
                )
            };
            assert!(!complete(&mut prices, "another", &api));
            assert!(!complete(&mut prices, "me", &Arc::new(EpicGames::new())));
            assert!(complete(&mut prices, "me", &api));
            let facts = Facts {
                prices,
                ..Default::default()
            };
            let rows = facts.visible_addons(a).collect::<Vec<_>>();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, "a");
            assert_eq!(facts.addon_price(a, rows[0]).unwrap().discount, 50);
            assert!(facts.prices.price(a, "root").is_none());
            a.region = library::Region::test_market("ua");
            assert!(facts.visible_addons(a).next().is_none());
            a.region = library::Region::test_market("us");
            a.rt.egs.id = "alt".into();
            assert!(facts.visible_addons(a).next().is_none());
            a.rt.egs.id = "me".into();
            a.rt.egs.session = Some(Arc::new(EpicGames::new()));
            assert!(facts.visible_addons(a).next().is_none());
            assert!(facts.addon_price(a, rows[0]).is_none());
        });
    }
}
