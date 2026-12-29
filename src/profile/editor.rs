//! Native Steam editor. Switching sections drops the old draft, invalidates
//! pending reads and revokes permission for requests not yet submitted.
use super::{avatar_file, wardrobe, Slot, Step};
use crate::{Cx, Launcher, D, P};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

pub(crate) mod exhibits;
pub(crate) mod format;
pub(crate) mod general;
pub(crate) mod group;
pub(crate) mod modifier;
pub(crate) mod privacy;
pub(crate) mod style;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Tab {
    #[default]
    General,
    Location,
    Avatar,
    Background,
    Mini,
    Theme,
    Modifier,
    Badge,
    Group,
    Exhibits,
    Privacy,
}
impl Tab {
    pub(crate) const ALL: [Self; 11] = [
        Self::General,
        Self::Location,
        Self::Avatar,
        Self::Background,
        Self::Mini,
        Self::Theme,
        Self::Modifier,
        Self::Badge,
        Self::Group,
        Self::Exhibits,
        Self::Privacy,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::General => "Основное",
            Self::Location => "Местоположение",
            Self::Avatar => "Аватар",
            Self::Background => "Фон профиля",
            Self::Mini => "Мини-профиль",
            Self::Theme => "Тема",
            Self::Modifier => "Игровой профиль",
            Self::Badge => "Любимый значок",
            Self::Group => "Любимая группа",
            Self::Exhibits => "Витрины",
            Self::Privacy => "Приватность",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Destination {
    Tab(Tab),
    Page(P),
    Back,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) lifetime: Arc<()>,
    revision: u64,
    owner: u64,
    generation: u64,
    login: Option<std::sync::Weak<String>>,
    pub(crate) tab: Tab,
    pub(crate) general: general::State,
    pub(crate) avatar: avatar_file::State,
    pub(crate) style: style::State,
    pub(crate) group: group::State,
    pub(crate) privacy: privacy::State,
    pub(crate) exhibits: exhibits::State,
    pub(crate) modifier: modifier::State,
    pub(crate) discard: Option<Destination>,
    from_steam: bool,
    offset: f32,
}

impl State {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
    fn dirty(&self) -> bool {
        self.general.dirty()
            || self.avatar.dirty()
            || self.style.dirty()
            || self.group.dirty()
            || self.privacy.dirty()
            || self.exhibits.dirty()
            || self.modifier.dirty()
    }
    pub(crate) fn saving(&self) -> bool {
        self.general.saving()
            || self.avatar.saving()
            || self.style.saving()
            || self.group.saving()
            || self.privacy.saving()
            || self.exhibits.saving()
            || self.modifier.saving()
    }
}

impl Launcher {
    pub(crate) fn editor_can_rename(&self) -> bool {
        !self.editor_open()
            || (self.rt.decorations.editor.tab == Tab::General
                && self.rt.decorations.editor.discard.is_none()
                && !matches!(
                    self.rt.decorations.editor.general.phase,
                    general::Phase::Saving | general::Phase::Review
                ))
    }

    pub(crate) fn editor_revision(&self) -> u64 {
        self.rt.decorations.editor.revision
    }

    pub(crate) fn editor_open(&self) -> bool {
        let d = &self.rt.decorations;
        let s = &d.editor;
        d.editing
            && self.page == P::Showcase
            && d.friend.is_none()
            && s.revision != 0
            && Some(s.owner) == self.rt.steam.id
            && s.generation == self.rt.steam.generation
            && match (&s.login, &self.rt.steam.session) {
                (Some(a), Some(b)) => a.ptr_eq(&Arc::downgrade(b)),
                (None, None) => true,
                _ => false,
            }
    }

    pub(crate) fn begin_steam_editor(&mut self, from_steam: bool, tab: Tab, cx: &mut Cx) {
        let Some(owner) = self.rt.steam.id.filter(|id| dash_cm::is_person(*id)) else {
            return;
        };
        if self.page != P::Showcase || self.rt.decorations.friend.is_some() || self.popup != D::None
        {
            return;
        }
        let offset = self.scroll;
        self.rt.decorations.editing = true;
        *self.rt.decorations.editor = State {
            owner,
            generation: self.rt.steam.generation,
            login: self.rt.steam.session.as_ref().map(Arc::downgrade),
            from_steam,
            offset,
            ..Default::default()
        };
        self.enter_editor_tab(tab, cx);
    }

