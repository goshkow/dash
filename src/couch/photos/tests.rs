use super::*;
use ::core::prelude::v1::test;
use gpui::TestAppContext;

fn album(app: &Launcher) -> &PhotoAlbum {
    app.rt.couch.photos.as_ref().unwrap()
}

fn focus(app: &mut Launcher, cx: &mut Cx) -> usize {
    let i = app.index("cyberpunk");
    app.begin_couch(cx);
    app.couch_tab(Tab::Library, cx);
    let pos = app
        .rt
        .couch
        .rows
        .iter()
        .position(|row| matches!(row,Entry::Game(index,_) if *index==i))
        .expect("fixture game");
    app.rt.couch.select(pos, false);
    i
}

fn menu(app: &mut Launcher, cx: &mut Cx) -> usize {
    let i = focus(app, cx);
    app.couch_input(Pad::X, cx);
    let sheet = app.rt.couch.sheet.as_mut().expect("game actions");
    sheet.selected = sheet
        .choices
        .iter()
        .position(|(_, _, action)| matches!(action,Order::Photos(idx,_) if *idx==i))
        .expect("photo gallery");
    sheet.simulate_paint();
    i
}

#[gpui::test]
fn album_keeps_the_tile_and_steps_across_pages_without_opening_the_store(cx: &mut TestAppContext) {
    let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    entity.update(cx, |app, cx| {
        let i = menu(app, cx);
        app.couch_input(Pad::A, cx);
        let ticket = album(app).ticket;
        app.couch_photo_input(ticket, PhotoPress::Pick(PAGE_SIZE - 1), cx);
        assert_eq!(album(app).gallery.selected, Some(PAGE_SIZE - 1));
        app.couch_input(Pad::Right, cx);
        assert!(album(app).forward);
        assert_eq!(album(app).focus, (0., 0.));
        assert_eq!(
            (album(app).gallery.page, album(app).gallery.selected),
            (1, Some(0))
        );
        app.couch_input(Pad::Left, cx);
        assert!(!album(app).forward);
        assert_eq!(album(app).focus, album(app).target(PAGE_SIZE));
        assert_eq!(
            (album(app).gallery.page, album(app).gallery.selected),
            (0, Some(PAGE_SIZE - 1))
        );
        app.couch_input(Pad::B, cx);
        assert_eq!(album(app).cursor, PAGE_SIZE - 1);
        assert!(album(app).gallery.selected.is_none());
        app.couch_input(Pad::Down, cx);
        assert_eq!((album(app).gallery.page, album(app).cursor), (1, 3));
        app.couch_input(Pad::Down, cx);
        assert_eq!(album(app).cursor, 4);
        app.couch_input(Pad::LT, cx);
        assert_eq!(album(app).gallery.page, 0);
        app.couch_input(Pad::RT, cx);
        assert_eq!(album(app).gallery.page, 1);
        app.couch_input(Pad::X, cx);
        app.couch_photo_input(ticket, PhotoPress::Pick(2), cx);
        assert_eq!((album(app).gallery.page, album(app).cursor), (0, 0));
        assert!(album(app).gallery.selected.is_none());
        app.couch_input(Pad::B, cx);
        assert!(
            app.rt.couch.photos.is_none() && app.rt.couch.card.is_none() && app.rt.couch.active
        );
        assert!(matches!(app.rt.couch.focused(),Some(Entry::Game(index,_)) if *index==i));
    });
}

#[gpui::test]
fn stale_sheet_game_identity_owner_and_earlier_request_may_not_publish_photos(
    cx: &mut TestAppContext,
) {
    let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    entity.update(cx, |app, cx| {
        let i = menu(app, cx);
        app.rt.profile_key = app.rt.profile_key.wrapping_add(1);
        app.couch_input(Pad::A, cx);
        assert!(app.rt.couch.photos.is_none());
        let scope = app.capture_owner(i).unwrap();
        app.open_couch_photos(i, scope, cx);
        let a = app.rt.couch.photos.as_mut().unwrap();
        let stale = a.gallery.begin(0, None);
        let current = a.gallery.begin(0, None);
        a.finish(&stale, Err("старый запрос"));
        assert!(matches!(&a.gallery.state, Load::Loading(_)));
        a.finish(&current, Ok(captures::fixture_batch(scope, 0)));
        assert!(matches!(&a.gallery.state, Load::Ready(_)));
        app.rt.steam.generation = app.rt.steam.generation.wrapping_add(1);
        app.couch_input(Pad::A, cx);
        assert!(app.rt.couch.photos.is_none() && app.rt.couch.card.is_none());
        let scope = app.capture_owner(i).unwrap();
        app.open_couch_photos(i, scope, cx);
        app.games[i].uid.push_str("-new");
        assert!(!app.couch_photos_valid());
        assert!(!app.check_couch_photos());
        assert!(app.rt.couch.photos.is_none());
    });
}

#[gpui::test]
fn epic_only_album_tracks_the_selected_profile(cx: &mut TestAppContext) {
    let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    entity.update(cx, |app, cx| {
        app.preview_epic_awards(cx);
        menu(app, cx);
        app.couch_input(Pad::A, cx);
        let a = album(app);
        assert!(!a.gallery.owner.unwrap().includes_steam());
        assert!(matches!(&a.gallery.state,Load::Ready(b) if b.rows.iter().all(|f| f.is_local())));
        app.rt.egs.generation += 1;
        app.couch_input(Pad::A, cx);
        assert!(app.rt.couch.photos.is_none());
    });
}

#[gpui::test]
fn compact_album_uses_the_same_focus_for_keyboard_navigation(cx: &mut TestAppContext) {
    let (app, ui) = cx.add_window_view(|w, cx| {
        let handle = cx.focus_handle();
        w.focus(&handle, cx);
        let mut a = Launcher::new(handle, Instant::now());
        a.rt = runtime::Runtime::preview();
        a.motion = false;
        a
    });
    ui.simulate_resize(size(px(960.), px(600.)));
    app.update(ui, |a, cx| {
        let i = focus(a, cx);
        let owner = a.capture_owner(i).unwrap();
        a.open_couch_photos(i, owner, cx);
    });
    ui.simulate_keystrokes("right down enter right");
    assert_eq!(app.read_with(ui, |a, _| album(a).gallery.selected), Some(6));
    ui.simulate_keystrokes("escape");
    assert_eq!(app.read_with(ui, |a, _| album(a).cursor), 6);
    ui.simulate_keystrokes("escape");
    assert!(app.read_with(ui, |a, _| a.rt.couch.active && a.rt.couch.photos.is_none()));
}
