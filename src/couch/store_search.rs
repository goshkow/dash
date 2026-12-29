//! Search only the loaded storefront. Keep the platform route and edition
//! attached to the row as the query changes and while the card is open.
use super::*;
use std::collections::HashMap;

struct Row {
    item: Rc<Listing>,
    name: String,
    aliases: Vec<String>,
}

pub(super) struct Catalog {
    revision: Revision,
    filter: usize,
    rows: Vec<Row>,
}

impl Catalog {
    fn new(app: &Launcher, filter: usize, revision: &Revision, offers: Vec<Rc<Listing>>) -> Self {
        let aliases: HashMap<_, _> = app
            .games
            .iter()
            .filter_map(|g| {
                let names = fixtures::aliases(g.key);
                (!names.is_empty() && !app.hidden(g)).then(|| (normalize(&g.title), names))
            })
            .collect();
        let rows = offers
            .into_iter()
            .map(|item| {
                let name = normalize(&item.offer.name);
                let aliases = aliases
                    .get(&name)
                    .into_iter()
                    .flat_map(|names| names.iter())
                    .map(|s| normalize(s))
                    .collect();
                Row {
                    item,
                    name,
                    aliases,
                }
            })
            .collect();
        Self {
            revision: revision.clone(),
            filter,
            rows,
        }
    }

    fn results(&self, query: &str) -> Vec<Entry> {
        if query.is_empty() {
            return self
                .rows
                .iter()
                .map(|r| Entry::Offer(r.item.clone()))
                .collect();
        }
        let key = normalize(query);
        if key.is_empty() {
            return vec![];
        }
        let mut matches = Vec::new();
        for row in &self.rows {
            let rank = std::iter::once(&row.name)
                .chain(&row.aliases)
                .filter_map(|s| {
                    if s == &key {
                        Some(0)
                    } else if s.starts_with(&key) {
                        Some(1)
                    } else if s.contains(&key) {
                        Some(2)
                    } else {
                        None
                    }
                })
                .min();
            if let Some(rank) = rank {
                matches.push((rank, Entry::Offer(row.item.clone())));
            }
        }
        // Preserve the storefront / sale ranking within each kind of match.
        matches.sort_by_key(|(rank, _)| *rank);
        matches.into_iter().map(|(_, e)| e).collect()
    }
}

