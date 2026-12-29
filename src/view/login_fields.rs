use super::*;
use crate::messenger::Editor;
use zeroize::Zeroizing;

const MASK: &str = "•";
const CODE_LEN: usize = 5;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Field {
    #[default]
    Name,
    Password,
    Code,
}

#[derive(Default)]
pub(crate) struct Fields {
    focused: Field,
    editors: [Editor; 3],
    password: Zeroizing<String>,
    code: Zeroizing<String>,
}

impl Fields {
    pub(crate) fn focus(&mut self, field: Field) {
        self.focused = field;
    }

    pub(crate) fn focused(&self) -> Field {
        self.focused
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn take_credentials(&mut self) -> Option<(String, String)> {
        let name = self.editors[Field::Name as usize].text.trim();
        if name.is_empty() || name.chars().any(char::is_whitespace) || self.password.is_empty() {
            return None;
        }
        let name = name.to_owned();
        self.editors[Field::Password as usize] = Editor::default();
        Some((name, std::mem::take(&mut *self.password)))
    }

    pub(crate) fn take_code(&mut self) -> Option<String> {
        if self.code.len() != CODE_LEN {
            return None;
        }
        self.editors[Field::Code as usize] = Editor::default();
        Some(std::mem::take(&mut *self.code))
    }

    fn replace(&mut self, input: &str) -> bool {
        // Reject the whole edit instead of silently changing a pasted password.
        if input
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            return false;
        }
        let editor = &mut self.editors[self.focused as usize];
        let (secret, limit) = match self.focused {
            Field::Name => return editor.replace(input, 64),
            Field::Password => (&mut self.password, 256),
            Field::Code if input.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                (&mut self.code, CODE_LEN)
            }
            Field::Code => return false,
        };
        // Only bullets enter the shared editor and GPUI's shaped text cache.
        // Each bullet corresponds to one Unicode scalar in the secret.
        let offset = |i| {
            secret
                .char_indices()
                .nth(i / MASK.len())
                .map_or(secret.len(), |(n, _)| n)
        };
        let range = editor.range();
        let start = offset(range.start);
        let end = offset(range.end);
        let len = secret.len() - (end - start) + input.len();
        if len > limit {
            return false;
        }
        // Replacing a selection in place could leave deleted bytes in spare capacity.
        let mut next = Zeroizing::new(String::with_capacity(len));
        next.push_str(&secret[..start]);
        next.push_str(input);
        next.push_str(&secret[end..]);
        if self.focused == Field::Code {
            next.make_ascii_uppercase();
        }
        if !editor.replace(&MASK.repeat(input.chars().count()), limit) {
            return false;
        }
        *secret = next;
        true
    }

    pub(crate) fn key(&mut self, event: &KeyDownEvent, cx: &mut Cx) -> bool {
        let key = &event.keystroke;
        let name = key.key.as_str();
        let ctrl = key.modifiers.control && !key.modifiers.alt;
        let editor = &mut self.editors[self.focused as usize];
        match name {
            "a" if ctrl => {
                editor.select_all();
                true
            }
            "left" | "right" | "home" | "end" => editor.edit(key, 0, cx),
            "backspace" | "delete" => {
                if editor.range().is_empty() {
                    editor.go(editor.adjacent(name == "delete", ctrl), true);
                }
                self.replace("")
            }
            "v" | "insert"
                if (ctrl && name == "v") || (key.modifiers.shift && name == "insert") =>
            {
                let Some(item) = cx.read_from_clipboard() else {
                    return false;
                };
                let text = item.into_entries().find_map(|entry| match entry {
                    ClipboardEntry::String(s) => Some(Zeroizing::new(s.into_text())),
                    _ => None,
                });
                text.is_some_and(|s| !s.is_empty() && self.replace(&s))
            }
            _ if key.modifiers.platform
                || ctrl
                || (key.modifiers.alt && !event.prefer_character_input) =>
            {
                false
            }
            "space" => self.replace(" "),
            _ => key
                .key_char
                .as_deref()
                .or_else(|| (name.chars().count() == 1).then_some(name))
                .is_some_and(|s| !s.is_empty() && self.replace(s)),
        }
    }
}

