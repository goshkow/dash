use super::*;
use std::{cell::RefCell, ops::Range};
const LEADING: f32 = 21.;

struct Row {
    line: WrappedLine,
    start: usize,
    origin: Point<Pixels>,
}

impl Row {
    fn position(&self, index: usize) -> Option<Point<Pixels>> {
        let relative = index.checked_sub(self.start)?;
        let pos = self.line.position_for_index(relative, px(LEADING))?;
        Some(self.origin + pos)
    }

    fn bottom(&self) -> Pixels {
        self.origin.y + self.line.size(px(LEADING)).height
    }
}

/// Offsets are always UTF-8 boundaries. GPUI shapes the actual glyphs for
/// hit-testing and horizontal scrolling, including mixed Latin/Cyrillic text.
#[derive(Default)]
pub(crate) struct Editor {
    pub(crate) text: String,
    cursor: usize,
    anchor: usize,
    geometry: Rc<RefCell<Option<(ShapedLine, Pixels)>>>,
    paragraphs: Option<Rc<RefCell<Vec<Row>>>>,
}

// Fixed-height forms can defer shaping until GPUI provides the window.
// The chat composer also needs the measured height during its own layout.
#[derive(gpui::IntoElement)]
pub(crate) struct MultilineField {
    value: SharedString,
    empty: bool,
    selection: Range<usize>,
    caret: usize,
    geometry: Option<Rc<RefCell<Vec<Row>>>>,
    focused: bool,
    width: f32,
    max_lines: usize,
}

impl gpui::RenderOnce for MultilineField {
    fn render(self, window: &mut Window, _: &mut App) -> impl gpui::IntoElement {
        self.layout(window).0
    }
}

impl Editor {
    pub(crate) fn message() -> Self {
        Self {
            paragraphs: Some(Default::default()),
            ..Default::default()
        }
    }

