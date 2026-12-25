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

fn scene_width(cover: bool, width: f32, height: f32, full: f32, banner_h: f32) -> f32 {
    // Reveal the sides of the landscape image while keeping its aspect ratio fixed.
    if cover {
        (height * (full / banner_h)).max(width)
    } else {
        width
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
    fn banner_art_keeps_its_aspect_ratio_during_the_mask_reveal() {
        for (ww, hh) in [(44., 66.), (210., 315.), (338., 507.)] {
            for i in 0..=50 {
                let t = sample_flight(0., 0., false, i as f32 / 100., 1920.).0;
                let width = super::mix(ww, 1400., t);
                let height = super::mix(hh, 434., t);
                let scene = super::scene_width(true, width, height, 1400., 434.);
                assert!(scene >= width);
                assert!((scene / height - 1400. / 434.).abs() < 0.00001);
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
        let v = &mut self.studio.scroll_velocity;
        if !self.motion {
            self.scroll = self.target;
            *v = 0.;
        } else if self
            .studio
            .flight
            .is_none_or(|f| controls_ready(f.closing, self.studio.progress))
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

    pub fn advance(&mut self, frame: f32, w: &mut Window, cx: &mut Cx) {
        let dt = frame.min(0.026);
        let s = &mut self.studio;
        if s.shown_page != Some(self.page) {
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
            P::Games | P::Game(_) | P::Downloads => 1,
            P::Shop | P::Sale(_) => 2,
            P::Friends => 3,
            P::Storage => 4,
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
        animating |= tick(&mut s.tab_enter, 0.17);
        animating |= tick(&mut s.filter_enter, 0.16);
        for (track, page) in [
            (&mut s.news_motion, P::Games),
            (&mut s.chart_motion, P::Shop),
            (&mut s.deals_motion, P::Shop),
            (&mut s.home_motion, P::Home),
        ] {
            if !self.motion || self.page != page {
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
        if let Some(f) = s.flight {
            if !f.closing && s.progress == 0. {
                // Start local decodes before the foreground layers first become visible.
                let key = self.games[f.game].key;
                if key != "custom" {
                    let _ = w.get_asset::<Art>(&(key, Hero), cx);
                    if art::has_logo(key) {
                        let _ = w.get_asset::<Art>(&(key, Logo), cx);
                    }
                    if art::local_banner(key) {
                        for kind in [Soft, MistLogo, Ambient] {
                            if kind != Ambient || self.tint {
                                let _ = w.get_asset::<Art>(&(key, kind), cx);
                            }
                        }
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
                s.progress = 1.;
                s.flight_velocity = 0.;
                animating |= self.scroll != self.target;
            } else {
                animating |= s.freeze.is_none();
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
                warm = Some(self.games[id].key);
            }
            if card.pose != before || card.image.is_none() {
                card.discard(w, cx);
                if card.pose[2] > 0.01 {
                    if let Some(Ok(src)) = w.get_asset::<Art>(&(self.games[id].key, Cover), cx) {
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
        if let Some(key) = warm.filter(|key| art::local_banner(key)) {
            self.remember_art(key, w, cx);
            for kind in [Hero, Logo] {
                let _ = w.get_asset::<Art>(&(key, kind), cx);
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
        self.studio.pad = page_padding(w - rail);
        self.studio.page_width = w - rail;
        let (body, full) = self.body(w - rail, h, cx);
        (self.studio.pad, self.studio.page_width) = old;
        if rail == 0. {
            return (body, full);
        }
        let top = self.studio.inset[1];
        (
            rect(0., -top, w, h + top)
                .child(
                    rect(rail, 0., w - rail, h + top)
                        .overflow_hidden()
                        .child(rect(0., top, w - rail, h).child(body)),
                )
                .child(self.library_browser(rail, h, cx)),
            full,
        )
    }
    pub fn composition(&mut self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let Some(f) = self.studio.flight else {
            return self.route_body(w, h, cx);
        };
        let size = self.studio.progress;
        let pad = page_padding(w);
        let rail = self.browser_width(f.old, w);
        let source_pad = page_padding(w - rail);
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
        let (old, old_h) = if old_alpha > 0. || f.closing {
            self.route_body(w, h, cx)
        } else {
            (div(), 0.)
        };
        self.page = P::Game(f.game);
        self.scroll = detail_scroll;
        let (new, detail_h) = if !f.closing || blend > 0. {
            self.route_body(w, h, cx)
        } else {
            (div(), 0.)
        };
        self.page = page;
        self.scroll = scroll;
        let full_h = if f.closing { old_h } else { detail_h };
        let g = &self.games[f.game];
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
        let compact = is_tile && ww <= 50.;
        let [radius, logo_x0, logo_y0, logo_w0, logo_h0] = if is_tile {
            [
                if from_icon {
                    4.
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
            [17., 18., 104., ww - 40., 53.]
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
        // Carry the actual cover, with the clicked pose and status badges.
        // Hand it off only after the opaque banner completely covers it.
        if is_tile && frame.banner_alpha < 1. {
            let [x, y, cw, ch] = frame.portrait;
            let slot = (yy + f.offset).round() as usize;
            let art = if from_icon {
                let edge = cw.min(48.);
                rect((cw - edge) * 0.5, (ch - edge) * 0.5, edge, edge)
                    .child(picture(
                        g.key,
                        art::Kind::AppIcon(g.steam),
                        edge,
                        edge,
                        edge * 0.2,
                    ))
                    .opacity(1. - smooth(size / 0.30))
            } else if compact {
                poster(g, cw, ch, radius)
            } else {
                self.card_art(f.game, slot, cw, ch)
            };
            canvas = canvas.child(rect(x, y, cw, ch).child(art));
        }

        let haze = 4. * size * (1. - size);
        let scene_w = scene_width(is_tile, width, height, w, final_h + inset);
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
            let banner = rect(left, top, width, height).overflow_hidden().child(
                self.game_scene(g, scene_w, height, blur, 1., offset)
                    .left(px((width - scene_w) * 0.5)),
            );
            let banner = if shared_banner && size < 0.56 {
                let prior = if home_banner {
                    home::scene(g, width, height)
                } else {
                    Self::store_shade(backdrop(g, width, height, 0., 0.), width, height)
                };
                banner.child(prior.opacity(1. - smooth(size / 0.56)))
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
            let reveal = smooth((size - 0.46) / (DETAILS_READY - 0.46));
            let x = mix(left, 0., reveal);
            let y = mix(top, -inset, reveal);
            let cw = mix(width, w, reveal);
            let ch = mix(height, h + inset, reveal);
            canvas = canvas.child(
                rect(x, y, cw, ch).overflow_hidden().child(
                    rect(0., rise * (1. - size) + inset, w, h)
                        .id("morph-to")
                        .child(new.opacity(blend)),
                ),
            );
        }

        let logo_alpha = if is_tile {
            smooth((size - 0.10) / 0.45)
        } else if shared_banner {
            // A carousel click can arrive during the last few frames of Back.
            self.studio
                .banner
                .map_or(1., |(_, t)| 1. - smooth(smooth(t) / 0.64))
        } else {
            smooth(size / 0.28)
        };
        if logo_alpha > 0. {
            let [x, y, lw, lh] = details::game_header(w - 2. * pad, final_h, detail_scroll).logo;
            let mark_x = mix(source[0] + logo_x0, x + pad, size);
            let mark_y = mix(source[1] + logo_y0, y - detail_scroll, size);
            let mark_w = mix(logo_w0, lw, size);
            let mark_h = mix(logo_h0, lh, size);
            let blur = if art::has_logo(g.key) {
                haze * 0.25
            } else {
                0.
            };
            let mark = rect(mark_x, mark_y, mark_w, mark_h)
                .when(blur > 0.001, |el| {
                    el.child(logo_layer(g, 0., 0., mark_w, mark_h, MistLogo).opacity(blur))
                })
                .child(logo(g, 0., 0., mark_w, mark_h).opacity(1. - blur * 0.72));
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

    pub(super) fn rotating_banner(&self, g: &Game, w: f32, h: f32, r: f32) -> Div {
        if self.sharing_banner() {
            let frame = rect(0., 0., w, h).rounded(px(r)).overflow_hidden();
            return if let Some((_, t)) = self.studio.banner {
                frame.child(backdrop(g, w, h, r, 0.).opacity(smooth(t)))
            } else {
                frame
            };
        }
        let current = backdrop(g, w, h, r, 0.);
        if let Some((previous, t)) = self.studio.banner {
            let t = smooth(t);
            let dir = self.studio.banner_dir;
            let drift = (w * 0.026).min(42.);
            rect(0., 0., w, h)
                .rounded(px(r))
                .overflow_hidden()
                .child(current.left(px(dir * drift * (1. - t))))
                .child(
                    backdrop(&self.games[previous], w, h, r, 0.)
                        .left(px(-dir * drift * t))
                        .opacity(1. - t),
                )
        } else {
            current
        }
    }
    pub(super) fn rotating_logo(&self, g: &Game, x: f32, y: f32, w: f32, h: f32) -> Div {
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
        } else if shared {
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
        if let Some(row) = self.transfer_for(g).and_then(|i| self.rt.transfers.get(i)) {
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
            if !small {
                let text = if let Some(p) = row.progress().filter(|v| *v > 0.) {
                    format!("{:.0}%", p * 100.)
                } else {
                    match row.phase {
                        library::downloads::Phase::Update => "Обновление",
                        library::downloads::Phase::Waiting => "Ожидание",
                        _ => row.phase.label(),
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
            if let Some(progress) = row.progress().filter(|p| *p > 0.) {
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
    fn card_art(&self, i: usize, slot: usize, w: f32, h: f32) -> Div {
        let g = &self.games[i];
        let projected = self
            .studio
            .tilts
            .iter()
            .find(|c| c.matches(i, slot))
            .and_then(|c| c.image.as_ref().map(|img| (img, c.pose[2])));
        let mut tile = rect(0., 0., w, h);
        if let Some((img_data, lift)) = projected.filter(|_| self.transfer_for(g).is_none()) {
            tile = tile.child(
                img(img_data.clone())
                    .absolute()
                    .left(px(w * (1. - SURFACE) / 2.))
                    .top(px(h * (1. - SURFACE) / 2. - lift * LIFT))
                    .w(px(w * SURFACE))
                    .h(px(h * SURFACE)),
            );
        } else {
            tile = tile.child(poster(g, w, h, COVER_RADIUS));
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
        let mut tile = rect(0., 0., w, h + 55.);
        if !self.moving_source(i, x, y) {
            tile = tile.child(self.card_art(i, slot, w, h));
        }
        let mut text_x = 1.;
        for store in g.platforms() {
            tile = tile.child(glyph(text_x, h + 44., store.icon(), 15., MUTED));
            text_x += 21.;
        }
        tile = tile
            .child(label(
                1.,
                h + 21.,
                w - 2.,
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
                    && app.games.get(i).is_some_and(|g| g.key != "custom")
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
