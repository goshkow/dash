use crate::{
    community::{Load, Tab},
    messenger::Editor,
    Cx, Launcher, D, P,
};
use gpui::{KeyDownEvent, MouseDownEvent};

pub(crate) const LIMIT: usize = 96;

#[derive(Default)]
pub(crate) struct Query {
    pub applied: String,
    pub editor: Editor,
    pub focused: bool,
}

impl Query {
    pub(crate) fn revert(&mut self) {
        if self.editor.text != self.applied {
            self.editor.select_all();
            self.editor.replace(&self.applied, LIMIT);
        }
        self.focused = false;
    }
}

impl Launcher {
    fn public_workshop(&self, app: u32) -> bool {
        let h = &self.rt.community;
        self.page == P::Community(app)
            && h.app == app
            && h.tab == Tab::Workshop
            && !h.subscriptions.active
            && self.popup == D::None
            && !self.rt.couch.active
    }
    pub(crate) fn reconcile_workshop_search(&mut self) {
        if self.rt.community.workshop_query.focused && !self.public_workshop(self.rt.community.app)
        {
            self.rt.community.workshop_query.revert();
        }
    }
    pub(crate) fn focus_workshop_search(&mut self, app: u32, e: Option<&MouseDownEvent>) {
        if !self.public_workshop(app) {
            return;
        }
        let q = &mut self.rt.community.workshop_query;
        if let Some(e) = e.filter(|e| e.click_count == 1) {
            q.editor.place(e.position.x, e.modifiers.shift);
        } else {
            q.editor.select_all();
            self.scroll = 0.;
            self.target = 0.;
        }
        q.focused = true;
    }
    pub(crate) fn submit_workshop_search(&mut self, app: u32, clear: bool, cx: &mut Cx) {
        if !self.public_workshop(app) || self.community_game(app).is_none() {
            return;
        }
        let h = &mut self.rt.community;
        let q = &mut h.workshop_query;
        let text = if clear {
            String::new()
        } else {
            q.editor
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let changed = text != q.applied;
        q.applied = text;
        q.revert();
        if changed || matches!(h.workshop, Load::Error(_)) {
            h.workshop_page = 0;
            h.workshop = Load::Idle;
            self.scroll = 0.;
            self.target = 0.;
            self.community_lists(cx);
        }
        cx.notify();
    }
    pub(crate) fn workshop_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) -> bool {
        let app = self.rt.community.app;
        if !self.public_workshop(app) {
            return false;
        }
        let key = &e.keystroke;
        let q = &mut self.rt.community.workshop_query;
        match key.key.as_str() {
            "k" | "f" if key.modifiers.control => self.focus_workshop_search(app, None),
            "escape" if q.focused => q.revert(),
            "escape" if !q.applied.is_empty() => self.submit_workshop_search(app, true, cx),
            _ if !q.focused => return false,
            "enter" if key.modifiers.alt => return false,
            "enter" => self.submit_workshop_search(app, false, cx),
            _ => {
                q.editor.edit(key, LIMIT, cx);
            }
        }
        cx.notify();
        true
    }
}
