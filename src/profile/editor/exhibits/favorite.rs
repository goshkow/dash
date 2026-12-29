//! FavoriteGameShowcaseOnGameChange changes only appid for one purchase.
//! Never synthesize a control for a different showcase, slot or purchase.
use super::*;
use crate::messenger::Editor;

const PAGE: usize = 4;

#[cfg(test)]
mod tests {
    use super::super::tests::{example, ready};
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[test]
    fn favorite_requires_one_exact_hidden_control_for_the_purchase() {
        let name = "rgShowcaseConfig[6_94][0][appid]";
        for html in [
            example().replace(name, "rgShowcaseConfig[6_94][1][appid]"),
            example().replace(name, "rgShowcaseConfig[6_93][0][appid]"),
            example().replace(name, "rgShowcaseConfig[6][0][appid]"),
            example().replace("value='11'", "value='4294967296'"),
            example().replace("value='11'", "value='12' readonly"),
            example().replace("value='11'", "value='12' disabled"),
            example().replace(
                "value='11'>",
                &format!("value='11'><input name='{name}' value='1'>"),
            ),
        ] {
            let (mut form, _) = Form::parse(&html).unwrap();
            let original = form.fields();
            assert_eq!(form.favorite(Key(6, 94)), None);
            form.set_favorite(Key(6, 94), 91);
            assert_eq!(form.fields(), original);
        }
    }

    #[test]
    fn aliases_cannot_replace_the_favorite_via_an_unrelated_submission() {
        for name in [
            "rgShowcaseConfig",
            "rgShowcaseConfig[]",
            "rgShowcaseConfig[6]",
            "rgShowcaseConfig[6_94][0]",
            "rgShowcaseConfig[6_94][0][appid][]",
        ] {
            let extra = format!("<input type='hidden' name='{name}' value='17'>");
            let html = example().replace(
                "<div id='showcases'>",
                &format!("<div id='showcases'>{extra}"),
            );
            let (mut form, _) = Form::parse(&html).unwrap();
            assert!(form.loaded_phase() == Phase::ReadOnly);
            form.order.swap(0, 1);
            assert_eq!(form.submission_fields(), Err(Error::Invalid));
        }
    }

    #[test]
    fn favorite_preserves_other_slots_and_requires_reread() {
        let mut s = ready();
        let k = Key(6, 94);
        s.games = Some(Picker::new(k, 0, vec![Entry::new(73, "Game", 0)]));
        s.edit(Action::ChooseGame(73));
        assert!(s.dirty() && s.changed(1) && !s.changed(0));
        assert_eq!(s.draft.favorite(Key(6, 0)), Some(42));
        let fields = s.draft.fields();
        let mut expected = s.base.fields();
        expected[6].1 = "73".into();
        assert_eq!(fields, expected);
        assert_eq!(verified(&s.base, &fields), Err(Error::Unconfirmed));
        s.edit(Action::Swap(1, 0));
        assert_eq!(s.draft.favorite(s.draft.order[0]), Some(73));
        s.edit(Action::Reset);
        assert!(s.game_selection(k, 0).is_none() && !s.dirty());
    }

    #[test]
    fn favorite_search_filters_before_paging_and_limits_selection_to_visible_rows() {
        let mut s = ready();
        let mut page = Picker::new(
            Key(6, 0),
            0,
            (1..=7)
                .map(|id| Entry::new(id, &format!("Мир {id}"), 0))
                .collect(),
        );
        page.step(true);
        assert_eq!(page.visible().count(), 3);
        page.search.text = " мИр 7 ".into();
        page.filter();
        assert_eq!((page.page, page.pages()), (0, 1));
        assert_eq!(page.visible().next().unwrap().app, 7);
        s.games = Some(page);
        s.edit(Action::ChooseGame(3));
        assert!(!s.dirty());
    }

    #[gpui::test]
    fn favorite_excludes_borrowed_and_hidden_games_and_rechecks_at_submission(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            let _transport = app.rt.steam.test_update_catalog(57, 42);
            app.goto(crate::P::Showcase);
            app.begin_steam_editor(false, Tab::Exhibits, cx);
            app.rt.decorations.editor.exhibits = ready();
            let k = Key(6, 0);
            assert_eq!(app.exhibit_games(k, 0).pages(), 0);
            app.rt.steam.set_test_personal(57, 100);
            app.rt.prefs.private.insert("steam:57".into());
            assert_eq!(app.exhibit_games(k, 0).pages(), 0);
            app.rt.prefs.private.clear();
            assert_eq!(app.exhibit_games(k, 0).visible().next().unwrap().app, 57);
            let click = |app: &mut Launcher, action: Action, cx: &mut Cx| {
                app.exhibit_action(app.rt.decorations.editor.exhibits.token, action, cx)
            };
            click(app, Action::Games(k, 0), cx);
            click(app, Action::ChooseGame(57), cx);
            click(app, Action::Review, cx);
            assert!(app.rt.decorations.editor.exhibits.phase == Phase::Review);
            app.rt.steam.licenses_changing = true;
            click(app, Action::Submit, cx);
            let s = &app.rt.decorations.editor.exhibits;
            assert!(s.phase == Phase::Ready && s.note.is_some() && s.dirty());
        });
    }
}

