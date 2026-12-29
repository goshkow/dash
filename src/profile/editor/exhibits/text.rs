//! Valve's ProfileCustomizationSlot defines title and notes. Only edit
//! controls actually offered by Steam for EProfileCustomizationTypeCustomText.
use super::MAX_VALUE_BYTES as MAX_BYTES;
use super::*;
use crate::{messenger::Editor, profile::editor::format::Format};

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Controls([Option<(usize, usize)>; 2]);

fn custom_field(name: &str) -> bool {
    name.starts_with("rgShowcaseConfig[8]") || name.starts_with("rgShowcaseConfig[8_")
}

impl Controls {
    pub(super) fn observe(&mut self, t: &Tag<'_>, name: &str, pos: usize) -> Option<()> {
        if !custom_field(name) || flag(t, "readonly") {
            return Some(());
        }
        let field = match tag_name(t) {
            "input" if t.attr("type").unwrap_or("text") == "text" && name.ends_with("[title]") => 0,
            "textarea" if name.ends_with("[notes]") => 1,
            _ => return Some(()),
        };
        let max = t
            .attr("maxlength")
            .map_or(Some(MAX_BYTES), |v| v.parse().ok())?;
        self.0[field].replace((pos, max)).is_none().then_some(())
    }

    pub(super) fn validate(&self, fields: &Fields, key: Key) -> Option<()> {
        let mut prefix = None;
        let mut seen = [false; 2];
        for (index, (name, value)) in fields.iter().enumerate() {
            if !custom_field(name) {
                continue;
            }
            // Steam also returns opaque siblings such as [next]. Keep them
            // only under this purchase and never as an alias of title/notes.
            let (base, leaf) = name.strip_suffix(']')?.rsplit_once('[')?;
            let (part, slot) = base
                .strip_prefix("rgShowcaseConfig[")?
                .strip_suffix(']')?
                .split_once("][")?;
            if key.0 != 8
                || !(part == format!("8_{}", key.1) || (part == "8" && key.1 == 0))
                || slot.parse::<u32>().ok()?.to_string() != slot
                || leaf.is_empty()
                || prefix.replace(base).is_some_and(|prev| prev != base)
            {
                return None;
            }
            let field = match leaf {
                "title" => 0,
                "notes" => 1,
                _ => continue,
            };
            if seen[field]
                || self.0[field]
                    .is_some_and(|(pos, max)| index != pos || value.encode_utf16().count() > max)
            {
                return None;
            }
            seen[field] = true;
        }
        (self.0[0].is_some() == self.0[1].is_some()).then_some(())
    }
}

impl Form {
    pub fn text(&self, k: Key) -> Option<[&str; 2]> {
        if k.0 != 8 {
            return None;
        }
        let config = self.configs.get(&k)?;
        let [title, notes] = config.text.0;
        Some([&config.fields[title?.0].1, &config.fields[notes?.0].1])
    }
}

pub(super) fn sample() -> Config {
    Config {
        text: Controls([Some((0, MAX_BYTES)), Some((1, MAX_BYTES))]),
        fields: vec![
            ("title".into(), "Во что играю".into()),
            ("notes".into(), "В Халлоунесте осталось найти две личинки. Потом вернусь в Найт-Сити за снимками на рассвете.".into()),
        ],
        ..Default::default()
    }
}

pub(crate) struct Writing {
    pub key: Key,
    pub inputs: [Editor; 2],
    pub focus: usize,
    pub warning: bool,
}

impl Writing {
    pub(super) fn open(form: &Form, key: Key) -> Option<Self> {
        let mut inputs = [Editor::default(), Editor::message()];
        for (input, value) in inputs.iter_mut().zip(form.text(key)?) {
            input.text = value.to_owned();
            input.go(input.text.len(), false);
        }
        Some(Self {
            key,
            inputs,
            focus: 0,
            warning: false,
        })
    }

    fn update(&mut self, form: &mut Form, edit: impl FnOnce(&mut Editor, usize) -> bool) {
        let Some(c) = form.configs.get_mut(&self.key) else {
            return;
        };
        let Some((index, limit)) = c.text.0[self.focus] else {
            return;
        };
        let input = &mut self.inputs[self.focus];
        let before = &mut c.fields[index].1;
        let range = input.range();
        self.warning = !edit(input, limit)
            || input.text.len() > MAX_BYTES
            || input.text.encode_utf16().count() > limit;
        if self.warning {
            input.text.clone_from(before);
            input.go(range.start, false);
            input.go(range.end, true);
        } else if input.text != *before {
            before.clone_from(&input.text);
        }
    }
}

