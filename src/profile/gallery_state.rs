//! Browsing a public album never replaces the profile's navigation history.
use super::{
    gallery::{self, Kind, Page},
    *,
};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

pub(crate) struct State {
    visit: Visit,
    profile_y: f32,
    grid_y: f32,
    pub kind: Kind,
    pub number: u32,
    pub ticket: u64,
    pub selected: Option<usize>,
    pub from_showcase: bool,
    pub detail_error: Option<&'static str>,
    pub result: Option<Result<Page, &'static str>>,
    task: Option<gpui::Task<()>>,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Retry,
    Pick(usize),
    Step(bool),
}

impl Kind {
    pub(crate) fn showcase(kind: showcases::Kind) -> Option<Self> {
        match kind {
            showcases::Kind::Screenshots => Some(Self::Screenshots),
            showcases::Kind::Artwork | showcases::Kind::FeaturedArtwork => Some(Self::Artwork),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Screenshots => "Скриншоты",
            Self::Artwork => "Иллюстрации",
        }
    }
}

impl State {
    fn new(visit: Visit, kind: Kind, number: u32, profile_y: f32) -> Self {
        Self {
            visit,
            kind,
            number,
            profile_y,
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            grid_y: 0.,
            selected: None,
            from_showcase: false,
            detail_error: None,
            result: None,
            task: None,
        }
    }

    fn page(&self) -> Option<&Page> {
        self.result.as_ref()?.as_ref().ok()
    }

    pub fn can_step(&self, next: bool) -> bool {
        if let Some(i) = self.selected {
            return if next {
                self.page().is_some_and(|p| i + 1 < p.items.len())
            } else {
                i > 0
            };
        }
        self.result.is_some()
            && if next {
                self.number < gallery::MAX_PAGE && self.page().is_some_and(|p| p.more)
            } else {
                self.number > 1
            }
    }
}

impl Launcher {
    fn album_visit(&self, kind: Kind) -> Option<Visit> {
        let (visit, data) = self.public_profile_visit()?;
        (data
            .public
            .stats
            .iter()
            .any(|stat| stat.label == kind.label() && stat.value > 0)
            || data
                .showcases
                .iter()
                .any(|s| Kind::showcase(s.kind) == Some(kind)))
        .then_some(visit)
    }

    pub(crate) fn profile_gallery(&self) -> Option<&State> {
        let state = self.rt.decorations.gallery.as_ref()?;
        (self.album_visit(state.kind) == Some(state.visit)).then_some(state)
    }

    pub(crate) fn open_profile_gallery(&mut self, id: u64, kind: Kind, cx: &mut Cx) {
        if self.popup != D::None
            || self.profile_gallery().is_some()
            || self.profile_shelf().is_some()
        {
            return;
        }
        let Some(visit) = self.album_visit(kind).filter(|v| v.friend == id) else {
            return;
        };
        self.load_album(State::new(visit, kind, 1, self.scroll), false, cx);
    }

    // The showcase order can differ from the album. Resolve the visible
    // public slot again, then keep the exact order picked by its owner.
    pub(crate) fn open_showcase_photo(&mut self, id: u64, index: usize, url: &str, cx: &mut Cx) {
        if self.popup != D::None
            || self.profile_gallery().is_some()
            || self.profile_shelf().is_some()
        {
            return;
        }
        let Some(section) = self
            .rt
            .decorations
            .get(id)
            .and_then(|d| d.showcases.get(index))
        else {
            return;
        };
        let Some(kind) = Kind::showcase(section.kind) else {
            return;
        };
        let Some(visit) = self.album_visit(kind).filter(|visit| visit.friend == id) else {
            return;
        };
        let visible = self.profile_game_filter();
        let items: Vec<_> = section
            .items
            .iter()
            .filter(move |item| visible(item.app, &item.title))
            .filter(|item| {
                showcases::media_source(&item.image)
                    .is_some_and(|(host, _)| host == "images.steamusercontent.com")
            })
            .enumerate()
            .map(|(i, item)| gallery::Item {
                id: i as u64 + 1,
                title: item.title.clone(),
                thumbnail: item.image.clone(),
                image: item.image.clone(),
                app: (item.app != 0).then_some(item.app),
                ..Default::default()
            })
            .collect();
        let Some(selected) = items.iter().position(|item| item.image == url) else {
            return;
        };
        let mut state = State::new(visit, kind, 1, self.scroll);
        state.from_showcase = true;
        state.selected = Some(selected);
        state.result = Some(Ok(Page { items, more: false }));
        self.rt.decorations.gallery = Some(state);
        self.profile_transition(0., false);
        cx.notify();
    }

