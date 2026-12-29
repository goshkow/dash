use super::*;
use ::core::prelude::v1::test;

fn offers(a: &mut Launcher, cx: &mut Cx) -> usize {
    a.motion = false;
    let i = a.index("cyberpunk");
    a.sample_controller_offers(i);
    a.begin_couch(cx);
    a.open_couch_product(i, None, cx);
    a.couch_input(Pad::A, cx);
    assert!(a.rt.couch.sheet.as_ref().unwrap().basket.is_some());
    i
}

fn paint(a: &Launcher) -> u64 {
    let sheet = a.rt.couch.sheet.as_ref().unwrap();
    sheet.simulate_paint();
    sheet.id
}

#[gpui::test]
fn exact_edition_and_removal_both_need_visible_confirmation(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let page = a.page;
        let i = offers(a, cx);
        let id = paint(a);
        a.couch_sheet_pick(id, Some(1), cx);
        let (p, price, _) = a.cart_review().unwrap();
        assert_eq!(price, Some("1 199 ₴"));
        assert_eq!(p.title, "Cyberpunk 2077: Ultimate Edition");
        a.couch_input(Pad::A, cx);
        assert!(a.cart_review().is_some() && a.rt.cart.cart.is_none());
        paint(a);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.cart.stage == Stage::Ready);
        let line = &a.rt.cart.cart.as_ref().unwrap().lines[0];
        assert_eq!(line.item, Item::Package(89));
        let cart_id = paint(a);
        a.couch_sheet_pick(cart_id, Some(0), cx);
        assert!(a.cart_review().unwrap().2.is_some());
        a.couch_input(Pad::B, cx);
        assert!(a.rt.cart.stage == Stage::Ready);
        assert_eq!(a.rt.cart.cart.as_ref().unwrap().lines.len(), 1);
        let new_id = paint(a);
        assert_ne!(cart_id, new_id);
        a.couch_sheet_pick(cart_id, Some(0), cx);
        assert!(a.rt.cart.stage == Stage::Ready);
        a.couch_input(Pad::A, cx);
        paint(a);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.cart.cart.as_ref().unwrap().lines.is_empty());
        a.couch_input(Pad::B, cx);
        assert!(a.rt.opened.is_empty() && a.page == page && a.popup == D::None);
        assert_eq!(a.rt.couch.card.as_ref().unwrap().index, i);
    });
}

#[gpui::test]
fn changed_price_or_account_invalidates_seen_choices_and_confirmations(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = offers(a, cx);
        let id = paint(a);
        let steam = a.stores(i).0;
        std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap()).editions[0].price =
            "700 ₴".into();
        a.couch_sheet_pick(id, Some(0), cx);
        assert!(a.popup == D::None);
        let current = paint(a);
        assert_ne!(id, current);
        a.couch_sheet_pick(current, Some(0), cx);
        assert_eq!(a.cart_review().unwrap().1, Some("700 ₴"));
        let confirm = paint(a);
        a.rt.session += 1;
        a.couch_sheet_pick(confirm, Some(0), cx);
        assert!(a.cart_state().is_none() && a.rt.cart.cart.is_none() && a.rt.opened.is_empty());
        assert!(a
            .rt
            .couch
            .sheet
            .as_ref()
            .unwrap()
            .basket
            .as_ref()
            .unwrap()
            .account
            .is_empty());
    });
}

#[gpui::test]
fn moving_gallery_keeps_offer_but_reopening_the_same_page_revokes_it(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = offers(a, cx);
        let id = paint(a);
        a.rt.couch.card.as_mut().unwrap().ticket += 1;
        a.couch_sheet_pick(id, Some(2), cx);
        assert!(a.rt.cart.stage == Stage::Confirm(Action::Add(Item::Bundle(92))));
        let confirm = paint(a);
        a.open_couch_product(i, None, cx);
        a.couch_sheet_pick(confirm, Some(0), cx);
        assert!(a.cart_review().is_none() && a.rt.cart.cart.is_none() && a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn opening_basket_from_the_menu_keeps_big_picture_and_honors_the_browser_action(
    cx: &mut TestAppContext,
) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.begin_couch(cx);
        a.couch_menu();
        let id = paint(a);
        let pos =
            a.rt.couch
                .sheet
                .as_ref()
                .unwrap()
                .choices
                .iter()
                .position(|v| matches!(v.2, Order::Act(A::Show(D::Cart))))
                .unwrap();
        a.couch_sheet_pick(id, Some(pos), cx);
        assert!(a.rt.couch.active && a.rt.cart.stage == Stage::Ready && a.rt.opened.is_empty());
        let id = paint(a);
        let sheet = a.rt.couch.sheet.as_ref().unwrap();
        assert!(sheet
            .basket
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .any(|(_, row)| row.detail.contains("подарок")));
        let checkout = sheet
            .choices
            .iter()
            .position(|v| matches!(v.2, Order::Basket(Command::Website(false))))
            .unwrap();
        a.couch_sheet_pick(id, Some(checkout), cx);
        assert_eq!(a.rt.opened, ["https://store.steampowered.com/cart/"]);
    });
}

