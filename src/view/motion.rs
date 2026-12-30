use super::*;
use art::Art;
use image::{Frame, RgbaImage};
use std::sync::Arc;

pub(super) fn mix(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}
pub(super) fn smooth(v: f32) -> f32 {
    let p = v.clamp(0., 1.);
    p * p * (3. - 2. * p)
}
pub(crate) fn banner_height(w: f32, h: f32) -> f32 {
    (w * 0.335).clamp(330., (h * 0.49).clamp(350., 576.))
}

// Angular frequency controls the initial response, independently of the rest threshold.
// The closing motion has less distance to travel before the shelf is usable.
const OPEN_RATE: f32 = 18.5;
const CLOSE_RATE: f32 = 21.;
const DETAILS_READY: f32 = 0.82;
const LIBRARY_READY: f32 = 0.12;
const PORTRAIT_HANDOFF: f32 = 0.52;

// Ordinary navigation has no shared artwork. Move the live page a short
// distance and shade the composed result, keeping its images and text opaque.
// Back reveals the previous page from the other side.
fn route_pose(progress: f32, backward: bool) -> (f32, f32) {
    let remaining = 1. - progress.clamp(0., 1.);
    let distance = if backward { -12. } else { 14. };
    (distance * remaining, 0.32 * remaining * remaining)
}

// Exact solution of x'' + 2ωx' + ω²(x - target) = 0. Both position and
// velocity are continuous if an input reverses the direction between frames.
fn spring(start: f32, velocity: f32, target: f32, rate: f32, elapsed: f32) -> (f32, f32) {
    if elapsed == 0. {
        return (start, velocity);
    }
    let displacement = start - target;
    let c = velocity + rate * displacement;
    let decay = (-rate * elapsed).exp();
    (
        target + (displacement + c * elapsed) * decay,
        (velocity - rate * c * elapsed) * decay,
    )
}

fn sample_flight(
    start: f32,
    velocity: f32,
    closing: bool,
    elapsed: f32,
    pixels: f32,
) -> (f32, f32) {
    let (end, rate) = if closing {
        (0., CLOSE_RATE)
    } else {
        (1., OPEN_RATE)
    };
    let (pos, speed) = spring(start, velocity, end, rate, elapsed);
    // Keep painting the deceleration until even the far edge moves by less than
    // a third of a physical pixel. A fixed time cut would be visible at high DPI.
    if (end - pos).abs() * pixels <= 0.30 && speed.abs() * pixels <= 10. {
        (end, 0.)
    } else {
        (pos.clamp(0., 1.), speed)
    }
}

fn controls_ready(closing: bool, position: f32) -> bool {
    if closing {
        position <= LIBRARY_READY
    } else {
        position >= DETAILS_READY
    }
}

// Friends keeps the live session background (library Small) under the reveal.
// Carry its own logo even if the destination is a store gallery.
fn flight_logo_source(from: P, destination: ArtSource) -> ArtSource {
    if from == P::Friends {
        ArtSource::Library
    } else {
        destination
    }
}

pub(super) fn art_origin(
    [x, y]: [f32; 2],
    [dx, dy, w, h]: [f32; 4],
    [left, top]: [f32; 2],
) -> [f32; 4] {
    [x + dx - left, y + dy - top, w, h]
}

fn scene_size(width: f32, height: f32, full: f32, banner_h: f32) -> (f32, f32) {
    // Both tall posters and very wide store capsules reveal a crop of the
    // final banner. Change the crop, never the aspect ratio of the artwork.
    let ratio = full / banner_h;
    if height * ratio >= width {
        (height * ratio, height)
    } else {
        (width, width / ratio)
    }
}

// Interpolate the clipping rectangle, keeping the portrait at its middle.
// Only the landscape layer expands sideways. The portrait travels at its own
// aspect ratio all the way to its slot, including the final few pixels.
struct Surface {
    bounds: [f32; 4],
    portrait: [f32; 4],
    banner_alpha: f32,
}

fn surface([x, y, w, h]: [f32; 4], full: f32, hh: f32, scroll: f32, p: f32) -> Surface {
    let width = mix(w, full, p);
    let height = mix(h, hh, p);
    let left = x * (1. - p);
    let top = mix(y, -scroll.min(hh), p);
    let portrait_w = w * (height / h);
    Surface {
        bounds: [left, top, width, height],
        portrait: [left + 0.5 * (width - portrait_w), top, portrait_w, height],
        banner_alpha: smooth(p / PORTRAIT_HANDOFF),
    }
}

#[cfg(test)]
mod tests {
    use super::{controls_ready, sample_flight};

    #[test]
    fn ordinary_navigation_stays_visible_and_rests_in_both_directions() {
        for backward in [false, true] {
            for hz in [30., 60., 120., 144., 240.] {
                let (mut progress, mut velocity) = (0., 0.);
                let (mut x, mut shade) = super::route_pose(progress, backward);
                assert_eq!(x < 0., backward);
                assert!(x.abs() <= 14. && shade < 0.35);
                for _ in 0..(hz * 0.4) as u32 {
                    super::approach(&mut progress, &mut velocity, 1., 30., 1. / hz);
                    let next = super::route_pose(progress, backward);
                    assert!(next.0.abs() <= x.abs() && next.1 <= shade);
                    (x, shade) = next;
                }
                assert_eq!((x, shade, velocity), (0., 0., 0.));
            }
        }
    }

