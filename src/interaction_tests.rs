use super::{Instant, Launcher, Store, A, D, P};
use gpui::{point, prelude::*, px, Modifiers, ScrollDelta, ScrollEvent, TestAppContext};

fn decodes(path: &str) -> bool {
    !path.is_empty()
        && std::fs::read(path).is_ok_and(|bytes| image::load_from_memory(&bytes).is_ok())
}

#[gpui::test]
fn friends_party_preview_has_four_local_games_and_six_players(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        a.rt = crate::runtime::Runtime::preview();
        a.preview_friend_party();
        a.goto(P::Friends);
        a.preview_friends_playing();
        let contacts = &a.rt.contacts;
        assert_eq!(contacts.iter().filter(|f| f.playing()).count(), 6);
        assert_eq!(
            contacts.iter().filter(|f| f.availability.online()).count(),
            8
        );
        assert_eq!(contacts.len(), 10);
        assert!(contacts.iter().all(|f| f.id == 0 && f.photo_url.is_empty()));
        for (key, count) in [("cs2", 3), ("cyberpunk", 1), ("deadlock", 1), ("witcher", 1)] {
            let i = a.index(key);
            let players = (0..contacts.len())
                .filter(|&n| a.contact_game(n) == Some(i))
                .count();
            assert_eq!(players, count, "{key}");
            for file in ["hero.jpg", "cover.jpg", "logo.png"] {
                let path = format!("{key}/{file}");
                let asset = crate::art::Files::get(&path).unwrap();
                assert!(image::load_from_memory(&asset.data).is_ok(), "{path}");
            }
        }
    });
}

#[test]
#[ignore = "explicit check of Steam photos missing from the local cache"]
fn background_missing_photos() {
    let report = super::library::Sources::detect().scan();
    let mut missing = 0;
    let mut recovered = 0;
    for contact in report
        .contacts
        .into_iter()
        .filter(|p| p.store == Store::Steam && !decodes(&p.avatar))
    {
        missing += 1;
        let p = super::library::network::public_contact(contact);
        recovered += usize::from(decodes(&p.avatar));
        std::thread::sleep(std::time::Duration::from_millis(850));
    }
    println!("Missing photos: {missing}, decoded via Steam CDN: {recovered}");
    assert_eq!(missing, recovered);
}

#[test]
#[ignore = "explicit local read-only Steam profile check"]
fn background_profile() {
    let report = super::library::Sources::detect().scan();
    let running = super::native::steam_game();
    let avatar = report
        .avatar
        .as_ref()
        .is_some_and(|p| image::open(p).is_ok());
    println!(
        "Steam profile present: {}, avatar decoded: {}, Deadlock running: {}",
        !report.name.is_empty(),
        avatar,
        running == 1422450
    );
    assert!(!report.name.is_empty() && report.user != 0);
    assert!(avatar);
    let decoded = report
        .contacts
        .iter()
        .filter(|f| !f.avatar.is_empty() && image::open(&f.avatar).is_ok())
        .count();
    println!(
        "Local contacts: {}, cached avatars decoded: {}",
        report.contacts.len(),
        decoded
    );
    assert!(!report.contacts.iter().any(|f| f.id == report.user));
    if running == 1422450 {
        assert!(report.games.iter().any(|g| g.steam == running && g.owned));
    }
}

#[test]
#[ignore = "explicit Steam Community check, only aggregate counts are logged"]
fn background_public_presence() {
    use super::{library, Availability};
    let report = library::Sources::detect().scan();
    let mut total = 0;
    let mut populated = 0;
    let mut photos = 0;
    let mut private = 0;
    let mut playing = 0;
    let mut online = 0;
    let expected = report.contacts.len();
    let start = Instant::now();
    let stream = library::network::contact_updates(report.contacts, true, false);
    let mut latest = std::collections::HashMap::new();
    while let Ok(p) = stream.recv_blocking() {
        if latest.is_empty() {
            println!("First status {}ms", start.elapsed().as_millis());
        }
        latest.insert(p.id, p);
        if latest.len() == expected {
            println!("All statuses {}ms", start.elapsed().as_millis());
        }
    }
    println!(
        "Available game history for {} profiles",
        latest.values().filter(|p| !p.played.is_empty()).count()
    );
    assert_eq!(expected, latest.len());
    for p in latest.into_values() {
        total += 1;
        private += usize::from(p.availability == Availability::Private);
        online += usize::from(p.availability.online());
        playing += usize::from(p.playing());
        populated += usize::from(p.availability != Availability::Unknown);
        photos += usize::from(decodes(&p.avatar));
    }
    println!("Steam public profiles checked: {total}, recognized responses: {populated}, decoded avatars: {photos}, private: {private}, online: {online}, playing: {playing}");
    assert!(populated > 0);
}
#[test]
#[ignore = "explicit local read-only verification"]
fn background_sources() {
    super::library::scan_summary();
    let sources = super::library::Sources::detect();
    let probe = Instant::now();
    for _ in 0..10 {
        std::hint::black_box(sources.fingerprint());
    }
    println!(
        "Average metadata check: {:.2} ms",
        probe.elapsed().as_secs_f64() * 100.
    );
    let start = Instant::now();
    let report = super::library::scan();
    println!("Local catalog scan in {} ms", start.elapsed().as_millis());
    for source in [Store::Steam, Store::Epic] {
        assert!(report.games.iter().any(|g| g.available(Some(source), true)));
    }
    let id = report.games.iter().find(|g| g.key == "arc").unwrap().steam;
    let articles = super::library::network::news(id);
    println!(
        "Appinfo tags on {} games, Deadlock {} tags, Steam libraries {}",
        report.games.iter().filter(|g| !g.tags.is_empty()).count(),
        report
            .games
            .iter()
            .find(|g| g.key == "deadlock")
            .map_or(0, |g| g.tags.len()),
        report.steam_drives.len()
    );
    let start = Instant::now();
    let output = std::cell::RefCell::new(None);
    let late_sale = super::library::network::store_stream(
        report.region,
        &[],
        &Default::default(),
        Default::default(),
        |p| {
            println!(
                "Store {} after {} ms: {} Steam offers, {} Epic prices, {} Epic cards, incomplete={}",
                if p.complete { "ready" } else { "preview" },
                start.elapsed().as_millis(),
                p.listings().count(),
                p.epic_prices.len(),
                p.epic_sales.len(),
                p.epic_incomplete
            );
            if p.epic_incomplete && p.epic_prices.is_empty() {
                assert!(p.epic_original.is_empty());
                assert!(p
                    .epic_sales
                    .iter()
                    .all(|row| row.offer.sale == 0 && row.offer.cost == "Уточнить цену"));
            }
            assert!(!output
                .borrow()
                .as_ref()
                .is_some_and(|p: &super::library::network::Storefront| p.complete));
            *output.borrow_mut() = Some(p);
        },
    );
    let page = output.into_inner().unwrap();
    assert!(page.complete);
    if report.region.steam() == "ua" {
        let prices: Vec<_> = page.listings().map(|offer| offer.cost.as_str()).collect();
        let uah = prices.iter().filter(|cost| cost.contains('₴')).count();
        assert!(
            uah > 0
                && prices
                    .iter()
                    .all(|cost| !cost.contains('€') && !cost.contains("EUR"))
        );
        println!(
            "Steam prices in UAH: {uah} of {} including unpriced and free games",
            prices.len()
        );
    }
    assert!(!page.best.iter().any(|o| matches!(
        o.name.as_str(),
        "Steam Deck" | "Steam Machine" | "Steam Frame"
    )));
    assert!(!page.listings().any(|o| o.intro.contains(['\n', '\r'])));
    println!(
        "Steam regional deals {}, seasonal = {}, Epic discounts {}, events {}",
        page.sale.len(),
        page.seasonal || late_sale,
        page.epic_sales.len(),
        page.events.len()
    );
    println!("Epic public offers: {}", page.epic.len());
    let badge = report
        .games
        .iter()
        .find(|g| g.key == "arc")
        .and_then(|g| g.awards.first())
        .unwrap();
    assert!(
        badge.image.is_some()
            || badge
                .remote
                .as_ref()
                .and_then(|u| super::library::network::image_cache(u))
                .is_some()
    );
    println!(
        "Steam store {} offers, {} new, {} ranks, {} news",
        page.offers.len(),
        page.new.len(),
        page.chart.len(),
        articles.len()
    );
    assert!(!page.chart.is_empty());
    assert!(page
        .chart
        .iter()
        .all(
            |rank| super::library::network::release_window(super::library::now())
                .contains(&rank.released)
        ));
    println!(
        "Newest chart, first 3: {:?}",
        page.chart
            .iter()
            .take(3)
            .map(|r| (&r.offer.name, &r.date))
            .collect::<Vec<_>>()
    );
    assert!(!page.offers.is_empty());
    assert!(!articles.is_empty());
    assert!(report.drives.values().all(|(total, free)| free <= total));
    assert!(super::library::network::friends(0).is_none());
}
#[test]
fn platform_links_do_not_execute_commands() {
    use super::native::web_link;
    for url in [
        "steam://run/730",
        "steam://install/730",
        "com.epicgames.launcher://apps/fn",
        "file:///game.exe",
        "https://u@host/path",
        "https://store.steampowered.com/\n",
    ] {
        assert!(!web_link(url))
    }
    assert!(web_link("https://store.steampowered.com/app/730"));
}

#[test]
fn library_merges_and_disk_usage() {
    use super::{library::*, Launch, Target};
    let mut list = catalog();
    let slot = index(
        &mut list,
        1808500,
        "ARC Raiders",
        Store::Steam,
        "steam:1808500".into(),
    );
    attach(
        &mut list[slot],
        Launch {
            target: Target::Steam(1808500),
            dir: r"C:\Games\ARC".into(),
            bytes: 34 * GB,
        },
    );
    let other = index(&mut list, 0, "Arc-Raiders", Store::Epic, "epic:arc".into());
    assert_eq!(slot, other);
    attach(
        &mut list[other],
        Launch {
            target: Target::Epic("arc".into()),
            dir: r"D:\Games\ARC".into(),
            bytes: 35 * GB,
        },
    );
    assert_eq!(bytes(&list[slot], 'D'), 35 * GB);
    assert_eq!(bytes(&list[slot], '*'), 69 * GB);
    assert_eq!(bytes(&list[slot], 'C'), 34 * GB);
}

