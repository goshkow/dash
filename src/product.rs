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
                (row.title.clone(), 0, true)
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
        self.goto(P::Game(i));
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