    #[gpui::test]
    fn ordinary_navigation_animates_back_and_respects_reduced_motion(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{Instant, Launcher, P};

        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.motion = true;
            app.studio.freeze = Some(0.35);
            app
        });
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            assert_eq!(a.studio.progress, 1.);
            a.goto(P::Games);
            cx.notify();
        });
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            assert!(!a.studio.backward && a.studio.flight.is_none());
            assert_eq!(a.studio.progress, 0.35);
            a.go_back();
            a.studio.freeze = Some(0.65);
            cx.notify();
        });
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            assert!(a.page == P::Home && a.studio.backward);
            assert_eq!(a.studio.progress, 0.65);
            a.motion = false;
            cx.notify();
        });
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            assert_eq!(a.studio.progress, 1.);
            a.goto(P::Games);
            cx.notify();
        });
        ui.run_until_parked();
        app.read_with(ui, |a, _| assert_eq!(a.studio.progress, 1.));
    }

    #[test]
    fn carousel_reverses_in_place_and_settles_at_different_refresh_rates() {
        for hz in [30., 60., 120., 144., 240.] {
            for step in [1., 2., 3., 4.] {
                let mut m = crate::studio::PageMotion::default();
                m.shift(step, true);
                super::approach(&mut m.offset, &mut m.velocity, 0., 32., 1. / hz);
                let before = (step + m.offset, m.velocity);
                assert!(before.0 > 0. && before.0 < step);
                m.shift(-step, true);
                assert_eq!((m.offset, m.velocity), before);
                for _ in 0..(hz as usize / 2) {
                    super::approach(&mut m.offset, &mut m.velocity, 0., 32., 1. / hz);
                    assert!((0. ..=step).contains(&m.offset));
                }
                assert_eq!((m.offset, m.velocity), (0., 0.));
                m.shift(step, false);
                assert_eq!((m.offset, m.velocity), (0., 0.));
            }
        }
    }
    #[test]
    fn motion_is_fast_then_brakes_all_the_way_to_subpixel_rest() {
        for hz in [30., 60., 120., 144., 240.] {
            for pixels in [1280., 1920., 3840.] {
                for (closing, start, input_by, fast_by) in
                    [(false, 0., 0.175, 0.216), (true, 1., 0.18, 0.19)]
                {
                    let sample = |t| sample_flight(start, 0., closing, t, pixels);
                    assert_eq!(sample(0.), (start, 0.));
                    assert!(controls_ready(closing, sample(input_by).0));
                    assert!(((sample(fast_by).0 - start).abs() - 0.91).abs() < 0.01);
                    // The last 9% must have real, visible travel beyond the old cut.
                    let mut prev = start;
                    let mut prev_step = pixels;
                    let mut braking_frames = 0;
                    let mut settled = false;
                    for i in 1..=195 {
                        let time = i as f32 / hz;
                        let (p, v) = sample(time);
                        let step = (p - prev).abs() * pixels;
                        if p == 1. - start {
                            let (raw, _) = super::spring(
                                start,
                                0.,
                                p,
                                if closing {
                                    super::CLOSE_RATE
                                } else {
                                    super::OPEN_RATE
                                },
                                time,
                            );
                            assert!((raw - p).abs() * pixels < 0.301);
                            assert_eq!(v, 0.);
                            settled = true;
                            break;
                        }
                        assert!(if closing {
                            p < prev && v < 0.
                        } else {
                            p > prev && v > 0.
                        });
                        if time > fast_by {
                            assert!(step < prev_step + 0.001);
                            if step > 0.3 {
                                braking_frames += 1;
                            }
                        }
                        prev_step = step;
                        prev = p;
                    }
                    assert!(settled && braking_frames >= 4);
                }
            }
        }
    }

    #[test]
    fn frame_gaps_and_reversals_preserve_the_spring_trajectory() {
        for step in 1..=80 {
            let time = step as f32 * 0.005;
            let (p, v) = sample_flight(0., 0., false, time, 1920.);
            let (first, speed) = sample_flight(p, v, true, 0., 1920.);
            assert_eq!((first, speed), (p, v));
            let (after_gap, _) = sample_flight(p, v, false, 0.048, 1920.);
            assert!((after_gap - sample_flight(0., 0., false, time + 0.048, 1920.).0).abs() < 1e-6);
            let mut falling = false;
            for frame in 1..=100 {
                let (at, velocity) = sample_flight(p, v, true, frame as f32 * 0.005, 1920.);
                assert!((0.0..1.0).contains(&at));
                if velocity <= 0. {
                    falling = true;
                }
                if falling {
                    assert!(velocity <= 0.);
                }
            }
            assert_eq!(sample_flight(p, v, true, 0.65, 1920.), (0., 0.));
        }
    }

    #[test]
    fn portrait_continues_moving_after_the_banner_fades_on_return() {
        for origin in [
            [1180., 559., 192., 288.],
            [56., 344., 44., 66.],
            [100., 33., 50., 75.],
        ] {
            let at = |t| {
                let p = sample_flight(1., 0., true, t, 1920.).0;
                super::surface(origin, 1600., 480., 0., p)
            };
            let distance = |t| {
                let [x, y, ..] = at(t).portrait;
                (x - origin[0]).hypot(y - origin[1])
            };
            assert!(at(0.25).banner_alpha < 0.02);
            assert!(distance(0.25) > 5.);
            let mut last = distance(0.25);
            for ms in [270, 290, 310, 340, 370, 400] {
                let next = distance(ms as f32 * 0.001);
                assert!(next > 0. && next < last);
                last = next;
            }
            assert_eq!(at(0.65).portrait, origin);
            assert_eq!(at(0.65).banner_alpha, 0.);
        }
    }

    #[test]
    fn store_caption_and_price_are_outside_the_moving_poster() {
        // A 216px store poster has 79px of clickable text below the image.
        // The content column starts after the side rail or below the top nav.
        for inset in [[198. + 80., 0.], [80., 70.]] {
            let origin = super::art_origin([400., 93.], [0., 0., 216., 322.], inset);
            let [x, y, w, h] = origin;
            let source = [x + inset[0], y, w, h];
            let landing = super::surface(source, 1280., 420., 0., 0.);
            assert_eq!(landing.portrait, [400., 93. - inset[1], 216., 322.]);
            assert_eq!(landing.portrait[1] + landing.portrait[3] + inset[1], 415.);
            for step in 0..=100 {
                let p = step as f32 / 100.;
                let [_, _, cw, ch] = super::surface(source, 1280., 420., 0., p).portrait;
                assert!((cw / ch - 216. / 322.).abs() < 0.00001);
            }
        }
        assert_eq!(
            super::art_origin([150., 96.], [10., 10., 148., 80.], [80., 70.]),
            [80., 36., 148., 80.]
        );
    }

    #[gpui::test]
    fn store_row_click_opens_and_returns_to_the_inset_artwork(cx: &mut gpui::TestAppContext) {
        use crate::{Instant, Launcher, P};
        use gpui::{point, px, size};

        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = crate::runtime::Runtime::preview();
            app.rt.prefs.top_nav = true;
            app.page = P::Shop;
            app.preview_store_search();
            app.motion = true;
            app.studio.freeze = Some(0.13);
            app
        });
        ui.simulate_resize(size(px(1366.), px(768.)));
        ui.run_until_parked();
        // Click the text in the first result, well outside its thumbnail.
        let pos = point(px(600.), px(crate::view::TOP_NAV + 315.));
        ui.simulate_click(pos, Default::default());
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            let flight = a.studio.flight.expect("the store thumbnail should move");
            assert!(flight.old == P::Shop && !flight.closing);
            assert_eq!(flight.from, [10., 275., 148., 80.]);
            a.go_back();
            let back = a.studio.flight.unwrap();
            assert!(back.closing && back.from == flight.from);
            assert_eq!(back.start, 0.13);
            cx.notify();
        });
        ui.run_until_parked();
    }

    #[test]
    fn friends_session_keeps_library_art_until_the_store_handoff() {
        use super::{flight_logo_source, ArtSource, Hero, Logo, MistLogo, Small, P};
        let mut game = crate::fixtures::library().remove(0);
        game.artwork = [None, Some("session-banner"), Some("session-logo"), None];
        let store = ArtSource::Original;
        let mark = flight_logo_source(P::Friends, store);
        assert_eq!(ArtSource::cards(P::Friends).key(&game, Small), "session-banner");
        assert_eq!(mark.key(&game, Logo), "session-logo");
        assert_eq!(mark.key(&game, MistLogo), "session-logo");
        assert_eq!(store.key(&game, Hero), game.key);
        assert_eq!(flight_logo_source(P::Shop, store).key(&game, Logo), game.key);
    }

    #[test]
    fn banner_art_keeps_its_aspect_ratio_during_the_mask_reveal() {
        for (ww, hh) in [(44., 66.), (210., 315.), (338., 507.), (362., 79.)] {
            for i in 0..=50 {
                let t = sample_flight(0., 0., false, i as f32 / 100., 1920.).0;
                let width = super::mix(ww, 1400., t);
                let height = super::mix(hh, 434., t);
                let (sw, sh) = super::scene_size(width, height, 1400., 434.);
                assert!(sw >= width && sh >= height);
                assert!((sw / sh - 1400. / 434.).abs() < 0.00001);
            }
        }
    }
    #[test]
    fn hover_retains_velocity_and_returns_to_rest_at_different_refresh_rates() {
        let sample = |fps: u32| {
            let dt = 1. / fps as f32;
            let mut card = super::CoverTilt {
                tile: (1, 0, 0., 0., 200.),
                pose: [0.; 3],
                velocity: [0.; 3],
                image: None,
            };
            for _ in 0..fps / 10 {
                card.step((160., 50.), true, dt);
            }
            let level = card.pose[2];
            assert!((0.6..0.75).contains(&level));
            card.step((0., 0.), false, dt);
            assert!(card.pose[2] > 0.5 && card.pose[0] > 0.55);
            for _ in 0..fps {
                card.step((0., 0.), false, dt);
            }
            assert_eq!(card.pose[2], 0.);
            assert_eq!(card.velocity, [0.; 3]);
            level
        };
        assert!((sample(60) - sample(120)).abs() < 0.0001);
    }
    #[test]
    fn projection_keeps_outline_inside_and_light_subtle() {
        let black = gpui::RenderImage::new([image::Frame::new(image::RgbaImage::from_pixel(
            48,
            72,
            image::Rgba([0, 0, 0, 255]),
        ))]);
        let flat = super::project(&black, [0.; 3], 200., 216);
        let lit = super::project(&black, [0., 0., 1.], 200., 216);
        let px = |x: usize| (162 * 216 + x) * 4;
        let row = flat.as_bytes(0).unwrap();
        assert_eq!(row[px(7) + 3], 0);
        assert!((30..=33).contains(&row[px(8)]));
        assert_eq!(row[px(10)], 0);
        assert!((10..=12).contains(&lit.as_bytes(0).unwrap()[px(108)]));
    }
    #[test]
    fn hover_surface_adapts_to_dpi() {
        assert_eq!(super::projection_width(150., 1.), 192);
        assert!(super::projection_width(240., 1.) < super::projection_width(240., 1.5));
        assert_eq!(super::projection_width(320., 2.), 384);
    }
    #[test]
    fn image_tilts_towards_pointer() {
        let image = gpui::RenderImage::new([image::Frame::new(image::RgbaImage::from_pixel(
            48,
            72,
            image::Rgba([144, 32, 89, 255]),
        ))]);
        let height = |u: f32, x: usize| {
            let result = super::project(&image, [u, 0., 1.], 240., 384);
            result
                .as_bytes(0)
                .unwrap()
                .chunks_exact(384 * 4)
                .filter(|line| line[x * 4 + 3] > 0)
                .count()
        };
        assert!(height(1., 300) > height(1., 84));
        assert!(height(-1., 84) > height(-1., 300));
        assert_eq!(height(0., 84), height(0., 300));
    }
}

