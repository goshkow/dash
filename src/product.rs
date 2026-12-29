//! Resolve one clicked store entry to a DASH detail page. This never grants a
//! license, adds a launch target, or asks a platform to activate a window.
use super::*;

// Plain price caches and search results carry neither an app/package binding
// nor an expiry. Only strictly positive prices can be reused from them.
pub(crate) fn paid_label(text: &str) -> bool {
    let tail = text.rsplit(['·', '%']).next().unwrap_or_default();
    !text.contains("100%")
        && tail.bytes().any(|c| matches!(c, b'1'..=b'9'))
        && !tail.contains("Бесплатно")
        && !tail.contains("Free")
}

struct ProductMatch<'a> {
    steam: u32,
    slug: &'a str,
    items: &'a [String],
    uid: String,
    game: Option<usize>,
}

// A desktop button can outlive the snapshot it was drawn from. Keep only the
// listing identity, so opening it always uses the current price and artwork.
#[derive(Hash)]
pub(crate) struct ShopProduct {
    region: library::Region,
    listing: Listing,
}

#[derive(Hash)]
enum Listing {
    Steam(u32),
    Epic {
        slug: String,
        items: Vec<String>,
        steam: Option<u32>,
        title: String,
    },
    Free {
        url: String,
        items: Vec<String>,
        steam: u32,
        title: String,
        ends: u64,
    },
    Search {
        slug: String,
        steam: Option<u32>,
        title: String,
        epic: bool,
        ambiguous: bool,
    },
}

impl ShopProduct {
    pub(crate) fn bind(app: &Launcher, source: Product) -> Option<Self> {
        let shop = app.rt.shop.as_ref().filter(|s| s.region == app.region);
        let listing = match source {
            Product::Steam(id) if id != 0 && app.region.includes(Store::Steam) => {
                Listing::Steam(id)
            }
            Product::Epic(n) if app.region.includes(Store::Epic) => {
                let row = shop?.epic_sales.get(n)?;
                Listing::Epic {
                    slug: row.slug.clone(),
                    items: row.epic_items.clone(),
                    steam: row.steam,
                    title: row.offer.name.clone(),
                }
            }
            Product::Free(n) if app.region.includes(Store::Epic) => {
                let row = shop?.epic.get(n)?;
                Listing::Free {
                    url: row.url.clone(),
                    items: row.epic_items.clone(),
                    steam: row.steam,
                    title: row.title.clone(),
                    ends: row.ends,
                }
            }
            Product::Search(n) => {
                let row = app.rt.results.rows.get(n)?;
                Listing::Search {
                    slug: row.epic_slug.clone(),
                    steam: row.steam.as_ref().map(|s| s.0),
                    title: row.title.clone(),
                    epic: row.epic,
                    ambiguous: row.ambiguous,
                }
            }
            _ => return None,
        };
        Some(Self {
            region: app.region,
            listing,
        })
    }

    pub(crate) fn resolve(&self, app: &Launcher) -> Option<Product> {
        if self.region != app.region {
            return None;
        }
        let shop = app.rt.shop.as_ref().filter(|s| s.region == self.region);
        match &self.listing {
            Listing::Steam(id) => {
                let page = shop?;
                page.gifts
                    .iter()
                    .chain(page.listings())
                    .any(|r| r.id == *id)
                    .then_some(Product::Steam(*id))
            }
            Listing::Epic {
                slug,
                items,
                steam,
                title,
            } => shop?
                .epic_sales
                .iter()
                .position(|r| {
                    r.slug == *slug
                        && r.epic_items == *items
                        && r.steam == *steam
                        && r.offer.name == *title
                })
                .map(Product::Epic),
            Listing::Free {
                url,
                items,
                steam,
                title,
                ends,
            } if *ends > library::now() => shop?
                .epic
                .iter()
                .position(|r| {
                    r.url == *url
                        && r.epic_items == *items
                        && r.steam == *steam
                        && r.title == *title
                        && r.ends == *ends
                })
                .map(Product::Free),
            Listing::Free { .. } => None,
            Listing::Search {
                slug,
                steam,
                title,
                epic,
                ambiguous,
            } => app
                .rt
                .results
                .rows
                .iter()
                .position(|r| {
                    r.epic_slug == *slug
                        && r.steam.as_ref().map(|s| s.0) == *steam
                        && r.title == *title
                        && r.epic == *epic
                        && r.ambiguous == *ambiguous
                })
                .map(Product::Search),
        }
    }
}

