//! A style draft is scoped to one tab, one authenticated session and one read.
use super::Tab;
use crate::{
    accounts,
    profile::{badges, community_edit::Session, cosmetics},
    Cx, Launcher, D,
};
use dash_cm::{
    discovery::{Discovery, Failure},
    profile_style::{Badge, Theme, Themes},
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Weak,
};

pub(crate) const PER_PAGE: usize = 6;
const OFFLINE: &str = "Нет подключения к Steam";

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
    Remove,
    ToggleAwards,
    Page(usize),
    Reset,
    Review,
    Back,
    Save,
    Retry,
}

#[derive(Default)]
pub(crate) struct State {
    editor: u64,
    owner: u64,
    api: Option<Discovery>,
    badges: bool,
    pub token: u64,
    pub phase: Phase,
    pub demo: bool,
    pub notice: Option<&'static str>,
    pub themes: Themes,
    pub items: Vec<badges::Item>,
    pub limited: Option<&'static str>,
    pub current: Option<Badge>,
    pub page: usize,
    selected: Option<usize>,
    remove: bool,
    hide: Option<bool>,
}

fn token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn palette(id: &str) -> Option<(u32, u32, u8)> {
    cosmetics::palette(&format!("{id}Theme"))
}

impl State {
    pub(crate) fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub(crate) fn dirty(&self) -> bool {
        self.selected.is_some() || self.remove || self.hide.is_some()
    }

    pub fn theme(&self) -> &str {
        self.selected
            .and_then(|i| self.themes.available.get(i))
            .map(|t| t.id.as_str())
            .unwrap_or_else(|| self.original_theme())
    }

    pub fn original_theme(&self) -> &str {
        self.themes.current.as_deref().unwrap_or("Default")
    }

    pub fn hide_awards(&self) -> Option<bool> {
        self.hide.or(self.themes.hide_profile_awards)
    }

    pub fn badge(&self) -> Option<Badge> {
        if self.remove {
            return None;
        }
        self.selected
            .and_then(|i| self.items.get(i)?.favorite_key)
            .or(self.current)
    }

    pub fn count(&self) -> usize {
        if self.badges {
            self.items.len()
        } else {
            self.themes.available.len()
        }
    }

    fn submission(&self) -> Option<Request> {
        if self.phase != Phase::Review || !self.dirty() || self.demo {
            return None;
        }
        Some(if self.badges {
            Request::Badge(self.current, self.badge())
        } else {
            Request::Theme(
                self.themes.clone(),
                self.selected.map(|_| self.theme().to_owned()),
                self.hide,
            )
        })
    }

    fn reset(&mut self) {
        self.selected = None;
        self.remove = false;
        self.hide = None;
    }

    fn edit(&mut self, action: Action) {
        if self.phase == Phase::Review && matches!(action, Action::Back) {
            self.phase = Phase::Ready;
        } else if self.phase == Phase::Ready {
            match action {
                Action::Pick(i) if self.badges => {
                    let Some(key) = self.items.get(i).and_then(|row| row.favorite_key) else {
                        return;
                    };
                    self.selected = (Some(key) != self.current).then_some(i);
                    self.remove = false;
                }
                Action::Pick(i) => {
                    let Some(theme) = self.themes.available.get(i) else {
                        return;
                    };
                    self.selected = (theme.id != self.original_theme()).then_some(i);
                }
                Action::Remove if self.badges => {
                    self.selected = None;
                    self.remove = self.current.is_some();
                }
                Action::ToggleAwards if !self.badges => {
                    self.hide = self
                        .themes
                        .hide_profile_awards
                        .filter(|_| self.hide.is_none())
                        .map(|b| !b);
                }
                Action::Page(n) if n < self.count().div_ceil(PER_PAGE) => self.page = n,
                Action::Reset => self.reset(),
                Action::Review if self.dirty() && !self.demo => self.phase = Phase::Review,
                _ => return,
            }
        } else {
            return;
        }
        self.notice = None;
        self.token = token();
    }