#[gpui::test]
fn shelf_order_and_membership(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        use super::Cmd;
        a.act(A::Ui(Cmd::MoveShelf(3, -1)), cx);
        a.drop_game(3, 4, 3, Some(0));
        assert_eq!(a.studio.shelves[3].items[0], 4);
        a.act(A::Ui(Cmd::Member(3, 4)), cx);
        assert!(!a.studio.shelves[3].items.contains(&4));
        a.studio.only_favorites = true;
        assert!(a.results().iter().all(|i| a.games[*i].favorite));
    })
}

#[gpui::test]
fn preview_navigation(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut view = Launcher::new(focus, Instant::now());
        view.snapshot = None;
        view.motion = false;
        view
    });
    let sz = ui.update(|w, _| w.viewport_size());
    let h = f32::from(sz.height);
    let (nav, step) = super::view::navigation(h);
    let nav_y = nav + step * 1.5;
    ui.simulate_click(point(px(84.), px(nav_y)), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.page == P::Games));
    ui.simulate_event(ScrollEvent {
        position: point(px(452.), px(332.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-270.))),
        ..Default::default()
    });
    assert!(app.read_with(ui, |a, _| a.scroll > 0.));
    ui.simulate_keystrokes("ctrl-k a l a n");
    assert_eq!(app.read_with(ui, |a, _| a.results()), vec![5]);
    ui.simulate_keystrokes("enter");
    assert!(app.read_with(ui, |a, _| a.page == P::Game(5)));
    ui.simulate_click(point(px(84.), px(nav_y)), Modifiers::default());
    let width = f32::from(sz.width);
    let pad = app.read_with(ui, |a, _| a.studio.pad);
    ui.simulate_click(point(px(width - pad - 264.), px(60.)), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.popup == D::Add));
    ui.simulate_keystrokes("a l a n space w a k e space i i enter");
    assert!(app.read_with(ui, |a, _| a.page == P::Game(23)
        && a.games[23].store == Store::Local));
}
#[gpui::test]
fn simulated_disk_changes(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let c = a.usage('C');
        let total = a.usage('*');
        a.act(A::Move(0, 'C'), cx);
        assert_eq!(a.usage('C'), c + a.games[0].gb);
        assert_eq!(a.usage('*'), total);
        a.act(A::Delete(0), cx);
        assert_eq!(a.usage('C'), c);
        assert_eq!(a.usage('*'), total - a.games[0].gb);
        assert!(a.games[0].owned);
    });
}

#[gpui::test]
fn desktop_sizes_and_controls(cx: &mut TestAppContext) {
    use super::view::{self, home};
    let (app, ui) = cx.add_window_view(|window, cx| {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        let mut a = Launcher::new(handle, Instant::now());
        a.rt = super::runtime::Runtime::preview();
        a.motion = false;
        a.snapshot = None;
        a
    });
    let pos = |x: f32, y: f32| point(px(x), px(y));
    for (width, height) in [
        (920., 600.),
        (960., 660.),
        (1024., 640.),
        (1280., 720.),
        (1366., 768.),
        (1440., 900.),
        (1680., 1080.),
        (1920., 1080.),
    ] {
        ui.simulate_resize(gpui::size(px(width), px(height)));
        ui.run_until_parked();
        let h = height;
        let side = view::sidebar_width(width);
        let (pad, hero) = app.read_with(ui, |a, _| (a.studio.pad, a.studio.hero));
        let [_, top, w, hh] = hero;
        let x = side + pad;
        assert!(
            (x + w + pad - width).abs() < 1.,
            "wrong viewport {width} {w}"
        );
        let (cols, cw, gap) = home::grid(w, h);
        let y = top + hh + home::shelf_gap(h);
        assert!(
            y + home::tile_height(w, h) + 55. <= h + 1.,
            "clipped tiles at {width} x {h}, bottom {}",
            y + home::tile_height(w, h) + 55.
        );
        assert!((cw * cols as f32 + gap * (cols - 1) as f32 - w).abs() < 1.);
        ui.simulate_click(
            pos(x + cw * 1.5 + gap, y + home::tile_height(w, h) * 0.5),
            Modifiers::default(),
        );
        assert_eq!(app.read_with(ui, |a, _| a.slide), 1);
        ui.simulate_keystrokes("left");
        let current = app.read_with(ui, |a, _| a.current());
        ui.simulate_click(pos(x + w * 0.55, top + hh * 0.41), Modifiers::default());
        assert!(app.read_with(ui, |a, _| a.page == P::Game(current)));
        ui.simulate_keystrokes("end");
        assert!(app.read_with(ui, |a, _| a.scroll == a.limit && a.limit > 0.));
        assert!(app.read_with(ui, |a, _| a.demo));
        ui.simulate_click(pos(x + 265., 20.), Modifiers::default());
        assert!(
            app.read_with(ui, |a, _| a.popup == D::Play(current)),
            "docked play at {width}"
        );
        ui.simulate_keystrokes("escape");
        ui.simulate_click(pos(x + 12., 44.), Modifiers::default());
        assert!(
            app.read_with(ui, |a, _| a.page == P::Home),
            "sticky back at {width}"
        );
        let second = pos(x + cw * 1.5 + gap, y + home::tile_height(w, h) * 0.5);
        ui.simulate_click(second, Modifiers::default());
        assert!(
            app.read_with(ui, |a, _| a.page == P::Home && a.slide == 1),
            "select second card on {width} {height}, slide {}, page home {}",
            app.read_with(ui, |a, _| a.slide),
            app.read_with(ui, |a, _| a.page == P::Home)
        );
        ui.simulate_click(second, Modifiers::default());
        assert!(app.read_with(ui, |a, _| matches!(a.page,P::Game(i) if i!=current)));
        ui.simulate_keystrokes("escape");
        ui.simulate_keystrokes("left");
        assert!(app.read_with(ui, |a, _| a.page == P::Home && a.slide == 0));
        let (nav, step) = view::navigation(h);
        for (n, page) in [
            (1, P::Games),
            (2, P::Shop),
            (3, P::Friends),
            (4, P::Showcase),
            (0, P::Home),
        ] {
            ui.simulate_click(
                pos(78., nav + step * (n as f32 + 0.5)),
                Modifiers::default(),
            );
            assert!(
                app.read_with(ui, |a, _| a.page == page),
                "nav {n} at {width}"
            );
            if page == P::Shop {
                ui.simulate_keystrokes("left");
                assert_eq!(app.read_with(ui, |a, _| a.studio.spotlight), 5);
                ui.simulate_keystrokes("right");
                assert_eq!(app.read_with(ui, |a, _| a.studio.spotlight), 0);
            }
            ui.simulate_keystrokes("end");
            assert!(app.read_with(ui, |a, _| a.scroll == a.limit && a.limit.is_finite()));
            ui.simulate_keystrokes("home");
            assert_eq!(app.read_with(ui, |a, _| a.scroll), 0.);
        }
        ui.simulate_click(pos(72., h - 44.), Modifiers::default());
        assert!(app.read_with(ui, |a, _| a.popup == D::Account));
        // Bottom-anchored account menu. Steam adds an eighth row.
        let menu_rows = app.read_with(ui, |a, _| {
            if a.region.includes(Store::Steam) {
                8.
            } else {
                7.
            }
        });
        ui.simulate_click(
            pos(72., h - 84. - (12. + menu_rows * 38.) + 25.),
            Modifiers::default(),
        );
        assert!(app.read_with(ui, |a, _| a.page == P::Showcase));
        let pad = app.read_with(ui, |a, _| a.studio.pad);
        ui.simulate_click(pos(width - pad - 104., 61.), Modifiers::default());
        assert!(app.read_with(ui, |a, _| a.popup == D::Profile));
        ui.simulate_keystrokes("escape");
        ui.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn multiple_sources_and_cached_presence(cx: &mut TestAppContext) {
    use super::{library, Launch, Target};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        let mut r = library::Report {
            games: library::catalog(),
            ..Default::default()
        };
        let id = library::index(
            &mut r.games,
            0,
            "Two Islands",
            Store::Epic,
            "epic:two".into(),
        );
        library::attach(
            &mut r.games[id],
            Launch {
                target: Target::Epic("two".into()),
                dir: r"D:\Epic\Two".into(),
                bytes: 1000,
            },
        );
        r.games[id].favorite = true;
        let mut online = library::catalog();
        let j = library::index(
            &mut online,
            317121,
            "Two-Islands",
            Store::Steam,
            "steam:317121".into(),
        );
        library::attach(
            &mut online[j],
            Launch {
                target: Target::Steam(317121),
                dir: Default::default(),
                bytes: 0,
            },
        );
        a.apply_report(r);
        a.merge_steam(online.remove(j));
        assert_eq!(a.results(), vec![id]);
        assert!(a.games[id].favorite);
        assert_eq!(
            a.games[id].platforms().collect::<Vec<_>>(),
            vec![Store::Epic, Store::Steam]
        );
        a.filter = Some(Store::Steam);
        assert_eq!(a.results(), vec![id]);
        a.installed = true;
        assert!(a.results().is_empty());
        a.filter = Some(Store::Epic);
        assert_eq!(a.results(), vec![id]);
        let mut friend = super::runtime::Runtime::preview().contacts.remove(0);
        friend.store = Store::Epic;
        friend.game = "Two-Islands".into();
        friend.availability = super::Availability::Online;
        a.rt.contacts.push(friend);
        assert_eq!(a.contact_game(0), Some(id));
        assert_eq!(a.players(&a.games[id]).collect::<Vec<_>>(), vec![0]);
        // The friend's own public presence remains visible, but it no longer
        // links to the current player's private library entry.
        a.rt.prefs.private.insert(a.games[id].uid.clone());
        assert_eq!(a.contact_game(0), None);
        assert_eq!(a.contact_title(0), "Two-Islands");
    });
}

