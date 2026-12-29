//! A guide browser lives only as long as its overlay. No URLs or account tokens
//! cross into the reader. Both navigation and late responses check the active game.
use super::{clock, Launcher, Panel};
use crate::{
    article_data::Paragraph,
    guides::{self, Batch, Guide, Language, Sort},
};
use gpui::{point, px, Context, KeyDownEvent, ScrollHandle};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Open,
    Back,
    Language,
    Sort,
    Previous,
    Next,
    Read(u64),
    Retry,
    Top,
    Contents,
    Picture,
    Activate,
    Move(isize),
    Step(isize),
    Jump(u64, usize),
    TextSize(isize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Query {
    pub app: u32,
    pub page: usize,
    pub language: Language,
    pub sort: Sort,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            app: 0,
            page: 0,
            language: Language::Russian,
            sort: Sort::Popular,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Request {
    serial: u64,
    query: Query,
    article: Option<u64>,
}

enum Content {
    Index(Batch),
    Article(Vec<Paragraph>),
}

type Reply = Result<Content, &'static str>;

struct Motion {
    start: Instant,
    from: f32,
    to: f32,
}

impl Motion {
    fn sample(&self, now: Instant) -> (f32, bool) {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / 0.145).min(1.);
        (self.to + (self.from - self.to) * (1. - t).powi(3), t < 1.)
    }
}

impl Request {
    fn fetch(self) -> Reply {
        let q = self.query;
        match self.article {
            Some(id) => guides::read(q.app, id).map(Content::Article),
            None => guides::list(q.app, q.page, q.language, q.sort).map(Content::Index),
        }
    }
}

#[derive(Default)]
pub(super) struct Browser {
    pub open: bool,
    pub query: Query,
    pub page: Option<Batch>,
    pub article: Option<u64>,
    pub paragraphs: Vec<Paragraph>,
    pub error: Option<&'static str>,
    pub list_scroll: ScrollHandle,
    pub text_scroll: ScrollHandle,
    pub contents_scroll: ScrollHandle,
    pub image_scroll: ScrollHandle,
    pub contents: bool,
    pub image: Option<usize>,
    pub zoomed: bool,
    pub headings: Vec<usize>,
    pub pictures: Vec<usize>,
    pub cursor: usize,
    pub chapter: usize,
    pub font_step: isize,
    motion: Option<Motion>,
    serial: u64,
    pending: Option<Request>,
}

impl Browser {
    fn reset_article(&mut self) {
        self.paragraphs.clear();
        self.headings.clear();
        self.pictures.clear();
        self.chapter = 0;
        self.contents = false;
        self.image = None;
        self.zoomed = false;
        self.motion = None;
        self.text_scroll = ScrollHandle::new();
        self.contents_scroll = ScrollHandle::new();
        self.image_scroll = ScrollHandle::new();
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn selected(&self) -> Option<&Guide> {
        let id = self.article?;
        self.page.as_ref()?.rows.iter().find(|row| row.id == id)
    }

    pub(super) fn more(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|p| p.more && !p.rows.is_empty())
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.article = None;
        self.reset_article();
        self.pending = None;
        self.error = None;
    }

    fn navigate(&mut self, mut command: Command, app: u32) -> Option<Request> {
        if command == Command::Back {
            if self.image.take().is_some() {
                self.zoomed = false;
            } else if self.contents {
                self.contents = false;
                self.chapter = self.active_chapter();
            } else if self.article.take().is_some() {
                self.reset_article();
                self.pending = None;
                self.error = None;
            } else {
                self.close();
            }
            return None;
        }
        if app == 0 || self.busy() {
            return None;
        }
        if command == Command::Open {
            if self.query.app != app {
                *self = Self {
                    serial: self.serial,
                    ..Default::default()
                };
                self.query.app = app;
            }
            self.open = true;
            if self.page.is_some() {
                return None;
            }
        } else if !self.open || self.query.app != app {
            return None;
        }
        if command == Command::Activate && self.error.is_some() {
            command = Command::Retry;
        }
        if self.article.is_some() && !matches!(command, Command::Retry | Command::Open) {
            self.read_command(command);
            return None;
        }
        match command {
            Command::Open => {}
            Command::Retry if self.error.is_some() => {}
            Command::Move(step) => {
                let count = self.page.as_ref()?.rows.len();
                self.cursor = next_index(self.cursor, step, count)?;
                self.list_scroll.scroll_to_item(self.cursor);
                return None;
            }
            Command::Activate => {
                let id = self.page.as_ref()?.rows.get(self.cursor)?.id;
                return self.navigate(Command::Read(id), app);
            }
            Command::Step(step) if step != 0 => {
                return self.navigate(
                    if step < 0 {
                        Command::Previous
                    } else {
                        Command::Next
                    },
                    app,
                );
            }
            Command::Language => {
                self.query.language = match self.query.language {
                    Language::Russian => Language::All,
                    Language::All => Language::Russian,
                };
                self.query.page = 0;
            }
            Command::Sort => {
                self.query.sort = match self.query.sort {
                    Sort::Popular => Sort::Recent,
                    Sort::Recent => Sort::Popular,
                };
                self.query.page = 0;
            }
            Command::Previous => self.query.page = self.query.page.checked_sub(1)?,
            Command::Next if self.more() => self.query.page = self.query.page.checked_add(1)?,
            Command::Read(id) if id != 0 => {
                self.cursor = self.page.as_ref()?.rows.iter().position(|g| g.id == id)?;
                self.article = Some(id);
            }
            _ => return None,
        }
        if self.article.is_none() {
            self.page = None;
            self.cursor = 0;
            self.list_scroll = ScrollHandle::new();
        } else {
            self.reset_article();
        }
        self.error = None;
        self.serial = self.serial.wrapping_add(1);
        self.pending = Some(Request {
            serial: self.serial,
            query: self.query,
            article: self.article,
        });
        self.pending
    }

    fn receive(&mut self, request: Request, current: Option<u32>, reply: Reply) -> bool {
        if self.pending != Some(request) {
            return false;
        }
        self.pending = None;
        if current != Some(request.query.app) {
            self.close();
            self.page = None;
            return true;
        }
        match reply {
            Ok(Content::Index(page)) if self.article.is_none() => self.page = Some(page),
            Ok(Content::Article(body)) if self.article.is_some() && !body.is_empty() => {
                for (n, part) in body.iter().enumerate() {
                    match part {
                        Paragraph::Heading(_) => self.headings.push(n),
                        Paragraph::Illustration { .. } => self.pictures.push(n),
                        _ => {}
                    }
                }
                self.paragraphs = body
            }
            Ok(_) => self.error = Some("У этого руководства нет текста для чтения."),
            Err(message) => self.error = Some(message),
        }
        true
    }

    // Title, optional author, and rule are separate children of the scroll view.
    pub(super) fn first_child(&self) -> usize {
        2 + usize::from(self.selected().is_some_and(|g| !g.author.is_empty()))
    }

    pub(super) fn picture_visible(&self, n: usize) -> bool {
        let scroll = &self.text_scroll;
        let viewport = scroll.bounds();
        let item = scroll.bounds_for_item(self.first_child() + n);
        // A fresh view has no measured children. Start the leading images
        // immediately, but never queue a whole walkthrough before layout.
        let Some(item) = item.filter(|_| viewport.size.height > px(0.)) else {
            return self.pictures.iter().take(3).any(|&index| index == n);
        };
        let dy = scroll.offset().y;
        item.top() + dy < viewport.bottom() + px(42.)
            && item.bottom() + dy > viewport.top() - px(42.)
    }

    fn active_chapter(&self) -> usize {
        let first = self.first_child();
        let top = self.text_scroll.top_item();
        let before = self.headings.partition_point(|&n| first + n <= top);
        before.saturating_sub(1)
    }

    fn open_picture(&mut self, index: usize) {
        if index < self.pictures.len() {
            self.image = Some(index);
            self.zoomed = false;
            self.image_scroll = ScrollHandle::new();
            self.motion = None;
        }
    }

    fn go_to(&mut self, chapter: usize) {
        if let Some(&n) = self.headings.get(chapter) {
            self.chapter = chapter;
            self.contents = false;
            self.motion = None;
            self.text_scroll
                .scroll_to_top_of_item(self.first_child() + n);
        }
    }

    fn read_command(&mut self, command: Command) {
        if let Some(index) = self.image {
            match command {
                Command::Activate => {
                    self.zoomed = !self.zoomed;
                    self.image_scroll.set_offset(if self.zoomed {
                        let size = self.image_scroll.bounds().size;
                        point(-size.width * 0.5, -size.height * 0.5)
                    } else {
                        point(px(0.), px(0.))
                    });
                }
                Command::Step(step) if self.zoomed => {
                    let mut pos = self.image_scroll.offset();
                    pos.x = (pos.x - px(84. * step as f32))
                        .clamp(-self.image_scroll.max_offset().x, px(0.));
                    self.image_scroll.set_offset(pos);
                }
                Command::Move(step) if self.zoomed => {
                    scroll_text(&self.image_scroll, if step < 0 { "up" } else { "down" });
                }
                Command::Step(step) | Command::Move(step) => {
                    if let Some(n) = next_index(index, step, self.pictures.len()) {
                        self.open_picture(n);
                    }
                }
                _ => {}
            }
            return;
        }
        match command {
            Command::Contents if !self.headings.is_empty() => {
                self.contents = !self.contents;
                self.motion = None;
                self.chapter = self.active_chapter();
                if self.contents {
                    self.contents_scroll.scroll_to_item(self.chapter);
                }
            }
            Command::Jump(id, n) if self.article == Some(id) => {
                if self.contents {
                    if let Ok(chapter) = self.headings.binary_search(&n) {
                        self.go_to(chapter);
                    }
                } else if let Ok(picture) = self.pictures.binary_search(&n) {
                    self.open_picture(picture);
                }
            }
            Command::Activate if self.contents => self.go_to(self.chapter),
            Command::Move(step) | Command::Step(step) if self.contents => {
                if let Some(n) = next_index(self.chapter, step, self.headings.len()) {
                    self.chapter = n;
                    self.contents_scroll.scroll_to_item(n);
                }
            }
            _ if self.contents => {}
            Command::Picture | Command::Activate => {
                let first = self.first_child();
                let top = self.text_scroll.top_item();
                let bottom = self.text_scroll.bottom_item();
                if let Some(index) = self
                    .pictures
                    .iter()
                    .position(|&n| (top..=bottom).contains(&(first + n)))
                {
                    self.open_picture(index);
                } else if !self.pictures.is_empty() {
                    self.open_picture(0);
                } else if command == Command::Activate && !self.headings.is_empty() {
                    self.read_command(Command::Contents);
                }
            }
            Command::Top => {
                self.motion = None;
                self.chapter = 0;
                self.text_scroll.set_offset(point(px(0.), px(0.)));
            }
            Command::Step(step) => {
                if let Some(n) = next_index(self.chapter, step, self.headings.len()) {
                    self.go_to(n);
                }
            }
            Command::Move(step) => {
                self.shift(-64. * step as f32, f32::from(self.text_scroll.offset().y))
            }
            Command::TextSize(step) => {
                self.motion = None;
                self.font_step = self.font_step.saturating_add(step).clamp(-1, 2);
                self.text_scroll
                    .scroll_to_top_of_item(self.text_scroll.top_item());
            }
            _ => {}
        }
    }

    pub(super) fn shift(&mut self, delta: f32, from: f32) {
        // A wheel may deliver several deltas between paints. Continue from
        // the interpolated position, accumulating only in the same direction.
        let start = Instant::now();
        let (from, base) = self.motion.as_ref().map_or((from, from), |m| {
            let current = m.sample(start).0;
            let base = if (m.to - current) * delta > 0. {
                m.to
            } else {
                current
            };
            (current, base)
        });
        let max = f32::from(self.text_scroll.max_offset().y).max(0.);
        self.motion = Some(Motion {
            start,
            from,
            to: (base + delta).clamp(-max, 0.),
        });
    }

    pub(super) fn animate(&mut self, smooth: bool) -> bool {
        let Some(motion) = &self.motion else {
            return false;
        };
        let (y, more) = if smooth {
            motion.sample(Instant::now())
        } else {
            (motion.to, false)
        };
        self.text_scroll.set_offset(point(px(0.), px(y)));
        self.chapter = self.active_chapter();
        if !more {
            self.motion = None;
        }
        more
    }

    fn scroll(&mut self, key: &str) {
        if self.article.is_none() || self.contents {
            let (handle, cursor, count) = if self.contents {
                (
                    &self.contents_scroll,
                    &mut self.chapter,
                    self.headings.len(),
                )
            } else {
                (
                    &self.list_scroll,
                    &mut self.cursor,
                    self.page.as_ref().map_or(0, |p| p.rows.len()),
                )
            };
            if count == 0 {
                return;
            }
            let visible = handle
                .bottom_item()
                .saturating_sub(handle.top_item())
                .max(1);
            *cursor = match key {
                "pageup" => cursor.saturating_sub(visible),
                "home" => 0,
                "end" => count - 1,
                _ => cursor.saturating_add(visible).min(count - 1),
            };
            handle.scroll_to_item(*cursor);
        } else if self.image.is_some() {
            scroll_text(&self.image_scroll, key);
        } else {
            let handle = &self.text_scroll;
            let from = f32::from(handle.offset().y);
            let page = (f32::from(handle.bounds().size.height) - 46.).max(40.);
            let max = f32::from(handle.max_offset().y);
            self.shift(
                match key {
                    "pageup" => page,
                    "home" => max,
                    "end" => -max,
                    _ => -page,
                },
                from,
            );
        }
    }
}

fn next_index(index: usize, delta: isize, count: usize) -> Option<usize> {
    let next = index.checked_add_signed(delta)?;
    (next < count).then_some(next)
}

pub(super) fn scroll_text(handle: &ScrollHandle, key: &str) {
    let top = f32::from(handle.offset().y);
    let max = f32::from(handle.max_offset().y).max(0.);
    let page = (f32::from(handle.bounds().size.height) - 25.).max(40.);
    let y = match key {
        "up" => top + 44.,
        "down" => top - 44.,
        "pageup" => top + page,
        "pagedown" | "space" => top - page,
        "home" => 0.,
        "end" => -max,
        _ => return,
    };
    handle.set_offset(point(handle.offset().x, px(y.clamp(-max, 0.))));
}

impl Panel {
    pub(super) fn guide_app(&self, app: &Launcher) -> Option<u32> {
        let index = self.session.game(app)?;
        if app.hidden(&app.games[index])
            || (!app.demo
                && (!self.game.visible() || !clock::attached(app, &self.session, self.game)))
        {
            return None;
        }
        let id = app.stores(index).0;
        (id != 0 && !app.rt.hidden_steam.contains(&id)).then_some(id)
    }

    pub(super) fn navigate_guide(&mut self, command: Command, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        let Some(id) = self.guide_app(app) else {
            self.reading.close();
            cx.notify();
            return;
        };
        let demo = app.demo;
        let request = self.reading.navigate(command, id);
        cx.notify();
        let Some(request) = request else { return };
        if demo {
            #[cfg(any(test, feature = "previews"))]
            self.reading
                .receive(request, Some(id), Ok(fixture(request)));
            #[cfg(not(any(test, feature = "previews")))]
            self.reading.receive(
                request,
                Some(id),
                Err("Руководства доступны для игр из библиотеки Steam."),
            );
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async move { request.fetch() });
        cx.spawn(async move |panel, cx| {
            let reply = task.await;
            let _ = panel.update(cx, |panel, cx| {
                let current = panel.guide_app(panel.owner.read(cx));
                if panel.reading.receive(request, current, reply) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn guide_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let command = match key {
            "escape" | "backspace" => Command::Back,
            "left" if event.keystroke.modifiers.alt => Command::Back,
            "left" => Command::Step(-1),
            "right" => Command::Step(1),
            "up" => Command::Move(-1),
            "down" => Command::Move(1),
            "enter" => Command::Activate,
            "c" => Command::Contents,
            "i" => Command::Picture,
            "=" | "+" => Command::TextSize(1),
            "-" => Command::TextSize(-1),
            "pageup" | "pagedown" | "home" | "end" | "space" => {
                self.reading.scroll(key);
                cx.notify();
                return;
            }
            _ => return,
        };
        if !event.is_held
            || matches!(command, Command::Move(_))
            || (self.reading.zoomed && matches!(command, Command::Step(_)))
        {
            self.navigate_guide(command, cx);
        }
    }
}

#[cfg(any(test, feature = "previews"))]
fn fixture(request: Request) -> Content {
    if request.article.is_some() {
        return Content::Article(vec![
            Paragraph::Heading("Перед выходом".into()),
            Paragraph::Text("Отметьте точку эвакуации на карте ещё до вылазки. Договоритесь с отрядом, где встретитесь, если придётся разделиться.".into()),
            Paragraph::Illustration { url: "arc/hero.jpg".into(), thumb: false },
            Paragraph::Heading("Что взять с собой".into()),
            Paragraph::Bullet("Оставьте в рюкзаке место для находок.".into()),
            Paragraph::Bullet("Разделите припасы между игроками.".into()),
            Paragraph::Heading("Обратный путь".into()),
            Paragraph::Illustration { url: "arc/news1.jpg".into(), thumb: true },
            Paragraph::Text("Проверьте время до закрытия ближайшего выхода. Если он занят, переходите к запасному маршруту.".into()),
        ]);
    }
    let rows = [
        (
            "Первые вылазки с отрядом",
            "Север",
            "Снаряжение, ориентиры на карте и запасной путь к точке эвакуации.",
        ),
        (
            "Где искать редкие материалы",
            "Mira",
            "Маршруты по промышленному району для небольшой команды.",
        ),
        (
            "Как разобрать рюкзак",
            "Кай",
            "Какие предметы стоит оставить для улучшения мастерской.",
        ),
        (
            "Ориентиры на поверхности",
            "Лис",
            "Короткие пути и заметные издалека здания.",
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, author, summary))| Guide {
        id: index as u64 + 1,
        title: title.into(),
        author: author.into(),
        image: None,
        summary: summary.into(),
    })
    .collect();
    Content::Index(Batch { rows, more: false })
}

#[cfg(feature = "previews")]
pub(super) fn preview(app: &Launcher) -> Browser {
    let mut state = Browser::default();
    if app.demo
        && matches!(
            app.snapshot.as_deref(),
            Some("overlay-guides" | "overlay-guide")
        )
    {
        let id = app.stores(0).0;
        if let Some(request) = state.navigate(Command::Open, id) {
            state.receive(request, Some(id), Ok(fixture(request)));
        }
        if app.snapshot.as_deref() == Some("overlay-guide") {
            if let Some(request) = state.navigate(Command::Read(1), id) {
                state.receive(request, Some(id), Ok(fixture(request)));
                match std::env::var("DASH_PREVIEW_OVERLAY_GUIDE").as_deref() {
                    Ok("contents") => state.read_command(Command::Contents),
                    Ok(mode @ ("image" | "zoom")) => {
                        state.read_command(Command::Picture);
                        if mode == "zoom" {
                            state.read_command(Command::Activate);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    const APP: u32 = 765;

    fn index() -> Browser {
        let mut b = Browser::default();
        let start = b.navigate(Command::Open, APP).unwrap();
        assert!(b.receive(start, Some(APP), Ok(fixture(start))));
        b
    }

    #[test]
    fn guide_queries_are_zero_based_bounded_and_filter_aware() {
        let mut b = index();
        assert_eq!(b.query.page, 0);
        assert!(b.navigate(Command::Previous, APP).is_none());
        assert!(b.navigate(Command::Next, APP).is_none());
        b.page.as_mut().unwrap().more = true;
        let next = b.navigate(Command::Next, APP).unwrap();
        assert_eq!(next.query.page, 1);
        assert!(b.navigate(Command::Sort, APP).is_none());
        assert!(b.receive(next, Some(APP), Ok(fixture(next))));
        let lang = b.navigate(Command::Language, APP).unwrap();
        assert!(lang.query.language == Language::All && lang.query.page == 0);
        b.receive(lang, Some(APP), Ok(fixture(lang)));
        let recent = b.navigate(Command::Sort, APP).unwrap();
        assert!(recent.query.sort == Sort::Recent && recent.query.language == Language::All);
    }

    #[test]
    fn only_a_current_selected_guide_can_replace_content() {
        let mut b = index();
        assert!(b.navigate(Command::Read(0), APP).is_none());
        assert!(b.navigate(Command::Read(999), APP).is_none());
        assert!(b.navigate(Command::Read(1), APP + 1).is_none());
        let late = b.navigate(Command::Read(1), APP).unwrap();
        b.navigate(Command::Back, APP);
        let fresh = b.navigate(Command::Read(1), APP).unwrap();
        assert!(!b.receive(late, Some(APP), Ok(fixture(late))));
        assert!(b.busy() && b.paragraphs.is_empty());
        b.receive(fresh, Some(APP), Err("Недоступно"));
        let retry = b.navigate(Command::Retry, APP).unwrap();
        assert_eq!(retry.article, Some(1));
        b.receive(retry, None, Ok(fixture(retry)));
        assert!(!b.open && b.page.is_none() && b.paragraphs.is_empty());
    }

    #[test]
    fn back_preserves_list_offset_but_new_queries_reset_it() {
        let mut b = index();
        b.list_scroll.set_offset(point(px(0.), px(-124.)));
        let read = b.navigate(Command::Read(2), APP).unwrap();
        b.receive(read, Some(APP), Ok(fixture(read)));
        assert!(!b.paragraphs.is_empty());
        b.navigate(Command::Back, APP);
        assert!(b.open && b.article.is_none());
        assert_eq!(b.list_scroll.offset().y, px(-124.));
        b.navigate(Command::Language, APP);
        assert_eq!(b.list_scroll.offset().y, px(0.));
        b.navigate(Command::Back, APP);
        assert!(!b.open && !b.busy());
    }

    #[test]
    fn first_frame_shows_inline_pictures_without_loading_the_whole_guide() {
        let mut b = index();
        let request = b.navigate(Command::Read(1), APP).unwrap();
        let mut parts = vec![Paragraph::Heading("Старт".into())];
        parts.extend((0..40).map(|_| Paragraph::Illustration {
            url: "arc/hero.jpg".into(),
            thumb: false,
        }));
        b.receive(request, Some(APP), Ok(Content::Article(parts)));
        assert_eq!(b.text_scroll.children_count(), 0);
        assert!(!b.picture_visible(0));
        assert!(b.picture_visible(1));
        assert_eq!(
            b.pictures.iter().filter(|&&n| b.picture_visible(n)).count(),
            3
        );
    }

    #[test]
    fn contents_and_images_bind_to_the_selected_guide_and_preserve_reading_position() {
        let mut b = index();
        b.navigate(Command::Move(1), APP);
        let req = b.navigate(Command::Activate, APP).unwrap();
        assert_eq!(req.article, Some(2));
        assert!(b.receive(req, Some(APP), Ok(fixture(req))));
        assert_eq!(b.first_child(), 3);
        assert_eq!(b.headings, [0, 3, 6]);
        assert_eq!(b.pictures, [2, 7]);
        b.text_scroll.set_offset(point(px(0.), px(-121.)));
        for invalid in [
            Command::Jump(1, 2),
            Command::Jump(2, 3),
            Command::Jump(2, usize::MAX),
        ] {
            b.navigate(invalid, APP);
            assert_eq!(b.image, None);
        }
        b.navigate(Command::Jump(2, 2), APP + 1);
        assert_eq!(b.image, None);
        b.navigate(Command::Jump(2, 2), APP);
        assert_eq!(b.image, Some(0));
        b.navigate(Command::Step(-1), APP);
        assert_eq!(b.image, Some(0));
        b.navigate(Command::Step(1), APP);
        assert_eq!(b.image, Some(1));
        b.navigate(Command::Activate, APP);
        assert!(b.zoomed);
        b.navigate(Command::Step(-1), APP);
        assert_eq!(b.image, Some(1));
        b.navigate(Command::Back, APP);
        assert!(!b.zoomed && b.image.is_none() && b.article == Some(2));
        assert_eq!(b.text_scroll.offset().y, px(-121.));
        b.navigate(Command::Contents, APP);
        b.navigate(Command::Jump(2, 7), APP);
        assert!(b.contents && b.image.is_none());
        b.navigate(Command::Move(1), APP);
        b.navigate(Command::Activate, APP);
        assert!(!b.contents && b.chapter == 1);
        b.navigate(Command::Step(1), APP);
        assert_eq!(b.chapter, 2);
        b.navigate(Command::TextSize(8), APP);
        assert_eq!(b.font_step, 2);
        b.navigate(Command::TextSize(-8), APP);
        assert_eq!(b.font_step, -1);
        b.navigate(Command::Back, APP);
        assert!(b.article.is_none() && b.pictures.is_empty() && b.headings.is_empty());
        assert_eq!(b.cursor, 1);
    }

    #[test]
    fn smooth_scroll_is_bounded_and_finishes_at_the_requested_offset() {
        let start = Instant::now();
        let motion = Motion {
            start,
            from: -30.,
            to: -120.,
        };
        assert_eq!(motion.sample(start), (-30., true));
        let (middle, animating) = motion.sample(start + std::time::Duration::from_millis(70));
        assert!(animating && (-120. ..-30.).contains(&middle));
        assert_eq!(
            motion.sample(start + std::time::Duration::from_secs(1)),
            (-120., false)
        );
        let mut b = index();
        b.shift(-555., 0.);
        assert!(!b.animate(false));
        assert_eq!(b.text_scroll.offset().y, px(0.));
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn escape_returns_to_list_then_the_previous_overlay_tab(cx: &mut gpui::TestAppContext) {
        use crate::{
            library,
            overlay::{Intent, Session, Surface, Tab},
            Store,
        };
        use gpui::prelude::*;
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.region = library::Region::preview_market();
            Session {
                uid: app.games[0].uid.clone(),
                profile: app.rt.profile_key,
                store: Store::Steam,
            }
        });
        let panel =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        panel
            .update(cx, |panel, w, cx| {
                panel.activate(&Intent::Tab(Tab::Notes), w, cx);
                panel.activate(&Intent::Guide(Command::Open), w, cx);
                panel.activate(&Intent::Guide(Command::Read(1)), w, cx);
                assert!(panel.reading.selected().is_some() && !panel.reading.paragraphs.is_empty());
            })
            .unwrap();
        cx.simulate_keystrokes(panel.into(), "i enter");
        panel
            .update(cx, |panel, _, _| {
                assert_eq!(panel.reading.image, Some(0));
                assert!(panel.reading.zoomed);
            })
            .unwrap();
        cx.simulate_keystrokes(panel.into(), "escape c down enter");
        panel
            .update(cx, |panel, _, _| {
                assert!(panel.reading.image.is_none() && !panel.reading.contents);
                assert_eq!(panel.reading.chapter, 1);
            })
            .unwrap();
        cx.simulate_keystrokes(panel.into(), "pagedown escape");
        panel
            .update(cx, |panel, _, _| {
                assert!(panel.reading.open && panel.reading.selected().is_none())
            })
            .unwrap();
        cx.simulate_keystrokes(panel.into(), "escape");
        panel
            .update(cx, |panel, _, _| {
                assert!(!panel.reading.open && panel.tab == Tab::Notes)
            })
            .unwrap();
        owner.update(cx, |app, _| {
            assert!(app.rt.opened.is_empty());
            app.rt.profile_key += 1;
        });
        panel
            .update(cx, |panel, _, cx| {
                assert!(panel.guide_app(panel.owner.read(cx)).is_none())
            })
            .unwrap();
    }
}
