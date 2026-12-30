//! A single reader belongs to the current session. Requests may finish after
//! the user opens a different post, switches accounts, or hides the game.
use crate::{
    article_data::{self, Paragraph},
    library::network::Story,
    model::Game,
    Cx, Launcher, P,
};
use std::{cell::RefCell, sync::Arc};

#[derive(Default)]
pub(crate) struct Reader {
    pub(crate) app: u32,
    pub(crate) story: Option<Story>,
    pub(crate) from_store: bool,
    pub(crate) hero: std::cell::Cell<Option<[f32; 4]>>,
    pub(crate) caption: String,
    pub(crate) state: State,
    // Visible paragraphs change on scroll, line counts only on resize.
    pub(crate) layout: RefCell<(u32, Vec<usize>)>,
}

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Empty,
    Loading(Arc<()>),
    Ready(Vec<Paragraph>),
    Failed(&'static str),
}

impl Reader {
    fn pending(&self, ticket: &Arc<()>) -> bool {
        matches!(&self.state, State::Loading(open) if Arc::ptr_eq(ticket, open))
    }

    fn finish(&mut self, ticket: &Arc<()>, result: Result<Vec<Paragraph>, &'static str>) -> bool {
        if !self.pending(ticket) {
            return false;
        }
        self.state = match result {
            Ok(blocks) if !blocks.is_empty() => State::Ready(blocks),
            Ok(_) => State::Failed("В публикации нет доступного текста."),
            Err(message) => State::Failed(message),
        };
        *self.layout.get_mut() = Default::default();
        true
    }
}

impl Launcher {
    pub(crate) fn article_game(&self) -> Option<&Game> {
        if let Some(uid) = &self.rt.article_source {
            self.games.iter().find(|g| &g.uid == uid)
        } else {
            let app = self.rt.article.app;
            self.games.iter().find(|g| app != 0 && g.steam == app)
        }
    }

    pub(crate) fn article_available(&self) -> bool {
        let reader = &self.rt.article;
        let game = self.article_game();
        let title = game
            .map(|g| g.title.as_str())
            .or_else(|| {
                self.rt
                    .product_data
                    .get(&reader.app)
                    .map(|p| p.title.as_str())
            })
            .unwrap_or_default();
        if reader.story.is_none() || self.blocked(reader.app, title) {
            return false;
        }
        if self.rt.article_source.is_some() {
            game.is_some_and(|g| self.public_game(g))
        } else {
            game.is_none_or(|g| !self.hidden(g))
        }
    }

    pub(crate) fn article_origin_game(&self, page: P) -> Option<usize> {
        match page {
            P::Game(i) if i < self.games.len() => Some(i),
            P::Games | P::Home => self
                .rt
                .article_source
                .as_ref()
                .and_then(|uid| self.games.iter().position(|g| g.uid == *uid)),
            _ => None,
        }
    }

    pub(crate) fn read_article(&mut self, app: u32, story: Story, cx: &mut Cx) {
        // Article is a unit route. Older history entries must never reopen
        // the latest story at an unrelated article's scroll offset.
        self.history.retain(|(page, _, _)| *page != P::Article);
        let old = self.page;
        let offset = self.scroll;
        let origin = self.studio.origin;
        let resume = self.studio.article_turn.filter(|f| {
            f.closing
                && f.old == old
                && self
                    .rt
                    .article
                    .story
                    .as_ref()
                    .is_some_and(|s| s.link == story.link)
        });
        let (start, start_velocity) = if resume.is_some() {
            (self.studio.progress, self.studio.flight_velocity)
        } else {
            (0., 0.)
        };
        self.rt.article = Reader {
            app,
            from_store: matches!(old,P::Game(i) if self.on_store_product(i)),
            caption: article_data::title(&story.title),
            story: Some(story),
            ..Reader::default()
        };
        if !self.article_available()
            || self
                .rt
                .article
                .story
                .as_ref()
                .and_then(|story| article_data::official_url(app, story))
                .is_none()
        {
            self.rt.article = Reader::default();
            self.rt.article_source = None;
            self.notice("Эта новость недоступна.");
            cx.notify();
            return;
        }
        self.goto(P::Article);
        if let (Some(game), Some(from)) = (
            self.article_origin_game(old),
            origin.filter(|p| self.motion && p[2] > 0. && p[3] > 0.),
        ) {
            if let Some((_, _, anchor)) = self.history.last_mut() {
                *anchor = Some(from);
            }
            if let Some(f) = resume {
                self.scroll = f.detail_offset;
                self.target = self.scroll;
            }
            self.studio.article_turn = Some(crate::studio::Flight {
                game,
                old,
                from,
                offset,
                since: std::time::Instant::now(),
                start,
                start_velocity,
                closing: false,
                detail_offset: self.scroll,
            });
            self.studio.progress = start;
            self.studio.flight_velocity = start_velocity;
        }
        self.load_article(cx);
    }