    fn load_album(&mut self, mut state: State, back: bool, cx: &mut Cx) {
        let (subject, kind, number, ticket) =
            (state.visit.friend, state.kind, state.number, state.ticket);
        if !self.demo && !cfg!(any(test, feature = "previews")) {
            let job = cx
                .background_executor()
                .spawn(async move { gallery::load(subject, kind, number) });
            state.task = Some(cx.spawn(async move |weak, cx| {
                let result = job.await;
                let _ = weak.update(cx, |app, cx| {
                    if app.finish_album(ticket, result) {
                        cx.notify();
                    }
                });
            }));
        }
        self.rt.decorations.gallery = Some(state);
        self.profile_transition(0., back);
        cx.notify();
    }

    fn finish_album(&mut self, ticket: u64, mut result: Result<Page, &'static str>) -> bool {
        if self
            .profile_gallery()
            .is_none_or(|s| s.ticket != ticket || s.result.is_some())
        {
            return false;
        }
        if let Ok(page) = &mut result {
            let visible = self.profile_game_filter();
            page.items
                .retain(|p| visible(p.app.unwrap_or_default(), &p.game));
        }
        if let Some(state) = self.rt.decorations.gallery.as_mut() {
            state.result = Some(result);
        }
        true
    }

    fn finish_photo(&mut self, ticket: u64, id: u64, result: Result<String, &'static str>) -> bool {
        let Some(s) = self.profile_gallery().filter(|s| s.ticket == ticket) else {
            return false;
        };
        let Some(i) = s.selected else { return false };
        let Some(s) = self.rt.decorations.gallery.as_mut() else {
            return false;
        };
        let Some(item) = s
            .result
            .as_mut()
            .and_then(|r| r.as_mut().ok())
            .and_then(|p| p.items.get_mut(i))
            .filter(|item| item.id == id)
        else {
            return false;
        };
        match result {
            Ok(url) => item.image = url,
            Err(error) => s.detail_error = Some(error),
        }
        true
    }

