//! Community pages. The app ID and request identity belong to the
//! page that started each request, not the current position in the library.
mod subscriptions;
pub(crate) use subscriptions::{Pending, Subscription, Subscriptions};

use crate::{
    article_data::Paragraph,
    discussions,
    guides::{self, Language, Sort},
    review_feed,
    studio::{url, Link, Route},
    workshop, Cx, Launcher, Store, P,
};
use std::cell::RefCell;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Home,
    Guides,
    Topics,
    Workshop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Guide(u64),
    Topic(u64, u64),
    Workshop(u64),
}

#[derive(Clone, Copy)]
pub enum Action {
    Select(Tab),
    Guides(usize, Language, Sort),
    Topics(usize),
    Workshop(usize, workshop::Sort),
    Subscriptions(usize),
    Check(u64),
    Change(u64, bool),
    Cancel(u64),
    Confirm(u64, bool, u64),
    Read(Entry),
    Replies(Entry, usize),
    Retry(Tab),
    RetryEntry(Entry),
    Original(Option<Entry>),
    News(usize),
    Reviews,
}
#[derive(Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Waiting(Arc<()>),
    Ready(T),
    Error(&'static str),
}
impl<T> Load<T> {
    pub fn data(&self) -> Option<&T> {
        if let Self::Ready(value) = self {
            Some(value)
        } else {
            None
        }
    }
    fn settle(&mut self, ticket: &Arc<()>, answer: Result<T, &'static str>) -> bool {
        if !matches!(self,Self::Waiting(q) if Arc::ptr_eq(ticket,q)) {
            return false;
        }
        *self = match answer {
            Ok(value) => Self::Ready(value),
            Err(reason) => Self::Error(reason),
        };
        true
    }
}
#[derive(Default)]
pub struct Document {
    pub entry: Option<Entry>,
    pub headline: String,
    pub author: String,
    pub page: usize,
    pub body: Load<Body>,
    pub lines: RefCell<(u32, Vec<usize>)>,
    // The subscribed row can disappear while the user is still reading it.
    workshop: Option<workshop::Item>,
    status: Subscription,
    request: u64,
}
pub struct Body {
    pub text: Vec<Paragraph>,
    pub more: bool,
}
impl Body {
    fn fetch(app: u32, item: Entry, page: usize) -> Result<Self, &'static str> {
        match item {
            Entry::Guide(id) => guides::read(app, id).map(|text| Self { text, more: false }),
            Entry::Workshop(id) => workshop::read(app, id).map(|text| Self { text, more: false }),
            Entry::Topic(forum, id) => {
                let thread = discussions::read(app, forum, id, page)?;
                let mut text = Vec::new();
                for post in thread.posts {
                    let header = [post.author.as_str(), post.date.as_str()]
                        .into_iter()
                        .filter(|v| !v.is_empty())
                        .collect::<Vec<_>>()
                        .join("   ·   ");
                    if !header.is_empty() {
                        text.push(Paragraph::Heading(header));
                    }
                    for line in post
                        .text
                        .split("\n\n")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        text.push(Paragraph::Text(line.into()));
                    }
                }
                Ok(Self {
                    text,
                    more: thread.more,
                })
            }
        }
    }
}

pub struct Hub {
    pub app: u32,
    pub from_shop: bool,
    pub tab: Tab,
    pub guides: Load<guides::Batch>,
    pub language: Language,
    pub sort: Sort,
    pub guide_page: usize,
    pub topics: Load<discussions::Batch>,
    pub topic_page: usize,
    pub workshop: Load<workshop::Batch>,
    pub workshop_page: usize,
    pub workshop_sort: workshop::Sort,
    pub(crate) workshop_query: crate::workshop::query::Query,
    pub(crate) subscriptions: Subscriptions,
    pub doc: Document,
}
impl Default for Hub {
    fn default() -> Self {
        Self {
            app: 0,
            from_shop: false,
            tab: Tab::Home,
            guides: Load::Idle,
            language: Language::Russian,
            sort: Sort::Popular,
            guide_page: 0,
            topics: Load::Idle,
            topic_page: 0,
            workshop: Load::Idle,
            workshop_page: 0,
            workshop_sort: workshop::Sort::Popular,
            workshop_query: Default::default(),
            subscriptions: Default::default(),
            doc: Document::default(),
        }
    }
}
impl Hub {
    pub(crate) fn workshop_item(&self, id: u64) -> Option<&workshop::Item> {
        self.doc
            .workshop
            .as_ref()
            .filter(|row| row.id == id)
            .or_else(|| self.workshop_row(id))
    }