    pub(crate) fn range(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub(crate) fn go(&mut self, pos: usize, extend: bool) {
        self.cursor = pos;
        if !extend {
            self.anchor = pos;
        }
    }

    pub(crate) fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub(crate) fn adjacent(&self, forward: bool, word: bool) -> usize {
        if forward {
            let tail = &self.text[self.cursor..];
            if word {
                let rest = tail
                    .trim_start()
                    .trim_start_matches(|c: char| !c.is_whitespace());
                self.text.len() - rest.len()
            } else {
                self.cursor + tail.chars().next().map_or(0, char::len_utf8)
            }
        } else {
            let head = &self.text[..self.cursor];
            if word {
                head.trim_end()
                    .trim_end_matches(|c: char| !c.is_whitespace())
                    .len()
            } else {
                head.char_indices().next_back().map_or(0, |(i, _)| i)
            }
        }
    }

    pub(crate) fn replace(&mut self, input: &str, limit: usize) -> bool {
        let range = self.range();
        let keep = self.text.chars().count() - self.text[range.clone()].chars().count();
        let mut clean = String::new();
        let mut available = limit.saturating_sub(keep);
        for ch in input.chars() {
            let ch = match ch {
                '\r' => continue,
                '\n' | '\u{2028}' | '\u{2029}' if self.paragraphs.is_some() => '\n',
                '\n' | '\t' | '\u{2028}' | '\u{2029}' => ' ',
                c if c.is_control() => continue,
                c => c,
            };
            if available == 0 {
                return false;
            }
            clean.push(ch);
            available -= 1;
        }
        let end = range.start + clean.len();
        self.text.replace_range(range, &clean);
        self.go(end, false);
        true
    }

    pub(crate) fn erase(&mut self, forward: bool, word: bool) {
        if self.range().is_empty() {
            self.anchor = self.adjacent(forward, word);
        }
        self.replace("", usize::MAX);
    }

    pub(crate) fn edit(&mut self, key: &Keystroke, max: usize, cx: &mut App) -> bool {
        let control = key.modifiers.control;
        let shift = key.modifiers.shift;
        let selected = self.range();
        let name = key.key.as_str();
        match name {
            "enter" if shift && self.paragraphs.is_some() => return self.replace("\n", max),
            "up" | "down" | "home" | "end" if self.paragraphs.is_some() => {
                let position = self
                    .paragraphs
                    .as_ref()
                    .and_then(|rows| rows.borrow().iter().find_map(|r| r.position(self.cursor)));
                if let Some(mut pos) = position {
                    match name {
                        "home" => pos.x = px(0.),
                        "end" => pos.x = px(100_000.),
                        "up" => pos.y -= px(LEADING),
                        _ => pos.y += px(LEADING),
                    }
                    pos.y += px(LEADING * 0.5);
                    self.place_at(pos, shift);
                }
            }
            "a" if control => self.select_all(),
            "c" | "x" if control && !selected.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text[selected].to_owned()));
                if name == "x" {
                    self.replace("", max);
                }
            }
            "v" | "insert" if (control && name == "v") || (shift && name == "insert") => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    return self.replace(&text, max);
                }
            }
            "home" => self.go(0, shift),
            "end" => self.go(self.text.len(), shift),
            "left" | "right" => {
                let right = name == "right";
                let to = if shift || selected.is_empty() {
                    self.adjacent(right, control)
                } else if right {
                    selected.end
                } else {
                    selected.start
                };
                self.go(to, shift);
            }
            "backspace" | "delete" => {
                self.erase(name == "delete", control);
            }
            "space" if !control => return self.replace(" ", max),
            _ if !control && !key.modifiers.alt && !key.modifiers.platform => {
                if let Some(s) = key
                    .key_char
                    .as_deref()
                    .or_else(|| (name.chars().count() == 1).then_some(name))
                {
                    return self.replace(s, max);
                }
            }
            _ => {}
        }
        true
    }

    pub(crate) fn place(&mut self, x: Pixels, extend: bool) {
        let i = self
            .geometry
            .borrow()
            .as_ref()
            .map(|(line, left)| line.closest_index_for_x(x - *left))
            .unwrap_or(0)
            .min(self.text.len());
        if self.text.is_char_boundary(i) {
            self.go(i, extend);
        }
    }

    pub(crate) fn place_at(&mut self, position: Point<Pixels>, extend: bool) {
        let Some(paragraphs) = &self.paragraphs else {
            return self.place(position.x, extend);
        };
        let index = {
            let rows = paragraphs.borrow();
            let Some(row) = rows
                .iter()
                .find(|r| position.y < r.bottom())
                .or_else(|| rows.last())
            else {
                return;
            };
            let relative = position - row.origin;
            let y = relative
                .y
                .clamp(px(0.), row.bottom() - row.origin.y - px(1.));
            let n = row
                .line
                .closest_index_for_position(point(relative.x, y), px(LEADING))
                .unwrap_or_else(|n| n);
            row.start + n
        }
        .min(self.text.len());
        if self.text.is_char_boundary(index) {
            self.go(index, extend);
        }
    }

    /// Multi-line drafts use GPUI's grapheme-aware line wrapping. The search
    /// field, notes and friend lookup keep their single-line contract.
    pub(super) fn message_field(
        &self,
        placeholder: &'static str,
        focused: bool,
        width: f32,
        max_lines: usize,
        window: &Window,
    ) -> (Div, f32) {
        self.multiline_field(placeholder, focused, width, max_lines)
            .layout(window)
    }

    pub(crate) fn multiline_field(
        &self,
        placeholder: &'static str,
        focused: bool,
        width: f32,
        max_lines: usize,
    ) -> MultilineField {
        let empty = self.text.is_empty();
        let value: SharedString = if empty {
            placeholder.into()
        } else {
            self.text.clone().into()
        };
        MultilineField {
            value,
            empty,
            selection: self.range(),
            caret: self.cursor,
            geometry: self.paragraphs.clone(),
            focused,
            width,
            max_lines,
        }
    }
}

