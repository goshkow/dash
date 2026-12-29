use super::*;

pub(super) fn play_badge(w: f32, h: f32, side: f32) -> Div {
    rect((w - side) * 0.5, (h - side) * 0.5, side, side)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgba(0x090d14d9))
        .border_1()
        .border_color(rgba(0xffffff74))
        .child(icon("play", side * 0.45, WHITE))
}

fn timestamp(t: f64) -> String {
    let seconds = t.max(0.) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn seek_bar(ticket: u64, x: f32, y: f32, w: f32, s: f32, fraction: f64, cx: &mut Cx) -> Button {
    let done = w * fraction.clamp(0., 1.) as f32;
    let bounds = Rc::new(std::cell::Cell::new(None));
    let painted = bounds.clone();
    rect(x, y, w, 26. * s)
        .id(ElementId::Name(format!("tv-trailer-seek-{ticket}").into()))
        .cursor_pointer()
        .child(
            rect(0., 10. * s, w, 5. * s)
                .rounded_full()
                .bg(rgba(0xffffff37)),
        )
        .child(rect(0., 10. * s, done, 5. * s).rounded_full().bg(rgb(ICE)))
        .child(
            rect(done - 6. * s, 6.5 * s, 12. * s, 12. * s)
                .rounded_full()
                .bg(rgb(WHITE)),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |b, _, _, _| {
                    painted.set(Some((f32::from(b.origin.x), f32::from(b.size.width))))
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if let Some((origin, width)) = bounds.get().filter(|(_, width)| *width > 0.) {
                    app.couch_seek(
                        ticket,
                        f64::from((f32::from(event.position.x) - origin) / width),
                        cx,
                    );
                }
            }),
        )
}

impl Launcher {
    pub(super) fn couch_trailer_view(
        &self,
        l: Layout,
        card: &ProductCard,
        ticket: u64,
        cx: &mut Cx,
    ) -> Div {
        let player = &self.rt.video;
        let hints = self.couch_hints();
        let s = l.scale.min(l.w / 1300.).min(l.h / 750.);
        let width = l.w - l.pad * 2.;
        let height = l.h - 116. * s;
        let error = player.error;
        let playing = player.playing;
        let mut stage = rect(0., 0., l.w, height)
            .overflow_hidden()
            .bg(rgb(0x050608));
        if let Some(frame) = &player.frame {
            stage = stage.child(
                img(frame.clone())
                    .w(px(l.w))
                    .h(px(height))
                    .object_fit(ObjectFit::Contain),
            );
        } else if let Some(&shot) = card.shots.get(card.current) {
            stage = stage.child(couch_photo(shot, l.w, height, 0.));
        }
        if !playing || player.buffering || error.is_some() {
            let title = card
                .trailer()
                .and_then(|n| self.product_details(card.index)?.media.get(n))
                .map(|m| m.title.trim())
                .filter(|t| !t.is_empty())
                .unwrap_or("Трейлер");
            stage = stage
                .child(fade(l.w, height, 180., 0x070b13db, 0x070b1300, 0.27))
                .child(label(
                    l.pad,
                    44. * s,
                    width,
                    format!("{}   ·   {title}", self.games[card.index].title),
                    20. * s,
                    MED,
                    WHITE,
                ));
            if let Some(status) = error.or(player.buffering.then_some("Загружаем трейлер…"))
            {
                stage = stage.child(
                    rect(0., 0., l.w, height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            row()
                                .rounded_full()
                                .bg(rgba(0x080b11e8))
                                .px(px(27. * s))
                                .h(px(58. * s))
                                .child(font(status, 21. * s, MED, WHITE)),
                        ),
                );
            } else {
                stage = stage.child(play_badge(l.w, height, 74. * s));
            }
        }
        let mut view = rect(0., 0., l.w, l.h)
            .bg(rgb(NIGHT))
            .overflow_hidden()
            .child(control(
                format!("tv-trailer-frame-{ticket}"),
                stage,
                Press::Trailer(ticket, Pad::A),
                cx,
            ));
        let button = |key: Pad, node: Div, cx: &mut Cx| {
            control(
                format!("tv-trailer-{ticket}-{key:?}"),
                node,
                Press::Trailer(ticket, key),
                cx,
            )
        };
        let mut nav = row().gap(px(14. * s));
        if error.is_none() {
            let seekable = player.duration.is_finite() && player.duration > 0.;
            if seekable {
                view = view.child(seek_bar(
                    ticket,
                    l.pad,
                    height + 5. * s,
                    width,
                    s,
                    player.elapsed / player.duration,
                    cx,
                ));
                nav = nav
                    .child(button(Pad::LT, cap(Pad::LT, hints, s, false), cx))
                    .child(font("10 с", 17. * s, MED, SILVER))
                    .child(button(Pad::RT, cap(Pad::RT, hints, s, false), cx))
                    .child(
                        font(
                            format!(
                                "{} / {}",
                                timestamp(player.elapsed),
                                timestamp(player.duration)
                            ),
                            18. * s,
                            MED,
                            WHITE,
                        )
                        .ml(px(12. * s)),
                    );
            }
        }
        let action = if error.is_some() {
            "Повторить"
        } else if playing {
            "Пауза"
        } else if player.duration > 0. && player.elapsed >= player.duration {
            "Сначала"
        } else {
            "Продолжить"
        };
        let mut actions = row().gap(px(32. * s)).child(button(
            Pad::A,
            hint_node(Pad::A, action, hints, s, true),
            cx,
        ));
        if error.is_none() {
            let (glyph, name) = if player.muted {
                ("volume-off", "Включить звук")
            } else {
                ("volume", "Выключить звук")
            };
            actions = actions.child(button(
                Pad::X,
                row()
                    .gap(px(10. * s))
                    .child(cap(Pad::X, hints, s, false))
                    .child(icon(glyph, 18. * s, WHITE))
                    .child(font(name, 17. * s, MED, WHITE)),
                cx,
            ));
        }
        actions = actions.child(button(
            Pad::B,
            hint_node(Pad::B, "Назад", hints, s, false),
            cx,
        ));
        view.child(
            rect(l.pad, height + 32. * s, width, 64. * s)
                .flex()
                .items_center()
                .justify_between()
                .child(nav)
                .child(actions),
        )
    }
}