#[gpui::test]
fn cancel_returns_to_the_previously_selected_edition_and_cart_item(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        offers(a, cx);
        let id = paint(a);
        a.couch_sheet_pick(id, Some(2), cx);
        assert!(a.cart_review().is_some());
        a.couch_input(Pad::B, cx);
        assert!(a.popup == D::None);
        assert_eq!(a.rt.couch.sheet.as_ref().unwrap().selected, 2);
        a.couch_input(Pad::B, cx);
        a.open_cart(cx);
        a.couch_sync_popup();
        let cart = paint(a);
        a.couch_sheet_pick(cart, Some(1), cx);
        assert!(a.cart_review().unwrap().2.unwrap().gift);
        a.couch_input(Pad::B, cx);
        let sheet = a.rt.couch.sheet.as_ref().unwrap();
        assert_eq!(sheet.selected, 1);
        assert!(matches!(
            sheet.choices[1].2,
            Order::Basket(Command::Remove(2, _))
        ));
        assert_eq!(a.rt.cart.cart.as_ref().unwrap().lines.len(), 3);
        assert!(a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn regional_epic_editions_match_the_rail_and_sheet_with_or_without_steam(cx: &mut TestAppContext) {
    for mixed in [false, true] {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.motion = false;
            a.region = library::Region::test_market("US");
            a.region.restrict(mixed, true);
            a.games[i].owned = false;
            a.games[i].epic_slug = "cyberpunk-2077".into();
            if mixed {
                a.sample_controller_offers(i);
            } else {
                a.games[i].steam = 0;
            }
            a.sample_controller_epic_offers(i);
            a.begin_couch(cx);
            a.open_couch_product(i, None, cx);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Left, cx);
            let card = a.rt.couch.card.as_ref().unwrap();
            let catalog = card.catalogue.as_ref().unwrap();
            let rows = &catalog.basket.as_ref().unwrap().rows;
            assert_eq!(rows.len(), if mixed { 5 } else { 2 });
            let (choice, row) = &rows[card.edition];
            assert!(matches!(catalog.choices[*choice].2, Order::Basket(Command::Epic(_))));
            assert_eq!(row.price, "34,99 $");
            assert_eq!(row.discount, 56);
            assert!(matches!(&row.caption, Some(Caption::Previous(old)) if old == "79,99 $"));
            let base = &rows[card.edition - 1].1;
            assert_eq!(base.price, "19,99 $");
            assert_eq!(base.discount, 67);
            if mixed {
                assert_eq!(rows[1].1.price, "1 199 ₴");
            }
            card.on_page_paint(true, 1)();
            a.couch_input(Pad::A, cx);
            let id = paint(a);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            let target = sheet.selected;
            let rows = &sheet.basket.as_ref().unwrap().rows;
            assert_eq!(rows.last().unwrap().0, target);
            assert_eq!(rows.last().unwrap().1.price, "34,99 $");
            // Same edition and slug, but this quote belongs to another region.
            let key = a.epic_cache_key(i);
            let data = std::sync::Arc::make_mut(a.rt.epic_products.get_mut(&key).unwrap());
            data.epic_facts.as_mut().unwrap().prices =
                crate::epic_product::Facts::sample_prices(library::Region::test_market("UA"));
            a.couch_sheet_pick(id, Some(target), cx);
            let refreshed = paint(a);
            assert_ne!(id, refreshed);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.selected, target);
            let rows = &sheet.basket.as_ref().unwrap().rows;
            let row = &rows.last().unwrap().1;
            assert!(row.price == "Подробнее" && row.discount == 0 && row.caption.is_none());
            // Even two unpriced offers must not be interchangeable.
            let data = std::sync::Arc::make_mut(a.rt.epic_products.get_mut(&key).unwrap());
            data.epic_facts.as_mut().unwrap().editions[1].id = "replacement".into();
            a.couch_sheet_pick(refreshed, Some(target), cx);
            assert_ne!(paint(a), refreshed);
            assert_eq!(a.rt.couch.sheet.as_ref().unwrap().selected, 0);
            assert_eq!(a.rt.couch.card.as_ref().unwrap().index, i);
            assert!(a.rt.opened.is_empty() && a.cart_review().is_none());
        });
    }
}

