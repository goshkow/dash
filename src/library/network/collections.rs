//! Public regional charts. Steam Query returns the catalog items alongside
//! the rankings, so only missing IDs need a second request to StoreBrowse.
use super::*;
use crate::model::{normalize, recommendation_key};
use serde_json::json;
use std::collections::HashSet;

#[derive(Clone, Copy)]
enum Shelf {
    Sellers,
    Soon,
    Recent,
    Discounts,
    Free,
}

impl Shelf {
    fn query(self, cc: &str, at: u64, start: usize) -> String {
        let mut filters = json!({
            "type_filters":{"include_games":true},
            "platform_filter":{"include_windows":true},
            "content_descriptors_excluded":[3,4]
        });
        if matches!(self, Self::Soon) {
            filters["coming_soon_only"] = json!(true);
        } else {
            filters["released_only"] = json!(true);
        }
        match self {
            Self::Recent => {
                let bucket = at / 7200 * 7200;
                filters["release_date_filter"] = json!({
                    "release_date_type":1,
                    "start_date":bucket.saturating_sub(45 * 86400),
                    "end_date":bucket + 7200
                });
            }
            Self::Free => filters["price_filters"] = json!({"only_free_items":true}),
            Self::Discounts => filters["price_filters"] = json!({"min_discount_percent":1}),
            Self::Sellers | Self::Soon => {}
        }
        let count = if matches!(self, Self::Discounts) {
            168
        } else {
            100
        };
        let input = json!({
            "context":{"language":"russian","country_code":cc.to_ascii_uppercase()},
            "query":{"start":start,"count":count,"sort":10,"filters":filters},
            "data_request":{"include_assets":true,"include_basic_info":true,"include_release":true,
                "include_tag_count":8,"include_all_purchase_options":true}
        });
        let query =
            url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
        format!("/IStoreQueryService/Query/v1/?input_json={query}")
    }

    fn page(self, cc: &str, start: usize) -> Option<Vec<Value>> {
        let mut data = storefront_get("api.steampowered.com", &self.query(cc, now(), start))?;
        let response = &mut data["response"];
        if response["metadata"]["start"].as_u64().unwrap_or(0) != start as u64 {
            return None;
        }
        if response["metadata"]["count"] == 0 {
            return Some(vec![]);
        }
        response["store_items"].as_array_mut().map(std::mem::take)
    }

    fn fetch(self, cc: &str) -> Vec<Value> {
        self.page(cc, 0).unwrap_or_default()
    }
}

fn app_id(v: &Value) -> Option<u32> {
    let id = u32::try_from(v["appid"].as_u64()?).ok()?;
    (!matches!(id, 0 | u32::MAX)).then_some(id)
}

