//! Try-on state is bound to the exact Steam CM session that supplied the items.
use super::{Cx, Launcher, D, P};
use dash_cm::{
    wardrobe::{Error, Item, Slot, Wardrobe},
    Social,
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open,
    Tab(Slot),
    Page(usize),
    Select(Slot, u64),
    Remove(Slot, u64, u64),
    Review,
    Apply(u64),
    Retry,
}

#[derive(Clone, Copy)]
enum Change {
    Equip(u64),
    Remove(u64),
}

impl Change {
    fn expected(self) -> Option<u64> {
        match self {
            Self::Equip(id) => Some(id),
            Self::Remove(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Loading,
    Ready,
    Review,
    Saving,
}

pub(crate) struct State {
    pub owner: u64,
    pub ticket: u64,
    generation: u64,
    session: Option<Social>,
    data: Option<Arc<Wardrobe>>,
    pub slot: Slot,
    choice: Option<Change>,
    pub page: usize,
    pub phase: Phase,
    pub message: Option<&'static str>,
    scroll: f32,
    #[cfg(any(test, feature = "previews"))]
    pub sample: Vec<Item>,
}

fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl State {
    fn new(app: &Launcher, owner: u64) -> Self {
        Self {
            owner,
            ticket: ticket(),
            generation: app.rt.steam.generation,
            session: app.rt.steam.social.clone(),
            data: None,
            slot: Slot::Background,
            choice: None,
            page: 0,
            phase: Phase::Ready,
            message: None,
            scroll: app.scroll,
            #[cfg(any(test, feature = "previews"))]
            sample: vec![],
        }
    }

    fn matches(&self, app: &Launcher) -> bool {
        let steam = &app.rt.steam;
        app.page == P::Showcase
            && app.rt.decorations.friend.is_none()
            && app.rt.decorations.editing
            && steam.id == Some(self.owner)
            && steam.generation == self.generation
            && match (&self.session, &steam.social) {
                (Some(a), Some(b)) => a.same_session(b),
                (None, None) => true,
                _ => false,
            }
    }

    pub fn items(&self) -> &[Item] {
        #[cfg(any(test, feature = "previews"))]
        if !self.sample.is_empty() {
            return &self.sample;
        }
        self.data.as_ref().map_or(&[], |d| d.items())
    }

    pub fn equipped(&self, slot: Slot) -> Option<u64> {
        #[cfg(any(test, feature = "previews"))]
        if !self.sample.is_empty() {
            return self.sample.iter().find(|i| i.slot == slot).map(|i| i.id);
        }
        self.data.as_ref()?.equipped(slot)
    }

    pub fn preview_id(&self, slot: Slot) -> Option<u64> {
        self.choice
            .filter(|_| slot == self.slot)
            .map_or_else(|| self.equipped(slot), Change::expected)
    }

    pub fn preview(&self, slot: Slot) -> Option<&Item> {
        let id = self.preview_id(slot)?;
        self.items().iter().find(|i| i.slot == slot && i.id == id)
    }

    pub fn removing(&self, slot: Slot) -> bool {
        self.slot == slot && matches!(self.choice, Some(Change::Remove(_)))
    }

    // The signed wardrobe wins over stale public art, including immediately
    // after Steam confirmed removal and before the profile cache refreshes.
    pub fn hides_art(&self, slot: Slot) -> bool {
        self.loaded() && self.preview_id(slot).is_none()
    }

    pub fn background(&self) -> Slot {
        if self.slot == Slot::MiniProfile {
            Slot::MiniProfile
        } else {
            Slot::Background
        }
    }

    pub fn connected(&self) -> bool {
        self.session.is_some()
    }
    pub fn loaded(&self) -> bool {
        self.data.is_some() || !self.items().is_empty()
    }
    pub fn per_page(&self) -> usize {
        if self.slot.is_background() {
            4
        } else {
            6
        }
    }
    pub fn pages(&self) -> usize {
        self.items()
            .iter()
            .filter(|i| i.slot == self.slot)
            .count()
            .div_ceil(self.per_page())
            .max(1)
    }
    pub fn changed(&self) -> bool {
        self.choice.is_some_and(|change| match change {
            Change::Remove(id) => id != 0 && self.equipped(self.slot) == Some(id),
            Change::Equip(id) => {
                id != 0
                    && Some(id) != self.equipped(self.slot)
                    && self
                        .items()
                        .iter()
                        .any(|i| i.slot == self.slot && i.id == id)
            }
        })
    }

    fn edit(&mut self, action: Action) {
        if self.phase != Phase::Ready {
            return;
        }
        match action {
            Action::Tab(slot) if slot != self.slot => {
                self.slot = slot;
                self.page = 0;
                self.choice = None;
                if self.loaded() {
                    self.message = None;
                }
            }
            Action::Page(page) if page < self.pages() => self.page = page,
            Action::Select(slot, id)
                if slot == self.slot
                    && id != 0
                    && self.items().iter().any(|i| i.id == id && i.slot == slot) =>
            {
                self.choice = Some(Change::Equip(id));
                self.message = None;
            }
            Action::Remove(slot, id, stamp)
                if self.ticket == stamp
                    && self.slot == slot
                    && id != 0
                    && self.equipped(slot) == Some(id)
                    && !self.changed() =>
            {
                self.choice = Some(Change::Remove(id));
                self.message = None;
                self.ticket = ticket();
                self.phase = Phase::Review;
            }
            Action::Review if self.changed() => {
                self.ticket = ticket();
                self.phase = Phase::Review;
            }
            _ => {}
        }
    }
}

fn reason(err: Error) -> &'static str {
    match err {
        Error::Busy => "Steam занят. Повторите попытку чуть позже.",
        Error::Stale => "Сеанс изменился. Обновите список предметов.",
        Error::Rejected(_) => "Steam отклонил запрос.",
        Error::Unavailable => "Steam не предоставил данные. Откройте настройки на сайте.",
        Error::Unconfirmed => "Steam не подтвердил изменение. Проверьте текущий предмет.",
    }
}

impl Launcher {
    pub(crate) fn wardrobe_owner(&self, s: &State) -> String {
        if self.rt.steam.name.is_empty() {
            format!("Steam · {}", s.owner)
        } else {
            self.rt.steam.name.clone()
        }
    }

    pub(crate) fn wardrobe_state(&self) -> Option<&State> {
        self.rt
            .decorations
            .wardrobe
            .as_ref()
            .filter(|s| s.matches(self))
    }
    pub(crate) fn wardrobe_open(&self) -> bool {
        self.wardrobe_state().is_some()
    }
    pub(crate) fn wardrobe_back(&mut self) -> bool {
        if !self.wardrobe_open() {
            return false;
        }
        let Some(s) = self.rt.decorations.wardrobe.as_mut() else {
            return false;
        };
        if s.phase == Phase::Saving {
            return true;
        }
        if s.phase == Phase::Review {
            if s.removing(s.slot) {
                s.choice = None;
            }
            s.phase = Phase::Ready;
        } else {
            self.scroll = s.scroll;
            self.target = s.scroll;
            self.rt.decorations.wardrobe = None;
        }
        true
    }

    pub(crate) fn wardrobe_action(&mut self, action: Action, cx: &mut Cx) {
        if self.page != P::Showcase
            || self.popup != D::None
            || self.rt.decorations.friend.is_some()
            || !self.rt.decorations.editing
        {
            return;
        }
        if matches!(action, Action::Open) {
            let Some(owner) = self.rt.steam.id.filter(|id| dash_cm::is_person(*id)) else {
                return;
            };
            if self
                .name_edit()
                .is_some_and(|e| e.step == super::Step::Sending)
            {
                return;
            }
            self.rt.decorations.name = None;
            self.rt.decorations.wardrobe = Some(State::new(self, owner));
            self.scroll = 0.;
            self.target = 0.;
            self.read_wardrobe(None, cx);
        } else if self.wardrobe_open() {
            let Some(s) = self.rt.decorations.wardrobe.as_mut() else {
                return;
            };
            match action {
                Action::Retry if s.phase == Phase::Ready => self.read_wardrobe(None, cx),
                Action::Apply(stamp)
                    if stamp == s.ticket && s.phase == Phase::Review && s.changed() =>
                {
                    self.apply_item(cx)
                }
                _ => s.edit(action),
            }
        }
        cx.notify();
    }

    fn read_wardrobe(&mut self, note: Option<&'static str>, cx: &mut Cx) {
        let Some(s) = self.rt.decorations.wardrobe.as_mut() else {
            return;
        };
        s.data = None;
        s.choice = None;
        s.page = 0;
        s.phase = Phase::Ready;
        s.message = Some("Подключите Steam, чтобы выбрать предмет.");
        let Some(api) = s.session.clone() else { return };
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        s.ticket = ticket();
        s.message = note;
        s.phase = Phase::Loading;
        let (stamp, id, generation) = (s.ticket, s.owner, s.generation);
        cx.spawn(async move |weak, cx| {
            let result = api.wardrobe(id, generation).await;
            let _ = weak.update(cx, |app, cx| app.receive_wardrobe(stamp, result, note, cx));
        })
        .detach();
    }

    fn apply_item(&mut self, cx: &mut Cx) {
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(s) = self.rt.decorations.wardrobe.as_mut() else {
            return;
        };
        let (Some(api), Some(data), Some(item)) = (s.session.clone(), s.data.clone(), s.choice)
        else {
            return;
        };
        if !data.matches(&api, s.owner, s.generation) {
            self.read_wardrobe(Some(reason(Error::Stale)), cx);
            return;
        }
        s.phase = Phase::Saving;
        s.ticket = ticket();
        let (stamp, id, generation, slot) = (s.ticket, s.owner, s.generation, s.slot);
        cx.spawn(async move |weak, cx| {
            let result = match item {
                Change::Equip(item) => api.equip(id, generation, &data, slot, item).await,
                Change::Remove(_) => api.unequip(id, generation, &data, slot).await,
            };
            let _ = weak.update(cx, |app, cx| app.receive_wardrobe(stamp, result, None, cx));
        })
        .detach();
    }

    fn receive_wardrobe(
        &mut self,
        stamp: u64,
        result: Result<Wardrobe, Error>,
        note: Option<&'static str>,
        cx: &mut Cx,
    ) {
        if !self.wardrobe_open() {
            return;
        }
        let Some(s) = self
            .rt
            .decorations
            .wardrobe
            .as_mut()
            .filter(|s| s.ticket == stamp)
        else {
            return;
        };
        let saving = match s.phase {
            Phase::Loading => false,
            Phase::Saving => true,
            _ => return,
        };
        s.phase = Phase::Ready;
        let result = result.and_then(|data| {
            if !s
                .session
                .as_ref()
                .is_some_and(|api| data.matches(api, s.owner, s.generation))
            {
                Err(Error::Stale)
            } else if saving
                && s.choice
                    .is_none_or(|change| data.equipped(s.slot) != change.expected())
            {
                Err(Error::Unconfirmed)
            } else {
                Ok(data)
            }
        });
        match result {
            Ok(data) => {
                s.data = Some(Arc::new(data));
                s.choice = None;
                s.message = note;
                if saving {
                    s.page = 0;
                    s.message = Some("Изменения сохранены в Steam");
                    let owner = s.owner;
                    let d = &mut self.rt.decorations;
                    d.invalidate(owner);
                    self.refresh_profile(cx);
                }
            }
            Err(e @ (Error::Unconfirmed | Error::Stale | Error::Rejected(_))) if saving => {
                self.read_wardrobe(Some(reason(e)), cx);
            }
            Err(e) => {
                if s.removing(s.slot) {
                    s.choice = None;
                }
                s.message = Some(reason(e));
            }
        }
        cx.notify();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn wardrobe_preview(&mut self) {
        self.profile_preview();
        self.rt.decorations.editing = true;
        let mut s = State::new(self, self.rt.steam.id.unwrap_or_default());
        s.sample = sample();
        if matches!(
            self.snapshot.as_deref(),
            Some("mini-profile" | "compact-mini-profile")
        ) {
            s.edit(Action::Tab(Slot::MiniProfile));
            s.edit(Action::Select(Slot::MiniProfile, 11));
        } else if matches!(
            self.snapshot.as_deref(),
            Some("wardrobe-remove" | "compact-wardrobe-remove")
        ) {
            s.edit(Action::Remove(Slot::Background, 1, s.ticket));
        } else {
            s.edit(Action::Select(Slot::Background, 2));
        }
        self.rt.decorations.wardrobe = Some(s);
    }
}

#[cfg(any(test, feature = "previews"))]
pub(super) fn sample() -> Vec<Item> {
    [
        (Slot::Background, "Закат над Лос-Сантосом"),
        (Slot::Background, "Найт-Сити"),
        (Slot::Background, "Забытое королевство"),
        (Slot::Background, "Дикий Запад"),
        (Slot::Background, "В глубине леса"),
        (Slot::Avatar, "Кот"),
        (Slot::Avatar, "Рыцарь"),
        (Slot::Frame, "Лунный свет"),
        (Slot::Frame, "Северное сияние"),
        (Slot::MiniProfile, "За горизонтом"),
        (Slot::MiniProfile, "Сумерки Халлоунеста"),
        (Slot::MiniProfile, "Ночные огни"),
        (Slot::MiniProfile, "Озеро Колдрон"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (slot, name))| Item {
        id: i as u64 + 1,
        slot,
        name: name.into(),
        art: Default::default(),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Details, Profiles};
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    #[gpui::test]
    fn remove_previews_are_slot_bound_and_cancel_restores_equipped_art(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            app.goto(P::Showcase);
            app.profile_action(0, cx);
            app.wardrobe_action(Action::Open, cx);
            app.rt.decorations.wardrobe.as_mut().unwrap().sample = sample();
            let public = Details::default();
            for slot in [
                Slot::Background,
                Slot::MiniProfile,
                Slot::Frame,
                Slot::Avatar,
            ] {
                let state = app.rt.decorations.wardrobe.as_mut().unwrap();
                state.edit(Action::Tab(slot));
                let id = state.equipped(slot).unwrap();
                let stamp = state.ticket;
                let other = if slot == Slot::Background {
                    Slot::MiniProfile
                } else {
                    Slot::Background
                };
                for bad in [
                    Action::Remove(slot, 0, stamp),
                    Action::Remove(slot, id + 1, stamp),
                    Action::Remove(other, id, stamp),
                    Action::Remove(slot, id, 0),
                ] {
                    state.edit(bad);
                    assert!(state.phase == Phase::Ready && !state.changed());
                }
                state.edit(Action::Remove(slot, id, stamp));
                assert!(state.phase == Phase::Review && state.removing(slot) && state.changed());
                assert!(state.preview(slot).is_none());
                assert!(Profiles::art(Some(state), Some(&public), slot).is_none());
                assert!(Profiles::art(Some(state), Some(&public), other).is_some());
                assert_ne!(stamp, state.ticket);
                let confirmation = state.ticket;
                state.edit(Action::Tab(other));
                assert_eq!(state.slot, slot);
                assert!(app.wardrobe_back());
                app.wardrobe_action(Action::Remove(slot, id, stamp), cx);
                app.wardrobe_action(Action::Apply(confirmation), cx);
                let restored = app.wardrobe_state().unwrap();
                assert!(restored.phase == Phase::Ready && !restored.changed());
                assert_eq!(restored.preview(slot).unwrap().id, id);
                assert!(Profiles::art(Some(restored), Some(&public), slot).is_some());
            }
        });
    }

    #[gpui::test]
    fn removal_never_replaces_a_new_selection_or_an_empty_slot(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let mut s = State::new(app, 0x0110_0001_ffff_fffe);
            s.sample = sample();
            s.edit(Action::Select(Slot::Background, 2));
            s.edit(Action::Remove(Slot::Background, 1, s.ticket));
            assert!(s.phase == Phase::Ready && s.changed());
            assert_eq!(s.preview_id(Slot::Background), Some(2));
            s.edit(Action::Tab(Slot::Frame));
            s.sample.retain(|i| i.slot != Slot::Frame);
            s.edit(Action::Remove(Slot::Frame, 8, s.ticket));
            assert!(s.phase == Phase::Ready && !s.changed());
            assert!(Profiles::art(Some(&s), Some(&Details::default()), Slot::Frame).is_none());
        });
    }