#[gpui::test]
fn refresh_keeps_location_and_defers_while_busy(cx: &mut TestAppContext) {
    use super::library;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        let make = |prefix: bool| {
            let mut r = library::Report {
                games: library::catalog(),
                user: 42,
                ..Default::default()
            };
            if prefix {
                library::index(&mut r.games, 0, "Other Title", Store::Local, "other".into());
            }
            let i = library::index(
                &mut r.games,
                0,
                "Selected Title",
                Store::Local,
                "selected".into(),
            );
            r.games[i].owned = true;
            (r, i)
        };
        let (first, i) = make(false);
        a.apply_report(first);
        a.goto(P::Game(i));
        a.scroll = 120.;
        a.target = 120.;
        let ticket = a.refresh_ticket().unwrap();
        a.popup = D::Profile;
        assert!(a.refresh_ticket().is_none());
        a.popup = D::None;
        a.rt.playing.insert("selected".into());
        assert!(a.refresh_ticket().is_none());
        a.rt.playing.clear();
        a.studio.rearrange = true;
        assert!(a.refresh_ticket().is_none());
        a.studio.rearrange = false;
        let (second, j) = make(true);
        assert_ne!(i, j);
        a.apply_report(second);
        assert_ne!(a.refresh_ticket().unwrap(), ticket);
        assert!(a.page == P::Game(j));
        assert_eq!(a.scroll, 120.);
        assert_eq!(a.target, 120.);
        assert_eq!(a.history.len(), 1);
    });
}

#[gpui::test]
fn reorder_search_and_many_shelves(cx: &mut TestAppContext) {
    use super::Cmd;
    let (app, ui) = cx.add_window_view(|window, cx| {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        let mut a = Launcher::new(handle, Instant::now());
        a.snapshot = None;
        a.motion = false;
        a.goto(P::Games);
        a
    });
    ui.simulate_resize(gpui::size(px(920.), px(600.)));
    app.update(ui, |a, cx| {
        a.goto(P::Games);
        let all = a
            .studio
            .shelves
            .iter()
            .position(|s| s.special == 2)
            .unwrap();
        a.drop_game(all, 6, all, Some(0));
        for n in 0..15 {
            a.input = format!("Подборка {n}");
            a.act(A::Ui(Cmd::Create), cx);
        }
        assert_eq!(a.studio.shelves.len(), 20);
        a.act(A::Show(D::Albums(6)), cx);
    });
    ui.run_until_parked();
    ui.simulate_event(ScrollEvent {
        position: point(px(463.), px(356.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-500.))),
        ..Default::default()
    });
    assert_eq!(app.read_with(ui, |a, _| a.target), 0.);
    ui.simulate_keystrokes("escape ctrl-k a l a n");
    assert!(app.read_with(ui, |a, _| !a.studio.rearrange && a.results() == vec![5]));
    ui.simulate_keystrokes("escape");
    app.update(ui, |a, cx| {
        a.act(A::List, cx);
        assert_eq!(a.results()[0], 6);
    });
}

#[gpui::test]
fn list_folders_allow_batch_selection_reorder_and_open(cx: &mut TestAppContext) {
    use super::Cmd;
    let (app, ui) = cx.add_window_view(|window, cx| {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        let mut a = Launcher::new(handle, Instant::now());
        a.snapshot = None;
        a.motion = false;
        a.goto(P::Games);
        a.list = true;
        a
    });
    ui.simulate_resize(gpui::size(px(1120.), px(720.)));
    ui.run_until_parked();
    let n = app.update(ui, |a, cx| {
        a.input = "С друзьями".into();
        a.act(A::Ui(Cmd::Create), cx);
        let D::FolderContents(n) = a.popup else {
            panic!("new folder did not open")
        };
        for id in [0, 1, 2, 3, 3] {
            a.act(A::Ui(Cmd::Member(n, id)), cx);
        }
        assert_eq!(a.studio.shelves[n].items, [0, 1, 2]);
        a.drop_game(n, 0, n, Some(2));
        assert_eq!(a.studio.shelves[n].items, [1, 0, 2]);
        a.act(A::Dismiss, cx);
        a.act(A::Ui(Cmd::ChangeView), cx);
        assert!(a.list && a.studio.flat);
        a.act(A::Ui(Cmd::ChangeView), cx);
        assert!(a.list && !a.studio.flat);
        a.act(A::Ui(Cmd::FoldAll(true)), cx);
        assert!(a.studio.shelves.iter().all(|s| s.folded));
        n
    });
    ui.run_until_parked();
    let y = 209. + n as f32 * 38.;
    ui.simulate_click(point(px(360.), px(y)), Modifiers::default());
    assert!(app.read_with(ui, |a, _| !a.studio.shelves[n].folded));
    ui.simulate_click(point(px(360.), px(y + 75.)), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.page == P::Game(1)));
}

#[gpui::test]
fn empty_library_profile_and_real_store_filters(cx: &mut TestAppContext) {
    use super::library;
    let (app, ui) = cx.add_window_view(|window, cx| {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        let mut a = Launcher::new(handle, Instant::now());
        a.snapshot = None;
        a.demo = false;
        a.apply_report(library::Report {
            games: library::catalog(),
            ..Default::default()
        });
        a.motion = false;
        // A ready empty store prevents any network calls in this test.
        a.rt.shop = Some(library::network::Storefront {
            complete: true,
            ..Default::default()
        });
        a
    });
    ui.simulate_resize(gpui::size(px(920.), px(600.)));
    ui.run_until_parked();
    let [_, top, _, height] = app.read_with(ui, |a, _| a.studio.hero);
    let pos = |x: f32, y: f32| point(px(x), px(y));
    ui.simulate_click(pos(366., top + 0.65 * height + 24.), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.page == P::Games && a.results().is_empty()));
    ui.simulate_click(pos(355., 338.), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.popup == D::Players
        && !a.rt.live
        && !a.rt.epic_live));
    ui.simulate_keystrokes("escape");
    app.update(ui, |a, cx| {
        a.act(A::Go(P::Shop), cx);
    });
    ui.run_until_parked();
    // An empty completed response now has a single retry action. Exercise
    // filter scroll retention with actual multi-provider rows in that view.
    assert!(app.read_with(ui, |a, _| a.page == P::Shop && a.scroll == 0.));
    app.update(ui, |a, cx| {
        a.preview_storefront();
        let data = a.rt.shop.as_ref().unwrap();
        assert!(!data.epic_sales.is_empty() && data.listings().next().is_some());
        cx.notify();
    });
    ui.run_until_parked();
    ui.simulate_keystrokes("pagedown");
    let offset = app.read_with(ui, |a, _| a.scroll);
    assert!(offset > 0.);
    for store in [Some(Store::Steam), Some(Store::Epic), None] {
        app.update(ui, |a, cx| a.act(A::StoreFilter(store), cx));
        ui.run_until_parked();
        assert_eq!(app.read_with(ui, |a, _| a.scroll), offset);
    }
    for page in [P::Storage, P::Friends, P::Stats, P::Home] {
        app.update(ui, |a, cx| a.act(A::Go(page), cx));
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == page
            && a.scroll == 0.
            && a.limit.is_finite()));
    }
}

#[gpui::test]
fn source_selection_survives_reordering(cx: &mut TestAppContext) {
    use super::{library, Cmd, Launch, Target};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let steam = Target::Steam(a.games[0].steam);
        let epic = Target::Epic("epic".into());
        let local = Target::File("local.exe".into());
        let source = |target| Launch {
            target,
            dir: r"D:\Example".into(),
            bytes: 64,
        };
        a.games[0].sources = vec![
            source(steam.clone()),
            source(epic.clone()),
            source(local.clone()),
        ];
        a.act(A::Ui(Cmd::Primary(0, 1)), cx);
        assert_eq!(a.games[0].store, Store::Epic);
        let saved = serde_json::to_string(&a.rt.prefs).unwrap();
        let prefs: library::Prefs = serde_json::from_str(&saved).unwrap();
        a.games[0].sources = vec![
            source(local.clone()),
            source(steam.clone()),
            source(epic.clone()),
        ];
        prefs.restore_source(&mut a.games[0]);
        assert_eq!(a.games[0].sources[0].target, epic);
        a.games[0].sources = vec![source(steam.clone()), source(local)];
        prefs.restore_source(&mut a.games[0]);
        assert_eq!(a.games[0].sources[0].target, steam);
    });
}

#[gpui::test]
fn reduced_motion_and_card_return(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.goto(P::Games);
        a.scroll = 144.;
        a.target = 144.;
        let origin = [84., 206., 210., 315.];
        a.open_game(0, origin);
        let flight = a.studio.flight.unwrap();
        assert_eq!(flight.from, origin);
        assert!(flight.old == P::Games && flight.game == 0);
        a.act(A::Back, cx);
        assert!(a.studio.flight.is_none() && a.scroll == 144.);
        a.act(A::ToggleMotion, cx);
        a.open_game(0, origin);
        assert!(a.page == P::Game(0) && a.studio.flight.is_none());
    });
}

#[test]
fn detects_a_process_already_running_in_the_install_folder() {
    use crate::native;
    let path = std::env::current_exe().unwrap();
    let dir = path.parent().unwrap();
    assert!(native::active(dir));
    let mixed = dir.to_string_lossy().replace('\\', "/");
    assert!(native::active(std::path::Path::new(&format!("{mixed}/"))));
    assert!(!native::active(&dir.join("unrelated-game")));
}