impl Launcher {
    // Both the result list and a click must bind the same edition. Only
    // opening the product may create or update a library record.
    #[allow(clippy::too_many_arguments)]
    fn match_product<'a>(
        &self,
        shop: Option<&'a library::network::Storefront>,
        title: &str,
        mut steam: u32,
        epic: bool,
        exact: bool,
        slug: &'a str,
        mut items: &'a [String],
    ) -> Option<ProductMatch<'a>> {
        let key = model::normalize(title);
        let mut slug = slug.trim_end_matches("/home");
        if key.is_empty() || (exact && steam == 0 && slug.is_empty()) {
            return None;
        }
        if !exact && steam == 0 && items.is_empty() && slug.is_empty() {
            if let Some(page) = shop {
                let mut ids = page
                    .listings()
                    .filter(|r| model::normalize(&r.name) == key)
                    .map(|r| r.id);
                if let Some(id) = ids.next().filter(|id| ids.all(|other| other == *id)) {
                    steam = id;
                }
            }
        }
        if epic && items.is_empty() {
            if let Some(page) = shop {
                let mut matching = page.epic_sales.iter().filter(|sale| {
                    if !slug.is_empty() {
                        sale.slug
                            .trim_end_matches("/home")
                            .eq_ignore_ascii_case(slug)
                    } else {
                        steam != 0 && sale.steam == Some(steam)
                    }
                });
                if let Some(sale) = matching.next().filter(|_| matching.next().is_none()) {
                    if !exact && steam == 0 && self.region.includes(Store::Steam) {
                        steam = sale.steam.unwrap_or_default();
                    }
                    items = &sale.epic_items;
                    if slug.is_empty() {
                        slug = sale.slug.trim_end_matches("/home");
                    }
                }
            }
        }
        if self.blocked(steam, title) {
            return None;
        }
        let edition = exact && steam == 0;
        let uid = if edition {
            format!("store:epic-edition:{slug}")
        } else if !items.is_empty() {
            format!("store:epic-items:{}", items.join(","))
        } else if !slug.is_empty() && steam == 0 {
            format!("store:epic-slug:{slug}")
        } else if steam > 0 {
            format!("store:steam:{steam}")
        } else {
            format!("store:epic:{key}")
        };
        let game = model::epic_license_index(&self.games, items).or_else(|| {
            library::find_matching(&self.games, steam, title, &uid, |g| {
                if exact {
                    if edition {
                        return g.steam == 0
                            && g.epic_slug.eq_ignore_ascii_case(slug)
                            && g.accepts_offer(steam, items, slug);
                    }
                    return g.steam == steam;
                }
                g.accepts_offer(steam, items, slug)
            })
        });
        if self.rt.prefs.hidden.contains(&uid) || game.is_some_and(|i| self.hidden(&self.games[i]))
        {
            return None;
        }
        Some(ProductMatch {
            steam,
            slug,
            items,
            uid,
            game,
        })
    }

    // None excludes an invalid or hidden listing. A private game must look
    // like a public listing without any link to the user's library.
    pub(crate) fn search_game(&self, row: &library::search::Match) -> Option<Option<&Game>> {
        let found = self.match_product(
            self.rt.shop.as_ref(),
            &row.title,
            row.steam.as_ref().map_or(0, |p| p.0),
            row.epic,
            row.ambiguous,
            &row.epic_slug,
            &[],
        )?;
        Some(
            found
                .game
                .map(|i| &self.games[i])
                .filter(|game| !self.rt.prefs.private.contains(&game.uid)),
        )
    }

    pub fn open_product(&mut self, source: Product) {
        let Some(i) = self.resolve_product(source) else {
            return;
        };
        if let Some(origin) = self.studio.origin.take() {
            self.open_game(i, origin)
        } else {
            self.goto(P::Game(i))
        }
    }

    // Both the desktop page and Big Picture need the same validated product.
    pub(crate) fn resolve_product(&mut self, source: Product) -> Option<usize> {
        self.resolve_from(source, None)
    }

    pub(crate) fn resolve_from(
        &mut self,
        source: Product,
        pending: Option<&library::network::Storefront>,
    ) -> Option<usize> {
        let shop = pending.or(self.rt.shop.as_ref());
        let mut slug = String::new();
        let mut items: &[String] = &[];
        let wish_items;
        let mut image = None;
        let mut steam_price = None;
        let mut exact = false;
        let (title, steam, epic) = match source {
            Product::Steam(id) => {
                if let Some(row) = shop.and_then(|page| {
                    page.gifts
                        .iter()
                        .chain(page.listings())
                        .find(|r| r.id == id)
                }) {
                    // Charts and gifts may arrive after the Steam rows were
                    // annotated. Only an unambiguous AppID can add this route.
                    let epic = row.epic
                        || (id != 0
                            && self.region.includes(Store::Epic)
                            && shop.is_some_and(|page| {
                                page.region == self.region
                                    && page
                                        .epic_sales
                                        .iter()
                                        .filter(|sale| sale.steam == Some(id))
                                        .take(2)
                                        .count()
                                        == 1
                            }));
                    (row.name.clone(), id, epic)
                } else {
                    (
                        match self.page {
                            P::Game(i) => self.product_details(i).and_then(|d| d.related.title(id)),
                            _ => None,
                        }
                        .or_else(|| self.friend_activity_title(id))?,
                        id,
                        false,
                    )
                }
            }
            Product::Epic(n) => {
                let row = shop?.epic_sales.get(n)?;
                slug = row.slug.clone();
                items = &row.epic_items;
                image = Some(row.offer.cover);
                (row.offer.name.clone(), row.steam.unwrap_or_default(), true)
            }
            Product::Edition(i, id) => {
                let edition = self.epic_edition(i, id)?;
                slug = edition.slug.clone();
                exact = true;
                (edition.title.clone(), 0, true)
            }
            Product::Free(n) => {
                let row = shop?.epic.get(n)?;
                slug = row.url.rsplit('/').next().unwrap_or_default().into();
                items = &row.epic_items;
                image = row.image.as_ref().map(|file| {
                    art::register(
                        format!("epic-free-{slug}"),
                        [None, Some(file.clone()), None],
                    )
                });
                (row.title.clone(), row.steam, true)
            }
            Product::Wish(key) => {
                let row = self.wish_entry(key)?;
                slug = row.game.slug;
                exact = slug.contains("--");
                if matches!(key, crate::wishlist::Key::Epic(_)) {
                    wish_items = self.wish_items(key)?.to_vec();
                    items = &wish_items;
                }
                steam_price = row.price;
                image = row.art;
                (
                    row.game.title,
                    if exact { 0 } else { row.game.steam },
                    row.game.epic,
                )
            }
            Product::Search(n) => {
                let row = self.rt.results.rows.get(n)?;
                slug.clone_from(&row.epic_slug);
                exact = row.ambiguous;
                if !row.image.is_empty() && row.steam.is_none() {
                    image = Some(art::remote(
                        format!("store-{}-{}", model::normalize(&row.title), row.image),
                        [String::new(), row.image.clone(), String::new()],
                    ));
                }
                steam_price = row.steam.as_ref().map(|x| x.1.clone());
                (
                    row.title.clone(),
                    row.steam.as_ref().map_or(0, |x| x.0),
                    row.epic,
                )
            }
        };
        let ProductMatch {
            steam,
            slug,
            items,
            uid,
            game,
        } = self.match_product(shop, &title, steam, epic, exact, &slug, items)?;
        let slug = slug.to_owned();
        let i = game.unwrap_or_else(|| {
            let platform = if steam > 0 { Store::Steam } else { Store::Epic };
            let i = library::append_game(&mut self.games, steam, &title, platform, uid);
            crate::artwork::restore(&mut self.games[i], &self.rt.prefs);
            i
        });
        let g = &mut self.games[i];
        if exact && !g.owned {
            self.rt
                .matches
                .insert(g.uid.clone(), Some((steam, slug.clone())));
        }
        if epic {
            self.rt.product_epic.insert(g.uid.clone());
        }
        if g.epic_slug.is_empty() || (!slug.is_empty() && g.owns_epic_item(items)) {
            g.epic_slug = slug;
        }
        if !items.is_empty() {
            g.epic_items = items.to_vec();
        }
        if !g.owned {
            if g.steam == 0 && steam == 0 {
                g.store = Store::Epic;
            }
            if steam > 0 {
                g.steam = steam;
                if g.key == "custom" || g.key.starts_with("epic-") || g.key.starts_with("store-") {
                    g.key = art::register(format!("steam-{steam}"), Default::default());
                }
                if let Some(offer) = shop.and_then(|p| p.listings().find(|r| r.id == steam)) {
                    g.tags.clone_from(&offer.tags);
                }
            } else if g.key == "custom" {
                if let Some(key) = image {
                    g.key = key;
                }
            }
        }
        if let Some(value) = steam_price.filter(|s| steam > 0 && paid_label(s)) {
            self.rt.prices.insert((steam, self.region), Some(value));
        }
        Some(i)
    }

    // A title search can only fill a missing route in an enabled store.
    // In particular, an Epic-only profile with an exact product URL never
    // needs the title index before the user can open that URL.
    pub(crate) fn needs_counterpart(&self, game: &Game) -> bool {
        (game.steam > 0
            || game.store == Store::Epic
            || (game.store == Store::Local && self.rt.prefs.lookup_art.contains(&game.uid)))
            && !self.rt.prefs.private.contains(&game.uid)
            && !game.uid.starts_with("store:epic-edition:")
            && ((self.region.includes(Store::Steam) && game.steam == 0)
                || (self.region.includes(Store::Epic)
                    && crate::epic_product::product_slug(game.epic_slug.trim_end_matches("/home"))
                        .is_none()))
    }

    pub fn waiting_for_store(&self, i: usize) -> bool {
        let game = &self.games[i];
        if !matches!(self.rt.matches.get(&game.uid), Some(None)) || !self.needs_counterpart(game) {
            return false;
        }
        let (id, epic) = self.stores(i);
        !(id > 0 && epic)
    }
    pub(crate) fn epic_giveaway(&self, i: usize) -> Option<usize> {
        let g = self.games.get(i)?;
        let shop = self.rt.shop.as_ref().filter(|s| s.region == self.region)?;
        let now = library::now();
        shop.epic.iter().position(|row| {
            let slug = row.url.rsplit('/').next().unwrap_or_default();
            if row.ends <= now || (!g.epic_slug.is_empty() && g.epic_slug != slug) {
                return false;
            }
            if !row.epic_items.is_empty() {
                if !g.epic_items.is_empty() {
                    return g.epic_items == row.epic_items;
                }
                if g.epic_licenses().next().is_some() {
                    return g.owns_epic_item(&row.epic_items);
                }
            }
            g.matches_name(&row.title)
        })
    }

    pub(crate) fn steam_price<'a>(&'a self, id: u32, fallback: Option<&'a str>) -> &'a str {
        const UNKNOWN: &str = "Уточнить цену";
        if self.steam_terms(id).is_some() {
            return "Бесплатно";
        }
        if let Some(data) = self
            .rt
            .product_data
            .get(&id)
            .filter(|d| d.has_steam_quote())
        {
            return if paid_label(&data.price) {
                &data.price
            } else {
                UNKNOWN
            };
        }
        self.rt
            .prices
            .get(&(id, self.region))
            .and_then(|v| v.as_deref())
            .filter(|v| paid_label(v))
            .or_else(|| fallback.filter(|v| paid_label(v)))
            .unwrap_or(UNKNOWN)
    }

    pub fn product_prices(&self, i: usize) -> Vec<(&'static str, String)> {
        let mut prices = Vec::new();
        let (id, epic) = self.stores(i);
        let shop = self.rt.shop.as_ref().filter(|s| s.region == self.region);
        if id > 0 {
            let value =
                shop.and_then(|p| p.listings().find(|o| o.id == id).map(|o| o.cost.as_str()));
            prices.push(("Steam", self.steam_price(id, value).into()));
        }
        if epic {
            let value = if self.epic_giveaway(i).is_some() {
                "Бесплатно"
            } else {
                self.game_epic_price(i).unwrap_or("Уточнить цену")
            };
            prices.push(("Epic Games", value.into()));
        }
        prices
    }
}

