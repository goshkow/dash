use super::*;
use crate::{
    agreements::{Action, Body},
    article_data::Paragraph,
};

const PAD: f32 = 28.;
const READER_TOP: f32 = 102.;
const BUTTON: f32 = 140.;
const GAP: f32 = 10.;
const DECLINE: f32 = 132.;

struct Frame {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    buttons: f32,
}

impl Frame {
    fn new(width: f32, height: f32, body: &Body) -> Self {
        let (w, h, bottom) = match body {
            Body::Loading => (596., 176., 46.),
            Body::Error(_) => (596., 256., 46.),
            Body::Reading { .. } => ((width - 64.).min(880.), (height - 56.).min(800.), 69.),
        };
        Self {
            x: ((width - w) / 2.).round(),
            y: ((height - h) / 2.).round(),
            w,
            h,
            buttons: h - bottom,
        }
    }

    fn primary(&self) -> f32 {
        self.w - PAD - BUTTON
    }

    fn decline(&self) -> f32 {
        self.primary() - GAP - DECLINE
    }

    fn reader_height(&self) -> f32 {
        self.buttons - 40. - READER_TOP
    }
}

fn control(id: &'static str, element: Div, ticket: u64, action: Action, cx: &mut Cx) -> Button {
    element
        .id(id)
        .cursor_pointer()
        .active(|s| s.opacity(0.75))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.agreement_action(ticket, action, cx);
        }))
}

// Keep the publisher's punctuation and line breaks intact in the document.
fn text(value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .flex_none()
        .w_full()
        .min_w_0()
        .text_size(px(size))
        .line_height(px(size + 9.))
        .text_color(rgb(color))
        .child(value.into())
}

fn paragraph(p: &Paragraph) -> Div {
    match p {
        // The agreement parser emits only text. Never load community assets here.
        Paragraph::Illustration { url, .. } => text(url.clone(), 17., BRIGHT),
        Paragraph::Heading(s) => text(s.clone(), 19., WHITE).font_weight(MED).mt(px(6.)),
        Paragraph::Text(s) => text(s.clone(), 17., BRIGHT),
        Paragraph::Bullet(s) => text(s.clone(), 17., BRIGHT)
            .relative()
            .pl(px(22.))
            .child(rect(4., 11., 5., 5.).rounded_full().bg(rgb(SOFT))),
    }
}

impl Launcher {
    pub(crate) fn agreement_view(&self, width: f32, height: f32, cx: &mut Cx) -> Div {
        let Some(dialog) = &self.agreement else {
            return div();
        };
        if dialog.silent_check() {
            return rect(0., 0., width, height).occlude();
        }
        let f = Frame::new(width, height, &dialog.body);
        let ticket = dialog.ticket;
        let inner = f.w - 2. * PAD;
        let mut card = panel(f.x, f.y, f.w, f.h, 16.)
            .border_color(rgb(0x414141))
            .child(label(
                PAD,
                37.,
                inner,
                dialog.game.clone(),
                24.,
                BOLD,
                WHITE,
            ))
            .child(glyph(PAD, 71., "steam", 17., SOFT))
            .child(label(
                PAD + 25.,
                71.,
                inner - 25.,
                format!("Steam   ·   {}", dialog.owner),
                15.,
                MED,
                SOFT,
            ));

        let pad = self.rt.couch.active && !self.rt.couch.keyboard;
        let hints = self
            .rt
            .prefs
            .controls
            .hints(false, self.rt.couch.playstation);
        let secondary = |x, w, caption| {
            rect(x, f.buttons - 21., w, 42.)
                .rounded(px(9.))
                .bg(rgb(EDGE))
                .flex()
                .items_center()
                .justify_center()
                .when(pad, |el| {
                    el.gap(px(6.)).child(couch::pad_cap(
                        crate::gamepad::Button::B,
                        hints,
                        0.78,
                        false,
                    ))
                })
                .child(font(caption, 15., MED, WHITE))
        };
        let (x, w, caption) = if matches!(dialog.body, Body::Loading) {
            (f.primary(), BUTTON, "Отмена")
        } else {
            (f.decline(), DECLINE, "Отказаться")
        };
        card = card.child(
            control(
                "agreement-decline",
                secondary(x, w, caption),
                ticket,
                Action::Decline,
                cx,
            )
            .hover(|s| s.bg(rgb(0x434343))),
        );
        let (caption, action, enabled) = match &dialog.body {
            Body::Loading => {
                return backdrop(width, height).child(card.child(label(
                    PAD,
                    f.buttons,
                    inner - BUTTON - GAP,
                    "Проверяем соглашения…",
                    17.,
                    MED,
                    WHITE,
                )));
            }
            Body::Error(message) => {
                card = card
                    .child(rect(PAD, READER_TOP, inner, 72.).child(text(*message, 15., BRIGHT)));
                ("Повторить", Action::Retry, true)
            }
            Body::Reading {
                title,
                url,
                paragraphs,
                number,
                count,
            } => {
                let mut reader = rect(PAD, READER_TOP, inner, f.reader_height())
                    .rounded(px(10.))
                    .bg(rgb(BG))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(24.))
                    .py(px(20.))
                    .id(ElementId::Name(
                        format!("agreement-{ticket}-{number}").into(),
                    ))
                    .overflow_y_scroll()
                    .track_scroll(&dialog.scroll);
                if *count > 1 {
                    reader =
                        reader.child(text(format!("Соглашение {number} из {count}"), 14., MUTED));
                }
                reader = reader
                    .child(text(title.clone(), 21., WHITE).font_weight(MED))
                    .children(paragraphs.iter().map(paragraph))
                    .child(text(url.clone(), 14., MUTED));
                let checked = dialog.checked;
                let toggle = rect(PAD - 8., f.buttons - 21., 326., 42.)
                    .rounded(px(8.))
                    .child(
                        rect(8., 11., 20., 20.)
                            .rounded(px(5.))
                            .border_1()
                            .border_color(rgb(if checked { WHITE } else { MUTED }))
                            .when(checked, |s| {
                                s.bg(rgb(WHITE)).child(glyph(1., 9., "check", 16., BG))
                            }),
                    )
                    .when(pad, |el| {
                        el.child(rect(307., 10., 22., 22.).child(couch::pad_cap(
                            crate::gamepad::Button::X,
                            hints,
                            0.78,
                            false,
                        )))
                    })
                    .child(label(
                        39.,
                        21.,
                        280.,
                        "Я принимаю условия соглашения",
                        16.,
                        MED,
                        WHITE,
                    ));
                card = card
                    .child(reader)
                    .child(scroll_indicator(&f, dialog.scroll.clone()))
                    .child(
                        control("agreement-toggle", toggle, ticket, Action::Toggle, cx)
                            .hover(|s| s.bg(rgb(HOVER))),
                    )
                    .child(label(
                        PAD,
                        f.h - 26.,
                        inner,
                        "Подтверждение хранится в DASH и не заменяет проверку издателя.",
                        14.,
                        REG,
                        MUTED,
                    ));
                ("Принять", Action::Accept, checked)
            }
        };
        let primary = rect(f.primary(), f.buttons - 21., BUTTON, 42.)
            .rounded(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(if enabled { WHITE } else { HOVER }))
            .when(pad, |el| {
                el.gap(px(6.)).child(couch::pad_cap(
                    crate::gamepad::Button::A,
                    hints,
                    0.78,
                    enabled,
                ))
            })
            .child(font(caption, 15., MED, if enabled { BG } else { MUTED }));
        card = if enabled {
            card.child(
                control("agreement-primary", primary, ticket, action, cx)
                    .hover(|s| s.bg(rgb(0xdddddd))),
            )
        } else {
            card.child(primary)
        };
        let overlay = backdrop(width, height);
        if self.motion && !self.demo {
            overlay.child(card.with_animation(
                format!("agreement-open-{ticket}"),
                Animation::new(std::time::Duration::from_millis(155)).with_easing(motion::smooth),
                move |card, t| card.opacity(0.55 + t * 0.45).top(px(f.y + 6. * (1. - t))),
            ))
        } else {
            overlay.child(card)
        }
    }
}

