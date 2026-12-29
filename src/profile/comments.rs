//! The public preview is a fallback. Only a response for the active Steam
//! session can enable composing, and only an explicit confirmation can post.
use super::{community::Visibility, Cx, Launcher, D, P};
use crate::{accounts, messenger::Editor};
use dash_cm::{
    discovery::Discovery,
    profile_comments::{valid_text, Page, MAX_BYTES, PAGE_SIZE},
};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};

mod public;

const CACHED_PAGES: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    Initial,
    Navigate,
    Refresh,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Previous,
    Next,
    Jump(u32),
    Refresh,
    Write,
    Review,
    Edit,
    Cancel,
    Publish,
    Author(u64),
    Expand(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Fetch,
    Ready,
    Writing,
    Review,
    Posting,
}

fn next_token() -> u64 {
    static SERIAL: AtomicU64 = AtomicU64::new(1);
    SERIAL.fetch_add(1, Ordering::Relaxed)
}

pub(crate) struct Thread {
    owner: u64,
    subject: u64,
    generation: u64,
    session: Option<Discovery>,
    pub token: u64,
    pub phase: Phase,
    pub page: Option<Page>,
    cached: VecDeque<Page>,
    preview_total: Option<u32>,
    pub expanded: Option<u64>,
    pub draft: Editor,
    pub notice: Option<&'static str>,
    posted: bool,
    public_only: bool,
    task: Option<tokio::task::AbortHandle>,
}

impl Drop for Thread {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Thread {
    fn new(owner: u64, subject: u64, generation: u64, session: Option<Discovery>) -> Self {
        Self {
            owner,
            subject,
            generation,
            session,
            token: next_token(),
            phase: Phase::Ready,
            page: None,
            cached: VecDeque::new(),
            preview_total: None,
            expanded: None,
            draft: Editor::default(),
            notice: None,
            posted: false,
            public_only: false,
            task: None,
        }
    }

    pub(crate) fn composing(&self) -> bool {
        matches!(self.phase, Phase::Writing | Phase::Review | Phase::Posting)
    }

    pub(crate) fn subject(&self) -> u64 {
        self.subject
    }

    pub(crate) fn can_post(&self) -> bool {
        !self.public_only && self.page.as_ref().is_some_and(|p| p.can_post)
    }

    // Display one-based numbers, but send only checked, aligned Steam offsets.
    pub(crate) fn pages(&self) -> Option<(u32, u32)> {
        let (start, total) = match &self.page {
            Some(p) => (p.start, p.total),
            None => (0, self.preview_total?),
        };
        (start < total && total <= i32::MAX as u32 && start % PAGE_SIZE == 0)
            .then(|| (start / PAGE_SIZE + 1, total.div_ceil(PAGE_SIZE)))
    }

    fn destination(&self, number: u32) -> Option<u32> {
        let (current, last) = self.pages()?;
        if number == current || !(1..=last).contains(&number) {
            return None;
        }
        (number - 1)
            .checked_mul(PAGE_SIZE)
            .filter(|&start| start <= i32::MAX as u32 - PAGE_SIZE)
    }

    pub(crate) fn step(&self, forward: bool) -> Option<u32> {
        let (current, _) = self.pages()?;
        self.destination(if forward { current + 1 } else { current - 1 })
    }

    fn restore(&mut self, start: u32) -> bool {
        let Some(index) = self.cached.iter().position(|p| p.start == start) else {
            return false;
        };
        let mut page = self.cached.remove(index).unwrap();
        // A cached page supplies content only. Never resurrect an old grant.
        page.can_post = self.can_post();
        self.finish_read(Some((page, self.public_only)), Read::Navigate, false);
        true
    }

    fn set_phase(&mut self, phase: Phase) {
        self.token = next_token();
        self.phase = phase;
        self.notice = None;
    }