// Allow a little overscan for perspective without enlarging the hit area.
const SURFACE: f32 = 1.08;
const ZOOM: f32 = 0.02;
const LIFT: f32 = 2.5;
const SHINE: f32 = 0.045;

// Exact critically damped response: retain velocity across rapid changes of direction.
fn approach(value: &mut f32, velocity: &mut f32, target: f32, rate: f32, dt: f32) {
    (*value, *velocity) = spring(*value, *velocity, target, rate, dt);
    if (*value - target).abs() < 0.002 && velocity.abs() < 0.055 {
        *value = target;
        *velocity = 0.;
    }
}

impl CoverTilt {
    fn matches(&self, id: usize, slot: usize) -> bool {
        self.tile.0 == id && self.tile.1 == slot
    }

    fn step(&mut self, pointer: (f32, f32), active: bool, dt: f32) -> bool {
        if active {
            let (_, _, x, y, width) = self.tile;
            let position = [
                ((pointer.0 - x) / width * 2. - 1.).clamp(-1., 1.),
                ((pointer.1 - y) / (width * 1.5) * 2. - 1.).clamp(-1., 1.),
            ];
            for (i, p) in position.into_iter().enumerate() {
                if self.pose[2] == 0. {
                    self.pose[i] = p;
                } else {
                    approach(&mut self.pose[i], &mut self.velocity[i], p, 36., dt);
                }
            }
        } else {
            // Keep the reflection near the exit point while the cover settles.
            self.velocity[..2].fill(0.);
        }
        let target = if active { 1. } else { 0. };
        approach(&mut self.pose[2], &mut self.velocity[2], target, 23., dt);
        self.pose[2] != target || self.velocity.iter().any(|&v| v != 0.)
    }

    fn discard(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(texture) = self.image.take() {
            cx.drop_image(texture, Some(w));
        }
    }
}

// Bound the per-frame CPU work to the visible card at the monitor's pixel density.
fn projection_width(logical: f32, scale_factor: f32) -> u32 {
    let physical = logical * scale_factor * SURFACE;
    ((physical / 16.).ceil() as u32).clamp(12, 24) * 16
}

// Inverse perspective in cover coordinates. Both the light and the one-pixel
// inset line follow the surface, including its antialiased rounded corners.
fn project(image: &RenderImage, pose: [f32; 3], logical: f32, width: u32) -> Arc<RenderImage> {
    let [u, v, t] = pose;
    let size = image.size(0);
    let sw = size.width.0 as usize;
    let sh = size.height.0 as usize;
    let source = image.as_bytes(0).unwrap();
    if sw < 2 || sh < 2 {
        return Arc::new(RenderImage::new([Frame::new(RgbaImage::new(1, 1))]));
    }
    let height = width * 3 / 2;
    let dx = 2. / width as f32;
    let dy = 2. / height as f32;
    let mut surface = RgbaImage::new(width, height);
    // Match ObjectFit::Cover when the source art isn't exactly 2:3.
    let crop_w = (sw as f32).min(sh as f32 / 1.5);
    let crop_h = (sh as f32).min(sw as f32 * 1.5);
    let (sin_y, cos_y) = (u * t * 0.075).sin_cos();
    let (sin_x, cos_x) = (v * t * 0.055).sin_cos();
    let focal = 5.8;
    let scale = SURFACE / (1. + ZOOM * t);
    let radius = 2. * COVER_RADIUS / logical;
    let stroke = 2. / logical;
    let density = width as f32 / (2. * scale);
    let line_alpha = (COVER_LINE & 255) as f32 / 255.;
    let zx = sin_y / cos_y / focal;
    let zy = 1.5 * sin_x / (cos_y * cos_x * focal);
    for (row, data) in surface
        .as_mut()
        .chunks_exact_mut(width as usize * 4)
        .enumerate()
    {
        let y = (row as f32 + 0.5) * dy - 1.;
        for (col, pixel) in data.chunks_exact_mut(4).enumerate() {
            let x = (col as f32 + 0.5) * dx - 1.;
            let q = scale / (1. + x * zx + y * zy);
            let b = y * q / cos_x;
            let a = (x * q + 1.5 * b * sin_x * sin_y) / cos_y;
            let ex = 1. - a.abs();
            let ey = (1. - b.abs()) * 1.5;
            let distance = if ex < radius && ey < radius {
                radius - ((radius - ex).powi(2) + (radius - ey).powi(2)).sqrt()
            } else {
                ex.min(ey)
            };
            let coverage = (distance * density + 0.5).clamp(0., 1.);
            if coverage == 0. {
                continue;
            }
            let inside = ((distance - stroke) * density + 0.5).clamp(0., 1.);
            let outline = line_alpha * (1. - inside / coverage);
            let tx = ((sw as f32 - 1. + a * crop_w) * 0.5).clamp(0., (sw - 1) as f32);
            let ty = ((sh as f32 - 1. + b * crop_h) * 0.5).clamp(0., (sh - 1) as f32);
            let ix = (tx as usize).min(sw - 2);
            let iy = (ty as usize).min(sh - 2);
            let at = (iy * sw + ix) * 4;
            let rx = tx - ix as f32;
            let ry = ty - iy as f32;
            let radius_sq = (a - u).powi(2) + ((b - v) * 1.5).powi(2);
            let shine = (1. - radius_sq * 0.62).max(0.).powi(3) * t * SHINE;
            let gloss = 1. - 0.012 * t * radius_sq.min(1.);
            let tint = shine + outline * (1. - shine);
            for k in 0..3 {
                let base = at + k;
                let top = mix(source[base] as f32, source[base + 4] as f32, rx);
                let bot = mix(
                    source[base + sw * 4] as f32,
                    source[base + sw * 4 + 4] as f32,
                    rx,
                );
                pixel[k] = (mix(mix(top, bot, ry) * gloss, 255., tint) + 0.5) as u8;
            }
            pixel[3] = (255. * coverage + 0.5) as u8;
        }
    }
    Arc::new(RenderImage::new([Frame::new(surface)]))
}

impl Launcher {
    pub fn advance_scroll(&mut self, dt: f32, w: &mut Window) {
        let flight = self.studio.flight.or(self.studio.article_turn);
        let v = &mut self.studio.scroll_velocity;
        if !self.motion {
            self.scroll = self.target;
            *v = 0.;
        } else if flight.is_none_or(|f| controls_ready(f.closing, self.studio.progress))
            && (self.target != self.scroll || *v != 0.)
        {
            let frame = if *v == 0. { dt.min(1. / 60.) } else { dt };
            approach(&mut self.scroll, v, self.target, 29., frame);
            if self.scroll < 0. || self.scroll > self.limit {
                self.scroll = self.scroll.clamp(0., self.limit);
                *v = 0.;
            }
            if (self.scroll - self.target).abs() < 0.2 && v.abs() < 8. {
                self.scroll = self.target;
                *v = 0.;
            } else {
                w.request_animation_frame();
            }
        }
    }

    pub fn popup_opacity(&self) -> f32 {
        smooth(self.studio.popup_enter)
    }

