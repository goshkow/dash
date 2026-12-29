//! The player's captures are independent of store media and of the desktop
//! viewer. A page response must still belong to this particular player and game.
#[cfg(test)]
mod tests;
use super::card::gallery::Slide;
use super::*;
use crate::captures::{
    self,
    gallery::{Gallery, State as Load},
    Capture, Scope, PAGE_SIZE,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) enum PhotoPress {
    Button(Pad),
    Pick(usize),
}

pub(crate) struct PhotoAlbum {
    game: BoundGame,
    pub ticket: u64,
    pub gallery: Gallery,
    pub cursor: usize,
    pub reveal: f32,
    pub zoom: f32,
    pub focus: (f32, f32),
    pub slide: Slide<(Capture, usize)>,
    pub waiting: bool,
    forward: bool,
    pub(super) closing: bool,
    last: Instant,
    task: Option<Task<()>>,
}

impl PhotoAlbum {
    pub fn index(&self) -> usize {
        self.game.index
    }
    pub fn columns(count: usize) -> usize {
        match count {
            0 | 1 => 1,
            2..=4 => 2,
            5..=9 => 3,
            _ => 4,
        }
    }

    fn advance(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    }

    fn current(&self, app: &Launcher) -> bool {
        app.rt.couch.active
            && app
                .games
                .get(self.index())
                .is_some_and(|g| self.game.matches(g))
            && self.gallery.owner.is_some()
            && self.gallery.owner == app.capture_owner(self.index())
    }

    fn finish(&mut self, token: &Arc<()>, result: Result<captures::Batch, &'static str>) {
        if !self.gallery.finish(token, result) {
            return;
        }
        self.cursor = match &self.gallery.state {
            Load::Ready(batch) => self
                .gallery
                .selected
                .unwrap_or(self.cursor)
                .min(batch.rows.len().saturating_sub(1)),
            _ => 0,
        };
        if let Load::Ready(batch) = &self.gallery.state {
            self.focus = self.target(batch.total);
        }
        self.advance();
    }

    fn target(&self, count: usize) -> (f32, f32) {
        let columns = Self::columns(count);
        (
            (self.cursor % columns) as f32,
            (self.cursor / columns) as f32,
        )
    }

    fn animate(&mut self, dt: f32, motion: bool, w: &mut Window, cx: &mut Cx) -> bool {
        self.waiting = false;
        if self.zoom == 0. {
            self.slide = Slide::default();
        }
        let Load::Ready(batch) = &self.gallery.state else {
            self.waiting = matches!(self.gallery.state, Load::Loading(_));
            if !self.waiting {
                self.slide = Slide::default();
            }
            return false;
        };
        let Some(photo) = batch.rows.get(self.cursor) else {
            self.slide = Slide::default();
            return false;
        };
        let (x, y) = self.target(batch.total);
        let approach = |value: f32, target: f32| {
            if !motion || (value - target).abs() < 0.001 {
                target
            } else {
                target + (value - target) * (-26. * dt).exp()
            }
        };
        self.focus = (approach(self.focus.0, x), approach(self.focus.1, y));
        let moving = self.focus != (x, y);
        if self.zoom == 0. || self.gallery.selected.is_none() {
            return moving;
        }
        let next = (photo.clone(), self.gallery.page * PAGE_SIZE + self.cursor);
        if motion && self.slide.needs_asset(&next) && captures::preview_pending(photo, w, cx) {
            self.waiting = true;
            return moving;
        }
        self.slide.advance(&next, self.forward, dt, motion) || moving
    }

    fn request(&mut self, demo: bool, page: usize, pos: usize, full: bool, cx: &mut Cx) {
        let Some(owner) = self.gallery.owner else {
            return;
        };
        self.advance();
        self.task = None;
        self.cursor = pos;
        let token = self.gallery.begin(page, full.then_some(pos));
        if demo {
            #[cfg(any(test, feature = "previews"))]
            self.finish(&token, Ok(captures::fixture_batch(owner, page)));
            return;
        }
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(|| captures::list(owner, page))
                .unwrap_or(Err("Не удалось прочитать папку со скриншотами."))
        });
        self.task = Some(cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if !app.check_couch_photos() {
                    cx.notify();
                    return;
                }
                if let Some(album) = app.rt.couch.photos.as_mut() {
                    album.finish(&token, result);
                    cx.notify();
                }
            });
        }));
    }

    fn navigate(&mut self, action: PhotoPress, demo: bool, cx: &mut Cx) {
        use PhotoPress::*;
        let Load::Ready(batch) = &self.gallery.state else {
            return;
        };
        let count = batch.rows.len();
        let page = self.gallery.page;
        let columns = Self::columns(batch.total);
        let full = self.gallery.selected.is_some();
        let pos = self.cursor;
        let jump = |forward: bool| {
            if forward {
                batch.more.then_some((page + 1, 0))
            } else {
                Some((page.checked_sub(1)?, PAGE_SIZE - 1))
            }
        };
        let next = match action {
            Button(Pad::LT | Pad::LB) => jump(false),
            Button(Pad::RT | Pad::RB) => jump(true),
            Button(Pad::Left | Pad::Up) if full => self.gallery.neighbor(false),
            Button(Pad::Right | Pad::Down) if full => self.gallery.neighbor(true),
            Button(Pad::Left) if pos == 0 => jump(false),
            Button(Pad::Right) if pos + 1 >= count => jump(true),
            Button(Pad::Left) => Some((page, pos - 1)),
            Button(Pad::Right) => Some((page, pos + 1)),
            Button(Pad::Up) if pos >= columns => Some((page, pos - columns)),
            Button(Pad::Up) if page > 0 => Some((page - 1, PAGE_SIZE - columns + pos)),
            Button(Pad::Down) if pos / columns + 1 < count.div_ceil(columns) => {
                Some((page, (pos + columns).min(count - 1)))
            }
            Button(Pad::Down) if batch.more => Some((page + 1, pos % columns)),
            Button(Pad::A) if pos < count => {
                self.gallery.selected = (!full).then_some(pos);
                self.advance();
                return;
            }
            Pick(n) if !full && n < count => {
                self.cursor = n;
                self.gallery.selected = Some(n);
                self.advance();
                return;
            }
            _ => None,
        };
        if let Some((p, n)) = next {
            self.forward = (p, n) > (page, pos);
            if p != page {
                self.request(demo, p, n, full, cx);
            } else if n < count {
                self.cursor = n;
                self.gallery.selected = full.then_some(n);
                self.advance();
            }
        }
    }
}

