//! Edit the draft in place. Keep the centre of the wallpaper preview clear.
use super::*;
use crate::couch::hub::Editor as HubDraft;
use gpui::{Animation, AnimationExt};

const PER_PAGE: usize = 4;

fn tabs(w: f32, s: f32, themes: bool, cx: &mut Cx) -> Div {
    let mut bar = rect(w * 0.5 - 144. * s, 20. * s, 288. * s, 48. * s)
        .rounded_full()
        .bg(rgba(0xffffff1c));
    for (i, title) in ["Виджеты", "Фоны"].into_iter().enumerate() {
        let selected = themes == (i == 1);
        let item = rect((4. + i as f32 * 140.) * s, 4. * s, 140. * s, 40. * s)
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .when(selected, |d| d.bg(rgb(WHITE)))
            .child(font(
                title,
                18. * s,
                MED,
                if selected { NIGHT } else { WHITE },
            ));
        bar = if selected {
            bar.child(item)
        } else {
            bar.child(control("hub-editor-tab", item, Press::Button(Pad::X), cx))
        };
    }
    bar
}

fn step_keys(draft: &HubDraft, s: f32, hints: Hints, cx: &mut Cx) -> Div {
    let (keys, title, at, len) = if draft.themes {
        (
            [Pad::LT, Pad::RT],
            "Страницы",
            draft.wall,
            draft.walls.len(),
        )
    } else {
        ([Pad::LB, Pad::RB], "Переместить", draft.at, draft.count)
    };
    let mut pair = row().gap(px(9. * s));
    for (key, enabled) in keys.into_iter().zip([at > 0, at + 1 < len]) {
        let button = cap(key, hints, s, false);
        pair = if enabled {
            pair.child(control(
                format!("hub-step-{key:?}"),
                button,
                Press::Button(key),
                cx,
            ))
        } else {
            pair.child(button.opacity(0.35))
        };
    }
    pair.child(font(title, 17. * s, MED, WHITE))
}

fn editor_actions(draft: &HubDraft, picking: bool, s: f32, hints: Hints, cx: &mut Cx) -> Div {
    if picking {
        return font("Подготовка снимка…", 18. * s, MED, ICE);
    }
    let active = draft.at < draft.count;
    let (caption, steps) = if draft.themes {
        let browse = draft
            .walls
            .get(draft.wall)
            .is_some_and(|c| c.art == Wall::Browse);
        (
            if browse {
                "Выбрать файл"
            } else {
                "Применить"
            },
            draft.walls.len() > PER_PAGE,
        )
    } else if active && draft.count == 1 {
        return font("Оставьте хотя бы один виджет", 17. * s, MED, ICE);
    } else {
        (
            if active {
                "Убрать"
            } else {
                "Добавить"
            },
            active,
        )
    };
    row()
        .gap(px(28. * s))
        .child(hint(Pad::A, caption, hints, s, true, cx))
        .when(steps, |r| r.child(step_keys(draft, s, hints, cx)))
}

fn hidden_tile(widget: Widget, w: f32, h: f32, s: f32, focused: bool) -> Div {
    let color = if focused { WHITE } else { SILVER };
    rect(0., 0., w, h)
        .rounded(px(18. * s))
        .bg(rgba(if focused { 0x273446df } else { 0x0d121d96 }))
        .border_1()
        .border_color(rgba(0xffffff32))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12. * s))
        .child(icon(widget.icon(), 33. * s, color))
        .child(font(widget.title(), 18. * s, MED, color))
}