fn backdrop(width: f32, height: f32) -> Div {
    rect(0., 0., width, height)
        .bg(rgba(0x000000a6))
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
}

// The scroll extent is available after layout, including the first frame and resizes.
fn scroll_indicator(f: &Frame, scroll: ScrollHandle) -> Div {
    let height = f.reader_height();
    rect(f.w - PAD - 10., READER_TOP + 8., 4., height - 16.).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let max = f32::from(scroll.max_offset().y);
                if max <= 0. {
                    return;
                }
                let track = f32::from(bounds.size.height);
                let thumb = (track * height / (height + max)).max(30.).min(track);
                let fraction = (-f32::from(scroll.offset().y) / max).clamp(0., 1.);
                let bar = Bounds::new(
                    point(
                        bounds.origin.x,
                        bounds.origin.y + px(fraction * (track - thumb)),
                    ),
                    size(bounds.size.width, px(thumb)),
                );
                window.paint_quad(fill(bar, rgba(0xffffff66)).corner_radii(px(2.)));
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn agreement_reader_and_controls_fit_window() {
        let reading = Body::Reading {
            title: "Условия".into(),
            url: String::new(),
            paragraphs: vec![Paragraph::Text("Текст".into())],
            number: 1,
            count: 2,
        };
        for (width, height) in [(920., 600.), (1280., 720.), (1902., 1001.)] {
            for body in [&reading, &Body::Loading, &Body::Error("Ошибка")] {
                let f = Frame::new(width, height, body);
                assert!(f.x >= 32. && f.x + f.w <= width - 32.);
                assert!(f.y >= 28. && f.y + f.h <= height - 28.);
                assert!(f.decline() + DECLINE + GAP <= f.primary());
                assert!(f.primary() + BUTTON <= f.w - PAD);
                assert!(f.buttons + 21. <= f.h - 24.);
                match body {
                    Body::Reading { .. } => {
                        assert!(f.reader_height() >= 320.);
                        assert!(READER_TOP + f.reader_height() < f.buttons - 21.);
                        assert!(PAD - 8. + 326. < f.decline());
                        assert!(f.buttons + 21. < f.h - 36.);
                    }
                    Body::Loading => assert!(f.buttons - 21. > 90.),
                    Body::Error(_) => assert!(READER_TOP + 72. < f.buttons - 21.),
                }
            }
        }
    }
}
