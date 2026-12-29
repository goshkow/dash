//! Welcome is part of the home rail. Only the rail and widget rows move;
//! the wallpaper remains anchored to the viewport.
use super::*;
use crate::couch::hub::{photo, Wall, Widget};
mod editor;
mod tiles;

fn tile_size(l: Layout) -> (f32, f32) {
    let w = (l.w - 2. * l.pad - 2. * l.gap) / 3.;
    let h = ((l.h - 147. * l.scale - 2. * l.gap) / 3.).min(w * 0.62);
    (w.max(1.), h.max(1.))
}
// A row appears only once it has its own space. The incoming tile gets
// a real layout at its current height, never a mask over its text.
fn hub_row(l: Layout, th: f32, row: f32, t: f32) -> (f32, f32, f32) {
    let end = 66. * l.scale;
    let last = (l.h - 81. * l.scale - th).max(end);
    let first = (l.home_bottom() + 85. * l.scale).clamp(end, last);
    let pitch = th + l.gap;
    let start = (first + (last - first) * 0.78).max(last - 0.5 * pitch);
    let top = start + (end - start) * t + row * pitch;
    let height = (last + th - top).clamp(0., th);
    if height + 0.5 >= th {
        return (top, th, 1.);
    }
    let a = ((height / th - 0.76) / 0.24).clamp(0., 1.);
    (top, height, a * a * (3. - 2. * a))
}
fn ease_open(open: f32) -> f32 {
    open * open * (3. - 2. * open)
}
impl Launcher {
    pub(crate) fn ready_hub_rows(w: f32, h: f32, open: f32) -> usize {
        let l = Layout::new(w, h, Tab::Home);
        let (_, th) = tile_size(l);
        (0..3)
            .take_while(|&row| hub_row(l, th, row as f32, ease_open(open)).2 == 1.)
            .count()
    }
    fn hub_click(&self, node: Div, position: usize, cx: &mut Cx) -> Button {
        let hub = &self.rt.couch.hub;
        let stamp = hub.editor.as_ref().map_or(hub.ticket, |e| e.ticket);
        node.id(ElementId::Name(
            format!("hub-{}-{position}", hub.editing()).into(),
        ))
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .on_click(cx.listener(move |me, event: &gpui::ClickEvent, _, cx| {
            cx.stop_propagation();
            if event.click_count() == 1 {
                me.couch_gesture(Some(Pad::A), |app| app.hub_click_at(position, stamp, cx));
            }
        }))
    }

    fn hub_wall(&self, art: &Wall, w: f32, h: f32, radius: f32) -> Div {
        let mut layer = rect(0., 0., w, h)
            .rounded(px(radius))
            .overflow_hidden()
            .bg(rgb(NIGHT));
        if let Wall::Game(uid) = art {
            if let Some(g) = self.games.iter().find(|g| {
                g.uid == *uid && self.public_game(g) && !self.rt.prefs.private.contains(uid)
            }) {
                let kind = if radius > 0. { Small } else { Hero };
                let key = g.library_art(kind);
                if key != "custom" {
                    return layer.child(picture(key, kind, w, h, radius));
                }
            }
        }
        let target = if let Wall::Photo(key) = art {
            photo::hub_photo_path(self.rt.profile_key, key).map(img)
        } else {
            None
        };
        layer = layer.child(
            target
                .unwrap_or_else(|| img(art.resource()))
                .w(px(w))
                .h(px(h))
                .rounded(px(radius))
                .object_fit(ObjectFit::Cover),
        );
        layer
    }

    pub(super) fn hub_backdrop_layer(&self, l: Layout, t: f32) -> Div {
        let hub = &self.rt.couch.hub;
        let Layout { w, h, .. } = l;
        let zoom = 1. + 0.022 * t;
        rect(0., 0., w, h)
            .overflow_hidden()
            .child(
                self.hub_wall(hub.backdrop(), w * zoom, h * zoom, 0.)
                    .top(px(h * (1. - zoom) * 0.46))
                    .left(px(w * (1. - zoom) * 0.5)),
            )
            .child(fade(w, h, 0., 0x06080eaa, 0x06080e00, 0.42))
            .child(fade(w, h, 180., 0x06080ed9, 0x06080e00, 0.63))
            .opacity(hub.opacity)
    }