impl Launcher {
    pub(super) fn hub_editor(&self, l: Layout, cx: &mut Cx) -> Div {
        let Some(editor) = self.rt.couch.hub.editor.as_ref() else {
            return div();
        };
        let themes = editor.themes;
        let s = l.scale.min(l.h / 800.).min(l.w / 1380.);
        let width = 1188. * s;
        let x = (l.w - width) * 0.5;
        let gap = 24. * s;
        let mut view = rect(0., 0., l.w, l.h)
            .occlude()
            .overflow_hidden()
            .child(fade(l.w, l.h, 180., 0x080c16bb, 0x080c1600, 0.28))
            .child(fade(
                l.w,
                l.h,
                0.,
                0x060811f8,
                0x06081100,
                if themes { 0.57 } else { 0.25 },
            ));
        let page = editor.wall / PER_PAGE;
        let summary = if themes {
            format!(
                "Страница {} из {}",
                page + 1,
                editor.walls.len().div_ceil(PER_PAGE).max(1)
            )
        } else {
            format!("На экране {} из {}", editor.count, editor.items.len())
        };
        view = view.child(
            rect(x, 0., width, 88. * s)
                .child(label(
                    0.,
                    44. * s,
                    404. * s,
                    "Настроить Дом",
                    30. * s,
                    MED,
                    WHITE,
                ))
                .child(tabs(width, s, themes, cx))
                .child(
                    label(
                        width - 404. * s,
                        44. * s,
                        404. * s,
                        summary,
                        18. * s,
                        MED,
                        SILVER,
                    )
                    .text_right(),
                ),
        );
        let hints = self.couch_hints();
        let local = editor_actions(
            editor,
            self.rt.couch.hub.photo_ticket.is_some(),
            s,
            hints,
            cx,
        );
        let mut area = rect(x, 0., width, l.h);
        if themes {
            let w = (width - 3. * gap) / 4.;
            let h = w * 9. / 16.;
            let top = l.h - h - 128. * s;
            let first = page * PER_PAGE;
            for (i, choice) in editor.walls.iter().enumerate().skip(first).take(PER_PAGE) {
                let focus = i == editor.wall;
                let thumb = if matches!(choice.art, Wall::Browse) {
                    rect(0., 0., w, h)
                        .rounded(px(16. * s))
                        .bg(rgba(0x243246de))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("camera", 40. * s, ICE))
                } else {
                    self.hub_wall(&choice.art, w, h, 16. * s)
                };
                let mut slot = rect((i - first) as f32 * (w + gap), top, w, h + 40. * s)
                    .when(focus, |r| r.child(glow(w, h, 16. * s, s)))
                    .child(thumb)
                    .child(label(
                        0.,
                        h + 25. * s,
                        w,
                        choice.title.clone(),
                        17. * s,
                        MED,
                        if focus { WHITE } else { SILVER },
                    ));
                if i == editor.applied {
                    slot = slot.child(
                        rect(w - 43. * s, 12. * s, 31. * s, 31. * s)
                            .rounded_full()
                            .bg(rgb(WHITE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("check", 20. * s, NIGHT)),
                    );
                }
                area = area.child(self.hub_click(slot, i, cx));
            }
        } else {
            let w = (width - 2. * gap) / 3.;
            let h = 192. * s;
            let top = (l.h - h * 3. - gap * 2.) * 0.5;
            for (i, &widget) in editor.items.iter().enumerate() {
                let active = i < editor.count;
                let focus = i == editor.at;
                let card = if active {
                    self.hub_tile(widget, w, h, s, focus, cx)
                } else {
                    hidden_tile(widget, w, h, s, focus)
                };
                // Straddle the rim to leave the widget's own counters unobstructed.
                let badge = rect(w - 34. * s, -13. * s, 29. * s, 29. * s)
                    .rounded_full()
                    .bg(rgb(if focus {
                        WHITE
                    } else if active {
                        ICE
                    } else {
                        0x343d4c
                    }))
                    .flex()
                    .items_center()
                    .justify_center();
                let badge = if active {
                    badge.child(font((i + 1).to_string(), 16. * s, BOLD, NIGHT))
                } else {
                    badge.child(icon("plus", 17. * s, if focus { NIGHT } else { WHITE }))
                };
                let slot = rect(
                    (i % 3) as f32 * (w + gap),
                    top + (i / 3) as f32 * (h + gap),
                    w,
                    h,
                )
                .when(focus, |r| r.child(glow(w, h, 18. * s, s)))
                .child(card)
                .child(badge);
                area = area.child(self.hub_click(slot, i, cx));
            }
        }
        view = if self.motion && !self.demo {
            view.child(area.with_animation(
                format!("hub-editor-{themes}-{page}"),
                Animation::new(std::time::Duration::from_millis(180)).with_easing(motion::smooth),
                move |node, t| node.top(px((1. - t) * 11. * s)).opacity(0.35 + t * 0.65),
            ))
        } else {
            view.child(area)
        };
        let actions = row()
            .gap(px(28. * s))
            .child(hint(
                Pad::X,
                if themes { "Виджеты" } else { "Фоны" },
                hints,
                s,
                false,
                cx,
            ))
            .child(hint(Pad::Y, "Сохранить", hints, s, false, cx))
            .child(hint(
                Pad::B,
                if themes { "Назад" } else { "Отмена" },
                hints,
                s,
                false,
                cx,
            ));
        view.child(
            rect(x, l.h - 84. * s, width, 84. * s)
                .flex()
                .items_center()
                .justify_between()
                .child(local)
                .child(actions),
        )
    }
}