    fn finish_read(&mut self, result: Option<(Page, bool)>, mode: Read, preview_available: bool) {
        self.task = None;
        self.set_phase(Phase::Ready);
        if mode != Read::Navigate {
            self.cached.clear();
        }
        if let Some((page, public)) = result {
            if let Some(mut old) = self.page.take().filter(|_| mode == Read::Navigate) {
                if self.public_only == public
                    && old.thread == page.thread
                    && old.total == page.total
                {
                    old.can_post = false;
                    self.cached.push_front(old);
                    self.cached.truncate(CACHED_PAGES);
                } else {
                    self.cached.clear();
                }
            }
            self.public_only = public;
            self.expanded = None;
            self.page = Some(page);
            if self.posted {
                self.notice = Some("Комментарий опубликован");
            }
        } else {
            if let Some(page) = &mut self.page {
                page.can_post = false;
            }
            self.notice = if self.posted {
                Some("Опубликовано. Обновите список комментариев.")
            } else if mode == Read::Initial && preview_available {
                // The profile HTML already supplied a usable public preview.
                None
            } else if self.page.is_some() || preview_available {
                Some(if mode == Read::Navigate {
                    "Страница не изменилась. Повторите переход."
                } else {
                    "Показан прежний список. Попробуйте обновить его позже."
                })
            } else {
                Some("Не удалось загрузить комментарии. Повторите запрос.")
            };
        }
        self.posted = false;
    }

    fn publication_uncertain(&mut self) {
        self.cached.clear();
        self.set_phase(Phase::Ready);
        if let Some(page) = &mut self.page {
            page.can_post = false;
        }
        self.notice = Some("Нет подтверждения. Обновите список перед повтором.");
    }

    fn edit(&mut self, action: Action) {
        use Action::*;
        match (self.phase, action) {
            (Phase::Ready, Write) if self.can_post() => self.set_phase(Phase::Writing),
            (Phase::Writing, Review) if valid_text(self.draft.text.trim()) && self.can_post() => {
                self.set_phase(Phase::Review);
            }
            (Phase::Review, Edit) => self.set_phase(Phase::Writing),
            (Phase::Writing | Phase::Review, Cancel) => {
                self.draft = Editor::default();
                self.set_phase(Phase::Ready);
            }
            (Phase::Ready, Expand(id))
                if self
                    .page
                    .as_ref()
                    .is_some_and(|p| p.comments.iter().any(|c| c.id == id)) =>
            {
                self.expanded = (self.expanded != Some(id)).then_some(id);
            }
            _ => {}
        }
    }

    #[cfg(any(test, feature = "previews"))]
    pub(super) fn preview(id: u64, generation: u64) -> Self {
        let mut state = Self::new(id, id, generation, None);
        state.page = Some(Self::preview_page(0, 14));
        state
    }

    #[cfg(any(test, feature = "previews"))]
    fn preview_page(start: u32, total: u32) -> Page {
        let mut page = Page {
            start,
            total,
            can_post: true,
            ..Default::default()
        };
        let rows = [
            ("Илья", "Спасибо за игру! В выходные продолжим?"),
            ("Atlas", "Отличный кадр в витрине. Где нашёл эту локацию?"),
            ("Мира", "Поздравляю с последним достижением!"),
            ("Олег", "Сыграем вдвоём вечером?"),
            ("Nightfall", "До встречи в Зелёной тропе!"),
            ("Иван", "Спасибо за помощь с испытанием."),
        ];
        for i in start..start.saturating_add(PAGE_SIZE).min(total) {
            let (name, text) = rows[(i + start / PAGE_SIZE) as usize % rows.len()];
            page.comments.push(dash_cm::profile_comments::Comment {
                id: i as u64 + 1,
                author: 0x0110_0001_0000_0010 + i as u64,
                timestamp: crate::library::now().saturating_sub(3600 * (i as u64 + 1)) as u32,
                name: name.into(),
                text: text.into(),
                ..Default::default()
            });
        }
        page
    }
}

impl Launcher {
    #[cfg(feature = "previews")]
    pub(crate) fn preview_comments(&mut self) {
        if let Some(owner) = self.rt.steam.id {
            let mut thread = Thread::preview(owner, self.rt.steam.generation);
            match std::env::var("DASH_PREVIEW_COMMENT").as_deref() {
                Ok("review") => {
                    thread.edit(Action::Write);
                    thread.draft.replace("Спасибо за компанию! В следующий раз попробуем пройти последнее испытание вместе.", MAX_BYTES);
                    thread.edit(Action::Review);
                }
                Ok("middle") => thread.page = Some(Thread::preview_page(84, 212)),
                Ok("last") => thread.page = Some(Thread::preview_page(12, 14)),
                _ => {}
            }
            self.rt.decorations.comments = Some(thread);
        }
    }

