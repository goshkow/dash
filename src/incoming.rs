//! Shared by the launcher, floating chat and the in-game overlay.
use crate::{
    gamepad::Button as Pad,
    view::{pad_cap, rect, WHITE},
    Launcher,
};
use gpui::{
    div, prelude::*, px, rgb, svg, Animation, AnimationExt, App, Div, FontWeight, Role, Window,
};
use std::time::Duration;

const DISCLOSURE: &str = "При ответе DASH включит микрофон.";

#[derive(Clone, Copy)]
struct Layout {
    x: f32,
    width: f32,
    scale: f32,
    couch: bool,
}

impl Layout {
    fn new(window: f32, couch: bool) -> Self {
        let couch = couch && window >= 640.;
        let scale = if couch {
            (window / 1920.).clamp(1., 2.)
        } else {
            1.
        };
        let margin = if window < 640. { 12. } else { 18. * scale };
        let width = (window - margin * 2.).min(376. * scale);
        Self {
            x: window - margin - width,
            width,
            scale,
            couch,
        }
    }

    fn button(self, answer: bool) -> (f32, f32) {
        let span = (self.width - 48. * self.scale) * 0.5;
        let x = if answer {
            self.width - span - 18. * self.scale
        } else {
            18. * self.scale
        };
        (x - 2., span) // Inside the two-pixel border.
    }
}

fn prompts(app: &Launcher, layout: Layout, focused: bool) -> Div {
    let s = layout.scale;
    let state = &app.rt.couch;
    let guide = app
        .rt
        .prefs
        .controls
        .hints(state.keyboard, state.playstation);
    let labels: &[_] = if focused {
        &[
            (Pad::A, "Ответить"),
            (Pad::X, "Отклонить"),
            (Pad::B, "Назад"),
        ]
    } else {
        &[(Pad::Start, "Управление звонком")]
    };
    let mut row = rect(0., 154. * s, layout.width - 4., 34. * s)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(14. * s))
        .text_size(px(13. * s))
        .text_color(rgb(0xdde3f0));
    for &(key, text) in labels {
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(5. * s))
                .child(pad_cap(key, guide, 0.78 * s, false))
                .child(text),
        );
    }
    row
}

pub(crate) fn alert(
    app: &Launcher,
    index: usize,
    token: u64,
    width: f32,
    top: f32,
    on_reply: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let layout = Layout::new(width, app.rt.couch.active);
    let s = layout.scale;
    let height = if layout.couch { 204. } else { 166. } * s;
    let focused = layout.couch && app.incoming_focused(token);
    let friend = &app.rt.contacts[index];
    let name = friend.name.trim();
    let name = if name.is_empty() {
        "Друг Steam"
    } else {
        name
    };
    let inner = layout.width - 4.;
    let mut card = rect(layout.x, top, layout.width, height)
        .id(format!("incoming-call-{token}"))
        .role(Role::Alert)
        .aria_label(format!("Входящий звонок Steam. {name}"))
        .aria_description(DISCLOSURE)
        .tab_group()
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .bg(rgb(0x24262c))
        .rounded(px(20. * s))
        .border_2()
        .border_color(rgb(if focused { 0x9ed6ff } else { 0x404550 }))
        .shadow_lg()
        .overflow_hidden()
        .child(
            rect(15. * s, 14. * s, 54. * s, 54. * s)
                .rounded_full()
                .border_2()
                .border_color(rgb(0x83b8e4))
                .flex()
                .justify_center()
                .items_center()
                .child(app.avatar(index, 46. * s, false)),
        )
        .child(
            rect(82. * s, 14. * s, inner - 97. * s, 22. * s)
                .flex()
                .items_center()
                .gap(px(7. * s))
                .text_size(px(13. * s))
                .text_color(rgb(0xb7dcff))
                .child(
                    svg()
                        .path("icons/steam.svg")
                        .size(px(16. * s))
                        .text_color(rgb(0xb7dcff)),
                )
                .child("Входящий звонок Steam"),
        )
        .child(
            rect(82. * s, 36. * s, inner - 97. * s, 30. * s)
                .truncate()
                .text_size(px(20. * s))
                .line_height(px(29. * s))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(WHITE))
                .child(name.to_owned()),
        )
        .child(
            rect(16. * s, 76. * s, inner - 32. * s, 22. * s)
                .text_color(rgb(0xd0d5df))
                .text_size(px(14. * s))
                .line_height(px(21. * s))
                .child(DISCLOSURE),
        );
    for (answer, title, symbol, ink, fill, hover) in [
        (false, "Отклонить", "x", 0xffc7cd, 0x4c3038, 0x68383e),
        (true, "Ответить", "check", 0x102619, 0x93e2ac, 0xaaf2c1),
    ] {
        let reply = on_reply.clone();
        let (x, span) = layout.button(answer);
        card = card.child(
            rect(x, 108. * s - 2., span, 42. * s)
                .id(format!("incoming-reply-{token}-{answer}"))
                .role(Role::Button)
                .aria_label(format!("{title} · {name}"))
                .when(answer, |v| v.aria_description(DISCLOSURE))
                .tab_index(if answer { 1 } else { 0 })
                .cursor_pointer()
                .rounded(px(12. * s))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7. * s))
                .bg(rgb(fill))
                .hover(move |el| el.bg(rgb(hover)))
                .focus_visible(|el| el.border_2().border_color(rgb(WHITE)))
                .active(|el| el.opacity(0.82))
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15. * s))
                .text_color(rgb(ink))
                .child(
                    svg()
                        .path(format!("icons/{symbol}.svg"))
                        .size(px(18. * s))
                        .text_color(rgb(ink)),
                )
                .child(title)
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    if event.click_count() == 1 {
                        reply(answer, window, cx);
                    }
                }),
        );
    }
    if layout.couch {
        card = card.child(prompts(app, layout, focused));
    }
    if app.motion && !app.demo {
        card.with_animation(
            format!("incoming-enter-{token}"),
            Animation::new(Duration::from_millis(185)).with_easing(|t| 1. - (1. - t).powi(3)),
            move |card, t| {
                card.top(px(top - 10. * s * (1. - t)))
                    .opacity(t)
                    // A pointer press intended for the page underneath must
                    // not answer an incoming call while the card is appearing.
                    .when(t < 0.94, |card| {
                        card.child(rect(0., 0., inner, height - 4.).occlude())
                    })
            },
        )
        .into_any_element()
    } else {
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::Layout;

    #[test]
    fn incoming_buttons_fit_overlay_chat_and_tv_without_overlapping() {
        for width in [360., 468., 640., 920., 1920., 2560., 3840.] {
            for enabled in [false, true] {
                let f = Layout::new(width, enabled);
                assert!(f.x >= 12. && f.x + f.width <= width - 12.);
                assert_eq!(f.couch, enabled && width >= 640.);
                let (decline, size) = f.button(false);
                let (answer, span) = f.button(true);
                assert!(size >= 144. * f.scale && size == span);
                assert!(decline + size + 11. * f.scale <= answer);
                assert!(answer + span + 4. < f.width);
            }
        }
    }
}