    #[gpui::test]
    fn wardrobe_preview_requires_a_fresh_confirmation(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let owner = 0x0110_0001_ffff_fffe;
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.user = owner;
            app.rt.steam.id = Some(owner);
            app.goto(P::Showcase);
            app.profile_action(0, cx);
            app.scroll = 68.;
            app.wardrobe_action(Action::Open, cx);
            let s = app.rt.decorations.wardrobe.as_mut().unwrap();
            assert!(!s.connected() && s.message.is_some());
            s.sample = sample();
            assert_eq!(s.pages(), 2);
            s.edit(Action::Page(2));
            assert_eq!(s.page, 0);
            s.edit(Action::Page(1));
            assert_eq!(s.page, 1);
            for id in [0, 1, 6, 42] {
                s.edit(Action::Select(Slot::Background, id));
                s.edit(Action::Review);
                assert!(s.phase == Phase::Ready && !s.changed());
            }
            s.edit(Action::Tab(Slot::Frame));
            assert!(s.page == 0 && s.choice.is_none());
            s.edit(Action::Select(Slot::Frame, 9));
            assert!(s.changed() && s.phase == Phase::Ready);
            assert_eq!(s.preview(Slot::Frame).unwrap().id, 9);
            assert_eq!(s.preview(Slot::Avatar).unwrap().id, 6);
            s.edit(Action::Review);
            let stamp = s.ticket;
            s.edit(Action::Tab(Slot::Avatar));
            assert_eq!(s.slot, Slot::Frame);
            assert!(s.phase == Phase::Review);
            assert!(app.wardrobe_back());
            assert!(app.wardrobe_state().unwrap().phase == Phase::Ready);
            app.wardrobe_action(Action::Review, cx);
            assert_ne!(stamp, app.wardrobe_state().unwrap().ticket);
            assert!(app.wardrobe_back() && app.wardrobe_back());
            assert_eq!(app.scroll, 68.);
            assert!(!app.wardrobe_open());
        });
    }

    #[gpui::test]
    fn mini_profile_preview_is_separate_and_review_is_account_bound(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            app.goto(P::Showcase);
            app.profile_action(0, cx);
            app.wardrobe_action(Action::Open, cx);
            let s = app.rt.decorations.wardrobe.as_mut().unwrap();
            s.sample = sample();
            s.edit(Action::Select(Slot::Background, 2));
            s.edit(Action::Tab(Slot::MiniProfile));
            assert_eq!(s.preview(Slot::Background).unwrap().id, 1);
            assert_eq!(s.preview(Slot::MiniProfile).unwrap().id, 10);
            assert_eq!(s.pages(), 1);
            for id in [0, 2, 10] {
                s.edit(Action::Select(Slot::MiniProfile, id));
                s.edit(Action::Review);
                assert!(s.phase == Phase::Ready && !s.changed());
            }
            s.edit(Action::Select(Slot::MiniProfile, 11));
            assert!(s.phase == Phase::Ready && s.changed());
            s.edit(Action::Review);
            assert!(s.phase == Phase::Review);
            s.edit(Action::Tab(Slot::Background));
            assert_eq!(s.slot, Slot::MiniProfile);
            assert_eq!(s.preview(s.slot).unwrap().id, 11);
            let stamp = s.ticket;
            app.rt.steam.generation += 1;
            app.wardrobe_action(Action::Apply(stamp), cx);
            assert!(!app.wardrobe_open());
        });
    }

    #[gpui::test]
    fn wardrobe_ignores_delayed_and_cross_session_results(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let client = dash_cm::SteamClient::new();
        let next = dash_cm::SteamClient::new();
        let owner = 0x0110_0001_ffff_fffe;
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.user = owner;
            app.rt.steam.id = Some(owner);
            app.rt.steam.social = Some(client.social());
            app.goto(P::Showcase);
            app.profile_action(0, cx);
            app.wardrobe_action(Action::Open, cx);
            let old = app.wardrobe_state().unwrap().ticket;
            assert!(app.wardrobe_back());
            app.wardrobe_action(Action::Open, cx);
            let s = app.rt.decorations.wardrobe.as_mut().unwrap();
            s.phase = Phase::Loading;
            app.receive_wardrobe(old, Err(Error::Stale), None, cx);
            assert!(app.wardrobe_state().unwrap().phase == Phase::Loading);
            app.rt.steam.social = Some(next.social());
            assert!(!app.wardrobe_open());
            app.refresh_profile(cx);
            assert!(app.rt.decorations.wardrobe.is_none());
            app.wardrobe_action(Action::Open, cx);
            assert!(app.wardrobe_open());
            app.rt.decorations.wardrobe.as_mut().unwrap().phase = Phase::Saving;
            assert!(app.wardrobe_back() && app.wardrobe_open());
            app.rt.steam.generation += 1;
            assert!(!app.wardrobe_open());
            app.refresh_profile(cx);
            // Old editor actions must not recreate drafts under the new login.
            app.wardrobe_action(Action::Open, cx);
            assert!(!app.wardrobe_open() && !app.editor_open());
            app.profile_action(0, cx);
            app.wardrobe_action(Action::Open, cx);
            assert!(app.wardrobe_open());
            app.rt.steam.id = Some(owner - 1);
            assert!(!app.wardrobe_open());
        })
    }
}
