//! A chat and a game can share the same decoded banner. Only retain the last
//! screen of invitations per window, independent of the length of its history.
use super::{framed, Art, Key, Kind, RequestedArt};
use gpui::{img, App, Img, Window, WindowId};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Screen {
    previous: Vec<&'static str>,
    drawing: Vec<&'static str>,
}

#[derive(Default)]
struct Banners {
    windows: HashMap<WindowId, Screen>,
    games: HashSet<&'static str>,
}
impl gpui::Global for Banners {}

fn banners(cx: &mut App) -> &mut Banners {
    if cx.try_global::<Banners>().is_none() {
        cx.on_window_closed(|cx, id| finish(id, true, cx)).detach();
    }
    cx.default_global::<Banners>()
}

pub(super) fn protect_games(games: HashSet<&'static str>, cx: &mut App) {
    banners(cx).games = games;
}

pub(super) fn protected((name, kind): Key, cx: &App) -> bool {
    let pins = cx.global::<Banners>();
    // Keep only variants used by game windows. Even the current game can
    // have unrelated store art, reflections, news and blurred backgrounds.
    (matches!(kind, Kind::Cover | Kind::Hero | Kind::Logo | Kind::Small)
        && pins.games.contains(name))
        || kind == Kind::Small
            && pins
                .windows
                .values()
                .any(|screen| screen.drawing.contains(&name) || screen.previous.contains(&name))
}

fn finish(id: WindowId, closed: bool, cx: &mut App) {
    if !cx
        .try_global::<Banners>()
        .is_some_and(|b| b.windows.contains_key(&id))
    {
        return;
    }
    let Some(mut screen) = cx.global_mut::<Banners>().windows.remove(&id) else {
        return;
    };
    if closed {
        screen.previous.append(&mut screen.drawing);
    }
    for name in screen.previous.drain(..) {
        let key = (name, Kind::Small);
        if !screen.drawing.contains(&name)
            && !protected(key, cx)
            && cx.global_mut::<RequestedArt>().0.remove(&key)
        {
            cx.remove_asset::<Art>(&key);
        }
    }
    if !closed {
        std::mem::swap(&mut screen.previous, &mut screen.drawing);
        cx.global_mut::<Banners>().windows.insert(id, screen);
    }
}

pub(crate) fn invite_picture(name: &'static str, w: f32, h: f32, radius: f32) -> Img {
    let image = img(move |window: &mut Window, cx: &mut App| {
        let id = window.window_handle().window_id();
        let drawing = &mut banners(cx).windows.entry(id).or_default().drawing;
        // Layout and paint can request the same image more than once. Compare
        // both sets only after all the virtualized rows have been laid out.
        if drawing.is_empty() {
            drawing.push(name);
            cx.defer(move |cx| finish(id, false, cx));
        } else if !drawing.contains(&name) {
            drawing.push(name);
        }
        window.use_asset::<Art>(&(name, Kind::Small), cx)
    });
    framed(image, w, h, radius)
}

#[cfg(all(test, feature = "previews"))]
#[gpui::test]
fn tray_chat_banners_follow_visible_rows_in_each_window(cx: &mut gpui::TestAppContext) {
    use gpui::{div, prelude::*, Context};

    struct Cards(Vec<&'static str>);
    impl Render for Cards {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(
                self.0
                    .iter()
                    .map(|&name| invite_picture(name, 86., 42., 7.)),
            )
        }
    }

    let chat = cx.add_window(|_, _| Cards(vec!["cs2", "deadlock", "cs2"]));
    let overlay = cx.add_window(|_, _| Cards(vec!["cs2"]));
    cx.run_until_parked();
    cx.update(|cx| {
        // Simulate ordinary shop thumbnails in addition to the drawn cards.
        static SHOP: std::sync::LazyLock<Vec<String>> =
            std::sync::LazyLock::new(|| (0..100).map(|i| format!("tray-store-{i}")).collect());
        for name in SHOP.iter() {
            let _ = cx.fetch_asset::<Art>(&(name.as_str(), Kind::Small));
        }
        assert!(cx.has_asset::<Art>(&("cs2", Kind::Small)));
        assert!(cx.has_asset::<Art>(&("deadlock", Kind::Small)));
        super::release_tray_art(["deadlock"].into(), cx);
        assert!(SHOP
            .iter()
            .all(|s| !cx.has_asset::<Art>(&(s.as_str(), Kind::Small))));
        assert!(cx.has_asset::<Art>(&("cs2", Kind::Small)));
    });

    // Scrolling one history must not drop a card still shown by the other.
    for (name, old) in [
        ("aw2", None),
        ("rdr2", Some("aw2")),
        ("cyberpunk", Some("rdr2")),
    ] {
        chat.update(cx, |cards, _, cx| {
            cards.0 = vec![name];
            cx.notify();
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(cx.has_asset::<Art>(&(name, Kind::Small)));
            if let Some(old) = old {
                assert!(!cx.has_asset::<Art>(&(old, Kind::Small)));
            }
            assert!(cx.has_asset::<Art>(&("cs2", Kind::Small)));
            assert!(cx.has_asset::<Art>(&("deadlock", Kind::Small)));
        });
    }
    overlay.update(cx, |_, w, _| w.remove_window()).unwrap();
    chat.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(cx.global::<Banners>().windows.is_empty());
        assert!(!cx.has_asset::<Art>(&("cs2", Kind::Small)));
        assert!(!cx.has_asset::<Art>(&("cyberpunk", Kind::Small)));
        assert!(cx.has_asset::<Art>(&("deadlock", Kind::Small)));
    });
}
