use super::browser::Action;
use super::*;

fn text(value: &str, size: f32, color: u32) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_none()
        .text_size(px(size))
        .line_height(px((size * 1.42).ceil()))
        .text_color(rgb(color))
        .child(value.to_owned())
}

fn fact(label: &'static str, value: String) -> Div {
    row()
        .w_full()
        .flex_none()
        .h(px(38.))
        .gap(px(8.))
        .border_t_1()
        .border_color(rgb(BORDER))
        .child(small(label).flex_1().min_w_0())
        .child(title(value, 14., WHITE))
}

impl Browser {
    pub(super) fn search(&self, count: usize, cx: &Context<Panel>) -> Div {
        let filled = !self.editor.text.is_empty();
        row()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .h(px(34.))
            .pl(px(10.))
            .pr(px(6.))
            .border_1()
            .border_color(rgb(if self.focused { ACCENT } else { BORDER }))
            .rounded(px(9.))
            .bg(rgb(SURFACE))
            .cursor_text()
            .child(icon("search", 15.).text_color(rgb(DIM)))
            .child(div().flex_1().min_w_0().h(px(30.)).child(self.editor.field(
                "Название или условие",
                self.focused,
                14.,
            )))
            .when(!filled && !self.focused, |d| {
                d.child(small("Ctrl F").pr(px(4.)))
            })
            .when(filled, |d| {
                d.child(small(count.to_string()).flex_none()).child(button(
                    "reset-award-query",
                    row().justify_center().size(px(24.)).child(icon("x", 14.)),
                    self.intent(Action::Clear),
                    cx,
                ))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|panel, event: &MouseDownEvent, _, cx| {
                    panel.achievements.focused = true;
                    panel
                        .achievements
                        .editor
                        .place(event.position.x, event.modifiers.shift);
                    cx.notify();
                }),
            )
            .when(self.focused, |d| {
                d.on_mouse_down_out(cx.listener(|panel, _, _, cx| {
                    panel.achievements.focused = false;
                    cx.notify();
                }))
            })
    }

    pub(super) fn detail(
        &self,
        app: &Launcher,
        i: usize,
        order: &[usize],
        position: usize,
        store: Store,
        cx: &Context<Panel>,
    ) -> Div {
        let n = order[position];
        let award = &app.active_awards(i)[n];
        let item = visible_entry(award, app, i, n, store);
        let mut toolbar = row()
            .w_full()
            .flex_none()
            .gap(px(6.))
            .child(chip("back", "К списку", self.intent(Action::Back), cx))
            .child(div().flex_1())
            .child(small(format!("{} из {}", position + 1, order.len())).pr(px(4.)));
        for (dir, enabled, step) in [
            ("left", position > 0, -1),
            ("right", position + 1 < order.len(), 1),
        ] {
            let body = row()
                .size(px(34.))
                .justify_center()
                .bg(rgb(SURFACE))
                .rounded(px(9.))
                .child(icon(dir, 16.));
            toolbar = if enabled {
                toolbar.child(button(dir, body, self.intent(Action::Step(step)), cx))
            } else {
                toolbar.child(body.opacity(0.35))
            };
        }
        let head = row()
            .w_full()
            .flex_none()
            .gap(px(14.))
            .child(badge(item.badge, award.earned, 72.))
            .child(
                column()
                    .flex_1()
                    .gap(px(4.))
                    .child(title(
                        if award.earned {
                            "Получено"
                        } else {
                            "Не получено"
                        },
                        13.,
                        if award.earned { GREEN } else { ACCENT },
                    ))
                    .child(text(item.name, 19., WHITE).font_weight(FontWeight::BOLD)),
            );
        let mut card = column()
            .flex_none()
            .w_full()
            .p(px(15.))
            .gap(px(13.))
            .rounded(px(12.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .child(head);
        if !item.detail.is_empty() {
            card = card.child(text(item.detail, 15., SOFT));
        }
        if !award_secret(award) {
            let mut stats = column().w_full().flex_none();
            if award.earned {
                if let Some(time) = app.active_award_time(i, n).and_then(award_unlocked) {
                    stats = stats.child(fact("Дата получения", time));
                }
            }
            if let Some(rarity) = award.percent.and_then(award_rarity) {
                stats = stats.child(fact("Получили", rarity));
            }
            if let Some(xp) = app.epic_xp(i, n).filter(|_| store == Store::Epic) {
                stats = stats.child(fact("Опыт Epic Games", format!("{xp} XP")));
            }
            card = card.child(stats);
        }
        let reader = column()
            .flex_1()
            .w_full()
            .pb(px(6.))
            .id("award-details")
            .overflow_y_scroll()
            .track_scroll(self.reader.as_ref().expect("reconciled reader"))
            .child(card);
        column()
            .w_full()
            .flex_1()
            .gap(px(10.))
            .child(toolbar)
            .child(reader)
    }
}