impl Launcher {
    pub(crate) fn couch_photos_valid(&self) -> bool {
        self.rt
            .couch
            .photos
            .as_ref()
            .is_some_and(|a| a.current(self))
    }

    pub(super) fn check_couch_photos(&mut self) -> bool {
        if self.rt.couch.photos.is_some() && !self.couch_photos_valid() {
            self.rt.couch.photos = None;
            return false;
        }
        true
    }

    pub(super) fn open_couch_photos(&mut self, i: usize, owner: Scope, cx: &mut Cx) {
        if !self.rt.couch.active || self.popup != D::None || self.capture_owner(i) != Some(owner) {
            return;
        }
        let mut gallery = Gallery::default();
        gallery.owner = Some(owner);
        let mut album = PhotoAlbum {
            game: BoundGame::new(i, &self.games[i]),
            ticket: 0,
            gallery,
            cursor: 0,
            reveal: 0.,
            zoom: 0.,
            focus: (0., 0.),
            slide: Slide::default(),
            waiting: false,
            forward: true,
            closing: false,
            last: Instant::now(),
            task: None,
        };
        album.request(self.demo, 0, 0, false, cx);
        self.rt.couch.photos = Some(album);
        cx.notify();
    }

    pub(super) fn prepare_couch_photos(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        self.check_couch_photos();
        let Some(a) = self.rt.couch.photos.as_mut() else {
            return false;
        };
        let motion = self.motion && w.is_window_active() && !self.demo;
        let dt = if motion {
            a.last.elapsed().as_secs_f32().min(0.034)
        } else {
            1.
        };
        a.last = Instant::now();
        let full = a.gallery.selected.is_some();
        let approach = |current: f32, target: bool, duration: f32| {
            if target {
                (current + dt / duration).min(1.)
            } else {
                (current - dt / duration).max(0.)
            }
        };
        a.reveal = approach(a.reveal, !a.closing, 0.18);
        a.zoom = approach(a.zoom, full, 0.21);
        if a.closing && a.reveal == 0. {
            self.rt.couch.photos = None;
            return false;
        }
        if a.animate(dt, motion, w, cx)
            || a.reveal < 1.
            || (full && a.zoom < 1.)
            || (!full && a.zoom > 0.)
        {
            w.request_animation_frame();
        }
        true
    }

    pub(crate) fn couch_photo_input(&mut self, ticket: u64, action: PhotoPress, cx: &mut Cx) {
        if !self.check_couch_photos() {
            cx.notify();
            return;
        }
        let Some(a) = self.rt.couch.photos.as_mut() else {
            return;
        };
        if a.ticket != ticket || a.closing || self.popup != D::None || self.rt.couch.sheet.is_some()
        {
            return;
        }
        match action {
            PhotoPress::Button(Pad::B | Pad::Back) => {
                if a.gallery.selected.take().is_some() {
                    a.advance();
                } else if self.motion && !self.demo && a.reveal > 0. {
                    a.closing = true;
                    a.advance();
                } else {
                    self.rt.couch.photos = None;
                }
            }
            PhotoPress::Button(Pad::X)
                if a.gallery.selected.is_none()
                    && !matches!(&a.gallery.state, Load::Loading(_)) =>
            {
                a.request(self.demo, 0, 0, false, cx);
            }
            _ => a.navigate(action, self.demo, cx),
        }
        cx.notify();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_photos(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let i = self.index("cyberpunk");
        self.goto(P::Home);
        self.toggle_couch(cx);
        self.couch_tab(Tab::Library, cx);
        if let Some(pos) = self
            .rt
            .couch
            .rows
            .iter()
            .position(|row| matches!(row,Entry::Game(n,_) if *n==i))
        {
            self.rt.couch.select(pos, false);
        }
        let Some(owner) = self.capture_owner(i) else {
            return;
        };
        self.open_couch_photos(i, owner, cx);
        let Some(album) = self.rt.couch.photos.as_mut() else {
            return;
        };
        if let Load::Ready(batch) = &mut album.gallery.state {
            // Only four distinct pictures of this game are bundled.
            batch.rows.truncate(4);
            batch.total = batch.rows.len();
            batch.more = false;
        }
        match self
            .snapshot
            .as_deref()
            .unwrap_or("")
            .trim_start_matches("compact-")
        {
            "couch-photo" => {
                album.gallery.selected = Some(0);
            }
            "couch-photos-empty" => {
                album.gallery.state = Load::Ready(Default::default());
            }
            _ => {
                album.cursor = 1;
            }
        }
    }
}