    pub(crate) fn clear_cover_tilts(&mut self, w: &mut Window, cx: &mut Cx) {
        self.studio.hover = None;
        for mut card in self.studio.tilts.drain(..) {
            card.discard(w, cx);
        }
    }

    pub fn advance(&mut self, frame: f32, w: &mut Window, cx: &mut Cx) {
        let dt = frame.min(0.026);
        let store_product = matches!(self.page,P::Game(i) if self.on_store_product(i));
        let s = &mut self.studio;
        let changed = s.shown_page != Some(self.page);
        if changed {
            if s.flight.is_none() && s.article_turn.is_none() {
                let enter = self.motion && s.shown_page.is_some() && !self.rt.loading;
                // Neighbouring top-level pages follow their visible order.
                // Nested pages follow the history direction supplied by Back.
                let slot = |page| NAVIGATION.iter().position(|&(p, _)| p == page);
                if let (Some(from), Some(to)) = (s.shown_page.and_then(slot), slot(self.page)) {
                    s.backward = to < from;
                }
                s.progress = if enter { 0. } else { 1. };
                s.flight_velocity = 0.;
            }
            s.store_hover = None;
            s.store_reveal.clear();
            s.shown_page = Some(self.page);
        }
        if s.shown_popup != self.popup && self.popup != D::None {
            s.popup_enter = 0.;
            s.shown_popup = self.popup;
        }
        let tick = |t: &mut f32, seconds: f32| {
            *t = if self.motion {
                (*t + dt / seconds).min(1.)
            } else {
                1.
            };
            *t < 1.
        };
        let mut animating = false;
        if self.page == P::Games && self.rt.prefs.top_nav && !self.rt.prefs.hide_browser {
            if self.motion {
                approach(
                    &mut s.browser_scroll,
                    &mut s.browser_speed,
                    s.browser_target,
                    29.,
                    dt,
                );
            } else {
                s.browser_scroll = s.browser_target;
                s.browser_speed = 0.;
            }
            animating |= s.browser_scroll != s.browser_target;
        } else {
            s.browser_grab = None;
        }
        let active = match self.page {
            P::Home => 0,
            P::Game(_) if store_product => 2,
            P::Article if self.rt.article.from_store => 2,
            P::Community(_) | P::Contribution(_) => {
                if self.rt.community.from_shop {
                    2
                } else {
                    1
                }
            }
            P::Games
            | P::Game(_)
            | P::Downloads
            | P::Article
            | P::Awards(_)
            | P::Cloud(_)
            | P::Captures(_) => 1,
            P::Shop | P::Reviews(_) | P::Extras(_) | P::Wishlist | P::Sale(_) => 2,
            P::Friends | P::EpicFriend(_) => 3,
            P::Showcase | P::SteamProfile | P::EpicProfile | P::Inventory => 4,
            _ => 5,
        };
        let flat = s.flat || !self.query.is_empty() || s.only_favorites;
        for (i, v) in s
            .nav
            .iter_mut()
            .chain(std::iter::once(&mut s.flat_mix))
            .enumerate()
        {
            let goal = if i == 5 { flat } else { i == active };
            let target = if goal { 1. } else { 0. };
            if !self.motion || (i == 5 && self.page != P::Games) {
                *v = target
            } else {
                *v += (target - *v).clamp(-dt * 6.5, dt * 6.5);
            }
            animating |= *v != target;
        }
        if self.motion && s.rim.abs() > 0.001 {
            s.rim *= (-dt * 23.).exp();
            animating = true;
        } else {
            s.rim = 0.;
        }
        let prefs = &self.rt.prefs;
        let targets = [
            !prefs.hide_browser,
            !prefs.hide_library_news,
            self.motion,
            self.tint,
            !prefs.disable_discovery,
            !prefs.disable_update_scan,
            !prefs.pause_while_playing,
            prefs.startup_couch,
            !prefs.disable_overlay,
            prefs.schedule.enabled,
            prefs.overlay_messages,
            !prefs.disable_chat_cache,
            !prefs.disable_chat_preload,
            !prefs.hide_typing,
            prefs.network_bits,
            !prefs.hide_incoming_calls,
            !prefs.disable_chat_alerts,
            !prefs.disable_chat_alerts && prefs.chat_alert_preview,
            prefs.epic_chat_autoload(),
            !prefs.disable_steam_autoclose,
            !prefs.disable_steam_freeze,
            !prefs.disable_chat_sounds,
        ];
        for (v, on) in s.switches.iter_mut().zip(targets) {
            let target = if on { 1. } else { 0. };
            if !self.motion || self.page != P::Settings {
                *v = target
            } else {
                *v += (target - *v).clamp(-dt * 6.5, dt * 6.5);
                animating |= *v != target;
            }
        }
        let notes = if s.requirement_notes { 1. } else { 0. };
        if s.requirement_reveal != notes {
            let delta = notes - s.requirement_reveal;
            s.requirement_reveal = if self.motion {
                s.requirement_reveal + delta.clamp(-dt / 0.18, dt / 0.24)
            } else {
                notes
            };
            animating |= s.requirement_reveal != notes;
        }
        animating |= tick(&mut s.tab_enter, 0.17);
        animating |= tick(&mut s.media_fade, 0.2);
        animating |= tick(&mut s.filter_enter, 0.16);
        for (track, active) in [
            (&mut s.news_motion, matches!(self.page, P::Games | P::Home)),
            (&mut s.chart_motion, self.page == P::Shop),
            (&mut s.deals_motion, self.page == P::Shop),
            (&mut s.home_motion, self.page == P::Home),
        ] {
            if !self.motion || !active {
                *track = Default::default();
            } else if track.offset != 0. || track.velocity != 0. {
                let tick = if track.velocity == 0. {
                    dt.min(1. / 120.)
                } else {
                    dt
                };
                approach(&mut track.offset, &mut track.velocity, 0., 32., tick);
                animating |= track.offset != 0. || track.velocity != 0.;
            }
        }
        let hover = s.store_hover;
        s.store_reveal.retain(|&key, v| {
            let goal = if hover == Some(key) { 1.0 } else { 0.0 };
            *v = if self.motion {
                *v + (goal - *v).clamp(-dt / 0.125, dt / 0.170)
            } else {
                goal
            };
            animating |= *v != goal;
            *v > 0.0 || goal > 0.0
        });
        if self.popup != D::None {
            animating |= tick(&mut s.popup_enter, 0.16);
        } else if s.shown_popup != D::None {
            s.popup_enter = if self.motion {
                (s.popup_enter - dt / 0.145).max(0.)
            } else {
                0.
            };
            if s.popup_enter == 0. {
                s.shown_popup = D::None;
            } else {
                animating = true;
            }
        }
        if let Some((_, t)) = &mut s.banner {
            if tick(t, 0.24) {
                animating = true;
            } else {
                s.banner = None;
            }
        }
        if let Some(f) = s.flight.or(s.article_turn) {
            if s.flight.is_some() && !f.closing && s.progress == 0. {
                // Start local decodes before the foreground layers first become visible.
                let game = &self.games[f.game];
                let source = ArtSource::from_store(store_product);
                let logo_source = flight_logo_source(f.old, source);
                let hero = source.key(game, Hero);
                let mark = logo_source.key(game, Logo);
                if hero != "custom" {
                    let _ = w.get_asset::<Art>(&(hero, Hero), cx);
                    if art::local_banner(hero) {
                        let _ = w.get_asset::<Art>(&(source.key(game, Soft), Soft), cx);
                        if self.tint {
                            let _ = w.get_asset::<Art>(&(source.key(game, Ambient), Ambient), cx);
                        }
                    }
                }
                if art::has_logo(mark) {
                    let _ = w.get_asset::<Art>(&(mark, Logo), cx);
                    if art::local_banner(mark) {
                        let _ = w.get_asset::<Art>(&(logo_source.key(game, MistLogo), MistLogo), cx);
                    }
                }
            }
            // Use one display timestamp for the mask, artwork, controls and logo.
            let elapsed = self
                .last_frame
                .saturating_duration_since(f.since)
                .as_secs_f32();
            (s.progress, s.flight_velocity) = if let Some(position) = s.freeze {
                (position, 0.)
            } else {
                let viewport = w.viewport_size();
                let pixels =
                    f32::from(viewport.width).max(f32::from(viewport.height)) * w.scale_factor();
                sample_flight(
                    f.start,
                    f.start_velocity,
                    f.closing,
                    elapsed,
                    pixels.max(1.),
                )
            };
            let done = if f.closing {
                s.progress <= 0.
            } else {
                s.progress >= 1.
            };
            if done || !self.motion {
                s.flight = None;
                s.article_turn = None;
                s.progress = 1.;
                s.flight_velocity = 0.;
                animating |= self.scroll != self.target;
            } else {
                animating |= s.freeze.is_none();
            }
        } else if s.progress < 1. {
            if !self.motion || self.rt.loading {
                s.progress = 1.;
                s.flight_velocity = 0.;
            } else if let Some(position) = s.freeze {
                s.progress = position.clamp(0., 1.);
            } else {
                // The first frame can follow a long idle period. Only count
                // elapsed display time once the new route has been presented.
                let elapsed = if changed { 0. } else { frame.min(0.1) };
                approach(&mut s.progress, &mut s.flight_velocity, 1., 30., elapsed);
                animating |= s.progress < 1.;
            }
        }
        if self.page == P::Games {
            for shelf in &mut s.shelves {
                let goal = if shelf.folded { 0.0 } else { 1.0 };
                let delta = dt / if shelf.folded { 0.155 } else { 0.19 };
                shelf.expansion = if self.motion && !s.flat {
                    shelf.expansion + (goal - shelf.expansion).clamp(-delta, delta)
                } else {
                    goal
                };
                animating |= shelf.expansion != goal;
            }
        }
        if animating {
            w.request_animation_frame();
        }
        if self.popup != D::None || !self.motion || s.flight.is_some() || s.rearrange {
            s.hover = None;
        }
        let hover = s.hover;
        let pointer = s.pointer;
        if let Some(tile) = hover {
            if let Some(card) = s.tilts.iter_mut().find(|c| c.matches(tile.0, tile.1)) {
                card.tile = tile;
            } else {
                // Keep one returning cover. A fast sweep must not animate the entire row.
                if s.tilts.len() == 2 {
                    let faintest = usize::from(s.tilts[1].pose[2] < s.tilts[0].pose[2]);
                    s.tilts.swap_remove(faintest).discard(w, cx);
                }
                s.tilts.push(CoverTilt {
                    tile,
                    pose: [0.; 3],
                    velocity: [0.; 3],
                    image: None,
                });
            }
        }
        let mut moving = false;
        let mut warm = None;
        let source = ArtSource::cards(self.page);
        let flight = s.flight;
        let progress = s.progress;
        s.tilts.retain_mut(|card| {
            let (id, _, _, _, width) = card.tile;
            if let Some(f) = flight {
                // Keep the actual clicked pose until it fades. Do not re-project it every frame.
                if !f.closing && f.game == id && progress < PORTRAIT_HANDOFF {
                    return true;
                }
                card.discard(w, cx);
                return false;
            }
            let active = Some(card.tile) == hover;
            let before = card.pose;
            moving |= card.step(pointer, active, dt);
            if !self.motion || (!active && card.pose[2] == 0.) || id >= self.games.len() {
                card.discard(w, cx);
                return false;
            }
            if active && before[2] < 0.30 && card.pose[2] >= 0.30 {
                warm = Some(id);
            }
            if card.pose != before || card.image.is_none() {
                card.discard(w, cx);
                if card.pose[2] > 0.01 {
                    let key = source.key(&self.games[id], Cover);
                    if let Some(Ok(src)) = w.get_asset::<Art>(&(key, Cover), cx) {
                        card.image = Some(project(
                            &src,
                            card.pose,
                            width,
                            projection_width(width, w.scale_factor()),
                        ));
                    }
                }
            }
            true
        });
        if let Some(id) = warm {
            for kind in [Hero, Logo] {
                let key = source.key(&self.games[id], kind);
                if art::local_banner(key) && (kind != Logo || art::has_logo(key)) {
                    self.remember_art(key, w, cx);
                    let _ = w.get_asset::<Art>(&(key, kind), cx);
                }
            }
        }
        if moving && self.motion {
            w.request_animation_frame();
        }
    }
    fn browser_width(&self, page: P, width: f32) -> f32 {
        if page == P::Games && self.rt.prefs.top_nav && !self.rt.prefs.hide_browser {
            sidebar_width(width)
        } else {
            0.
        }
    }
    // A route owns its rail. Keep the transition canvas in window coordinates.
    fn route_body(&mut self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let rail = self.browser_width(self.page, w);
        let old = (self.studio.pad, self.studio.page_width);
        self.studio.pad = self.route_padding(self.page, w - rail);
        self.studio.page_width = w - rail;
        let (body, full, library) = self.body(w - rail, h, cx);
        (self.studio.pad, self.studio.page_width) = old;
        let Some(library) = library.filter(|_| rail > 0.) else {
            return (body, full);
        };
        let top = self.studio.inset[1];
        (
            rect(0., -top, w, h + top)
                .child(
                    rect(rail, 0., w - rail, h + top)
                        .overflow_hidden()
                        .child(rect(0., top, w - rail, h).child(body)),
                )
                .child(self.library_browser(rail, h, library, cx)),
            full,
        )
    }
    fn article_transition(&mut self, f: Flight, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let t = self.studio.progress;
        let inset = self.studio.inset[1];
        let (page, scroll) = (self.page, self.scroll);
        let old_alpha = 1. - smooth((t - 0.08) / 0.55);
        let content = smooth((t - 0.36) / 0.46);
        self.page = f.old;
        self.scroll = if f.closing { scroll } else { f.offset };
        let [sx, sy, sw, sh] = f.from;
        let sy = sy + f.offset - self.scroll;
        let (old, old_h) = if old_alpha > 0. || f.closing {
            self.route_body(w, h, cx)
        } else {
            (div(), 0.)
        };
        self.page = P::Article;
        self.scroll = if f.closing { f.detail_offset } else { scroll };
        // After the reader text disappears on Back, only its last measured
        // photo is needed. A resize changes its centre and requires reflow.
        let measured = self
            .rt
            .article
            .hero
            .get()
            .is_some_and(|[x, _, width, _]| (2. * x + width - w).abs() < 0.5);
        let (new, new_h) = if f.closing && content == 0. && measured {
            (div(), 0.)
        } else {
            self.route_body(w, h, cx)
        };
        (self.page, self.scroll) = (page, scroll);

        // Align with the measured title even after reflow or scrolling. Shade
        // the composed page instead of fading every nested image separately.
        let mut canvas = rect(0., 0., w, h);
        if old_alpha > 0. {
            canvas = canvas.child(old).child(
                rect(0., -inset, w, h + inset)
                    .bg(rgb(BG))
                    .opacity(1. - old_alpha),
            );
        }
        let radius = mix(12., 18., t);
        let sheet = rect(
            mix(sx, 0., t),
            mix(sy, -inset, t),
            mix(sw, w, t),
            mix(sh, h + inset, t),
        )
        .rounded(px(18. * (1. - t)))
        .bg(rgb(BG))
        .opacity(smooth(t / 0.55));
        canvas = canvas.child(sheet);
        if content > 0. {
            canvas = canvas.child(new.opacity(content));
        }
        if let Some([dx, dy, dw, dh]) = self.rt.article.hero.get() {
            let (width, height) = (mix(sw, dw, t), mix(sh, dh, t));
            canvas = canvas.child(
                self.article_photo(width, height, radius)
                    .left(px(mix(sx, dx, t)))
                    .top(px(mix(sy, dy, t)))
                    .opacity(smooth(t / 0.16)),
            );
        }
        if !controls_ready(f.closing, t) {
            canvas = canvas.child(rect(0., 0., w, h).block_mouse_except_scroll());
        }
        (canvas, if f.closing { old_h } else { new_h })
    }

