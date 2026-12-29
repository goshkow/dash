use super::*;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Rail {
    hover: bool,
    grab: Option<f32>,
    last: f32,
    level: f32,
    width: f32,
    deadline: Option<Instant>,
    waiting: bool,
    page: Option<Page>,
}
const TOP: f32 = 39.;
fn geometry(height: f32, limit: f32) -> (f32, f32) {
    let track = (height - TOP - 12.).max(1.);
    let thumb = (track * height / (height + limit)).max(35.).min(track);
    (thumb, (track - thumb).max(1.))
}
impl Launcher {
    fn grab_at(&mut self, y: f32, h: f32) {
        let Some(grab) = self.rail.grab else { return };
        let (thumb, travel) = geometry(h, self.limit);
        self.scroll =
            ((y - self.studio.inset[1] - TOP - grab * thumb) / travel).clamp(0., 1.) * self.limit;
        self.target = self.scroll;
        self.studio.scroll_velocity = 0.;
        self.studio.hover = None;
    }
    pub(crate) fn release_rail(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Cx) {
        self.studio.browser_grab = None;
        if self.rail.grab.take().is_some() {
            cx.notify();
        }
    }
    pub(crate) fn move_rail(&mut self, e: &MouseMoveEvent, h: f32, cx: &mut Cx) -> bool {
        if let Some((origin, offset, scale)) = self.studio.browser_grab {
            if e.pressed_button == Some(MouseButton::Left) {
                self.studio.browser_scroll =
                    (offset + (f32::from(e.position.y) - origin) * scale).max(0.);
                self.studio.browser_target = self.studio.browser_scroll;
                self.studio.browser_speed = 0.;
                cx.notify();
                return true;
            }
            self.studio.browser_grab = None;
        }
        if self.rail.grab.is_none() {
            return false;
        }
        if e.pressed_button == Some(MouseButton::Left) {
            self.grab_at(e.position.y.into(), h);
        } else {
            self.rail.grab = None;
        }
        cx.notify();
        true
    }
    pub(crate) fn scroll_rail(
        &mut self,
        w: f32,
        h: f32,
        frame: f32,
        win: &mut Window,
        cx: &mut Cx,
    ) -> Option<Button> {
        let r = &mut self.rail;
        if r.page != Some(self.page)
            || self.limit <= 0.
            || self.popup != D::None
            || self.studio.flight.is_some()
            || self.studio.article_turn.is_some()
        {
            *r = Rail {
                page: Some(self.page),
                last: self.scroll,
                ..Default::default()
            };
            if self.limit <= 0.
                || self.popup != D::None
                || self.studio.flight.is_some()
                || self.studio.article_turn.is_some()
            {
                return None;
            }
        }
        let now = Instant::now();
        if (self.scroll - r.last).abs() > 0.01 {
            r.last = self.scroll;
            r.deadline = Some(now + Duration::from_millis(650));
        }
        let active = r.hover || r.grab.is_some();
        let scrolling = r.deadline.is_some_and(|t| t > now);
        if scrolling && !r.waiting {
            r.waiting = true;
            let wait = r.deadline.unwrap() - now;
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(wait).await;
                let _ = weak.update(cx, |a, cx| {
                    a.rail.waiting = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let ease = |v: &mut f32, target: f32| {
            if !self.motion || (*v - target).abs() < 0.008 {
                *v = target;
                return;
            }
            *v += (target - *v)
                * (1. - (-frame.min(0.032) * if target > *v { 24. } else { 13. }).exp());
            win.request_animation_frame();
        };
        ease(
            &mut r.level,
            if active {
                1.
            } else if scrolling {
                0.62
            } else {
                0.
            },
        );
        ease(&mut r.width, if active { 1. } else { 0. });
        let (thumb, travel) = geometry(h, self.limit);
        let y = travel * self.scroll / self.limit;
        let size = 3. + 3. * r.width;
        let alpha = if r.grab.is_some() { 0xcd } else { 0x9f };
        Some(
            rect(w - 17., self.studio.inset[1] + TOP, 17., h - TOP - 12.)
                .id("scroll-rail")
                .cursor_pointer()
                .child(
                    rect(7. - size * 0.5, y, size, thumb)
                        .rounded_full()
                        .bg(rgba(0xffffff00 | alpha))
                        .opacity(r.level),
                )
                .on_hover(cx.listener(|me, v: &bool, _, cx| {
                    me.rail.hover = *v;
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |me, e: &MouseDownEvent, _, cx| {
                        let pointer = f32::from(e.position.y);
                        let part = (pointer - me.studio.inset[1] - TOP - y) / thumb;
                        me.rail.grab = Some(if (0.0..=1.0).contains(&part) {
                            part
                        } else {
                            0.5
                        });
                        me.grab_at(pointer, h);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
        )
    }
}