    fn comment_subject(&self) -> Option<(u64, u64)> {
        if !self.on_steam_profile() {
            return None;
        }
        let owner = self.rt.steam.id.filter(|id| dash_cm::is_person(*id))?;
        let subject = if self.page == P::SteamProfile {
            owner
        } else {
            self.current_visit()?.friend
        };
        let details = self.rt.decorations.get(subject)?;
        (self.profile_id() == Some(subject) && details.public.visibility == Visibility::Public)
            .then_some((owner, subject))
    }

    pub(crate) fn profile_comments(&self) -> Option<&Thread> {
        let t = self.rt.decorations.comments.as_ref()?;
        if self.comment_subject()? != (t.owner, t.subject)
            || self.rt.steam.generation != t.generation
        {
            return None;
        }
        let current = self.rt.user == t.owner
            && self.rt.profile_key == self.rt.selected_profile_key()
            && !self.rt.loading;
        match (&t.session, &self.rt.steam.discovery) {
            (Some(a), Some(b)) if current && a.same_session(b) => Some(t),
            (None, None) if current || (cfg!(any(test, feature = "previews")) && self.demo) => {
                Some(t)
            }
            _ => None,
        }
    }

    pub(super) fn reconcile_comments(&mut self, cx: &mut Cx) {
        if self.profile_comments().is_some() {
            return;
        }
        self.rt.decorations.comments = None;
        if self.demo || cfg!(any(test, feature = "previews")) || self.rt.loading {
            return;
        }
        let Some((owner, subject)) = self.comment_subject() else {
            return;
        };
        if self.rt.user != owner || self.rt.selected_profile_key() != self.rt.profile_key {
            return;
        }
        let mut thread = Thread::new(
            owner,
            subject,
            self.rt.steam.generation,
            self.rt.steam.discovery.clone(),
        );
        thread.preview_total = self
            .rt
            .decorations
            .get(subject)
            .filter(|details| !details.public.comments.is_empty())
            .and_then(|details| details.public.total_comments);
        self.rt.decorations.comments = Some(thread);
        self.load_comments(0, Read::Initial, cx);
    }