    pub(super) fn couch_hub(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let hub = &state.hub;
        if !self.demo && (self.rt.loading || self.rt.profile_key != self.rt.selected_profile_key())
        {
            return rect(0., 0., l.w, l.h)
                .bg(rgb(NIGHT))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("dash_outline", 68. * l.scale, WHITE));
        }
        let Layout {
            w,
            h,
            pad,
            gap,
            scale: s,
            ..
        } = l;
        let t = ease_open(hub.open);
        let photo = hub.editor.as_ref().is_some_and(|e| e.themes);
        let mix = hub.opacity;
        let mut base = if mix < 1. {
            self.couch_shelf_background(l)
        } else {
            rect(0., 0., w, h).bg(rgb(NIGHT))
        };
        base = base.overflow_hidden().child(self.hub_backdrop_layer(l, t));
        if hub.editing() {
            if !photo {
                base = base.child(rect(0., 0., w, h).bg(rgba(0x04070c6a)));
            }
            return base.child(self.hub_editor(l, cx));
        }
        let (tw, th) = tile_size(l);
        let travel = l.home_bottom() + 19. * s;
        if t < 1. {
            base = base.child(
                rect(0., -travel * t, w, travel)
                    .opacity(1. - t)
                    .child(self.couch_header(l, cx))
                    .child(self.couch_cards(l, cx)),
            );
        }
        let (y, _, _) = hub_row(l, th, 0., t);
        let mut cards = rect(pad, y, w - 2. * pad, h).child(label(
            0.,
            -34. * s,
            200. * s,
            "Дом",
            28. * s,
            MED,
            WHITE,
        ));
        let edit = rect(w - 2. * pad - 158. * s, -55. * s, 158. * s, 38. * s)
            .rounded_full()
            .bg(rgba(0x070b15aa))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(9. * s))
            .child(icon("gear", 16. * s, WHITE))
            .child(font("Настроить", 16. * s, MED, WHITE));
        cards = cards.child(control("hub-setup", edit, Press::Button(Pad::X), cx));
        for (i, &widget) in hub.active.iter().enumerate().rev() {
            let x = (i % 3) as f32 * (tw + gap);
            let (top, height, alpha) = hub_row(l, th, (i / 3) as f32, t);
            if alpha == 0. {
                continue;
            }
            let item = self
                .hub_tile(widget, tw, height, s, hub.expanded && hub.at == i, cx)
                .left(px(x))
                .top(px(top - y))
                .opacity(alpha);
            if alpha < 1. {
                cards = cards.child(item);
            } else {
                cards = cards.child(self.hub_click(item, i, cx));
            }
        }
        if t > 0. {
            let [x, row] = hub.focus;
            let (top, height, alpha) = hub_row(l, th, row, t);
            let inset = 5. * s;
            cards = cards.child(
                rect(
                    x * (tw + gap) - inset,
                    top - y - inset,
                    tw + 2. * inset,
                    height + 2. * inset,
                )
                .rounded(px(18. * s + inset))
                .border(px((3. * s).max(2.)))
                .border_color(rgb(WHITE))
                .opacity(t * alpha),
            );
        }
        base.child(cards.opacity(mix))
            .child(self.couch_hub_footer(l, cx))
    }
    pub(super) fn couch_hub_footer(&self, l: Layout, cx: &mut Cx) -> Div {
        let hints = self.couch_hints();
        let s = l.scale.min(l.w / 1190.);
        let open = self.rt.couch.hub.expanded;
        let left = row()
            .gap(px(28. * s))
            .child(hint(
                if open { Pad::A } else { Pad::Down },
                if open {
                    "Открыть"
                } else {
                    "К виджетам"
                },
                hints,
                s,
                false,
                cx,
            ))
            .child(hint(Pad::X, "Виджеты", hints, s, false, cx))
            .child(hint(Pad::Y, "Фон", hints, s, false, cx));
        let right = row()
            .gap(px(28. * s))
            .child(hint(Pad::Start, "Меню", hints, s, false, cx))
            .child(hint(
                Pad::B,
                if open {
                    "Назад"
                } else {
                    "Выйти из Big Picture"
                },
                hints,
                s,
                false,
                cx,
            ));
        rect(l.pad, l.h - 70. * s, l.w - l.pad * 2., 61. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(left)
            .child(right)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn nine_panel_grid_clears_footer_including_four_k_and_small_windows() {
        for (w, h) in [
            (920., 560.),
            (1080., 1440.),
            (912., 1368.),
            (1024., 704.),
            (1366., 768.),
            (1902., 1001.),
            (1280., 720.),
            (1920., 1080.),
            (2560., 1080.),
            (3840., 2160.),
        ] {
            let l = Layout::new(w, h, Tab::Home);
            let (tw, th) = tile_size(l);
            assert!(3. * tw + 2. * l.gap + 2. * l.pad <= w + 0.1);
            assert!(3. * th + 2. * l.gap + 145. * l.scale <= h);
            assert!(l.home_bottom() + 85. * l.scale + th < h - 70. * l.scale);
            assert_eq!(Launcher::ready_hub_rows(w, h, 0.), 1);
            assert_eq!(Launcher::ready_hub_rows(w, h, 1.), 3);
            for row in 0..3 {
                for step in 0..=50 {
                    let (top, height, alpha) = hub_row(l, th, row as f32, step as f32 / 50.);
                    if alpha > 0. {
                        assert!(top + height + 5. * l.scale <= h - 70. * l.scale);
                        if row > 0 {
                            let (previous, previous_h, _) =
                                hub_row(l, th, (row - 1) as f32, step as f32 / 50.);
                            assert!(previous + previous_h + l.gap - 0.01 <= top);
                        }
                    }
                    if step == 0 {
                        assert_eq!(alpha > 0., row == 0);
                    }
                    if step == 50 {
                        assert_eq!(alpha, 1.);
                    }
                }
            }
        }
    }
}
