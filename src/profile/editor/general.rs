//! Edit the private Steam form verbatim. Public profile HTML is display-only.
use super::{format::Format, Tab};
use crate::{
    accounts,
    messenger::Editor,
    profile::community_edit::{
        Error, General, Session, CUSTOM_URL_LIMIT, REAL_NAME_LIMIT, SUMMARY_LIMIT,
    },
    Cx, Launcher, D,
};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    Offline,
    Loading,
    Draft,
    Review,
    Saving,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Real,
    Url,
    Summary,
}

impl Field {
    pub const ALL: [Self; 3] = [Self::Real, Self::Url, Self::Summary];

    fn limit(self) -> usize {
        match self {
            Self::Real => REAL_NAME_LIMIT,
            Self::Url => CUSTOM_URL_LIMIT,
            Self::Summary => SUMMARY_LIMIT,
        }
    }

    fn value(self, form: &General) -> &str {
        match self {
            Self::Real => &form.real_name,
            Self::Url => &form.custom_url,
            Self::Summary => &form.summary,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Reload,
    Reset,
    Review,
    Back,
    Save,
}

#[derive(Default)]
pub(crate) struct State {
    revision: u64,
    owner: u64,
    session: Option<Session>,
    before: General,
    inputs: [Editor; 3],
    pub token: u64,
    pub demo: bool,
    pub phase: Phase,
    pub focus: Option<Field>,
    pub notice: Option<&'static str>,
}

impl State {
    fn enter(&mut self, phase: Phase) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.token = NEXT.fetch_add(1, Ordering::Relaxed);
        self.phase = phase;
        self.focus = None;
        self.notice = None;
    }

    pub(crate) fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub fn input(&self, field: Field) -> &Editor {
        &self.inputs[field as usize]
    }

    pub fn changed(&self, field: Field) -> bool {
        self.input(field).text != field.value(&self.before)
    }

    pub(crate) fn dirty(&self) -> bool {
        Field::ALL.into_iter().any(|field| self.changed(field))
    }

    fn reset(&mut self) {
        self.enter(Phase::Draft);
        self.inputs = [Editor::default(), Editor::default(), Editor::message()];
        for field in Field::ALL {
            // Loading through the single-line clipboard path would strip markup
            // whitespace and could silently drop a long existing description.
            self.inputs[field as usize].text = field.value(&self.before).to_owned();
        }
    }

    fn draft(&self) -> General {
        General {
            real_name: self.input(Field::Real).text.clone(),
            custom_url: self.input(Field::Url).text.clone(),
            summary: self.input(Field::Summary).text.clone(),
            hide_awards: self.before.hide_awards,
        }
    }

    pub fn address(&self, original: bool) -> Option<String> {
        let url = if original {
            &self.before.custom_url
        } else {
            &self.input(Field::Url).text
        };
        if url.is_empty() {
            return Some(format!(
                "https://steamcommunity.com/profiles/{}",
                self.owner
            ));
        }
        let check = General {
            custom_url: url.clone(),
            ..Default::default()
        };
        check
            .valid()
            .then(|| format!("https://steamcommunity.com/id/{url}"))
    }

    fn edit(&mut self, action: Action) {
        match (self.phase, action) {
            (Phase::Draft, Action::Reset) => self.reset(),
            (Phase::Draft, Action::Review) if self.dirty() => {
                if self.draft().valid() {
                    self.enter(Phase::Review);
                } else {
                    self.notice = Some(Error::Invalid.message());
                }
            }
            (Phase::Review, Action::Back) => self.enter(Phase::Draft),
            _ => {}
        }
    }

    // Chat paste normalises tabs to spaces. They are significant in BBCode
    // code blocks, so apply the full replacement or leave the draft alone.
    fn paste_summary(input: &mut Editor, text: &str) -> bool {
        if text.len() > SUMMARY_LIMIT * 4 {
            return false;
        }
        let selection = input.range();
        let inserted = text.replace("\r\n", "\n");
        let keep = input.text.chars().count() - input.text[selection.clone()].chars().count();
        if inserted.chars().count() > SUMMARY_LIMIT.saturating_sub(keep)
            || inserted
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
        {
            return false;
        }
        let caret = selection.start + inserted.len();
        input.text.replace_range(selection, &inserted);
        input.go(caret, false);
        true
    }

    fn key(&mut self, key: &gpui::Keystroke, cx: &mut gpui::App) -> bool {
        let name = key.key.as_str();
        if self.phase == Phase::Review {
            if name == "escape" {
                self.edit(Action::Back);
            }
            return matches!(name, "escape" | "enter" | "tab");
        }
        if self.phase != Phase::Draft {
            return false;
        }
        if name == "tab" {
            let back = key.modifiers.shift;
            let i = self.focus.map_or(if back { 0 } else { 2 }, |f| f as usize);
            self.focus = Some(Field::ALL[(i + if back { 2 } else { 1 }) % 3]);
            return true;
        }
        let Some(field) = self.focus else {
            return false;
        };
        if name == "escape" {
            self.focus = None;
            return true;
        }
        if name == "enter" && (field != Field::Summary || key.modifiers.control) {
            self.edit(Action::Review);
            return true;
        }
        let input = &mut self.inputs[field as usize];
        let accepted = match name {
            "enter" => input.replace("\n", field.limit()),
            "v" | "insert"
                if field == Field::Summary
                    && ((name == "v" && key.modifiers.control)
                        || (name == "insert" && key.modifiers.shift)) =>
            {
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .is_none_or(|text| Self::paste_summary(input, &text))
            }
            "home" | "end" if key.modifiers.control => {
                input.go(
                    if name == "home" { 0 } else { input.text.len() },
                    key.modifiers.shift,
                );
                true
            }
            _ if field == Field::Summary && Format::shortcut(key).is_some() => {
                Format::shortcut(key).is_some_and(|tag| tag.apply(input, field.limit()))
            }
            _ => input.edit(key, field.limit(), cx),
        };
        self.notice =
            (!accepted).then_some("Не удалось вставить текст. Проверьте длину и символы.");
        true
    }
}

impl Launcher {
    pub(crate) fn load_editor_general(&mut self, cx: &mut Cx) {
        if !self.editor_open() || self.rt.decorations.editor.tab != Tab::General {
            return;
        }
        let mut state = State {
            revision: self.editor_revision(),
            owner: self.rt.steam.id.unwrap_or_default(),
            demo: self.demo || cfg!(any(test, feature = "previews")),
            ..Default::default()
        };
        if state.demo {
            if let Some(details) = self.rt.decorations.get(state.owner) {
                state.before.real_name.clone_from(&details.real);
                state.before.summary.clone_from(&details.description);
                state.before.custom_url = "player".into();
            }
            #[cfg(feature = "previews")]
            if self.demo && std::env::var("DASH_PREVIEW_EDIT").as_deref() == Ok("markup") {
                state.before.summary = "[h1]Вечера в кооперативе[/h1]\nСобираю команду для [b]ARC Raiders[/b]. Играю [i]после 20:00[/i].\n[quote]Напишите мне в Steam, если хотите присоединиться.[/quote]".into();
            }
            state.reset();
        } else {
            state.session = Session::capture(self);
        }
        self.rt.decorations.editor.general = state;
        if !self.rt.decorations.editor.general.demo {
            self.request_general(None, cx);
        }
        cx.notify();
    }