    fn load_comments(&mut self, start: u32, mode: Read, cx: &mut Cx) {
        let Some(t) = self.rt.decorations.comments.as_mut() else {
            return;
        };
        if mode == Read::Navigate && t.restore(start) {
            return;
        }
        if self.demo || cfg!(any(test, feature = "previews")) {
            #[cfg(any(test, feature = "previews"))]
            if self.demo && t.session.is_none() {
                if let Some(page) = &t.page {
                    let mut next = Thread::preview_page(start, page.total);
                    next.can_post = t.can_post();
                    t.finish_read(Some((next, t.public_only)), mode, false);
                }
            }
            return;
        }
        let Some(service) = accounts::service() else {
            return;
        };
        // Continue a public thread with its own offsets. An explicit refresh
        // retries the authenticated route, which alone may allow composing.
        let session = t
            .session
            .clone()
            .filter(|_| mode != Read::Navigate || !t.public_only);
        t.set_phase(Phase::Fetch);
        let (token, owner, subject) = (t.token, t.owner, t.subject);
        let job = service.spawn(async move {
            if let Some(session) = session {
                if let Ok(page) = session.profile_comments(owner, subject, start).await {
                    // The thread may have shrunk during navigation. Keep the
                    // current rows until an explicit refresh can rebase them.
                    if start != page.start || (start > 0 && start >= page.total) {
                        return None;
                    }
                    return Some((page, false));
                }
            }
            tokio::task::spawn_blocking(move || public::load(subject, start))
                .await
                .ok()
                .flatten()
                .map(|page| (page, true))
        });
        t.task = Some(job.abort_handle());
        cx.spawn(async move |weak, cx| {
            let result = job.await.ok().flatten();
            let _ = weak.update(cx, |app, cx| {
                if app.profile_comments().is_some_and(|t| t.token == token) {
                    let preview = app.rt.decorations.get(subject).is_some_and(|p| {
                        !p.public.comments.is_empty() || p.public.total_comments == Some(0)
                    });
                    if let Some(t) = &mut app.rt.decorations.comments {
                        t.finish_read(result, mode, preview);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn comment_action(&mut self, token: u64, action: Action, cx: &mut Cx) {
        use Action::*;
        if self.popup != D::None || self.profile_comments().is_none_or(|t| t.token != token) {
            return;
        }
        let Some(t) = self.rt.decorations.comments.as_mut() else {
            return;
        };
        match action {
            Author(id)
                if t.phase == Phase::Ready
                    && id != t.subject
                    && dash_cm::is_person(id)
                    && t.page
                        .as_ref()
                        .is_some_and(|p| p.comments.iter().any(|c| c.author == id)) =>
            {
                if id == t.owner {
                    self.goto(P::SteamProfile);
                } else {
                    self.show_steam_profile(id);
                }
            }
            Refresh if t.phase == Phase::Ready => self.load_comments(0, Read::Refresh, cx),
            Previous | Next | Jump(_) if t.phase == Phase::Ready => {
                let start = match action {
                    Jump(number) => t.destination(number),
                    _ => t.step(action == Next),
                };
                if let Some(start) = start {
                    self.load_comments(start, Read::Navigate, cx);
                }
            }
            Publish
                if t.phase == Phase::Review && t.can_post() && valid_text(t.draft.text.trim()) =>
            {
                let (Some(session), Some(service)) = (t.session.clone(), accounts::service())
                else {
                    return;
                };
                t.set_phase(Phase::Posting);
                let (token, owner, subject) = (t.token, t.owner, t.subject);
                let text = t.draft.text.trim().to_owned();
                let job = service.spawn(async move {
                    session.post_profile_comment(owner, subject, &text).await
                });
                t.task = Some(job.abort_handle());
                cx.spawn(async move |weak, cx| {
                    let result = job.await;
                    let _ = weak.update(cx, |app, cx| {
                        if app.profile_comments().is_none_or(|t| t.token != token) {
                            return;
                        }
                        let Some(t) = &mut app.rt.decorations.comments else {
                            return;
                        };
                        if matches!(result, Ok(Ok(_))) {
                            t.draft = Editor::default();
                            t.posted = true;
                            app.load_comments(0, Read::Refresh, cx);
                        } else {
                            // A lost response might mean the post succeeded. Never retry a write.
                            t.publication_uncertain();
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => t.edit(action),
        }
        cx.notify();
    }

    pub(crate) fn comment_cursor(&mut self, token: u64, e: &gpui::MouseDownEvent) {
        if self.popup == D::None
            && self
                .profile_comments()
                .is_some_and(|t| t.token == token && t.phase == Phase::Writing)
        {
            if let Some(t) = &mut self.rt.decorations.comments {
                t.draft.place(e.position.x, e.modifiers.shift);
            }
        }
    }

    pub(super) fn comment_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        if self.popup != D::None {
            return false;
        }
        let Some(t) = self.profile_comments().filter(|t| t.composing()) else {
            return false;
        };
        let token = t.token;
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.comment_action(
                token,
                if t.phase == Phase::Review {
                    Action::Edit
                } else {
                    Action::Cancel
                },
                cx,
            ),
            "enter" => self.comment_action(token, Action::Review, cx),
            _ if t.phase == Phase::Writing => {
                if let Some(t) = &mut self.rt.decorations.comments {
                    t.notice = (!t.draft.edit(key, MAX_BYTES, cx))
                        .then_some("Слишком длинный комментарий");
                    cx.notify();
                }
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    const ME: u64 = 0x0110_0001_0000_0001;

    #[test]
    fn comment_windows_follow_server_total_and_refuse_overflow() {
        let mut t = Thread::preview(ME, 1);
        assert_eq!(t.pages(), Some((1, 3)));
        assert_eq!(t.destination(3), Some(12));
        for invalid in [0, 1, 4, u32::MAX] {
            assert_eq!(t.destination(invalid), None);
        }
        assert!(t.step(false).is_none());
        assert_eq!(t.step(true), Some(6));
        t.page.as_mut().unwrap().start = 12;
        assert_eq!(t.step(false), Some(6));
        assert_eq!(t.step(true), None);
        t.page.as_mut().unwrap().start = u32::MAX;
        assert_eq!(t.step(true), None);
        t.finish_read(None, Read::Navigate, false);
        assert!(t.notice.is_some() && t.page.is_some());
        let mut html = Thread::new(ME, ME, 1, None);
        assert_eq!(html.pages(), None);
        html.preview_total = Some(PAGE_SIZE * 3);
        assert_eq!(html.step(true), Some(PAGE_SIZE));
        assert_eq!(html.destination(4), None);
        assert!(!html.can_post());
    }

    #[test]
    fn cached_pages_follow_the_latest_grant_route_and_total() {
        let mut t = Thread::preview(ME, 1);
        let mut second = Thread::preview_page(6, 14);
        second.can_post = false;
        t.finish_read(Some((second, false)), Read::Navigate, false);
        let token = t.token;
        assert!(t.restore(0));
        assert_ne!(token, t.token);
        assert!(!t.can_post());
        assert!(t.restore(6));
        t.finish_read(None, Read::Navigate, false);
        assert!(t.restore(0));
        assert!(!t.can_post());
        t.finish_read(
            Some((Thread::preview_page(12, 14), true)),
            Read::Navigate,
            false,
        );
        assert!(!t.restore(0) && !t.can_post());
        t.finish_read(
            Some((Thread::preview_page(6, 14), true)),
            Read::Navigate,
            false,
        );
        assert!(t.restore(12));
        t.finish_read(
            Some((Thread::preview_page(0, 17), true)),
            Read::Navigate,
            false,
        );
        assert!(!t.restore(12));
        t.finish_read(
            Some((Thread::preview_page(6, 17), true)),
            Read::Navigate,
            false,
        );
        t.finish_read(
            Some((Thread::preview_page(0, 17), false)),
            Read::Refresh,
            false,
        );
        assert!(t.cached.is_empty() && t.can_post());
    }

    #[test]
    fn page_history_is_bounded_and_dropped_on_an_uncertain_post() {
        let mut t = Thread::preview(ME, 1);
        for i in 0..=CACHED_PAGES as u32 + 1 {
            let page = Thread::preview_page(i * PAGE_SIZE, 120);
            t.finish_read(Some((page, false)), Read::Navigate, false);
        }
        assert_eq!(t.cached.len(), CACHED_PAGES);
        assert!(!t.restore(0));
        assert!(t.restore(PAGE_SIZE));
        t.publication_uncertain();
        assert!(t.cached.is_empty() && !t.can_post());
    }

    #[test]
    fn preview_without_cm_is_quiet_but_explicit_failures_keep_the_last_page_read_only() {
        let mut t = Thread::new(ME, ME, 1, None);
        t.preview_total = Some(PAGE_SIZE + 1);
        t.finish_read(None, Read::Initial, true);
        assert!(t.notice.is_none() && !t.can_post());
        for mode in [Read::Navigate, Read::Refresh] {
            t.finish_read(None, mode, true);
            assert!(t
                .notice
                .is_some_and(|note| !note.contains("Не удалось загрузить")));
            assert!(t.page.is_none() && !t.can_post());
            assert_eq!(t.pages(), Some((1, 2)));
            assert_eq!(t.step(true), Some(PAGE_SIZE));
        }
        let mut t = Thread::new(ME, ME, 1, None);
        t.finish_read(None, Read::Refresh, false);
        assert!(t.notice.unwrap().contains("Не удалось загрузить"));
        let mut t = Thread::preview(ME, 1);
        t.public_only = true;
        t.edit(Action::Write);
        assert!(!t.composing() && !t.can_post());
        assert_eq!(t.step(true), Some(6));
        t.finish_read(None, Read::Navigate, false);
        assert_eq!(t.page.as_ref().unwrap().comments.len(), 6);
        assert!(t.notice.is_some() && !t.can_post());
        t.posted = true;
        t.finish_read(None, Read::Refresh, true);
        assert!(t.notice.unwrap().contains("Опубликовано"));
        assert!(!t.posted);
    }

    #[test]
    fn cannot_skip_preview_post_too_many_utf8_bytes_or_repost_after_timeout() {
        let mut t = Thread::preview(ME, 1);
        let token = t.token;
        t.edit(Action::Write);
        assert_ne!(token, t.token);
        t.draft.text = "ы".repeat(MAX_BYTES / 2 + 1);
        t.edit(Action::Review);
        assert!(t.phase == Phase::Writing);
        t.draft.text = "Отличный кадр!".to_string();
        t.edit(Action::Publish);
        assert!(t.phase == Phase::Writing);
        t.edit(Action::Review);
        let confirm = t.token;
        assert!(t.phase == Phase::Review);
        t.edit(Action::Edit);
        t.edit(Action::Review);
        assert_ne!(confirm, t.token);
        t.set_phase(Phase::Posting);
        t.edit(Action::Cancel);
        assert!(t.phase == Phase::Posting);
        t.publication_uncertain();
        t.edit(Action::Write);
        assert!(!t.composing() && !t.can_post());
        assert_eq!(t.draft.text, "Отличный кадр!");
        t.finish_read(None, Read::Refresh, false);
        assert!(!t.can_post());
        t.finish_read(
            Some((
                Page {
                    can_post: true,
                    ..Default::default()
                },
                false,
            )),
            Read::Refresh,
            false,
        );
        t.edit(Action::Write);
        assert!(t.composing());
        t.edit(Action::Cancel);
        assert!(t.draft.text.is_empty());
    }

    #[gpui::test]
    fn comments_are_bound_to_the_visible_public_profile_and_login(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            app.rt.steam.id = Some(ME);
            app.goto(P::SteamProfile);
            let mut details = crate::profile::Details::default();
            details.public.visibility = Visibility::Public;
            app.rt.decorations.store(ME, details);
            app.rt.decorations.comments = Some(Thread::preview(ME, app.rt.steam.generation));
            let first = app.profile_comments().unwrap().token;
            app.comment_action(first, Action::Jump(3), cx);
            let last = app.profile_comments().unwrap();
            assert_eq!(last.pages(), Some((3, 3)));
            assert_eq!(last.page.as_ref().unwrap().comments.len(), 2);
            let token = last.token;
            app.comment_action(first, Action::Jump(1), cx);
            assert_eq!(app.profile_comments().unwrap().token, token);
            app.comment_action(token, Action::Previous, cx);
            let second = app.profile_comments().unwrap();
            assert_eq!(second.pages(), Some((2, 3)));
            app.comment_action(second.token, Action::Jump(1), cx);
            assert_eq!(app.profile_comments().unwrap().pages(), Some((1, 3)));
            let token = app.profile_comments().unwrap().token;
            app.comment_action(token, Action::Write, cx);
            let writing = app.profile_comments().unwrap().token;
            app.comment_action(writing, Action::Next, cx);
            assert_eq!(app.profile_comments().unwrap().pages(), Some((1, 3)));
            app.comment_action(token, Action::Cancel, cx);
            assert!(app.profile_comments().unwrap().composing());
            app.rt.steam.generation += 1;
            app.reconcile_comments(cx);
            assert!(app.rt.decorations.comments.is_none());
            app.rt.decorations.comments = Some(Thread::preview(ME, app.rt.steam.generation));
            app.rt
                .decorations
                .cache
                .front_mut()
                .unwrap()
                .2
                .public
                .visibility = Visibility::Private;
            assert!(app.profile_comments().is_none());
            app.reconcile_comments(cx);
            assert!(app.rt.decorations.comments.is_none());
            app.rt
                .decorations
                .cache
                .front_mut()
                .unwrap()
                .2
                .public
                .visibility = Visibility::Public;
            app.rt.decorations.comments = Some(Thread::preview(ME, app.rt.steam.generation));
            let t = app.profile_comments().unwrap();
            let author = t.page.as_ref().unwrap().comments[0].author;
            let token = t.token;
            app.comment_action(token, Action::Author(ME + 2), cx);
            assert_eq!(app.profile_id(), Some(ME));
            app.comment_action(token, Action::Author(author), cx);
            assert_eq!(app.profile_id(), Some(author));
            assert!(app.profile_comments().is_none());
        });
    }
}