fn most_played(data: &Value) -> Vec<u32> {
    let mut entries: Vec<_> = data["response"]["ranks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["rank"].as_u64().filter(|n| *n > 0)?, app_id(row)?)))
        .collect();
    entries.sort_unstable();
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .map(|(_, id)| id)
        .filter(|id| seen.insert(*id))
        .take(100)
        .collect()
}

#[derive(Default)]
pub(super) struct Charts {
    next: usize,
    sellers: Vec<u32>,
    soon: Vec<u32>,
    recent: Vec<u32>,
    discounts: Vec<u32>,
    free: Vec<u32>,
    played: Vec<u32>,
    assets: HashMap<u32, Value>,
}

impl Charts {
    #[cfg(test)]
    pub(super) fn from_assets(assets: HashMap<u32, Value>) -> Self {
        Self {
            assets,
            ..Self::default()
        }
    }

    fn insert(&mut self, shelf: Shelf, rows: Vec<Value>) {
        if matches!(shelf, Shelf::Sellers) {
            self.next = rows.len();
        }
        let ids = match shelf {
            Shelf::Sellers => &mut self.sellers,
            Shelf::Soon => &mut self.soon,
            Shelf::Recent => &mut self.recent,
            Shelf::Discounts => &mut self.discounts,
            Shelf::Free => &mut self.free,
        };
        for row in rows {
            if let Some(id) = app_id(&row) {
                ids.push(id);
                self.assets.entry(id).or_insert(row);
            }
        }
    }

    pub(super) fn load(cc: &str) -> Self {
        // Bound the number of simultaneous queries, including during a cold launch.
        std::thread::scope(|scope| {
            let first = scope.spawn(|| (Shelf::Sellers.fetch(cc), Shelf::Soon.fetch(cc)));
            let second = scope.spawn(|| (Shelf::Recent.fetch(cc), Shelf::Free.fetch(cc)));
            let mut charts = Self {
                played: storefront_get(
                    "api.steampowered.com",
                    "/ISteamChartsService/GetMostPlayedGames/v1/",
                )
                .as_ref()
                .map(most_played)
                .unwrap_or_default(),
                ..Self::default()
            };
            charts.insert(Shelf::Discounts, Shelf::Discounts.fetch(cc));
            let (sellers, soon) = first.join().unwrap_or_default();
            let (recent, free) = second.join().unwrap_or_default();
            charts.insert(Shelf::Sellers, sellers);
            charts.insert(Shelf::Soon, soon);
            charts.insert(Shelf::Recent, recent);
            charts.insert(Shelf::Free, free);
            charts
        })
    }

    fn fill_missing(&mut self, cc: &str, ids: impl Iterator<Item = u32>) {
        let mut seen = HashSet::new();
        let ids: Vec<_> = ids
            .chain(self.played.iter().copied())
            .filter(|&id| id > 0 && !self.assets.contains_key(&id) && seen.insert(id))
            .collect();
        for batch in ids.chunks(108) {
            std::thread::scope(|scope| {
                let jobs: Vec<_> = batch
                    .chunks(36)
                    .map(|chunk| scope.spawn(move || browse_items(chunk, cc)))
                    .collect();
                for job in jobs {
                    for row in job.join().unwrap_or_default() {
                        if let Some(id) = app_id(&row) {
                            self.assets.insert(id, row);
                        }
                    }
                }
            });
        }
    }
}

fn tags(v: &Value) -> impl Iterator<Item = u32> + '_ {
    v["tagids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| u32::try_from(n.as_u64()?).ok())
}

fn upcoming(v: &Value, at: u64) -> bool {
    v["is_coming_soon"] == true
        || v["release"]["is_coming_soon"] == true
        || v["release"]["steam_release_date"]
            .as_u64()
            .is_some_and(|t| t > at)
}

fn offer(
    id: u32,
    v: &Value,
    cc: &str,
    terms: &mut SteamTerms,
    originals: &mut HashMap<u32, String>,
) -> Option<Offer> {
    let name = text(&v["name"]).trim();
    if app_id(v) != Some(id)
        || v["visible"] != true
        || v["type"] != 0
        || v["item_type"] != 0
        || v["parent_appid"].as_u64().unwrap_or_default() != 0
        || v["is_demo"] == true
        || v["is_playtest"] == true
        || name.is_empty()
        || hardware(name)
        || v["content_descriptorids"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|d| *d == 3 || *d == 4)
    {
        return None;
    }
    let image = card_image(v)?;
    let (cost, sale) = catalog_price(id, v, cc, terms)
        .or_else(|| upcoming(v, now()).then(|| ("Скоро".into(), 0)))?;
    if let Some(price) =
        steam_prices::original(cc, v, sale, terms.get(&id)).filter(|price| *price != cost)
    {
        originals.insert(id, price);
    }
    art::remember_steam_icon(id, text(&v["assets"]["community_icon"]));
    let poster = register_art(v, id);
    Some(Offer {
        id,
        name: name.into(),
        cost,
        sale,
        intro: one_line(text(&v["basic_info"]["short_description"])),
        tags: tags(v).collect(),
        poster,
        epic: false,
        cover: art::remote(format!("deal-{id}"), [String::new(), image, String::new()]),
    })
}

fn distinct(rows: impl Iterator<Item = Offer>) -> Vec<Offer> {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    rows.filter(|o| ids.insert(o.id) && names.insert(recommendation_key(&o.name)))
        .collect()
}

pub fn more_games(
    region: Region,
    start: usize,
) -> Option<(Vec<Offer>, usize, SteamTerms, HashMap<u32, String>)> {
    if !region.includes(Store::Steam) {
        return Some((vec![], start, SteamTerms::new(), HashMap::new()));
    }
    let cc = region.steam();
    let items = Shelf::Sellers.page(cc, start)?;
    let epic = if region.includes(Store::Epic) {
        search::catalog_keys()
    } else {
        Default::default()
    };
    let mut terms = SteamTerms::new();
    let mut originals = HashMap::new();
    let mut ids = HashSet::new();
    let at = now();
    let rows = distinct(items.iter().filter(|v| !upcoming(v, at)).filter_map(|v| {
        let id = app_id(v)?;
        if ids.contains(&id) {
            return None;
        }
        let mut card = offer(id, v, cc, &mut terms, &mut originals)?;
        ids.insert(id);
        card.epic = epic.contains(&normalize(&card.name));
        Some(card)
    }));
    Some((rows, start.checked_add(items.len())?, terms, originals))
}

// Epic's collection pages are rendered by JavaScript. Their ranked offer
// lists and collection links are present in the regional storefront layout.
fn epic_collection(module: &Value) -> &str {
    let path = text(&module["link"]["src"])
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    path.trim_matches('/')
        .strip_prefix("collection/")
        .unwrap_or_else(|| match text(&module["id"]) {
            "most-popular" => "most-popular",
            "module-content/most-played" => "most-played",
            "blade-trending" => "trending",
            "module-content/list-top-free-to-play" => "top-free-to-play",
            _ => "",
        })
}

impl Storefront {
    pub(super) fn rank_epic_collections(&mut self, sections: &[&Value]) {
        let valid: HashMap<_, _> = self
            .epic_sales
            .iter()
            .map(|row| (normalize(&row.offer.name), &row.offer))
            .collect();
        let mut names = HashSet::new();
        let mut free_names = HashSet::new();
        for collection in [
            "most-popular",
            "most-played",
            "trending",
            "top-free-to-play",
        ] {
            let free = collection == "top-free-to-play";
            let (ranks, seen) = if free {
                (&mut self.epic_free_rank, &mut free_names)
            } else {
                (&mut self.epic_played, &mut names)
            };
            for m in sections.iter().filter(|m| epic_collection(m) == collection) {
                for entry in m["offers"].as_array().into_iter().flatten() {
                    let key = normalize(text(&entry["offer"]["title"]));
                    let Some(o) = valid.get(&key) else { continue };
                    if self.epic_sections.get(&key).is_some_and(|r| r[1].is_some())
                        || free && (o.sale != 0 || o.cost != "Бесплатно")
                        || !seen.insert(recommendation_key(&o.name))
                    {
                        continue;
                    }
                    ranks.insert(key, ranks.len());
                }
            }
        }
    }

    pub(super) fn enrich(
        &mut self,
        cc: &str,
        interests: &[(u32, i32)],
        recommended: &[u32],
        mut charts: Charts,
    ) {
        charts.fill_missing(
            cc,
            self.listings()
                .map(|o| o.id)
                .chain(interests.iter().map(|p| p.0))
                .chain(recommended.iter().copied()),
        );
        for &(id, weight) in interests {
            if let Some(item) = charts.assets.get(&id) {
                for tag in tags(item) {
                    *self.affinity.entry(tag).or_default() += weight;
                }
            }
        }
        let epic = if self.region.includes(Store::Epic) {
            search::catalog_keys()
        } else {
            Default::default()
        };
        self.apply_charts(cc, &charts, recommended, &epic);
    }

    pub(super) fn apply_charts(
        &mut self,
        cc: &str,
        charts: &Charts,
        recommended: &[u32],
        epic: &HashSet<String>,
    ) {
        let at = now();
        self.catalog_start = charts.next;
        self.release_dates.clear();
        let mut cards = HashMap::new();
        let mut soon = HashSet::new();
        let ids = self
            .listings()
            .map(|o| o.id)
            .chain(
                charts
                    .sellers
                    .iter()
                    .chain(&charts.soon)
                    .chain(&charts.recent)
                    .chain(&charts.discounts)
                    .chain(&charts.free)
                    .chain(&charts.played)
                    .chain(recommended.iter().take(32))
                    .copied(),
            )
            .collect::<HashSet<_>>();
        for id in ids {
            let Some(v) = charts.assets.get(&id) else {
                continue;
            };
            self.steam_original.remove(&id);
            let Some(mut item) = offer(id, v, cc, &mut self.gift_terms, &mut self.steam_original)
            else {
                continue;
            };
            if upcoming(v, at) {
                soon.insert(id);
            } else if let Some(first) = original_launch(&v["release"]) {
                self.release_dates.insert(id, first);
            }
            item.epic = epic.contains(&normalize(&item.name));
            cards.insert(id, item);
        }
        // Keep the quick preview as a fallback if a regional query failed.
        for (group, ids, coming) in [
            (&mut self.offers, &[][..], false),
            (&mut self.best, charts.sellers.as_slice(), false),
            (&mut self.new, charts.recent.as_slice(), false),
            (&mut self.coming, charts.soon.as_slice(), true),
        ] {
            let ranked = ids.iter().filter_map(|id| cards.get(id)).cloned();
            let previous = std::mem::take(group).into_iter().filter_map(|o| {
                if charts.assets.contains_key(&o.id) {
                    cards.get(&o.id).cloned()
                } else {
                    Some(o)
                }
            });
            *group =
                distinct(ranked.chain(previous).filter(|o| {
                    !charts.assets.contains_key(&o.id) || soon.contains(&o.id) == coming
                }));
        }
        let released = |id: &u32| cards.contains_key(id) && !soon.contains(id);
        self.sale = distinct(
            charts
                .discounts
                .iter()
                .filter(|id| released(id))
                .filter_map(|id| cards.get(id))
                .filter(|o| (1..100).contains(&o.sale))
                .cloned(),
        );
        self.popular = self
            .sale
            .iter()
            .enumerate()
            .map(|(i, o)| (o.id, i))
            .collect();
        let mut known: HashSet<_> = self.listings().map(|o| o.id).collect();
        for (ids, ranks, free_only) in [
            (
                &recommended[..recommended.len().min(32)],
                &mut self.steam_ranks,
                false,
            ),
            (charts.played.as_slice(), &mut self.played, false),
            (charts.free.as_slice(), &mut self.free_rank, true),
        ] {
            let mut names = HashSet::new();
            for (rank, id) in ids.iter().enumerate().filter(|(_, id)| released(id)) {
                let o = &cards[id];
                if free_only
                    && self.gift_terms.get(id) != Some(&crate::free_license::Offer::FreeGame)
                {
                    continue;
                }
                if !names.insert(recommendation_key(&o.name)) {
                    continue;
                }
                ranks.entry(*id).or_insert(rank);
                if known.insert(*id) {
                    self.recommended.push(o.clone());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u32, title: &str) -> Value {
        json!({
            "id":id,"appid":id,"name":title,"success":1,"visible":true,
            "item_type":0,"type":0,"release":{"steam_release_date":1},
            "assets":{"asset_url_format":"steam/apps/1/${FILENAME}","main_capsule":"wide.jpg","library_capsule":"cover.jpg"},
            "tagids":[19,122],"basic_info":{"short_description":"Short<br/>story"},
            "best_purchase_option":{"currency_code":"UAH","original_price_in_cents":"59900",
                "final_price_in_cents":"41930","discount_pct":30}
        })
    }

    #[test]
    fn steam_queries_are_regional_and_paged_in_the_same_order() {
        let query = |kind: Shelf, start| {
            let path = kind.query("ua", 1_800_000_000, start);
            let encoded = path.split_once('?').unwrap().1;
            let (_, decoded) = url::form_urlencoded::parse(encoded.as_bytes())
                .next()
                .unwrap();
            serde_json::from_str::<Value>(&decoded).unwrap()
        };
        let mut first = query(Shelf::Sellers, 0);
        assert_eq!(first["context"]["country_code"], "UA");
        assert_eq!(first["query"]["filters"]["released_only"], true);
        first["query"]["start"] = first["query"]["count"].clone();
        assert_eq!(first, query(Shelf::Sellers, 100));
        let free = query(Shelf::Free, 0);
        assert_eq!(
            free["query"]["filters"]["price_filters"]["only_free_items"],
            true
        );
        let soon = query(Shelf::Soon, 0);
        assert_eq!(soon["query"]["filters"]["coming_soon_only"], true);
        assert!(soon["query"]["filters"]["released_only"].is_null());
        assert_eq!(
            Shelf::Recent.query("ua", 7200, 0),
            Shelf::Recent.query("ua", 7300, 0)
        );
    }

    #[test]
    fn regional_games_keep_original_launch_without_major_chart_or_review_threshold() {
        let at = now();
        let mut game = card(1, "Orbit");
        game["release"] = json!({"steam_release_date":at - 300, "original_release_date":at - 600});
        let mut early = card(2, "Early");
        early["release"]["is_early_access"] = json!(true);
        let mut later = card(3, "Later");
        later["release"]["steam_release_date"] = json!(at + 86_400);
        let mut missing = card(4, "Unknown");
        missing["release"] = Value::Null;
        let mut relisted = card(5, "Out of early access");
        relisted["release"]["release_from_early_access_date"] = json!(at - 300);
        let mut charts = Charts::default();
        charts.insert(Shelf::Recent, vec![game, early, later, missing, relisted]);
        let mut page = Storefront::default();
        page.apply_charts("ua", &charts, &[], &HashSet::new());
        assert!(page.chart.is_empty());
        assert_eq!(page.release_dates, HashMap::from([(1, at - 600)]));
        assert_eq!(page.new[0].id, 1);
    }

    #[test]
    fn chart_replacements_drop_the_preview_discount_and_paged_offers_keep_exact_prices() {
        let mut row = card(1, "Orbit");
        let mut originals = HashMap::new();
        let item = offer(1, &row, "ua", &mut SteamTerms::new(), &mut originals).unwrap();
        assert_eq!(item.cost, "419,30 ₴");
        assert_eq!(originals[&1], "599 ₴");
        let mut page = Storefront {
            steam_original: originals,
            best: vec![item],
            ..Default::default()
        };
        row["best_purchase_option"] = json!({
            "currency_code":"UAH","final_price_in_cents":"59900"
        });
        let mut charts = Charts::default();
        charts.insert(Shelf::Sellers, vec![row]);
        page.apply_charts("ua", &charts, &[], &HashSet::new());
        assert_eq!(page.best[0].cost, "599 ₴");
        assert_eq!(page.best[0].sale, 0);
        assert!(page.steam_original.is_empty());
    }

    #[test]
    fn steam_charts_skip_missing_paid_placeholder_duplicates_and_unavailable_games() {
        let played = most_played(&json!({"response":{"ranks":[
            {"appid":2,"rank":3},{"appid":1,"rank":1},{"appid":1,"rank":2},
            {"appid":0,"rank":4},{"appid":5,"rank":5},{"appid":7,"rank":0},
            {"appid":4294967296u64,"rank":6},{"appid":3,"rank":7},{"appid":6,"rank":8}
        ]}}));
        assert_eq!(played, [1, 2, 5, 3, 6]);
        let mut charts = Charts {
            played,
            ..Default::default()
        };
        let sale = card(1, "Orbit");
        let mut free = card(2, "Clouds");
        free["is_free"] = json!(true);
        free["best_purchase_option"] = Value::Null;
        let mut unknown = card(3, "Missing");
        unknown["best_purchase_option"] = Value::Null;
        let mut wrong_market = card(4, "Foreign");
        wrong_market["best_purchase_option"]["currency_code"] = json!("EUR");
        let mut unavailable = card(5, "Blocked");
        unavailable["visible"] = json!(false);
        let mut coming = card(6, "Preorder");
        coming["release"]["is_coming_soon"] = json!(true);
        coming["best_purchase_option"] = Value::Null;
        charts.insert(
            Shelf::Sellers,
            vec![
                sale.clone(),
                unavailable,
                wrong_market,
                card(7, "Orbit Deluxe Edition"),
            ],
        );
        charts.insert(Shelf::Free, vec![free.clone(), free, unknown, sale.clone()]);
        charts.insert(Shelf::Discounts, vec![sale.clone(), sale]);
        charts.insert(Shelf::Soon, vec![coming]);
        let mut page = Storefront::default();
        page.apply_charts("ua", &charts, &[], &HashSet::from(["orbit".to_owned()]));
        assert_eq!(page.catalog_start, 4);
        assert_eq!(page.best.len(), 1);
        assert_eq!(page.sale.len(), 1);
        assert_eq!(page.best[0].cost, "419,30 ₴");
        assert_eq!(page.steam_original[&1], "599 ₴");
        assert!(page.best[0].poster.is_some() && page.best[0].epic);
        assert_eq!(page.best[0].intro, "Short story");
        assert_eq!(page.played, HashMap::from([(1, 0), (2, 1)]));
        assert_eq!(page.free_rank, HashMap::from([(2, 0)]));
        assert_eq!(page.coming[0].cost, "Скоро");
        assert!(page.steam_ranks.is_empty());
        assert_eq!(page.recommended.len(), 1);
        assert_eq!(page.recommended[0].cost, "Бесплатно");
    }

    #[test]
    fn epic_collection_links_keep_public_ranks_separate_from_personal_games() {
        let offer = |title: &str, price: u32| {
            json!({"offer":{
                "id":title,"title":title,"offerType":"BASE_GAME","status":"ACTIVE",
                "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}],
                "price":{"totalPrice":{"currencyCode":"UAH","originalPrice":price*2,"discountPrice":price,
                    "fmtPrice":{"originalPrice":"8 ₴","discountPrice":"4 ₴"}}}
            }})
        };
        let mut blocked = offer("Blocked", 400);
        blocked["offer"]["countriesBlacklist"] = json!(["UA"]);
        let mut unknown = offer("Missing", 0);
        unknown["offer"]["price"]["totalPrice"]["originalPrice"] = Value::Null;
        let free = offer("Free game", 0);
        let soon = offer("Soon", 0);
        let sold = offer("Popular", 400);
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"modules":[
                {"id":"module-content/most-played","offers":[offer("Played",400),sold.clone()]},
                {"id":"module-content/list-coming-soon","offers":[soon.clone()]},
                {"id":"module-content/list-top-free-to-play","offers":[free.clone(),unknown,soon,blocked,sold.clone()]}
            ]},
            {"link":{"src":"/collection/most-popular?start=0"},"offers":[sold.clone(),sold,free]},
            {"id":"blade-trending","offers":[offer("Rising",400)]}
        ]}}}});
        let mut page = Storefront::default();
        page.region.apply_market(&json!({"epic":"ua"}));
        page.epic_promos(&data, &HashMap::new());
        assert_eq!(page.epic_played["popular"], 0);
        assert_eq!(page.epic_played["freegame"], 1);
        assert_eq!(page.epic_played["played"], 2);
        assert_eq!(page.epic_played["rising"], 3);
        assert_eq!(
            page.epic_free_rank,
            HashMap::from([("freegame".to_owned(), 0)])
        );
        assert_eq!(page.epic_original["popular"], "8 ₴");
        assert_eq!(page.epic_sales.len(), 5);
        assert_eq!(
            page.epic_sales
                .iter()
                .find(|r| r.offer.name == "Soon")
                .unwrap()
                .offer
                .cost,
            "Скоро"
        );
        assert!(page.epic_reasons.is_empty());
    }

    #[test]
    #[ignore = "Public anonymous regional Steam and Epic catalogs"]
    fn regional_public_collections() {
        let mut page = Storefront::default();
        page.region.apply_market(&json!({"epic":"ua","steam":"ua"}));
        let mut charts = Charts::load("ua");
        charts.fill_missing("ua", std::iter::empty());
        page.apply_charts("ua", &charts, &[], &HashSet::new());
        let layout = storefront_get(
            "store-site-backend-static.ak.epicgames.com",
            "/storefrontLayout?locale=ru&country=UA",
        )
        .unwrap();
        page.epic_promos(&layout, &HashMap::new());
        println!("Steam sellers {}, recent {}, soon {}, deals {}, played {}, free {}, Epic games {}, popular {}, free {}",
            page.best.len(), page.new.len(), page.coming.len(), page.sale.len(), page.played.len(), page.free_rank.len(),
            page.epic_sales.len(), page.epic_played.len(), page.epic_free_rank.len());
        for rows in [&page.best, &page.new, &page.coming, &page.sale] {
            assert!(rows.len() > 20);
            assert_eq!(
                rows.iter()
                    .map(|o| recommendation_key(&o.name))
                    .collect::<HashSet<_>>()
                    .len(),
                rows.len()
            );
        }
        assert!(page.played.len() > 20 && page.free_rank.len() > 20);
        assert!(!page.epic_played.is_empty() && !page.epic_free_rank.is_empty());
        assert!(!page.steam_original.is_empty() && !page.epic_original.is_empty());
    }
}
