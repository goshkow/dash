//! A bounded in-memory reader for public reviews. No account data or review text on disk.
use super::*;
use crate::reviews::{Batch, Query, Review};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open(usize),
    Filter(Query),
    Chart(Query),
    FullHistory(Query, bool),
    RetryHistory(Query),
    Advanced(Query),
    ProductFilter(Query),
    ProductMore(Query, u64),
    Page(usize),
    More(u64),
    Profile(u64),
}

#[derive(Default)]
pub(crate) struct Feed {
    pub query: Query,
    pub total: Option<u32>,
    pub balance: Option<(u32, u32)>,
    pub history: Option<Vec<reviews::history::Period>>,
    pub chart: bool,
    pub full_history: bool,
    pub advanced: bool,
    pub history_loading: bool,
    pub history_failed: bool,
    history_request: Option<std::sync::Arc<()>>,
    pub page: usize,
    pages: VecDeque<(usize, Vec<Review>)>,
    cursors: Vec<String>,
    seen: HashMap<u64, usize>,
    pub expanded: HashSet<u64>,
    pub failed: Option<usize>,
    pub loading: Option<usize>,
    request: Option<std::sync::Arc<()>>,
    pub reply_layout: std::cell::RefCell<HashMap<u64, (u32, usize)>>,
    pub layout: std::cell::RefCell<HashMap<u64, (u32, usize)>>,
}

impl Feed {
    pub fn product_query(&self, app: u32) -> Query {
        if self.query.app == app {
            self.query
        } else {
            Query::for_app(app)
        }
    }

    pub fn product_rows<'a>(&'a self, query: Query, initial: &'a [Review]) -> &'a [Review] {
        let rows = if query == Query::for_app(query.app) {
            initial
        } else {
            self.rows()
        };
        &rows[..rows.len().min(3)]
    }

    fn toggle(&mut self, id: u64) {
        if !self.expanded.insert(id) {
            self.expanded.remove(&id);
        }
    }

    pub fn rows(&self) -> &[Review] {
        self.pages
            .iter()
            .find(|p| p.0 == self.page)
            .map_or(&[], |p| p.1.as_slice())
    }
    pub fn has_next(&self) -> bool {
        self.cursors.len() > self.page + 1
    }
    fn reset(&mut self, query: Query) {
        *self = Self {
            query,
            cursors: vec!["*".into()],
            ..Self::default()
        };
    }
    fn filter(&mut self, query: Query) {
        // The global graph is per game. Page cursors and scores are per query.
        if self.query.app != query.app {
            return;
        }
        let old = std::mem::take(self);
        self.reset(query);
        self.advanced = old.advanced;
        self.chart = old.chart;
        self.full_history = old.full_history;
        self.history = old.history;
        self.history_request = old.history_request;
        self.history_failed = old.history_failed;
        self.history_loading = old.history_loading;
    }
    fn finish_history(
        &mut self,
        app: u32,
        token: &std::sync::Arc<()>,
        data: Option<Vec<reviews::history::Period>>,
    ) -> bool {
        if self.query.app != app
            || !self
                .history_request
                .as_ref()
                .is_some_and(|active| std::sync::Arc::ptr_eq(active, token))
        {
            return false;
        }
        self.history_request = None;
        self.history_loading = false;
        self.history_failed = data.is_none();
        self.history = data;
        true
    }
    fn visible_page(&mut self, index: usize) {
        self.expanded.clear();
        self.layout.get_mut().clear();
        self.reply_layout.get_mut().clear();
        self.page = index;
        self.failed = None;
    }
    // Both surfaces can be active at once. A changed filter invalidates only
    // its own pending response, including when a player toggles back quickly.
    fn finish_request(
        &mut self,
        token: &std::sync::Arc<()>,
        data: Option<Batch>,
        inline: bool,
    ) -> bool {
        if !self
            .request
            .as_ref()
            .is_some_and(|p| std::sync::Arc::ptr_eq(p, token))
        {
            return false;
        }
        let Some(index) = self.loading.take() else {
            return false;
        };
        self.request = None;
        if let Some(mut page) = data {
            if inline {
                page.rows.truncate(3);
                page.next = None;
                for row in &mut page.rows {
                    row.author = None;
                }
            }
            self.accept(index, page);
        } else {
            self.failed = Some(index);
        }
        true
    }
    fn accept(&mut self, index: usize, mut data: Batch) {
        if index == 0 {
            self.total = data.total;
            self.balance = data.balance;
        }
        let mut ids = HashSet::new();
        data.rows.retain(|row| {
            row.id != 0 && ids.insert(row.id) && self.seen.get(&row.id).is_none_or(|&n| n == index)
        });
        if index + 1 == self.cursors.len() && !data.rows.is_empty() {
            if let Some(next) = data
                .next
                .filter(|s| !s.is_empty() && !self.cursors.contains(s))
            {
                self.cursors.push(next);
            }
        }
        // An overlapping last cursor must leave the reader on the last useful page.
        if index > 0 && data.rows.is_empty() && index + 1 == self.cursors.len() && self.page < index
        {
            self.cursors.truncate(index);
            return;
        }
        for r in &data.rows {
            self.seen.insert(r.id, index);
        }
        self.pages.retain(|p| p.0 != index);
        self.pages.push_front((index, data.rows));
        self.pages.truncate(5);
        self.visible_page(index);
    }
}