#[gpui::test]
fn external_epic_session_selects_the_game_without_a_dash_launch(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(ui, |a, _| {
        let i = a.index("aw2");
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        crate::library::attach(
            &mut a.games[i],
            crate::Launch {
                target: crate::Target::Epic("test".into()),
                dir,
                bytes: 1,
            },
        );
        assert!(crate::native::active(
            &a.games[i].sources.last().unwrap().dir
        ));
        let source = a.games[i].sources.iter().find(|s| matches!(&s.target, crate::Target::Epic(id) if id == "test")).unwrap();
        a.rt.external_games.insert(crate::native::activity_index::Source::new(&a.games[i].uid, source));
        assert_eq!(a.current(), i);
        assert_eq!(a.hero_status(&a.games[i]), "ВЫ СЕЙЧАС В ИГРЕ");
        assert!(a.rt.playing.is_empty());
        a.rt.external_games.clear();
        assert!(!a.is_playing(&a.games[i]));
    });
}

#[gpui::test]
fn play_on_home_does_not_open_a_library_page(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(ui, |a, cx| {
        let i = a.index("deadlock");
        a.page = P::Home;
        a.games[i].drive = 'D';
        let depth = a.history.len();
        a.demo = true;
        a.act(A::Run(i), cx);
        assert!(a.page == P::Home && a.popup == D::Play(i));
        a.demo = false;
        a.popup = D::None;
        a.games[i].sources = vec![crate::model::Launch {
            target: crate::model::Target::Steam(1422450),
            dir: Default::default(),
            bytes: 0,
        }];
        a.act(A::Run(i), cx);
        assert!(a.page == P::Home);
        assert_eq!(a.history.len(), depth);
    });
}

#[gpui::test]
fn deadlock_steam_presence_selects_home_banner_without_recording_a_second_session(
    cx: &mut TestAppContext,
) {
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.motion = false;
        a.slide = 2;
        a
    });
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    let deadlock = app.update(ui, |a, cx| {
        let i = a.index("deadlock");
        let minutes = a.games[i].time;
        a.games[0].stamp = u64::MAX;
        let uid = a.games[i].uid.clone();
        a.rt.starting.insert(uid.clone());
        a.rt.playing.insert(uid.clone());
        assert_eq!(a.hero_status(&a.games[i]), "ИГРА ЗАПУСКАЕТСЯ");
        assert!(!a.is_playing(&a.games[i]));
        a.rt.starting.remove(&uid);
        assert!(a.is_playing(&a.games[i]));
        a.rt.playing.remove(&uid);
        assert!(a.set_steam_game(1422450));
        assert_eq!(a.current(), i);
        assert_eq!(a.hero_status(&a.games[i]), "ВЫ СЕЙЧАС В ИГРЕ");
        assert!(!a.is_playing(&a.games[0]));
        assert!(a.rt.playing.is_empty() && a.rt.prefs.played.is_empty());
        assert_eq!(a.games[i].time, minutes);
        cx.notify();
        i
    });
    ui.run_until_parked();
    let (x, y) = app.read_with(ui, |a, _| {
        let [_, top, _, h] = a.studio.hero;
        let side = super::view::sidebar_width(1366.);
        (side + a.studio.pad + 64., top + h * 0.742 + 22.)
    });
    ui.simulate_click(point(px(x), px(y)), Modifiers::default());
    app.update(ui, |a, cx| {
        assert!(a.page == P::Game(deadlock) && a.popup == D::None);
        a.act(A::Back, cx);
        a.act(A::Slide(1), cx);
        assert!(!a.set_steam_game(1422450));
        assert_eq!(a.slide, 1);
        assert!(a.set_steam_game(0));
        assert_eq!(a.hero_status(&a.games[deadlock]), "ПРОДОЛЖИТЬ ИГРУ");
        assert!(a.rt.playing.is_empty());
    });
}

#[gpui::test]
fn transition_frames_from_cover_and_home_banner(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    for cover in [true, false] {
        let i = app.update(ui, |a, _| {
            let origin = if cover {
                [12., 389., 170., 255.]
            } else {
                a.studio.hero
            };
            let game = if cover {
                a.index("deadlock")
            } else {
                a.current()
            };
            a.open_game(game, origin);
            game
        });
        for t in [0., 0.1, 0.37, 0.65, 0.92, 1.] {
            app.update(ui, |a, cx| {
                a.studio.freeze = Some(t);
                cx.notify();
            });
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert!(a.page == P::Game(i));
                assert_eq!(a.studio.flight.is_some(), t < 1.);
                assert_eq!(a.studio.progress, t);
                assert!(a.limit.is_finite() && a.limit > 0.);
            });
        }
        app.update(ui, |a, cx| {
            if !cover {
                a.scroll = 318.;
                a.target = a.scroll;
            }
            a.studio.freeze = Some(1.);
            a.act(A::Back, cx);
            assert!(a.studio.flight.is_some_and(|f| f.closing && f.game == i));
        });
        for t in [1., 0.85, 0.42, 0.1, 0.] {
            app.update(ui, |a, cx| {
                a.studio.freeze = Some(t);
                cx.notify();
            });
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert!(a.page == P::Home && a.scroll == 0.);
                assert_eq!(a.studio.flight.is_some(), t > 0.);
            });
        }
        app.update(ui, |a, _| a.studio.freeze = None);
    }
}

#[gpui::test]
fn returning_mid_animation_keeps_position_and_dialog_closes_gradually(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    ui.run_until_parked();
    app.update(ui, |a, cx| {
        a.open_game(a.current(), a.studio.hero);
        a.studio.progress = 0.39;
        a.act(A::Back, cx);
        assert!(a.studio.flight.unwrap().closing);
        assert_eq!(a.studio.progress, 0.39);
        a.studio.cancel_motion();
        a.popup = D::Profile;
        a.studio.shown_popup = D::Profile;
        a.studio.popup_enter = 1.;
        a.act(A::Dismiss, cx);
    });
    ui.run_until_parked();
    app.read_with(ui, |a, _| {
        assert!(a.popup == D::None && a.studio.shown_popup == D::Profile);
        assert!(a.studio.popup_enter < 1.);
    });
}

#[gpui::test]
fn game_and_home_accept_clicks_while_the_art_settles(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    let side = super::view::sidebar_width(1366.);
    let (game, origin, left, initial) = app.update(ui, |a, cx| {
        assert!(a.demo);
        let id = a.current();
        let origin = a.studio.hero;
        a.open_game(id, origin);
        a.studio.freeze = Some(0.86);
        cx.notify();
        (id, origin, side + a.studio.pad, a.games[id].favorite)
    });
    ui.run_until_parked();
    let fav = point(
        px(left + 207.),
        px(super::view::banner_height(1366. - side, 768.) - 6.),
    );
    ui.simulate_click(fav, Modifiers::default());
    app.update(ui, |a, cx| {
        assert!(a.studio.flight.is_some());
        assert_ne!(a.games[game].favorite, initial);
        a.act(A::Back, cx);
        a.studio.freeze = Some(0.10);
    });
    ui.run_until_parked();
    let [_, top, w, h] = origin;
    let (_, cw, gap) = super::view::home::grid(w, 768.);
    let next = point(px(left + cw * 1.5 + gap), px(top + h + 75.));
    ui.simulate_click(next, Modifiers::default());
    app.read_with(ui, |a, _| {
        assert!(a.studio.flight.is_some_and(|f| f.closing));
        assert_eq!(a.slide, 1);
    });
}

#[gpui::test]
fn returning_to_a_home_card_then_reopening_it_keeps_both_position_and_velocity(
    cx: &mut TestAppContext,
) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    let (id, origin, click) = app.update(ui, |a, cx| {
        let [_, y, w, h] = a.studio.hero;
        let (_, cw, _) = super::view::home::grid(w, 768.);
        let id = a.current();
        let top = y + h + super::view::home::shelf_gap(768.);
        let origin = a.studio.hero;
        let click = point(
            px(super::view::sidebar_width(1366.) + a.studio.pad + cw * 0.5),
            px(top + 50.),
        );
        a.open_game(id, origin);
        a.studio.progress = 1.;
        a.go_back();
        a.studio.freeze = Some(0.07);
        cx.notify();
        (id, origin, click)
    });
    ui.run_until_parked();
    app.update(ui, |a, _| {
        assert!(a.studio.flight.unwrap().closing);
        assert_eq!(a.studio.flight.unwrap().from, origin);
    });
    ui.simulate_click(click, Modifiers::default());
    app.read_with(ui, |a, _| {
        let flight = a.studio.flight.unwrap();
        assert!(a.page == P::Game(id) && !flight.closing);
        assert_eq!(flight.start, 0.07);
    });
    // The test renderer freezes the pose and zeroes velocity on every paint.
    // Send both reversals before it paints again to verify momentum separately.
    app.update(ui, |a, _| {
        a.studio.progress = 0.42;
        a.studio.flight_velocity = 7.;
        a.go_back();
        assert_eq!(a.studio.flight.unwrap().start_velocity, 7.);
        a.studio.progress = 0.07;
        a.studio.flight_velocity = -1.65;
        a.open_game(id, origin);
        assert_eq!(a.studio.flight.unwrap().start_velocity, -1.65);
    });
}

#[gpui::test]
fn scrolling_starts_while_opening_is_still_decelerating(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    app.update(ui, |a, cx| {
        a.open_game(a.current(), a.studio.hero);
        a.studio.freeze = Some(0.90);
        cx.notify();
    });
    ui.run_until_parked();
    ui.simulate_event(ScrollEvent {
        position: point(px(450.), px(340.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-240.))),
        ..Default::default()
    });
    app.update(ui, |a, cx| {
        assert!(a.target > 0., "scroll input lost, limit = {}", a.limit);
        a.last_frame -= std::time::Duration::from_millis(16);
        cx.notify();
    });
    ui.run_until_parked();
    app.read_with(ui, |a, _| {
        assert!(a.studio.flight.is_some());
        assert!(
            a.scroll > 0.,
            "blocked at {}, target {}",
            a.studio.progress,
            a.target
        );
    });
}

