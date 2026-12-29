//! A game profile is switched off and on in separate confirmations.
use super::Tab;
use crate::{accounts, Cx, Launcher, D};
use dash_cm::{
    discovery::{Discovery, Failure},
    profile_modifier::{Catalog, Modifier},
};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const PER_PAGE: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    Offline,
    Loading,
    Ready,
    Review,
    Saving,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Pick(usize),
    Page(usize),
    Disable,
    Review,
    Back,
    Confirm,
    Retry,
}

#[derive(Default)]
pub(crate) struct State {
    revision: u64,
    owner: u64,
    api: Option<Discovery>,
    pub token: u64,
    pub phase: Phase,
    pub demo: bool,
    pub data: Catalog,
    pub selected: Option<usize>,
    pub page: usize,
    pub notice: Option<&'static str>,
}

fn token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl State {
    pub fn dirty(&self) -> bool {
        !self.demo
            && (self.selected.is_some() || matches!(self.phase, Phase::Review | Phase::Saving))
    }

    pub fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub fn preview(&self) -> Option<&Modifier> {
        self.data
            .active
            .as_ref()
            .or_else(|| self.data.items.get(self.selected?))
    }

    fn edit(&mut self, action: Action) {
        let active = self.data.active.is_some();
        match (self.phase, action) {
            (Phase::Ready, Action::Pick(i))
                if !active && i / PER_PAGE == self.page && i < self.data.items.len() =>
            {
                self.selected = (self.selected != Some(i)).then_some(i);
            }
            (Phase::Ready, Action::Page(n))
                if !active && n < self.data.items.len().div_ceil(PER_PAGE) =>
            {
                self.page = n;
            }
            (Phase::Ready, Action::Disable) if active && !self.demo => self.phase = Phase::Review,
            (Phase::Ready, Action::Review) if !active && !self.demo && self.preview().is_some() => {
                self.phase = Phase::Review;
            }
            (Phase::Review, Action::Back) => self.phase = Phase::Ready,
            (Phase::Ready, Action::Back) => self.selected = None,
            _ => return,
        }
        self.notice = None;
        self.token = token();
    }

    fn confirmed(&self) -> Option<(Modifier, bool)> {
        if self.phase != Phase::Review || self.demo {
            return None;
        }
        Some((self.preview()?.clone(), self.data.active.is_none()))
    }

    fn finish(&mut self, result: Result<Catalog, Failure>) {
        let saving = self.saving();
        let removing = self.data.active.is_some();
        self.token = token();
        self.selected = None;
        self.page = 0;
        match result {
            Ok(data) => {
                self.data = data;
                self.phase = Phase::Ready;
                self.notice = saving.then_some(if removing {
                    "Игровой профиль отключён"
                } else {
                    "Игровой профиль применён"
                });
            }
            Err(error) => {
                self.data = Catalog::default();
                self.phase = Phase::Offline;
                self.notice = Some(match error {
                    Failure::Disconnected => "Нет подключения к Steam",
                    Failure::Rejected(_) => "Steam отклонил запрос",
                    Failure::Unconfirmed if saving => "Steam не подтвердил изменение",
                    Failure::Unconfirmed => "Не удалось загрузить профили Steam",
                });
            }
        }
    }

    fn sample(&mut self) {
        self.phase = Phase::Ready;
        self.data.items = [
            (1091500, "Найт-Сити"),
            (367520, "Халлоунест"),
            (1174180, "Дикий Запад"),
        ]
        .into_iter()
        .map(|(appid, title)| Modifier {
            appid,
            id: u64::from(appid),
            title: title.into(),
            picture: None,
        })
        .collect();
        self.selected = Some(0);
    }
}

impl Launcher {
    pub(crate) fn load_editor_modifier(&mut self, cx: &mut Cx) {
        if !self.editor_open() || self.rt.decorations.editor.tab != Tab::Modifier {
            return;
        }
        let mut state = State {
            revision: self.editor_revision(),
            owner: self.rt.steam.id.unwrap_or_default(),
            api: self.rt.steam.discovery.clone(),
            token: token(),
            demo: self.demo || cfg!(any(test, feature = "previews")),
            ..Default::default()
        };
        if state.demo {
            state.sample();
            self.rt.decorations.editor.modifier = state;
        } else {
            self.rt.decorations.editor.modifier = state;
            self.request_modifier(None, cx);
        }
        cx.notify();
    }

