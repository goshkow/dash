//! Per-profile bindings for library art. The catalog key, purchase history,
//! installed game and external clients are never mutated by the editor.
use super::*;
use std::{path::PathBuf, sync::Arc};

mod files;
pub(crate) mod grid;
#[cfg(any(test, feature = "previews"))]
mod samples;
mod tasks;
pub(crate) mod thumb;

pub(crate) type Selection = [Option<String>; 4];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    #[default]
    Cover,
    Hero,
    Logo,
    Icon,
}
impl Slot {
    pub(crate) const ALL: [Slot; 4] = [Slot::Cover, Slot::Hero, Slot::Logo, Slot::Icon];
    pub(crate) fn kind(self, steam: u32) -> art::Kind {
        match self {
            Self::Cover => art::Kind::Cover,
            Self::Hero => art::Kind::Hero,
            Self::Logo => art::Kind::Logo,
            Self::Icon => art::Kind::AppIcon(steam),
        }
    }
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Cover => "Обложка",
            Self::Hero => "Баннер",
            Self::Logo => "Логотип",
            Self::Icon => "Значок",
        }
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn resolve(hash: &str) -> Option<&'static str> {
    let path = files::path(hash)?;
    path.is_file().then(|| art::register_custom(hash, path))
}

pub(crate) fn restore(game: &mut Game, prefs: &library::Prefs) {
    game.artwork = match prefs.artwork.get(&game.uid) {
        Some(slots) => std::array::from_fn(|i| slots[i].as_deref().and_then(resolve)),
        None => [None; 4],
    };
}