impl MultilineField {
    fn layout(self, window: &Window) -> (Div, f32) {
        let Self {
            value,
            empty,
            selection,
            caret,
            geometry,
            focused,
            width,
            max_lines,
        } = self;
        let run = |len, selected: bool| TextRun {
            len,
            font: gpui::font("Segoe UI"),
            color: rgb(if empty { 0xababab } else { WHITE }).into(),
            background_color: (focused && selected).then(|| rgb(0x436793).into()),
            underline: None,
            strikethrough: None,
        };
        let runs = [
            run(selection.start, false),
            run(selection.len(), true),
            run(value.len() - selection.end, false),
        ];
        let lines = window
            .text_system()
            .shape_text(value, px(15.), &runs, Some(px((width - 3.).max(1.))), None)
            .unwrap_or_default();
        let mut rows = Vec::new();
        let mut next = 0;
        let mut y = px(0.);
        for line in lines {
            let row = Row {
                start: next,
                line,
                origin: point(px(0.), y),
            };
            y = row.bottom();
            next += row.line.text.len() + 1;
            rows.push(row);
        }
        let cursor = rows
            .iter()
            .find_map(|r| r.position(caret))
            .unwrap_or_default();
        let height = y.clamp(px(LEADING), px(LEADING * max_lines as f32));
        let extra = f32::from(height) - LEADING;
        let shift = (cursor.y + px(LEADING) - height).max(px(0.));
        let field = div().size_full().cursor_text().overflow_hidden().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, cx| {
                    let origin = bounds.origin + point(px(0.), px(4.) - shift);
                    for row in &mut rows {
                        row.origin += origin;
                        if row.bottom() < bounds.top() || row.origin.y > bounds.bottom() {
                            continue;
                        }
                        let _ = row.line.paint_background(
                            row.origin,
                            px(LEADING),
                            TextAlign::Left,
                            None,
                            w,
                            cx,
                        );
                        let _ =
                            row.line
                                .paint(row.origin, px(LEADING), TextAlign::Left, None, w, cx);
                    }
                    if focused && selection.is_empty() {
                        w.paint_quad(fill(
                            Bounds::new(origin + cursor, size(px(1.5), px(LEADING))),
                            rgb(WHITE),
                        ));
                    }
                    if let Some(geometry) = geometry {
                        *geometry.borrow_mut() = rows;
                    }
                },
            )
            .size_full(),
        );
        (field, extra)
    }
}

impl Editor {
    pub(crate) fn field(&self, placeholder: &'static str, focused: bool, scale: f32) -> Div {
        let empty = self.text.is_empty();
        let text: SharedString = if empty {
            placeholder.into()
        } else {
            self.text.clone().into()
        };
        let geometry = self.geometry.clone();
        let selection = self.range();
        let caret = self.cursor;
        div().size_full().cursor_text().overflow_hidden().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, cx| {
                    let run = TextRun {
                        len: text.len(),
                        font: w.text_style().font(),
                        color: rgb(if empty { 0xababab } else { WHITE }).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = w.text_system().shape_line(text, px(scale), &[run], None);
                    let cursor = line.x_for_index(caret);
                    let shift = (cursor + px(2.) - bounds.size.width).max(px(0.));
                    let left = bounds.left() - shift;
                    let y = bounds.top() + (bounds.size.height - px(20.)) / 2.;
                    if focused {
                        let a = left + line.x_for_index(selection.start);
                        let b = left + line.x_for_index(selection.end);
                        w.paint_quad(fill(
                            Bounds::new(
                                point(a.min(b), y),
                                size((b.max(a) - a.min(b)).max(px(1.5)), px(20.)),
                            ),
                            rgb(if selection.is_empty() {
                                WHITE
                            } else {
                                0x436793
                            }),
                        ));
                    }
                    let _ = line.paint(
                        point(left, bounds.top()),
                        bounds.size.height,
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                    *geometry.borrow_mut() = Some((line, left));
                },
            )
            .size_full(),
        )
    }
}

impl Messenger {
    pub(super) fn can_find(&self) -> bool {
        match self.selected {
            Some((Store::Steam, _)) => true,
            Some((Store::Epic, _)) => self.epic.as_ref().is_some_and(|h| !h.rows.is_empty()),
            _ => false,
        }
    }

    pub(super) fn begin_find(&mut self) {
        if !self.can_find() {
            return;
        }
        self.pad.typing = false;
        self.dragging = false;
        self.searching = false;
        self.thread.reactions.picker = None;
        self.find
            .get_or_insert_with(Default::default)
            .editor
            .select_all();
    }

