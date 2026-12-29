use super::*;
use ::core::prelude::v1::test;
use gpui::{TestAppContext, VisualTestContext};

fn fixture(cx: &mut TestAppContext) -> (Entity<Launcher>, Session) {
    let owner = cx.new(|cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.rt = runtime::Runtime::preview();
        a.region = library::Region::preview_market();
        a.motion = false;
        a.rt.contacts.truncate(1);
        a.rt.contacts[0].store = Store::Steam;
        a.rt.contacts[0].id = 41;
        a
    });
    let session = owner.read_with(cx, |app, _| Session {
        uid: app.games[app.index("cyberpunk")].uid.clone(),
        profile: app.rt.profile_key,
        store: Store::Steam,
    });
    (owner, session)
}

fn press(panel: &Entity<Panel>, ui: &mut VisualTestContext, buttons: &[Button]) {
    for &button in buttons {
        ui.update(|w, cx| panel.update(cx, |p, cx| assert!(p.pad_button(button, w, cx))));
        ui.run_until_parked();
    }
}

#[gpui::test]
fn gamepad_keyboard_edits_a_draft_and_send_is_explicit_and_versioned(cx: &mut TestAppContext) {
    let (owner, session) = fixture(cx);
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(1280.), px(720.)));
    press(&panel, ui, &[Down, A, A, A, LB, RB, A, Y, A, X]);
    panel.read_with(ui, |p, _| {
        assert!(p.pad.keyboard.open());
        let d = p.chat.dialog.as_ref().unwrap();
        assert_eq!(d.draft.editor.text, "йQ ");
        assert!(d.hint.is_none());
    });
    #[cfg(debug_assertions)]
    {
        let keyboard = ui.debug_bounds("pad-keyboard").unwrap();
        assert!(keyboard.top() >= px(0.) && keyboard.bottom() <= px(720.));
    }
    press(&panel, ui, &[Start]);
    panel.read_with(ui, |p, _| {
        assert!(!p.pad.modal());
        assert!(p.chat.dialog.as_ref().unwrap().hint.is_none());
    });
    press(&panel, ui, &[X]);
    panel.update(ui, |p, _| p.chat.dialog.as_mut().unwrap().revision += 1);
    press(&panel, ui, &[A]);
    panel.read_with(ui, |p, _| {
        assert!(p.chat.dialog.as_ref().unwrap().hint.is_none())
    });
    press(&panel, ui, &[X, A]);
    panel.read_with(ui, |p, _| {
        let d = p.chat.dialog.as_ref().unwrap();
        assert!(d.hint.is_some_and(|s| s.contains("отключена")));
        assert_eq!(d.draft.editor.text, "йQ ");
    });
    owner.read_with(ui, |app, _| {
        assert!(app.pending_message((Store::Steam, 41)).is_none())
    });
    press(&panel, ui, &[A]);
    ui.simulate_keystrokes("enter");
    panel.read_with(ui, |p, _| assert!(!p.pad.visible && !p.pad.modal()));
}

#[gpui::test]
fn gamepad_can_reach_guides_album_notes_and_back_without_a_mouse(cx: &mut TestAppContext) {
    let (owner, session) = fixture(cx);
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(1280.), px(720.)));
    ui.run_until_parked();
    press(&panel, ui, &[LB, A]);
    panel.read_with(ui, |p, _| {
        assert!(p.pad_window() == Some(Win::Guides));
        assert!(p.reading.article.is_some());
    });
    press(&panel, ui, &[X, Down, A]);
    panel.read_with(ui, |p, _| {
        assert!(!p.reading.contents && p.reading.chapter == 1)
    });
    press(&panel, ui, &[B, RB, RB, A, A, B]);
    panel.read_with(ui, |p, _| {
        assert_eq!(p.pad_window(), Some(Win::Notes));
        assert_eq!(p.notes.editor.text, "й");
    });
    press(&panel, ui, &[X, RB, RB, RB, A, Right]);
    panel.read_with(ui, |p, _| {
        assert!(p.notes.editor.text.is_empty());
        assert_eq!(p.pad_window(), Some(Win::Photos));
        assert_eq!(p.album.gallery.selected, Some(1));
    });
    press(&panel, ui, &[B]);
    panel.read_with(ui, |p, _| {
        assert!(p.album.open() && p.album.gallery.selected.is_none())
    });
    press(&panel, ui, &[B]);
    panel.read_with(ui, |p, _| assert!(!p.album.open()));
}

#[gpui::test]
fn compact_gamepad_can_open_search_and_leave_achievement_details(cx: &mut TestAppContext) {
    let (owner, mut session) = fixture(cx);
    owner.update(cx, |app, _| {
        app.preview_awards();
        session.uid = app.games[app.index("arc")].uid.clone();
    });
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(468.), px(608.)));
    ui.run_until_parked();
    ui.update(|w, cx| panel.update(cx, |p, cx| p.pad_open(Win::Awards, w, cx)));
    ui.run_until_parked();
    press(&panel, ui, &[Down, A, Right]);
    panel.read_with(ui, |p, _| assert!(p.achievements.reading()));
    press(&panel, ui, &[B, X, A, Start]);
    panel.read_with(ui, |p, _| {
        assert!(!p.achievements.reading() && !p.pad.modal());
        assert_eq!(p.achievements.editor.text, "й");
    });
    press(&panel, ui, &[B]);
    panel.read_with(ui, |p, _| assert!(p.achievements.editor.text.is_empty()));
}