pub(crate) fn icon_path(app: &Launcher, i: usize) -> Option<PathBuf> {
    let g = app.games.get(i)?;
    files::path(app.rt.prefs.artwork.get(&g.uid)?[Slot::Icon as usize].as_deref()?)
        .filter(|p| p.is_file())
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Screen {
    #[default]
    Home,
    Key,
    Search,
    Gallery,
}

#[derive(Clone, Copy)]
pub(crate) enum Edit {
    Open(usize),
    Tab(Slot),
    File,
    Reset,
    Save,
    Shortcut,
    Back,
    Close,
    Browse,
    Key,
    Connect,
    Disconnect,
    GetKey,
    Search,
    Find,
    MatchPage(usize),
    Match(usize),
    Page(usize),
    Item(usize),
}

#[derive(Default)]
pub(crate) struct Editor {
    pub(crate) i: usize,
    uid: String,
    session: (u64, u64, u64),
    pub(crate) parent: Option<D>,
    pub(crate) slot: Slot,
    pub(crate) screen: Screen,
    original: Selection,
    draft: Selection,
    pub(crate) preview: [Option<&'static str>; 4],
    pub(crate) connected: bool,
    pub(crate) query: crate::messenger::Editor,
    pub(crate) matches: Vec<grid::Match>,
    pub(crate) match_page: usize,
    pub(crate) page: Option<grid::Page>,
    pub(crate) number: usize,
    game_id: Option<u64>,
    pub(crate) busy: bool,
    pub(crate) error: Option<&'static str>,
    pub(crate) status: &'static str,
    ticket: Option<Arc<()>>,
    writing_key: bool,
    reset_tilts: bool,
}

impl Editor {
    pub(crate) fn dirty(&self) -> bool {
        self.original != self.draft
    }
    pub(crate) fn custom(&self, slot: Slot) -> bool {
        self.draft[slot as usize].is_some()
    }
    fn clear_page(&mut self, cx: &mut App) {
        if let Some(page) = self.page.take() {
            for item in page.items {
                thumb::evict(&item.thumb, cx);
            }
        }
        self.number = 0;
    }
    fn cancel(&mut self) {
        self.ticket = None;
        self.busy = false;
        self.writing_key = false;
        self.error = None;
    }
    fn change(&mut self, hash: Option<String>, cx: &mut App) {
        let n = self.slot as usize;
        let next = hash.as_deref().and_then(resolve);
        if hash.is_some() && next.is_none() {
            self.error = Some("Не удалось прочитать изображение. Выберите другой файл.");
            return;
        }
        if let Some(old) =
            self.preview[n].filter(|k| next != Some(*k) && self.draft[n] != self.original[n])
        {
            art::evict_custom(old, cx);
        }
        self.clear_page(cx);
        self.draft[n] = hash;
        self.preview[n] = next;
        self.screen = Screen::Home;
    }
    fn start(&mut self, status: &'static str) -> Arc<()> {
        let ticket = Arc::new(());
        self.busy = true;
        self.error = None;
        self.status = status;
        self.ticket = Some(ticket.clone());
        ticket
    }
    fn pending(&self, ticket: &Arc<()>) -> bool {
        self.ticket.as_ref().is_some_and(|t| Arc::ptr_eq(t, ticket))
    }
}

impl Launcher {
    fn art_session(&self) -> (u64, u64, u64) {
        (
            self.rt.profile_key,
            self.rt.steam.generation,
            self.rt.egs.generation,
        )
    }
    fn art_current(&self) -> bool {
        let a = &self.artwork;
        self.popup == D::Artwork
            && a.session == self.art_session()
            && (self.demo || self.rt.profile_key == self.rt.selected_profile_key())
            && self
                .games
                .get(a.i)
                .is_some_and(|g| g.uid == a.uid && (self.demo || self.visible(g)))
    }
    fn art_parent(&self) -> D {
        match self.artwork.parent {
            Some(D::LaunchOptions(s))
                if self.play_scope(s.game, s.source) == Some(s) && self.play_draft.is_some() =>
            {
                D::LaunchOptions(s)
            }
            Some(D::Sources(i)) if i == self.artwork.i => D::Sources(i),
            _ => D::None,
        }
    }
    pub(crate) fn reconcile_artwork(&mut self, w: &mut Window, cx: &mut Cx) {
        if std::mem::take(&mut self.artwork.reset_tilts) {
            self.clear_cover_tilts(w, cx);
        }
        if self.popup == D::Artwork && !self.art_current() {
            self.popup = D::None;
        }
        if self.popup != D::Artwork && self.artwork.parent.is_some() {
            self.artwork.cancel();
            self.artwork.clear_page(cx);
            let applied = self
                .games
                .get(self.artwork.i)
                .map(|g| g.artwork)
                .unwrap_or_default();
            for (i, key) in self.artwork.preview.iter().enumerate() {
                if let Some(key) = key.filter(|k| Some(*k) != applied[i]) {
                    art::evict_custom(key, cx);
                }
            }
            // Keep the dismissed panel painted for its fade.
            self.artwork.parent = None;
        }
    }
    fn persist_art(&mut self, cx: &mut Cx) -> bool {
        if !self.art_current() {
            return false;
        }
        let a = &self.artwork;
        if !a.dirty() {
            return true;
        }
        let old = self.rt.prefs.artwork.get(&a.uid).cloned();
        if old.clone().unwrap_or_default() != a.original {
            self.artwork.error = Some("Оформление изменилось. Откройте настройки заново.");
            return false;
        }
        let i = a.i;
        let uid = a.uid.clone();
        let icon_changed = a.draft[Slot::Icon as usize] != a.original[Slot::Icon as usize];
        if a.draft.iter().all(Option::is_none) {
            self.rt.prefs.artwork.remove(&uid);
        } else {
            self.rt.prefs.artwork.insert(uid.clone(), a.draft.clone());
        }
        if !self.try_save_prefs() {
            if let Some(old) = old {
                self.rt.prefs.artwork.insert(uid, old);
            } else {
                self.rt.prefs.artwork.remove(&uid);
            }
            self.artwork.error = Some("Не удалось сохранить оформление. Попробуйте ещё раз.");
            return false;
        }
        for g in self.games.iter_mut().filter(|g| g.uid == uid) {
            for (n, key) in g.artwork.iter().enumerate() {
                if let Some(old) = key.filter(|k| self.artwork.preview[n] != Some(*k)) {
                    self.recent_art.retain(|k| *k != old);
                    art::evict_custom(old, cx);
                }
            }
            g.artwork = self.artwork.preview;
        }
        self.artwork.original = self.artwork.draft.clone();
        self.artwork.reset_tilts = true;
        if icon_changed {
            shortcut::refresh(self, i, cx);
        }
        cx.refresh_windows();
        true
    }

    pub(crate) fn edit_artwork(&mut self, edit: Edit, cx: &mut Cx) {
        if let Edit::Open(i) = edit {
            let Some(game) = self.games.get(i) else {
                return;
            };
            if self.popup == D::Artwork
                || (!self.demo
                    && (!self.visible(game)
                        || self.rt.profile_key != self.rt.selected_profile_key()))
            {
                return;
            }
            let original = self
                .rt
                .prefs
                .artwork
                .get(&game.uid)
                .cloned()
                .unwrap_or_default();
            let mut query = crate::messenger::Editor::default();
            query.replace(&game.title, 120);
            query.select_all();
            self.artwork = Editor {
                i,
                uid: game.uid.clone(),
                session: self.art_session(),
                parent: Some(self.popup),
                original: original.clone(),
                draft: original,
                preview: game.artwork,
                query,
                ..Editor::default()
            };
            self.popup = D::Artwork;
            cx.notify();
            return;
        }
        if !self.art_current()
            || self.artwork.writing_key
            || (self.artwork.busy && !matches!(edit, Edit::Close | Edit::Back))
        {
            return;
        }
        let a = &mut self.artwork;
        a.error = None;
        match edit {
            Edit::Open(_) => unreachable!(),
            Edit::Back if a.screen != Screen::Home => {
                a.cancel();
                a.screen = if a.screen != Screen::Gallery && a.page.is_some() {
                    Screen::Gallery
                } else {
                    a.clear_page(cx);
                    Screen::Home
                };
            }
            Edit::Close | Edit::Back => {
                a.cancel();
                self.popup = self.art_parent();
            }
            Edit::Tab(slot) => a.slot = slot,
            Edit::Reset => a.change(None, cx),
            Edit::Save | Edit::Shortcut => {
                let i = a.i;
                if self.persist_art(cx) {
                    self.popup = self.art_parent();
                    if matches!(edit, Edit::Shortcut) {
                        shortcut::create(self, i, cx);
                    }
                }
            }
            Edit::File => self.pick_art(cx),
            other => self.grid_edit(other, cx),
        }
        cx.notify();
    }
    pub(crate) fn artwork_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) {
        match event.keystroke.key.as_str() {
            "escape" if !event.is_held => self.edit_artwork(Edit::Back, cx),
            _ if self.artwork.busy => {}
            "enter" if self.artwork.screen == Screen::Search && !event.is_held => {
                self.edit_artwork(Edit::Find, cx)
            }
            "enter"
                if self.artwork.screen == Screen::Home
                    && self.artwork.dirty()
                    && !event.is_held =>
            {
                self.edit_artwork(Edit::Save, cx)
            }
            _ if self.artwork.screen == Screen::Search => {
                let a = &mut self.artwork;
                let before = a.query.text.clone();
                a.query.edit(&event.keystroke, 120, cx);
                if before != a.query.text {
                    a.matches.clear();
                    a.match_page = 0;
                    a.error = None;
                }
                cx.notify();
            }
            _ => {}
        }
    }
}