    fn focus_photo(&mut self, i: usize, cx: &mut Cx) {
        let Some(s) = self.rt.decorations.gallery.as_mut() else {
            return;
        };
        if s.selected.is_none() {
            s.grid_y = self.scroll;
        }
        s.selected = Some(i);
        s.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        s.task = None;
        s.detail_error = None;
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(item) = s
            .page()
            .and_then(|p| p.items.get(i))
            .filter(|p| p.image.is_empty())
        else {
            return;
        };
        let (ticket, subject, kind, id) = (s.ticket, s.visit.friend, s.kind, item.id);
        s.task = Some(cx.spawn(async move |weak, cx| {
            // Avoid requests for photographs skipped with the arrow keys.
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            let result = cx
                .background_executor()
                .spawn(async move { gallery::detail(subject, kind, id) })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.finish_photo(ticket, id, result) {
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn album_action(&mut self, ticket: u64, action: Action, cx: &mut Cx) {
        if self.popup != D::None {
            return;
        }
        let Some(s) = self.profile_gallery().filter(|s| s.ticket == ticket) else {
            return;
        };
        let pick = match action {
            Action::Step(next) if s.can_step(next) => {
                if let Some(i) = s.selected {
                    if next {
                        i + 1
                    } else {
                        i - 1
                    }
                } else {
                    let n = if next { s.number + 1 } else { s.number - 1 };
                    return self.load_album(State::new(s.visit, s.kind, n, s.profile_y), !next, cx);
                }
            }
            Action::Retry if matches!(&s.result, Some(Err(_))) => {
                return self.load_album(
                    State::new(s.visit, s.kind, s.number, s.profile_y),
                    false,
                    cx,
                );
            }
            Action::Retry if s.detail_error.is_some() => {
                let Some(i) = s.selected else {
                    return;
                };
                self.focus_photo(i, cx);
                cx.notify();
                return;
            }
            Action::Pick(i)
                if s.selected != Some(i) && s.page().is_some_and(|p| i < p.items.len()) =>
            {
                i
            }
            _ => return,
        };
        self.focus_photo(pick, cx);
        self.profile_transition(0., matches!(action, Action::Step(false)));
        cx.notify();
    }

    pub(crate) fn profile_gallery_back(&mut self) -> bool {
        if self.profile_gallery().is_none() {
            return false;
        }
        let Some(mut s) = self.rt.decorations.gallery.take() else {
            return false;
        };
        if !s.from_showcase && s.selected.take().is_some() {
            self.profile_transition(s.grid_y, true);
            s.detail_error = None;
            s.task = None;
            s.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
            self.rt.decorations.gallery = Some(s);
        } else {
            self.profile_transition(s.profile_y, true);
        }
        true
    }

    pub(super) fn profile_gallery_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        let k = &e.keystroke;
        if self.popup != D::None || k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            return false;
        }
        let Some(s) = self.profile_gallery() else {
            return false;
        };
        match k.key.as_str() {
            "escape" => {
                if !e.is_held {
                    self.profile_gallery_back();
                    cx.notify();
                }
            }
            "left" | "right" => self.album_action(s.ticket, Action::Step(k.key == "right"), cx),
            _ => return false,
        }
        true
    }
}

#[cfg(feature = "previews")]
pub(crate) const SAMPLE: &[(&str, &str, Option<u8>)] = &[
    ("deadlock", "Deadlock", Some(2)),
    ("cyberpunk", "Cyberpunk 2077", None),
    ("tsushima", "Ghost of Tsushima", Some(2)),
    ("elden-ring", "Elden Ring", None),
    ("finals", "THE FINALS", Some(2)),
    ("witcher", "The Witcher 3", None),
    ("rdr2", "Red Dead Redemption 2", None),
    ("hades", "Hades", Some(0)),
    ("tsushima", "Ghost of Tsushima", Some(1)),
    ("arc", "ARC Raiders", None),
    ("forest", "The Forest", None),
    ("kcd", "Kingdom Come: Deliverance II", None),
    ("hogwarts", "Hogwarts Legacy", None),
    ("alan-wake", "Alan Wake", None),
    ("hollow-knight", "Hollow Knight", None),
];

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_profile_gallery(&mut self) {
        let Some(visit) = self.album_visit(Kind::Screenshots) else {
            return;
        };
        let mut s = State::new(visit, Kind::Screenshots, 1, 0.);
        let items = SAMPLE
            .iter()
            .enumerate()
            .map(|(i, (_, game, _))| gallery::Item {
                id: i as u64 + 1,
                game: (*game).into(),
                date: "12 дек. 2026 г.".into(),
                ..Default::default()
            })
            .collect();
        s.result = Some(Ok(Page { items, more: true }));
        s.selected = self
            .snapshot
            .as_deref()
            .is_some_and(|id| id.ends_with("profile-photo"))
            .then_some(2);
        self.rt.decorations.gallery = Some(s);
    }
}

#[cfg(test)]
mod tests {
    use super::community::Visibility;
    use super::*;
    use gpui::{AppContext, TestAppContext};

    const OWNER: u64 = 0x0110_0001_0000_0003;
    fn escape(a: &mut Launcher, cx: &mut Cx, held: bool) -> bool {
        a.profile_key(
            &gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("escape").unwrap(),
                is_held: held,
                prefer_character_input: false,
            },
            cx,
        )
    }

    fn setup(app: &mut Launcher, id: u64, kind: Kind) {
        app.rt = crate::runtime::Runtime::preview();
        app.demo = true;
        app.rt.steam.id = Some(OWNER);
        app.goto(P::SteamProfile);
        if id != OWNER {
            app.show_steam_profile(id);
        }
        let mut details = Details::default();
        details.public.visibility = Visibility::Public;
        details.public.stats.push(community::Stat {
            label: kind.label(),
            value: 42,
        });
        app.rt.decorations.store(id, details);
    }

    fn page() -> Page {
        Page {
            items: (1..=3)
                .map(|id| gallery::Item {
                    id,
                    app: Some(id as u32),
                    ..Default::default()
                })
                .collect(),
            more: true,
        }
    }

    #[gpui::test]
    fn own_albums_and_activity_respect_private_games_without_hiding_friends_activity(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            for id in [OWNER, OWNER + 1] {
                setup(a, id, Kind::Screenshots);
                // One Steam entry isn't installed. A second game also has an Epic UID.
                a.games[0].steam = 2;
                a.games[0].uid = "epic:sample".into();
                a.rt.prefs
                    .private
                    .extend(["steam:1".to_owned(), a.games[0].uid.clone()]);
                a.rt.blocked_apps.insert(3);
                a.rt.decorations
                    .cache
                    .front_mut()
                    .unwrap()
                    .2
                    .public
                    .activity
                    .push(community::Activity {
                        app: 2,
                        title: "Test".into(),
                        ..Default::default()
                    });
                assert_eq!(a.friend_activity_title(2).is_some(), id != OWNER);
                assert!(!a.hidden(&a.games[0]));
                a.open_profile_gallery(id, Kind::Screenshots, cx);
                let ticket = a.profile_gallery().unwrap().ticket;
                assert!(a.finish_album(ticket, Ok(page())));
                let visible = &a.profile_gallery().unwrap().page().unwrap().items;
                assert_eq!(visible.len(), if id == OWNER { 0 } else { 2 });
                assert!(visible.iter().all(|i| i.app != Some(3)));
                assert!(a.profile_gallery_back());
            }
        });
    }

    #[gpui::test]
    fn viewer_restores_both_scroll_positions_and_ignores_late_original(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, OWNER, Kind::Screenshots);
            let depth = a.history.len();
            a.scroll = 218.;
            a.open_profile_gallery(OWNER, Kind::Screenshots, cx);
            let first = a.profile_gallery().unwrap().ticket;
            a.rt.blocked_apps.insert(1);
            assert!(a.finish_album(first, Ok(page())));
            assert_eq!(a.profile_gallery().unwrap().page().unwrap().items.len(), 2);
            a.scroll = 445.;
            a.album_action(first, Action::Pick(0), cx);
            let second = a.profile_gallery().unwrap().ticket;
            a.album_action(second, Action::Step(true), cx);
            let third = a.profile_gallery().unwrap().ticket;
            assert!(!a.finish_photo(second, 2, Ok("stale".into())));
            assert!(!a.finish_photo(third, 2, Ok("wrong".into())));
            assert!(a.finish_photo(third, 3, Ok("right".into())));
            assert!(!a.profile_gallery().unwrap().can_step(true));
            a.album_action(third, Action::Pick(0), cx);
            assert_eq!(a.profile_gallery().unwrap().selected, Some(0));
            assert!(escape(a, cx, false));
            assert_eq!((a.scroll, a.target), (445., 445.));
            assert!(escape(a, cx, true));
            assert!(a.profile_gallery().is_some());
            assert!(escape(a, cx, false));
            assert_eq!((a.scroll, a.target), (218., 218.));
            assert!(!a.profile_gallery_back());
            assert_eq!(a.history.len(), depth);
        });
    }

    #[gpui::test]
    fn showcase_viewer_opens_only_a_visible_slot_and_returns_directly_to_profile(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let id = OWNER + 1;
            setup(a, id, Kind::Artwork);
            let image = |n| {
                let digest = "0123456789ABCDEF0123456789ABCDEF01234567";
                format!("https://images.steamusercontent.com/ugc/{n}/{digest}/")
            };
            let details = &mut a.rt.decorations.cache.front_mut().unwrap().2;
            details.public.stats.clear();
            details.showcases.push(showcases::Showcase {
                kind: showcases::Kind::FeaturedArtwork,
                title: String::new(),
                description: String::new(),
                items: (1..=3)
                    .map(|app| showcases::Item {
                        app,
                        image: image(app),
                        ..Default::default()
                    })
                    .collect(),
                stats: Vec::new(),
            });
            a.rt.blocked_apps.insert(2);
            a.scroll = 489.;
            a.open_showcase_photo(id, 0, &image(2), cx);
            a.open_showcase_photo(id, 0, &image(4), cx);
            a.open_showcase_photo(id, 1, &image(3), cx);
            assert!(a.profile_gallery().is_none());
            a.open_showcase_photo(id, 0, &image(3), cx);
            let s = a.profile_gallery().unwrap();
            assert_eq!(s.selected, Some(1));
            assert!(s.can_step(false));
            assert!(!s.can_step(true));
            assert!(escape(a, cx, false));
            assert!(a.profile_gallery().is_none());
            assert_eq!(a.scroll, 489.);
            assert_eq!(a.profile_id(), Some(id));
        });
    }

    #[gpui::test]
    fn friend_album_requires_visibility_and_the_same_steam_session(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let friend = OWNER + 1;
            setup(a, friend, Kind::Artwork);
            a.open_profile_gallery(OWNER, Kind::Artwork, cx);
            a.open_profile_gallery(friend, Kind::Screenshots, cx);
            assert!(a.profile_gallery().is_none());
            a.open_profile_gallery(friend, Kind::Artwork, cx);
            let ticket = a.profile_gallery().unwrap().ticket;
            a.rt.decorations
                .cache
                .front_mut()
                .unwrap()
                .2
                .public
                .visibility = Visibility::Private;
            assert!(a.profile_gallery().is_none());
            assert!(!a.finish_album(ticket, Ok(page())));
            a.refresh_profile(cx);
            a.rt.decorations
                .cache
                .front_mut()
                .unwrap()
                .2
                .public
                .visibility = Visibility::Public;
            a.open_profile_gallery(friend, Kind::Artwork, cx);
            let ticket = a.profile_gallery().unwrap().ticket;
            a.rt.steam.generation += 1;
            assert!(!a.finish_album(ticket, Ok(page())));
            assert!(a.profile_gallery().is_none());
        });
    }

    #[gpui::test]
    fn album_pages_require_a_current_response_and_support_retry(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            setup(a, OWNER, Kind::Artwork);
            a.open_profile_gallery(OWNER, Kind::Artwork, cx);
            let first = a.profile_gallery().unwrap().ticket;
            a.album_action(first, Action::Step(true), cx);
            assert!(a.finish_album(first, Ok(page())));
            a.album_action(first, Action::Step(false), cx);
            a.album_action(first, Action::Step(true), cx);
            let s = a.profile_gallery().unwrap();
            assert_eq!(s.number, 2);
            let second = s.ticket;
            assert!(!a.finish_album(first, Ok(page())));
            assert!(a.finish_album(second, Err("Сеть")));
            a.album_action(second, Action::Retry, cx);
            let retry = a.profile_gallery().unwrap().ticket;
            assert_ne!(second, retry);
            assert!(a.finish_album(retry, Ok(Page::default())));
            assert!(!a.profile_gallery().unwrap().can_step(true));
            assert!(a.profile_gallery().unwrap().can_step(false));
        });
    }
}
