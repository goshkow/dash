use super::*;
use crate::couch::launch::Panel;
use crate::install::play::Draft;

pub(super) fn keyboard(l: Layout, sheet: &Sheet, d: &Draft, hints: Hints, cx: &mut Cx) -> Div {
    let s = l.scale.min((l.w - 2. * l.pad) / 856.).min(l.h / 638.);
    let w = 856. * s;
    let pad = 30. * s;
    let inner = w - pad * 2.;
    let top = 202. * s;
    let pitch = 63. * s;
    let h = top + pitch * (Panel::ROWS + 1) as f32 + 77. * s;
    let ticket = sheet.id;
    let mut panel = rect((l.w - w) * 0.5, (l.h - h) * 0.5, w, h)
        .rounded(px(24. * s))
        .bg(rgb(0x1b1e25))
        .border_1()
        .border_color(rgba(0xffffff29))
        .child(label(
            pad,
            43. * s,
            inner,
            sheet.title.clone(),
            28. * s,
            BOLD,
            WHITE,
        ))
        .child(label(
            pad,
            78. * s,
            inner,
            sheet.note.clone(),
            17. * s,
            MED,
            SILVER,
        ))
        .child(
            rect(pad, 107. * s, inner, 51. * s)
                .rounded(px(12. * s))
                .border_1()
                .border_color(rgba(0xa6c8ff99))
                .bg(rgb(0x0e121a))
                .px(px(15. * s))
                .child(d.editor.field(
                    if d.local_file.is_some() {
                        "Например, -windowed -w 1920 -h 1080"
                    } else {
                        "Например, -novid +fps_max 120"
                    },
                    true,
                    20. * s,
                ))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |app, e: &gpui::MouseDownEvent, _, cx| {
                        if let Some(p) = app
                            .rt
                            .couch
                            .sheet
                            .as_mut()
                            .filter(|s| s.id == ticket)
                            .and_then(|s| s.launch.as_mut())
                            .filter(|p| p.typing())
                        {
                            if e.click_count > 1 {
                                p.draft.editor.select_all();
                            } else {
                                p.draft.editor.place(e.position.x, e.modifiers.shift);
                            }
                            cx.notify();
                        }
                    }),
                ),
        )
        .child(label(
            pad + 3. * s,
            178. * s,
            inner - 100. * s,
            d.hint
                .unwrap_or("После ввода сохраните изменения в свойствах игры"),
            16. * s,
            MED,
            if d.hint.is_some() { 0xffc28c } else { SILVER },
        ))
        .child(
            label(
                pad + inner - 100. * s,
                178. * s,
                96. * s,
                format!(
                    "{} / {}",
                    d.editor.text.chars().count(),
                    crate::install::options::MAX
                ),
                16. * s,
                MED,
                SILVER,
            )
            .text_right(),
        );
    for (n, (_, name, _)) in sheet.choices.iter().enumerate() {
        let control_row = n >= Panel::COLS * Panel::ROWS;
        let (row, column, count) = if control_row {
            (Panel::ROWS, n - Panel::COLS * Panel::ROWS, Panel::BUTTONS)
        } else {
            (n / Panel::COLS, n % Panel::COLS, Panel::COLS)
        };
        let dx = (inner + 8. * s) / count as f32;
        let bounds = [
            pad + column as f32 * dx,
            top + row as f32 * pitch,
            dx - 8. * s,
            pitch - 8. * s,
        ];
        panel = panel.child(control(
            format!("tv-launch-{}-{n}", sheet.id),
            letter_key(bounds, s, name.clone(), sheet.selected == n),
            Press::Sheet(sheet.id, Some(n)),
            cx,
        ));
    }
    let mut footer = rect(pad, h - 59. * s, inner, 40. * s)
        .flex()
        .items_center()
        .justify_end()
        .gap(px(28. * s));
    let cues: &[(Pad, &str)] = if hints == Hints::Keyboard {
        &[(Pad::A, "Готово"), (Pad::B, "Отмена")]
    } else {
        &[
            (Pad::LB, "Влево"),
            (Pad::RB, "Вправо"),
            (Pad::X, "Стереть"),
            (Pad::Y, "Пробел"),
            (Pad::B, "Отмена"),
        ]
    };
    for &(button, text) in cues {
        let node = row()
            .gap(px(9. * s))
            .child(cap(button, hints, s, false))
            .child(font(text, 17. * s, MED, WHITE));
        if button == Pad::B {
            footer = footer.child(control(
                format!("tv-launch-cancel-{}", sheet.id),
                node,
                Press::Sheet(sheet.id, None),
                cx,
            ));
        } else if button == Pad::A {
            footer = footer.child(control(
                format!("tv-launch-accept-{}", sheet.id),
                node,
                Press::Sheet(sheet.id, Some(sheet.choices.len() - 1)),
                cx,
            ));
        } else {
            footer = footer.child(node);
        }
    }
    let painted = sheet.on_paint(0, sheet.choices.len());
    rect(0., 0., l.w, l.h)
        .bg(rgba(0x05070abe))
        .occlude()
        .child(panel.child(footer))
        .child(
            canvas(|_, _, _| (), move |_, _, _, _| painted())
                .absolute()
                .size(px(1.)),
        )
}

pub(super) fn arguments(d: &Draft, x: f32, y: f32, w: f32, s: f32) -> (Div, f32) {
    let value = if d.editor.text.is_empty() {
        "Не заданы"
    } else {
        d.editor.text.as_str()
    };
    let (note, color) = if let Some(error) = d.validation().filter(|_| !d.waiting).or(d.hint) {
        (Some(error), 0xffc28c)
    } else if d.waiting {
        (Some("Проверяем доступные варианты запуска…"), SILVER)
    } else if d.local_file.is_none() && d.choices.is_empty() {
        (Some("Вариант запуска   ·   По умолчанию"), SILVER)
    } else {
        (None, SILVER)
    };
    let cols = ((w / s - 36.) / 10.).max(1.) as usize;
    let lines = value.chars().count().div_ceil(cols).clamp(1, 6);
    let h = (47. + lines as f32 * 24.) * s;
    let mut args = rect(x, y, w, h)
        .rounded(px(12. * s))
        .bg(rgb(0x12151c))
        .child(label(
            17. * s,
            20. * s,
            w - 34. * s,
            "Дополнительные параметры",
            15. * s,
            MED,
            SILVER,
        ))
        .child(
            rect(17. * s, 34. * s, w - 34. * s, lines as f32 * 24. * s)
                .overflow_hidden()
                .line_height(px(24. * s))
                .text_size(px(18. * s))
                .text_color(rgb(WHITE))
                .line_clamp(lines)
                .child(value.to_owned()),
        );
    if let Some(text) = note {
        args = args.child(label(
            3. * s,
            h + 18. * s,
            w - 6. * s,
            text,
            16. * s,
            MED,
            color,
        ));
    }
    (args, h + if note.is_some() { 41. } else { 12. } * s)
}
