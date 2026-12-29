//! Steam avatar and frame layers share the decoded picture cache. Only the
//! visible layers need a wake-up, at the end of their current frame.
use super::{cached, Key};
use dash_cm::wardrobe::Slot;
use gpui::{prelude::*, AnyElement, App, Corners, ImageId, ObjectFit, RenderImage, Task, Window};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

struct Playback {
    image: ImageId,
    start: Instant,
    until: Instant,
    index: usize,
    wake: Task<()>,
}

pub(super) fn frame_at(image: &RenderImage, elapsed: Duration) -> (usize, Duration) {
    // The decoder keeps a bounded number of frames with whole-ms delays.
    // Skip missed frames after a stall without replaying them in a burst.
    let ms = |i| Duration::from(image.delay(i)).as_millis().max(1);
    let total: u128 = (0..image.frame_count()).map(ms).sum();
    let mut offset = elapsed.as_millis() % total;
    for i in 0..image.frame_count() {
        let duration = ms(i);
        if offset < duration {
            return (i, Duration::from_millis((duration - offset) as u64));
        }
        offset -= duration;
    }
    unreachable!("offset is inside one complete loop")
}

fn frame(image: &RenderImage, id: String, window: &mut Window, cx: &mut App) -> usize {
    if image.frame_count() <= 1 || !window.is_window_active() || cx.reduce_motion() {
        return 0;
    }
    window.with_global_id(id.into(), |key, window| {
        window.with_element_state(key, |previous: Option<Playback>, window| {
            let now = cx.background_executor().now();
            let mut start = now;
            if let Some(state) = previous.filter(|state| state.image == image.id) {
                if now < state.until && !state.wake.is_ready() {
                    return (state.index, state);
                }
                start = state.start;
            }
            let (index, delay) = frame_at(image, now - start);
            let view = window.current_view();
            let timer = cx.background_executor().timer(delay);
            let wake = cx.spawn(async move |cx| {
                timer.await;
                cx.update(|cx| cx.notify(view));
            });
            (
                index,
                Playback {
                    image: image.id,
                    start,
                    until: now + delay,
                    index,
                    wake,
                },
            )
        })
    })
}

pub(super) fn animation(
    url: &str,
    poster: Option<&str>,
    slot: Slot,
    w: f32,
    h: f32,
    radius: f32,
    id: String,
) -> AnyElement {
    let primary = (url.to_owned(), true);
    let still = (poster.unwrap_or(url).to_owned(), false);
    let alternate = poster.filter(|p| *p != url).and_then(|p| {
        let ext = p.rsplit('.').next()?;
        ["png", "webp", "gif"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
            .then(|| (p.to_owned(), true))
    });
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            if !bounds.intersects(&window.content_mask().bounds) {
                return;
            }
            let Some(image) = load(&primary, &still, alternate.as_ref(), window, cx) else {
                return;
            };
            let index = frame(&image, id, window, cx);
            let fit = if slot == Slot::Frame {
                ObjectFit::Contain
            } else {
                ObjectFit::Cover
            };
            let source = fit.get_bounds(bounds, image.size(index));
            let _ = window.paint_image(
                bounds,
                source,
                Corners::all(gpui::px(radius)),
                image,
                index,
                false,
            );
        },
    )
    .w(gpui::px(w))
    .h(gpui::px(h))
    .flex_none()
    .into_any_element()
}

fn load(
    primary: &Key,
    still: &Key,
    alternate: Option<&Key>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let placeholder = match cached(primary, window, cx) {
        Some(Ok(image)) if image.frame_count() > 1 => return Some(image),
        Some(Ok(image)) => Some(image),
        Some(Err(_)) => None,
        None if primary.0 == still.0 => return None,
        None => return cached(still, window, cx)?.ok(),
    };
    // Both frame files can be named .png. For a reversed pair,
    // trust the decoded frame count instead of the suffix.
    if let Some(other) = alternate {
        if let Some(Ok(clip)) = cached(other, window, cx) {
            if clip.frame_count() > 1 {
                return Some(clip);
            }
        }
    }
    placeholder.or_else(|| cached(still, window, cx)?.ok())
}