#[gpui::test]
fn epic_edition_uses_its_own_page_and_back_restores_the_original(cx: &mut TestAppContext) {
    use crate::epic_product::{Edition as EpicEdition, Facts};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = a.index("cyberpunk");
        a.region = library::Region::for_store(Store::Epic);
        a.games[i].title = "Orbit".into();
        a.games[i].owned = false;
        a.games[i].epic_slug = "orbit".into();
        let data = |alt: &str| {
            std::sync::Arc::new(crate::product_data::Details {
                epic_price: Some("9 USD".into()),
                epic_facts: Some(Facts {
                    editions: vec![
                        EpicEdition {
                            current: true,
                            title: "Orbit".into(),
                            slug: "orbit".into(),
                            ..Default::default()
                        },
                        EpicEdition {
                            title: "Orbit Deluxe".into(),
                            slug: alt.into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            })
        };
        let key = a.epic_cache_key(i);
        a.rt.epic_products
            .insert(key.clone(), data("orbit--deluxe"));
        let page = a.page;
        a.motion = false;
        a.begin_couch(cx);
        a.open_couch_product(i, None, cx);
        let opened = a.couch_checkout(i);
        a.couch_input(Pad::A, cx);
        let id = paint(a);
        let sheet = a.rt.couch.sheet.as_ref().unwrap();
        assert_eq!(sheet.choices.len(), 2);
        assert!(matches!(
            sheet.choices[1].2,
            Order::Basket(Command::Epic(_))
        ));
        a.rt.epic_products.insert(key, data("orbit--special"));
        a.couch_sheet_pick(id, Some(1), cx);
        assert_eq!(a.couch_checkout(i), opened);
        let fresh = paint(a);
        assert_ne!(id, fresh);
        a.couch_sheet_pick(fresh, Some(1), cx);
        let j = a.rt.couch.card.as_ref().unwrap().index;
        assert_ne!(j, i);
        assert_eq!(a.epic_product_slug(j), "orbit--special");
        assert_eq!(a.stores(j), (0, true));
        assert!(a.page == page && a.rt.opened.is_empty() && a.rt.couch.sheet.is_none());
        a.couch_input(Pad::B, cx);
        assert_eq!(a.rt.couch.card.as_ref().unwrap().index, i);
        assert_ne!(a.couch_checkout(i), opened);
        assert!(a.page == page && a.rt.opened.is_empty() && a.rt.couch.active);
    });
}

#[gpui::test]
fn separate_free_package_is_never_an_app_grant_or_a_cart_mutation(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = offers(a, cx);
        let steam = a.stores(i).0;
        let page = std::sync::Arc::make_mut(a.rt.product_data.get_mut(&steam).unwrap());
        page.editions.push(Edition {
            app: steam,
            country: a.region.steam().to_ascii_lowercase(),
            package: 1001,
            title: "Friend’s Pass".into(),
            price: "Бесплатно".into(),
            free_package: true,
            ..Default::default()
        });
        let owned = a.games[i].owned;
        a.couch_sync_popup();
        let id = paint(a);
        let sheet = a.rt.couch.sheet.as_ref().unwrap();
        let n = sheet
            .choices
            .iter()
            .position(|v| v.1 == "Friend’s Pass")
            .unwrap();
        assert!(sheet
            .basket
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .any(|(i, r)| *i == n && r.detail.contains("На сайте Steam")));
        a.couch_sheet_pick(id, Some(n), cx);
        assert!(a.popup == D::None && a.rt.cart.cart.is_none() && a.games[i].owned == owned);
        assert_eq!(a.rt.opened.len(), 1);
        assert!(a.rt.opened[0].starts_with("https://store.steampowered.com/sub/1001/"));
    });
}
