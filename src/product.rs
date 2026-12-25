//! Resolve one clicked store entry to a DASH detail page. This never grants a
//! license, adds a launch target, or asks a platform to activate a window.
use super::*;

impl Launcher {
    pub fn open_product(&mut self, source: Product) {
        let shop = self.rt.shop.as_ref();
        let mut slug = String::new();
        let mut image = None;
        let mut steam_price = None;
        let (title, mut steam, epic) = match source {
            Product::Steam(id) => {
                let Some(row) =
                    shop.and_then(|p| p.gifts.iter().chain(p.listings()).find(|r| r.id == id))
                else {
                    return;
                };
                (row.name.clone(), id, row.epic)
            }
            Product::Epic(n) => {
                let Some(row) = shop.and_then(|p| p.epic_sales.get(n)) else {
                    return;
                };
                slug = row.slug.clone();
                image = Some(row.offer.cover);
                (row.offer.name.clone(), row.steam.unwrap_or_default(), true)
            }
            Product::Free(n) => {
                let Some(row) = shop.and_then(|p| p.epic.get(n)) else {
                    return;
                };
                slug = row.url.rsplit('/').next().unwrap_or_default().into();
                image = row.image.as_ref().map(|file| {
                    art::register(
                        format!("epic-free-{slug}"),
                        [None, Some(file.clone()), None],
                    )
                });
                (row.title.clone(), row.steam, true)
            }
            Product::Search(n) => {
                let Some(row) = self.rt.results.rows.get(n) else {
                    return;
                };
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
        let key = model::normalize(&title);
        if key.is_empty() {
            return;
        }
        if steam == 0 {
            if let Some(row) =
                shop.and_then(|p| p.listings().find(|r| model::normalize(&r.name) == key))
            {
                steam = row.id;
            }
        }
        if self.blocked(steam, &title) {
            return;
        }
        let platform = if steam > 0 { Store::Steam } else { Store::Epic };
        let uid = if steam > 0 {
            format!("store:steam:{steam}")
        } else {
            format!("store:epic:{key}")
        };
        let i = library::index(&mut self.games, steam, &title, platform, uid);
        if self.hidden(&self.games[i]) {
            return;
        }
        let g = &mut self.games[i];
        if epic {
            self.rt.product_epic.insert(g.uid.clone());
        }
        if g.epic_slug.is_empty() {
            g.epic_slug = slug;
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
        if let Some(value) = steam_price.filter(|s| !s.is_empty() && s != "В Steam" && steam > 0) {
            self.rt.prices.insert((steam, self.region), Some(value));
        }
        if let Some(origin) = self.studio.origin.take() {
            self.open_game(i, origin)
        } else {
            self.goto(P::Game(i))
        }
    }

    pub fn waiting_for_store(&self, i: usize) -> bool {
        let (id, epic) = self.stores(i);
        !(id > 0 && epic)
            && self
                .rt
                .matches
                .get(&self.games[i].uid)
                .is_some_and(Option::is_none)
    }
    pub fn product_prices(&self, i: usize) -> Vec<(&'static str, String)> {
        let mut prices = Vec::new();
        let g = &self.games[i];
        let (id, epic) = self.stores(i);
        let shop = self.rt.shop.as_ref().filter(|s| s.region == self.region);
        if id > 0 {
            let value = self
                .rt
                .prices
                .get(&(id, self.region))
                .and_then(|v| v.as_deref())
                .or_else(|| {
                    shop.and_then(|p| p.listings().find(|o| o.id == id).map(|o| o.cost.as_str()))
                });
            prices.push((
                "Steam",
                value
                    .filter(|v| !v.is_empty())
                    .unwrap_or("Уточнить цену")
                    .into(),
            ));
        }
        if epic {
            let free = shop.is_some_and(|p| {
                p.epic
                    .iter()
                    .any(|o| o.ends > library::now() && g.matches_name(&o.title))
            });
            let value = if free {
                "Бесплатно"
            } else {
                self.epic_price(&g.title).unwrap_or("Уточнить цену")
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
    fn amount(&self, s: &str) -> Option<(String, f64)> {
        let s = s.rsplit(['·', '%']).next()?.trim().to_uppercase();
        if s == "БЕСПЛАТНО" || s == "FREE" {
            return Some(("USD".into(), 0.));
        }
        let code = s
            .split(|c: char| !c.is_ascii_alphabetic())
            .find(|a| {
                a.len() == 3
                    && (self.values.contains_key(*a) || matches!(*a, "USD" | "UAH" | "EUR" | "GBP"))
            })
            .or_else(|| {
                [
                    ("₴", "UAH"),
                    ("ГРН", "UAH"),
                    ("€", "EUR"),
                    ("£", "GBP"),
                    ("₸", "KZT"),
                    ("₽", "RUB"),
                    ("R$", "BRL"),
                    ("CDN$", "CAD"),
                    ("A$", "AUD"),
                    ("US$", "USD"),
                    ("¥", "JPY"),
                    ("₺", "TRY"),
                    ("ZŁ", "PLN"),
                    ("₹", "INR"),
                    ("₩", "KRW"),
                ]
                .into_iter()
                .find(|(symbol, _)| s.contains(symbol))
                .map(|(_, code)| code)
            })
            .or_else(|| {
                (s.contains('$') && !s.chars().any(|c| c.is_alphabetic())).then_some("USD")
            })?;
        let mut digits = s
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
    pub fn compare(&self, prices: &[(&str, String)]) -> (Option<usize>, Vec<Option<f64>>) {
        let local = prices
            .iter()
            .map(|(_, p)| self.amount(p))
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
fn local_prices_only_compare_when_known() {
    let mut r = Rates::default();
    let best = |r: &Rates, a: &str, b: &str| {
        r.compare(&[("Steam", a.into()), ("Epic Games", b.into())])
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