    fn general_current(&self, token: u64) -> bool {
        let editor = &self.rt.decorations.editor;
        let s = &editor.general;
        self.editor_open()
            && editor.tab == Tab::General
            && s.revision == self.editor_revision()
            && s.token == token
            && self.rt.steam.id == Some(s.owner)
            && s.session
                .as_ref()
                .is_none_or(|session| session.matches(self))
    }

    fn general_interactive(&self, token: u64) -> bool {
        self.popup == D::None
            && !self.wardrobe_open()
            && self.name_edit().is_none()
            && self.rt.decorations.editor.discard.is_none()
            && self.general_current(token)
    }

    pub(crate) fn general_editor_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        if !self.general_interactive(self.rt.decorations.editor.general.token)
            || !self.rt.decorations.editor.general.key(&e.keystroke, cx)
        {
            return false;
        }
        cx.notify();
        true
    }

    pub(crate) fn format_summary(&mut self, token: u64, tag: Format, cx: &mut Cx) {
        if !self.general_interactive(token) {
            return;
        }
        let s = &mut self.rt.decorations.editor.general;
        if s.phase != Phase::Draft {
            return;
        }
        s.focus = Some(Field::Summary);
        s.notice = (!tag.apply(&mut s.inputs[Field::Summary as usize], SUMMARY_LIMIT))
            .then_some("Для разметки не хватает места. Сократите текст.");
        cx.notify();
    }

