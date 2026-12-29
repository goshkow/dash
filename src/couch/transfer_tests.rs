use super::*;
use ::core::prelude::v1::test;
use gpui::TestAppContext;
use library::downloads::Transfer;

fn setup(a: &mut Launcher, target: Target, phase: Phase) {
    a.demo = true;
    a.games.truncate(1);
    let game = &mut a.games[0];
    game.owned = true;
    game.store = target.store();
    game.drive = 'D';
    game.stamp = library::now();
    game.sources = vec![Launch {
        target: target.clone(),
        dir: r"D:\Games\Example".into(),
        bytes: 640,
    }];
    let mut row = Transfer::pending(target, game.title.clone(), Some('D'));
    row.phase = phase;
    row.requested = None;
    row.done = 640;
    row.total = 1_000;
    a.rt.transfers = vec![row];
}

fn download(target: Target, phase: Phase) -> Transfer {
    let mut t = Transfer::pending(target, "Example".into(), None);
    t.requested = None;
    t.phase = phase;
    t
}

fn filter_downloads(a: &mut Launcher, index: usize, cx: &mut Cx) {
    a.couch_input(Pad::Y, cx);
    let sheet = a.rt.couch.sheet.as_ref().unwrap();
    assert_eq!(sheet.choices.len(), Tab::Downloads.filters().len());
    assert_eq!(sheet.selected, a.rt.couch.filter());
    let from = sheet.selected;
    let step = if index > from { Pad::Down } else { Pad::Up };
    for _ in 0..index.abs_diff(from) {
        a.couch_input(step, cx);
    }
    a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
    a.couch_input(Pad::A, cx);
    assert_eq!(a.rt.couch.filter(), index);
    assert!(a.rt.couch.sheet.is_none());
}

#[gpui::test]
fn download_uses_personal_art_even_without_stock_images(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        setup(a, Target::Steam(42), Phase::Paused);
        a.begin_couch(cx);
        a.couch_tab(Tab::Downloads, cx);
        let entry = a.rt.couch.focused().unwrap().clone();
        a.games[0].key = "custom";
        a.games[0].artwork = [Some("poster"), None, Some("wordmark"), None];
        let art = a.couch_art(&entry).unwrap();
        assert_eq!(art.hero, None);
        assert_eq!(art.logo, Some("wordmark"));
        a.games[0].artwork[1] = Some("wall");
        assert_eq!(a.couch_art(&entry), Backdrop::new("wall", "wordmark"));
        a.rt.prefs.hidden.insert(a.games[0].uid.clone());
        assert!(a.couch_art(&entry).is_none());
    });
}

#[gpui::test]
fn download_filters_follow_visible_sections_and_preserve_queue_order(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        setup(a, Target::Steam(42), Phase::Paused);
        a.rt.prefs.hidden.insert(a.games[0].uid.clone());
        a.rt.blocked_apps.insert(43);
        let mut scheduled = download(Target::Steam(44), Phase::Update);
        scheduled.scheduled_at = Some(library::now() + 3600);
        a.rt.transfers.extend([
            download(Target::Epic("update".into()), Phase::Update),
            download(Target::Epic("queued".into()), Phase::Queued),
            download(Target::Steam(45), Phase::Paused),
            scheduled,
            download(Target::Steam(46), Phase::Verifying),
            download(Target::Steam(47), Phase::Waiting),
            download(Target::Epic("active".into()), Phase::Downloading),
            download(Target::Steam(43), Phase::Staging),
        ]);
        a.begin_couch(cx);
        a.couch_tab(Tab::Downloads, cx);
        assert_eq!(a.couch_download_counts(), [7, 2, 1, 2, 1, 1]);
        assert_eq!(a.hub_transfer_index(), Some(5));
        for (filter, expected) in [
            (0, vec![5, 7, 2, 6, 4, 3, 1]),
            (1, vec![5, 7]),
            (2, vec![1]),
            (3, vec![2, 6]),
            (5, vec![3]),
            (4, vec![4]),
        ] {
            filter_downloads(a, filter, cx);
            let actual: Vec<_> =
                a.rt.couch
                    .rows
                    .iter()
                    .map(|e| match e {
                        Entry::Download(i, _) => *i,
                        _ => panic!("unexpected download entry"),
                    })
                    .collect();
            assert_eq!(actual, expected);
        }
        a.rt.transfers[4].scheduled_at = Some(1);
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none() && a.popup == D::None);
        a.couch_refresh();
        assert!(a.rt.couch.rows.is_empty());
        assert_eq!(a.couch_download_counts(), [7, 2, 2, 2, 0, 1]);
        a.couch_input(Pad::A, cx);
        assert_eq!(a.rt.couch.sheet.as_ref().unwrap().selected, 4);
    });
}