    pub fn composition(&mut self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        if let Some(f) = self.studio.article_turn {
            let target = if f.closing { f.old } else { P::Article };
            if self.motion
                && self.page == target
                && self.games.get(f.game).is_some()
                && self.article_available()
            {
                return self.article_transition(f, w, h, cx);
            }
            self.studio.article_turn = None;
            self.studio.progress = 1.;
            self.studio.flight_velocity = 0.;
        }
        let Some(f) = self.studio.flight else {
            let (body, full) = self.route_body(w, h, cx);
            if !self.motion || self.studio.progress >= 1. {
                return (body, full);
            }
            let (x, shade) = route_pose(self.studio.progress, self.studio.backward);
            let top = self.studio.inset[1];
            let canvas = rect(0., 0., w, h)
                .child(rect(x, 0., w, h).child(body))
                .child(rect(0., -top, w, h + top).bg(rgb(BG)).opacity(shade));
            return (canvas, full);
        };
        let size = self.studio.progress;
        let pad = page_padding(w);
        let rail = self.browser_width(f.old, w);
        let inset = self.studio.inset[1];
        let (page, scroll) = (self.page, self.scroll);
        // Input can resume during settling. Follow the actual scroll offset of
        // the live page so neither the banner nor the returning card jumps.
        let source_scroll = if f.closing { scroll } else { f.offset };
        let detail_scroll = if f.closing { f.detail_offset } else { scroll };
        let shared_banner = (f.from[1] + f.offset).abs() < 2.
            && match f.old {
                P::Home => (f.from[2] - w + 2. * pad).abs() < 2.,
                P::Shop => (f.from[2] - w).abs() < 2.,
                _ => false,
            };
        let old_alpha = if shared_banner {
            1. - smooth(size / 0.51)
        } else {
            1. - smooth((size - 0.06) / 0.54)
        };
        // Let the source text clear before the new controls appear over it.
        let blend = smooth((size - 0.46) / (DETAILS_READY - 0.46));
        self.page = f.old;
        self.scroll = source_scroll;
        // An owned game can have both a library and a store page. Resolve
        // the origin with the same route as the card underneath the flight.
        let source_pad = self.route_padding(f.old, w - rail);
        let (old, old_h) = if old_alpha > 0. || f.closing {
            self.route_body(w, h, cx)
        } else {
            (div(), 0.)
        };
        self.page = P::Game(f.game);
        self.scroll = detail_scroll;
        let store_product = self.on_store_product(f.game);
        let art_source = ArtSource::from_store(store_product);
        let (new, detail_h) = if !f.closing || blend > 0. {
            self.route_body(w, h, cx)
        } else {
            (div(), 0.)
        };
        self.page = page;
        self.scroll = scroll;
        let full_h = if f.closing { old_h } else { detail_h };
        let g = &self.games[f.game];
        // The carousel is usable during the final part of Back. Carry its
        // current selection through the landing, even if its own fade finishes
        // before the spring comes to rest.
        let next_banner = if shared_banner && f.closing && old_alpha > 0. {
            match f.old {
                P::Home => self
                    .rt
                    .home_frame
                    .as_ref()
                    .and_then(|ids| ids.get(self.slide % ids.len().max(1)).copied()),
                P::Shop => self.spotlight(),
                _ => None,
            }
            .filter(|&id| id != f.game)
            .and_then(|id| self.games.get(id))
        } else {
            None
        };
        let [mut xx, yy, mut ww, hh] = if f.old == P::Games {
            self.studio
                .landing
                .get()
                .map(|[x, y, w, h]| [x, y - f.offset, w, h])
                .unwrap_or(f.from)
        } else {
            f.from
        };
        let home_banner = f.old == P::Home && shared_banner;
        if home_banner {
            xx -= pad;
            ww += 2. * pad;
        }
        let from_icon = f.old == P::Games && f.from[0] < 0. && f.from[2] == 20.;
        let lift = if home_banner && self.motion {
            source_scroll.min(hh) * 0.14
        } else {
            0.
        };
        let source = [
            if from_icon {
                12.
            } else {
                xx + rail + source_pad
            },
            if from_icon {
                yy
            } else {
                yy + (f.offset - source_scroll) + lift
            },
            ww,
            hh,
        ];
        let final_h = banner_height(w, h);
        let frame = surface(source, w, final_h, detail_scroll, size);
        let [left, top, width, height] = frame.bounds;
        let extension =
            if home_banner || f.old == P::Shop && ww >= w - 1. && (yy + f.offset).abs() < 2. {
                inset
            } else {
                inset * size
            };
        let (top, height) = (top - extension, height + extension);
        let is_tile = from_icon || ww < hh && f.old != P::Friends;
        let shop_poster = is_tile && f.old == P::Shop;
        let compact = is_tile && ww <= 50.;
        let [radius, logo_x0, logo_y0, logo_w0, logo_h0] = if is_tile {
            [
                if from_icon {
                    4.
                } else if shop_poster {
                    if ww <= 100. {
                        10.
                    } else {
                        14.
                    }
                } else if compact {
                    6.
                } else {
                    COVER_RADIUS
                },
                ww * 0.1,
                hh * 0.45,
                ww * 0.8,
                hh * 0.10,
            ]
        } else if home_banner {
            [0., pad + 9., hh * 0.353, (ww - 2. * pad) * 0.37, hh * 0.215]
        } else if f.old == P::Shop && ww >= w - 1. {
            [0., pad, hh * 0.298, (ww - 2. * pad) * 0.39, hh * 0.294]
        } else if f.old == P::Friends {
            super::social::session_mark(ww)
        } else {
            [
                21.,
                (ww * 0.039).clamp(28., 62.),
                hh * 0.221,
                ww * 0.32,
                hh * 0.267,
            ]
        };
        let r = radius * (1. - smooth(size))
            + if shared_banner {
                0.
            } else {
                4. * size * (1. - size) * 10.
            };
        let mut canvas = rect(0., 0., w, h).child(rect(0., -inset, w, h + inset).bg(rgb(BG)));
        let source_page = div().id("morph-from").size_full().absolute().child(old);
        let controls = if shared_banner {
            (old_alpha > 0.).then(|| source_page.opacity(old_alpha))
        } else {
            if old_alpha > 0. {
                canvas = canvas.child(source_page).child(
                    rect(0., -inset, w, h + inset)
                        .bg(rgb(BG))
                        .opacity(1. - old_alpha),
                );
            }
            None
        };
        // The shop paints its poster inside the clickable price card. Clear
        // only that image while it moves, leaving the title and price intact.
        if shop_poster && old_alpha > 0. {
            canvas = canvas.child(
                rect(source[0], source[1], ww, hh)
                    .rounded(px(radius))
                    .bg(rgb(BG)),
            );
        }
        // Carry the actual cover. Only library cards have library badges.
        // Hand it off only after the opaque banner completely covers it.
        if is_tile && frame.banner_alpha < 1. {
            let [x, y, cw, ch] = frame.portrait;
            let slot = (yy + f.offset).round() as usize;
            let art = if from_icon {
                let edge = cw.min(48.);
                let kind = AppIcon(g.steam);
                let icon = if local_art_fallback(g, kind) {
                    local_game_icon(g, edge, edge * 0.2)
                } else {
                    picture(g.library_art(kind), kind, edge, edge, edge * 0.2).into_any_element()
                };
                rect((cw - edge) * 0.5, (ch - edge) * 0.5, edge, edge)
                    .child(icon)
                    .opacity(1. - smooth(size / 0.30))
            } else if shop_poster {
                self.shop_poster(g, cw, ch, radius)
            } else if compact {
                poster_for(art_source, g, cw, ch, radius)
            } else {
                self.card_art(ArtSource::cards(f.old), f.game, slot, cw, ch)
            };
            canvas = canvas.child(rect(x, y, cw, ch).child(art));
        }

        let haze = 4. * size * (1. - size);
        let (scene_w, scene_h) = if shared_banner {
            (width, height)
        } else {
            scene_size(width, height, w, final_h + inset)
        };
        let alpha = if from_icon {
            smooth(size / 0.32)
        } else if shared_banner {
            1.
        } else if is_tile {
            frame.banner_alpha
        } else {
            smooth(size / 0.21)
        };
        if alpha > 0. && top + height > 0. {
            let offset = detail_scroll.min(final_h) * size;
            let blur = (smooth(offset / (frame.bounds[3] * 0.93)) * 0.94).max(haze * 0.16);
            let mut banner = rect(left, top, width, height).overflow_hidden();
            if !shared_banner || size > LIBRARY_READY {
                banner = banner.child(
                    self.game_scene_with(art_source, g, scene_w, scene_h, blur, 1., offset)
                        .left(px((width - scene_w) * 0.5))
                        .top(px((height - scene_h) * 0.5)),
                );
            }
            let banner = if shared_banner && size < 0.56 {
                let scene = |game: &Game| {
                    if home_banner {
                        home::scene(game, width, height)
                    } else {
                        Self::store_shade(Self::store_art(game, width, height, 0.), width, height)
                    }
                };
                let mut prior = scene(next_banner.unwrap_or(g));
                if let Some((_, t)) = self.studio.banner.filter(|_| next_banner.is_some()) {
                    prior = prior.child(scene(g).opacity(1. - smooth(t)));
                }
                let progress = smooth((size - LIBRARY_READY) / (0.56 - LIBRARY_READY));
                let banner = banner.child(prior.opacity(1. - progress));
                // GPUI fades the image and its bottom gradient separately.
                // Seal the shared edge while the two gradients are translucent.
                let edge = smooth(progress.min(1. - progress) * 6.);
                banner.when(edge > 0., |b| {
                    let band = height.min(48.);
                    b.child(
                        fade(width + 4., band + 2., 0., (BG << 8) | 0xff, BG << 8, 1.)
                            .left(px(-2.))
                            .top(px(height - band))
                            .opacity(edge),
                    )
                })
            } else {
                banner
            };
            canvas = canvas.child(rounded_edges(banner, width, height, r).opacity(alpha));
        }
        // The home and store already show this landscape image. Keep a single
        // copy below their controls so the image never dissolves into itself.
        canvas = canvas.children(controls);
        if blend > 0. {
            // Opacity may reach 1 early, but the controls still decelerate with
            // the artwork. Use the same offset for the pinned bar and its logo.
            let rise = (12. + ((source[1] + hh - final_h) * 0.16).clamp(0., 40.))
                * (1. - smooth(detail_scroll / (final_h * 0.5)));
            // Reveal the detail chrome inside the same expanding surface.
            // At input handoff the clip reaches the whole viewport.
            let x = mix(left, 0., blend);
            let y = mix(top, -inset, blend);
            let cw = mix(width, w, blend);
            let ch = mix(height, h + inset, blend);
            canvas = canvas.child(
                rect(x, y, cw, ch).overflow_hidden().child(
                    // The mask travels from the clicked item, not the whole
                    // detail layout. Keep the controls in window coordinates.
                    rect(-x, rise * (1. - size) - y, w, h)
                        .id("morph-to")
                        .child(new.opacity(blend)),
                ),
            );
        }

        let logo_alpha = if is_tile {
            smooth((size - 0.10) / 0.45)
        } else if f.old == P::Friends {
            // moving_source hides only this mark on the session card.
            1.
        } else if shared_banner {
            // A carousel click can arrive during the last few frames of Back.
            self.studio.banner.map_or_else(
                || if next_banner.is_some() { 0. } else { 1. },
                |(_, t)| 1. - smooth(smooth(t) / 0.64),
            )
        } else {
            smooth(size / 0.28)
        };
        // The shop replaces the expanding logo with its title and media gallery.
        // Hand off before the gallery gets focus, also when reversing the flight.
        let logo_alpha = if store_product {
            logo_alpha * (1. - smooth((size - 0.31) / 0.28))
        } else {
            logo_alpha
        };
        if logo_alpha > 0. {
            let [x, y, lw, lh] = details::game_header(w - 2. * pad, final_h, detail_scroll).logo;
            let mark_x = mix(source[0] + logo_x0, x + pad, size);
            let mark_y = mix(source[1] + logo_y0, y - detail_scroll, size);
            let mark_w = mix(logo_w0, lw, size);
            let mark_h = mix(logo_h0, lh, size);
            let logo_source = flight_logo_source(f.old, art_source);
            let blur = if art::has_logo(logo_source.key(g, Logo)) {
                haze * 0.25
            } else {
                0.
            };
            let mark = rect(mark_x, mark_y, mark_w, mark_h)
                .when(blur > 0.001, |el| {
                    el.child(
                        game_logo_layer(logo_source, g, mark_w, mark_h, MistLogo, false)
                            .absolute()
                            .opacity(blur),
                    )
                })
                .child(
                    game_logo_layer(logo_source, g, mark_w, mark_h, Logo, false)
                        .absolute()
                        .opacity(1. - blur * 0.72),
                );
            canvas = canvas.child(mark.opacity(logo_alpha));
        }
        // Once the destination is clickable the other page has already left the hit tree.
        if !controls_ready(f.closing, size) {
            canvas = canvas.child(rect(0., 0., w, h).block_mouse_except_scroll());
        }
        (canvas, full_h)
    }
    pub(super) fn sharing_banner(&self) -> bool {
        self.studio.flight.is_some_and(|f| {
            f.old == self.page
                && (f.from[1] + f.offset).abs() < 2.
                && match f.old {
                    P::Home => (f.from[2] - self.studio.hero[2]).abs() < 2.,
                    P::Shop => (f.from[2] - self.studio.page_width).abs() < 2.,
                    _ => false,
                }
        })
    }

