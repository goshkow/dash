use super::super::*;
use super::formatting;
use crate::{
    profile::editor::general::{Action, Field, Phase, State},
    view::product_page::lines,
};

const BLUE: u32 = 0x67c1f5;
const WARNING: u32 = 0xffba95;
const SUMMARY_ROWS: usize = 6;
const PREVIEW_HEIGHT: f32 = SUMMARY_ROWS as f32 * 22. + 24.;

fn button(s: &State, action: Action, x: f32, y: f32, cx: &mut Cx) -> Div {
    let (text, width) = match action {
        Action::Review => ("Просмотреть", 144.),
        Action::Reset => ("Сбросить", 112.),
        Action::Reload => ("Обновить", 112.),
        Action::Save => ("Сохранить в Steam", 181.),
        Action::Back => ("Назад", 96.),
    };
    let primary = matches!(action, Action::Review | Action::Save);
    let tile = rect(0., 0., width, 36.)
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(if primary { 0x1977beff } else { 0xffffff16 }))
        .child(font(text, 14., MED, WHITE));
    let base = rect(x, y, width, 36.);
    if matches!(action, Action::Review) && (!s.dirty() || s.address(false).is_none()) {
        return base.child(tile.opacity(0.5));
    }
    let token = s.token;
    base.child(
        tile.id(ElementId::Name(format!("general-{text}").into()))
            .cursor_pointer()
            .hover(move |el| el.bg(rgba(if primary { 0x238edbff } else { 0xffffff29 })))
            .active(|el| el.opacity(0.82))
            .on_click(cx.listener(move |me, _, _, cx| {
                cx.stop_propagation();
                me.general_action(token, action, cx);
            })),
    )
}

fn summary_preview(s: &State, w: f32, y: f32, raw: bool) -> Div {
    let heading = if raw {
        "Текст для отправки в Steam"
    } else {
        "Предпросмотр"
    };
    rect(0., y, w, PREVIEW_HEIGHT + 27.)
        .child(label(0., 9., w, heading, 14., MED, BLUE))
        .child(
            formatting::summary(
                &s.input(Field::Summary).text,
                w,
                PREVIEW_HEIGHT,
                s.token,
                raw,
            )
            .top(px(27.)),
        )
}

fn block(text: &str, y: f32, w: f32, size: f32, color: u32, cx: &Cx) -> (Div, f32) {
    let h = 21. * lines(text, w, size, REG, cx) as f32;
    let content = rect(0., y, w, h)
        .text_size(px(size))
        .line_height(px(21.))
        .text_color(rgb(color))
        .child(text.to_owned());
    (content, h)
}

fn title(field: Field) -> &'static str {
    match field {
        Field::Real => "Настоящее имя",
        Field::Url => "Свой URL",
        Field::Summary => "О себе",
    }
}

fn input(s: &State, field: Field, y: f32, w: f32, cx: &mut Cx) -> (Div, f32) {
    let token = s.token;
    let edit = s.input(field);
    let focused = s.focus == Some(field);
    let height = if field == Field::Summary {
        SUMMARY_ROWS as f32 * 21. + 20.
    } else {
        42.
    };
    let mut group =
        rect(0., y, w, height + 26.).child(label(0., 10., w, title(field), 15., MED, WHITE));
    let content = rect(11., 5., w - 24., height - 12.);
    let content = match field {
        Field::Real => content.child(edit.field("Необязательно", focused, 15.)),
        Field::Url => content.child(edit.field("Короткое имя для ссылки на профиль", focused, 15.)),
        Field::Summary => {
            group = group.child(formatting::toolbar(token, None, w, cx).top(px(25.)));
            content.child(edit.multiline_field("Расскажите о себе", focused, w - 24., SUMMARY_ROWS))
        }
    };
    let top = if field == Field::Summary { 61. } else { 26. };
    let tile = rect(0., top, w, height)
        .id(ElementId::Name(
            format!("general-input-{}", field as usize).into(),
        ))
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
                me.general_cursor(
                    token,
                    field,
                    e.position,
                    e.modifiers.shift,
                    e.click_count > 1,
                );
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |me, e: &MouseMoveEvent, _, cx| {
            if e.pressed_button == Some(MouseButton::Left)
                && me.rt.decorations.editor.general.focus == Some(field)
            {
                me.general_cursor(token, field, e.position, true, false);
                cx.stop_propagation();
                cx.notify();
            }
        }));
    (group.h(px(top + height)).child(tile), height + top)
}

