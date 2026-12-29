use super::*;
use crate::messenger::Editor;

pub(super) const COLUMNS: usize = 11;
const LEN: usize = COLUMNS * 4;
const RU: &str = "йцукенгшщзхфывапролджэячсмитьбюёъ1234567890?";
const EN: &str = "qwertyuiop!asdfghjkl.,zxcvbnm-_@:1234567890?";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Message(u64),
    Search,
    Award,
    Note,
}

#[derive(Default)]
pub(super) struct Keyboard {
    field: Option<Field>,
    pub(super) index: usize,
    pub(super) latin: bool,
    pub(super) upper: bool,
}

impl Keyboard {
    pub(super) fn open(&self) -> bool {
        self.field.is_some()
    }
    pub(super) fn close(&mut self) {
        self.field = None;
    }
    pub(super) fn letters(&self) -> impl Iterator<Item = char> {
        let upper = self.upper;
        (if self.latin { EN } else { RU }).chars().map(move |c| {
            if upper {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            }
        })
    }

    fn key(&mut self, button: Button) -> Option<KeyDownEvent> {
        let i = self.index;
        match button {
            Up => self.index = (i + LEN - COLUMNS) % LEN,
            Down => self.index = (i + COLUMNS) % LEN,
            Left | Right => {
                let step = if button == Right { 1 } else { COLUMNS - 1 };
                self.index = i / COLUMNS * COLUMNS + (i + step) % COLUMNS;
            }
            LB => self.latin = !self.latin,
            RB => self.upper = !self.upper,
            LT => return Some(key_event("left")),
            RT => return Some(key_event("right")),
            A => {
                let c = self.letters().nth(i)?;
                let mut e = key_event("character");
                e.keystroke.key_char = Some(c.to_string());
                return Some(e);
            }
            X => return Some(key_event("backspace")),
            Y => return Some(key_event("space")),
            Back => {
                let mut e = key_event("a");
                e.keystroke.modifiers.control = true;
                return Some(e);
            }
            // Finish edits in the original draft. Deliberately never synthesize Enter.
            B | Start => self.close(),
        }
        None
    }
}

impl Panel {
    fn pad_field(&self) -> Option<Field> {
        match self.pad_window()? {
            Win::Friends => match self.chat.dialog.as_ref() {
                Some(d) if d.call_prompt.is_none() => Some(Field::Message(d.ticket)),
                Some(_) => None,
                None => Some(Field::Search),
            },
            Win::Awards if !self.achievements.reading() => Some(Field::Award),
            Win::Notes => Some(Field::Note),
            _ => None,
        }
    }

    pub(super) fn pad_editor(&self) -> Option<(&'static str, &Editor)> {
        let field = self.pad.keyboard.field?;
        if self.pad_field() != Some(field) {
            return None;
        }
        Some(match field {
            Field::Message(_) => ("Сообщение", &self.chat.dialog.as_ref()?.draft.editor),
            Field::Note => ("Новая заметка", &self.notes.editor),
            Field::Search => ("Найти друга", &self.friends.editor),
            Field::Award => ("Найти достижение", &self.achievements.editor),
        })
    }

    pub(super) fn open_keyboard(&mut self, cx: &mut Context<Self>) {
        self.pad.keyboard.field = self.pad_field();
        match self.pad.keyboard.field {
            Some(Field::Search) => self.friends.focused = true,
            Some(Field::Award) => self.achievements.focused = true,
            Some(Field::Note) => self.notes.deleting = None,
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn keyboard_button(&mut self, button: Button, w: &Window, cx: &mut Context<Self>) {
        let Some(field) = self.pad.keyboard.field else {
            return;
        };
        if self.pad_field() != Some(field) {
            self.pad.keyboard.close();
            return;
        }
        if let Some(event) = self.pad.keyboard.key(button) {
            match field {
                Field::Message(_) => self.chat_key(&event, w, cx),
                Field::Search => self.friend_key(&event, w, cx),
                Field::Award => {
                    self.award_key(&event, w, cx);
                }
                Field::Note => self.notes.type_key(&event.keystroke, cx),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn both_alphabets_wrap_and_done_never_sends() {
        let mut keys = Keyboard::default();
        keys.field = Some(Field::Message(5));
        assert_eq!(keys.letters().count(), LEN);
        keys.key(Left);
        assert_eq!(keys.index, COLUMNS - 1);
        keys.key(Right);
        assert_eq!(
            keys.key(A).unwrap().keystroke.key_char.as_deref(),
            Some("й")
        );
        keys.key(Up);
        assert_eq!(keys.index, 3 * COLUMNS);
        keys.key(Down);
        keys.key(LB);
        keys.key(RB);
        assert_eq!(keys.letters().count(), LEN);
        assert_eq!(
            keys.key(A).unwrap().keystroke.key_char.as_deref(),
            Some("Q")
        );
        assert!(keys.key(Start).is_none());
        assert!(!keys.open());
    }
}