    fn demo_data(&mut self) {
        self.phase = Phase::Ready;
        if self.badges {
            self.items = [
                ("Коллекционер игр", "124 ед. опыта"),
                ("Годы службы", "8 лет в Steam"),
                ("Зимняя распродажа", "100 ед. опыта"),
                ("Лидер сообщества", "500 ед. опыта"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, detail))| badges::Item {
                favorite_key: Some(Badge::Community(i as u32 + 1)),
                badge: crate::profile::community::Badge {
                    title: name.into(),
                    detail: detail.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .collect();
            self.current = self.items[0].favorite_key;
        } else {
            self.themes.hide_profile_awards = Some(false);
            self.themes.available = [
                ("Default", "По умолчанию"),
                ("Cosmic", "Космос"),
                ("Summer", "Лето"),
                ("Midnight", "Полночь"),
                ("DarkMode", "Тьма"),
                ("Steel", "Сталь"),
            ]
            .into_iter()
            .map(|(id, title)| Theme {
                id: id.into(),
                title: title.into(),
            })
            .collect();
        }
    }
}

enum Request {
    Themes,
    Badges(Option<Session>),
    Theme(Themes, Option<String>, Option<bool>),
    Badge(Option<Badge>, Option<Badge>),
}

enum Reply {
    Themes(Themes),
    Badges(Option<Badge>, Vec<badges::Item>, Option<&'static str>),
    Badge(Option<Badge>),
}

async fn catalog(
    owner: u64,
    session: Option<Session>,
) -> (Vec<badges::Item>, Option<&'static str>) {
    if let Some(session) = session {
        if let Ok(web) = session.connect().await {
            if let Ok(value) = web.badges().await {
                if let Ok(items) = badges::editable(&value) {
                    return (items, None);
                }
            }
        }
    }
    // The public fallback only contains keys Steam exposes unambiguously.
    match tokio::task::spawn_blocking(move || badges::load(owner, 1)).await {
        Ok(Ok(page)) => (page.items, Some("Доступна часть открытых значков")),
        _ => (vec![], Some("Список значков недоступен")),
    }
}

impl Request {
    async fn run(self, api: Discovery, owner: u64, lifetime: Weak<()>) -> Result<Reply, Failure> {
        match self {
            Self::Themes => api.profile_themes(owner).await.map(Reply::Themes),
            Self::Badges(session) => {
                let current = api.favorite_badge(owner).await?;
                let (items, limited) = catalog(owner, session).await;
                Ok(Reply::Badges(current, items, limited))
            }
            Self::Badge(previous, next) => {
                let actual = api
                    .set_favorite_badge(owner, previous, next, &lifetime)
                    .await?;
                if actual != next {
                    return Err(Failure::Unconfirmed);
                }
                Ok(Reply::Badge(actual))
            }
            Self::Theme(mut source, theme, hide) => {
                let original = source.hide_profile_awards;
                if let Some(id) = &theme {
                    source = api.set_profile_theme(owner, &source, id, &lifetime).await?;
                }
                if let Some(hide) = hide {
                    if original != source.hide_profile_awards {
                        return Err(Failure::Unconfirmed);
                    }
                    source = api
                        .set_hide_profile_awards(owner, &source, hide, &lifetime)
                        .await?;
                }
                if theme.is_some_and(|id| source.current.as_deref().unwrap_or("Default") != id)
                    || hide.is_some_and(|v| source.hide_profile_awards != Some(v))
                {
                    return Err(Failure::Unconfirmed);
                }
                Ok(Reply::Themes(source))
            }
        }
    }
}

impl Launcher {
    pub(crate) fn load_editor_style(&mut self, badges: bool, cx: &mut Cx) {
        if !self.editor_open()
            || self.rt.decorations.editor.tab != if badges { Tab::Badge } else { Tab::Theme }
        {
            return;
        }
        let mut state = State {
            editor: self.editor_revision(),
            owner: self.rt.steam.id.unwrap_or_default(),
            api: self.rt.steam.discovery.clone(),
            token: token(),
            demo: self.demo || cfg!(any(test, feature = "previews")),
            badges,
            ..Default::default()
        };
        if state.demo {
            state.demo_data();
            self.rt.decorations.editor.style = state;
        } else {
            self.rt.decorations.editor.style = state;
            let request = if badges {
                Request::Badges(Session::capture(self))
            } else {
                Request::Themes
            };
            self.request_style(request, cx);
        }
        cx.notify();
    }

    fn style_current(&self, stamp: u64) -> bool {
        let editor = &self.rt.decorations.editor;
        let s = &editor.style;
        self.editor_open()
            && s.token == stamp
            && s.editor == self.editor_revision()
            && editor.tab == if s.badges { Tab::Badge } else { Tab::Theme }
            && self.rt.steam.id == Some(s.owner)
            && match (&s.api, &self.rt.steam.discovery) {
                (Some(a), Some(b)) => a.same_session(b),
                (None, None) => true,
                _ => false,
            }
    }

    pub(crate) fn style_action(&mut self, stamp: u64, action: Action, cx: &mut Cx) {
        if self.popup != D::None
            || self.wardrobe_open()
            || self.rt.decorations.editor.discard.is_some()
            || !self.style_current(stamp)
        {
            return;
        }
        let s = &self.rt.decorations.editor.style;
        match action {
            Action::Retry
                if (s.phase == Phase::Offline || s.phase == Phase::Ready) && !s.dirty() =>
            {
                self.load_editor_style(s.badges, cx);
            }
            Action::Save => {
                let Some(request) = s.submission() else {
                    return;
                };
                self.request_style(request, cx);
            }
            _ => {
                self.rt.decorations.editor.style.edit(action);
                if matches!(action, Action::Review)
                    && self.rt.decorations.editor.style.phase == Phase::Review
                {
                    self.scroll = 0.;
                    self.target = 0.;
                }
            }
        }
        cx.notify();
    }

    fn request_style(&mut self, request: Request, cx: &mut Cx) {
        let lifetime = Arc::downgrade(&self.rt.decorations.editor.lifetime);
        let s = &mut self.rt.decorations.editor.style;
        if self.demo || cfg!(any(test, feature = "previews")) || s.demo {
            return;
        }
        let (Some(api), Some(service)) = (s.api.clone(), accounts::service()) else {
            s.phase = Phase::Offline;
            s.reset();
            s.notice = Some(OFFLINE);
            return;
        };
        s.phase = if matches!(request, Request::Themes | Request::Badges(_)) {
            Phase::Loading
        } else {
            Phase::Saving
        };
        s.token = token();
        let stamp = s.token;
        let job = service.spawn(request.run(api, s.owner, lifetime));
        cx.spawn(async move |weak, cx| {
            let result = job.await.unwrap_or(Err(Failure::Unconfirmed));
            let _ = weak.update(cx, |app, cx| {
                if app.style_current(stamp) {
                    app.receive_style(result, cx);
                }
            });
        })
        .detach();
    }

    fn receive_style(&mut self, mut result: Result<Reply, Failure>, cx: &mut Cx) {
        if let Ok(Reply::Badges(_, items, _)) = &mut result {
            let visible = self.profile_game_filter();
            items.retain(|i| {
                i.favorite_key.is_some()
                    && (i.badge.app == 0 || visible(i.badge.app, &i.badge.title))
            });
        }
        let s = &mut self.rt.decorations.editor.style;
        let saving = s.saving();
        let combined = s.selected.is_some() && s.hide.is_some();
        let refresh = saving && (combined || matches!(result, Ok(_) | Err(Failure::Unconfirmed)));
        s.reset();
        s.token = token();
        s.phase = Phase::Ready;
        s.notice = saving.then_some("Сохранено в Steam");
        match result {
            Ok(Reply::Themes(themes)) => s.themes = themes,
            Ok(Reply::Badges(current, items, limited)) => {
                s.current = current;
                s.items = items;
                s.limited = limited;
            }
            Ok(Reply::Badge(current)) => s.current = current,
            Err(error) => {
                s.phase = Phase::Offline;
                s.notice = Some(match error {
                    _ if combined => "Возможно частичное сохранение",
                    Failure::Disconnected => OFFLINE,
                    Failure::Rejected(_) => "Steam отклонил запрос",
                    Failure::Unconfirmed if saving => "Steam не подтвердил изменение",
                    Failure::Unconfirmed => "Не удалось получить данные Steam",
                });
            }
        }
        s.page = s.page.min(s.count().saturating_sub(1) / PER_PAGE);
        if refresh {
            // The first of two writes may already have succeeded on Steam.
            self.editor_saved(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    fn fixture(badges: bool) -> State {
        let mut s = State {
            badges,
            ..State::default()
        };
        s.demo_data();
        s
    }

    #[gpui::test]
    fn style_actions_require_the_same_editor_owner_and_generation(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            let owner = 0x0110_0001_ffff_fffe;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.user = owner;
            app.rt.steam.id = Some(owner);
            app.goto(crate::P::Showcase);
            app.begin_steam_editor(false, Tab::Theme, cx);
            let stamp = app.rt.decorations.editor.style.token;
            assert!(app.style_current(stamp));
            app.style_action(stamp, Action::Pick(1), cx);
            app.style_action(stamp, Action::Reset, cx);
            assert_eq!(app.rt.decorations.editor.style.theme(), "Cosmic");
            let stamp = app.rt.decorations.editor.style.token;
            app.rt.steam.id = Some(owner - 1);
            assert!(!app.style_current(stamp));
            app.rt.steam.id = Some(owner);
            app.rt.steam.generation += 1;
            assert!(!app.style_current(stamp));
            app.begin_steam_editor(false, Tab::Badge, cx);
            app.style_action(stamp, Action::Remove, cx);
            assert!(!app.rt.decorations.editor.style.dirty());
            assert!(app.rt.decorations.editor.style.badge().is_some());
        });
    }

    #[test]
    fn style_draft_needs_an_unchanged_review() {
        let mut s = fixture(false);
        for i in [usize::MAX, 0] {
            s.edit(Action::Pick(i));
            s.edit(Action::Review);
            assert!(!s.dirty() && s.submission().is_none());
        }
        s.edit(Action::Pick(1));
        s.edit(Action::ToggleAwards);
        assert!(s.submission().is_none());
        let first = s.token;
        s.edit(Action::Review);
        assert_ne!(s.token, first);
        let confirmed = s.token;
        s.edit(Action::Pick(2));
        s.edit(Action::Reset);
        assert_eq!(s.token, confirmed);
        assert!(
            matches!(s.submission(), Some(Request::Theme(_, Some(id), Some(true))) if id == "Cosmic")
        );
        s.edit(Action::Back);
        assert_ne!(confirmed, s.token);
        assert!(s.submission().is_none());
        s.edit(Action::ToggleAwards);
        s.edit(Action::Pick(0));
        assert!(!s.dirty());
        s.themes.hide_profile_awards = None;
        s.edit(Action::ToggleAwards);
        assert!(!s.dirty() && s.hide_awards().is_none());
    }

    #[test]
    fn style_badges_use_only_known_keys_and_explicit_removal() {
        let mut s = fixture(true);
        s.current = Some(Badge::Item(90));
        s.items[0].favorite_key = None;
        s.edit(Action::Pick(0));
        s.edit(Action::Pick(100));
        assert!(!s.dirty());
        assert_eq!(s.badge(), Some(Badge::Item(90)));
        s.edit(Action::Pick(1));
        s.edit(Action::Review);
        assert!(matches!(
            s.submission(),
            Some(Request::Badge(
                Some(Badge::Item(90)),
                Some(Badge::Community(2))
            ))
        ));
        s.edit(Action::Back);
        s.edit(Action::Remove);
        s.edit(Action::Review);
        assert!(matches!(
            s.submission(),
            Some(Request::Badge(Some(Badge::Item(90)), None))
        ));
        s.edit(Action::Back);
        s.edit(Action::Reset);
        assert_eq!(s.badge(), s.current);
        s.current = None;
        s.edit(Action::Pick(1));
        s.edit(Action::Remove);
        assert!(!s.dirty());
    }

    #[test]
    fn style_preview_is_local_and_keeps_selection_across_pages() {
        let mut s = fixture(false);
        s.demo = true;
        assert!(s.themes.available.iter().all(|t| palette(&t.id).is_some()));
        s.themes.available.push(Theme {
            id: "New".into(),
            title: "Новая".into(),
        });
        s.edit(Action::Page(2));
        assert_eq!(s.page, 0);
        s.edit(Action::Page(1));
        s.edit(Action::Pick(PER_PAGE));
        s.edit(Action::Page(0));
        s.edit(Action::Review);
        assert_eq!(s.theme(), "New");
        assert!(s.phase == Phase::Ready && s.submission().is_none());
    }
}
