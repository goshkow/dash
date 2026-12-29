use super::super::formatting;
use super::*;
use crate::view::product_page::lines;

const PREVIEW_HEIGHT: f32 = 6. * 22. + 24.;

fn text_id(stamp: u64, key: Key, slot: usize, review: bool) -> String {
    format!("custom-text-{stamp}-{}-{}-{slot}-{review}", key.0, key.1)
}

pub(super) fn section(s: &State, slot: usize, copy: [&str; 2], w: f32, cx: &mut Cx) -> (Div, f32) {
    let key = s.draft.order[slot];
    let review = s.phase == Phase::Review;
    let id = text_id(s.token, key, slot, review);
    let mut tile = rect(0., 0., w, 0.).rounded(px(4.)).bg(rgba(0x101822e5));
    let mut y = 12.;
    if let Some(t) = s.writing.as_ref().filter(|t| t.key == key) {
        let stamp = s.token;
        for (i, title) in ["Заголовок", "Текст витрины"].into_iter().enumerate()
        {
            let focused = i == t.focus;
            let height = if i == 0 { 44. } else { 146. };
            let content = rect(10., 5., w - 46., height - 12.);
            let editor = &t.inputs[i];
            let content = if i == 0 {
                content.child(editor.field("Введите заголовок", focused, 15.))
            } else {
                content.child(editor.multiline_field("Напишите о себе", focused, w - 46., 6))
            };
            tile = tile.child(label(12., y + 9., w - 24., title, 14., MED, SOFT));
            if i == 1 {
                tile = tile.child(
                    formatting::toolbar(stamp, Some(t.key), w - 24., cx)
                        .left(px(12.))
                        .top(px(y + 24.)),
                );
                y += 36.;
            }
            let field = rect(12., y + 24., w - 24., height)
                .id(format!("{id}-field-{i}"))
                .rounded(px(4.))
                .bg(rgba(0x040a1199))
                .border_1()
                .border_color(rgba(if focused { 0x67c1f5cc } else { 0xffffff26 }))
                .overflow_hidden()
                .cursor_text()
                .child(content)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |me, e: &MouseDownEvent, _, cx| {
                        me.exhibit_cursor(
                            stamp,
                            i,
                            e.position,
                            e.modifiers.shift,
                            e.click_count > 1,
                        );
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |me, e: &MouseMoveEvent, _, cx| {
                    if focused && e.pressed_button == Some(MouseButton::Left) {
                        me.exhibit_cursor(stamp, i, e.position, true, false);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            tile = tile.child(field);
            y += 38. + height;
        }
        if t.warning {
            let message = "Изменение не принято. Проверьте длину и символы.";
            let n = lines(message, w - 24., 14., REG, cx).max(1);
            tile = tile.child(
                paragraph(message, w - 24., 14., 20., n, 0xffba95)
                    .left(px(12.))
                    .top(px(y)),
            );
            y += n as f32 * 20. + 10.;
        }
        tile = tile.child(button(12., y, 108., "Готово", Action::Write(t.key), s, cx));
        y += 52.;
    }
    for raw in [true, false] {
        if raw && !(review && copy[1].contains('[') && copy[1].contains(']')) {
            continue;
        }
        let heading = if raw {
            "Текст для отправки в Steam"
        } else {
            "Предпросмотр текста"
        };
        tile = tile.child(label(12., y + 9., w - 24., heading, 13., MED, BLUE));
        y += 27.;
        let preview = formatting::preview(
            if copy[1].is_empty() {
                "Пусто"
            } else {
                copy[1]
            },
            w - 24.,
            PREVIEW_HEIGHT,
            format!("{id}-preview-{raw}"),
            raw,
            (!raw).then_some(copy[0]),
        );
        tile = tile.child(preview.left(px(12.)).top(px(y)));
        y += PREVIEW_HEIGHT + 12.;
    }
    (tile.h(px(y)), y)
}

#[cfg(test)]
mod tests {
    use super::{section, text_id, Key, Launcher, Phase, State};
    use gpui::{AppContext, TestAppContext};

    #[test]
    fn scroll_positions_are_scoped_to_purchase_slot_and_phase() {
        let tag = text_id(5, Key(8, 41), 2, true);
        assert_ne!(tag, text_id(5, Key(8, 42), 2, true));
        assert_ne!(tag, text_id(5, Key(8, 41), 3, true));
        assert_ne!(tag, text_id(5, Key(8, 41), 2, false));
        assert_ne!(tag, text_id(6, Key(8, 41), 2, true));
    }

    #[gpui::test]
    fn repeated_review_previews_keep_their_height_for_long_titles_and_notes(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |_, cx| {
            let mut s = State::default();
            s.draft.order = vec![Key(8, 0), Key(8, 94)];
            s.phase = Phase::Review;
            let title = "Заголовок ".repeat(20);
            let body = "[b]Игра[/b]\n".repeat(700) + "[spoiler]секрет[/spoiler]Финал";
            for w in [360., 690.] {
                let short = section(&s, 0, ["Имя", "[b]Текст[/b]"], w, cx).1;
                let long = section(&s, 1, [&title, &body], w, cx).1;
                assert_eq!(long, short);
                assert!(long >= 2. * super::PREVIEW_HEIGHT);
            }
        });
    }
}
