use super::{community_cover, release_community_window, CommunityCover, CommunityWindows};
use gpui::{div, prelude::*, App, Context, RenderImage, TestAppContext, Window, WindowId};
use std::{cell::Cell, sync::Arc};

// Exercise the real GPUI loader and atlases without touching the network or a
// profile's disk cache. Count starts so a load triggered by cleanup is visible.
#[derive(Default)]
struct Fixture(Cell<usize>);
impl gpui::Global for Fixture {}

pub(super) fn loading_fixture(cx: &App) -> bool {
    let Some(fixture) = cx.try_global::<Fixture>() else {
        return false;
    };
    fixture.0.set(fixture.0.get() + 1);
    true
}

pub(super) fn image() -> Arc<RenderImage> {
    super::render_bitmap(::image::DynamicImage::ImageRgba8(
        ::image::RgbaImage::from_pixel(8, 8, ::image::Rgba([120, 80, 32, 255])),
    ))
}

fn url(id: u32) -> String {
    format!("https://images.steamusercontent.com/ugc/{id}/{id:040x}/")
}

struct Gallery(Vec<u32>);

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().size_full().flex();
        for &id in &self.0 {
            let key = url(id);
            row = row
                .child(community_cover::<176>(&key, 16., 16., 0.).unwrap())
                .child(community_cover::<660>(&key, 16., 16., 0.).unwrap())
                .child(community_cover::<768>(&key, 16., 16., 0.).unwrap())
                .child(community_cover::<1366>(&key, 16., 16., 0.).unwrap());
        }
        row
    }
}

fn assert_cached(cx: &App, id: u32, cached: bool) {
    let key = url(id);
    assert_eq!(cx.has_asset::<CommunityCover<176>>(&key), cached);
    assert_eq!(cx.has_asset::<CommunityCover<660>>(&key), cached);
    assert_eq!(cx.has_asset::<CommunityCover<768>>(&key), cached);
    assert_eq!(cx.has_asset::<CommunityCover<1366>>(&key), cached);
}

fn large(cx: &App, window: WindowId, id: u32) -> std::sync::Weak<RenderImage> {
    let key = url(id);
    cx.global::<CommunityWindows<1366>>().0[&window]
        .0
        .iter()
        .find(|entry| entry.key == key)
        .unwrap()
        .image
        .clone()
}

#[gpui::test]
fn tray_community_hiding_drops_only_the_main_atlas_and_private_decodes(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Fixture::default()));
    let main = cx.add_window(|_, _| Gallery(vec![1, 2]));
    let overlay = cx.add_window(|_, _| Gallery(vec![1]));
    cx.run_until_parked();
    let (shared, private) = cx.update(|cx| {
        let shared = large(cx, main.window_id(), 1);
        assert!(shared.ptr_eq(&large(cx, overlay.window_id(), 1)));
        assert_eq!(cx.global::<Fixture>().0.get(), 8);
        (shared, large(cx, main.window_id(), 2))
    });
    main.update(cx, |gallery, w, cx| {
        assert!(w.has_image_atlas_entry(&shared.upgrade().unwrap()));
        assert!(w.has_image_atlas_entry(&private.upgrade().unwrap()));
        gallery.0.clear();
        release_community_window(w, cx);
        release_community_window(w, cx);
        cx.notify();
    })
    .unwrap();
    cx.run_until_parked();
    assert!(private.upgrade().is_none());
    main.update(cx, |_, w, _| {
        assert!(!w.has_image_atlas_entry(&shared.upgrade().unwrap()));
    })
    .unwrap();
    overlay
        .update(cx, |_, w, cx| {
            assert!(w.has_image_atlas_entry(&shared.upgrade().unwrap()));
            assert_cached(cx, 1, true);
            assert_cached(cx, 2, false);
            w.remove_window();
        })
        .unwrap();
    cx.run_until_parked();
    assert!(shared.upgrade().is_none());
    cx.update(|cx| {
        assert_cached(cx, 1, false);
        assert_eq!(cx.global::<Fixture>().0.get(), 8);
    });
}

#[gpui::test]
fn tray_community_scroll_and_reopen_keep_other_windows_and_forget_closed_ids(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_global(Fixture::default()));
    let other = cx.add_window(|_, _| Gallery(vec![1]));
    cx.run_until_parked();
    let shared = cx.update(|cx| large(cx, other.window_id(), 1));
    for _ in 0..3 {
        let overlay = cx.add_window(|_, _| Gallery(vec![1]));
        cx.run_until_parked();
        for id in 2..=9 {
            overlay
                .update(cx, |gallery, _, cx| {
                    gallery.0[0] = id;
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
        }
        let last = cx.update(|cx| {
            let cache = &cx.global::<CommunityWindows<1366>>().0;
            assert_eq!(cache[&overlay.window_id()].0.len(), 6);
            assert!(!cx.has_asset::<CommunityCover<1366>>(&url(2)));
            assert_cached(cx, 1, true);
            large(cx, overlay.window_id(), 9)
        });
        assert!(last.upgrade().is_some());
        overlay.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
        assert!(last.upgrade().is_none());
        assert!(shared.upgrade().is_some());
        cx.update(|cx| {
            assert_cached(cx, 9, false);
            assert_eq!(cx.global::<CommunityWindows<176>>().0.len(), 1);
            assert_eq!(cx.global::<CommunityWindows<660>>().0.len(), 1);
            assert_eq!(cx.global::<CommunityWindows<768>>().0.len(), 1);
            assert_eq!(cx.global::<CommunityWindows<1366>>().0.len(), 1);
        });
    }
    other.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(shared.upgrade().is_none());
    cx.update(|cx| {
        assert_cached(cx, 1, false);
        assert!(cx.global::<CommunityWindows<1366>>().0.is_empty());
    });
}
