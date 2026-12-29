use super::*;
#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn sample_artwork(&mut self, name: &str, cx: &mut Cx) {
        let i = self.index("cyberpunk");
        self.rt.prefs.top_nav = true;
        self.games[i].owned = true;
        self.games[i].drive = 'D';
        self.goto(P::Games);
        self.goto(P::Game(i));
        self.edit_artwork(Edit::Open(i), cx);
        let a = &mut self.artwork;
        match name {
            "artwork-logo" => a.slot = Slot::Logo,
            "artwork-icon" => a.slot = Slot::Icon,
            "artwork-key" => a.screen = Screen::Key,
            "artwork-search" => {
                a.screen = Screen::Search;
                a.matches = vec![
                    grid::Match {
                        id: 1,
                        name: "Cyberpunk 2077".into(),
                    },
                    grid::Match {
                        id: 2,
                        name: "Cyberpunk 2077: Phantom Liberty".into(),
                    },
                ];
            }
            "artwork-grid" => {
                a.screen = Screen::Gallery;
                a.connected = true;
                a.page = Some(grid::Page {
                    title: self.games[i].title.clone(),
                    more: true,
                    items: self
                        .games
                        .iter()
                        .take(6)
                        .enumerate()
                        .map(|(i, g)| grid::Item {
                            id: i as u64 + 1,
                            thumb: format!("fixture:{}", g.key),
                            url: String::new(),
                            author: format!("Artist {}", i + 1),
                            width: 600,
                            height: 900,
                        })
                        .collect(),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn imported_logo_survives_source_removal_rescan_and_cancel_until_reset(
        cx: &mut TestAppContext,
    ) {
        use crate::art::Kind;
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("DashLauncher");
        let source = temp.path().join("Логотип.png");
        let pixels = ::image::RgbaImage::from_fn(31, 13, |x, y| {
            ::image::Rgba([45, 217, y as u8, (x * 255 / 30) as u8])
        });
        pixels.save(&source).unwrap();
        let report = || library::Report {
            user: 42,
            profile_key: 42,
            games: library::catalog(),
            ..Default::default()
        };
        files::with_test_root(&root, || {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            let (uid, custom, saved) = app.update(cx, |app, cx| {
                assert!(app.demo); // try_save_prefs must not write an actual profile.
                app.apply_report(report());
                let i = app.index("cyberpunk");
                let uid = app.games[i].uid.clone();
                let original = app.games[i].key;
                app.popup = D::Sources(i);
                app.act(A::Artwork(Edit::Open(i)), cx);
                app.act(A::Artwork(Edit::Tab(Slot::Logo)), cx);
                let ticket = app.artwork.start("test");
                let hash = files::import(&source, app.artwork.slot).unwrap();
                let managed = files::path(&hash).unwrap();
                assert_eq!(managed, root.join("artwork").join(format!("{hash}.png")));
                fs::remove_file(&source).unwrap();
                assert_eq!(::image::open(&managed).unwrap().into_rgba8(), pixels);
                app.finish_art(&ticket, Ok(tasks::ResultArt::Image(hash.clone())), cx);
                let custom = app.artwork.preview[Slot::Logo as usize].unwrap();
                assert_ne!(custom, original);
                assert!(app.artwork.dirty());
                assert!(!app.rt.prefs.artwork.contains_key(&uid));
                assert_eq!(app.games[i].library_art(Kind::Logo), original);
                app.act(A::Artwork(Edit::Save), cx);
                assert!(app.popup == D::Sources(i));
                assert_eq!(app.rt.prefs.artwork[&uid], [None, None, Some(hash), None]);
                assert_eq!(app.games[i].library_art(Kind::Logo), custom);
                let saved = serde_json::to_vec(&app.rt.prefs).unwrap();

                // A scan started before Save has stale preferences and new indices.
                let mut scan = report();
                scan.games.reverse();
                app.apply_report(scan);
                let game = app.games.iter().find(|g| g.uid == uid).unwrap();
                assert_eq!(game.library_art(Kind::MistLogo), custom);
                assert_eq!(game.library_art(Kind::Cover), original);
                (uid, custom, saved)
            });

            // A new launcher must restore only from the saved profile and managed PNG.
            let fresh = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            fresh.update(cx, |app, cx| {
                assert!(app.demo);
                let mut scan = report();
                scan.prefs = serde_json::from_slice(&saved).unwrap();
                app.apply_report(scan);
                let i = app.games.iter().position(|g| g.uid == uid).unwrap();
                assert_eq!(app.games[i].library_art(Kind::Logo), custom);
                app.popup = D::Sources(i);
                for save in [false, true] {
                    app.act(A::Artwork(Edit::Open(i)), cx);
                    app.act(A::Artwork(Edit::Tab(Slot::Logo)), cx);
                    assert!(app.artwork.custom(Slot::Logo));
                    app.act(A::Artwork(Edit::Reset), cx);
                    assert!(!app.artwork.custom(Slot::Logo));
                    assert_eq!(app.games[i].library_art(Kind::Logo), custom);
                    app.act(
                        if save {
                            A::Artwork(Edit::Save)
                        } else {
                            A::Back
                        },
                        cx,
                    );
                    assert!(app.popup == D::Sources(i));
                    assert_eq!(app.rt.prefs.artwork.contains_key(&uid), !save);
                    assert_eq!(app.games[i].custom_art(Kind::Logo), !save);
                }
                let mut stale = report();
                stale.prefs = serde_json::from_slice(&saved).unwrap();
                app.apply_report(stale);
                let game = app.games.iter().find(|g| g.uid == uid).unwrap();
                assert_eq!(game.library_art(Kind::Logo), game.key);
                assert!(!app.rt.prefs.artwork.contains_key(&uid));
            });
        });
    }

    #[gpui::test]
    fn artwork_is_draft_until_save_and_old_imports_cannot_reopen_it(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |app, cx| {
            let i = app.index("cyberpunk");
            let uid = app.games[i].uid.clone();
            let key = app.games[i].key;
            let saved = [Some("b".repeat(64)), None, Some("c".repeat(64)), None];
            app.rt.prefs.artwork.insert(uid.clone(), saved.clone());
            app.popup = D::Sources(i);
            app.act(A::Artwork(Edit::Open(i)), cx);
            app.act(A::Artwork(Edit::Reset), cx);
            assert!(app.artwork.dirty());
            let ticket = app.artwork.start("test");
            app.act(A::Back, cx);
            assert!(app.popup == D::Sources(i));
            app.act(A::Artwork(Edit::Open(i)), cx);
            app.finish_art(&ticket, Err("stale"), cx);
            assert!(app.artwork.error.is_none());
            assert_eq!(app.artwork.draft, saved);
            app.act(A::Artwork(Edit::Tab(Slot::Logo)), cx);
            app.act(A::Artwork(Edit::Reset), cx);
            app.act(A::Artwork(Edit::Save), cx);
            assert_eq!(
                app.rt.prefs.artwork[&uid],
                [saved[0].clone(), None, None, None]
            );
            assert_eq!(app.games[i].key, key);
            app.act(A::Artwork(Edit::Open(i)), cx);
            app.act(A::Artwork(Edit::Reset), cx);
            app.act(A::Artwork(Edit::Save), cx);
            assert!(!app.rt.prefs.artwork.contains_key(&uid));
        });
    }

    #[gpui::test]
    fn profile_change_invalidates_picker_and_prevents_writing(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |app, cx| {
            let i = app.index("deadlock");
            app.edit_artwork(Edit::Open(i), cx);
            let ticket = app.artwork.start("test");
            app.rt.profile_key += 1;
            app.finish_art(&ticket, Err("stale"), cx);
            assert!(app.artwork.error.is_none());
            assert!(!app.persist_art(cx));
        });
    }
}