fn review(s: &State, owner: u64, w: f32, cx: &mut Cx) -> (Div, f32) {
    let mut d = rect(0., 0., w, 0.).child(label(
        0.,
        10.,
        w,
        format!("Профиль Steam · {owner}"),
        14.,
        MED,
        BLUE,
    ));
    let mut y = 36.;
    for field in Field::ALL {
        if !s.changed(field) {
            continue;
        }
        if field == Field::Url {
            if let Some(previous) = s.address(true) {
                d = d.child(label(0., y + 10., w, "Текущий адрес", 14., MED, SOFT));
                let (old, h) = block(&previous, y + 24., w, 14., SOFT, cx);
                d = d.child(old);
                y += h + 36.;
            }
        }
        let heading = if field == Field::Url {
            "Новый адрес"
        } else {
            title(field)
        };
        d = d.child(label(0., y + 10., w, heading, 14., MED, SOFT));
        y += 24.;
        let address = (field == Field::Url).then(|| s.address(false)).flatten();
        let text = address.as_deref().unwrap_or(&s.input(field).text);
        if field == Field::Summary && !text.is_empty() {
            d = d.child(summary_preview(s, w, y, false));
            y += PREVIEW_HEIGHT + 44.;
            if text.contains('[') && text.contains(']') {
                d = d.child(summary_preview(s, w, y, true));
                y += PREVIEW_HEIGHT + 44.;
            }
            continue;
        }
        let (value, h) = if text.is_empty() {
            block("Поле будет очищено", y, w, 15., WARNING, cx)
        } else {
            block(text, y, w, 15., WHITE, cx)
        };
        d = d.child(value);
        y += h + 18.;
    }
    if s.saving() {
        d = d.child(label(0., y + 18., w, "Сохраняем в Steam…", 15., MED, BLUE));
    } else if s.demo {
        d = d.child(button(s, Action::Back, 0., y, cx)).child(label(
            108.,
            y + 18.,
            w - 108.,
            "Только предпросмотр",
            14.,
            REG,
            SOFT,
        ));
    } else {
        d = d.child(button(s, Action::Back, 0., y, cx)).child(button(
            s,
            Action::Save,
            w - 181.,
            y,
            cx,
        ));
    }
    (d.h(px(y + 36.)), y + 36.)
}

impl Launcher {
    pub(super) fn general_panel(&self, w: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.decorations.editor.general;
        let mut d = rect(0., 0., w, 0.);
        if matches!(s.phase, Phase::Loading | Phase::Offline) {
            let note = s.notice.unwrap_or("Загрузка данных Steam…");
            let (message, h) = block(note, 0., w, 15., SOFT, cx);
            d = d.child(message);
            if s.phase == Phase::Offline {
                d = d.child(button(s, Action::Reload, 0., h + 12., cx));
            }
            return (d.h(px(h + 48.)), h + 48.);
        }
        if matches!(s.phase, Phase::Review | Phase::Saving) {
            return review(s, self.rt.steam.id.unwrap_or_default(), w, cx);
        }
        let mut y = 0.;
        for field in Field::ALL {
            let (form, h) = input(s, field, y, w, cx);
            d = d.child(form);
            y += h;
            if field == Field::Url {
                let address = s.address(false);
                let (note, h) = block(
                    address
                        .as_deref()
                        .unwrap_or("Используйте латинские буквы, цифры, дефис или подчёркивание."),
                    y + 5.,
                    w,
                    14.,
                    if address.is_some() { BLUE } else { WARNING },
                    cx,
                );
                d = d.child(note);
                y += h + 5.;
            }
            y += 18.;
        }
        d = d.child(summary_preview(s, w, y, false));
        y += PREVIEW_HEIGHT + 44.;
        if let Some(note) = s.notice {
            let (message, h) = block(note, y, w, 14., SOFT, cx);
            d = d.child(message);
            y += h + 12.;
        }
        d = d.child(button(s, Action::Review, 0., y, cx));
        if s.dirty() {
            d = d.child(button(s, Action::Reset, 152., y, cx));
        } else if !s.demo {
            d = d.child(button(s, Action::Reload, 152., y, cx));
        }
        (d.h(px(y + 36.)), y + 36.)
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::{Cx, Launcher, Phase, P, PREVIEW_HEIGHT};
    use crate::profile::editor::Tab;
    use gpui::{AppContext, KeyDownEvent, Keystroke, TestAppContext};

    #[gpui::test]
    fn summary_draft_controls_stay_put_when_the_preview_changes(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, cx| {
            a.rt = crate::runtime::Runtime::preview();
            a.demo = true;
            a.rt.steam.id = Some(0x0110_0001_0000_0003);
            a.goto(P::Showcase);
            a.begin_steam_editor(false, Tab::General, cx);
            let key = |name| KeyDownEvent {
                keystroke: Keystroke::parse(name).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            let heights =
                |a: &Launcher, cx: &mut Cx| [360., 690.].map(|w| a.general_panel(w, cx).1);
            let initial = heights(a, cx);
            for name in ["shift-tab", "ctrl-a", "enter", "ctrl-b"] {
                assert!(a.steam_editor_key(&key(name), cx));
                assert_eq!(heights(a, cx), initial);
            }
            assert!(a.steam_editor_key(&key("ctrl-enter"), cx));
            assert!(a.rt.decorations.editor.general.phase == Phase::Review);
            assert!(heights(a, cx).iter().all(|h| *h >= 2. * PREVIEW_HEIGHT));
            assert!(a.steam_editor_key(&key("escape"), cx));
            assert_eq!(heights(a, cx), initial);
        });
    }
}