impl Form {
    pub fn favorite(&self, k: Key) -> Option<u32> {
        if k.0 != 6 {
            return None;
        }
        let config = self.configs.get(&k)?;
        let (name, value) = config.fields.get(config.game?)?;
        if !(k.1 == 0 && name == "rgShowcaseConfig[6][0][appid]"
            || *name == format!("rgShowcaseConfig[6_{}][0][appid]", k.1))
            || config
                .fields
                .iter()
                .filter(|(n, _)| n.ends_with("[appid]"))
                .count()
                != 1
            || self
                .common
                .fields
                .iter()
                .chain(
                    self.configs
                        .iter()
                        .filter(|(key, _)| **key != k)
                        .flat_map(|(_, c)| c.fields.iter()),
                )
                .any(|(n, _)| n == name)
        {
            return None;
        }
        if value.is_empty() {
            return Some(0);
        }
        value
            .parse::<u32>()
            .ok()
            .filter(|id| id.to_string() == *value)
    }

    pub(super) fn set_favorite(&mut self, k: Key, app: u32) {
        if app == 0 || !self.order.contains(&k) || self.favorite(k).is_none() {
            return;
        }
        if let Some(config) = self.configs.get_mut(&k) {
            if let Some(field) = config.game.and_then(|i| config.fields.get_mut(i)) {
                field.1 = app.to_string();
            }
        }
    }
}

pub(super) fn sample() -> Config {
    Config {
        fields: vec![("rgShowcaseConfig[6][0][appid]".into(), "367520".into())],
        game: Some(0),
        ..Default::default()
    }
}

#[derive(Clone)]
pub struct Entry {
    pub app: u32,
    pub name: String,
    pub minutes: u32,
    search: String,
}

impl Entry {
    fn new(app: u32, name: &str, minutes: u32) -> Self {
        Self {
            app,
            name: name.into(),
            minutes,
            search: name.to_lowercase(),
        }
    }
}

pub struct Picker {
    pub key: Key,
    pub slot: usize,
    pub search: Editor,
    pub page: usize,
    entries: Vec<Entry>,
    matches: Vec<usize>,
    slots: Vec<Option<u32>>,
    pub(super) used: Vec<(usize, Entry)>,
}

impl Picker {
    fn new(key: Key, slot: usize, entries: Vec<Entry>) -> Self {
        Self {
            key,
            slot,
            search: Editor::default(),
            page: 0,
            matches: (0..entries.len()).collect(),
            entries,
            slots: vec![],
            used: vec![],
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.matches
            .iter()
            .skip(self.page * PAGE)
            .take(PAGE)
            .map(|&i| &self.entries[i])
    }

    pub fn can_clear(&self) -> bool {
        self.key.0 == 2
            && self
                .slots
                .get(self.slot)
                .is_some_and(|id| matches!(id, Some(1..)))
    }

    pub fn can_exchange(&self, to: usize) -> bool {
        self.key.0 == 2
            && self
                .slots
                .get(self.slot)
                .zip(self.slots.get(to))
                .is_some_and(|(a, b)| a.is_some() && b.is_some() && a != b)
    }

    pub fn pages(&self) -> usize {
        self.matches.len().div_ceil(PAGE)
    }

    pub(super) fn step(&mut self, forward: bool) {
        self.page = if forward {
            (self.page + 1).min(self.pages().saturating_sub(1))
        } else {
            self.page.saturating_sub(1)
        };
    }

    fn filter(&mut self) {
        let needle = self.search.text.trim().to_lowercase();
        self.matches.clear();
        self.matches.extend(
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, row)| row.search.contains(&needle))
                .map(|(i, _)| i),
        );
        self.page = 0;
    }
}

impl State {
    pub fn collection_title(&self, k: Key, app: u32) -> Option<&str> {
        self.choices
            .iter()
            .find(|((key, _), game)| *key == k && game.app == app)
            .map(|(_, game)| game.name.as_str())
            .or_else(|| {
                self.previews
                    .get(&k)?
                    .items
                    .iter()
                    .find(|game| game.app == app)
                    .map(|g| g.title.as_str())
            })
            .filter(|s| !s.is_empty())
    }