    fn load_article(&mut self, cx: &mut Cx) {
        let reader = &mut self.rt.article;
        let Some(story) = reader.story.clone() else {
            return;
        };
        let app = reader.app;
        let ticket = Arc::new(());
        reader.state = State::Loading(ticket.clone());
        cx.notify();
        if self.demo || cfg!(test) {
            return;
        }
        let job = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(|| article_data::read(app, &story))
                .unwrap_or(Err("Не удалось обработать публикацию."))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |a, cx| {
                if a.rt.article.pending(&ticket) && !a.article_available() {
                    a.rt.article = Reader::default();
                    a.rt.article_source = None;
                    cx.notify();
                } else if a.rt.article.finish(&ticket, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn retry_article(&mut self, cx: &mut Cx) {
        if self.page == P::Article
            && self.article_available()
            && matches!(self.rt.article.state, State::Failed(_))
        {
            self.load_article(cx);
        }
    }

    pub(crate) fn open_original(&mut self, cx: &mut Cx) {
        if self.page != P::Article || !self.article_available() {
            return;
        }
        let reader = &self.rt.article;
        if let Some(uri) = reader
            .story
            .as_ref()
            .and_then(|story| article_data::official_url(reader.app, story))
        {
            self.open_link(uri, cx);
        }
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_article(&mut self, cx: &mut Cx) {
        let (title, date, gid) = crate::steam_data::news("arc")[0];
        let app = crate::steam_data::app_id("arc");
        self.rt.article_source = None;
        self.read_article(app, Story {
            featured: None,
            timestamp: 0,
            title: title.into(),
            link: format!("https://steamstore-a.akamaihd.net/news/externalpost/steam_community_announcements/{gid}"),
            date: date.into(),
            image: None,
        }, cx);
        self.rt.article.state = State::Ready(vec![
            Paragraph::Heading("Что изменилось".into()),
            Paragraph::Text(
                crate::steam_data::summary("arc", 0)
                    .unwrap_or_default()
                    .into(),
            ),
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::Runtime, A};
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    fn story(link: &str) -> Story {
        Story {
            featured: None,
            timestamp: 1797462593,
            title: "Зимнее обновление".into(),
            link: link.into(),
            date: "Вчера".into(),
            image: None,
        }
    }

    fn ticket(reader: &Reader) -> Arc<()> {
        let State::Loading(open) = &reader.state else {
            panic!("expected active reader")
        };
        open.clone()
    }

    #[gpui::test]
    fn feed_original_requires_explicit_click_and_visible_game(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            a.goto(P::Games);
            let i = a.index("arc");
            let uid = a.games[i].uid.clone();
            let url = "https://store.epicgames.com/ru/news/demo";
            a.rt.feed.insert(uid.clone(), story(url));
            a.act(A::FeedArticle(i), cx);
            assert!(a.page == P::Article && a.rt.article.app == 0);
            assert_eq!(a.article_game().unwrap().uid, uid);
            assert!(a.rt.opened.is_empty());
            a.act(A::ReadOriginal, cx);
            assert_eq!(a.rt.opened, [url]);
            a.rt.prefs.private.insert(uid);
            assert!(!a.article_available());
            a.act(A::ReadOriginal, cx);
            assert_eq!(a.rt.opened, [url]);
            a.go_back();
            assert!(a.page == P::Games);
        });
    }

    #[gpui::test]
    fn home_news_images_open_after_paging_and_back_restores_the_row(cx: &mut TestAppContext) {
        use gpui::{point, px, size, Modifiers};

        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.rt.prefs.hide_library_news = false;
            a.motion = false;
            #[cfg(feature = "previews")]
            {
                a.snapshot = None;
            }
            for (n, key) in ["arc", "cs2", "cyberpunk", "rust", "deadlock", "finals"]
                .into_iter()
                .enumerate()
            {
                let g = &a.games[a.index(key)];
                let mut post = story(&format!(
                    "https://store.steampowered.com/news/app/{}/view/123",
                    g.steam
                ));
                post.timestamp -= n as u64;
                if matches!(key, "deadlock" | "finals") {
                    post.image = Some(
                        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("assets")
                            .join(key)
                            .join("news2.jpg"),
                    );
                }
                a.rt.feed.insert(g.uid.clone(), post);
            }
            a
        });
        let pos = |x, y| point(px(x), px(y));
        ui.simulate_resize(size(px(1315.), px(781.)));
        ui.run_until_parked();
        // The playtime link scrolls to statistics above the news carousel.
        ui.simulate_click(pos(136., 92.), Modifiers::default());
        ui.run_until_parked();
        let scroll = app.read_with(ui, |a, _| a.scroll);
        assert!(scroll > 0.);
        ui.simulate_click(pos(1259., 280.), Modifiers::default());
        ui.run_until_parked();
        assert_eq!(app.read_with(ui, |a, _| a.studio.news_cursor), 4);
        for (x, key) in [(180., "deadlock"), (500., "finals")] {
            ui.simulate_click(pos(x, 382.), Modifiers::default());
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert!(a.page == P::Article, "click on {key}");
                assert_eq!(a.article_game().unwrap().key, key);
                assert!(a.rt.opened.is_empty());
            });
            ui.simulate_click(pos(218., 103.), Modifiers::default());
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert!(a.page == P::Home);
                assert_eq!(a.studio.news_cursor, 4);
                assert_eq!(a.scroll, scroll);
            });
        }
    }

    #[gpui::test]
    fn home_news_reserves_space_only_for_visible_stories_and_returns_to_the_row(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            a.goto(P::Home);
            a.motion = true;
            a.rt.prefs.hide_library_news = false;
            a.rt.feed.clear();
            let i = a.index("arc");
            let uid = a.games[i].uid.clone();
            let height = a.body(1240., 700., cx).1;
            a.rt.feed.insert(
                uid.clone(),
                story("https://store.epicgames.com/ru/news/demo"),
            );
            let expanded = a.body(1240., 700., cx).1;
            assert!(expanded > height + 155.);
            a.rt.prefs.hide_library_news = true;
            assert_eq!(a.body(1240., 700., cx).1, height);
            a.rt.prefs.hide_library_news = false;
            // Hiding the game also changes recommendation rows. Compare
            // the two news states with the same set of visible games.
            a.rt.prefs.private.insert(uid.clone());
            let private_height = a.body(1240., 700., cx).1;
            a.rt.prefs.hide_library_news = true;
            assert_eq!(a.body(1240., 700., cx).1, private_height);
            a.rt.prefs.hide_library_news = false;
            a.rt.prefs.private.remove(&uid);
            a.scroll = 680.;
            assert_eq!(a.body(1240., 700., cx).1, expanded);
            let source = [40., 275., 320., 155.];
            a.studio.origin = Some(source);
            a.act(A::FeedArticle(i), cx);
            assert!(a.page == P::Article);
            assert_eq!(a.studio.article_turn.unwrap().from, source);
            a.studio.progress = 1.;
            a.go_back();
            assert!(a.page == P::Home && a.studio.article_turn.unwrap().closing);
            assert_eq!(a.scroll, 680.);
        });
    }

    #[gpui::test]
    fn linked_feed_uses_the_mapped_app_and_reverses_at_the_presented_frame(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            a.motion = true;
            a.goto(P::Games);
            let i = a.index("arc");
            let uid = a.games[i].uid.clone();
            a.games[i].steam = 0;
            a.rt.matches
                .insert(uid.clone(), Some((730, "Example".into())));
            a.rt.feed.insert(
                uid,
                story("https://store.steampowered.com/news/app/730/view/123"),
            );
            a.scroll = 80.;
            let source = [314., 70., 240., 122.];
            a.studio.origin = Some(source);
            a.act(A::FeedArticle(i), cx);
            assert!(a.page == P::Article && a.rt.article.app == 730);
            assert_eq!(a.studio.article_turn.unwrap().from, source);
            a.studio.progress = 0.56;
            a.studio.flight_velocity = 1.5;
            a.go_back();
            let turn = a.studio.article_turn.unwrap();
            assert!(turn.closing && a.page == P::Games);
            assert_eq!(
                (turn.from, turn.start, turn.start_velocity, a.scroll),
                (source, 0.56, 1.5, 80.)
            );
            a.motion = false;
            a.act(A::FeedArticle(i), cx);
            assert!(a.page == P::Article && a.studio.article_turn.is_none());
        });
    }

    #[gpui::test]
    fn retry_discards_stale_results_and_preserves_history(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            let game = P::Game(a.index("cs2"));
            a.goto(game);
            a.scroll = 347.;
            a.read_article(
                730,
                story("https://store.steampowered.com/news/app/730/view/123"),
                cx,
            );
            let previous = ticket(&a.rt.article);
            assert!(a.rt.article.finish(&previous, Err("Ошибка загрузки")));
            a.act(A::RetryArticle, cx);
            let active = ticket(&a.rt.article);
            assert!(!a.rt.article.finish(&previous, Err("Запоздалый ответ")));
            assert!(a
                .rt
                .article
                .finish(&active, Ok(vec![Paragraph::Text("Текст".into())])));
            a.go_back();
            assert!(a.page == game && a.scroll == 347. && a.target == 347.);
            a.read_article(
                730,
                story("https://store.steampowered.com.evil.example/news/app/730/view/123"),
                cx,
            );
            a.open_original(cx);
            assert!(a.page == game && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn long_article_reflows_on_resize(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = Runtime::preview();
            a.rt.prefs.top_nav = false;
            a.motion = false;
            #[cfg(feature = "previews")]
            {
                a.snapshot = None;
            }
            a.goto(P::Games);
            a.read_article(
                730,
                story("https://store.steampowered.com/news/app/730/view/123"),
                cx,
            );
            let active = ticket(&a.rt.article);
            a.rt.article.finish(
                &active,
                Ok(vec![
                    Paragraph::Heading("Карты".into()),
                    Paragraph::Text("Описание изменений в игре. ".repeat(45)),
                    Paragraph::Bullet("Новый маршрут".into()),
                ]),
            );
            a
        });
        let mut widths = Vec::new();
        for width in [920., 1520.] {
            ui.simulate_resize(gpui::size(gpui::px(width), gpui::px(650.)));
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                let cache = a.rt.article.layout.borrow();
                assert_eq!(cache.1.len(), 3);
                assert!(a.limit.is_finite() && a.limit > 0.);
                widths.push(f32::from_bits(cache.0));
            });
        }
        assert!(widths[0] < widths[1]);
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Games));
    }
}