    pub(super) fn close_find(&mut self) {
        self.find = None;
        self.dragging = false;
    }

    pub(super) fn sync_find(&mut self, step: Option<bool>, cx: &Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let changed =
            if matches!(self.selected, Some((Store::Epic, _))) {
                let Some(h) = self.epic.as_ref().filter(|h| {
                    !h.rows.is_empty() && h.current(self.owner.read(cx), self.selected)
                }) else {
                    self.close_find();
                    return;
                };
                find.sync_epic(h)
            } else {
                find.sync(self.owner.read(cx), &self.thread.rows)
            };
        if let Some(older) = step {
            find.step(older);
        }
        if changed || step.is_some() {
            if let Some(index) = find.selected() {
                // Item zero is the history header. A negative offset would
                // leave an unpainted strip above the first visible message.
                self.thread.scroll.scroll_to(ListOffset {
                    item_ix: if index == 0 { 0 } else { index + 1 },
                    offset_in_item: px(0.),
                });
            }
        }
    }

    pub(super) fn navigate_find(&mut self, older: bool, cx: &mut Context<Self>) {
        self.sync_find(Some(older), cx);
        cx.notify();
    }

    pub(super) fn start_find_edit(
        &mut self,
        event: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find.is_some() {
            self.place_caret(event, w, cx);
        }
    }

    fn editor(&mut self) -> Option<&mut Editor> {
        if let Some(find) = self.find.as_mut() {
            Some(&mut find.editor)
        } else if self.searching {
            Some(&mut self.search)
        } else {
            self.drafts.get_mut(&self.selected?)
        }
    }

    pub(super) fn start_edit(
        &mut self,
        search: bool,
        event: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_find();
        self.thread.reactions.picker = None;
        self.pad.typing = false;
        self.searching = search;
        if search {
            self.search_step(0, cx);
        }
        self.place_caret(event, w, cx);
    }

    fn place_caret(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        self.dragging = true;
        if let Some(input) = self.editor() {
            if event.click_count > 1 {
                input.select_all();
                self.dragging = false;
            } else {
                input.place_at(event.position, event.modifiers.shift);
            }
        }
        cx.notify();
    }