#[derive(Default)]
pub struct Rates {
    stamp: u64,
    values: std::collections::HashMap<String, f64>,
}
impl Rates {
    pub fn fresh(&self) -> bool {
        self.stamp > 0
            && self.stamp <= library::now() + 300
            && library::now().saturating_sub(self.stamp) < 172800
    }
    pub fn load() -> Option<Self> {
        let v: serde_json::Value =
            serde_json::from_slice(&native::fetch("open.er-api.com", "/v6/latest/USD", false)?)
                .ok()?;
        if v["base_code"] != "USD" || v["result"] != "success" {
            return None;
        }
        let r = Self {
            stamp: v["time_last_update_unix"].as_u64()?,
            values: serde_json::from_value(v["rates"].clone()).ok()?,
        };
        r.fresh().then_some(r)
    }
    fn amount(&self, s: &str, market: Option<&str>) -> Option<(String, f64)> {
        let s = s.rsplit(['·', '%']).next()?.trim().to_uppercase();
        if s == "БЕСПЛАТНО" || s == "FREE" {
            return Some(("USD".into(), 0.));
        }
        // Check the whole marker. "CA$" contains "A$", and a bare "$"
        // belongs to the individual store's market, not the Windows locale.
        let unit: String = s
            .chars()
            .filter(|c| !c.is_ascii_digit() && !c.is_whitespace() && !matches!(c, '.' | ','))
            .collect();
        let code = match unit.as_str() {
            "₴" | "ГРН" | "UAH" => "UAH",
            "€" | "EUR" => "EUR",
            "£" | "GBP" => "GBP",
            "₸" | "KZT" => "KZT",
            "₽" | "РУБ" | "RUB" => "RUB",
            "R$" | "BRL" => "BRL",
            "CDN$" | "CA$" | "CAD" => "CAD",
            "A$" | "AU$" | "AUD" => "AUD",
            "NZ$" | "NZD" => "NZD",
            "US$" | "USD" => "USD",
            "$" => match market? {
                "us" => "USD",
                "ca" => "CAD",
                "au" => "AUD",
                "nz" => "NZD",
                _ => return None,
            },
            "¥" | "￥" => match market? {
                "jp" => "JPY",
                "cn" => "CNY",
                _ => return None,
            },
            "₺" | "TRY" => "TRY",
            "ZŁ" | "PLN" => "PLN",
            "₹" | "INR" => "INR",
            "₩" | "KRW" => "KRW",
            "CNY" | "JPY" => &unit,
            iso if iso.len() == 3 && self.values.contains_key(iso) => iso,
            _ => return None,
        };
        let number = s.trim_matches(|c: char| !c.is_ascii_digit());
        if number
            .chars()
            .any(|c| !c.is_ascii_digit() && !c.is_whitespace() && !matches!(c, '.' | ','))
        {
            return None;
        }
        let mut digits = number
            .chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
            .collect::<String>();
        if let Some(i) = digits.rfind(['.', ',']).filter(|i| digits.len() - i <= 3) {
            digits = format!(
                "{}.{}",
                digits[..i].replace([',', '.'], ""),
                &digits[i + 1..]
            )
        } else {
            digits = digits.replace([',', '.'], "")
        }
        let value = digits.parse::<f64>().ok()?;
        (value.is_finite() && value > 0.).then(|| (code.into(), value))
    }
    // A cached catalog row keeps a stable seller until the next catalog
    // refresh. Never depend on asynchronously changing exchange rates here.
    pub(crate) fn catalog_order(
        steam: &str,
        epic: &str,
        region: library::Region,
    ) -> Option<std::cmp::Ordering> {
        let (a, b) = region.confirmed_markets();
        let local = Self::default();
        let (currency, x) = local.amount(steam, a)?;
        let (other, y) = local.amount(epic, b)?;
        (currency == other).then(|| x.total_cmp(&y))
    }