#[gpui::test]
fn right_click_and_direct_card_drag(cx: &mut TestAppContext) {
    use gpui::MouseButton::*;
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.snapshot = None;
        a.motion = false;
        a.goto(P::Games);
        a
    });
    ui.simulate_resize(gpui::size(px(1520.), px(860.)));
    ui.run_until_parked();
    let first = point(px(305.), px(315.));
    let second = point(px(510.), px(315.));
    ui.simulate_mouse_down(first, Right, Modifiers::default());
    ui.simulate_mouse_up(first, Right, Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.popup == D::Context(1)));
    app.update(ui, |a, cx| a.act(A::Back, cx));
    ui.run_until_parked();
    ui.simulate_mouse_down(second, Left, Modifiers::default());
    ui.simulate_mouse_move(point(px(471.), px(315.)), Left, Modifiers::default());
    ui.simulate_mouse_move(first, Left, Modifiers::default());
    ui.simulate_mouse_up(first, Left, Modifiers::default());
    ui.run_until_parked();
    app.read_with(ui, |a, _| {
        assert!(a.page == P::Games);
        let ids: Vec<_> = a.studio.shelves[0]
            .items
            .iter()
            .copied()
            .filter(|&i| a.games[i].favorite)
            .collect();
        assert_eq!(&ids[..2], &[2, 1]);
    });
}

#[gpui::test]
fn selected_spotlight_opens_details(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.snapshot = None;
        a.motion = false;
        a.goto(P::Shop);
        a
    });
    ui.simulate_resize(gpui::size(px(1520.), px(860.)));
    ui.run_until_parked();
    let id = app.read_with(ui, |a, _| a.spotlight().unwrap());
    assert_eq!(id, 6);
    ui.simulate_click(point(px(306.), px(428.)), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.page == P::Game(id)));
}

#[gpui::test]
fn hidden_sync_startup_and_cancel(cx: &mut TestAppContext) {
    use super::{library, Cmd, GameAction::*};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let mut report = library::Report {
            games: super::fixtures::library(),
            ..Default::default()
        };
        report.hidden_steam.insert(a.games[6].steam);
        report.prefs.start_page = 1;
        a.apply_report(report);
        assert!(a.page == P::Games);
        assert_eq!(
            a.studio
                .shelves
                .iter()
                .map(|s| s.special)
                .collect::<Vec<_>>(),
            [1, 3, 2]
        );
        assert!(!a.results().contains(&6));
        assert!(!a.spotlights().contains(&6));
        a.act(A::Ui(Cmd::Game(2, Hide)), cx);
        assert!(!a.results().contains(&2) && !a.featured().contains(&2));
        a.act(A::Ui(Cmd::Game(2, Restore)), cx);
        assert!(a.results().contains(&2));
        let key = a.games[2].uid.clone();
        a.rt.starting.insert(key.clone());
        a.rt.playing.insert(key.clone());
        a.rt.pending.insert(key.clone(), 3);
        assert_eq!(a.hero_status(&a.games[2]), "ИГРА ЗАПУСКАЕТСЯ");
        a.act(A::Ui(Cmd::Game(2, Cancel)), cx);
        assert!(
            !a.rt.starting.contains(&key)
                && !a.rt.playing.contains(&key)
                && !a.rt.pending.contains_key(&key)
        );
        // After the client accepted the command there is no cancellation ticket.
        a.rt.playing.insert(key.clone());
        a.rt.starting.insert(key.clone());
        a.act(A::Ui(Cmd::Game(2, Cancel)), cx);
        assert!(a.rt.playing.contains(&key) && a.rt.starting.contains(&key));
    });
}

#[gpui::test]
fn choose_platform_every_time_until_installed(cx: &mut TestAppContext) {
    use super::{library, Cmd, Launch, Target};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let id = library::index(
            &mut a.games,
            999999,
            "Unlisted Adventure",
            Store::Steam,
            "steam:999999".into(),
        );
        for target in [Target::Steam(999999), Target::Epic("ns:item:game".into())] {
            library::attach(
                &mut a.games[id],
                Launch {
                    dir: Default::default(),
                    bytes: 0,
                    target,
                },
            );
        }
        assert!(a.needs_choice(id));
        a.demo = false;
        a.act(A::Go(P::Game(id)), cx);
        assert!(a.popup == D::Choose(id, false));
        a.demo = true;
        a.act(A::Ui(Cmd::SelectSource(id, 1, false)), cx);
        assert!(a.page == P::Game(id) && a.games[id].store == Store::Epic);
        a.execute(id, cx);
        assert!(a.popup == D::Choose(id, true));
        a.games[id].sources[0].dir = "D:/sample".into();
        assert!(!a.needs_choice(id));
    });
}
#[test]
#[ignore = "Read-only public store queries"]
fn public_store_search() {
    let dbd = super::library::search::find("Dead by Daylight", Default::default());
    assert!(dbd
        .rows
        .iter()
        .any(|r| r.epic && r.steam.as_ref().is_some_and(|s| s.0 == 381210)));
    let aw = super::library::search::find("Alan Wake 2", Default::default());
    assert!(aw.steam_ok && aw.epic_ok);
    assert!(aw.rows.iter().any(|r| r.epic && r.title == "Alan Wake 2"));
    let cyber = super::library::search::find("Cyberpunk 2077", Default::default());
    assert!(cyber
        .rows
        .iter()
        .any(|r| r.epic && r.steam.as_ref().is_some_and(|s| s.0 == 1091500)));
}

#[gpui::test]
fn game_links_and_installation_keep_dash_open(cx: &mut TestAppContext) {
    use super::{
        library,
        studio::{Cmd, Link},
        Launch, Target,
    };
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = a.index("dbd");
        a.demo = false;
        a.games[i].store = Store::Epic;
        a.games[i].owned = false;
        a.goto(P::Game(i));
        assert_eq!(a.stores(i), (381210, true));
        assert!(matches!(a.product(i), A::Show(D::Prices(_))));
        a.rt.news.insert(381210, vec![]);
        a.rt.matches.insert(
            a.games[i].uid.clone(),
            Some((381210, "dead-by-daylight".into())),
        );
        a.command(Cmd::Link(381210, Link::Store), cx);
        assert!(a.page == P::Game(i));
        assert_eq!(
            a.rt.opened,
            vec!["https://store.steampowered.com/app/381210"]
        );
        library::attach(
            &mut a.games[i],
            Launch {
                target: Target::Steam(381210),
                dir: Default::default(),
                bytes: 0,
            },
        );
        a.execute_selected(i, cx);
        assert!(a.page == P::Game(i) && a.popup == D::Connect(Store::Steam));
        assert!(a.rt.transfers.is_empty() && a.rt.opened.len() == 1);
    });
}
#[test]
fn local_session_stats_migrate_and_survive_restart() {
    use super::library::Play;
    let mut p: Play = serde_json::from_str(r#"{"seconds":180}"#).unwrap();
    p.record(86400, 10, true);
    p.record(86430, 30, false);
    p.record(16 * 86400, 15, true);
    let restored: Play = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert_eq!(
        (
            restored.seconds,
            restored.latest,
            restored.longest,
            restored.sessions
        ),
        (235, 15, 40, 2)
    );
    assert_eq!(restored.days.len(), 2);
    p.record(94 * 86400, 1, true);
    assert!(!p.days.contains_key(&1) && p.days.contains_key(&16));
}
#[gpui::test]
fn scroll_thumb_follows_pointer_and_releases_outside(cx: &mut TestAppContext) {
    use gpui::MouseButton::Left;
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.snapshot = None;
        a.motion = false;
        a.goto(P::Games);
        a
    });
    ui.simulate_resize(gpui::size(px(1520.), px(860.)));
    ui.run_until_parked();
    ui.simulate_mouse_down(point(px(1511.), px(55.)), Left, Modifiers::default());
    ui.simulate_mouse_move(point(px(1510.), px(640.)), Left, Modifiers::default());
    ui.simulate_mouse_up(point(px(1200.), px(670.)), Left, Modifiers::default());
    ui.run_until_parked();
    let pos = app.read_with(ui, |a, _| a.scroll);
    assert!(pos > 30.);
    ui.simulate_mouse_move(point(px(1220.), px(100.)), Left, Modifiers::default());
    assert_eq!(app.read_with(ui, |a, _| a.scroll), pos);
}

#[gpui::test]
fn cancel_does_not_retarget_the_next_game(cx: &mut TestAppContext) {
    use super::{library::downloads::Transfer, studio::Cmd, Target};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.rt.transfers = vec![
            Transfer::pending(Target::Epic("42".into()), "One".into(), Some('C')),
            Transfer::pending(Target::Epic("73".into()), "Two".into(), Some('D')),
        ];
        let key = a.rt.transfer_key(0);
        a.rt.transfers[0].done += 1024;
        assert_eq!(a.rt.transfer_index(key), Some(0));
        a.command(Cmd::AskCancel(key), cx);
        assert!(a.popup != D::CancelDownload);
        a.rt.cancel_download = Some((crate::runtime::CancelKey::test(key), "One".into()));
        a.rt.transfers.remove(0);
        assert!(a.rt.transfer_index(key).is_none());
        let next = a.rt.transfer_key(0);
        a.rt.profile_key += 1;
        assert!(a.rt.transfer_index(next).is_none());
        a.command(Cmd::ConfirmCancel, cx);
        assert!(a.popup == D::None && a.rt.transfers.len() == 1);
        assert_eq!(a.rt.transfers[0].target, Target::Epic("73".into()));
        assert!(a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn loved_uses_installs_first_and_only_in_window_activity(cx: &mut TestAppContext) {
    use super::{library, HomeTab};
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        a.demo = false;
        let at = 1717113600;
        let from = *library::network::release_window(at).start();
        for (i, g) in a.games.iter_mut().enumerate() {
            g.uid = format!("game-{i}");
            g.owned = i < 9;
            g.favorite = matches!(i, 3 | 4 | 8);
            g.stamp = match i {
                2 => from,
                3 | 4 | 5 => from - 1,
                8 => 0,
                _ => at - 100,
            };
            g.drive = if i == 0 || i == 4 { '-' } else { 'C' };
            g.time = 100000;
            g.recent = if i == 0 { 2000 } else { 0 };
        }
        a.games[1].recent = 10;
        a.games[1].time = 10;
        a.games[5].recent = 999;
        a.rt.prefs
            .played
            .entry("game-2".into())
            .or_default()
            .days
            .insert(at / 86400 - 60, 1200);
        a.rt.prefs
            .played
            .entry("game-1".into())
            .or_default()
            .days
            .insert(at / 86400 - 95, 10000000);
        a.rt.prefs.hidden.insert("game-6".into());
        a.rt.prefs.private.insert("game-7".into());
        let rank = a.home_ids(HomeTab::Loved, at);
        assert_eq!(rank, vec![2, 1, 3, 8, 0, 4]);
        for g in &mut a.games {
            g.drive = '-';
        }
        assert_eq!(a.home_ids(HomeTab::Loved, at)[0], 0);
    });
}