#[gpui::test]
fn download_focus_tracks_target_and_rejects_stale_bindings(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        setup(a, Target::Steam(42), Phase::Paused);
        a.rt.transfers
            .push(download(Target::Epic("first".into()), Phase::Downloading));
        a.begin_couch(cx);
        a.couch_tab(Tab::Downloads, cx);
        a.couch_input(Pad::Right, cx);
        let focus = a.rt.couch.focused().unwrap().clone();
        assert!(matches!(focus, Entry::Download(0, Target::Steam(42))));
        filter_downloads(a, 5, cx);
        assert!(a.rt.couch.focused().unwrap().same(&focus));
        filter_downloads(a, 0, cx);
        assert_eq!(a.rt.couch.index(), 1);
        a.rt.transfers[0].phase = Phase::Verifying;
        // Both external states offer the same information button.
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.couch_refresh();
        assert_eq!(a.rt.couch.index(), 0);
        assert!(a.rt.couch.focused().unwrap().same(&focus));
        a.rt.transfers.swap(0, 1);
        a.couch_pick(Tab::Downloads, 0, &focus, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.couch_refresh();
        assert_eq!(a.rt.couch.index(), 1);
        assert!(matches!(
            a.rt.couch.focused(),
            Some(Entry::Download(1, Target::Steam(42)))
        ));
        a.couch_tab(Tab::Home, cx);
        a.rt.transfers[0].phase = Phase::Queued;
        a.couch_tab(Tab::Downloads, cx);
        assert!(a.rt.couch.focused().unwrap().same(&focus));
        assert_eq!(a.rt.couch.index(), 0);
        a.rt.prefs.hidden.insert(a.games[0].uid.clone());
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none() && a.popup == D::None);
        a.couch_refresh();
        assert!(matches!(
            a.rt.couch.focused(),
            Some(Entry::Download(0, Target::Epic(_)))
        ));
        assert!(a.history.is_empty() && a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn update_checks_ownership_without_leaving_the_game_card(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        setup(a, Target::Steam(42), Phase::Update);
        a.motion = false;
        a.begin_couch(cx);
        a.couch_input(Pad::Down, cx);
        let ticket = a.rt.couch.card.as_ref().unwrap().ticket;
        let index = a.rt.couch.index();
        let entry = a.rt.couch.focused().unwrap();
        assert_eq!(a.couch_primary(entry), "Обновить");
        assert_eq!(a.couch_primary_icon(entry), "download");
        a.couch_input(gamepad::keyboard("enter").unwrap(), cx);
        assert!(a.popup == D::Connect(Store::Steam));
        a.couch_input(Pad::B, cx);
        assert_eq!(a.rt.couch.tab, Tab::Home);
        assert_eq!(a.rt.couch.index(), index);
        assert_eq!(a.rt.couch.card.as_ref().unwrap().ticket, ticket);
        assert!(a.history.is_empty() && a.rt.opened.is_empty());
    });
}

#[gpui::test]
fn stale_actions_reject_another_session_build_or_transfer_command(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        setup(a, Target::Steam(42), Phase::Update);
        a.begin_couch(cx);
        a.couch_tab(Tab::Library, cx);
        let entry = a.rt.couch.focused().unwrap().clone();
        let old = a.couch_action_binding(&entry);
        a.rt.session = a.rt.session.wrapping_add(1);
        a.couch_input(Pad::A, cx);
        assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
        assert!(a.couch_action_binding(&entry) != old);
        a.couch_refresh();
        a.rt.transfers[0].build += 1;
        a.couch_input(Pad::A, cx);
        assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
        a.couch_refresh();
        a.rt.transfers[0].phase = Phase::Downloading;
        a.couch_input(Pad::A, cx);
        assert!(a.rt.couch.sheet.is_none());
        a.couch_refresh();
        assert_eq!(a.couch_primary(&entry), "Сведения");
        a.couch_input(Pad::A, cx);
        assert!(a
            .rt
            .couch
            .sheet
            .as_ref()
            .unwrap()
            .note
            .contains("другая программа"));
        a.couch_input(Pad::B, cx);
        a.rt.transfers.clear();
        a.couch_input(gamepad::keyboard("enter").unwrap(), cx);
        assert!(a.popup == D::None && a.rt.couch.sheet.is_none() && a.rt.playing.is_empty());
        assert_eq!(a.rt.couch.tab, Tab::Library);
        assert!(a.history.is_empty() && a.rt.opened.is_empty());
        a.games.clear();
        assert!(a.couch_action_binding(&entry) != old);
    });
}