impl Launcher {
    pub(super) fn exhibit_writing(&mut self) -> Option<&mut State> {
        let e = &self.rt.decorations.editor;
        if !self.editor_open()
            || e.tab != Tab::Exhibits
            || self.wardrobe_open()
            || e.discard.is_some()
            || self.popup != D::None
            || e.exhibits.phase != Phase::Ready
            || e.exhibits
                .session
                .as_ref()
                .is_some_and(|api| !api.matches(self))
        {
            return None;
        }
        Some(&mut self.rt.decorations.editor.exhibits)
    }

    pub(crate) fn format_exhibit(&mut self, stamp: u64, key: Key, tag: Format, cx: &mut Cx) {
        let Some(s) = self.exhibit_writing().filter(|s| s.token == stamp) else {
            return;
        };
        let Some(w) = s.writing.as_mut().filter(|w| w.key == key) else {
            return;
        };
        w.focus = 1;
        w.update(&mut s.draft, |input, max| tag.apply(input, max));
        cx.notify();
    }

    pub(crate) fn exhibit_cursor(
        &mut self,
        stamp: u64,
        field: usize,
        pos: gpui::Point<gpui::Pixels>,
        extend: bool,
        all: bool,
    ) {
        let Some(w) = self
            .exhibit_writing()
            .filter(|s| s.token == stamp)
            .and_then(|s| s.writing.as_mut())
        else {
            return;
        };
        let Some(input) = w.inputs.get_mut(field) else {
            return;
        };
        w.focus = field;
        if all {
            input.select_all();
        } else {
            input.place_at(pos, extend);
        }
    }