#[gpui::test]
fn home_tabs_stats_and_picker_are_operable(cx: &mut TestAppContext) {
    use super::HomeTab;
    let (app, ui) = cx.add_window_view(|window, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        window.focus(&a.focus, cx);
        a.rt = super::runtime::Runtime::preview();
        a.motion = false;
        a
    });
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    let (x, w, tabs) = app.read_with(ui, |a, _| {
        (
            super::view::sidebar_width(1366.) + a.studio.pad,
            a.studio.hero[2],
            a.studio.hero[3] - 4.,
        )
    });
    let p = |left, top| point(px(x + left), px(top));
    ui.simulate_click(p(160., tabs), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.studio.home_tab == HomeTab::Loved
        && a.games[a.current()].installed()));
    ui.simulate_click(p(280., tabs), Modifiers::default());
    assert!(
        app.read_with(ui, |a, _| a.studio.home_tab == HomeTab::Friends
            && a.players(&a.games[a.current()]).count() > 0)
    );
    ui.simulate_click(p(62., 50.), Modifiers::default());
    assert!(app.read_with(ui, |a, _| a.scroll > 100. && a.page == P::Home));
    ui.simulate_keystrokes("home");
    ui.simulate_click(p(w - 70., tabs), Modifiers::default());
    // The friends and new releases rows follow the picker, so the picker is no longer the page end.
    app.read_with(ui, |a, _| {
        let expected = a.studio.hero[3]
            + super::view::home::shelf_gap(768.)
            + super::view::home::tile_height(w, 768.)
            + 94.
            + 176.
            - 38.;
        assert!((a.scroll - expected.min(a.limit)).abs() < 1. && a.scroll > 100.);
    });
}
#[gpui::test]
fn every_product_path_stays_in_dash_until_buy(cx: &mut TestAppContext) {
    use super::{
        library::{
            self,
            network::{EpicSale, FreeGame, Offer, Storefront},
            search::Match,
        },
        Cmd, Link, Product, Route,
    };
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.motion = false;
        let offer = |id, name: &str, epic| Offer {
            id,
            name: name.into(),
            epic,
            cost: "12 EUR".into(),
            tags: vec![1, 10],
            sale: 10,
            poster: None,
            cover: "custom",
            intro: String::new(),
        };
        a.rt.shop = Some(Storefront {
            complete: true,
            offers: vec![
                offer(10000000, "Example A", true),
                offer(10000001, "Example B", false),
            ],
            epic_sales: vec![EpicSale {
                epic_items: vec![],
                offer: offer(0, "Example A", true),
                slug: "example-a".into(),
                steam: Some(10000000),
                rank: 0,
                score: 0,
            }],
            epic: vec![FreeGame {
                epic_items: vec![],
                steam: 0,
                ends: u64::MAX,
                title: "Example C".into(),
                url: "https://store.epicgames.com/ru/p/example-c".into(),
                image: None,
            }],
            ..Default::default()
        });
        a.rt.results.rows.push(Match {
            title: "Example A".into(),
            steam: Some((10000000, "12 EUR".into())),
            epic: true,
            image: String::new(),
            ..Default::default()
        });
        let owned = a.results().len();
        let mut first = None;
        for (product, idx) in [
            (Product::Steam(10000000), 0),
            (Product::Search(0), 0),
            (Product::Epic(0), 0),
            (Product::Steam(10000001), 1),
            (Product::Free(0), 2),
        ] {
            a.goto(if matches!(product, Product::Epic(_)) {
                P::Sale(Store::Epic)
            } else {
                P::Shop
            });
            let prev = a.page;
            a.scroll = 367.;
            a.act(A::Ui(Cmd::Product(product)), cx);
            let P::Game(i) = a.page else {
                panic!("missing detail page")
            };
            assert!(a.rt.opened.is_empty() && a.popup == D::None && !a.games[i].owned);
            assert_eq!(a.results().len(), owned);
            match idx {
                0 => {
                    assert_eq!(i, *first.get_or_insert(i));
                    assert!(matches!(a.product(i), A::Show(D::Prices(_))));
                }
                1 => assert!(matches!(
                    a.product(i),
                    A::Ui(Cmd::Link(10000001, Link::Store))
                )),
                _ => assert!(matches!(a.product(i), A::Ui(Cmd::External(Route::Epic(_))))),
            }
            a.act(A::Back, cx);
            assert!(a.page == prev && a.scroll == 367.);
        }
        a.act(A::Ui(Cmd::Product(Product::Search(0))), cx);
        let id = first.unwrap();
        a.act(a.product(id), cx);
        assert!(a.popup == D::Prices(id) && a.rt.opened.is_empty());
        a.act(A::Ui(Cmd::External(Route::Epic(id))), cx);
        assert_eq!(a.rt.opened, ["https://store.epicgames.com/ru/p/example-a"]);
        a.rt.session = 1;
        a.apply_report(library::Report {
            games: library::catalog(),
            ..Default::default()
        });
        assert!(matches!(a.page,P::Game(i) if a.games[i].steam==10000000 && !a.games[i].owned));
    });
}

#[test]
fn platform_totals_only_count_increases_in_period() {
    let mut prefs = super::library::Prefs::default();
    let mut game = super::fixtures::library().remove(0);
    game.time = 1500;
    let day = 86400;
    assert!(prefs.observe_time(&game, day));
    assert!(!prefs.observe_time(&game, day * 2));
    assert_eq!(prefs.observed_seconds(&game, 0, day * 2), 0);
    game.time += 100;
    assert!(prefs.observe_time(&game, day * 12));
    game.time += 20;
    assert!(prefs.observe_time(&game, day * 49));
    assert_eq!(prefs.observed_seconds(&game, day * 2, day * 49), 7200);
    assert_eq!(prefs.observed_seconds(&game, day * 15, day * 49), 1200);
    assert_eq!(prefs.observed_seconds(&game, day * 50, day * 150), 0);
    game.time = 0;
    assert!(prefs.observe_time(&game, day * 150));
    assert_eq!(prefs.observed_seconds(&game, day * 55, day * 150), 0);
}

#[gpui::test]
fn game_window_close_does_not_navigate(cx: &mut TestAppContext) {
    for (width, scroll) in [(1366., 0.), (960., 740.)] {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = super::runtime::Runtime::preview();
            a.motion = false;
            a.goto(P::Games);
            a.goto(P::Game(a.index("cyberpunk")));
            a.scroll = scroll;
            a.target = scroll;
            a
        });
        ui.simulate_resize(gpui::size(px(width), px(660.)));
        ui.run_until_parked();
        let pos = point(px(width - 22.), px(15.));
        let before = app.read_with(ui, |a, _| (a.page, a.history.len()));
        assert!(matches!(before.0, P::Game(_)));
        assert!(app.read_with(ui, |a, _| (a.scroll > 0.) == (scroll > 0.)));
        // A press that ends outside the close button must not close the window.
        ui.simulate_mouse_down(pos, gpui::MouseButton::Left, Modifiers::default());
        ui.simulate_mouse_up(
            point(px(width - 150.), px(15.)),
            gpui::MouseButton::Left,
            Modifiers::default(),
        );
        assert_eq!(ui.windows().len(), 1);
        ui.simulate_click(pos, Modifiers::default());
        assert!(app.read_with(&ui.cx, |a, _| (a.page, a.history.len())) == before);
        assert!(ui.windows().is_empty(), "DASH stayed open at {width} px");
    }
}

#[gpui::test]
fn hiding_blocks_other_store_and_recommendations(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.rt = super::runtime::Runtime::preview();
        let id = a.index("deadlock");
        let title = a.games[id].title.clone();
        let steam = a.games[id].steam;
        a.game_action(id, super::GameAction::Hide, cx);
        assert!(a.blocked(steam, ""));
        assert!(a.blocked(0, &title.to_uppercase()));
        assert!(!a.spotlights().contains(&id) && !a.results().contains(&id));
        for tab in [
            super::HomeTab::Friends,
            super::HomeTab::Loved,
            super::HomeTab::Recent,
        ] {
            assert!(!a.home_ids(tab, super::library::now()).contains(&id));
        }
        a.game_action(id, super::GameAction::Restore, cx);
        assert!(!a.blocked(steam, &title));
    });
}

