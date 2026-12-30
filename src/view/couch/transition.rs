//! One moving foreground track over one continuous game backdrop.
use super::*;
use crate::couch::StoreOrigin;
use crate::view::motion::{mix, smooth};

// Keep the projection a pure function of the model's eased depth. Reversals
// and gamepad repeats can start anywhere between two neighbouring sections.
fn section(depth: f32, page: usize, h: f32) -> Option<(f32, f32)> {
    let delta = page as f32 - depth;
    (delta.abs() < 1.).then(|| (h * delta, 1. - smooth((delta.abs() - 0.26) / 0.74)))
}

fn parallax(w: f32, h: f32, depth: f32) -> [f32; 4] {
    let zoom = 0.026 * depth;
    [
        -w * zoom * 0.54,
        -h * zoom * 0.76,
        w * (1. + zoom),
        h * (1. + zoom),
    ]
}

pub(super) fn expand(l: Layout, start: [f32; 5], t: f32) -> [f32; 5] {
    let [x, y, w, h, r] = start;
    let p = smooth(t);
    [
        x * (1. - p),
        y * (1. - p),
        mix(w, l.w, p),
        mix(h, l.h, p),
        r * (1. - p),
    ]
}

impl Launcher {
    pub(crate) fn couch_product_origin(
        &self,
        card: &ProductCard,
        width: f32,
        height: f32,
    ) -> Option<StoreOrigin> {
        let state = &self.rt.couch;
        // A sale filter can drop a valid product while its page stays open.
        // Never shrink the old cover into the new occupant of the same slot.
        if !card.matches_store_focus(state) {
            return None;
        }
        if let Some(origin) = card.opening_origin {
            return Some(origin);
        }
        let l = Layout::new(width, height, state.tab);
        if let Some(list) = &state.wishes {
            let s = l.scale.min(l.w / 1290.).min(l.h / 764.);
            return Some(StoreOrigin {
                frame: [
                    l.pad,
                    (l.h - 542. * s) * 0.5 + 8. * s * (1. - list.progress),
                    (l.w - 2. * l.pad) * 0.435,
                    270. * s,
                    18. * s,
                ],
                kind: Small,
            });
        }
        if let Some(frame) = self.couch_store_origin(l) {
            return Some(frame);
        }
        // Search and filtered results use the regular poster grid.
        let n = state.index();
        let [w, h] = l.card;
        let focus = if state.previous == n {
            1.
        } else {
            state.progress
        };
        let grow = 3. * l.scale * focus;
        let dy = grow * h / w;
        Some(StoreOrigin {
            frame: [
                l.pad + (n % l.cols) as f32 * (w + l.gap) - grow,
                l.grid_top(state.header_collapse)
                    + ((n / l.cols) as f32 - state.scroll_row) * l.pitch()
                    - dy,
                w + 2. * grow,
                h + 2. * dy,
                11. * l.scale,
            ],
            kind: Cover,
        })
    }

