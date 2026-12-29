//! Local library and store searches keep separate selections and queries.
//! Editing previews the same filtered shelf that will receive focus on accept.
use super::*;

pub(super) const RU: &str = "йцукенгшщзхфывапролджэячсмитьбюёъ1234567890-";
pub(super) const EN: &str = "qwertyuiop!asdfghjkl.,zxcvbnm-_@:1234567890?";
const LIMIT: usize = 64;

struct Accounts {
    profile: u64,
    user: u64,
    steam: Vec<u64>,
    epic: Vec<String>,
}

impl Accounts {
    fn capture(rt: &runtime::Runtime) -> Self {
        Self {
            profile: rt.profile_key,
            user: rt.user,
            steam: rt.all_steam().filter_map(|s| s.id).collect(),
            epic: rt.all_epic().map(|e| e.id.clone()).collect(),
        }
    }

    fn same(&self, rt: &runtime::Runtime) -> bool {
        self.profile == rt.profile_key
            && self.user == rt.user
            && self
                .steam
                .iter()
                .copied()
                .eq(rt.all_steam().filter_map(|s| s.id))
            && self.epic.iter().eq(rt.all_epic().map(|e| &e.id))
    }
}

#[derive(Default)]
struct Anchor {
    row: Option<Entry>,
    index: usize,
}

impl Anchor {
    fn capture(state: &State) -> Self {
        Self {
            row: state.focused().cloned(),
            index: state.index(),
        }
    }
}

#[derive(Clone)]
pub(crate) enum SearchPress {
    Pad(Pad),
    Letter(usize),
    Result(usize, Entry),
}

pub(crate) struct Editor {
    pub text: String,
    pub key: usize,
    pub results: bool,
    picked: bool,
    previous: Anchor,
    origin: Tab,
}

#[derive(Default)]
struct Applied {
    query: String,
    original: Anchor,
}

#[derive(Default)]
pub(crate) struct CouchSearch {
    pub edit: Option<Editor>,
    pub latin: bool,
    accounts: Option<Accounts>,
    library: Applied,
    store: Applied,
    region: Option<library::Region>,
}

impl CouchSearch {
    pub const COLS: usize = 11;
    pub const ROWS: usize = 4;
    pub const PAGE: usize = 5;

    pub fn first(index: usize, total: usize) -> usize {
        index
            .saturating_sub(1)
            .min(total.saturating_sub(Self::PAGE))
    }

    pub fn letters(&self) -> &'static str {
        if self.latin {
            EN
        } else {
            RU
        }
    }

    fn applied_mut(&mut self, tab: Tab) -> &mut Applied {
        if tab == Tab::Store {
            &mut self.store
        } else {
            &mut self.library
        }
    }

    fn release_unused(&mut self) {
        if self.store.query.is_empty() {
            self.region = None;
            if self.library.query.is_empty() {
                self.accounts = None;
            }
        }
    }
}

impl State {
    pub fn query(&self) -> &str {
        match self.tab {
            Tab::Library => &self.search.library.query,
            Tab::Store => &self.search.store.query,
            _ => "",
        }
    }

    pub(super) fn live_query(&self) -> &str {
        self.search
            .edit
            .as_ref()
            .map_or_else(|| self.query(), |e| e.text.as_str())
            .trim()
    }

    pub fn filtered(&self) -> bool {
        !self.query().is_empty()
    }
}