    pub fn game_selection(&self, k: Key, slot: usize) -> Option<&Entry> {
        self.choices
            .get(&(k, slot))
            .filter(|game| self.draft.selected_app(k, slot) == Some(game.app))
    }

    pub(super) fn games_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        let Some(p) = &mut self.games else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "escape" => self.games = None,
            "pageup" => p.step(false),
            "pagedown" => p.step(true),
            _ => {
                p.search.edit(&event.keystroke, 96, cx);
                p.filter();
            }
        }
        self.token = token();
        cx.notify();
        true
    }
}

impl Launcher {
    fn eligible_favorites(&self, mut add: impl FnMut(u32, &str, u32)) {
        let visible = self.profile_game_filter();
        if self.rt.decorations.editor.exhibits.demo {
            for (id, name, minutes) in [
                (1091500, "Cyberpunk 2077", 4440),
                (367520, "Hollow Knight", 1740),
                (1174180, "Red Dead Redemption 2", 3480),
                (1145360, "Hades", 835),
            ] {
                if visible(id, name) {
                    add(id, name, minutes);
                }
            }
            return;
        }
        let steam = &self.rt.steam;
        let Some(games) = steam.games.as_ref().filter(|_| steam.grant_catalog_ready()) else {
            return;
        };
        for g in games.iter() {
            if g.appid != 0
                && !g.name.trim().is_empty()
                && g.app_type.as_deref() == Some("game")
                && steam.personal_license(g.appid, None)
                && visible(g.appid, &g.name)
            {
                add(g.appid, &g.name, g.playtime_forever.max(0) as u32);
            }
        }
    }

    pub(super) fn exhibit_games(&self, k: Key, slot: usize) -> Picker {
        let mut entries = Vec::new();
        let taken = self
            .rt
            .decorations
            .editor
            .exhibits
            .draft
            .collection(k)
            .unwrap_or_default();
        let mut used = vec![];
        let mut slots: Vec<_> = taken.iter().map(|&id| (id == 0).then_some(0)).collect();
        self.eligible_favorites(|id, title, minutes| {
            if let Some(i) = taken.iter().position(|&n| n == id) {
                slots[i] = Some(id);
                used.push((i, Entry::new(id, title, minutes)));
            }
            if !taken
                .iter()
                .enumerate()
                .any(|(i, &app)| i != slot && app == id)
            {
                entries.push(Entry::new(id, title, minutes))
            }
        });
        entries.sort_by(|a, b| {
            b.minutes
                .cmp(&a.minutes)
                .then(a.search.cmp(&b.search))
                .then(a.app.cmp(&b.app))
        });
        let mut picker = Picker::new(k, slot, entries);
        picker.slots = slots;
        picker.used = used;
        picker
    }

    pub(crate) fn exhibit_game_cursor(&mut self, stamp: u64, e: &gpui::MouseDownEvent) {
        if let Some(games) = self
            .exhibit_writing()
            .filter(|s| s.token == stamp)
            .and_then(|s| s.games.as_mut())
        {
            games.search.place(e.position.x, e.modifiers.shift);
        }
    }

    pub(super) fn exhibit_games_current(&self, action: Action) -> bool {
        let s = &self.rt.decorations.editor.exhibits;
        let mut ids = match action {
            Action::ChooseGame(id) => vec![id],
            Action::Exchange(to) => {
                let Some(p) = s.games.as_ref().filter(|p| p.can_exchange(to)) else {
                    return false;
                };
                [p.slots[p.slot], p.slots[to]]
                    .into_iter()
                    .flatten()
                    .filter(|&id| id != 0)
                    .collect()
            }
            Action::ClearSlot => {
                let Some(p) = s.games.as_ref().filter(|p| p.can_clear()) else {
                    return false;
                };
                p.slots[p.slot].into_iter().collect()
            }
            _ => s.draft.changed_games(&s.base),
        };
        if ids.is_empty() {
            return true;
        }
        self.eligible_favorites(|app, _, _| ids.retain(|&id| id != app));
        ids.is_empty()
    }

    pub(super) fn pick_only_exhibit_game(&mut self, cx: &mut Cx) {
        let s = &self.rt.decorations.editor.exhibits;
        if let Some(page) = s.games.as_ref().filter(|p| p.matches.len() == 1) {
            self.exhibit_action(
                s.token,
                Action::ChooseGame(page.entries[page.matches[0]].app),
                cx,
            );
        }
    }
}