    fn workshop_row(&self, id: u64) -> Option<&workshop::Item> {
        let batch = if self.subscriptions.active {
            self.subscriptions.batch.as_ref()
        } else {
            self.workshop.data()
        };
        batch?.rows.iter().find(|r| id != 0 && r.id == id)
    }

    pub(crate) fn show_workshop(&self) -> bool {
        self.tab == Tab::Workshop
            || self.workshop_page != 0
            || self.workshop_sort != workshop::Sort::Popular
            || !self.workshop_query.applied.is_empty()
            || !self
                .workshop
                .data()
                .is_some_and(|b| b.rows.is_empty() && !b.more)
    }

    fn find(&self, key: Entry) -> Option<(&str, &str)> {
        // Lists stay cached across tabs. An old click must still belong to
        // the currently displayed section.
        if !matches!(
            (self.tab, key),
            (Tab::Home, _)
                | (Tab::Guides, Entry::Guide(_))
                | (Tab::Topics, Entry::Topic(..))
                | (Tab::Workshop, Entry::Workshop(_))
        ) {
            return None;
        }
        match key {
            Entry::Workshop(id) => self
                .workshop_row(id)
                .map(|item| (item.title.as_str(), item.author.as_str())),
            Entry::Guide(id) => self
                .guides
                .data()?
                .rows
                .iter()
                .find(|r| r.id == id && id != 0)
                .map(|r| (r.title.as_str(), r.author.as_str())),
            Entry::Topic(forum, id) => self
                .topics
                .data()?
                .rows
                .iter()
                .find(|r| r.forum == forum && r.id == id && id != 0)
                .map(|r| (r.title.as_str(), r.author.as_str())),
        }
    }
    fn source(&self, entry: Option<Entry>) -> Option<String> {
        let id = self.app;
        if id == 0 {
            return None;
        }
        if let Some(e) = entry {
            self.find(e)?;
            if self.doc.entry != Some(e) {
                return None;
            }
        }
        Some(match entry {
            Some(Entry::Workshop(_)) => return None,
            Some(Entry::Guide(g)) => {
                format!("https://steamcommunity.com/sharedfiles/filedetails/?id={g}")
            }
            Some(Entry::Topic(f, t)) => {
                format!("https://steamcommunity.com/app/{id}/discussions/{f}/{t}/")
            }
            None => match self.tab {
                Tab::Home => url(id, Link::Hub),
                Tab::Guides => url(id, Link::Guides),
                Tab::Topics => format!("https://steamcommunity.com/app/{id}/discussions/"),
                Tab::Workshop => return None,
            },
        })
    }
}
fn page_allowed(current: usize, next: usize, more: bool) -> bool {
    next < 1000
        && (next <= current && current - next <= 1 || next == current.saturating_add(1) && more)
}
impl Launcher {
    pub(crate) fn community_game(&self, id: u32) -> Option<usize> {
        if id == 0
            || self.rt.community.app != id
            || !self.region.includes(Store::Steam)
            || self.rt.hidden_steam.contains(&id)
        {
            return None;
        }
        self.games
            .iter()
            .enumerate()
            .find(|(i, g)| self.stores(*i).0 == id && !self.hidden(g))
            .map(|(i, _)| i)
    }
    fn community_fetch<T: Send + 'static>(
        &mut self,
        slot: fn(&mut Hub) -> &mut Load<T>,
        work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
        cx: &mut Cx,
    ) {
        let key = Arc::new(());
        *slot(&mut self.rt.community) = Load::Waiting(key.clone());
        if self.demo || cfg!(test) {
            return;
        }
        let (owner, id) = (self.rt.profile_key, self.rt.community.app);
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or(Err("Не удалось прочитать страницу Steam."))
        });
        cx.spawn(async move |weak, cx| {
            let answer = job.await;
            let _ = weak.update(cx, |app, cx| {
                if app.rt.profile_key == owner
                    && app.community_game(id).is_some()
                    && slot(&mut app.rt.community).settle(&key, answer)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(crate) fn community_lists(&mut self, cx: &mut Cx) {
        let s = &self.rt.community;
        let (id, tab) = (s.app, s.tab);
        if matches!(tab, Tab::Home | Tab::Guides) && matches!(s.guides, Load::Idle) {
            let (page, lang, sort) = (s.guide_page, s.language, s.sort);
            self.community_fetch(
                |h| &mut h.guides,
                move || guides::list(id, page, lang, sort),
                cx,
            )
        }
        let s = &self.rt.community;
        if matches!(tab, Tab::Home | Tab::Topics) && matches!(s.topics, Load::Idle) {
            let page = s.topic_page;
            self.community_fetch(|h| &mut h.topics, move || discussions::list(id, page), cx)
        }
        let s = &self.rt.community;
        if matches!(tab, Tab::Home | Tab::Workshop) && matches!(s.workshop, Load::Idle) {
            let (page, sort) = (s.workshop_page, s.workshop_sort);
            let search = s.workshop_query.applied.clone();
            self.community_fetch(
                |h| &mut h.workshop,
                move || workshop::search(id, page, sort, &search),
                cx,
            )
        }
    }
    pub(crate) fn community_open(&mut self, i: usize, guides: bool, cx: &mut Cx) {
        if self.games.get(i).is_none_or(|g| self.hidden(g)) {
            return;
        }
        let id = self.stores(i).0;
        if id == 0 || self.rt.hidden_steam.contains(&id) {
            return;
        }
        self.history
            .retain(|(p, _, _)| !matches!(p, P::Community(_) | P::Contribution(_)));
        self.rt.community = Hub {
            app: id,
            from_shop: self.on_store_product(i),
            tab: if guides { Tab::Guides } else { Tab::Home },
            ..Default::default()
        };
        self.goto(P::Community(id));
        self.community_lists(cx);
        cx.notify();
    }
    pub(crate) fn community_action(&mut self, id: u32, action: Action, cx: &mut Cx) {
        self.reconcile_workshop();
        let Some(i) = self.community_game(id) else {
            return;
        };
        let reading = self.page == P::Contribution(id);
        if self.page != P::Community(id) && !reading {
            return;
        }
        if matches!(
            action,
            Action::Subscriptions(_)
                | Action::Check(_)
                | Action::Change(..)
                | Action::Cancel(_)
                | Action::Confirm(..)
        ) {
            self.subscription_action(action, cx);
            return;
        }
        let hub = &mut self.rt.community;
        if let Action::Original(entry) = action {
            if reading == entry.is_some() {
                if let Some(url) = hub.source(entry) {
                    self.open_link(url, cx)
                }
            }
            return;
        }
        if reading {
            let doc = &mut hub.doc;
            let Some(entry) = doc.entry else { return };
            let page = match action {
                Action::Replies(target, page)
                    if target == entry
                        && page != doc.page
                        && matches!(entry, Entry::Topic(..))
                        && doc
                            .body
                            .data()
                            .is_some_and(|b| page_allowed(doc.page, page, b.more)) =>
                {
                    page
                }
                Action::RetryEntry(target)
                    if target == entry && matches!(doc.body, Load::Error(_)) =>
                {
                    doc.page
                }
                _ => return,
            };
            doc.page = page;
            *doc.lines.get_mut() = Default::default();
            self.community_fetch(
                |h| &mut h.doc.body,
                move || Body::fetch(id, entry, page),
                cx,
            );
        } else {
            match action {
                Action::Select(Tab::Workshop) if !hub.show_workshop() => return,
                Action::Select(tab) if hub.tab != tab => {
                    hub.subscriptions = Default::default();
                    hub.tab = tab;
                }
                Action::Workshop(page, sort) if hub.tab == Tab::Workshop => {
                    if hub.subscriptions.active || sort != hub.workshop_sort {
                        if page != 0 {
                            return;
                        }
                    } else if page == hub.workshop_page
                        || !page_allowed(
                            hub.workshop_page,
                            page,
                            hub.workshop.data().is_some_and(|b| b.more),
                        )
                    {
                        return;
                    }
                    if page != hub.workshop_page || sort != hub.workshop_sort {
                        hub.workshop = Load::Idle;
                    }
                    hub.subscriptions = Default::default();
                    hub.workshop_page = page;
                    hub.workshop_sort = sort;
                }
                Action::Guides(page, lang, sort) if hub.tab == Tab::Guides => {
                    let changed = lang != hub.language || sort != hub.sort;
                    if changed && page != 0
                        || !changed
                            && (page == hub.guide_page
                                || !page_allowed(
                                    hub.guide_page,
                                    page,
                                    hub.guides.data().is_some_and(|v| v.more),
                                ))
                    {
                        return;
                    }
                    (hub.guide_page, hub.language, hub.sort) = (page, lang, sort);
                    hub.guides = Load::Idle;
                }
                Action::Topics(page)
                    if hub.tab == Tab::Topics
                        && page_allowed(
                            hub.topic_page,
                            page,
                            hub.topics.data().is_some_and(|v| v.more),
                        )
                        && hub.topic_page != page =>
                {
                    hub.topic_page = page;
                    hub.topics = Load::Idle;
                }
                Action::Retry(Tab::Guides)
                    if matches!(hub.tab, Tab::Home | Tab::Guides)
                        && matches!(hub.guides, Load::Error(_)) =>
                {
                    hub.guides = Load::Idle
                }
                Action::Retry(Tab::Topics)
                    if matches!(hub.tab, Tab::Home | Tab::Topics)
                        && matches!(hub.topics, Load::Error(_)) =>
                {
                    hub.topics = Load::Idle
                }
                Action::Retry(Tab::Workshop)
                    if hub.tab == Tab::Workshop
                        && !hub.subscriptions.active
                        && matches!(hub.workshop, Load::Error(_)) =>
                {
                    hub.workshop = Load::Idle
                }
                Action::News(n) if hub.tab == Tab::Home => {
                    self.browse_external(Route::Article(id, n), cx);
                    return;
                }
                Action::Reviews => {
                    self.review_action(review_feed::Action::Open(i), cx);
                    return;
                }
                Action::Read(entry) => {
                    let Some((headline, author)) = hub.find(entry) else {
                        return;
                    };
                    hub.doc = Document {
                        entry: Some(entry),
                        headline: headline.into(),
                        author: author.into(),
                        workshop: if let Entry::Workshop(key) = entry {
                            hub.workshop_row(key).cloned()
                        } else {
                            None
                        },
                        ..Default::default()
                    };
                    self.history
                        .retain(|(p, _, _)| !matches!(p, P::Contribution(_)));
                    self.goto(P::Contribution(id));
                    if let Entry::Workshop(key) = entry {
                        self.subscription_action(Action::Check(key), cx);
                    }
                    self.community_fetch(
                        |h| &mut h.doc.body,
                        move || Body::fetch(id, entry, 0),
                        cx,
                    );
                    cx.notify();
                    return;
                }
                _ => return,
            }
            self.community_lists(cx);
        }
        self.target = 0.;
        self.scroll = 0.;
        cx.notify();
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_community(&mut self, scene: &str, cx: &mut Cx) {
        let scene = scene.strip_prefix("compact-").unwrap_or(scene);
        let game = if scene == "workshop-empty" {
            "cyberpunk"
        } else {
            "cs2"
        };
        let Some(i) = self.games.iter().position(|g| g.key == game) else {
            return;
        };
        let id = self.stores(i).0;
        self.community_open(i, scene.starts_with("guide"), cx);
        let hub = &mut self.rt.community;
        if scene == "community" || scene.starts_with("workshop") {
            if scene != "community" {
                hub.tab = Tab::Workshop;
            }
            if scene == "workshop-recent" {
                hub.workshop_sort = workshop::Sort::Recent;
            }
            hub.workshop = match workshop::list(id, 0, hub.workshop_sort) {
                Ok(list) => Load::Ready(list),
                Err(e) => Load::Error(e),
            };
            if matches!(
                scene,
                "workshop-item"
                    | "workshop-confirm"
                    | "workshop-status-error"
                    | "workshop-following"
                    | "workshop-subscribed"
            ) {
                let sample = hub.workshop.data().is_none_or(|b| b.rows.is_empty());
                if sample {
                    hub.workshop = Load::Ready(workshop::Batch {
                        rows: vec![workshop::Item {
                            id: 1,
                            title: "Тренировочная карта".into(),
                            author: "DASH".into(),
                            ..Default::default()
                        }],
                        more: false,
                    });
                }
                self.preview_subscriptions(scene, cx);
                if let Some(entry) = self.rt.community.doc.entry.filter(|_| !sample) {
                    self.rt.community.doc.body = match Body::fetch(id, entry, 0) {
                        Ok(body) => Load::Ready(body),
                        Err(error) => Load::Error(error),
                    };
                }
                return;
            }
            if scene != "community" {
                return;
            }
        }
        if scene == "community" {
            self.rt.news.insert(id, crate::library::network::news(id));
        }
        if matches!(scene, "topic" | "forum") {
            hub.tab = Tab::Topics;
        } else {
            hub.guides = match guides::list(id, 0, hub.language, hub.sort) {
                Ok(list) => Load::Ready(list),
                Err(e) => Load::Error(e),
            };
        }
        if !scene.starts_with("guide") {
            hub.topics = match discussions::list(id, 0) {
                Ok(list) => Load::Ready(list),
                Err(e) => Load::Error(e),
            };
        }
        let entries = match scene {
            "topic" => hub.topics.data().map(|list| {
                list.rows
                    .iter()
                    .take(3)
                    .map(|t| Entry::Topic(t.forum, t.id))
                    .collect::<Vec<_>>()
            }),
            "guide" => hub.guides.data().map(|list| {
                list.rows
                    .iter()
                    .take(3)
                    .map(|g| Entry::Guide(g.id))
                    .collect::<Vec<_>>()
            }),
            _ => None,
        };
        for entry in entries.unwrap_or_default() {
            if let Ok(data) = Body::fetch(id, entry, 0) {
                self.community_action(id, Action::Read(entry), cx);
                self.rt.community.doc.body = Load::Ready(data);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cmd, A};
    use gpui::{AppContext, TestAppContext};

    pub(super) fn sample_workshop(first: u64, len: u64, more: bool) -> workshop::Batch {
        workshop::Batch {
            rows: (first..first + len)
                .map(|id| workshop::Item {
                    id,
                    title: format!("Тестовая карта {id}"),
                    author: "Автор".into(),
                    subscriptions: Some(4321),
                    stars: Some(5),
                    ..Default::default()
                })
                .collect(),
            more,
        }
    }

    #[gpui::test]
    fn workshop_handles_absent_items_retries_and_changed_sort(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cs2");
            let id = a.stores(i).0;
            a.goto(P::Game(i));
            a.community_open(i, false, cx);
            a.rt.community.workshop = Load::Ready(workshop::Batch::default());
            assert!(!a.rt.community.show_workshop());
            a.community_action(id, Action::Select(Tab::Workshop), cx);
            assert!(a.rt.community.tab == Tab::Home);
            a.rt.community.workshop = Load::Error("Повторить");
            a.community_action(id, Action::Select(Tab::Workshop), cx);
            a.community_action(id, Action::Retry(Tab::Workshop), cx);
            let Load::Waiting(ticket) = &a.rt.community.workshop else {
                panic!("missing retry")
            };
            let ticket = ticket.clone();
            a.community_action(id, Action::Workshop(0, workshop::Sort::Recent), cx);
            assert!(!a
                .rt
                .community
                .workshop
                .settle(&ticket, Ok(sample_workshop(7, 2, true))));
            a.rt.community.workshop = Load::Ready(sample_workshop(21, 2, true));
            a.community_action(id, Action::Workshop(3, workshop::Sort::Recent), cx);
            a.community_action(id, Action::Workshop(1, workshop::Sort::Popular), cx);
            assert_eq!(a.rt.community.workshop_page, 0);
            a.community_action(id, Action::Workshop(1, workshop::Sort::Recent), cx);
            assert_eq!(a.rt.community.workshop_page, 1);
            a.rt.community.workshop = Load::Ready(sample_workshop(41, 1, false));
            a.community_action(id, Action::Workshop(2, workshop::Sort::Recent), cx);
            assert_eq!(a.rt.community.workshop_page, 1);
            a.community_action(id, Action::Read(Entry::Workshop(21)), cx);
            assert!(a.page == P::Community(id));
            a.community_action(id, Action::Original(None), cx);
            let e = Entry::Workshop(41);
            a.scroll = 213.;
            a.community_action(id, Action::Read(e), cx);
            assert!(a.page == P::Contribution(id));
            a.rt.community.doc.body = Load::Error("Нет подключения");
            a.community_action(id, Action::RetryEntry(e), cx);
            assert!(matches!(a.rt.community.doc.body, Load::Waiting(_)));
            a.rt.community.doc.body = Load::Ready(Body {
                text: vec![Paragraph::Text("Описание ".repeat(36))],
                more: false,
            });
            for w in [554., 800., 1456.] {
                assert!(a.body(w, 540., cx).1.is_finite());
            }
            a.community_action(id, Action::Original(Some(e)), cx);
            a.act(A::Back, cx);
            assert!(a.page == P::Community(id) && a.scroll == 213. && a.target == 213.);
            assert_eq!(a.rt.community.workshop_page, 1);
            assert_eq!(a.rt.community.workshop_sort, workshop::Sort::Recent);
            a.rt.hidden_steam.insert(id);
            a.community_action(id, Action::Read(e), cx);
            assert!(a.page == P::Community(id) && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn workshop_search_reverts_drafts_and_resets_pagination(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            window.focus(&a.focus, cx);
            a.rt = crate::runtime::Runtime::preview();
            a.motion = false;
            let i = a.index("cs2");
            a.goto(P::Game(i));
            a.community_open(i, false, cx);
            a.rt.community.tab = Tab::Workshop;
            a.rt.community.workshop_page = 3;
            a.rt.community.workshop = Load::Ready(sample_workshop(11, 12, true));
            a
        });
        ui.run_until_parked();
        ui.simulate_keystrokes("ctrl-f a i m enter");
        app.read_with(ui, |a, _| {
            assert_eq!(a.rt.community.workshop_query.applied, "aim");
            assert_eq!(a.rt.community.workshop_page, 0);
        });
        ui.simulate_keystrokes("ctrl-k x escape");
        app.read_with(ui, |a, _| {
            assert_eq!(a.rt.community.workshop_query.editor.text, "aim")
        });
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Community(730)
            && a.rt.community.workshop_query.applied.is_empty()));
    }

    #[gpui::test]
    fn workshop_tiles_open_inside_dash_in_both_layouts(cx: &mut TestAppContext) {
        use gpui::{point, px, size, Modifiers};
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, std::time::Instant::now());
            a.rt = crate::runtime::Runtime::preview();
            a.motion = false;
            let i = a.index("cs2");
            a.goto(P::Game(i));
            a.community_open(i, false, cx);
            a.rt.community.tab = Tab::Workshop;
            a.rt.community.workshop = Load::Ready(sample_workshop(11, 12, true));
            a
        });
        for (width, top) in [(920., false), (1366., true)] {
            app.update(ui, |a, cx| {
                a.rt.prefs.top_nav = top;
                cx.notify();
            });
            ui.simulate_resize(size(px(width), px(720.)));
            ui.run_until_parked();
            let left = app.read_with(ui, |a, _| a.studio.inset[0] + a.studio.pad);
            ui.simulate_click(point(px(left + 85.), px(414.)), Modifiers::default());
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| a.page == P::Contribution(730)
                && a.rt.community.doc.entry == Some(Entry::Workshop(11))));
            ui.simulate_keystrokes("escape");
            assert!(app.read_with(ui, |a, _| a.page == P::Community(730)
                && a.rt.opened.is_empty()));
        }
    }

    #[test]
    fn old_search_cannot_hijack_a_second_request_for_the_same_game() {
        let old = Arc::new(());
        let next = Arc::new(());
        let mut current = Load::Waiting(next.clone());
        assert!(!current.settle(&old, Ok(1)));
        assert!(current.settle(&next, Ok(2)));
        assert!(!current.settle(&next, Err("late")));
        assert_eq!(current.data(), Some(&2));
        assert!(page_allowed(1, 0, false));
        assert!(!page_allowed(5, 7, true));
        assert!(!page_allowed(5, 6, false));
        assert!(!page_allowed(999, 1000, true));
    }

    #[gpui::test]
    fn guide_stays_in_dash_and_returns_to_the_same_position(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.games.iter().position(|g| g.key == "cs2").unwrap();
            let id = a.stores(i).0;
            assert_eq!(id, 730);
            a.goto(P::Game(i));
            a.act(A::Ui(Cmd::Link(440, Link::Guides)), cx);
            assert!(a.page == P::Game(i));
            a.act(A::Ui(Cmd::Link(id, Link::Guides)), cx);
            assert!(a.page == P::Community(id) && a.rt.community.tab == Tab::Guides);
            let e = Entry::Guide(82);
            a.community_action(id, Action::Read(e), cx);
            assert!(a.page == P::Community(id));
            a.rt.community.guides = Load::Ready(guides::Batch {
                rows: vec![guides::Guide {
                    id: 82,
                    title: "Оружие".into(),
                    author: "Автор".into(),
                    image: None,
                    summary: "Для начинающих".into(),
                }],
                more: false,
            });
            a.scroll = 157.;
            a.community_action(id, Action::Read(e), cx);
            assert!(a.page == P::Contribution(id));
            a.rt.community.doc.body = Load::Ready(Body {
                text: vec![
                    Paragraph::Heading("Заголовок".into()),
                    Paragraph::Text("Текст ".repeat(110)),
                ],
                more: false,
            });
            let narrow = a.body(610., 610., cx).1;
            let wide = a.body(1370., 770., cx).1;
            assert!(narrow > wide);
            a.community_action(id, Action::Original(Some(Entry::Guide(24))), cx);
            assert!(a.rt.opened.is_empty());
            a.community_action(id, Action::Original(Some(e)), cx);
            assert_eq!(
                a.rt.opened,
                ["https://steamcommunity.com/sharedfiles/filedetails/?id=82"]
            );
            a.act(A::Back, cx);
            assert!(a.page == P::Community(id));
            assert_eq!(a.scroll, 157.);
            a.rt.hidden_steam.insert(id);
            a.community_action(id, Action::Read(e), cx);
            assert!(a.community_game(id).is_none());
            assert!(a.page == P::Community(id));
            a.act(A::Back, cx);
            assert!(a.page == P::Game(i));
        });
    }

    #[gpui::test]
    fn community_from_shop_only_pages_the_selected_thread(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.games.iter().position(|g| g.key == "cs2").unwrap();
            let id = a.stores(i).0;
            a.goto(P::Shop);
            a.goto(P::Game(i));
            a.act(A::Ui(Cmd::Community(i)), cx);
            assert!(a.rt.community.from_shop);
            a.community_action(id, Action::Select(Tab::Topics), cx);
            a.rt.community.topics = Load::Ready(discussions::Batch {
                rows: vec![discussions::Topic {
                    id: 6,
                    forum: 0,
                    title: "Обновление".into(),
                    date: "15 мая".into(),
                    author: "Автор".into(),
                    replies: 20,
                }],
                more: true,
            });
            assert!(a.body(668., 540., cx).1 > 0.);
            let e = Entry::Topic(0, 6);
            a.community_action(id, Action::Read(e), cx);
            a.rt.community.doc.body = Load::Ready(Body {
                text: vec![Paragraph::Text("Тема".into())],
                more: true,
            });
            a.community_action(id, Action::Replies(Entry::Topic(3, 6), 1), cx);
            assert_eq!(a.rt.community.doc.page, 0);
            a.community_action(id, Action::Replies(e, 0), cx);
            assert!(a.rt.community.doc.body.data().is_some());
            a.community_action(id, Action::Replies(e, 1), cx);
            assert_eq!(a.rt.community.doc.page, 1);
            assert!(matches!(a.rt.community.doc.body, Load::Waiting(_)));
            a.act(A::Back, cx);
            a.community_action(id, Action::Select(Tab::Guides), cx);
            a.community_action(id, Action::Read(e), cx);
            assert!(a.page == P::Community(id));
            a.rt.community.topics = Load::Error("Повторить");
            a.community_action(id, Action::Retry(Tab::Topics), cx);
            assert!(matches!(a.rt.community.topics, Load::Error(_)));
            a.community_action(id, Action::Guides(0, Language::All, Sort::Recent), cx);
            assert_eq!(a.rt.community.language, Language::All);
            assert_eq!(a.rt.community.sort, Sort::Recent);
            assert!(a.rt.opened.is_empty());
        });
    }
}
