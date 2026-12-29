//! A list position alone does not identify an achievement after a refresh.
//! Keep the original service index and check its contents at activation.
use super::*;
use crate::messenger::Editor;
use gpui::ScrollHandle;
use std::sync::atomic::{AtomicU64, Ordering};

const LIMIT: usize = 96;
pub(super) const ROW_HEIGHT: f32 = 78.;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Pick {
    n: usize,
    title: String,
    description: String,
    earned: bool,
}

impl Pick {
    pub(super) fn new(n: usize, item: &Award) -> Self {
        Self {
            n,
            title: item.name.clone(),
            description: if award_secret(item) {
                String::new()
            } else {
                item.description.clone()
            },
            earned: item.earned,
        }
    }

    fn matches(&self, item: &Award) -> bool {
        self.earned == item.earned
            && self.title == item.name
            && (award_secret(item) || self.description == item.description)
    }

    fn current(&self, order: &[usize], rows: &[Award]) -> Option<usize> {
        if !self.matches(rows.get(self.n)?) {
            return None;
        }
        order.iter().position(|&n| n == self.n)
    }
}

#[derive(Clone)]
pub(super) enum Action {
    Clear,
    Filter(AwardFilter),
    Open(Pick),
    Back,
    Step(isize),
}

#[derive(Clone)]
pub(in crate::overlay) struct Command {
    version: u64,
    action: Action,
}

#[derive(Default)]
pub(in crate::overlay) struct Browser {
    source: Option<Source>,
    pub(in crate::overlay) version: u64,
    pub(super) filter: AwardFilter,
    pub(in crate::overlay) editor: Editor,
    pub(in crate::overlay) focused: bool,
    pub(super) selected: Option<Pick>,
    pub(super) list: UniformListScrollHandle,
    pub(super) reader: Option<ScrollHandle>,
}

impl Browser {
    pub(super) fn bind(&mut self, source: &Source) {
        if self.source.as_ref() != Some(source) {
            *self = Self {
                source: Some(source.clone()),
                ..Default::default()
            };
            self.changed();
        }
    }

    fn changed(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.version = NEXT.fetch_add(1, Ordering::Relaxed);
    }

    pub(in crate::overlay) fn reading(&self) -> bool {
        self.reader.is_some()
    }

    pub(super) fn reader_index(&self, source: &Source, rows: &[Award]) -> Option<usize> {
        let pick = self.selected.as_ref()?;
        (self.reading() && self.source.as_ref() == Some(source) && pick.matches(rows.get(pick.n)?))
            .then_some(pick.n)
    }

    pub(super) fn intent(&self, action: Action) -> Intent {
        Intent::Awards(Command {
            version: self.version,
            action,
        })
    }

    pub(in crate::overlay) fn cycle_filter(&self, forward: bool) -> Intent {
        use AwardFilter::*;
        self.intent(Action::Filter(match (self.filter, forward) {
            (All, true) | (Earned, false) => Locked,
            (Locked, true) | (All, false) => Earned,
            _ => All,
        }))
    }

    pub(super) fn rows(&self, awards: &[Award]) -> Vec<usize> {
        let mut rows = self.filter.rows(awards);
        let query = self.editor.text.trim().to_lowercase();
        if !query.is_empty() {
            rows.retain(|&n| {
                let item = &awards[n];
                if award_secret(item) {
                    return "скрытое достижение".contains(&query);
                }
                item.name.to_lowercase().contains(&query)
                    || item.description.to_lowercase().contains(&query)
            });
        }
        rows
    }

    pub(super) fn reconcile(&mut self, order: &[usize], awards: &[Award]) -> Option<usize> {
        let position = self.selected.as_ref()?.current(order, awards);
        if position.is_none() {
            self.selected = None;
            self.reader = None;
            self.changed();
        }
        position
    }