impl Launcher {
    pub(crate) fn login_field(&self, field: Field, w: f32, cx: &mut Cx) -> Div {
        let (hint, icon) = match field {
            Field::Name => ("Имя аккаунта Steam", "person"),
            Field::Password => ("Пароль", "lock"),
            Field::Code => ("Код Steam Guard", "steam"),
        };
        let fields = &self.rt.login.fields;
        let focused = fields.focused() == field;
        let editor = &fields.editors[field as usize];
        div()
            .relative()
            .w(px(w))
            .h(px(52.))
            .rounded(px(12.))
            .overflow_hidden()
            .cursor_text()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(if focused { 0x929292 } else { EDGE }))
            .child(glyph(
                16.,
                25.,
                icon,
                19.,
                if focused { WHITE } else { MUTED },
            ))
            .child(rect(47., 10., w - 64., 30.).child(editor.field(hint, focused, 15.)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |a, e: &MouseDownEvent, _, cx| {
                    let fields = &mut a.rt.login.fields;
                    fields.focus(field);
                    let editor = &mut fields.editors[field as usize];
                    if e.click_count > 1 {
                        editor.select_all();
                    } else {
                        editor.place(e.position.x, e.modifiers.shift);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |a, e: &MouseMoveEvent, _, cx| {
                let fields = &mut a.rt.login.fields;
                if e.pressed_button == Some(MouseButton::Left) && fields.focused() == field {
                    fields.editors[field as usize].place(e.position.x, true);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, Fields, Launcher, MASK};
    use gpui::{AppContext, ClipboardItem, KeyDownEvent, Keystroke, TestAppContext};
    use std::time::Instant;

    #[test]
    fn guard_requires_five_ascii_characters_and_clears_after_use() {
        let mut fields = Fields::default();
        fields.focus(Field::Code);
        assert!(fields.replace("ab3"));
        assert!(fields.take_code().is_none());
        assert!(!fields.replace("Я"));
        assert!(!fields.replace("12!"));
        assert!(!fields.replace("456"));
        assert!(fields.replace("d5"));
        assert_eq!(fields.editors[Field::Code as usize].text, MASK.repeat(5));
        assert!(fields.take_code().as_deref() == Some("AB3D5"));
        assert!(fields.take_code().is_none());
        assert!(fields.editors[Field::Code as usize].text.is_empty());
    }

    #[test]
    fn invalid_paste_keeps_selection_and_clear_resets_all_fields() {
        let mut fields = Fields::default();
        assert!(fields.replace("offline_test"));
        assert!(fields.take_credentials().is_none());
        fields.focus(Field::Password);
        assert!(fields.replace(" ×🙂 "));
        fields.editors[Field::Password as usize].select_all();
        assert!(!fields.replace("one\ntwo"));
        assert!(!fields.replace(&"a".repeat(257)));
        assert!(fields.password.as_str() == " ×🙂 ");
        assert!(fields.replace(" ok "));
        let (name, value) = fields.take_credentials().unwrap();
        assert!(name == "offline_test" && value == " ok ");
        assert!(fields.take_credentials().is_none());
        assert!(fields.replace("new"));
        fields.focus(Field::Code);
        assert!(fields.replace("abc"));
        fields.clear();
        assert!(fields.focused() == Field::Name);
        assert!(fields.editors.iter().all(|e| e.text.is_empty()));
        assert!(fields.password.is_empty() && fields.code.is_empty());
    }

    #[gpui::test]
    fn editing_uses_layout_characters_without_copying_secrets(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |_, cx| {
            let mut fields = Fields::default();
            fields.focus(Field::Password);
            let key = |name| KeyDownEvent {
                keystroke: Keystroke::parse(name).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            cx.write_to_clipboard(ClipboardItem::new_string("a🙂я".into()));
            assert!(fields.key(&key("ctrl-v"), cx));
            assert!(fields.key(&key("left"), cx));
            assert!(fields.key(&key("backspace"), cx));
            let mut event = key("l");
            event.keystroke.key_char = Some("д".into());
            assert!(fields.key(&event, cx));
            assert!(fields.password.as_str() == "aдя");
            assert_eq!(
                fields.editors[Field::Password as usize].text,
                MASK.repeat(3)
            );
            assert!(fields.key(&key("ctrl-a"), cx));
            assert!(!fields.key(&key("ctrl-c"), cx));
            assert!(!fields.key(&key("ctrl-x"), cx));
            assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("a🙂я"));
            assert!(fields.key(&key("delete"), cx));
            assert!(fields.password.is_empty());
        });
    }
}