    fn enter_editor_tab(&mut self, tab: Tab, cx: &mut Cx) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let d = &mut self.rt.decorations;
        d.name = None;
        let s = d.editor.as_mut();
        s.avatar.clear(cx);
        *s = State {
            owner: s.owner,
            generation: s.generation,
            login: s.login.clone(),
            from_steam: s.from_steam,
            offset: s.offset,
            tab,
            revision: NEXT.fetch_add(1, Ordering::Relaxed),
            ..Default::default()
        };
        self.profile_transition(0., false);
        match tab {
            Tab::General => self.load_editor_general(cx),
            Tab::Location | Tab::Group => self.load_editor_group(tab == Tab::Location, cx),
            Tab::Theme | Tab::Badge => self.load_editor_style(tab == Tab::Badge, cx),
            Tab::Privacy => self.load_editor_privacy(cx),
            Tab::Exhibits => self.load_editor_exhibits(cx),
            Tab::Modifier => self.load_editor_modifier(cx),
            Tab::Avatar => {}
            Tab::Background | Tab::Mini => unreachable!("wardrobe pages have their own route"),
        }
        cx.notify();
    }

    pub(crate) fn open_editor_slot(&mut self, slot: Slot, cx: &mut Cx) {
        if !self.editor_open() || self.wardrobe_open() || self.rt.decorations.editor.saving() {
            return;
        }
        self.wardrobe_action(wardrobe::Action::Open, cx);
        if let Some(w) = &mut self.rt.decorations.wardrobe {
            w.slot = slot;
            #[cfg(feature = "previews")]
            if self.demo {
                w.sample = wardrobe::sample();
                w.message = None;
            }
            self.profile_transition(0., false);
        }
    }

    pub(crate) fn editor_back(&mut self, cx: &mut Cx) -> bool {
        if !self.editor_open() {
            return false;
        }
        if self.rt.decorations.editor.discard.take().is_none() {
            self.navigate_editor(Destination::Back, false, cx);
        }
        cx.notify();
        true
    }

    pub(crate) fn navigate_editor(&mut self, dest: Destination, confirmed: bool, cx: &mut Cx) {
        if !self.editor_open() || self.wardrobe_open() || self.popup != D::None {
            return;
        }
        let editor = &self.rt.decorations.editor;
        if editor.saving()
            || self.name_edit().is_some_and(|e| e.step == Step::Sending)
            || dest == Destination::Tab(editor.tab)
            || (confirmed && editor.discard != Some(dest))
        {
            return;
        }
        if !confirmed
            && (editor.dirty()
                || self
                    .name_edit()
                    .is_some_and(|e| e.step != Step::Saved && e.input.text != e.original))
        {
            self.rt.decorations.editor.discard = Some(dest);
            cx.notify();
            return;
        }
        let current = editor.tab;
        self.rt.decorations.editor.discard = None;
        if confirmed && matches!(dest, Destination::Tab(Tab::Background | Tab::Mini)) {
            self.enter_editor_tab(current, cx);
        }
        match dest {
            Destination::Page(page) => {
                self.rt.decorations.editor.avatar.clear(cx);
                self.rt.decorations.close_editor();
                self.act(crate::A::Go(page), cx);
            }
            Destination::Back => {
                let editor = &mut self.rt.decorations.editor;
                let (from_steam, offset) = (editor.from_steam, editor.offset);
                editor.avatar.clear(cx);
                self.rt.decorations.close_editor();
                if from_steam && self.history.last().is_some_and(|h| h.0 == P::SteamProfile) {
                    self.go_back();
                } else {
                    self.profile_transition(offset, true);
                }
            }
            Destination::Tab(Tab::Background) => self.open_editor_slot(Slot::Background, cx),
            Destination::Tab(Tab::Mini) => self.open_editor_slot(Slot::MiniProfile, cx),
            Destination::Tab(tab) => self.enter_editor_tab(tab, cx),
        }
        cx.notify();
    }

    pub(crate) fn editor_saved(&mut self, cx: &mut Cx) {
        if !self.editor_open() {
            return;
        }
        self.rt
            .decorations
            .invalidate(self.rt.decorations.editor.owner);
        self.refresh_profile(cx);
        cx.notify();
    }

