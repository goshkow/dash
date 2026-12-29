use crate::{art, Cx, Launcher};
use gpui::Window;

impl Launcher {
    /// Run once on the main window. A normal render rebuilds the visible assets
    /// on return. A manually started trailer stays stopped.
    pub(crate) fn release_tray_resources(&mut self, w: &mut Window, cx: &mut Cx) {
        self.control_video(crate::video::Control::Stop, cx);
        self.rt.editorial_active = false;
        self.rt.editorial_video.clear(cx);
        self.release_profile_pictures(w, cx);
        self.clear_cover_tilts(w, cx);
        crate::captures::clear(w, cx);
        art::clear_item_images(w, cx);
        art::local_icons::clear(cx);
        art::release_community_window(w, cx);

        // Several games can share a catalog or custom key. Protect the union
        // before evicting anything, including games still in the launch handoff.
        let active = self
            .games
            .iter()
            .filter(|g| self.rt.playing.contains(&g.uid) || self.game_in_use(g))
            .flat_map(|g| std::iter::once(g.key).chain(g.artwork.into_iter().flatten()))
            .collect::<std::collections::HashSet<_>>();
        self.recent_art.retain(|key| active.contains(key));
        art::release_tray_art(active, cx);
    }
}

#[cfg(all(test, feature = "previews"))]
#[gpui::test]
fn tray_releases_main_media_and_preserves_playing_art_and_chat(cx: &mut gpui::TestAppContext) {
    use crate::art::Kind::*;
    use std::time::Instant;

    let (app, ui) = cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
    ui.update(|w, cx| {
        app.update(cx, |a, cx| {
            let game = a.index("deadlock");
            let other = a.index("rdr2");
            let shared = "dash-art-shared-tray";
            a.games[game].artwork[1] = Some(shared);
            a.games[other].artwork[1] = Some(shared);
            a.rt.playing.insert(a.games[game].uid.clone());
            a.rt.starting.insert(a.games[game].uid.clone());
            a.recent_art = vec![shared, "deadlock", "tray-old"];
            a.input = "draft".into();
            a.rt.video = crate::video::Player::still(other, 0, 7);
            let controls = a.rt.video.capture_controls();
            a.rt.editorial_active = true;
            a.rt.editorial_video.urls.push("fixture".into());
            let keep = [
                ("deadlock", Cover),
                (shared, Hero),
                ("deadlock", Small),
                ("dash-art-tray-icon", AppIcon(42)),
            ];
            let discard = [
                ("deadlock", News(0)),
                ("deadlock", Feature),
                ("deadlock", Ambient),
                ("deadlock", Soft),
                ("deadlock", MistLogo),
                ("tray-old", Hero),
                ("tray-old", Cover),
                ("tray-old", Small),
                ("product-art-tray", Small),
                ("product-art-tray", Feature),
            ];
            for key in keep.into_iter().chain(discard) {
                let _ = cx.fetch_asset::<art::Art>(&key);
            }
            a.release_tray_resources(w, cx);
            a.release_tray_resources(w, cx);
            assert!(matches!(
                controls.try_recv(),
                Ok(crate::video::Control::Stop)
            ));
            assert!(!a.rt.editorial_active && a.rt.editorial_video.urls.is_empty());
            assert!(a.rt.playing.contains(&a.games[game].uid));
            assert_eq!(a.input, "draft");
            assert_eq!(a.recent_art, [shared, "deadlock"]);
            for key in keep {
                assert!(cx.has_asset::<art::Art>(&key));
            }
            for key in discard {
                assert!(!cx.has_asset::<art::Art>(&key));
            }
            assert!(!cx.has_asset::<art::Art>(&("tray-old", Logo)));
            // A normal request after restoring the launcher must load again.
            let _ = cx.fetch_asset::<art::Art>(&discard[0]);
            assert!(cx.has_asset::<art::Art>(&discard[0]));
            a.release_tray_resources(w, cx);
            assert!(!cx.has_asset::<art::Art>(&discard[0]));
        });
    });
}