#[gpui::test]
fn upper_navigation_and_account_menu(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut a = Launcher::new(focus, Instant::now());
        a.rt = super::runtime::Runtime::preview();
        a.motion = false;
        a.snapshot = None;
        a.rt.prefs.top_nav = true;
        a
    });
    for width in [920., 1366., 1920.] {
        ui.simulate_resize(gpui::size(px(width), px(680.)));
        ui.run_until_parked();
        ui.simulate_click(
            point(px(if width < 1110. { 250. } else { 335. }), px(20.)),
            Modifiers::default(),
        );
        assert!(app.read_with(ui, |a, _| a.page == P::Games));
        ui.simulate_click(point(px(width - 196.), px(21.)), Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.popup == D::Account));
        ui.simulate_click(point(px(width - 244.), px(197.)), Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == P::Inventory && a.popup == D::None));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Games));
        ui.simulate_click(point(px(width - 196.), px(21.)), Modifiers::default());
        ui.run_until_parked();
        ui.simulate_click(point(px(width - 244.), px(349.)), Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == P::Settings && a.popup == D::None));
    }
}

#[gpui::test]
fn steam_passive_mode_never_dispatches_transfer_actions(cx: &mut TestAppContext) {
    use super::{
        library::downloads::{Phase, Transfer},
        model::Target,
    };
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.rt = super::runtime::Runtime::preview();
        a.motion = false;
        a
    });
    app.update(ui, |a, cx| {
        for id in [252490, 1422450, 4704690] {
            a.rt.transfers = vec![Transfer::pending(
                Target::Steam(id),
                "test".into(),
                Some('D'),
            )];
            for phase in [
                Phase::Update,
                Phase::Waiting,
                Phase::Queued,
                Phase::Paused,
                Phase::Downloading,
                Phase::Staging,
                Phase::Verifying,
            ] {
                a.rt.transfers[0].phase = phase;
                a.control_transfer(0, cx);

                assert!(a.rt.opened.is_empty());
            }
        }
    });
}

#[gpui::test]
fn library_lands_in_the_same_shelf_after_resize(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.rt = super::runtime::Runtime::preview();
        a.rt.prefs.top_nav = true;
        a.goto(P::Games);
        a.studio.freeze = Some(0.13);
        a
    });
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    let x = super::view::sidebar_width(1366.) + 80.;
    ui.simulate_click(point(px(x), px(350.)), Modifiers::default());
    ui.run_until_parked();
    let (from, shelf) = app.read_with(ui, |a, _| {
        let f = a.studio.flight.unwrap();
        assert!(f.old == P::Games);
        let b = a.studio.landing.get().unwrap();
        assert_eq!(b, f.from);
        (b, a.studio.picked_shelf.get().unwrap())
    });
    app.update(ui, |a, cx| {
        a.studio.freeze = Some(1.);
        cx.notify();
    });
    ui.run_until_parked();
    ui.simulate_resize(gpui::size(px(1024.), px(720.)));
    app.update(ui, |a, cx| {
        a.act(A::Back, cx);
        a.studio.freeze = Some(0.3);
        cx.notify();
    });
    ui.run_until_parked();
    app.read_with(ui, |a, _| {
        assert!(a.studio.flight.is_some_and(|f| f.closing));
        assert_eq!(a.studio.picked_shelf.get(), Some(shelf));
        assert_ne!(a.studio.landing.get().unwrap()[2], from[2]);
    });
}

#[gpui::test]
fn update_from_game_keeps_page_and_scroll(cx: &mut TestAppContext) {
    use super::{
        library::downloads::{Phase, Transfer},
        Target,
    };
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let i = a.index("deadlock");
        a.goto(P::Game(i));
        a.scroll = 197.;
        let folder = tempfile::tempdir().unwrap();
        a.games[i].sources = vec![super::Launch {
            target: Target::Steam(1422450),
            dir: folder.path().to_owned(),
            bytes: 1000,
        }];
        let _commands = a.rt.steam.test_update_catalog(1422450, 1);
        a.rt.profile_key = a.rt.selected_profile_key();
        a.rt.accounts.invalidate_owners();
        a.rt.prefs.pause_while_playing = true;
        a.rt.playing.insert("other".into());
        let mut t = Transfer::pending(Target::Steam(1422450), "Deadlock".into(), Some('C'));
        t.requested = None;
        t.phase = Phase::Update;
        a.rt.transfers = vec![t];
        a.control_transfer(0, cx);
        assert!(a.page == P::Game(i) && a.scroll == 197.);
        assert!(a.rt.installs.contains(&Target::Steam(1422450)) && a.rt.opened.is_empty());
        assert_eq!(
            a.rt.installs.attempt(&Target::Steam(1422450)).unwrap().0,
            a.rt.steam.generation
        );
        assert_eq!(a.rt.transfers.len(), 1);
        assert!(a.rt.transfers[0].phase == Phase::Queued);
    });
}

#[gpui::test]
fn library_rail_expands_from_icon_and_returns(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.rt = super::runtime::Runtime::preview();
        a.rt.prefs.top_nav = true;
        a.goto(P::Games);
        a.studio.freeze = Some(0.33);
        a
    });
    ui.simulate_resize(gpui::size(px(1366.), px(768.)));
    ui.run_until_parked();
    ui.simulate_click(
        point(px(78.), px(super::view::TOP_NAV + 61.)),
        Modifiers::default(),
    );
    ui.run_until_parked();
    app.update(ui, |a, cx| {
        let f = a.studio.flight.unwrap();
        assert_eq!(f.from[1..], [51., 20., 20.]);
        assert_eq!(
            f.from[0]
                + super::view::sidebar_width(1366.)
                + super::view::page_padding(1366. - super::view::sidebar_width(1366.)),
            12.
        );
        a.act(A::Back, cx);
        let back = a.studio.flight.unwrap();
        assert!(back.closing && back.from == f.from && back.start == 0.33);
        a.studio.freeze = Some(0.);
        cx.notify();
    });
    ui.run_until_parked();
    assert!(app.read_with(ui, |a, _| a.page == P::Games && a.studio.flight.is_none()));
}

#[gpui::test]
fn news_can_change_direction_without_a_jump(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.goto(P::Games);
        a.motion = true;
        a.act(A::FeedPage(4, 4), cx);
        assert_eq!(a.studio.news_motion.offset, -4.);
        a.studio.news_motion.offset = -1.25;
        a.act(A::FeedPage(0, -4), cx);
        assert_eq!(a.studio.news_motion.offset, 2.75);
        a.motion = false;
        a.act(A::FeedPage(4, 4), cx);
        assert_eq!(a.studio.news_motion.offset, 0.);
    });
}

#[gpui::test]
fn transfer_rate_tracks_only_the_visible_active_game(cx: &mut TestAppContext) {
    use super::{
        library::downloads::{Phase, Transfer},
        Target,
    };
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        let i = a.index("deadlock");
        let g = &a.games[i];
        let target = g
            .sources
            .first()
            .map(|s| s.target.clone())
            .unwrap_or(Target::Steam(g.steam));
        a.rt.transfers = vec![Transfer::pending(target, g.title.clone(), None)];
        for phase in [
            Phase::Update,
            Phase::Waiting,
            Phase::Paused,
            Phase::Queued,
            Phase::Downloading,
            Phase::Staging,
            Phase::Verifying,
        ] {
            a.rt.transfers[0].phase = phase;
            for page in [
                P::Game(i),
                P::Downloads,
                P::Game(a.index("cyberpunk")),
                P::Home,
                P::Games,
                P::Shop,
            ] {
                a.page = page;
                let fast = (page == P::Game(i) || page == P::Downloads)
                    && matches!(
                        phase,
                        Phase::Downloading | Phase::Staging | Phase::Verifying
                    );
                assert_eq!(a.poll_seconds(), if fast { 1 } else { 4 }, "{phase:?}");
            }
        }
        let secondary = Target::Epic("second-account".into());
        a.games[i].sources = vec![
            super::model::Launch {
                target: a.rt.transfers[0].target.clone(),
                dir: Default::default(),
                bytes: 0,
            },
            super::model::Launch {
                target: secondary.clone(),
                dir: Default::default(),
                bytes: 0,
            },
        ];
        a.rt.transfers[0].phase = Phase::Update;
        let mut row = Transfer::pending(secondary, "Secondary".into(), None);
        row.phase = Phase::Downloading;
        a.rt.transfers.push(row);
        a.page = P::Game(i);
        assert_eq!(a.poll_seconds(), 1);
        assert_eq!(a.transfer_for(&a.games[i]), Some(0));
        assert_eq!(
            a.display_transfer(&a.games[i]).unwrap().phase,
            Phase::Downloading
        );
        a.rt.transfers.clear();
        a.page = P::Downloads;
        assert_eq!(a.poll_seconds(), 4);
    });
}

#[gpui::test]
fn refresh_claim_on_open_product(cx: &mut TestAppContext) {
    use super::{
        library,
        model::{Launch, Target},
        studio::Product,
    };
    for (steam, epic) in [(0, true), (10000042, true), (10000042, false)] {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let report = || library::Report {
                games: library::catalog(),
                user: 42,
                ..Default::default()
            };
            a.apply_report(report());
            let title = "Sea of Stars: Sunset Edition";
            let mut shop = library::network::Storefront::default();
            shop.epic.push(library::network::FreeGame {
                epic_items: vec![],
                steam,
                title: title.into(),
                url: "https://store.epicgames.com/ru/p/sea-of-stars".into(),
                ends: u64::MAX,
                image: None,
            });
            a.rt.shop = Some(shop);
            a.open_product(Product::Free(0));
            let P::Game(old) = a.page else { panic!() };
            assert!(!a.games[old].owned);
            assert_eq!(a.license_intervals().0, 5);
            a.open_link("https://store.epicgames.com/ru/p/sea-of-stars".into(), cx);
            assert_eq!(a.license_intervals().0, 3);
            a.scroll = 102.;
            a.target = 102.;
            let mut fresh = report();
            library::index(
                &mut fresh.games,
                0,
                "Sea of Stars II",
                Store::Epic,
                "epic:other".into(),
            );
            let (id, store, target) = if epic {
                (0, Store::Epic, Target::Epic("test".into()))
            } else {
                (steam, Store::Steam, Target::Steam(steam))
            };
            let new = library::index(&mut fresh.games, id, title, store, "new-license".into());
            library::attach(
                &mut fresh.games[new],
                Launch {
                    target,
                    dir: Default::default(),
                    bytes: 0,
                },
            );
            let mut repeat = report();
            repeat.games = fresh.games.clone();
            a.apply_report(fresh);
            assert!(a.page == P::Game(new));
            if !epic {
                a.rt.steam_enabled = true;
                a.rt.steam_licenses = vec![a.games[new].clone()];
                repeat.games.pop();
            }
            a.apply_report(repeat);
            assert!(a.page == P::Game(new));
            assert!(a.games[new].owned && a.games[new].store == store && !a.games[new].installed());
            assert_eq!(a.games[new].steam, steam);
            assert_eq!(a.games.iter().filter(|g| g.title == title).count(), 1);
            assert_eq!(a.scroll, 102.);
            assert_eq!(a.target, 102.);
        });
    }
}