    pub(crate) fn exhibits_editor_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        let Some(s) = self.exhibit_writing() else {
            return false;
        };
        if let Some(page) = s.games.as_ref() {
            let key = &event.keystroke;
            let action = match key.key.as_str() {
                "left" if key.modifiers.alt && page.can_exchange(page.slot.wrapping_sub(1)) => {
                    Some(Action::Exchange(page.slot - 1))
                }
                "right" if key.modifiers.alt && page.can_exchange(page.slot + 1) => {
                    Some(Action::Exchange(page.slot + 1))
                }
                "delete" if key.modifiers.alt && page.can_clear() => Some(Action::ClearSlot),
                _ => None,
            };
            if let Some(action) = action {
                let stamp = s.token;
                self.exhibit_action(stamp, action, cx);
                return true;
            }
            if key.key == "enter" {
                self.pick_only_exhibit_game(cx);
                return true;
            }
            return s.games_key(event, cx);
        }
        let Some(w) = &mut s.writing else {
            return false;
        };
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => s.writing = None,
            "enter" if key.modifiers.control => s.writing = None,
            "tab" => w.focus = 1 - w.focus,
            "enter" if w.focus == 0 => w.focus = 1,
            "enter" => w.update(&mut s.draft, |input, max| input.replace("\n", max)),
            "v" | "insert"
                if w.focus == 1
                    && ((key.key == "v" && key.modifiers.control)
                        || (key.key == "insert" && key.modifiers.shift)) =>
            {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    w.update(&mut s.draft, |input, _| {
                        if text.len() > MAX_BYTES
                            || text
                                .chars()
                                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
                        {
                            return false;
                        }
                        let insert = text.replace("\r\n", "\n");
                        let range = input.range();
                        let end = range.start + insert.len();
                        input.text.replace_range(range, &insert);
                        input.go(end, false);
                        true
                    });
                }
            }
            _ if w.focus == 1 && Format::shortcut(key).is_some() => w
                .update(&mut s.draft, |input, max| {
                    Format::shortcut(key).is_some_and(|tag| tag.apply(input, max))
                }),
            _ => w.update(&mut s.draft, |input, max| input.edit(key, max, cx)),
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_matching_pair_of_editable_controls_is_accepted() {
        let example = super::super::tests::example();
        for bad in [
            example.replace("[0][title]", "[1][title]"),
            example.replace("type='text'", "type='hidden'"),
            example.replace("<textarea", "<textarea readonly"),
            example.replace("[8][0][title]", "[8_94][0][title]"),
        ] {
            assert!(Form::parse(&bad).is_none());
        }
    }

    #[test]
    fn another_control_cannot_replace_the_text_purchase_or_its_notes() {
        let valid = super::super::tests::example();
        for name in [
            "rgShowcaseConfig[8]",
            "rgShowcaseConfig[8][0]",
            "rgShowcaseConfig[8][0][notes]",
            "rgShowcaseConfig[8][0][title][]",
            "rgShowcaseConfig[8_0][0][notes]",
        ] {
            let extra = format!("<input type='hidden' name='{name}' value='other'>");
            for anchor in [
                "<div id='showcases'>",
                "<div class='customtext_showcase'>",
                "<div data-eshowcasetype='6' data-purchaseid='94'>",
            ] {
                let page = valid.replace(anchor, &format!("{anchor}{extra}"));
                assert!(Form::parse(&page).is_none(), "{name} in {anchor}");
            }
        }
    }

    #[gpui::test]
    fn formatting_can_only_edit_the_active_showcase_body(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            let _transport = app.rt.steam.test_update_catalog(57, 42);
            app.goto(crate::P::Showcase);
            app.begin_steam_editor(false, Tab::Exhibits, cx);
            let k = Key(8, 0);
            let s = &mut app.rt.decorations.editor.exhibits;
            s.edit(Action::Write(k));
            let original = s.draft.text(k).unwrap().map(str::to_string);
            let stamp = s.token;
            s.writing.as_mut().unwrap().inputs[1].select_all();
            app.format_exhibit(stamp, Key(8, 1), Format::Strike, cx);
            app.format_exhibit(stamp.wrapping_add(1), k, Format::Italic, cx);
            app.format_exhibit(stamp, k, Format::Bold, cx);
            let s = &app.rt.decorations.editor.exhibits;
            let fields = s.draft.text(k).unwrap();
            assert_eq!(fields[0], original[0]);
            assert_eq!(fields[1], format!("[b]{}[/b]", original[1]));
            assert_eq!(s.base.text(k).unwrap()[1], original[1]);
            assert!(app.steam_editor_key(
                &gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("ctrl-b").unwrap(),
                    is_held: false,
                    prefer_character_input: false
                },
                cx
            ));
            assert_eq!(
                app.rt.decorations.editor.exhibits.draft.text(k).unwrap()[1],
                original[1]
            );
        });
    }

    #[test]
    fn full_length_notes_survive_editing_and_reject_one_extra_byte() {
        let mut form = Form::demo();
        let key = Key(8, 0);
        let mut writing = Writing::open(&form, key).unwrap();
        writing.focus = 1;
        writing.inputs[1].select_all();
        let mut raw = "[b]Игра[/b]\n".repeat(700) + "[spoiler]секрет[/spoiler]";
        raw.push_str(&"A".repeat(MAX_BYTES - raw.len()));
        writing.update(&mut form, |e, limit| e.replace(&raw, limit));
        assert!(!writing.warning);
        assert_eq!(form.text(key).unwrap()[1], raw);
        writing.update(&mut form, |e, limit| e.replace("X", limit));
        assert!(writing.warning);
        assert_eq!(Writing::open(&form, key).unwrap().inputs[1].text, raw);
    }

    #[test]
    fn text_draft_preserves_opaque_fields_and_rejects_overflow_without_truncating() {
        let mut s = super::super::tests::ready();
        let k = Key(8, 0);
        s.edit(Action::Open(2));
        s.edit(Action::Select(2, k));
        s.base = s.draft.clone();
        s.edit(Action::Write(k));
        let w = s.writing.as_mut().unwrap();
        w.inputs[0].select_all();
        w.update(&mut s.draft, |e, max| e.replace(&"🙂".repeat(21), max));
        assert!(w.warning);
        assert_eq!(s.draft.text(k).unwrap()[0], "Текст");
        w.update(&mut s.draft, |e, max| e.replace("Мои игры", max));
        w.focus = 1;
        w.update(&mut s.draft, |e, max| e.replace("\nНовая строка", max));
        assert!(s.dirty() && s.changed(2));
        assert_eq!(s.draft.fields()[10].1, s.base.fields()[10].1);
        assert_eq!(
            s.draft.text(k).unwrap(),
            ["Мои игры", "  a & —\u{a0}б  \nНовая строка"]
        );
        s.edit(Action::Review);
        assert!(s.writing.is_none() && s.phase == Phase::Review);
        assert_eq!(
            verified(&s.base, &s.draft.fields()),
            Err(Error::Unconfirmed)
        );
        s.edit(Action::Back);
        s.edit(Action::Reset);
        assert!(!s.dirty());
    }
}
