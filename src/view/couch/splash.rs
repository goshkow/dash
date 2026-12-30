//! Expand the selected poster, then leave just the banner and its own wordmark.
use super::*;
use crate::view::motion::{mix, smooth};

const EXPAND: f32 = 0.52;
const SETTLED: f32 = 0.84;

fn framing(l: Layout, origin: Option<[f32; 5]>, elapsed: f32) -> [f32; 5] {
    let t = (elapsed / EXPAND).clamp(0., 1.);
    // Product pages and invitations may have no visible poster to grow from.
    let start = origin.unwrap_or([0.03 * l.w, 0.03 * l.h, 0.94 * l.w, 0.94 * l.h, 0.]);
    transition::expand(l, start, 1. - (1. - t).powf(1.55))
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn couch_splash_grows_monotonically_and_covers_the_viewport() {
    for (w, h) in [(920., 560.), (1280., 720.), (1920., 1080.), (3440., 1440.)] {
        let l = Layout::new(w, h, Tab::Library);
        for origin in [Some([400., 170., 125., 187., 11.]), None] {
            let mut last = framing(l, origin, 0.);
            if let Some(frame) = origin {
                assert_eq!(last, frame);
            }
            for n in 1..=60 {
                let f = framing(l, origin, n as f32 * EXPAND / 60.);
                assert!(f[0] <= last[0] && f[1] <= last[1]);
                assert!(f[2] >= last[2] && f[3] >= last[3] && f[4] <= last[4]);
                last = f;
            }
            assert_eq!(framing(l, origin, SETTLED), [0., 0., w, h, 0.]);
        }
    }
}

impl Launcher {
    pub(crate) fn prepare_couch_splash(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.sync_couch_splash() {
            return false;
        }
        let s = self.rt.couch.splash.as_ref().unwrap();
        let art = library_backdrop(&self.games[s.index]);
        if let Some(keys) = art {
            for key in [keys.hero, keys.logo].into_iter().flatten() {
                self.remember_art(key, w, cx);
            }
        }
        let animate = self.motion && w.is_window_active() && !cfg!(feature = "previews");
        let s = self.rt.couch.splash.as_mut().unwrap();
        s.elapsed = s.elapsed.max(if animate {
            s.started.elapsed().as_secs_f32()
        } else {
            SETTLED
        });
        #[cfg(feature = "previews")]
        if self.snapshot.as_deref() == Some("couch-splash-open") {
            s.elapsed = 0.19;
        }
        // Never hold the opening on a network fetch. Blend in late decodes
        // without moving the poster or showing the previous selection's logo.
        let mut moving = s.elapsed < SETTLED;
        for (key, kind, since) in [
            (art.and_then(|a| a.hero), Hero, &mut s.banner_at),
            (
                art.and_then(|a| a.logo).filter(|k| art::has_logo(k)),
                Logo,
                &mut s.logo_at,
            ),
        ] {
            if let Some(key) = key {
                if matches!(w.use_asset::<art::Art>(&(key, kind), cx), Some(Ok(_))) {
                    let start = since.get_or_insert(if !animate || s.elapsed < 0.06 {
                        0.
                    } else {
                        s.elapsed
                    });
                    moving |= s.elapsed - *start < 0.22;
                }
            }
        }
        if animate && moving {
            w.request_animation_frame();
        }
        // The opening frames still need the grid behind the banner.
        s.elapsed >= EXPAND
    }

    pub(super) fn couch_splash_view(&self, l: Layout, cx: &mut Cx) -> Div {
        let s = self.rt.couch.splash.as_ref().unwrap();
        let game = &self.games[s.index];
        let t = s.elapsed;
        let mut view = rect(0., 0., l.w, l.h).overflow_hidden().bg(rgb(NIGHT));
        if t < EXPAND {
            view = view.child(self.couch_surface(l.w, l.h, cx)).child(
                rect(0., 0., l.w, l.h)
                    .bg(rgb(NIGHT))
                    .opacity(smooth(t / EXPAND)),
            );
        }
        let [x, y, w, h, r] = framing(l, s.origin, t);
        let art = library_backdrop(game);
        let mut frame = rect(x, y, w, h)
            .rounded(px(r))
            .overflow_hidden()
            .child(local_background(game, w, h, r));
        // Dissolve the banner over a stable, opaque poster. Fading both
        // images in opposite directions exposes a dark flash midway.
        let hero = art.and_then(|a| a.hero).zip(s.banner_at);
        let banner = hero.map_or(0., |(_, at)| smooth((t - at) / 0.22));
        if s.origin.is_some() && banner < 1. && t < EXPAND {
            frame = frame.child(
                library_poster(game, w, h, r)
                    .absolute()
                    .left_0()
                    .top_0()
                    .opacity(1. - smooth((t - 0.25) / (EXPAND - 0.25))),
            );
        }
        if let Some((key, _)) = hero {
            frame = frame.child(
                picture(key, Hero, w, h, r)
                    .absolute()
                    .left_0()
                    .top_0()
                    .opacity(banner),
            );
        }
        let mark = art.and_then(|a| a.logo).zip(s.logo_at);
        // A late logo replaces the fallback in two stages. The title and
        // wordmark never sit on top of each other, including on slow links.
        let blend = mark.map_or(0., |(_, at)| smooth((t - at) / 0.22));
        let dark = if mark.is_some_and(|(key, _)| art::dark_logo(key)) {
            blend
        } else {
            0.
        };
        let shade = smooth(t / 0.26);
        frame = frame
            .child(
                rect(0., 0., w, h)
                    .rounded(px(r))
                    .bg(rgba(0x070b156e))
                    .opacity(shade * (1. - dark)),
            )
            .when(dark > 0., |d| {
                d.child(
                    rect(0., 0., w, h)
                        .rounded(px(r))
                        .bg(rgba(0xf0f3f66e))
                        .opacity(shade * dark),
                )
            })
            .child(
                fade(w, h, 0., 0x040810bc, 0x04081000, 0.36)
                    .rounded(px(r))
                    .opacity(shade),
            );
        let reveal = smooth((t - 0.26) / 0.4);
        let scale = mix(0.90, 1., reveal);
        let mw = w.min(h * 1.95) * 0.45 * scale;
        let mh = h.min(w * 0.8) * 0.29 * scale;
        let mut center = rect((w - mw) * 0.5, (h - mh) * 0.5, mw, mh)
            .flex()
            .items_center()
            .justify_center();
        if let Some((key, _)) = mark.filter(|_| blend >= 0.5) {
            // Logo uses ObjectFit::Contain. The full box stays centred even
            // for a vertical mark, an ultrawide viewport or custom artwork.
            center = center.child(picture(key, Logo, mw, mh, 0.).opacity(2. * blend - 1.));
        } else {
            let size = (mw / (game.title.chars().count().max(1) as f32 * 0.58))
                .clamp(mh * 0.13, mh * 0.32);
            center = center.child(
                font(game.title.clone(), size, BOLD, WHITE)
                    .w_full()
                    .text_align(TextAlign::Center)
                    .whitespace_normal()
                    .line_clamp(3)
                    .opacity(1. - 2. * blend),
            );
        }
        frame = frame.child(center.opacity(reveal));
        if s.origin.is_none() {
            frame = frame.opacity(smooth(t / 0.28));
        }
        let status = self
            .rt
            .steam_launch_status(&s.uid)
            .unwrap_or("Запускаем игру…");
        let scale = l.scale;
        let uid = s.uid.clone();
        let footer = rect(l.pad, l.h - 84. * scale, l.w - 2. * l.pad, 40. * scale)
            .flex()
            .justify_between()
            .items_center()
            .child(font(status, 17. * scale, MED, WHITE))
            .child(
                hint_node(Pad::B, "Скрыть", self.couch_hints(), scale, false)
                    .id("tv-splash-hide")
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.8))
                    .on_click(cx.listener(move |a, _, _, cx| {
                        if a.couch_splash_uid() == Some(uid.as_str()) {
                            a.couch_input(Pad::B, cx);
                        }
                    })),
            );
        view.child(frame)
            .child(rect(0., 0., l.w, l.h).occlude())
            .child(footer.opacity(smooth((t - 0.57) / (SETTLED - 0.57))))
    }
}