    pub(crate) fn general_cursor(
        &mut self,
        token: u64,
        field: Field,
        position: gpui::Point<gpui::Pixels>,
        extend: bool,
        all: bool,
    ) {
        if !self.general_interactive(token) {
            return;
        }
        let s = &mut self.rt.decorations.editor.general;
        if s.phase != Phase::Draft {
            return;
        }
        s.focus = Some(field);
        let input = &mut s.inputs[field as usize];
        if all {
            input.select_all()
        } else {
            input.place_at(position, extend)
        }
    }

    pub(crate) fn general_action(&mut self, token: u64, action: Action, cx: &mut Cx) {
        if !self.general_interactive(token) {
            return;
        }
        let s = &self.rt.decorations.editor.general;
        match action {
            Action::Reload if matches!(s.phase, Phase::Offline | Phase::Draft) && !s.dirty() => {
                self.load_editor_general(cx);
            }
            Action::Save if s.phase == Phase::Review && !s.demo && s.dirty() => {
                let draft = s.draft();
                if draft.valid() {
                    self.request_general(Some(draft), cx);
                }
            }
            _ => self.rt.decorations.editor.general.edit(action),
        }
        cx.notify();
    }

    fn request_general(&mut self, draft: Option<General>, cx: &mut Cx) {
        let state = &mut self.rt.decorations.editor.general;
        if state.demo || self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let saving = draft.is_some();
        let (Some(session), Some(service)) = (state.session.clone(), accounts::service()) else {
            state.enter(if saving { Phase::Draft } else { Phase::Offline });
            state.notice = Some("Нет подключения к сообществу Steam.");
            return;
        };
        state.enter(if saving {
            Phase::Saving
        } else {
            Phase::Loading
        });
        let token = state.token;
        let before = state.before.clone();
        let task = service.spawn(async move {
            match draft {
                Some(after) => session.save(&before, &after).await,
                None => {
                    let form = session.load().await?;
                    form.valid().then_some(form).ok_or(Error::Invalid)
                }
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(if saving {
                Error::Unconfirmed
            } else {
                Error::Unavailable
            }));
            let _ = weak.update(cx, |app, cx| {
                if !app.general_current(token) {
                    return;
                }
                let s = &mut app.rt.decorations.editor.general;
                match result {
                    Ok(form) => {
                        s.before = form;
                        s.reset();
                        if saving {
                            s.notice = Some("Изменения сохранены в Steam.");
                            app.editor_saved(cx);
                        }
                    }
                    Err(error) => {
                        s.enter(if saving { Phase::Draft } else { Phase::Offline });
                        s.notice = Some(error.message());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, KeyDownEvent, Keystroke, TestAppContext};
    use std::time::Instant;

    const OWNER: u64 = 0x0110_0001_0000_0001;

    fn form() -> State {
        let mut s = State {
            owner: OWNER,
            before: General {
                real_name: "Иван".into(),
                custom_url: "player-2".into(),
                summary: "  [b]Мир — это я[/b]\n[code]\tfoo()\n[/code]\n".into(),
                hide_awards: true,
            },
            ..Default::default()
        };
        s.reset();
        s
    }

    #[test]
    fn changing_one_field_keeps_raw_bbcode_and_awards_intact() {
        let mut s = form();
        assert_eq!(s.draft(), s.before);
        s.edit(Action::Review);
        assert!(s.phase == Phase::Draft && !s.dirty());
        s.inputs[Field::Real as usize].select_all();
        assert!(s.inputs[Field::Real as usize].replace("Иван 🙂", REAL_NAME_LIMIT));
        assert!(s.dirty() && s.changed(Field::Real));
        let after = s.draft();
        assert_eq!(after.real_name, "Иван 🙂");
        assert_eq!(after.summary, s.before.summary);
        assert!(after.hide_awards);
        let stamp = s.token;
        s.edit(Action::Review);
        assert!(s.phase == Phase::Review);
        assert_ne!(stamp, s.token);
        s.edit(Action::Reset);
        assert_eq!(s.draft(), after);
        s.edit(Action::Back);
        s.edit(Action::Reset);
        assert_eq!(s.draft(), s.before);
    }

    #[test]
    fn invalid_paths_cannot_enter_review_and_empty_url_uses_steam_id() {
        let mut s = form();
        assert_eq!(
            s.address(true).as_deref(),
            Some("https://steamcommunity.com/id/player-2")
        );
        for invalid in [
            "../other",
            "other?x=y",
            "игрок",
            "https://example.com",
            "a#b",
        ] {
            s.inputs[Field::Url as usize].text = invalid.into();
            assert!(s.address(false).is_none());
            s.edit(Action::Review);
            assert!(s.phase == Phase::Draft);
        }
        s.inputs[Field::Url as usize].text.clear();
        assert_eq!(
            s.address(false),
            Some(format!("https://steamcommunity.com/profiles/{OWNER}"))
        );
        s.edit(Action::Review);
        assert!(s.phase == Phase::Review);
    }

    #[test]
    fn multiline_paste_preserves_code_and_rejects_partial_replacement() {
        let mut s = form();
        let input = &mut s.inputs[Field::Summary as usize];
        input.select_all();
        assert!(State::paste_summary(input, "[code]\r\n\t🙂\r\n[/code]\r\n"));
        assert_eq!(input.text, "[code]\n\t🙂\n[/code]\n");
        let original = input.text.clone();
        assert!(!State::paste_summary(input, &"ю".repeat(SUMMARY_LIMIT)));
        assert!(!State::paste_summary(input, "bad\0text"));
        assert_eq!(input.text, original);
        input.select_all();
        assert!(State::paste_summary(input, &"ю".repeat(SUMMARY_LIMIT)));
        assert!(s.draft().valid());
    }

    #[gpui::test]
    fn general_editor_routes_keys_but_never_submits_in_demo(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            app.rt.steam.id = Some(OWNER);
            app.goto(crate::P::Showcase);
            app.begin_steam_editor(false, Tab::General, cx);
            let key = |name| KeyDownEvent {
                keystroke: Keystroke::parse(name).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            assert!(app.steam_editor_key(&key("shift-tab"), cx));
            let editor = &app.rt.decorations.editor.general;
            assert!(editor.focus == Some(Field::Summary));
            let initial = editor.token;
            assert!(app.steam_editor_key(&key("ctrl-a"), cx));
            assert!(app.steam_editor_key(&key("enter"), cx));
            assert_eq!(
                app.rt.decorations.editor.general.input(Field::Summary).text,
                "\n"
            );
            assert!(app.steam_editor_key(&key("ctrl-b"), cx));
            assert_eq!(
                app.rt.decorations.editor.general.input(Field::Summary).text,
                "\n[b][/b]"
            );
            app.format_summary(initial, Format::Bold, cx);
            assert_eq!(
                app.rt.decorations.editor.general.input(Field::Summary).text,
                "\n"
            );
            app.general_action(initial, Action::Save, cx);
            assert!(app.rt.decorations.editor.general.phase == Phase::Draft);
            assert!(app.steam_editor_key(&key("ctrl-enter"), cx));
            let review = app.rt.decorations.editor.general.token;
            app.format_summary(initial, Format::Italic, cx);
            app.format_summary(review, Format::Italic, cx);
            assert_eq!(
                app.rt.decorations.editor.general.input(Field::Summary).text,
                "\n"
            );
            app.general_action(initial, Action::Back, cx);
            assert!(app.steam_editor_key(&key("enter"), cx));
            app.general_action(review, Action::Save, cx);
            assert!(app.rt.decorations.editor.general.phase == Phase::Review);
            app.rt.steam.generation += 1;
            assert!(!app.general_current(review));
            assert!(!app.steam_editor_key(&key("escape"), cx));
        });
    }
}