impl Launcher {
    pub(super) fn couch_library_rows(&self, filter: usize) -> Vec<Entry> {
        let query = self.rt.couch.live_query();
        if !query.is_empty() && normalize(query).is_empty() {
            return vec![];
        }
        let mut ids = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                self.visible(g)
                    && match filter {
                        1 => g.available(None, true),
                        2 => g.favorite,
                        3 => g.available(Some(Store::Steam), false),
                        4 => g.available(Some(Store::Epic), false),
                        5 => g.available(Some(Store::Local), false),
                        _ => true,
                    }
            })
            .filter_map(|(i, g)| {
                let score = if query.is_empty() {
                    100
                } else {
                    g.score(query, true)
                };
                (score >= 76).then_some((i, score))
            })
            .collect::<Vec<_>>();
        self.order_couch_library(&mut ids, !query.is_empty());
        ids.into_iter()
            .map(|(i, _)| Entry::Game(i, self.games[i].uid.clone()))
            .collect()
    }

    pub(super) fn couch_search_rows_valid(&self) -> bool {
        let state = &self.rt.couch;
        if state.search.edit.is_none() && !state.filtered() {
            return true;
        }
        // The revision covers library and visibility changes. Check the visible
        // entries again before drawing or accepting them, not every title per frame.
        let (first, page) = if state.search.edit.is_some() {
            (
                CouchSearch::first(state.index(), state.rows.len()),
                CouchSearch::PAGE,
            )
        } else {
            let cols = state.cols.max(1);
            let lines = state.lines.max(1);
            let row = first_row(state.index(), state.rows.len(), cols, lines);
            (row * cols, cols * lines)
        };
        state
            .rows
            .iter()
            .skip(first)
            .take(page)
            .all(|row| match row {
                Entry::Game(i, uid) => self
                    .games
                    .get(*i)
                    .is_some_and(|g| g.uid == *uid && self.visible(g)),
                Entry::Offer(listing) => listing.available(self),
                _ => false,
            })
    }

    pub(super) fn check_couch_search(&mut self) -> bool {
        let search = &self.rt.couch.search;
        let profile_changed = search.accounts.as_ref().is_some_and(|a| !a.same(&self.rt));
        // A store filter can outlive the editor, or be selected without a search.
        let selected = store_filter(self.rt.couch.filters[Tab::Store as usize]);
        let market_changed = search.region.is_some_and(|r| r != self.region)
            || selected.is_some_and(|store| !self.region.includes(store));
        if !profile_changed && !market_changed {
            return true;
        }
        let state = &mut self.rt.couch;
        state.store_index = None;
        state.shelves.clear();
        state.store_returns.clear();
        state.art = None;
        state.previous_art = None;
        state.positions[Tab::Store as usize] = 0;
        state.filters[Tab::Store as usize] = 0;
        if profile_changed {
            state.search = CouchSearch::default();
            state.positions[Tab::Library as usize] = 0;
        } else {
            state.search.store = Applied::default();
            state.search.region = None;
            if state.tab != Tab::Store {
                return true;
            }
            state.search.edit = None;
            state.search.release_unused();
        }
        state.revision = None;
        if matches!(state.tab, Tab::Library | Tab::Store) {
            state.rows.clear();
            state.sheet = None;
            state.card = None;
        }
        false
    }

    pub(super) fn open_couch_search(&mut self, cx: &mut Cx) {
        if !self.rt.couch.active || self.popup != D::None || self.rt.couch.card.is_some() {
            return;
        }
        let origin = self.rt.couch.tab;
        if !matches!(origin, Tab::Library | Tab::Store) {
            self.couch_tab(Tab::Library, cx);
        }
        let accounts = Accounts::capture(&self.rt);
        let state = &mut self.rt.couch;
        state.search.accounts = Some(accounts);
        if origin == Tab::Store {
            state.search.region = Some(self.region);
        }
        state.search.edit = Some(Editor {
            text: state.query().to_owned(),
            key: 0,
            results: false,
            picked: false,
            previous: Anchor::capture(state),
            origin,
        });
        cx.notify();
    }

    fn reset_search_rows(&mut self, focus: Anchor) {
        let state = &mut self.rt.couch;
        state.rows.clear();
        state.revision = None;
        state.positions[state.tab as usize] = focus.index;
        state.art = None;
        state.previous_art = None;
        self.couch_refresh();
        let state = &mut self.rt.couch;
        if let Some(row) = focus.row {
            if let Some(i) = row.focus_in(&state.rows, self.rt.shop.as_ref()) {
                state.select(i, false);
            }
        }
    }

    pub(super) fn clear_couch_search(&mut self) {
        let state = &mut self.rt.couch;
        let anchor = std::mem::take(state.search.applied_mut(state.tab)).original;
        state.search.release_unused();
        self.reset_search_rows(anchor);
    }

    fn close_couch_search(&mut self, accept: bool, cx: &mut Cx) {
        let state = &mut self.rt.couch;
        let Some(edit) = state.search.edit.take() else {
            return;
        };
        if !accept {
            state.search.release_unused();
            self.reset_search_rows(edit.previous);
            if edit.origin != self.rt.couch.tab {
                self.couch_tab(edit.origin, cx);
            }
            return;
        }
        let applied = state.search.applied_mut(state.tab);
        if applied.query.is_empty() {
            applied.original = edit.previous;
        }
        applied.query = edit.text.trim().to_owned();
        if applied.query.is_empty() {
            if !edit.results && !edit.picked {
                self.clear_couch_search();
                return;
            }
            applied.original = Anchor::default();
            state.search.release_unused();
        }
        state.select(state.index(), false);
    }

    pub(super) fn type_couch_search(&mut self, text: &str) {
        let Some(edit) = self.rt.couch.search.edit.as_mut() else {
            return;
        };
        let room = LIMIT.saturating_sub(edit.text.chars().count());
        let before = edit.text.len();
        edit.text.extend(
            text.chars()
                .filter(|c| c.is_alphanumeric() || c.is_ascii_punctuation() || *c == ' ')
                .take(room),
        );
        if edit.text.len() != before {
            edit.results = false;
            edit.picked = false;
            self.reset_search_rows(Anchor::default());
        }
    }

    fn choose_couch_result(&mut self, cx: &mut Cx) {
        self.close_couch_search(true, cx);
        if matches!(self.rt.couch.focused(), Some(Entry::Offer(_))) {
            self.couch_activate(false, cx);
        }
    }

    pub(crate) fn couch_search_input(&mut self, press: SearchPress, cx: &mut Cx) {
        if !self.check_couch_search() || self.rt.couch.sheet.is_some() || self.popup != D::None {
            return;
        }
        if !self.couch_search_rows_valid() {
            self.couch_refresh();
            cx.notify();
            return;
        }
        let state = &mut self.rt.couch;
        let count = state.rows.len();
        let current = state.index();
        let chars = state.search.letters();
        let Some(edit) = state.search.edit.as_mut() else {
            return;
        };
        let cols = CouchSearch::COLS;
        let keys = cols * CouchSearch::ROWS;
        let button = match press {
            SearchPress::Pad(button) => button,
            SearchPress::Letter(n) if n < keys => {
                edit.key = n;
                edit.results = false;
                Pad::A
            }
            SearchPress::Result(n, painted)
                if state.rows.get(n).is_some_and(|row| row.same(&painted)) =>
            {
                edit.results = true;
                state.select(n, false);
                self.choose_couch_result(cx);
                cx.notify();
                return;
            }
            _ => return,
        };
        match button {
            Pad::B | Pad::Back => self.close_couch_search(false, cx),
            Pad::Start | Pad::A if edit.results && count > 0 => self.choose_couch_result(cx),
            Pad::Start => self.close_couch_search(true, cx),
            Pad::A => {
                if let Some(c) = chars.chars().nth(edit.key) {
                    self.type_couch_search(&c.to_string());
                }
            }
            Pad::LB => {
                edit.results = false;
                state.search.latin = !state.search.latin;
            }
            Pad::RB | Pad::X => {
                edit.results = false;
                edit.picked = false;
                if button == Pad::RB {
                    edit.text.clear();
                } else {
                    edit.text.pop();
                }
                self.reset_search_rows(Anchor::default());
            }
            Pad::Y => self.type_couch_search(" "),
            Pad::LT | Pad::RT | Pad::Up | Pad::Down
                if edit.results || matches!(button, Pad::LT | Pad::RT) =>
            {
                if count > 0 {
                    edit.picked = true;
                    if state.tab == Tab::Store {
                        edit.results = true;
                    }
                    let step = if matches!(button, Pad::LT | Pad::Up) {
                        count - 1
                    } else {
                        1
                    };
                    state.select((current + step) % count, true);
                }
            }
            Pad::Up => edit.key = (edit.key + keys - cols) % keys,
            Pad::Down => edit.key = (edit.key + cols) % keys,
            Pad::Left if edit.results => edit.results = false,
            Pad::Right if edit.results => {}
            Pad::Right if edit.key % cols == cols - 1 && count > 0 => edit.results = true,
            Pad::Left | Pad::Right => {
                let step = if button == Pad::Left { cols - 1 } else { 1 };
                edit.key = edit.key / cols * cols + (edit.key + step) % cols;
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn couch_search_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) -> bool {
        if !self.check_couch_search() {
            cx.notify();
            return true;
        }
        if self.popup != D::None || self.rt.couch.sheet.is_some() || self.rt.couch.card.is_some() {
            return false;
        }
        let key = &event.keystroke;
        let name = key.key.as_str();
        let ctrl = key.modifiers.control;
        if self.rt.couch.search.edit.is_none() {
            if ctrl && matches!(name, "f" | "а" | "k" | "л") && !event.is_held {
                self.open_couch_search(cx);
                self.rt.couch.keyboard = true;
                return true;
            }
            return false;
        }
        if key.modifiers.alt || key.modifiers.platform {
            return true;
        }
        let command = match name {
            "escape" => Some(Pad::B),
            "enter" => Some(Pad::Start),
            "tab" => Some(Pad::LB),
            "delete" => Some(Pad::RB),
            "backspace" if ctrl => Some(Pad::RB),
            "backspace" => Some(Pad::X),
            "left" => Some(Pad::Left),
            "up" | "pageup" => Some(Pad::LT),
            "down" | "pagedown" => Some(Pad::RT),
            _ => None,
        };
        if matches!(command, None | Some(Pad::RB | Pad::X)) {
            self.rt.couch.gesture.typing();
        }
        if let Some(button) = command {
            if !event.is_held || matches!(button, Pad::LT | Pad::RT | Pad::X) {
                self.couch_search_input(SearchPress::Pad(button), cx);
            }
        } else if ctrl && matches!(name, "v" | "м") && !event.is_held {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.type_couch_search(&text);
            }
        } else if !ctrl {
            let text = if name == "space" {
                Some(" ")
            } else {
                key.key_char
                    .as_deref()
                    .or_else(|| (name.chars().count() == 1).then_some(name))
            };
            if let Some(text) = text {
                self.type_couch_search(text);
            }
        }
        self.rt.couch.keyboard = true;
        cx.notify();
        true
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_search(&mut self, cx: &mut Cx) {
        self.toggle_couch(cx);
        self.couch_tab(Tab::Library, cx);
        self.open_couch_search(cx);
        self.type_couch_search("2");
        if let Some(editor) = self.rt.couch.search.edit.as_mut() {
            editor.key = 34;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[test]
    fn both_keyboards_cover_letters_and_digits_without_holes() {
        let size = CouchSearch::COLS * CouchSearch::ROWS;
        for alphabet in [RU, EN] {
            assert_eq!(alphabet.chars().count(), size);
            assert!(('0'..='9').all(|c| alphabet.contains(c)));
        }
        assert!(('а'..='я').all(|c| RU.contains(c)) && RU.contains('ё'));
        assert!(('a'..='z').all(|c| EN.contains(c)));
    }

    #[gpui::test]
    fn pad_edits_and_focuses_a_match_then_restores_the_original_tile(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.query = "на компьютере".into();
            a.begin_couch(cx);
            a.couch_tab(Tab::Library, cx);
            a.couch_input(Pad::Right, cx);
            let original = a.rt.couch.focused().unwrap().clone();
            for b in [Pad::Back, Pad::A, Pad::LB, Pad::A, Pad::Y, Pad::X] {
                a.couch_input(b, cx);
            }
            assert_eq!(a.rt.couch.search.edit.as_ref().unwrap().text, "йq");
            for b in [Pad::RB, Pad::Up, Pad::Right, Pad::A, Pad::RT] {
                a.couch_input(b, cx);
            }
            assert_eq!(a.rt.couch.search.edit.as_ref().unwrap().text, "2");
            assert_eq!(a.rt.couch.index(), 1);
            let matched = a.rt.couch.focused().unwrap().clone();
            a.couch_input(Pad::Start, cx);
            assert_eq!(a.rt.couch.query(), "2");
            for b in [Pad::Back, Pad::RB, Pad::B] {
                a.couch_input(b, cx);
            }
            assert_eq!(a.rt.couch.query(), "2");
            assert!(a.rt.couch.focused().unwrap().same(&matched));
            a.couch_input(Pad::B, cx);
            assert!(!a.rt.couch.filtered());
            assert!(a.rt.couch.focused().unwrap().same(&original));
            assert_eq!(a.query, "на компьютере");
            for b in [Pad::Back, Pad::RT, Pad::Start] {
                a.couch_input(b, cx);
            }
            assert_eq!(a.rt.couch.index(), 2);
            assert!(!a.rt.couch.filtered());
            for b in [Pad::Back, Pad::Left, Pad::Right, Pad::Down, Pad::A] {
                a.couch_input(b, cx);
            }
            assert_eq!(a.rt.couch.index(), 3);
            assert!(a.rt.couch.search.edit.is_none());
        });
    }

    #[gpui::test]
    fn alias_results_follow_visibility_filter_and_current_account(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let uid = a.games[i].uid.clone();
            a.begin_couch(cx);
            a.open_couch_search(cx);
            a.type_couch_search("киберпанк");
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Game(_,id)) if *id == uid));
            assert!(a.couch_library_rows(5).is_empty());
            let j = a.index("rdr2");
            let title = std::mem::replace(&mut a.games[j].title, "Киберпанк 2077".into());
            assert_eq!(a.couch_library_rows(0).len(), 2);
            a.rt.prefs.hidden.insert(uid.clone());
            a.refresh_hidden();
            a.couch_refresh();
            assert!(a.rt.couch.rows.is_empty());
            a.rt.prefs.hidden.remove(&uid);
            a.games[j].title = title;
            a.refresh_hidden();
            a.games[i].owned = false;
            assert!(a.couch_library_rows(0).is_empty());
            a.couch_input(Pad::Start, cx);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.search.edit.is_some());
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.search.edit.is_none());
            assert!(!a.rt.couch.filtered() && a.rt.couch.rows.is_empty());
            assert!(a.rt.couch.sheet.is_none());
        });
    }

    #[gpui::test]
    fn physical_keyboard_takes_text_instead_of_couch_shortcuts(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut a = Launcher::new(handle, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        ui.simulate_keystrokes("f11 ctrl-f x q y e escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Home
            && a.rt.couch.search.edit.is_none()));
        ui.simulate_keystrokes("e ctrl-f c y b e r x backspace");
        assert!(app.read_with(ui, |a, _| a
            .rt
            .couch
            .search
            .edit
            .as_ref()
            .is_some_and(|e| e.text == "cyber")));
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a,_|a.rt.couch.filtered() && a.rt.couch.query()=="cyber" &&
            matches!(a.rt.couch.focused(),Some(Entry::Game(i,_)) if a.games[*i].key=="cyberpunk")));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.tab == Tab::Library
            && !a.rt.couch.filtered()));
    }
}
