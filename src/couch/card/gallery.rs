//! Keep the two visible frames in the art cache. Rapid input replaces the
//! destination, never the frame still being painted or a queue of old moves.
use super::{art, Cx, Instant, Launcher, ProductCard, Shot, Window};

pub(crate) struct Slide<T> {
    still: Option<T>,
    incoming: Option<T>,
    phase: f32,
    direction: f32,
}

impl<T> Default for Slide<T> {
    fn default() -> Self {
        Self {
            still: None,
            incoming: None,
            phase: 0.,
            direction: 1.,
        }
    }
}

fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

impl<T: PartialEq + Clone> Slide<T> {
    pub(crate) fn needs_asset(&self, target: &T) -> bool {
        self.incoming.is_none() && self.still.as_ref().is_some_and(|s| s != target)
    }

    // The second layer is composited over the first. Keep both in the same
    // paint order while reversing so a quick Left after Right cannot flash.
    pub(crate) fn frames(&self) -> impl Iterator<Item = (&T, f32, f32)> {
        let t = smooth(self.phase);
        self.still
            .iter()
            .map(move |item| (item, -self.direction * t, 1. - t * t))
            .chain(
                self.incoming
                    .iter()
                    .filter(move |_| t > 0.)
                    .map(move |item| (item, self.direction * (1. - t), t)),
            )
    }

    pub(crate) fn advance(&mut self, target: &T, forward: bool, dt: f32, motion: bool) -> bool {
        if self.incoming.is_none() && self.still.as_ref() == Some(target) {
            return false;
        }
        if self.still.is_none() || !motion {
            self.still = Some(target.clone());
            self.incoming = None;
            self.phase = 0.;
            return false;
        }
        if self.incoming.is_none() {
            self.incoming = Some(target.clone());
            self.direction = if forward { 1. } else { -1. };
            return true;
        }
        let to_first = self.still.as_ref() == Some(target);
        let skip = !to_first && self.incoming.as_ref() != Some(target);
        let step = dt / if skip { 0.075 } else { 0.20 };
        if to_first || (skip && self.phase < 0.5) {
            self.phase -= step;
            if self.phase <= 0. {
                self.phase = 0.;
                self.incoming = None;
            }
        } else {
            self.phase += step;
            if self.phase >= 1. {
                self.still = self.incoming.take();
                self.phase = 0.;
            }
        }
        self.incoming.is_some() || self.still.as_ref() != Some(target)
    }
}

#[derive(Default)]
pub(super) struct Film {
    slide: Slide<Shot>,
    forward: bool,
    focus: f32,
    zoom: f32,
    last: Option<Instant>,
    waiting: Option<Instant>,
}

impl Film {
    pub(super) fn reconcile(&mut self, index: usize, shots: &[Shot]) {
        // A metadata refresh can reorder a trailer or remove its source.
        self.focus = index as f32;
        self.waiting = None;
        if self
            .slide
            .still
            .iter()
            .chain(&self.slide.incoming)
            .any(|s| !shots.contains(s))
        {
            self.slide = Slide::default();
        }
    }

    pub(super) fn retarget(&mut self, from: usize, to: usize, len: usize, forward: bool) {
        if len > 4 {
            if forward && to < from {
                self.focus -= len as f32;
            } else if !forward && to > from {
                self.focus += len as f32;
            }
        }
        self.forward = forward;
    }

    fn strip(&self, len: usize) -> (f32, f32) {
        if len <= 4 {
            return (0., self.focus.clamp(0., len.saturating_sub(1) as f32));
        }
        // Wrap through the adjacent end of the strip. A single tap should
        // never scroll through or start decoding an entire screenshot list.
        let n = len as f32;
        let focus = self.focus.rem_euclid(n);
        let first = (focus - 1.).clamp(0., n - 4.) + (focus - n + 1.).max(0.) * 4.;
        (first, focus)
    }

    fn animate(&mut self, index: usize, zoom: bool, dt: f32, motion: bool) -> bool {
        let target = index as f32;
        let zoom = if zoom { 1. } else { 0. };
        if !motion {
            self.zoom = zoom;
            self.focus = target;
            return false;
        }
        self.zoom += (zoom - self.zoom).clamp(-dt / 0.23, dt / 0.23);
        // Start from the interpolated position, also during key repeat.
        self.focus += (target - self.focus) * (1. - (-24. * dt).exp());
        if (target - self.focus).abs() < 0.001 {
            self.focus = target;
        }
        self.zoom != zoom || self.focus != target
    }
}

impl ProductCard {
    pub fn zoom_progress(&self) -> f32 {
        smooth(self.film.zoom)
    }

    pub fn thumb_strip(&self) -> (f32, f32) {
        self.film.strip(self.shots.len())
    }

    pub fn gallery_frames(&self) -> impl Iterator<Item = (Shot, f32, f32)> + '_ {
        self.film
            .slide
            .frames()
            .map(|(shot, x, alpha)| (*shot, x, alpha))
    }

    pub fn waiting_for_shot(&self) -> bool {
        // A fast decode should not flash a label between two painted frames.
        self.film
            .waiting
            .is_some_and(|t| t.elapsed().as_millis() >= 140)
    }

    pub fn gallery_clickable(&self) -> bool {
        self.overview()
            && (self.zoom
                || self.shots.get(self.current).is_some_and(|s| {
                    self.film.slide.still.as_ref() == Some(s)
                        || self.film.slide.incoming.as_ref() == Some(s)
                }))
    }
}