    fn select(&mut self, order: &[usize], awards: &[Award], row: usize) {
        let Some(&n) = order.get(row) else {
            self.selected = None;
            return;
        };
        self.selected = Some(Pick::new(n, &awards[n]));
        self.list.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    fn reset_rows(&mut self, awards: &[Award]) {
        self.list = UniformListScrollHandle::new();
        self.select(&self.rows(awards), awards, 0);
        self.changed();
    }

    pub(super) fn apply(&mut self, action: &Action, awards: &[Award]) {
        match action {
            Action::Filter(filter) if !self.reading() && self.filter != *filter => {
                self.filter = *filter;
                self.reset_rows(awards);
            }
            Action::Clear if !self.reading() => {
                self.editor = Editor::default();
                self.focused = false;
                self.reset_rows(awards);
            }
            Action::Open(pick) if !self.reading() => {
                let order = self.rows(awards);
                if pick.current(&order, awards).is_none() {
                    return;
                }
                self.focused = false;
                self.selected = Some(pick.clone());
                self.reader = Some(ScrollHandle::new());
                self.changed();
            }
            Action::Step(delta) if self.reading() => {
                let order = self.rows(awards);
                let Some(row) = self.reconcile(&order, awards) else {
                    return;
                };
                let next = row.saturating_add_signed(*delta);
                if row != next && next < order.len() {
                    self.select(&order, awards, next);
                    self.reader = Some(ScrollHandle::new());
                    self.changed();
                }
            }
            Action::Back if self.reading() => {
                self.reader = None;
                self.changed();
            }
            _ => {}
        }
    }
}

impl Panel {
    fn award_rows<'a>(&self, app: &'a Launcher) -> Option<&'a [Award]> {
        if !self.awards_visible()
            || (self.workspace.active && self.workspace.top() != Some(workspace::Win::Awards))
        {
            return None;
        }
        let i = self.award_game(app)?;
        let (source, _) = player(app, i)?;
        (self.achievements.source.as_ref() == Some(&source)).then(|| app.active_awards(i))
    }

    pub(in crate::overlay) fn award_command(&mut self, cmd: &Command, cx: &mut Context<Self>) {
        if cmd.version != self.achievements.version {
            return;
        }
        let Some(awards) = self.award_rows(self.owner.read(cx)) else {
            return;
        };
        self.achievements.apply(&cmd.action, awards);
        cx.notify();
    }

    pub(in crate::overlay) fn set_award_query(
        &mut self,
        text: &str,
        version: u64,
        cx: &mut Context<Self>,
    ) {
        if self.achievements.version != version || self.achievements.reading() {
            return;
        }
        let Some(rows) = self.award_rows(self.owner.read(cx)) else {
            return;
        };
        let state = &mut self.achievements;
        state.editor = Editor::default();
        state.editor.replace(text, LIMIT);
        state.focused = false;
        state.reset_rows(rows);
        cx.notify();
    }

    pub(in crate::overlay) fn award_key(
        &mut self,
        event: &KeyDownEvent,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let ctrl = key.modifiers.control;
        if key.modifiers.alt
            || key.modifiers.platform
            || !self.focus.is_focused(w)
            || matches!(key.key.as_str(), "tab" | "f4")
        {
            return false;
        }
        let Some(awards) = self.award_rows(self.owner.read(cx)) else {
            return false;
        };
        let state = &mut self.achievements;
        if let Some(reader) = &state.reader {
            match key.key.as_str() {
                "escape" | "backspace" if !event.is_held => state.apply(&Action::Back, awards),
                "left" | "right" if !ctrl => state.apply(
                    &Action::Step(if key.key == "left" { -1 } else { 1 }),
                    awards,
                ),
                name => crate::overlay::reading::scroll_text(reader, name),
            }
        } else {
            match key.key.as_str() {
                "escape" if !event.is_held && (state.focused || !state.editor.text.is_empty()) => {
                    state.apply(&Action::Clear, awards)
                }
                "f" | "k" if ctrl => {
                    state.focused = true;
                    state.editor.select_all();
                }
                "up" | "down" | "pageup" | "pagedown" if !ctrl => {
                    let order = state.rows(awards);
                    let step = if key.key.starts_with("page") {
                        let height = state.list.0.borrow().base_handle.bounds().size.height;
                        ((f32::from(height) / ROW_HEIGHT).floor() as isize).max(1)
                    } else {
                        1
                    };
                    let up = key.key.ends_with("up");
                    let last = order.len().saturating_sub(1);
                    let row =
                        state
                            .reconcile(&order, awards)
                            .map_or(if up { last } else { 0 }, |n| {
                                n.saturating_add_signed(if up { -step } else { step })
                                    .min(last)
                            });
                    state.select(&order, awards, row);
                }
                "enter" if !event.is_held && !ctrl => {
                    let order = state.rows(awards);
                    if state.selected.is_none() {
                        state.select(&order, awards, 0);
                    }
                    if let Some(pick) = state.selected.clone() {
                        state.apply(&Action::Open(pick), awards);
                    }
                }
                "escape" | "enter" => return false,
                _ if !state.focused && ctrl => return false,
                _ => {
                    let before = state.editor.text.clone();
                    state.editor.edit(key, LIMIT, cx);
                    if state.editor.text != before {
                        state.focused = true;
                        let app = self.owner.read(cx);
                        if let Some(i) = self.session.game(app) {
                            state.reset_rows(app.active_awards(i));
                        }
                    } else if !state.focused {
                        return false;
                    }
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}

#[cfg(feature = "previews")]
pub(in crate::overlay) fn preview(app: &Launcher, session: &Session, tab: Tab) -> Browser {
    let mut state = Browser::default();
    if tab != Tab::Awards {
        return state;
    }
    let Some(i) = session.game(app) else {
        return state;
    };
    let Some((source, _)) = player(app, i) else {
        return state;
    };
    state.bind(&source);
    let rows = app.active_awards(i);
    match std::env::var("DASH_PREVIEW_OVERLAY_AWARD").as_deref() {
        Ok("detail") => {
            if let Some((n, a)) = rows
                .iter()
                .enumerate()
                .filter(|(_, a)| !award_secret(a))
                .max_by_key(|(_, a)| a.description.len())
            {
                state.apply(&Action::Open(Pick::new(n, a)), rows);
            }
        }
        Ok("search") => {
            if let Some(word) = rows
                .iter()
                .filter(|a| !award_secret(a))
                .flat_map(|a| a.description.split_whitespace())
                .find(|s| s.len() >= 8)
            {
                state.editor.replace(word, LIMIT);
                state.focused = true;
                state.reset_rows(rows);
            }
        }
        _ => {}
    }
    state
}