impl Launcher {
    #[cfg(any(feature = "previews", test))]
    fn sample_couch_store(&self) -> library::network::Storefront {
        let offer = |key: &'static str, cost: &str, sale, epic| {
            let g = &self.games[self.index(key)];
            Offer {
                id: g.steam,
                name: g.title.clone(),
                cost: cost.into(),
                sale,
                cover: key,
                poster: Some(key),
                epic,
                tags: Vec::new(),
                intro: String::new(),
            }
        };
        let epic = |key, cost, sale| {
            let offer = offer(key, cost, sale, true);
            library::network::EpicSale {
                steam: (offer.id != 0).then_some(offer.id),
                slug: key.to_owned(),
                epic_items: vec![format!("sample:{key}")],
                rank: 0,
                score: 0,
                offer,
            }
        };
        library::network::Storefront {
            region: self.region,
            complete: true,
            offers: vec![
                offer("cyberpunk", "599 ₴", 50, false),
                offer("cs2", "Бесплатно", 0, false),
            ],
            extra: vec![offer("dying-light", "399 ₴", 60, false)],
            epic_sales: vec![epic("aw2", "649 ₴", 35), epic("rdr2", "749 ₴", 50)],
            ..Default::default()
        }
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_grid(&mut self, cx: &mut Cx) {
        if let Ok(case) = std::env::var("DASH_PREVIEW_HUB") {
            if !case.is_empty() {
                self.preview_couch_hub(&case, cx);
                return;
            }
        }
        let name = self.snapshot.as_deref().unwrap_or_default();
        let preview = name.ends_with("console-store-preview");
        if name.ends_with("console-game") {
            // Exercise the real logo and portrait path for a detailed, dark mark.
            let key = art::register("steam-2694490".into(), Default::default());
            let mut game = Game::new(
                key,
                "Path of Exile 2",
                Store::Steam,
                (0, 29),
                0,
                'C',
                "10 ч назад",
                None,
                0x243442,
            );
            game.steam = 2694490;
            game.stamp = library::now();
            self.games.push(game);
            self.rt.controller_support.insert(2694490, Some(true));
            let playstation = name.starts_with("ps-");
            self.toggle_couch(cx);
            self.rt.couch.playstation = playstation;
            return;
        }
        let tab = if name.ends_with("download-console-home") {
            let i = self.index("cyberpunk");
            self.games[i].stamp = library::now();
            Tab::Home
        } else if name.ends_with("console-detail") {
            return self.preview_couch_product(cx);
        } else if preview || name.ends_with("console-store") {
            self.region = library::Region::default();
            self.preview_storefront();
            if preview {
                Tab::Home
            } else {
                Tab::Store
            }
        } else if name.ends_with("console-friends") {
            Tab::Friends
        } else if name.ends_with("console-downloads") {
            return self.preview_couch_downloads(cx);
        } else {
            Tab::Library
        };
        self.toggle_couch(cx);
        self.couch_tab(tab, cx);
        if preview {
            self.rt.couch.select(0, false);
            self.prepare_couch_store_preview(cx);
        } else if tab == Tab::Library {
            let focus = if self
                .snapshot
                .as_deref()
                .is_some_and(|s| s.ends_with("download-console-library"))
            {
                self.rt.couch.rows.iter().position(|row|matches!(row,Entry::Game(index,_) if self.games[*index].key=="cyberpunk")).unwrap_or_default()
            } else {
                14
            };
            self.rt.couch.select(focus, false);
            self.bind_couch_action();
        }
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_claim(&mut self, cx: &mut Cx) {
        self.preview_claim(false, cx);
        let popup = std::mem::replace(&mut self.popup, D::None);
        self.rt.shop = Some(self.sample_couch_store());
        self.toggle_couch(cx);
        self.couch_tab(Tab::Store, cx);
        self.open_couch_product(self.index("cs2"), None, cx);
        self.popup = popup;
        self.couch_sync_popup();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_store_search(&mut self, cx: &mut Cx) {
        self.region = library::Region::default();
        self.rt.shop = Some(self.sample_couch_store());
        self.toggle_couch(cx);
        self.couch_tab(Tab::Store, cx);
        for b in [Pad::Back, Pad::Up, Pad::Right, Pad::A] {
            self.couch_input(b, cx);
        }
    }

    pub(super) fn ensure_couch_catalog(&mut self, filter: usize, revision: &Revision) {
        if self
            .rt
            .couch
            .store_index
            .as_ref()
            .is_none_or(|c| &c.revision != revision || c.filter != filter)
        {
            let (offers, mut shelves) = self.couch_offer_pool(filter);
            // Up and Down return to the last selection on each shelf. Both
            // the shelf order and the column can change between providers.
            for shelf in &mut shelves {
                let Some(old) = self
                    .rt
                    .couch
                    .shelves
                    .iter()
                    .find(|s| s.title == shelf.title)
                else {
                    continue;
                };
                if let Some(previous) = old.items.get(old.selected) {
                    let keep = previous.focus_match(self.rt.shop.as_ref());
                    shelf.selected = shelf
                        .items
                        .iter()
                        .position(|item| keep(item))
                        .unwrap_or_else(|| old.selected.min(shelf.items.len().saturating_sub(1)));
                }
            }
            self.rt.couch.shelves = shelves;
            self.rt.couch.store_index = Some(Catalog::new(self, filter, revision, offers));
        }
    }

    pub(super) fn couch_store_rows(&mut self, filter: usize, revision: &Revision) -> Vec<Entry> {
        self.ensure_couch_catalog(filter, revision);
        let state = &self.rt.couch;
        if filter == 0 && state.live_query().is_empty() {
            return state
                .shelves
                .iter()
                .flat_map(|s| s.items.iter().cloned().map(Entry::Offer))
                .collect();
        }
        state
            .store_index
            .as_ref()
            .map(|c| c.results(state.live_query()))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn setup(a: &mut Launcher, cx: &mut Cx) {
        a.region = library::Region::default();
        a.rt.shop = Some(a.sample_couch_store());
        a.begin_couch(cx);
        a.couch_tab(Tab::Store, cx);
    }

    #[gpui::test]
    fn store_filter_resets_when_its_provider_disappears_without_a_search(cx: &mut TestAppContext) {
        for (old, new) in [(Store::Epic, Store::Steam), (Store::Steam, Store::Epic)] {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            app.update(cx, |a, cx| {
                a.region = library::Region::for_store(old);
                a.rt.shop = Some(a.sample_couch_store());
                a.begin_couch(cx);
                a.couch_tab(Tab::Store, cx);
                // In a single store, the third visible choice is that provider.
                for key in [Pad::Y, Pad::Down, Pad::Down] {
                    a.couch_input(key, cx);
                }
                a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
                a.couch_input(Pad::A, cx);
                a.couch_input(Pad::Right, cx);
                assert_eq!(store_filter(a.rt.couch.filter()), Some(old));
                assert_eq!(a.rt.couch.index(), 1);
                assert!(a.rt.couch.search.edit.is_none());

                a.region = library::Region::for_store(new);
                a.couch_refresh();
                assert_eq!(a.rt.couch.filter(), 0);
                assert_eq!(a.rt.couch.index(), 0);
                assert!(a.rt.couch.rows.is_empty());

                a.rt.shop = Some(a.sample_couch_store());
                a.couch_refresh();
                assert!(matches!(a.rt.couch.focused(), Some(Entry::Offer(l)) if l.store() == new));
                a.couch_input(Pad::A, cx);
                let i = a.rt.couch.card.as_ref().unwrap().index;
                let prices = a.product_prices(i);
                assert_eq!(prices.len(), 1);
                assert_eq!(prices[0].0, new.label());
                assert!(a.rt.opened.is_empty());
            });
        }
    }

    #[gpui::test]
    fn late_steam_match_keeps_the_game_but_requires_the_new_listing(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.region = library::Region::default();
            let mut page = a.sample_couch_store();
            page.complete = false;
            page.extra.clear();
            let mut steam = std::mem::take(&mut page.offers);
            let id = steam[0].id;
            page.epic_sales.truncate(1);
            let epic = &mut page.epic_sales[0];
            epic.steam = None;
            epic.slug = "cyberpunk-2077".into();
            epic.epic_items = vec!["sample:cyberpunk".into()];
            epic.offer = Offer {
                id: 0,
                epic: true,
                cost: "649 ₴".into(),
                ..steam[0].clone()
            };
            a.rt.shop = Some(page);
            a.begin_couch(cx);
            a.couch_tab(Tab::Store, cx);
            let Some(Entry::Offer(painted)) = a.rt.couch.focused().cloned() else {
                panic!("missing initial Epic offer");
            };
            assert_eq!(painted.store(), Store::Epic);
            let old = a.couch_action_binding(a.rt.couch.focused().unwrap());

            steam.reverse();
            let page = a.rt.shop.as_mut().unwrap();
            page.offers = steam;
            page.epic_sales[0].steam = Some(id);
            a.rt.shop_revision += 1;
            a.couch_refresh();
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            let entry = a.rt.couch.focused().unwrap();
            assert!(
                matches!(entry, Entry::Offer(l) if l.store() == Store::Steam && l.offer.id == id)
            );
            assert!(a.couch_action_binding(entry) != old);
            assert!(painted.resolve(a).is_none());
            a.couch_open_shelf(0, 0, &painted, cx);
            assert!(a.rt.couch.card.is_none());
            a.couch_input(Pad::A, cx);
            let listing = a.rt.couch.card.as_ref().unwrap().store_listing().unwrap();
            assert_eq!(listing.store(), Store::Steam);
            assert_eq!(listing.offer.id, id);
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn delayed_result_click_never_opens_a_replacement_offer(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, cx);
            a.couch_input(Pad::Back, cx);
            let painted = a.rt.couch.rows[0].clone();
            a.rt.couch.rows.swap(0, 1);
            a.couch_search_input(SearchPress::Result(0, painted), cx);
            assert!(a.rt.couch.search.edit.is_some());
            assert!(a.rt.couch.card.is_none());
            let current = a.rt.couch.rows[0].clone();
            a.couch_search_input(SearchPress::Result(0, current), cx);
            assert!(a.rt.couch.card.is_some());
        });
    }

    #[gpui::test]
    fn gamepad_opens_the_selected_epic_edition_after_reorder_and_returns_to_it(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, cx);
            let original = a.rt.couch.focused().unwrap().clone();
            for b in [Pad::Back, Pad::Up, Pad::Right, Pad::A] {
                a.couch_input(b, cx);
            }
            assert_eq!(a.rt.couch.live_query(), "2");
            assert_eq!(a.rt.couch.rows.len(), 5);
            let target =
                a.rt.couch
                    .rows
                    .iter()
                    .position(|row| {
                        matches!(row,
                Entry::Offer(l) if l.store()==Store::Epic && l.offer.name=="Alan Wake 2")
                    })
                    .unwrap();
            for _ in 0..target {
                a.couch_input(Pad::RT, cx);
            }
            let result = a.rt.couch.focused().unwrap().clone();
            a.rt.shop.as_mut().unwrap().epic_sales.swap(0, 1);
            assert!(a.rt.couch.search.edit.as_ref().is_some_and(|e| e.results));
            a.couch_input(Pad::A, cx);
            let i = a.rt.couch.card.as_ref().unwrap().index;
            assert_eq!(a.games[i].epic_slug, "aw2");
            a.couch_input(Pad::B, cx);
            a.couch_refresh();
            assert_eq!(a.rt.couch.query(), "2");
            assert!(a.rt.couch.focused().unwrap().same(&result));
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.focused().unwrap().same(&original));
            assert!(a.history.is_empty() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn hidden_cross_store_duplicates_and_old_regions_do_not_surface(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx,|a,cx| {
            setup(a,cx);
            let i = a.index("cyberpunk");
            let shop = a.rt.shop.as_mut().unwrap();
            let steam = &shop.offers[0];
            assert_eq!(steam.cost, "599 ₴");
            let epic = shop.epic_sales.len();
            shop.epic_sales.push(library::network::EpicSale {
                steam: Some(steam.id),
                slug: "cyberpunk-2077".into(),
                epic_items: vec!["sample:cyberpunk".into()],
                rank: epic,
                score: 0,
                offer: Offer {
                    id: epic as u32,
                    epic: true,
                    cost: "649 ₴".into(),
                    sale: 80,
                    ..steam.clone()
                },
            });
            a.couch_input(Pad::Back,cx);
            a.type_couch_search("киберпанк");
            // A larger percentage is not necessarily cheaper, and currencies
            // from two different markets cannot be ranked by their face value.
            for price in ["649 ₴", "4.99 USD"] {
                a.rt.shop.as_mut().unwrap().epic_sales[epic].offer.cost = price.into();
                a.rt.shop_revision += 1;
                a.couch_refresh();
                assert_eq!(a.rt.couch.rows.len(), 1);
                assert!(matches!(a.rt.couch.focused(), Some(Entry::Offer(l)) if l.store()==Store::Steam && l.offer.cost=="599 ₴" && l.offer.sale==50));
            }
            a.rt.shop.as_mut().unwrap().epic_sales[epic].offer.cost = "239,60 ₴".into();
            a.rt.shop_revision += 1;
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.len(), 1);
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Offer(l)) if l.store()==Store::Epic && l.epic_quote(a)==Some(("239,60 ₴",80))));
            a.rt.prefs.hidden.insert(a.games[i].uid.clone());
            a.refresh_hidden();
            a.couch_refresh();
            assert!(a.rt.couch.rows.is_empty());
            a.couch_input(Pad::RB,cx);
            a.type_couch_search("cyber");
            assert!(a.rt.couch.rows.is_empty());
            a.region = library::Region::for_store(Store::Epic);
            a.couch_input(Pad::A,cx);
            assert!(a.rt.couch.search.edit.is_none() && a.rt.couch.store_index.is_none());
            a.couch_refresh();
            assert!(a.rt.couch.rows.is_empty());
            a.rt.shop = Some(a.sample_couch_store());
            a.couch_refresh();
            assert_eq!(a.rt.couch.rows.len(),2);
            assert!(a.rt.couch.rows.iter().all(|row|matches!(row,Entry::Offer(l) if l.store()==Store::Epic)));
            assert!(a.couch_offer_pool(2).0.is_empty() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn saved_queries_do_not_cross_tabs_or_profiles(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx,|a,cx| {
            setup(a,cx);
            a.couch_input(Pad::Back,cx);
            a.type_couch_search("dying");
            assert!(matches!(a.rt.couch.focused(),Some(Entry::Offer(l)) if l.offer.name=="Dying Light 2"));
            a.couch_input(Pad::Start,cx);
            a.couch_tab(Tab::Library, cx);
            assert_eq!(a.rt.couch.query(),"");
            a.couch_input(Pad::Back,cx);
            a.type_couch_search("киберпанк");
            a.couch_input(Pad::Start,cx);
            a.couch_tab(Tab::Store, cx);
            assert_eq!(a.rt.couch.query(),"dying");
            a.couch_input(Pad::Back,cx);
            a.couch_input(Pad::RB,cx);
            a.couch_input(Pad::B,cx);
            assert_eq!(a.rt.couch.query(),"dying");
            a.couch_tab(Tab::Library, cx);
            assert_eq!(a.rt.couch.query(),"киберпанк");
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            a.couch_input(Pad::A,cx);
            assert!(!a.rt.couch.filtered());
            a.couch_tab(Tab::Store, cx);
            assert!(!a.rt.couch.filtered() && a.rt.couch.card.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn typing_reuses_the_catalog_but_a_price_refresh_rebuilds_it(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, cx);
            a.couch_input(Pad::Back, cx);
            a.type_couch_search("cyber");
            let Some(Entry::Offer(before)) = a.rt.couch.focused().cloned() else {
                panic!("missing catalog item");
            };
            a.type_couch_search("p");
            assert!(
                matches!(a.rt.couch.focused(), Some(Entry::Offer(now)) if Rc::ptr_eq(now,&before))
            );
            a.rt.shop.as_mut().unwrap().offers[0].cost = "449 ₴".into();
            a.rt.shop_revision += 1;
            a.couch_refresh();
            assert!(
                matches!(a.rt.couch.focused(),Some(Entry::Offer(now)) if now.offer.cost=="449 ₴")
            );
            let updated = a.rt.couch.focused().unwrap().clone();
            a.rt.shop_updated = Some(Instant::now());
            a.couch_refresh();
            assert!(matches!(
                (&updated, a.rt.couch.focused()),
                (Entry::Offer(before), Some(Entry::Offer(after))) if Rc::ptr_eq(before, after)
            ));
        });
    }

    #[gpui::test]
    fn compact_store_search_matches_keyboard_and_card_navigation(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut a = Launcher::new(handle, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            setup(&mut a, cx);
            a
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        ui.simulate_keystrokes("ctrl-f c y b e r enter");
        assert!(app.read_with(ui, |a, _| a.rt.couch.query() == "cyber"
            && a.rt.couch.rows.len() == 1));
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a, _| a.rt.couch.card.is_some()));
        ui.simulate_keystrokes("escape escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Store
            && !a.rt.couch.filtered()
            && a.rt.opened.is_empty()));
    }
}