#[cfg(feature = "previews")]
#[gpui::test]
fn completed_downloads_revalidate_before_opening_a_personal_game(cx: &mut TestAppContext) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.demo = true;
        a.motion = false;
        a.preview_completed_downloads();
        let hidden = a.index("witcher");
        let steam = a.index("cyberpunk");
        let epic = a.index("aw2");
        a.rt.prefs.private.insert(a.games[hidden].uid.clone());
        a.begin_couch(cx);
        a.rt.couch.filters[Tab::Library as usize] = 3;
        a.couch_tab(Tab::Downloads, cx);
        a.couch_input(Pad::Y, cx);
        let menu = a.rt.couch.sheet.as_ref().unwrap();
        assert_eq!(menu.choices.len(), 7);
        assert_eq!(menu.choices[6].1, "Завершено · 2");
        for _ in 0..6 {
            a.couch_input(Pad::Down, cx);
        }
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        a.couch_input(Pad::A, cx);
        assert_eq!(a.rt.couch.sheet.as_ref().unwrap().choices.len(), 2);
        a.couch_input(Pad::B, cx);
        assert_eq!(a.rt.couch.sheet.as_ref().unwrap().selected, 6);
        a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
        a.couch_input(Pad::A, cx);
        let history = a.rt.couch.sheet.as_ref().unwrap();
        let id = history.id;
        history.simulate_paint();
        a.games[steam].sources[0].dir = r"D:\Moved".into();
        a.couch_input(Pad::A, cx);
        assert_ne!(a.rt.couch.sheet.as_ref().unwrap().id, id);
        a.rt.prefs.hidden.insert(a.games[steam].uid.clone());
        a.couch_sheet_pick(id, Some(0), cx);
        assert_eq!(a.rt.couch.tab, Tab::Downloads);
        assert!(a.rt.couch.card.is_none());
        let history = a.rt.couch.sheet.as_ref().unwrap();
        assert_eq!(history.choices.len(), 1);
        assert!(history.choices[0].1.contains(&a.games[epic].title));
        history.simulate_paint();
        a.couch_input(Pad::A, cx);
        assert_eq!(a.rt.couch.tab, Tab::Library);
        assert!(a
            .rt
            .couch
            .card
            .as_ref()
            .is_some_and(|c| c.home && c.index == epic));
        assert!(a.rt.couch.active && a.history.is_empty() && a.rt.opened.is_empty());
    });
}

#[cfg(feature = "previews")]
#[gpui::test]
fn pause_keeps_the_same_game_and_rejects_repeated_input(cx: &mut TestAppContext) {
    for phase in [Phase::Downloading, Phase::Verifying] {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, Target::Steam(42), phase);
            a.motion = false;
            a.rt.installs.preview_running(a.rt.transfers[0].clone());
            a.begin_couch(cx);
            a.couch_input(Pad::Down, cx);
            let ticket = a.rt.couch.card.as_ref().unwrap().ticket;
            assert_eq!(a.couch_primary(a.rt.couch.focused().unwrap()), "Пауза");
            a.couch_input(Pad::A, cx);
            assert!(!a.rt.installs.can_control(&a.rt.transfers[0]));
            assert_eq!(a.rt.transfers[0].done, 640);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none());
            assert_eq!(a.rt.couch.card.as_ref().unwrap().ticket, ticket);
            assert_eq!(a.rt.couch.tab, Tab::Home);
            assert!(a.history.is_empty());
        });
    }
}

#[cfg(feature = "previews")]
#[gpui::test]
fn resume_and_update_queue_the_displayed_epic_copy_inline(cx: &mut TestAppContext) {
    use crate::accounts::epic::{GameLicense, Library};
    use egs_api::{api::types::account::UserData, EpicGames};
    for phase in [Phase::Paused, Phase::Update] {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let key = "ns:base:win".to_owned();
            let target = Target::Epic(key.clone());
            setup(a, target.clone(), phase);
            a.rt.egs.generation = 1; // preview_running binds its jobs to slot 1.
            a.rt.egs.id = format!("{:032x}", 71);
            let mut user = UserData::new();
            user.account_id = Some(a.rt.egs.id.clone());
            let mut api = EpicGames::new();
            api.set_user_details(user);
            a.rt.egs.session = Some(std::sync::Arc::new(api));
            a.rt.egs.library = Some(std::sync::Arc::new(Library {
                id: a.rt.egs.id.clone(),
                games: vec![GameLicense {
                    app: key,
                    ..Default::default()
                }],
                ..Default::default()
            }));
            a.rt.profile_key = a.rt.selected_profile_key();
            assert_eq!(a.rt.preferred_owner(&target), Some(a.rt.egs.generation));
            // Occupy the worker with a synthetic job. Nothing accesses a
            // provider, a live installation or the network in this test.
            let mut active = Transfer::pending(Target::Steam(88), "Other".into(), None);
            active.phase = Phase::Downloading;
            a.rt.installs.preview_running(active);
            if phase == Phase::Paused {
                a.rt.installs.preview_running(a.rt.transfers[0].clone());
            }
            a.begin_couch(cx);
            let selected = a.rt.couch.index();
            let expected = if phase == Phase::Paused {
                "Продолжить"
            } else {
                "Обновить"
            };
            assert_eq!(a.couch_primary(a.rt.couch.focused().unwrap()), expected);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.installs.contains(&target));
            assert_eq!(
                a.rt.installs.attempt(&target).unwrap().0,
                a.rt.egs.generation
            );
            let row = a.transfer_for(&a.games[0]).unwrap();
            assert_eq!(a.rt.transfers[row].phase, Phase::Queued);
            assert_eq!(a.rt.couch.tab, Tab::Home);
            assert_eq!(a.rt.couch.index(), selected);
            assert!(a.popup == D::None && a.history.is_empty() && a.rt.opened.is_empty());
        });
    }
}