    // Lettered Epic capsules already contain a wordmark. Keep their 16:9
    // composition on the right, with a quiet area for DASH controls on the left.
    fn store_art(g: &Game, w: f32, h: f32, r: f32) -> Div {
        if !thumbnail_has_title(g) || art::has_logo(g.key) {
            return backdrop(g, w, h, r, 0.);
        }
        let start = w * 0.413;
        let width = w - start;
        let color = 0x151515;
        let frame = rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(rgb(color))
            .child(
                rect(start, 0., width, h)
                    .overflow_hidden()
                    .child(picture(g.key, Hero, width, h, 0.))
                    .child(fade(width, h, 90., (color << 8) | 0xff, color << 8, 0.32)),
            );
        rounded_edges(frame, w, h, r)
    }

    pub(super) fn rotating_banner(&self, g: &Game, w: f32, h: f32, r: f32) -> Div {
        if self.sharing_banner() {
            let frame = rect(0., 0., w, h).rounded(px(r)).overflow_hidden();
            return if let Some((_, t)) = self.studio.banner {
                frame.child(Self::store_art(g, w, h, r).opacity(smooth(t)))
            } else {
                frame
            };
        }
        if let Some((previous, t)) = self.studio.banner {
            let t = smooth(t);
            let dir = self.studio.banner_dir;
            let drift = (w * 0.026).min(42.);
            let frame = rect(0., 0., w, h)
                .rounded(px(r))
                .overflow_hidden()
                .child(Self::store_art(g, w, h, 0.).left(px(dir * drift * (1. - t))))
                .child(
                    Self::store_art(&self.games[previous], w, h, 0.)
                        .left(px(-dir * drift * t))
                        .opacity(1. - t),
                );
            rounded_edges(frame, w, h, r)
        } else {
            Self::store_art(g, w, h, r)
        }
    }
    pub(super) fn rotating_logo(&self, g: &Game, x: f32, y: f32, w: f32, h: f32) -> Div {
        let logo = |game: &Game, x: f32, y: f32, width: f32, height: f32| {
            if self.page != P::Shop {
                return library_logo(game, x, y, width, height);
            }
            if art::has_logo(game.key) {
                return super::logo(game, x, y, width, height);
            }
            let chars = game.title.chars().count().max(1) as f32;
            let rows = if chars > 42. && width < 400. { 3 } else { 2 };
            let size = (width * rows as f32 / (chars * 0.63))
                .min(height / (1.19 * rows as f32))
                .clamp(19., 44.);
            rect(x, y, width, height)
                .flex()
                .flex_col()
                .justify_center()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .text_size(px(size))
                        .line_height(px((size * 1.16).ceil()))
                        .font_weight(BOLD)
                        .text_color(rgb(WHITE))
                        .line_clamp(rows)
                        .child(display_text(game.title.clone())),
                )
        };
        let shared = self.sharing_banner();
        if let Some((previous, t)) = self.studio.banner {
            let t = smooth(t);
            rect(x, y, w, h)
                .when(!shared, |el| {
                    el.child(
                        logo(
                            &self.games[previous],
                            -self.studio.banner_dir * 22. * t,
                            -3. * t,
                            w,
                            h,
                        )
                        .opacity(1. - smooth(t / 0.64)),
                    )
                })
                .child(
                    logo(
                        g,
                        self.studio.banner_dir * 24. * (1. - t),
                        3. * (1. - t),
                        w,
                        h,
                    )
                    .opacity(smooth((t - 0.22) / 0.78)),
                )
        } else if shared
            && self
                .studio
                .flight
                .is_some_and(|f| self.games[f.game].uid == g.uid)
        {
            div()
        } else {
            logo(g, x, y, w, h)
        }
    }

    // Hide only the artwork the overlay picked up. Other instances of this
    // game can still be visible in a second library shelf.
    pub(super) fn moving_source(&self, i: usize, x: f32, y: f32) -> bool {
        self.studio.flight.is_some_and(|f| {
            let origin = if f.old == P::Games {
                self.studio.landing.get()
            } else {
                None
            };
            let [left, top, ..] = origin.unwrap_or([f.from[0], f.from[1] + f.offset, 0., 0.]);
            f.old == self.page && f.game == i && (left - x).abs() < 0.5 && (top - y).abs() < 0.5
        })
    }

    pub(super) fn update_badge(&self, g: &Game, w: f32, h: f32, radius: f32) -> Div {
        let mut d = rect(0., 0., w, h);
        if let Some(row) = self.display_transfer(g) {
            let small = w < 130.;
            let size = if small { 10. } else { 14. };
            let pad = if small { 4. } else { 10. };
            d = d
                .rounded(px(radius))
                .overflow_hidden()
                .bg(rgba(0x10162162))
                .children((0..16).map(|i| {
                    let inset = i as f32;
                    let alpha = (92. * (1. - inset / 16.).powi(2)) as u32;
                    rect(inset, inset, w - inset * 2., h - inset * 2.)
                        .rounded(px((radius - inset).max(0.)))
                        .border_1()
                        .border_color(rgba(0x42afff00 | alpha))
                }))
                .child(
                    rect(w - pad - size, pad, size, size)
                        .rounded_full()
                        .bg(rgb(0x59bdff))
                        .border_2()
                        .border_color(rgb(0x153859)),
                );
            let (phase, progress) = self.navigation_status(row);
            if !small && row.applying_changes() && progress.is_none() && w < 205. {
                let span = w - 3. * pad - size;
                d = d
                    .child(label(pad, pad + 7., span, "Применение", 12., BOLD, WHITE))
                    .child(label(pad, pad + 22., span, "изменений", 12., BOLD, WHITE));
            } else if !small {
                let text = if let Some(p) = progress {
                    let value = library::downloads::percent(p);
                    if w >= 195. && hub::LocalWork::for_transfer(row).is_some() {
                        let label = if row.applying_changes() { "Применение" } else { phase };
                        format!("{label} · {value}")
                    } else {
                        value
                    }
                } else {
                    match row.phase {
                        library::downloads::Phase::Update => "Обновление",
                        library::downloads::Phase::Waiting => "Ожидание",
                        _ => phase,
                    }
                    .to_string()
                };
                d = d.child(label(
                    pad,
                    pad + size / 2.,
                    w - 3. * pad - size,
                    text,
                    12.,
                    BOLD,
                    WHITE,
                ));
            }
            if let Some(progress) = progress {
                d = d.child(
                    rect(4., h - 8., w - 8., 4.)
                        .rounded_full()
                        .bg(rgba(0x000000aa))
                        .child(
                            rect(0., 0., (w - 8.) * progress, 4.)
                                .rounded_full()
                                .bg(rgb(0x59bdff)),
                        ),
                );
            }
        }
        d
    }
    fn card_art(&self, source: ArtSource, i: usize, slot: usize, w: f32, h: f32) -> Div {
        let g = &self.games[i];
        let projected = self
            .studio
            .tilts
            .iter()
            .find(|c| c.matches(i, slot))
            .and_then(|c| c.image.as_ref().map(|img| (img, c.pose[2])));
        let mut tile = rect(0., 0., w, h);
        if let Some((img_data, lift)) = projected.filter(|_| self.display_transfer(g).is_none()) {
            tile = tile.child(
                img(img_data.clone())
                    .absolute()
                    .left(px(w * (1. - SURFACE) / 2.))
                    .top(px(h * (1. - SURFACE) / 2. - lift * LIFT))
                    .w(px(w * SURFACE))
                    .h(px(h * SURFACE)),
            );
        } else {
            tile = tile.child(poster_for(source, g, w, h, COVER_RADIUS));
        }
        tile = tile.child(self.update_badge(g, w, h, COVER_RADIUS));
        let players: Vec<_> = self.players(g).collect();
        if !players.is_empty() {
            tile = tile.child(
                rect(9., h - 41., 60., 34.)
                    .child(self.stack(&players, 32.))
                    .child(
                        rect(22., 20., 10., 10.)
                            .rounded_full()
                            .bg(rgb(GREEN))
                            .border_2()
                            .border_color(rgb(BG)),
                    ),
            );
        }
        if !g.installed() {
            tile = tile.child(
                rect(w - 39., h - 39., 30., 30.)
                    .rounded_full()
                    .bg(rgba(0x161616e0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("download", 16., WHITE)),
            );
        }
        tile
    }

    pub(super) fn card(&self, i: usize, x: f32, y: f32, w: f32, cx: &mut Cx) -> Div {
        rect(x, y, w, (w * 1.5).round() + 55.).child(self.card_button(i, x, y, w, cx))
    }
    pub(super) fn card_button(&self, i: usize, x: f32, y: f32, w: f32, cx: &mut Cx) -> Button {
        let g = &self.games[i];
        let h = (w * 1.5).round();
        let slot = y.round() as usize;
        let source = ArtSource::cards(self.page);
        let mut tile = rect(0., 0., w, h + 55.);
        if !self.moving_source(i, x, y) {
            tile = tile.child(self.card_art(source, i, slot, w, h));
        }
        let mut text_x = 1.;
        for store in g.platforms() {
            tile = tile.child(glyph(text_x, h + 44., store.icon(), 15., MUTED));
            text_x += 21.;
        }
        let text_width = if self.page == P::Games {
            let more = rect(w - 32., h + 6., 32., 32.)
                .rounded_full()
                .child(glyph(7., 16., "more", 18., SOFT));
            tile = tile.child(
                click(
                    format!("manage-{slot}-{i}"),
                    more,
                    A::Show(D::Manage(i)),
                    cx,
                )
                .hover(|s| s.bg(rgba(0xffffff1c))),
            );
            w - 35.
        } else {
            w - 2.
        };
        tile = tile
            .child(label(
                1.,
                h + 21.,
                text_width,
                g.title.clone(),
                15.5,
                MED,
                WHITE,
            ))
            .child(label(
                text_x,
                h + 44.,
                w - text_x - 1.,
                duration(g.time),
                13.5,
                REG,
                MUTED,
            ));
        let origin = [x, y - self.scroll, w, h];
        let at = (i, slot, x + self.studio.pad, y - self.scroll, w);
        let target = A::Ui(Cmd::Open(i, origin));
        let button = click(format!("game-{slot}-{i}"), tile, target, cx).on_hover(cx.listener(
            move |app, inside: &bool, _, cx| {
                if app.motion
                    && app
                        .games
                        .get(i)
                        .is_some_and(|g| source.key(g, Cover) != "custom")
                    && !app.studio.rearrange
                {
                    if *inside {
                        app.studio.hover = Some(at);
                    } else if app.studio.hover.is_some_and(|o| o.0 == i && o.1 == slot) {
                        app.studio.hover = None;
                    }
                    cx.notify();
                }
            },
        ));
        context::contextual(button, i, cx)
    }
}