#[gpui::test]
#[ignore = "requires a locally owned Epic game named by DASH_TEST_EPIC_TITLE"]
fn local_epic_claim(cx: &mut TestAppContext) {
    use super::library;
    let title = std::env::var("DASH_TEST_EPIC_TITLE").unwrap();
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    let report = library::Sources::detect().scan();
    app.update(cx, |a, _| {
        a.apply_report(library::Report {
            user: report.user,
            games: library::catalog(),
            ..Default::default()
        });
        let i = library::index(
            &mut a.games,
            0,
            &title,
            Store::Epic,
            "store:epic:preview".into(),
        );
        a.goto(P::Game(i));
        a.apply_report(report);
        let P::Game(j) = a.page else {
            panic!("lost open game")
        };
        assert!(a.games[j].matches_name(&title) && a.games[j].available(Some(Store::Epic), false));
    });
}

#[gpui::test]
fn owned_game_store_round_trip_preserves_library_details(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.motion = false;
        a.goto(P::Games);
        a.open_game(0, [48., 156., 186., 280.]);
        assert!(a.games[0].owned && !a.on_store_product(0));
        a.scroll = 227.;
        a.act(A::Ui(super::Cmd::ProductDetails(0)), cx);
        assert!(a.on_store_product(0));
        for width in [920., 1280., 1920., 2560., 3840.] {
            assert_eq!(
                a.route_padding(a.page, width),
                a.route_padding(P::Shop, width)
            );
            assert!(width - 2. * a.route_padding(a.page, width) <= 1680.);
        }
        a.act(A::Back, cx);
        assert!(a.page == P::Game(0) && !a.on_store_product(0));
        assert_eq!(
            a.route_padding(a.page, 2560.),
            super::view::page_padding(2560.)
        );
        assert_eq!(a.scroll, 227.);
        a.act(A::Back, cx);
        assert!(a.page == P::Games);
    });
}

#[gpui::test]
fn cloud_after_losing_saved_owner_requires_an_explicit_choice(cx: &mut TestAppContext) {
    use crate::{cloud::Action, model::Target};
    let (app, ui) = cx.add_window_view(|_, cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.motion = false;
        a.rt.prefs.top_nav = true;
        a
    });
    for width in [920., 1366.] {
        ui.simulate_resize(gpui::size(px(width), px(720.)));
        let (game, remaining) = app.update(ui, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            let id = a.games[i].steam;
            let source = Target::Steam(id);
            let other = a.rt.accounts.steam[0].generation;
            let main = a.rt.steam.generation;
            a.rt.accounts.remember = true;
            assert!(a.rt.select_owner(&source, other));
            a.rt.accounts.steam.clear();
            a.rt.accounts.invalidate_owners();
            a.goto(P::Game(i));
            assert!(a.rt.preferred_owner(&source).is_none());
            a.cloud_action(Action::Open(i), cx);
            assert!(a.page == P::Cloud(i));
            assert!(a.cloud_player(i).is_none());
            assert_eq!(a.cloud_options(i).len(), 1);
            a.cloud_action(Action::Select(id, other), cx);
            assert!(a.cloud_player(i).is_none());
            (i, main)
        });
        ui.run_until_parked();
        let top = app.read_with(ui, |a, _| a.studio.inset[1]);
        ui.simulate_click(point(px(width / 2.), px(top + 334.)), Modifiers::default());
        app.update(ui, |a, cx| {
            assert_eq!(a.cloud_player(game).map(|p| p.0), Some(remaining));
            assert!(a
                .rt
                .preferred_owner(&Target::Steam(a.games[game].steam))
                .is_none());
            a.act(A::Back, cx);
            assert!(a.page == P::Game(game));
        });
        ui.run_until_parked();
    }
}

#[gpui::test]
fn profile_hub_and_storage_click_paths(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|window, cx| {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        let mut a = Launcher::new(handle, Instant::now());
        a.rt = super::runtime::Runtime::preview();
        a.motion = false;
        a.snapshot = None;
        a.rt.prefs.top_nav = true;
        a.profile_preview();
        a.preview_epic_awards(cx);
        a
    });
    let pos = |x: f32, y: f32| point(px(x), px(y));
    let buttons = Modifiers::default();
    let w = 1440.;
    let nav = super::view::TOP_NAV;
    ui.simulate_resize(gpui::size(px(w), px(900.)));
    ui.run_until_parked();
    ui.simulate_click(pos(720., 27.), buttons);
    assert!(
        app.read_with(ui, |a, _| a.page == P::Showcase),
        "fifth nav slot"
    );
    let pad = app.read_with(ui, |a, _| a.studio.pad);
    ui.simulate_click(pos(w * 0.25, nav + 438.), buttons);
    assert!(
        app.read_with(ui, |a, _| a.page == P::SteamProfile
            && a.rt.decorations.friend.is_none()
            && a.rt.opened.is_empty()),
        "Steam opened internally"
    );
    // The full Back button moves the avatar and its action row down in compact mode.
    for (width, row_y) in [(w, 186.), (920., 220.)] {
        ui.simulate_resize(gpui::size(px(width), px(750.)));
        ui.run_until_parked();
        let right = (width + width.min(976.)) * 0.5;
        ui.simulate_click(pos(right - 66., nav + row_y), buttons);
        assert!(
            app.read_with(ui, |a, _| a.popup == D::SteamMini && a.rt.opened.is_empty()),
            "native mini {width}"
        );
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.popup == D::None
            && a.page == P::SteamProfile
            && a.rt.opened.is_empty()));
        ui.simulate_click(pos(right - 182., nav + row_y), buttons);
        assert!(
            app.read_with(ui, |a, _| a.editor_open() && a.rt.opened.is_empty()),
            "native editor {width}"
        );
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::SteamProfile && !a.editor_open()));
    }
    ui.simulate_resize(gpui::size(px(w), px(900.)));
    ui.run_until_parked();
    ui.simulate_click(pos(pad + 55., nav + 26.), buttons);
    assert!(
        app.read_with(ui, |a, _| a.page == P::Showcase),
        "back to DASH"
    );
    ui.simulate_click(pos(w * 0.75, nav + 438.), buttons);
    assert!(
        app.read_with(ui, |a, _| a.page == P::EpicProfile
            && a.rt.opened.is_empty()),
        "Epic opened internally"
    );
    ui.simulate_keystrokes("escape");
    assert!(
        app.read_with(ui, |a, _| a.page == P::Showcase),
        "back from Epic"
    );
    app.update(ui, |a, cx| {
        a.studio.settings_tab = 7;
        a.act(A::Go(P::Settings), cx);
    });
    ui.simulate_click(pos(w - pad - 91., nav + 61.), buttons);
    assert!(
        app.read_with(ui, |a, _| a.page == P::Storage),
        "storage from settings"
    );
    ui.simulate_click(pos(pad + 21., nav + 61.), buttons);
    assert!(
        app.read_with(ui, |a, _| a.page == P::Settings
            && a.studio.settings_tab == 7),
        "storage restores settings"
    );
    app.update(ui, |a, cx| {
        a.rt.egs.library = None;
        a.act(A::Go(P::EpicProfile), cx);
        assert!(a.page == P::Settings && a.popup == D::Players);
        assert!(
            super::LANDING[4].0 == P::Storage
                && super::LANDING[5].0 == P::Stats
                && super::LANDING[6].0 == P::Showcase
        );
    });
}

#[cfg(feature = "previews")]
#[gpui::test]
fn download_card_keeps_controls_on_the_current_job(cx: &mut TestAppContext) {
    for w in [920., 1440.] {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut a = Launcher::new(handle, Instant::now());
            a.rt = super::runtime::Runtime::preview();
            a.motion = false;
            a.snapshot = None;
            a.rt.prefs.top_nav = true;
            a.preview_downloads(false);
            a.goto(P::Downloads);
            a
        });
        ui.simulate_resize(gpui::size(px(w), px(900.)));
        ui.run_until_parked();
        let pad = app.read_with(ui, |a, _| a.studio.pad);
        let y = super::view::TOP_NAV + 111. + 288. - 42.;
        let end = w - pad - if w < 1000. { 18. } else { 25. };
        let pos = |x: f32, y: f32| point(px(x), px(y));
        ui.simulate_click(
            pos(pad + 74., super::view::TOP_NAV + 180.),
            Modifiers::default(),
        );
        assert!(
            app.read_with(ui, |a, _| a.page == P::Game(a.index("cyberpunk"))),
            "banner at {w}"
        );
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Downloads));
        ui.simulate_click(
            pos(end - if w < 1000. { 131. } else { 178. }, y),
            Modifiers::default(),
        );
        assert!(
            app.read_with(ui, |a, _| a.popup == D::CancelDownload),
            "cancel at {w}"
        );
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.rt.installs.can_control(&a.rt.transfers[0])));
        ui.simulate_click(pos(end - 48., y), Modifiers::default());
        assert!(
            app.read_with(ui, |a, _| !a.rt.installs.can_control(&a.rt.transfers[0])
                && a.rt.transfers.len() == 3
                && a.page == P::Downloads
                && a.rt.opened.is_empty()),
            "pause at {w}"
        );
    }
}
