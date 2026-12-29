use super::*;
use ::core::prelude::v1::test;
use gpui::TestAppContext;

fn library(app: &mut Launcher, cx: &mut Cx, two: bool) -> usize {
    let i = app.index("cyberpunk");
    app.sample_players(i, two, cx);
    app.rt.accounts.chosen = Some((Target::Steam(app.games[i].steam), app.rt.steam.generation));
    app.begin_couch(cx);
    app.couch_tab(Tab::Library, cx);
    let pos = app
        .rt
        .couch
        .rows
        .iter()
        .position(|row| matches!(row, Entry::Game(n, _) if *n == i))
        .unwrap();
    app.rt.couch.select(pos, false);
    i
}

fn choose_addons(app: &mut Launcher, cx: &mut Cx) {
    let sheet = app.rt.couch.sheet.as_ref().unwrap();
    let row = sheet
        .choices
        .iter()
        .position(|c| matches!(c.2, Order::Dlc(Action::Open(_))))
        .unwrap();
    for _ in sheet.selected..row {
        app.couch_input(Pad::Down, cx);
    }
    app.rt.couch.sheet.as_ref().unwrap().simulate_paint();
    app.couch_input(Pad::A, cx);
}

fn open(app: &mut Launcher, cx: &mut Cx) {
    app.couch_input(Pad::X, cx);
    choose_addons(app, cx);
    assert!(app.rt.couch.addons.is_some());
}

fn panel(app: &Launcher) -> &Addons {
    app.rt.couch.addons.as_ref().unwrap()
}

#[gpui::test]
fn controller_browses_and_confirms_a_single_offer_then_returns_to_the_tile(
    cx: &mut TestAppContext,
) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = library(a, cx, false);
        let pos = a.rt.couch.index();
        a.rt.extras.parent = 42;
        a.rt.extras.page = 3;
        let count = a.games.len();
        open(a, cx);
        let first = panel(a).ticket;
        assert_eq!(panel(a).index(), i);
        assert_eq!(panel(a).verifier(a), Some(a.rt.steam.generation));
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.couch_input(Pad::Y, cx);
        assert!(matches!(
            a.rt.couch.sheet.as_ref().unwrap().choices[0].2,
            Order::Dlc(Action::Verify(..))
        ));
        a.couch_input(Pad::B, cx);
        a.couch_input(Pad::Down, cx);
        a.couch_addon_input(first, DlcPress::Pick(0), cx);
        assert_eq!(panel(a).cursor, 1);
        let id = panel(a).catalog.items[1].id;
        a.couch_input(Pad::A, cx);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.opened.is_empty());
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        a.couch_input(Pad::A, cx);
        assert_eq!(a.rt.opened, [url(id, Link::Store)]);
        // Steam can publish a soundtrack as a separate library app.
        let games = std::sync::Arc::make_mut(a.rt.steam.games.as_mut().unwrap());
        let mut soundtrack = games[0].clone();
        soundtrack.appid = id;
        games.push(soundtrack);
        a.rt.accounts.invalidate_owners();
        assert_eq!(panel(a).license(a, &[], id), Some("Есть лицензия"));
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.couch_input(Pad::Up, cx);
        assert_eq!(panel(a).cursor, 0);
        a.couch_input(Pad::B, cx);
        assert!(a.rt.couch.addons.is_none() && a.rt.couch.sheet.is_none());
        assert!(a.rt.couch.active && a.rt.couch.tab == Tab::Library);
        assert_eq!(a.rt.couch.index(), pos);
        assert_eq!((a.rt.extras.parent, a.rt.extras.page), (42, 3));
        assert_eq!(a.games.len(), count);
    });
}

#[gpui::test]
fn a_changed_license_or_owner_cannot_reuse_a_confirmation(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = library(a, cx, true);
        let parent = a.games[i].steam;
        open(a, cx);
        let license = |a: &Launcher| panel(a).license(a, &a.extra_licenses(parent), 2138330);
        assert_eq!(license(a), Some("Есть лицензия"));
        a.rt.steam.licenses_changing = true;
        assert_eq!(license(a), Some("Другой аккаунт"));
        assert_eq!(panel(a).verifier(a), None);
        a.couch_input(Pad::A, cx);
        a.couch_input(Pad::Y, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.rt.accounts.steam[0].licenses_changing = true;
        assert_eq!(license(a), None);
        a.couch_input(Pad::A, cx);
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        a.rt.steam.licenses_changing = false;
        a.couch_input(Pad::A, cx);
        assert!(a.rt.opened.is_empty());
        a.couch_input(Pad::Y, cx);
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        a.rt.accounts.chosen = Some((Target::Steam(parent), a.rt.accounts.steam[0].generation));
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none() && a.rt.couch.addons.is_none());
        assert!(!a.rt.installs.contains(&Target::Steam(parent)));
    });
}