    fn store_wall(
        &self,
        l: Layout,
        card: &ProductCard,
        depth: f32,
        origin: Option<StoreOrigin>,
        cx: &Cx,
    ) -> Div {
        let t = if origin.is_some() {
            (depth - 1.).clamp(0., 1.)
        } else {
            1.
        };
        let [x, y, w, h, r] = origin.map_or([0., 0., l.w, l.h, 0.], |o| expand(l, o.frame, t));
        let mut frame = rect(x, y, w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(rgb(NIGHT));
        let key = card.background;
        if has_wide_art(key) {
            let [left, top, width, height] = parallax(w, h, (depth - 2.).max(0.));
            frame = frame.child(
                picture(key, Soft, width, height, r)
                    .absolute()
                    .left(px(left))
                    .top(px(top)),
            );
        }
        // Use the very same banner or poster renderer, including the
        // contained landscape capsule when no portrait file is available.
        let blur = smooth((t - 0.14) / 0.76);
        if let Some(origin) = origin.filter(|_| blur < 1.) {
            if let Some(listing) = card.store_listing() {
                let tile = match origin.kind {
                    Hero | art::Kind::Feature => {
                        self.tv_banner(listing, w, h, r, l.scale, origin.kind == Hero, cx)
                    }
                    Small => self.deal_thumbnail(listing, w, h, r),
                    _ => self.tv_poster(listing, w, h, r, l.scale),
                };
                frame = frame.child(tile.opacity(1. - blur));
            } else if let Some(list) = &self.rt.couch.wishes {
                if let Some(source) = list
                    .focused()
                    .and_then(|v| v.art)
                    .filter(|k| *k != "custom")
                {
                    frame = frame.child(
                        picture(source, Small, w, h, r)
                            .absolute()
                            .left_0()
                            .top_0()
                            .opacity(1. - blur),
                    );
                }
            } else {
                frame = frame.child(poster(&self.games[card.index], w, h, r).opacity(1. - blur));
            }
        }
        let shade = smooth(t);
        frame
            .child(
                rect(0., 0., w, h)
                    .rounded(px(r))
                    .bg(rgb(NIGHT))
                    .opacity(0.57 * shade),
            )
            .child(
                fade(w, h, 90., 0x101217dd, 0x10121708, 0.95)
                    .rounded(px(r))
                    .opacity(shade),
            )
            .child(
                fade(w, h, 0., 0x101217ff, 0x10121700, 0.54)
                    .rounded(px(r))
                    .opacity(shade),
            )
    }

    pub(super) fn couch_product_view(&self, l: Layout, card: &ProductCard, cx: &mut Cx) -> Div {
        let depth = card.reveal.clamp(if card.home { 0. } else { 1. }, 4.);
        let (w, h) = (l.w, l.h);
        let mut view = rect(0., 0., w, h).bg(rgb(NIGHT)).overflow_hidden();
        if !card.home && depth < 2. {
            let t = depth - 1.;
            let origin = self.couch_product_origin(card, w, h);
            let store = if let Some(list) = &self.rt.couch.wishes {
                self.couch_wishes_view(l, list, cx)
            } else {
                self.couch_shelf(l, cx)
            };
            let appear = if origin.is_some() {
                smooth((t - 0.45) / 0.55)
            } else {
                smooth(t)
            };
            view = view.child(store.id("tv-store-behind").opacity(1. - smooth(t)));
            if t > 0. {
                let opacity = if origin.is_some() {
                    smooth(t / 0.17)
                } else {
                    smooth(t)
                };
                view = view.child(self.store_wall(l, card, depth, origin, cx).opacity(opacity));
            }
            if appear > 0. {
                view = view.child(
                    self.couch_summary(l, card, cx)
                        .id(("tv-depth", 2usize))
                        .top(px(if origin.is_some() {
                            45. * l.scale * (1. - appear)
                        } else {
                            0.
                        }))
                        .opacity(appear),
                );
            }
            return view.child(rect(0., 0., w, h).occlude());
        }
        if card.home {
            let [x, y, width, height] = parallax(w, h, depth);
            let wall = self.couch_shelf_background(Layout {
                w: width,
                h: height,
                ..l
            });
            view = view
                .child(wall.left(px(x)).top(px(y)))
                .child(fade(w, h, 0., 0x101217ff, 0x10121700, 0.89).opacity(smooth(depth)))
                .child(
                    rect(0., 0., w, h)
                        .bg(rgb(NIGHT))
                        .opacity(0.15 * smooth(depth) + 0.46 * smooth(depth - 1.)),
                );
        } else {
            view = view.child(self.store_wall(l, card, depth, None, cx));
        }
        for page in depth.floor() as usize..=depth.ceil() as usize {
            let Some((top, alpha)) = section(depth, page, h) else {
                continue;
            };
            let layer = match page {
                0 => self.couch_shelf_content(l, cx),
                1 => self.couch_personal(l, card, cx),
                2 => self.couch_summary(l, card, cx),
                3 => self.couch_editions_view(l, card, cx),
                _ => self.couch_reviews_view(l, card, cx),
            };
            view = view.child(layer.id(("tv-depth", page)).top(px(top)).opacity(alpha));
        }
        view.when(depth.fract() != 0., |v| {
            v.child(rect(0., 0., w, h).occlude())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn vertical_track_shares_one_edge_and_never_exposes_the_wall_bounds() {
        for (w, h) in [(920., 600.), (1280., 720.), (1920., 1080.), (3440., 1440.)] {
            for step in 0..=160 {
                let depth = step as f32 / 40.;
                let [x, y, width, height] = parallax(w, h, depth);
                assert!(x <= 0. && y <= 0. && x + width >= w && y + height >= h);
                let mut pages = (0..5).filter_map(|p| section(depth, p, h));
                let (top, alpha) = pages.next().unwrap();
                if depth.fract() == 0. {
                    assert_eq!((top, alpha), (0., 1.));
                } else {
                    let (next, incoming) = pages.next().unwrap();
                    assert!((next - top - h).abs() < 0.001 && alpha + incoming >= 0.99);
                }
                assert!(pages.next().is_none());
            }
        }
    }

    #[::core::prelude::v1::test]
    fn store_open_and_return_share_the_selected_cover_and_full_screen_bounds() {
        let l = Layout::new(1920., 1080., Tab::Store);
        for start in [[122., 127., 218., 327., 15.], [780., 431., 530., 298., 18.]] {
            assert_eq!(expand(l, start, 0.), start);
            assert_eq!(expand(l, start, 1.), [0., 0., l.w, l.h, 0.]);
            let mut last = start;
            for n in 1..=30 {
                let frame = expand(l, start, n as f32 / 30.);
                assert!(frame[0] <= last[0] && frame[1] <= last[1]);
                assert!(frame[2] >= last[2] && frame[3] >= last[3] && frame[4] <= last[4]);
                last = frame;
            }
        }
    }
}