    pub fn compare(
        &self,
        prices: &[(&str, String)],
        region: library::Region,
    ) -> (Option<usize>, Vec<Option<f64>>) {
        let (steam, epic) = region.confirmed_markets();
        let local = prices
            .iter()
            .map(|(store, p)| {
                self.amount(
                    p,
                    match *store {
                        "Steam" | "steam" => steam,
                        "Epic Games" | "epic" => epic,
                        _ => None,
                    },
                )
            })
            .collect::<Vec<_>>();
        let usd = local
            .iter()
            .map(|price| {
                let (code, n) = price.as_ref()?;
                if code == "USD" {
                    Some(*n)
                } else {
                    let rate = self.values.get(code)?;
                    (self.fresh() && *rate > 0.).then_some(n / rate)
                }
            })
            .collect::<Vec<_>>();
        let best = if prices.len() != 2 {
            None
        } else if let [Some((a, x)), Some((b, y))] = local.as_slice() {
            let pair = if a == b {
                Some((*x, *y))
            } else {
                usd[0].zip(usd[1])
            };
            pair.and_then(|(x, y)| ((x - y).abs() >= 0.005).then_some(usize::from(y < x)))
                .or_else(|| {
                    if x != y && (*x == 0. || *y == 0.) {
                        Some(usize::from(*y == 0.))
                    } else {
                        None
                    }
                })
        } else {
            usd.iter().position(|v| *v == Some(0.))
        };
        (best, usd)
    }
}
#[core::prelude::v1::test]
fn regional_pair_never_confuses_bare_dollars_or_overlapping_suffixes() {
    use std::cmp::Ordering::*;
    let order = |a, b, cc| Rates::catalog_order(a, b, library::Region::test_market(cc));
    assert_eq!(order("$10", "9.99 USD", "us"), Some(Greater));
    assert_eq!(order("$10", "9.99 USD", "ca"), None);
    assert_eq!(order("CA$10", "A$6", "au"), None);
    assert_eq!(order("CDN$10", "$10", "ca"), Some(Equal));
    assert_eq!(order("1.234,59 €", "EUR 1,234.60", "de"), Some(Less));
    assert_eq!(order("499,90 руб.", "₽ 499.90", "ru"), Some(Equal));
    assert_eq!(order("₴ 125", "Пробная версия 7 дней", "ua"), None);
    assert_eq!(order("¥ 100", "100 JPY", "cn"), None);
    assert_eq!(
        Rates::catalog_order("$6", "$10", library::Region::default()),
        None
    );
}

#[core::prelude::v1::test]
fn local_prices_only_compare_when_known() {
    let mut r = Rates::default();
    let best = |r: &Rates, a: &str, b: &str| {
        r.compare(
            &[("Steam", a.into()), ("Epic Games", b.into())],
            library::Region::test_market("us"),
        )
        .0
    };
    assert_eq!(best(&r, "674 ₴", "$15"), None);
    assert_eq!(best(&r, "Уточнить цену", "Бесплатно"), Some(1));
    assert_eq!(best(&r, "₴ 674", "674,00 ₴"), None);
    r.stamp = library::now();
    r.values.insert("UAH".into(), 45.);
    assert_eq!(best(&r, "-50% · 674 ₴", "$15"), Some(0));
    assert_eq!(best(&r, "1 890 ₴", "14.99 USD"), Some(1));
    assert_eq!(best(&r, "0 ₴", "14.99 USD"), None);
}