    pub(crate) fn avatar_saved(&mut self, hash: String, cx: &mut Cx) {
        if !self.editor_open() || hash.len() != 40 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return;
        }
        let owner = self.rt.decorations.editor.owner;
        let generation = self.rt.steam.generation;
        let change = self.rt.decorations.avatar_change.wrapping_add(1);
        self.rt.decorations.avatar_change = change;
        self.editor_saved(cx);
        cx.spawn(async move |weak, cx| {
            let path = cx
                .background_executor()
                .spawn(async move {
                    crate::library::network::image_cache(&format!(
                        "https://avatars.fastly.steamstatic.com/{hash}_full.jpg"
                    ))
                })
                .await;
            if let Some(path) = path {
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.decorations.avatar_change == change
                        && app.rt.steam.id == Some(owner)
                        && app.rt.steam.generation == generation
                    {
                        app.rt.steam.avatar = Some(path.clone());
                        if app.rt.user == owner {
                            app.rt.avatar = Some(path.clone());
                        }
                        if let Some((_, _, info)) = app
                            .rt
                            .decorations
                            .cache
                            .iter_mut()
                            .find(|row| row.0 == owner)
                        {
                            info.avatar = Some(path);
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn steam_editor_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        if !self.editor_open() || self.wardrobe_open() || self.popup != D::None {
            return false;
        }
        if self.rt.decorations.editor.discard.is_some() {
            if event.keystroke.key == "escape" {
                self.rt.decorations.editor.discard = None;
                cx.notify();
            }
            return true;
        }
        if self.name_edit().is_some() {
            return false;
        }
        match self.rt.decorations.editor.tab {
            Tab::General => self.general_editor_key(event, cx),
            Tab::Exhibits => self.exhibits_editor_key(event, cx),
            Tab::Group | Tab::Location => self.group_editor_key(event, cx),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        profile::{persona, EDIT_NAME},
        A,
    };
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    #[gpui::test]
    fn editor_keeps_drafts_until_explicit_discard_and_revokes_old_reads(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let client = dash_cm::SteamClient::new();
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            app.rt.steam.name = "Player".into();
            app.rt.steam.persona = Some(client.persona());
            app.goto(P::SteamProfile);
            app.goto(P::Showcase);
            app.begin_steam_editor(true, Tab::General, cx);
            let first = Arc::downgrade(&app.rt.decorations.editor.lifetime);
            app.profile_action(EDIT_NAME, cx);
            app.rt
                .decorations
                .name
                .as_mut()
                .unwrap()
                .input
                .replace("Another", persona::NAME_LIMIT);
            let avatar = Destination::Tab(Tab::Avatar);
            app.navigate_editor(avatar, false, cx);
            assert!(app.rt.decorations.editor.discard == Some(avatar));
            app.navigate_editor(Destination::Back, true, cx);
            assert!(app.editor_open());
            app.editor_back(cx);
            assert_eq!(app.name_edit().unwrap().input.text, "Another");
            app.navigate_editor(avatar, false, cx);
            app.navigate_editor(avatar, true, cx);
            assert!(app.rt.decorations.editor.tab == Tab::Avatar && app.name_edit().is_none());
            assert!(first.upgrade().is_none());
            assert!(app.editor_back(cx));
            assert!(app.page == P::SteamProfile && !app.editor_open());

            app.goto(P::Showcase);
            app.begin_steam_editor(false, Tab::General, cx);
            app.profile_action(EDIT_NAME, cx);
            app.rt
                .decorations
                .name
                .as_mut()
                .unwrap()
                .input
                .replace("Another", persona::NAME_LIMIT);
            // A store picker must not cover an unsaved profile confirmation.
            app.demo = false;
            app.games[0].owned = true;
            app.games[0].sources = [crate::model::Target::Steam(42), crate::model::Target::Epic("ns:item:game".into())]
                .map(|target| crate::model::Launch { target, dir: Default::default(), bytes: 0 })
                .to_vec();
            assert!(app.needs_choice(0));
            app.act(A::Go(P::Game(0)), cx);
            assert!(app.popup == crate::D::None && app.editor_open());
            assert!(app.rt.decorations.editor.discard == Some(Destination::Page(P::Game(0))));
            assert!(app.editor_back(cx));
            assert_eq!(app.name_edit().unwrap().input.text, "Another");
            app.demo = true;
            app.act(A::Go(P::Games), cx);
            assert!(
                app.editor_open()
                    && app.rt.decorations.editor.discard == Some(Destination::Page(P::Games))
            );
            app.navigate_editor(Destination::Page(P::Games), true, cx);
            assert!(app.page == P::Games && !app.editor_open());
            assert_eq!(app.rt.steam.name, "Player");
        });
    }

    #[gpui::test]
    fn same_id_reconnection_closes_editor_without_waiting_for_stale_save(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            app.rt.steam.session = Some(Arc::default());
            app.goto(P::Showcase);
            app.begin_steam_editor(false, Tab::General, cx);
            let read = Arc::downgrade(&app.rt.decorations.editor.lifetime);
            app.rt.decorations.editor.general.phase = general::Phase::Saving;
            assert!(!app.editor_can_rename());
            app.act(A::Go(P::Home), cx);
            assert!(app.editor_open());
            app.rt.steam.session = Some(Arc::default());
            assert!(!app.editor_open());
            app.refresh_profile(cx);
            assert!(read.upgrade().is_none());
            assert_eq!(app.editor_revision(), 0);
        });
    }
}