#[gpui::test]
fn a_moved_install_cannot_be_verified_from_a_previous_prompt(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = library(a, cx, false);
        open(a, cx);
        a.couch_input(Pad::Y, cx);
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        a.games[i].sources[0].dir.push("moved");
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none());
        assert!(panel(a).verifier(a).is_none());
        assert!(!a.rt.installs.contains(&Target::Steam(a.games[i].steam)));
    });
}

#[gpui::test]
fn store_addons_preserve_the_card_and_discard_a_replaced_opening(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = library(a, cx, false);
        a.motion = false;
        a.open_couch_product(i, None, cx);
        let opening = a.couch_checkout(i).unwrap();
        a.couch_input(Pad::A, cx);
        choose_addons(a, cx);
        assert_eq!(panel(a).index(), i);
        a.couch_input(Pad::Back, cx);
        assert!(a.rt.couch.addons.is_none() && a.rt.couch.sheet.is_none());
        assert_eq!(a.couch_checkout(i), Some(opening));
        a.couch_input(Pad::A, cx);
        choose_addons(a, cx);
        a.couch_input(Pad::Down, cx);
        a.couch_input(Pad::A, cx);
        let sheet = a.rt.couch.sheet.as_ref().unwrap();
        sheet.simulate_paint();
        let id = sheet.id;
        a.rt.couch.card.as_mut().unwrap().opening += 1;
        a.couch_sheet_pick(id, Some(0), cx);
        assert!(a.rt.couch.addons.is_none() && a.rt.couch.sheet.is_none());
        assert!(a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn hidden_games_children_and_changed_market_or_session_reject_old_controls(
    cx: &mut TestAppContext,
) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = library(a, cx, false);
        let uid = a.games[i].uid.clone();
        a.rt.prefs.private.insert(uid.clone());
        assert!(a.couch_addon_source(i).is_none());
        a.rt.prefs.private.remove(&uid);
        open(a, cx);
        a.couch_input(Pad::Down, cx);
        a.couch_input(Pad::A, cx);
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        let child = panel(a).catalog.items[1].id;
        a.rt.blocked_apps.insert(child);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.addons.is_none() && a.rt.couch.sheet.is_none());
        a.rt.blocked_apps.remove(&child);
        open(a, cx);
        let source = panel(a).source;
        a.rt.session += 1;
        a.couch_input(Pad::A, cx);
        a.couch_dlc_action(Action::Open(source), cx);
        assert!(a.rt.couch.addons.is_none());
        open(a, cx);
        a.region.restrict(false, true);
        a.couch_input(Pad::Y, cx);
        assert!(a.rt.couch.addons.is_none() && a.rt.couch.sheet.is_none());
        assert!(a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn retry_recovers_an_empty_page_and_late_results_do_not_replace_it(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        library(a, cx, false);
        open(a, cx);
        let p = a.rt.couch.addons.as_mut().unwrap();
        p.catalog.ids.resize(SIZE + 1, 123);
        p.catalog.page = 1;
        p.catalog.busy = Some(Instant::now());
        p.catalog.items.clear();
        let ticket = p.ticket;
        p.finish(ticket + 1, None);
        assert!(p.catalog.busy.is_some());
        p.finish(ticket, None);
        assert!(p.catalog.failed && p.pages() == 2);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.couch_input(Pad::LB, cx);
        assert_eq!(panel(a).catalog.page, 0);
        let p = a.rt.couch.addons.as_mut().unwrap();
        p.finish(ticket, None);
        assert!(!p.catalog.failed && !p.catalog.items.is_empty());
        p.catalog.ids.clear();
        p.catalog.items.clear();
        a.couch_input(Pad::Down, cx);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none() && panel(a).pages() == 0);
        a.couch_input(Pad::X, cx);
        assert_eq!(panel(a).pages(), 1);
        assert_eq!(panel(a).cursor, 0);
    });
}