fn pending(shot: &Shot, w: &mut Window, cx: &mut Cx) -> bool {
    match w.use_asset::<art::Art>(&shot.full, cx) {
        None => true,
        Some(Err(_)) if shot.full != shot.thumb => {
            w.use_asset::<art::Art>(&shot.thumb, cx).is_none()
        }
        Some(_) => false,
    }
}

impl Launcher {
    pub(super) fn prepare_gallery(
        &mut self,
        card: &mut ProductCard,
        motion: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let film = &mut card.film;
        let now = Instant::now();
        let dt = film
            .last
            .replace(now)
            .map_or(0., |t| (now - t).as_secs_f32().min(0.034));
        let moving = film.animate(card.current, card.zoom, dt, motion);
        let Some(shot) = card.shots.get(card.current) else {
            return moving;
        };
        // DASH retains three hero images including the background. A third
        // candidate must wait until the current pair has settled.
        if film.slide.incoming.is_none() || !motion {
            if let Some(old) = film.slide.still {
                self.remember_art(old.full.0, w, cx);
            }
            self.remember_art(shot.full.0, w, cx);
            if film.slide.still.is_some_and(|s| s.full != shot.full)
                && motion
                && shot.full.0 != "custom"
                && pending(shot, w, cx)
            {
                // Asset completion wakes the view after the indicator appears.
                let since = film.waiting.get_or_insert(now);
                return moving || (now - *since).as_millis() < 140;
            }
        }
        film.waiting = None;
        film.slide.advance(shot, film.forward, dt, motion) || moving
    }
}

#[cfg(test)]
mod tests {
    use super::{Film, Slide};

    #[::core::prelude::v1::test]
    fn reverse_keeps_the_same_two_images_and_their_paint_order() {
        let mut s = Slide::default();
        assert!(!s.advance(&1, true, 0., true));
        assert!(s.advance(&2, true, 0., true));
        assert!(s.advance(&2, true, 0.1, true));
        let painted = |s: &Slide<i32>| s.frames().map(|(i, x, a)| (*i, x, a)).collect::<Vec<_>>();
        let half = painted(&s);
        assert_eq!(half, [(1, -0.5, 0.75), (2, 0.5, 0.5)]);
        assert!(s.advance(&1, false, 0., true));
        assert_eq!(painted(&s), half);
        assert!(!s.advance(&1, false, 0.1, true));
        assert_eq!(painted(&s), [(1, 0., 1.)]);
    }

    #[::core::prelude::v1::test]
    fn pending_third_photo_does_not_evict_a_visible_layer() {
        let mut s = Slide::default();
        s.advance(&1, true, 0., true);
        assert!(s.needs_asset(&2));
        assert_eq!(s.frames().collect::<Vec<_>>(), [(&1, 0., 1.)]);
        s.advance(&2, true, 0., true);
        s.advance(&2, true, 0.06, true);
        assert!(!s.needs_asset(&3));
        assert!(s.advance(&3, true, 0.04, true));
        assert!(s.needs_asset(&3));
        assert_eq!(s.frames().collect::<Vec<_>>(), [(&1, 0., 1.)]);
    }

    #[::core::prelude::v1::test]
    fn repeated_input_keeps_two_layers_at_most_and_finishes_on_last_request() {
        let mut s = Slide::default();
        for i in 0..50 {
            for _ in 0..5 {
                s.advance(&i, true, 0.016, true);
                assert!((1..=2).contains(&s.frames().count()));
            }
        }
        for _ in 0..20 {
            s.advance(&49, true, 0.016, true);
        }
        assert_eq!(s.frames().collect::<Vec<_>>(), [(&49, 0., 1.)]);
        s.advance(&48, false, 0.016, true);
        s.advance(&48, false, 0.016, true);
        assert!(!s.advance(&47, false, 0., false));
        assert_eq!(s.frames().collect::<Vec<_>>(), [(&47, 0., 1.)]);
    }

    #[::core::prelude::v1::test]
    fn wrap_crosses_the_boundary_without_flashing_intermediate_thumbnails() {
        let mut film = Film::default();
        film.animate(99, false, 0., false);
        assert_eq!(film.strip(100), (96., 99.));
        film.retarget(99, 0, 100, true);
        assert_eq!(film.strip(100), (96., 99.));
        for _ in 0..32 {
            if !film.animate(0, true, 0.016, true) {
                break;
            }
            let (left, focus) = film.strip(100);
            assert!(left >= 96. || left == 0.);
            assert!((0. ..=3.).contains(&(focus - left)));
        }
        assert_eq!(film.strip(100), (0., 0.));
        assert_eq!(film.zoom, 1.);
        film.retarget(0, 99, 100, false);
        film.animate(99, false, 0.016, true);
        assert!(film.strip(100).0 >= 96.);
        assert!(film.zoom > 0. && film.zoom < 1.);
        assert!(!film.animate(99, false, 0., false));
        assert_eq!(film.zoom, 0.);
        assert_eq!(film.strip(100), (96., 99.));
    }
}