impl Launcher {
    fn review_history(&mut self, cx: &mut Cx) {
        let feed = &mut self.rt.reviews;
        let id = feed.query.app;
        if self.demo
            || id == 0
            || self.page != P::Reviews(id)
            || feed.history_loading
            || feed.history.is_some()
        {
            return;
        }
        let token = std::sync::Arc::new(());
        feed.history_request = Some(token.clone());
        feed.history_loading = true;
        feed.history_failed = false;
        cx.spawn(async move |weak, cx| {
            let data = cx
                .background_executor()
                .spawn(async move { reviews::history::fetch(id) })
                .await;
            let _ = weak.update(cx, |a, cx| {
                if a.rt.reviews.finish_history(id, &token, data) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn review_request(&mut self, index: usize, inline: bool, cx: &mut Cx) {
        #[cfg(test)]
        if self.demo {
            return;
        }
        let feed = if inline {
            &mut self.rt.product_reviews
        } else {
            &mut self.rt.reviews
        };
        let query = feed.query;
        if (!inline && self.page != P::Reviews(query.app)) || feed.loading.is_some() {
            return;
        }
        let Some(cursor) = feed.cursors.get(index).cloned() else {
            return;
        };
        if feed.pages.iter().any(|p| p.0 == index) {
            feed.visible_page(index);
            if !inline {
                self.scroll = 0.;
                self.target = 0.;
            }
            return;
        }
        feed.failed = None;
        feed.loading = Some(index);
        let token = std::sync::Arc::new(());
        feed.request = Some(token.clone());
        let job = cx
            .background_executor()
            .spawn(async move { reviews::fetch(query, &cursor) });
        cx.spawn(async move |weak, cx| {
            let data = job.await;
            let _ = weak.update(cx, |app, cx| {
                let feed = if inline {
                    &mut app.rt.product_reviews
                } else {
                    &mut app.rt.reviews
                };
                let before = feed.page;
                if !feed.finish_request(&token, data, inline) {
                    return;
                }
                if !inline && before != feed.page && app.page == P::Reviews(query.app) {
                    app.scroll = 0.;
                    app.target = 0.;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn review_action(&mut self, action: Action, cx: &mut Cx) {
        if let Action::ProductFilter(q) | Action::ProductMore(q, _) = action {
            let P::Game(i) = self.page else { return };
            if !q.valid()
                || self.games.get(i).is_none_or(|g| self.hidden(g))
                || self.stores(i).0 != q.app
            {
                return;
            }
            let feed = &mut self.rt.product_reviews;
            if let Action::ProductMore(_, id) = action {
                let Some(details) = self.rt.product_data.get(&q.app) else {
                    return;
                };
                if feed.product_query(q.app) != q
                    || !feed
                        .product_rows(q, &details.preview_comments)
                        .iter()
                        .any(|r| r.id == id)
                {
                    return;
                }
                if feed.query != q {
                    feed.reset(q);
                }
                feed.toggle(id);
            } else if feed.product_query(q.app) != q || feed.failed.is_some() {
                feed.reset(q);
                if q != Query::for_app(q.app) {
                    self.review_request(0, true, cx);
                }
            }
            cx.notify();
            return;
        }
        if let Action::Open(i) = action {
            let in_hub = matches!(self.page,P::Community(id) if self.community_game(id)==Some(i));
            if (!in_hub && self.page != P::Game(i))
                || self.games.get(i).is_none_or(|g| self.hidden(g))
            {
                return;
            }
            let app = self.stores(i).0;
            if app == 0 {
                return;
            }
            let query = if in_hub {
                Query::for_app(app)
            } else {
                self.rt.product_reviews.product_query(app)
            };
            self.goto(P::Reviews(app));
            self.rt.reviews.reset(query);
            self.rt.reviews.chart = true;
            self.review_history(cx);
            self.review_request(0, false, cx);
            return;
        }
        let P::Reviews(app) = self.page else { return };
        if self.rt.reviews.query.app != app {
            return;
        }
        match action {
            Action::Chart(q) if self.rt.reviews.query == q => {
                self.rt.reviews.chart = !self.rt.reviews.chart;
                if self.rt.reviews.chart {
                    self.review_history(cx);
                }
            }
            Action::FullHistory(q, show) if self.rt.reviews.query == q => {
                self.rt.reviews.full_history = show;
            }
            Action::Advanced(q) if self.rt.reviews.query == q => {
                self.rt.reviews.advanced = !self.rt.reviews.advanced;
            }
            Action::RetryHistory(q)
                if self.rt.reviews.query == q && self.rt.reviews.history_failed =>
            {
                self.review_history(cx);
            }
            Action::Filter(query)
                if query.app == app && query.valid() && query != self.rt.reviews.query =>
            {
                self.rt.reviews.filter(query);
                self.scroll = 0.;
                self.target = 0.;
                self.review_request(0, false, cx)
            }
            Action::Page(n) => self.review_request(n, false, cx),
            Action::More(id) if self.rt.reviews.rows().iter().any(|r| r.id == id) => {
                self.rt.reviews.toggle(id);
            }
            Action::Profile(id)
                if dash_cm::is_person(id)
                    && self.rt.reviews.rows().iter().any(|r| r.author == Some(id)) =>
            {
                if self.rt.steam.id == Some(id) {
                    self.goto(P::SteamProfile);
                } else {
                    self.show_steam_profile(id);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Batch, Feed, Query, Review};
    use crate::{Launcher, P};
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;
    fn batch(ids: &[u64], next: &str) -> Batch {
        Batch {
            rows: ids
                .iter()
                .map(|&id| Review {
                    id,
                    author: Some(76561197960265739),
                    ..Default::default()
                })
                .collect(),
            next: Some(next.to_owned()),
            ..Default::default()
        }
    }
    #[test]
    fn global_history_survives_filters_but_not_switching_games() {
        let mut f = Feed::default();
        let q = Query::for_app(440);
        f.reset(q);
        let token = std::sync::Arc::new(());
        f.history_request = Some(token.clone());
        f.history_loading = true;
        f.advanced = true;
        f.accept(
            0,
            Batch {
                total: Some(42),
                balance: Some((30, 12)),
                ..Default::default()
            },
        );
        f.accept(1, Batch::default());
        assert_eq!(f.total, Some(42));
        f.filter(Query {
            time: 2,
            deck: true,
            ..q
        });
        assert!(f.total.is_none() && f.balance.is_none() && f.advanced && f.history_loading);
        assert!(f.finish_history(440, &token, Some(vec![])));
        f.filter(q);
        assert!(f.history.is_some() && !f.history_loading);
        f.reset(Query::for_app(730));
        assert!(f.history.is_none() && !f.advanced);
        assert!(!f.finish_history(440, &token, Some(vec![])));
        f.reset(q);
        f.history_request = Some(std::sync::Arc::new(()));
        assert!(!f.finish_history(440, &token, None));
        assert!(!f.history_failed);
    }

    #[test]
    fn inline_requests_ignore_stale_tokens_and_restore_the_product_preview() {
        let initial = batch(&[5, 6], "").rows;
        let mut feed = Feed::default();
        let q = Query::for_app(440);
        let filtered = Query { filter: 2, ..q };
        let stale = std::sync::Arc::new(());
        feed.reset(q);
        feed.request = Some(stale.clone());
        feed.loading = Some(0);
        feed.reset(filtered);
        let current = std::sync::Arc::new(());
        feed.request = Some(current.clone());
        feed.loading = Some(0);
        assert!(!feed.finish_request(&stale, Some(batch(&[1], "")), true));
        assert_eq!(feed.loading, Some(0));
        assert!(feed.finish_request(&current, Some(batch(&[7, 8, 9, 10], "next")), true));
        let rows = feed.product_rows(filtered, &initial);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.author.is_none()) && !feed.has_next());
        let other = feed.product_query(620);
        assert_eq!(other, Query::for_app(620));
        assert_eq!(feed.product_rows(other, &initial)[0].id, 5);
        feed.reset(q);
        assert_eq!(feed.product_rows(q, &initial)[1].id, 6);
        assert!(!feed.finish_request(&current, None, true));
        assert!(feed.failed.is_none());
    }
    #[test]
    fn cursor_overlap_never_repeats_a_review_or_loops() {
        let mut feed = Feed::default();
        feed.reset(Query {
            app: 440,
            ..Default::default()
        });
        feed.accept(0, batch(&[11, 11, 12], "two"));
        assert_eq!(feed.rows().len(), 2);
        assert!(feed.has_next());
        feed.accept(1, batch(&[12, 13], "three"));
        assert_eq!(feed.rows()[0].id, 13);
        feed.accept(2, batch(&[11, 13], "four"));
        assert!(!feed.has_next() && feed.page == 1);
        feed.accept(1, batch(&[13], "two"));
        assert!(!feed.has_next());
        for i in 2..12 {
            feed.accept(i, batch(&[i as u64 + 41], "two"))
        }
        assert_eq!(feed.pages.len(), 5);
    }
    #[gpui::test]
    fn review_author_returns_to_the_same_reader(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Reviews(440));
            a.rt.reviews.reset(Query {
                app: 440,
                ..Default::default()
            });
            a.rt.reviews.accept(0, batch(&[5], "two"));
            a.review_action(Action::More(5), cx);
            a.scroll = 421.;
            a.review_action(Action::Profile(76561197960265740), cx);
            assert!(a.page == P::Reviews(440));
            a.review_action(Action::Profile(76561197960265739), cx);
            assert!(a.page == P::Showcase);
            assert_eq!(a.rt.decorations.friend, Some(76561197960265739));
            a.go_back();
            assert!(a.page == P::Reviews(440) && a.scroll == 421.);
            assert!(a.rt.reviews.expanded.contains(&5));

            let owner = 76561197960265739;
            a.rt.steam.id = Some(owner);
            a.review_action(Action::Profile(owner), cx);
            assert!(a.page == P::SteamProfile && a.rt.decorations.friend.is_none());
            a.go_back();
            assert!(a.page == P::Reviews(440) && a.scroll == 421.);
            assert!(a.rt.reviews.expanded.contains(&5));
        });
    }

    #[gpui::test]
    fn graph_and_advanced_filters_drive_the_query_in_both_layouts(cx: &mut TestAppContext) {
        use crate::reviews::history::Period;
        use gpui::{point, px, size, Modifiers};
        let first = Period {
            start: 1704067200,
            end: 1706745599,
            up: 300,
            down: 80,
        };
        let second = Period {
            start: 1706745600,
            end: 1709251199,
            up: 60,
            down: 6,
        };
        for width in [920., 1520.] {
            let (app, ui) = cx.add_window_view(|_, cx| {
                let mut a = Launcher::new(cx.focus_handle(), Instant::now());
                a.rt = crate::runtime::Runtime::preview();
                a.rt.prefs.top_nav = true;
                a.motion = false;
                a.demo = true;
                let id = a.games[a.index("cyberpunk")].steam;
                a.goto(P::Reviews(id));
                a.rt.reviews.reset(Query::for_app(id));
                a.rt.reviews.chart = true;
                a.rt.reviews.history = Some(vec![first, second]);
                a
            });
            ui.simulate_resize(size(px(width), px(830.)));
            ui.run_until_parked();
            let (w, top) = app.read_with(ui, |a, _| {
                ((width - 2. * a.studio.pad).min(1120.), a.studio.inset[1])
            });
            let mut click = |x: f32, y: f32| {
                ui.simulate_click(
                    point(px((width - w) * 0.5 + x), px(top + y)),
                    Modifiers::default(),
                );
                ui.run_until_parked();
                app.read_with(ui, |a, _| {
                    (
                        a.rt.reviews.query,
                        a.rt.reviews.advanced,
                        a.rt.reviews.chart,
                    )
                })
            };
            assert_eq!(
                click(w * 0.25, 200.).0.dates,
                Some((first.start, first.end))
            );
            assert_eq!(click(w * 0.25, 200.).0.dates, None);
            assert!(!click(95., 146.).2);
            let summary = 123. + 46. + 12. + 64. + if w < 796. { 48. } else { 0. };
            assert!(click(w - 70., summary).1);
            let base = summary + 29.;
            let (x, y) = if w >= 910. {
                let left = 32. + ((w - 48.) * 0.56).round();
                (left + (w - left - 16.) * 0.75, base + 131.)
            } else {
                (126. + (w - 142.) * 0.75, base + 29. + 132.)
            };
            assert!(click(x, y).0.deck);
            assert!(!click(w - 205., summary).0.deck);
        }
    }

    #[gpui::test]
    fn reader_blurs_scrolling_content_and_the_back_label_returns_to_the_game(
        cx: &mut TestAppContext,
    ) {
        use crate::view::TOP_NAV;
        use gpui::{hsla, point, px, size, Modifiers};

        for upper in [true, false] {
            let (app, ui) = cx.add_window_view(|_, cx| {
                let mut a = Launcher::new(cx.focus_handle(), Instant::now());
                a.rt = crate::runtime::Runtime::preview();
                a.rt.prefs.top_nav = upper;
                a.motion = false;
                let i = a.index("cyberpunk");
                let id = a.games[i].steam;
                a.goto(P::Game(i));
                a.goto(P::Reviews(id));
                a.rt.reviews.reset(Query::for_app(id));
                a.rt.reviews.accept(0, batch(&[1, 2, 3, 4, 5, 6], ""));
                a
            });
            ui.simulate_resize(size(px(920.), px(600.)));
            ui.run_until_parked();
            if upper {
                // Scroll the filter bar underneath the shared menu.
                app.update(ui, |a, cx| {
                    a.target = 150.;
                    cx.notify();
                });
                ui.run_until_parked();
                ui.update(|window, _| {
                    let quads = window.painted_quads();
                    let mut markers = quads
                        .iter()
                        .enumerate()
                        .filter(|(_, q)| q.background == hsla(0.71875, 0., 0.084, 0.997).into());
                    let (i, menu) = markers.next().expect("top navigation blur");
                    assert!(markers.next().is_none());
                    assert_eq!(
                        menu.bounds.size.height,
                        px(TOP_NAV).scale(window.scale_factor())
                    );
                    assert!(quads[..i].iter().any(|q| {
                        q.bounds.top() < menu.bounds.bottom()
                            && q.bounds.bottom() > menu.bounds.bottom()
                            && q.content_mask.bounds.top() < menu.bounds.bottom()
                            && q.bounds.size.width < menu.bounds.size.width
                    }));
                });
                app.update(ui, |a, cx| {
                    a.target = 0.;
                    cx.notify();
                });
                ui.run_until_parked();
            }
            // Click the label to the right of the old 42-pixel icon button.
            let label = app.read_with(ui, |a, _| {
                let [left, top] = a.studio.inset;
                point(px(left + a.studio.pad + 73.), px(top + 62.))
            });
            ui.simulate_click(label, Modifiers::default());
            assert!(app.read_with(ui, |a, _| a.page == P::Game(a.index("cyberpunk"))));
        }
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_reviews(&mut self) {
        let app = self.games[self.index("cyberpunk")].steam;
        let advanced = self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.ends_with("reviews-filters"));
        let query = Query {
            app,
            time: if advanced { 3 } else { 0 },
            purchase: u8::from(advanced),
            language_all: advanced,
            ..Default::default()
        };
        self.goto(P::Reviews(app));
        self.rt.reviews.reset(query);
        self.rt.reviews.advanced = advanced;
        self.rt.reviews.chart = true;
        self.rt.reviews.history = reviews::history::fetch(app);
        self.rt.reviews.history_failed = self.rt.reviews.history.is_none();
        match reviews::fetch(query, "*") {
            Some(data) => self.rt.reviews.accept(0, data),
            None => self.rt.reviews.failed = Some(0),
        }
    }
}
