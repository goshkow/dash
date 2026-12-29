//! Preview-only catalog. Use the same image keys and product routes as the shop.
use super::*;
use library::network::{EpicPrice, EpicSale};

impl Launcher {
    #[cfg(feature = "previews")]
    pub(crate) fn preview_personal_order(&self, pool: &[CatalogRow], personal: &mut Vec<usize>) {
        if !matches!(
            self.snapshot.as_deref(),
            Some(
                "shop-showcase"
                    | "compact-shop-showcase"
                    | "shop-top"
                    | "console-store-deals"
                    | "compact-console-store-deals"
            )
        ) {
            return;
        }
        let count = match std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() {
            Ok("personal1") => 1,
            Ok("personal2") => 2,
            Ok("personal3") => 3,
            _ => return,
        };
        *personal = ["aw2", "cyberpunk", "rdr2"]
            .into_iter()
            .take(count)
            .filter_map(|key| pool.iter().position(|row| row.offer.cover == key))
            .collect();
    }

    pub(crate) fn preview_store_search(&mut self) {
        self.preview_storefront();
        self.store_query = "The".into();
        self.rt.results = library::search::Results {
            steam_ok: true,
            epic_ok: true,
            rows: ["finals", "outlast", "witcher", "forest", "gta"]
                .into_iter()
                .map(|key| {
                    let g = &self.games[self.index(key)];
                    library::search::Match {
                        title: if key == "witcher" {
                            "The Witcher 3: Wild Hunt".into()
                        } else {
                            g.title.clone()
                        },
                        steam: Some((g.steam, money(2999))),
                        epic: matches!(key, "witcher" | "outlast" | "gta"),
                        ..Default::default()
                    }
                })
                .collect(),
        };
        // Keep prices in the example consistent with the preview storefront.
        if let Some(page) = self.rt.shop.as_mut() {
            for hit in self.rt.results.rows.iter().filter(|h| h.epic) {
                let Some((id, _)) = hit.steam.as_ref() else {
                    continue;
                };
                let Some(game) = self.games.iter().find(|g| g.steam == *id) else {
                    continue;
                };
                if let Some((_, price, _, discount)) =
                    OFFERS.iter().copied().find(|r| r.0 == game.key)
                {
                    page.epic_prices.insert(
                        model::normalize(&hit.title),
                        EpicPrice {
                            title: hit.title.clone(),
                            label: money((price * (100 - discount) + 50) / 100),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        self.rt.searching = false;
    }

    pub(crate) fn preview_storefront(&mut self) {
        let mut page = Storefront {
            region: self.region,
            complete: true,
            ..Default::default()
        };
        let played = [
            "cs2",
            "arc",
            "apex",
            "rust",
            "gta",
            "elden-ring",
            "forest",
            "finals",
        ];
        let best = ["cyberpunk", "kcd", "rdr2", "hades", "rust", "aw2", "gta"];
        let recent = [
            "arc",
            "elden-ring",
            "outlast",
            "tsushima",
            "deadlock",
            "mafia",
        ];
        let free = ["finals", "overwatch", "apex", "cs2"];
        let simulate_scroll = std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() == Ok("deals");
        for game in &self.games {
            let key = game.key;
            if game.steam == 0 && key != "aw2" {
                continue;
            }
            let is_epic = matches!(
                key,
                "aw2" | "hades" | "rdr2" | "hogwarts" | "dying-light" | "overwatch"
            );
            let free_rank = free.iter().position(|k| *k == key);
            let list = OFFERS.iter().find(|row| row.0 == key && key != "aw2");
            let (price, sale) = match list {
                Some(&(_, cents, steam, epic)) => (cents, if is_epic { epic } else { steam }),
                None => (
                    match key {
                        "arc" | "forest" | "rust" | "outlast" => 3999,
                        "hollow-knight" => 1499,
                        "gta" | "alan-wake" => 2999,
                        _ => 5999,
                    },
                    0,
                ),
            };
            // Supply a second complete page to exercise the moving edge offline.
            let sale = if simulate_scroll && free_rank.is_none() && sale == 0 {
                20
            } else {
                sale
            };
            let cost = if free_rank.is_some() {
                "Бесплатно".into()
            } else {
                money((price * (100 - sale) + 50) / 100)
            };
            let offer = Offer {
                id: if is_epic {
                    page.epic_sales.len() as u32
                } else {
                    game.steam
                },
                cover: key,
                poster: Some(key),
                name: game.title.clone(),
                cost,
                sale,
                intro: match key {
                    "aw2" => "Агент ФБР Сага Андерсон расследует убийства в Брайт-Фоллс. В это же время писатель Алан Уэйк пытается выбраться из тёмной реальности. Переключайтесь между героями, чтобы увидеть обе стороны одной истории.",
                    "cyberpunk" => "В роли наёмника Ви исследуйте Найт-Сити, выбирайте импланты и решайте, кому доверять. От ваших решений зависит, чем закончится история Ви и Джонни Сильверхенда.",
                    "rdr2" => "Америка, 1899 год. Вместе с Артуром Морганом и бандой Ван дер Линде уходите от преследования, охотьтесь и обустраивайте лагерь на закате эпохи Дикого Запада.",
                    "witcher" => "Охотник на чудовищ Геральт ищет Цири. Принимайте заказы и распутывайте тайны от Веленских болот до островов Скеллиге.",
                    "hades" => "Проведите Загрея через владения Аида. В каждой попытке выбирайте новые дары богов Олимпа и открывайте историю обитателей подземного царства.",
                    "arc" => "Отправляйтесь на поверхность за ресурсами в одиночку или в отряде. Возвращению в убежище угрожают машины ARC и другие рейдеры.",
                    "elden-ring" => "Путешествуйте по Междуземью, исследуйте подземелья и подбирайте оружие и заклинания для битв с полубогами.",
                    _ => "",
                }.into(),
                epic: is_epic,
                tags: match key {
                    "elden-ring" | "cyberpunk" | "witcher" | "kcd" | "hogwarts" => {
                        vec![122, 1695, 21]
                    }
                    "outlast" | "dbd" | "forest" | "alan-wake" | "aw2" => vec![1667, 21, 1662],
                    "gta" | "rdr2" | "tsushima" | "mafia" => vec![19, 1695, 21],
                    "hades" | "hollow-knight" => vec![492, 19, 21],
                    _ => vec![1774, 1685, 19],
                },
            };
            let best_rank = best.iter().position(|k| *k == key);
            let new_rank = recent.iter().position(|k| *k == key);
            if is_epic {
                let name = model::normalize(&game.title);
                page.epic_sections
                    .insert(name.clone(), [best_rank, None, new_rank]);
                if let Some(rank) = free_rank {
                    page.epic_free_rank.insert(name.clone(), rank);
                }
                page.epic_prices.insert(
                    name.clone(),
                    EpicPrice {
                        title: offer.name.clone(),
                        label: offer.cost.clone(),
                        ..Default::default()
                    },
                );
                if sale > 0 {
                    page.epic_original.insert(name, money(price));
                }
                page.epic_sales.push(EpicSale {
                    rank: page.epic_sales.len(),
                    offer,
                    steam: None,
                    slug: String::new(),
                    epic_items: vec![],
                    score: 0,
                });
            } else {
                if let Some(rank) = played.iter().position(|k| *k == key) {
                    page.played.insert(game.steam, rank);
                }
                if let Some(rank) = free_rank {
                    page.free_rank.insert(game.steam, rank);
                    page.gift_terms
                        .insert(game.steam, crate::free_license::Offer::FreeGame);
                }
                if best_rank.is_some() {
                    page.best.push(offer.clone());
                }
                if new_rank.is_some() {
                    page.new.push(offer.clone());
                }
                if sale > 0 {
                    page.steam_original.insert(game.steam, money(price));
                    page.sale.push(offer.clone());
                }
                page.offers.push(offer);
            }
        }
        #[cfg(feature = "previews")]
        if matches!(
            self.snapshot.as_deref(),
            Some("shop-top" | "shop-showcase" | "compact-shop-showcase")
        ) {
            // Exercise all three ranked lists in the offline store captures.
            page.coming = page
                .offers
                .iter()
                .filter(|o| {
                    matches!(
                        o.cover,
                        "forest" | "hollow-knight" | "dbd" | "alan-wake" | "witcher"
                    )
                })
                .cloned()
                .collect();
        }
        if std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() == Ok("chart") {
            page.chart = page
                .offers
                .iter()
                .take(10)
                .cloned()
                .map(|offer| library::network::Ranked {
                    offer,
                    released: library::now(),
                    date: "Сегодня".into(),
                })
                .collect();
        }
        if std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() == Ok("updating") {
            self.rt.shop_refresh = true;
            page.complete = false;
            page.epic_incomplete = true;
            page.epic_prices.clear();
            page.epic_original.clear();
            // The second popular game is visible at both preview widths.
            // Link the listings before the Epic quote arrives.
            if let Some(steam) = page.offers.iter_mut().find(|o| o.cover == "arc") {
                steam.epic = true;
                let rank = page.epic_sales.len();
                page.epic_sales.push(EpicSale {
                    rank,
                    offer: Offer {
                        id: rank as u32,
                        ..steam.clone()
                    },
                    steam: Some(steam.id),
                    slug: String::new(),
                    epic_items: vec![],
                    score: 0,
                });
            }
            for row in &mut page.epic_sales {
                row.offer.sale = 0;
                row.offer.cost = "Уточнить цену".into();
            }
        }
        self.rt.shop_index.take();
        self.rt.shop = Some(page);
        #[cfg(feature = "previews")]
        if matches!(
            self.snapshot.as_deref(),
            Some("shop-showcase" | "compact-shop-showcase" | "shop-top")
        ) {
            let (tag, page) = match std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() {
                Ok("section-best") => (0, 0),
                Ok("section-played") => (sections::PLAYED, 0),
                Ok("section-free") => (sections::FREE, 0),
                Ok("section-new") => (sections::RECENT, 0),
                Ok("section-next") => (sections::NEXT, 0),
                Ok("section-rpg") => (122, 0),
                Ok("section-all") => (ALL_GAMES, 0),
                Ok("section-all2") => (ALL_GAMES, 1),
                Ok("section-sale") => (sections::DEALS, 0),
                _ => return,
            };
            self.studio.explore = Some(tag as usize);
            self.studio.explore_page = page;
        }
    }
}