    fn modifier_current(&self, stamp: u64) -> bool {
        let editor = &self.rt.decorations.editor;
        let s = &editor.modifier;
        self.editor_open()
            && editor.tab == Tab::Modifier
            && s.token == stamp
            && s.revision == self.editor_revision()
            && self.rt.steam.id == Some(s.owner)
            && match (&s.api, &self.rt.steam.discovery) {
                (Some(a), Some(b)) => a.same_session(b),
                (None, None) => true,
                _ => false,
            }
    }

    pub(crate) fn modifier_action(&mut self, stamp: u64, action: Action, cx: &mut Cx) {
        if self.popup != D::None
            || self.rt.decorations.editor.discard.is_some()
            || !self.modifier_current(stamp)
        {
            return;
        }
        let state = &self.rt.decorations.editor.modifier;
        match action {
            Action::Retry if state.phase == Phase::Offline => self.load_editor_modifier(cx),
            Action::Confirm => {
                if let Some((item, activate)) = state.confirmed() {
                    if activate && !self.profile_game_filter()(item.appid, &item.title) {
                        self.load_editor_modifier(cx);
                        return;
                    }
                    self.request_modifier(Some((item, activate)), cx);
                }
            }
            _ => self.rt.decorations.editor.modifier.edit(action),
        }
        cx.notify();
    }

    fn request_modifier(&mut self, edit: Option<(Modifier, bool)>, cx: &mut Cx) {
        let lifetime = std::sync::Arc::downgrade(&self.rt.decorations.editor.lifetime);
        let state = &mut self.rt.decorations.editor.modifier;
        if state.demo || self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let (Some(api), Some(service)) = (state.api.clone(), accounts::service()) else {
            state.finish(Err(Failure::Disconnected));
            return;
        };
        state.phase = if edit.is_some() {
            Phase::Saving
        } else {
            Phase::Loading
        };
        state.token = token();
        let stamp = state.token;
        let owner = state.owner;
        let job = service.spawn(async move {
            match edit {
                Some((item, on)) => api.set_profile_modifier(owner, &item, on, &lifetime).await,
                None => api.profile_modifiers(owner).await,
            }
        });
        cx.spawn(async move |weak, cx| {
            let mut result = job.await.unwrap_or(Err(Failure::Unconfirmed));
            let _ = weak.update(cx, |app, cx| {
                if !app.modifier_current(stamp) {
                    return;
                }
                if let Ok(data) = &mut result {
                    let visible = app.profile_game_filter();
                    data.items.retain(|i| visible(i.appid, &i.title));
                    if let Some(i) = data.active.as_mut().filter(|i| !visible(i.appid, &i.title)) {
                        i.title = "Скрытый игровой профиль".into();
                        i.picture = None;
                    }
                }
                let state = &mut app.rt.decorations.editor.modifier;
                let saving = state.saving();
                state.finish(result);
                if saving {
                    app.editor_saved(cx);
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

    #[test]
    fn switching_requires_two_independent_confirmations() {
        let mut state = State::default();
        state.sample();
        state.selected = None;
        state.data.active = Some(state.data.items[0].clone());
        state.edit(Action::Pick(1));
        state.edit(Action::Review);
        assert!(!state.dirty());
        assert!(state.confirmed().is_none());
        state.edit(Action::Disable);
        assert!(state.dirty());
        state.edit(Action::Pick(1));
        assert_eq!(
            state.confirmed(),
            Some((state.data.items[0].clone(), false))
        );
        state.phase = Phase::Saving;
        assert!(state.confirmed().is_none());
        let items = std::mem::take(&mut state.data.items);
        state.finish(Ok(Catalog {
            items,
            active: None,
        }));
        assert!(!state.dirty());
        state.edit(Action::Pick(1));
        assert!(state.confirmed().is_none());
        state.edit(Action::Review);
        assert_eq!(state.confirmed(), Some((state.data.items[1].clone(), true)));
        state.edit(Action::Back);
        state.edit(Action::Back);
        assert!(!state.dirty());
    }

    #[test]
    fn sample_and_unconfirmed_writes_cannot_be_submitted() {
        let mut state = State {
            demo: true,
            ..Default::default()
        };
        state.sample();
        state.edit(Action::Review);
        assert!(state.confirmed().is_none());
        assert!(!state.dirty());
        state.demo = false;
        state.phase = Phase::Saving;
        state.finish(Err(Failure::Unconfirmed));
        state.edit(Action::Pick(0));
        assert!(state.preview().is_none());
        assert!(state.phase == Phase::Offline);
    }
}