    pub(super) fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging && event.pressed_button == Some(MouseButton::Left) {
            if let Some(input) = self.editor() {
                input.place_at(event.position, true);
                cx.notify();
            }
        }
    }

    pub(super) fn clear_search(&mut self) {
        self.close_find();
        self.search = Editor::default();
        self.highlight = None;
        self.searching = self.selected.is_none();
        self.reveal = true;
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let control = key.modifiers.control;
        let name = key.key.as_str();
        if self.thread.reactions.picker.is_some() {
            use reactions::{Action::*, COLUMNS};
            self.reaction_action(
                match name {
                    "escape" => Close,
                    "f5" if !event.is_held => Retry,
                    "left" => Move(-1),
                    "right" => Move(1),
                    "up" => Move(-(COLUMNS as i32)),
                    "down" => Move(COLUMNS as i32),
                    "pageup" => Target(-1),
                    "pagedown" => Target(1),
                    "enter" if !event.is_held => Choose,
                    _ => return,
                },
                cx,
            );
            return;
        }
        if ((name == "f" && control && key.modifiers.shift && !key.modifiers.alt)
            || (name == "f3" && self.find.is_none()))
            && self.can_find()
        {
            self.begin_find();
            cx.notify();
            return;
        }
        if self.find.is_some() {
            match name {
                "escape" | "tab" if !control => self.close_find(),
                "tab" if control => self.cycle(key.modifiers.shift, cx),
                "k" | "f" if control => {
                    self.close_find();
                    self.searching = true;
                    self.search.select_all();
                    self.search_step(0, cx);
                }
                "up" | "down" => self.navigate_find(name == "up", cx),
                "enter" | "f3" if !event.is_held => self.navigate_find(!key.modifiers.shift, cx),
                "pageup"
                    if control
                        && !key.modifiers.alt
                        && !key.modifiers.shift
                        && matches!(self.selected, Some((Store::Epic, _))) =>
                {
                    if !event.is_held {
                        self.earlier_epic_key(cx);
                    }
                }
                "pageup" | "pagedown" => self.scroll_page(name == "pageup"),
                "f5" if !event.is_held && (self.thread.more || self.thread.error.is_some()) => {
                    self.thread.retry()
                }
                _ => {
                    if let Some(find) = self.find.as_mut() {
                        find.editor.edit(key, find::LIMIT, cx);
                    }
                }
            }
            cx.notify();
            return;
        }
        if name == "g" && control && !key.modifiers.alt && !key.modifiers.shift {
            if !event.is_held {
                self.open_latest_invite(cx);
            }
            return;
        }
        if name == "pageup"
            && control
            && !key.modifiers.alt
            && !key.modifiers.shift
            && matches!(self.selected, Some((Store::Epic, _)))
            && !self.searching
        {
            if !event.is_held {
                self.earlier_epic_key(cx);
            }
            return;
        }
        if std::mem::take(&mut self.pad.typing) && name == "escape" {
            cx.notify();
            return;
        }
        match name {
            "r" if control && !event.is_held => self.reaction_action(reactions::Action::Open, cx),
            "escape"
                if !self.search.text.is_empty() || (self.searching && self.selected.is_some()) =>
            {
                self.clear_search()
            }
            "escape" => w.remove_window(),
            "f" | "k" if control => {
                self.searching = true;
                self.search.select_all();
                self.search_step(0, cx);
            }
            "tab" if control => {
                self.cycle(key.modifiers.shift, cx);
            }
            "tab" => self.searching = !self.searching || self.selected.is_none(),
            "up" | "down" if self.searching => {
                self.search_step(if name == "up" { -1 } else { 1 }, cx)
            }
            "enter" if self.searching && !event.is_held => self.accept_search(cx),
            "enter" if !event.is_held && !key.modifiers.alt && !key.modifiers.shift => {
                if let Some(peer) = self.selected.filter(|_| !self.searching) {
                    if peer.0 == Store::Epic {
                        if self.epic_controls_shown() {
                            self.send_epic(peer, cx);
                        }
                    } else {
                        self.submit(peer, cx);
                    }
                }
            }
            "f5" if !event.is_held => {
                if let Some(peer) = self.selected {
                    self.refresh_chat(peer, cx);
                }
            }
            "end" if control => self.thread.to_end(),
            "home" if control => {
                self.thread.scroll.scroll_to(ListOffset::default());
                self.thread.request_older();
            }
            "pageup" | "pagedown" => {
                self.scroll_page(name == "pageup");
            }
            _ => {
                let max = if self.searching { 64 } else { 512 };
                if let Some(input) = self.editor() {
                    let ok = input.edit(key, max, cx);
                    if self.searching {
                        self.search_step(0, cx);
                    } else {
                        self.hint = (!ok).then_some("В сообщении может быть до 512 знаков");
                    }
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::Editor;

    #[test]
    fn only_drafts_preserve_line_breaks_and_never_partially_insert() {
        let mut draft = Editor::message();
        assert!(draft.replace("А\r\nБ\n🙂", 5));
        assert_eq!(draft.text, "А\nБ\n🙂");
        draft.go(0, false);
        assert!(!draft.replace("ошибка", 5));
        assert_eq!(draft.text, "А\nБ\n🙂");
        draft.erase(true, false);
        assert_eq!(draft.text, "\nБ\n🙂");
    }

    #[test]
    fn edits_at_unicode_boundaries_and_never_partially_pastes() {
        let mut field = Editor::default();
        assert!(field.replace("Я🙂 и ты", 7));
        assert!(!field.replace("!", 7));
        assert_eq!(field.text, "Я🙂 и ты");
        field.go("Я".len(), false);
        field.go(field.adjacent(true, false), true);
        assert!(field.replace("!", 7));
        assert_eq!(field.text, "Я! и ты");
        field.go(field.text.len(), false);
        field.go(field.adjacent(false, true), true);
        assert_eq!(&field.text[field.range()], "ты");
        field.select_all();
        assert!(field.replace("а\r\nб\tв", 7));
        assert_eq!(field.text, "а б в");
    }
}