#[gpui::test]
fn gamepad_answer_is_bound_to_the_displayed_ring_and_controls_the_same_call(
    cx: &mut TestAppContext,
) {
    let (owner, session) = fixture(cx);
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(1280.), px(720.)));
    let ring = |app: &mut Launcher, cx: &mut Cx| {
        let token = app.preview_incoming(0);
        cx.notify();
        token
    };
    owner.update(ui, ring);
    press(&panel, ui, &[Y, Down]);
    let current = owner.update(ui, ring);
    press(&panel, ui, &[A]);
    owner.read_with(ui, |a, cx| {
        assert_eq!(a.incoming_alert(), Some((0, current)));
        assert!(a.overlay_steam_call(cx).is_none());
    });
    press(&panel, ui, &[Y, Down, A, Y, Down, A]);
    let id = owner.read_with(ui, |a, cx| {
        assert!(a.incoming_alert().is_none());
        let (id, index, state) = a.overlay_steam_call(cx).unwrap();
        assert_eq!(index, 0);
        assert!(matches!(
            state,
            crate::voice::State::Live { muted: true, .. }
        ));
        id
    });
    // Leave Friends. Both the contextual and global menus must still control this call.
    press(&panel, ui, &[RB, Y, Down, Down, A, Back]);
    owner.read_with(ui, |a, cx| assert!(a.overlay_deafened(id, cx)));
    panel.read_with(ui, |p, _| {
        assert_eq!(p.pad_window(), Some(Win::Notes));
        let menu = p.pad.menu.as_ref().unwrap();
        assert_eq!(menu.items[1].0, "Открыть чат звонка");
        assert_eq!(menu.items[2].0, "Вернуть звук звонка");
        assert!(menu.items[3].0.starts_with("Завершить звонок"));
    });
    press(&panel, ui, &[Down, Down, A, Y, A]);
    owner.read_with(ui, |a, cx| {
        assert!(!a.overlay_deafened(id, cx));
        assert!(matches!(
            a.overlay_steam_call(cx),
            Some((current, 0, crate::voice::State::Live { muted: true, .. })) if current == id
        ));
    });
    panel.read_with(ui, |p, _| {
        assert_eq!(p.pad_window(), Some(Win::Friends));
        assert_eq!(
            p.chat.dialog.as_ref().unwrap().target.peer,
            (Store::Steam, 41)
        );
    });
    // A pointer confirmation appeared after the controller menu was drawn.
    press(&panel, ui, &[Y, Down, Down, Down]);
    panel.update(ui, |p, _| p.workspace.confirm_exit = Some(Instant::now()));
    press(&panel, ui, &[A, B]);
    owner.read_with(ui, |a, cx| assert_eq!(a.overlay_steam_call(cx).unwrap().0, id));
    press(&panel, ui, &[Y, Down, Down, Down, A]);
    owner.read_with(ui, |a, cx| assert!(a.overlay_steam_call(cx).is_none()));
}

#[gpui::test]
fn gamepad_call_actions_do_not_follow_a_different_game(cx: &mut TestAppContext) {
    let (owner, session) = fixture(cx);
    let other = owner.read_with(cx, |a, _| {
        a.games
            .iter()
            .find(|g| g.uid != session.uid)
            .unwrap()
            .uid
            .clone()
    });
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(1280.), px(720.)));
    owner.update(ui, |a, cx| {
        let token = a.preview_incoming(0);
        a.connect_overlay_call(a.peer(0), &other, Some(token), cx)
            .unwrap();
    });
    for button in [Y, Back] {
        press(&panel, ui, &[button]);
        panel.read_with(ui, |p, cx| {
            assert!(owner.read(cx).overlay_call_for_game(&other, cx).is_some());
            let menu = p.pad.menu.as_ref().unwrap();
            assert!(!menu
                .items
                .iter()
                .any(|(_, cmd)| matches!(cmd, actions::Command::Voice(..))));
        });
        press(&panel, ui, &[B]);
    }
}

#[gpui::test]
fn closing_the_game_needs_a_visible_second_choice_and_can_be_cancelled(cx: &mut TestAppContext) {
    let (owner, session) = fixture(cx);
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(720.), px(500.)));
    ui.run_until_parked();
    press(&panel, ui, &[Back, Up, A]);
    panel.read_with(ui, |p, _| {
        assert!(p.workspace.confirm_exit.is_some());
        let confirm = p.pad.menu.as_ref().unwrap();
        assert!(confirm.shown && confirm.selected == 0);
        assert!(matches!(confirm.items[0].1, actions::Command::Cancel));
    });
    press(&panel, ui, &[A]);
    panel.read_with(ui, |p, _| {
        assert!(p.workspace.confirm_exit.is_none() && !p.pad.modal())
    });
    press(&panel, ui, &[Back]);
    ui.update(|_, cx| panel.update(cx, |p, cx| p.pad_pointer(None, cx)));
    panel.read_with(ui, |p, _| assert!(!p.pad.visible && !p.pad.modal()));
}

#[gpui::test]
fn gamepad_confirmation_survives_reading_the_prompt(cx: &mut TestAppContext) {
    let (owner, session) = fixture(cx);
    let (panel, ui) =
        cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
    ui.simulate_resize(size(px(720.), px(500.)));
    ui.run_until_parked();
    press(&panel, ui, &[Back, Up, A]);
    ui.update(|_, cx| {
        panel.update(cx, |p, _| {
            let ticket = Instant::now() - std::time::Duration::from_secs(30);
            p.workspace.confirm_exit = Some(ticket);
            p.pad_confirm_exit(ticket);
        })
    });
    press(&panel, ui, &[Down, A]);
    panel.read_with(ui, |p, _| {
        assert!(p.workspace.confirm_exit.is_none() && !p.pad.modal());
    });
    // A preview has no real game window. Failure must be visible.
    #[cfg(debug_assertions)]
    assert!(ui.debug_bounds("exit-notice").is_some());
}
