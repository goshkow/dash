use super::*;
use gpui::{canvas, fill, point, size, App, Bounds, IntoElement, RenderOnce, Window};
use std::sync::LazyLock;
use std::time::Instant;

pub(super) fn top_corners(radius: f32) -> Corners<Pixels> {
    Corners {
        top_left: px(radius),
        top_right: px(radius),
        ..Default::default()
    }
}

// GPUI clips children to a rectangle. Apply the same visible corners to every
// painted layer, including the image, the loading highlight and the fallback.
fn rounded<T: Styled>(layer: T, r: Corners<Pixels>) -> T {
    layer
        .rounded_tl(r.top_left)
        .rounded_tr(r.top_right)
        .rounded_bl(r.bottom_left)
        .rounded_br(r.bottom_right)
}

/// Animate only placeholders that are actually painted. A shared clock keeps
/// highlights in the thumbnail strip and in the main image in phase.
pub(crate) fn skeleton(w: f32, h: f32, radius: impl Into<Corners<Pixels>>, motion: bool) -> Div {
    let radius = radius.into();
    let base = rounded(rect(0., 0., w, h), radius)
        .overflow_hidden()
        .bg(rgb(0x28292b));
    if !motion || w <= 0. {
        return base;
    }
    base.child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if !crate::allow_loading_frames(window)
                    || !window.content_mask().bounds.intersects(&bounds)
                {
                    return;
                }
                static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
                let phase = (EPOCH.elapsed().as_secs_f32() / 1.7 + 0.38).fract();
                let band = (w * 0.41).clamp(35., 300.);
                let mid = (w + band * 2.) * phase - band;
                for (x, a, b) in [
                    (mid - band, 0xffffff00, 0xffffff10),
                    (mid, 0xffffff10, 0xffffff00),
                ] {
                    if x + band <= 0. || x >= w {
                        continue;
                    }
                    let mask = ContentMask {
                        bounds: Bounds::new(
                            bounds.origin + point(px(x), px(0.)),
                            size(px(band), px(h)),
                        ),
                    };
                    let gradient = linear_gradient(
                        90.,
                        linear_color_stop(rgba(a), x / w),
                        linear_color_stop(rgba(b), (x + band) / w),
                    );
                    window.with_content_mask(Some(mask), |window| {
                        window.paint_quad(fill(bounds, gradient).corner_radii(radius));
                    });
                }
                window.request_animation_frame();
            },
        )
        .size_full(),
    )
}

#[derive(IntoElement)]
struct Tile {
    key: &'static str,
    kind: art::Kind,
    w: f32,
    h: f32,
    radius: Corners<Pixels>,
    motion: bool,
    contain: bool,
}
impl RenderOnce for Tile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            key,
            kind,
            w,
            h,
            radius,
            motion,
            contain,
        } = self;
        let result = if key == "custom" {
            Some(None)
        } else {
            window
                .use_asset::<art::Art>(&(key, kind), cx)
                .map(Result::ok)
        };
        match result {
            Some(Some(frame)) => rounded(art::framed(img(frame), w, h, 0.), radius)
                .object_fit(if contain {
                    ObjectFit::Contain
                } else {
                    ObjectFit::Cover
                })
                .into_any_element(),
            None => skeleton(w, h, radius, motion).into_any_element(),
            Some(None) => {
                let mut blank = rounded(rect(0., 0., w, h), radius)
                    .bg(rgb(0x202124))
                    .child(glyph(
                        (w - 19.) * 0.5,
                        h * 0.5 - if w > 246. { 14. } else { 0. },
                        "info",
                        19.,
                        MUTED,
                    ));
                if w > 246. && h >= 100. {
                    blank = blank.child(
                        label(
                            8.,
                            h * 0.5 + 17.,
                            w - 16.,
                            "Изображение недоступно",
                            14.,
                            MED,
                            MUTED,
                        )
                        .text_align(TextAlign::Center),
                    );
                }
                blank.into_any_element()
            }
        }
    }
}

pub(super) fn asset_tile(
    key: &'static str,
    kind: art::Kind,
    w: f32,
    h: f32,
    radius: impl Into<Corners<Pixels>>,
    motion: bool,
    contain: bool,
) -> Div {
    let radius = radius.into();
    rounded(rect(0., 0., w, h), radius)
        .overflow_hidden()
        .child(Tile {
            key,
            kind,
            w,
            h,
            radius,
            motion,
            contain,
        })
}

pub(super) fn media_tile(url: &str, w: f32, h: f32, radius: f32, motion: bool) -> Div {
    asset_tile(picture_key(url), Hero, w, h, radius, motion, true)
}

impl Launcher {
    pub(super) fn pending_summary(&self, w: f32, stacked: bool) -> (Div, f32) {
        let mut d = rect(0., 0., w, 0.);
        let mut y = 0.;
        if !stacked {
            let hh = (w * 215. / 460.).round();
            d = d.child(skeleton(w, hh, CORNER, self.motion));
            y = hh + 18.;
        }
        for f in [0.96, 0.86, 0.93, 0.65] {
            d = d.child(skeleton(w * f, 14., 6., self.motion).top(px(y)));
            y += 23.;
        }
        y += 8.;
        for j in 0..3 {
            d = d.child(
                skeleton(w * 0.24, 28., 14., self.motion)
                    .left(px((w * 0.24 + 8.) * j as f32))
                    .top(px(y)),
            );
        }
        y += 48.;
        d = d.child(skeleton(w, 80., CORNER, self.motion).top(px(y)));
        (d.h(px(y + 80.)), y + 80.)
    }
}
