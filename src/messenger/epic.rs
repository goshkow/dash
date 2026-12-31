//! Keep history window-local. The notification feed holds only a verified
//! unread row per friend. Never feed Epic text
//! to the Steam invite parser, reaction queue, receipts or disk cache.
use super::*;
use crate::accounts::epic_chat::{self, Row};
use egs_api::EpicGames;
use std::sync::{Arc, Weak};
mod notifications;
mod recent;

pub(crate) fn loading_rows(width: f32, height: f32, scale: f32, motion: bool) -> Div {
    use crate::view::{loading_tile, rect};
    let mut layer = rect(0., 0., width, height).overflow_hidden();
    let unit = scale.clamp(0.5, 3.);
    let gap = 12. * unit;
    let high = 52. * unit;
    let span = (width - gap * 2.).min(620. * unit);
    let mut bottom = height - gap;
    // Lay out complete rows from the composer up. A short chat should
    // show fewer bubbles rather than clipping the one at the top.
    for (right, factor) in [
        (false, 0.55),
        (true, 0.42),
        (false, 0.63),
        (true, 0.49),
        (false, 0.31),
    ] {
        if bottom < high || span < 112. * unit {
            break;
        }
        let w = (span * factor).max(85. * unit);
        let x = if right { width - gap - w } else { gap };
        let tone = if right { 0x38597975 } else { 0xffffff13 };
        layer = layer.child(
            rect(x, bottom - high, w, high)
                .rounded(px(17. * unit))
                .bg(rgba(tone))
                .child(
                    loading_tile(w - 30. * unit, 10. * unit, 5. * unit, motion)
                        .left(px(15. * unit))
                        .top(px(13. * unit))
                        .bg(rgba(0xffffff12)),
                )
                .child(
                    loading_tile(31. * unit, 6. * unit, 3. * unit, motion)
                        .left(px(w - 46. * unit))
                        .top(px(33. * unit))
                        .bg(rgba(0xffffff0f)),
                ),
        );
        bottom -= high + gap;
    }
    layer
}
pub(super) use notifications::{Background, Inboxes};

pub(crate) struct History {
    scope: Scope,
    pub rows: Vec<Row>,
    pub(super) revision: u64,
    pub status: Status,
    refresh: Refresh,
    pages: Pages,
}

const PAGE_ROWS: usize = 30;
const MAX_ROWS: usize = 600;

#[derive(Default)]
struct Pages {
    conversation: Option<String>,
    older: Option<epic_chat::Cursor>,
    expanded: bool,
    consumed: HashSet<String>,
}

#[derive(Default)]
struct Refresh {
    verified: Option<Instant>,
    enabled: bool,
    resume: bool,
    missed: u8,
    timer: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Load {
    Manual,
    Filtered,
    Poll,
    Background,
    Earlier { filtered: bool },
}

pub(crate) enum Status {
    Loading(tokio::task::AbortHandle),
    Polling(tokio::task::AbortHandle),
    Ready,
    Sending(tokio::task::AbortHandle),
    Unavailable(&'static str),
    Unconfirmed(&'static str),
}

impl Drop for Status {
    fn drop(&mut self) {
        if let Self::Loading(job) | Self::Polling(job) | Self::Sending(job) = self {
            job.abort();
        }
    }
}

enum Scope {
    Friend {
        profile: u64,
        owner: String,
        account: String,
        session: Weak<EpicGames>,
    },
    #[cfg(feature = "previews")]
    Preview,
}

fn friend(app: &Launcher, peer: Peer) -> Option<&str> {
    let rt = &app.rt;
    let epic = &rt.egs;
    if peer.0 != Store::Epic
        || app.demo
        || rt.epic_live
        || !epic.friends
        || rt.profile_key != rt.selected_profile_key()
        || app.peer_index(peer).is_none()
    {
        return None;
    }
    epic.session.as_ref()?;
    Some(&epic.social.profile(&epic.id, peer.1)?.peer.account)
}

impl History {
    pub fn current(&self, app: &Launcher, peer: Option<Peer>) -> bool {
        let Some(peer @ (Store::Epic, _)) = peer else {
            return false;
        };
        match &self.scope {
            Scope::Friend {
                profile,
                owner,
                account,
                session,
            } => {
                let epic = &app.rt.egs;
                app.rt.profile_key == *profile
                    && epic.id == *owner
                    && epic
                        .session
                        .as_ref()
                        .is_some_and(|s| session.ptr_eq(&Arc::downgrade(s)))
                    && friend(app, peer) == Some(account.as_str())
            }
            #[cfg(feature = "previews")]
            Scope::Preview => {
                app.demo
                    && matches!(
                        app.snapshot.as_deref(),
                        Some(
                            "messenger-epic"
                                | "messenger-epic-find"
                                | "couch-chat-epic"
                                | "couch-chat-consent"
                                | "compact-couch-chat-epic"
                                | "overlay-epic-chat"
                                | "overlay-epic-consent"
                        )
                    )
            }
        }
    }

    pub fn pending(&self) -> bool {
        matches!(&self.status, Status::Loading(_) | Status::Sending(_))
    }

    fn sending(&self) -> bool {
        matches!(&self.status, Status::Sending(_))
    }

    fn preview_row(&self) -> Option<&Row> {
        // A filtered read grants access to the open conversation only.
        (self.refresh.enabled && (self.ready() || self.sending()))
            .then(|| self.rows.last())
            .flatten()
    }

    pub fn ready(&self) -> bool {
        matches!(&self.status, Status::Ready | Status::Polling(_))
    }

    pub fn needs_filter(&self) -> bool {
        matches!(&self.status, Status::Unavailable(reason) if *reason == epic_chat::FILTERED)
    }

    pub fn stale(&self) -> bool {
        self.refresh.missed != 0
    }

    pub fn pause_refresh(&mut self) {
        self.refresh.timer = None;
        if matches!(&self.status, Status::Polling(_)) {
            self.status = Status::Ready;
        }
    }

    fn delay(&self, visible: bool, connected: bool) -> Option<Duration> {
        (visible && connected && self.refresh.enabled && matches!(&self.status, Status::Ready))
            .then(|| Duration::from_secs(15 << self.refresh.missed.min(2)))
    }

    #[cfg(any(test, feature = "previews"))]
    fn complete(&mut self, thread: &Thread, load: Load, result: Result<Vec<Row>, &'static str>) {
        self.receive(
            thread,
            load,
            result.map(|rows| epic_chat::Page {
                rows,
                ..Default::default()
            }),
        )
    }

    pub(crate) fn more(&self) -> Option<bool> {
        (self.pages.older.is_some() && self.rows.len() < MAX_ROWS && self.ready())
            .then_some(!self.refresh.enabled)
    }

    fn receive(
        &mut self,
        thread: &Thread,
        load: Load,
        result: Result<epic_chat::Page, &'static str>,
    ) {
        let page = match result {
            Ok(page) => page,
            Err(reason)
                if epic_chat::retryable(reason)
                    && (self.refresh.enabled
                        || (matches!(load, Load::Earlier { filtered: true })
                            && self.pages.older.is_some())) =>
            {
                // A failed backfill does not revoke the already verified
                // page. A filtered page still requires a new explicit click.
                self.refresh.missed = self.refresh.missed.saturating_add(1);
                self.status = Status::Ready;
                return;
            }
            Err(reason) => {
                self.status = Status::Unavailable(reason);
                self.refresh = Refresh::default();
                self.pages = Pages::default();
                self.replace_rows(thread, Vec::new(), false);
                return;
            }
        };
        let earlier = matches!(load, Load::Earlier { .. });
        self.status = Status::Ready;
        self.refresh = Refresh {
            verified: matches!(load, Load::Manual | Load::Poll).then(Instant::now),
            enabled: !matches!(load, Load::Filtered | Load::Earlier { filtered: true }),
            ..Default::default()
        };
        let epic_chat::Page {
            conversation,
            mut rows,
            older,
        } = page;
        let same = conversation.is_some() && conversation == self.pages.conversation;
        if earlier && same {
            // Always retain the newer copy of an overlapping event. Only keep
            // messages within Epic's retention window when stacking pages.
            let now = library::now();
            let ids = self
                .rows
                .iter()
                .map(|m| m.id.as_str())
                .collect::<HashSet<_>>();
            rows.retain(|m| !ids.contains(m.id.as_str()));
            rows.extend(
                self.rows
                    .iter()
                    .filter(|m| now.saturating_sub(m.timestamp) <= 30 * 86400)
                    .cloned(),
            );
            self.pages.expanded = true;
            // Epic pages count raw events. A page may contain only system
            // events, deleted messages or overlap and still advance. Follow
            // its cursor on the next click, stopping on cycles or a new DM.
            if let Some(cursor) = self.pages.older.take() {
                self.pages.consumed.insert(cursor.before);
            }
            self.pages.older = older.filter(|next| {
                Some(&next.conversation) == self.pages.conversation.as_ref()
                    && self.pages.consumed.len() < MAX_ROWS
                    && !self.pages.consumed.contains(&next.before)
            });
            if rows.len() > MAX_ROWS {
                rows.drain(..rows.len() - MAX_ROWS);
            }
        } else {
            // A background refresh covers the newest page only. Keep earlier
            // pages strictly before the overlap, never across a gap, changed
            // conversation, changed policy or explicit reload.
            let overlap = if same && load == Load::Poll && self.pages.expanded && older.is_some() {
                rows.first()
                    .and_then(|first| self.rows.iter().position(|m| m.id == first.id))
            } else {
                None
            };
            if let Some(ix) = overlap {
                let now = library::now();
                let ids = rows.iter().map(|m| m.id.as_str()).collect::<HashSet<_>>();
                let mut kept = self.rows[..ix]
                    .iter()
                    .filter(|m| {
                        now.saturating_sub(m.timestamp) <= 30 * 86400
                            && !ids.contains(m.id.as_str())
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                kept.append(&mut rows);
                rows = kept;
                if rows.len() > MAX_ROWS {
                    rows.drain(..rows.len() - MAX_ROWS);
                }
            } else {
                self.pages = Pages {
                    conversation,
                    older,
                    ..Default::default()
                };
            }
        }
        self.replace_rows(thread, rows, earlier);
    }

    fn replace_rows(&mut self, thread: &Thread, next: Vec<Row>, earlier: bool) {
        if self.rows == next {
            return;
        }
        let list = &thread.scroll;
        let top = list.logical_scroll_top();
        let follow = self.rows.is_empty() || (!earlier && list.is_following_tail());
        let anchor = top.item_ix.saturating_sub(1);
        let keep = self
            .rows
            .get(anchor)
            .and_then(|m| next.iter().position(|row| row.id == m.id));
        self.rows = next;
        self.revision = self.revision.wrapping_add(1);
        list.splice(1..list.item_count(), self.rows.len());
        if follow || self.rows.is_empty() {
            thread.to_end()
        } else if let Some(ix) = keep.filter(|_| top.item_ix != 0 || earlier) {
            list.scroll_to(ListOffset {
                item_ix: ix + 1,
                offset_in_item: if top.item_ix == 0 {
                    px(0.)
                } else {
                    top.offset_in_item
                },
            })
        } else {
            // The reader was at the header or their oldest row aged out.
            list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
        }
    }

    fn acknowledge(
        &mut self,
        thread: &history::Thread,
        result: Result<Row, &'static str>,
        draft: Option<&mut Editor>,
        original: &str,
    ) {
        let row = match result {
            Ok(row) if row.sent && !row.id.is_empty() && row.timestamp > 0 => row,
            other => {
                // A failed manual refresh cannot unlock a draft after an
                // ambiguous POST. Require a verified read before any resend.
                self.refresh = Refresh::default();
                self.pages = Pages::default();
                self.rows.clear();
                self.revision = self.revision.wrapping_add(1);
                thread.scroll.splice(1..thread.scroll.item_count(), 0);
                self.status = Status::Unconfirmed(
                    other.err().unwrap_or("Epic Games не подтвердила отправку"),
                );
                return;
            }
        };
        if !self.rows.iter().any(|m| m.id == row.id) {
            let limit = if self.pages.expanded {
                MAX_ROWS
            } else {
                PAGE_ROWS
            };
            if self.rows.len() >= limit {
                self.rows.remove(0);
                thread.scroll.splice(1..2, 0);
                if let (Some(id), Some(first)) = (&self.pages.conversation, self.rows.first()) {
                    self.pages.older = Some(epic_chat::Cursor {
                        conversation: id.clone(),
                        before: first.id.clone(),
                    });
                }
            }
            self.rows.push(row);
            self.revision = self.revision.wrapping_add(1);
            let end = thread.scroll.item_count();
            thread.scroll.splice(end..end, 1);
        }
        self.status = Status::Ready;
        if let Some(input) = draft.filter(|d| d.text == original) {
            input.select_all();
            input.replace("", 0);
        }
        thread.to_end();
    }
}

pub(crate) fn allowed_text(text: &str) -> bool {
    epic_chat::message_text(text).is_ok()
}

pub(crate) fn available(app: &Launcher, peer: Peer) -> bool {
    friend(app, peer).is_some()
}

/// Borrow only the Epic conversation state. No surface can send a Steam
/// message, write its disk cache or advance its read marker through this path.
pub(crate) struct Parts<'a> {
    pub history: &'a mut Option<History>,
    pub thread: &'a Thread,
    pub draft: Option<&'a mut Editor>,
    pub hint: &'a mut Option<&'static str>,
}

pub(crate) trait Surface: Sized + 'static {
    /// The ticket changes even if the same friend is closed and reopened.
    fn epic_target<'a>(&'a self, cx: &'a Context<Self>) -> Option<(&'a Launcher, Peer, u64)>;
    fn epic_parts(&mut self) -> Option<Parts<'_>>;
    fn epic_apply(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Launcher, &mut Cx));
    fn epic_focused(&self, w: &Window, cx: &Context<Self>) -> bool;

    fn epic_background(&self, _cx: &Context<Self>) -> bool {
        false
    }

    fn finish_epic_send(&mut self, peer: Peer, ticket: u64, sent: Sent, cx: &Context<Self>) {
        if let Some(parts) = reply(self, cx, peer, ticket) {
            sent.apply(parts);
        }
    }

    fn epic_request(&mut self, filtered: bool, cx: &mut Context<Self>) {
        request(
            self,
            if filtered {
                Load::Filtered
            } else {
                Load::Manual
            },
            cx,
        )
    }

    fn epic_earlier(&mut self, filtered: bool, cx: &mut Context<Self>) {
        request(self, Load::Earlier { filtered }, cx)
    }

    fn epic_watch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // Opening a conversation can run inside an update of the launcher.
        // Read the account on the surface's own frame, only after it is shown.
        let focused =
            w.is_window_active() && w.visibility().is_visible() && self.epic_focused(w, cx);
        if !cfg!(any(test, feature = "previews")) && focused && should_open(self, cx) {
            self.epic_request(false, cx);
        }
        if focused {
            notifications::read_visible(self, cx);
        }
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        // Minimized windows share the launcher's background check. Their own
        // timer must not extend an opened chat lease or reload the DM twice.
        let visible = focused || (w.is_window_active() && w.visibility().is_visible() && self.epic_background(cx));
        let Some(h) = self.epic_parts().and_then(|v| v.history.as_mut()) else {
            return;
        };
        if !visible {
            h.pause_refresh();
            return;
        }
        if h.refresh.timer.is_some() {
            return;
        }
        let Some(wait) = h.delay(true, true) else {
            return;
        };
        let Some((app, peer, ticket)) = self.epic_target(cx) else {
            return;
        };
        if !available(app, peer) {
            return;
        }
        let timer = cx.spawn_in(w, async move |weak, cx| {
            cx.background_executor().timer(wait).await;
            let _ = weak.update_in(cx, |chat, window, cx| {
                let Some((app, current, id)) = chat.epic_target(cx) else {
                    return;
                };
                if current != peer || id != ticket {
                    return;
                }
                let connected = available(app, peer);
                let visible = window.visibility().is_visible() && window.is_window_active()
                    && (chat.epic_background(cx) || chat.epic_focused(window, cx));
                if let Some(h) = chat.epic_parts().and_then(|v| v.history.as_mut()) {
                    h.refresh.timer = None;
                    if h.delay(visible, connected).is_some() {
                        request(chat, Load::Poll, cx);
                    }
                }
            });
        });
        if let Some(h) = self.epic_parts().and_then(|v| v.history.as_mut()) {
            h.refresh.timer = Some(timer)
        }
    }

    fn epic_submit(&mut self, cx: &mut Context<Self>) {
        let Some(target) = Destination::new(self, cx) else {
            return;
        };
        let Some((app, _, _)) = self.epic_target(cx) else {
            return;
        };
        let Some(sender) = app.rt.egs.chat_sender() else {
            return;
        };
        let Some(parts) = self.epic_parts() else {
            return;
        };
        let Some(h) = parts
            .history
            .as_mut()
            .filter(|h| h.ready() && target.matches(h))
        else {
            return;
        };
        let Some(draft) = parts.draft.filter(|d| allowed_text(&d.text)) else {
            return;
        };
        let Some(runtime) = crate::accounts::service() else {
            *parts.hint = Some("Сервис сообщений недоступен");
            cx.notify();
            return;
        };
        let original = draft.text.clone();
        let message = original.trim().to_owned();
        h.pause_refresh();
        let Destination {
            peer,
            ticket,
            profile: _,
            owner,
            account,
            api,
        } = target;
        let job = runtime.spawn(async move { sender.send(&api, &owner, &account, &message).await });
        let id = job.id();
        h.status = Status::Sending(job.abort_handle());
        *parts.hint = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = job.await.unwrap_or(Err("Не удалось подтвердить отправку"));
            let _ = weak.update(cx, |chat, cx| {
                chat.finish_epic_send(
                    peer,
                    ticket,
                    Sent {
                        id,
                        original,
                        result,
                    },
                    cx,
                );
                cx.notify()
            });
        })
        .detach();
    }
}

pub(crate) struct Sent {
    id: tokio::task::Id,
    original: String,
    result: Result<Row, &'static str>,
}

impl Sent {
    fn apply(self, parts: Parts<'_>) {
        let Some(h) = parts
            .history
            .as_mut()
            .filter(|h| matches!(&h.status, Status::Sending(job) if job.id() == self.id))
        else {
            return;
        };
        if matches!(self.result, Err(epic_chat::BUSY)) {
            // Local contention happened before any request left this surface.
            h.status = Status::Ready;
            *parts.hint = Some(epic_chat::BUSY);
        } else {
            h.acknowledge(parts.thread, self.result, parts.draft, &self.original);
        }
    }
}

struct Destination {
    peer: Peer,
    ticket: u64,
    profile: u64,
    owner: String,
    account: String,
    api: Arc<EpicGames>,
}

impl Destination {
    fn new<S: Surface>(surface: &S, cx: &Context<S>) -> Option<Self> {
        let (app, peer, ticket) = surface.epic_target(cx)?;
        let account = friend(app, peer)?.to_owned();
        let epic = &app.rt.egs;
        Some(Self {
            peer,
            ticket,
            profile: app.rt.profile_key,
            owner: epic.id.clone(),
            account,
            api: epic.session.clone()?,
        })
    }

    fn matches(&self, h: &History) -> bool {
        matches!(&h.scope,
            Scope::Friend { profile, owner, account, session }
            if *profile == self.profile
                && *owner == self.owner
                && *account == self.account
                && session.ptr_eq(&Arc::downgrade(&self.api))
        )
    }
}

fn reply<'a, S: Surface>(
    chat: &'a mut S,
    cx: &Context<S>,
    peer: Peer,
    ticket: u64,
) -> Option<Parts<'a>> {
    let target = Destination::new(chat, cx)?;
    if peer != target.peer || ticket != target.ticket {
        return None;
    }
    chat.epic_parts()
        .filter(|p| p.history.as_ref().is_some_and(|h| target.matches(h)))
}

fn should_open<S: Surface>(surface: &mut S, cx: &Context<S>) -> bool {
    let Some(parts) = surface.epic_parts() else {
        return false;
    };
    let resume = if let Some(history) = parts.history.as_mut() {
        // A failed request or a filter prompt stays put until an explicit click.
        if !std::mem::take(&mut history.refresh.resume) {
            return false;
        }
        true
    } else {
        false
    };
    let allowed = surface
        .epic_target(cx)
        .is_some_and(|(app, peer, _)| app.rt.prefs.epic_chat_autoload() && available(app, peer));
    if resume && !allowed {
        // The preference or profile can change between selection and paint.
        if let Some(parts) = surface.epic_parts() {
            *parts.history = None;
            let list = &parts.thread.scroll;
            list.splice(1..list.item_count(), 0);
        }
    }
    allowed
}

fn request<S: Surface>(surface: &mut S, load: Load, cx: &mut Context<S>) {
    let Some(target) = Destination::new(surface, cx) else {
        return;
    };
    let Some(parts) = surface.epic_parts() else {
        return;
    };
    if parts
        .history
        .as_ref()
        .is_some_and(|h| h.pending() || !target.matches(h))
        || (load == Load::Filtered && !parts.history.as_ref().is_some_and(History::needs_filter))
        || (load == Load::Poll
            && !parts
                .history
                .as_ref()
                .is_some_and(|h| h.delay(true, true).is_some()))
    {
        return;
    }
    let Destination {
        peer,
        ticket,
        profile,
        owner,
        account,
        api,
    } = target;
    let older = if let Load::Earlier { filtered } = load {
        let Some(h) = parts
            .history
            .as_ref()
            .filter(|h| h.more() == Some(filtered))
        else {
            return;
        };
        h.pages.older.clone()
    } else {
        None
    };
    let history = parts.history.get_or_insert_with(|| History {
        scope: Scope::Friend {
            profile,
            owner: owner.clone(),
            account: account.clone(),
            session: Arc::downgrade(&api),
        },
        rows: Vec::new(),
        revision: 0,
        status: Status::Ready,
        refresh: Refresh::default(),
        pages: Pages::default(),
    });
    let Some(runtime) = crate::accounts::service() else {
        history.receive(parts.thread, load, Err("Сервис сообщений недоступен"));
        cx.notify();
        return;
    };
    // Refreshing a loaded dialogue is equivalent to polling its head.
    // The first explicit read on each surface only establishes a baseline.
    let update = if load == Load::Manual && history.refresh.enabled {
        Load::Poll
    } else {
        load
    };
    history.pause_refresh();
    let started = Instant::now();
    let job = runtime.spawn(async move {
        let filtered = matches!(load, Load::Filtered | Load::Earlier { filtered: true });
        epic_chat::history(&api, &owner, &account, filtered, older).await
    });
    let id = job.id();
    if load == Load::Poll {
        history.status = Status::Polling(job.abort_handle());
    } else {
        history.status = Status::Loading(job.abort_handle());
        *parts.hint = None;
        cx.notify()
    }
    // Supersede a slow launcher poll before it can replace the visible head.
    surface.epic_apply(cx, |app, _| app.epic_read_started(peer));
    cx.spawn(async move |weak, cx| {
        let result = job
            .await
            .unwrap_or(Err("Не удалось загрузить переписку Epic Games"));
        let _ = weak.update(cx, |chat, cx| {
            let Some(parts) = reply(chat, cx, peer, ticket) else {
                return;
            };
            if !parts.history.as_ref().is_some_and(
                |h| matches!(&h.status, Status::Loading(job) | Status::Polling(job) if job.id() == id),
            ) {
                return;
            }
            chat.epic_apply(cx, |app, cx| app.epic_response(peer, update, started, &result, cx));
            let Some(parts) = chat.epic_parts() else { return };
            if let Some(h) = parts.history.as_mut() {
                if let (Load::Earlier { .. }, Err(reason)) = (load, &result) {
                    if epic_chat::retryable(reason) {
                        *parts.hint = Some(*reason);
                    }
                }
                h.receive(parts.thread, load, result);
                cx.notify()
            }
        });
    })
    .detach();
}

impl Surface for Messenger {
    fn epic_apply(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Launcher, &mut Cx)) {
        self.owner.update(cx, f);
    }

    fn epic_focused(&self, w: &Window, _: &Context<Self>) -> bool {
        self.focus.is_focused(w) && !self.pad.typing && self.find.is_none() && !self.searching
    }

    fn epic_background(&self, cx: &Context<Self>) -> bool {
        self.owner.read(cx).epic_poll_enabled()
    }

    fn finish_epic_send(&mut self, peer: Peer, _: u64, sent: Sent, cx: &Context<Self>) {
        // Reopening a thread changes its view revision. Track the actual
        // in-flight POST instead, never the currently selected contact.
        let app = self.owner.read(cx);
        if self.accounts.changed(app, Store::Epic) {
            return;
        }
        if self.selected == Some(peer) {
            let revision = self.revision;
            if let Some(parts) = reply(self, cx, peer, revision) {
                sent.apply(parts);
            }
        } else if let Some(h) = self.epic_recent.remove(&peer) {
            if !h.current(app, Some(peer)) {
                return;
            }
            let thread = Thread::default();
            thread.scroll.splice(1..1, h.rows.len());
            let mut slot = Some(h);
            sent.apply(Parts {
                history: &mut slot,
                thread: &thread,
                draft: self.drafts.get_mut(&peer),
                hint: &mut None,
            });
            if let Some(h) = slot {
                self.remember_epic(peer, h, self.owner.read(cx).rt.prefs.epic_chat_autoload());
            }
        }
    }

    fn epic_target<'a>(&'a self, cx: &'a Context<Self>) -> Option<(&'a Launcher, Peer, u64)> {
        let peer = self.selected?;
        let app = self.owner.read(cx);
        if self.accounts.changed(app, Store::Epic) || peer.0 != Store::Epic {
            return None;
        }
        Some((app, peer, self.revision))
    }

    fn epic_parts(&mut self) -> Option<Parts<'_>> {
        let peer = self.selected.filter(|p| p.0 == Store::Epic)?;
        Some(Parts {
            history: &mut self.epic,
            thread: &self.thread,
            draft: self.drafts.get_mut(&peer),
            hint: &mut self.hint,
        })
    }
}

impl Messenger {
    fn epic_entry(&self, peer: Peer) -> Option<&History> {
        if peer.0 != Store::Epic {
            return None;
        }
        self.epic
            .as_ref()
            .filter(|_| self.selected == Some(peer))
            .or_else(|| self.epic_recent.get(&peer))
    }

    pub(super) fn epic_preview(&self, peer: Peer) -> Option<&Row> {
        self.epic_entry(peer)?.preview_row()
    }

    pub(super) fn epic_roster_row<'a>(&'a self, app: &'a Launcher, peer: Peer) -> Option<&'a Row> {
        let cached = self.epic_preview(peer);
        let live = app.epic_unread_preview(peer);
        match (cached, live) {
            (Some(old), Some(new)) if old.timestamp > new.timestamp => Some(old),
            _ => live.or(cached),
        }
    }

    pub(super) fn epic_posting(&self, peer: Peer) -> bool {
        self.epic_entry(peer).is_some_and(History::sending)
    }

    pub(super) fn epic_unconfirmed(&self, peer: Peer) -> bool {
        self.epic_entry(peer)
            .is_some_and(|h| matches!(&h.status, Status::Unconfirmed(_)))
    }

    fn remember_epic(&mut self, peer: Peer, mut h: History, auto: bool) {
        h.pause_refresh();
        if h.refresh.enabled
            && h.refresh.verified.is_some()
            && matches!(h.status, Status::Loading(_))
        {
            // Leaving an already verified conversation during a refresh
            // cancels just the GET. Never cancel an in-flight send here.
            h.status = Status::Ready;
        }
        if h.sending() && h.refresh.enabled {
            h.preview_only();
        } else if h.sending() {
            // Keep the receipt binding, never the consent-only pages, when
            // switching away before a filtered conversation's POST returns.
            h.rows.clear();
            h.pages = Pages::default();
        } else if !h.sending() && !matches!(&h.status, Status::Unconfirmed(_)) {
            if !h.refresh.enabled || !h.ready() {
                self.epic_recent.remove(&peer);
                return;
            }
            if !auto || !h.reusable(Instant::now()) {
                h.preview_only();
            }
        }
        self.epic_recent.insert(peer, h);
        self.limit_epic_pages(auto);
    }

    pub(super) fn leave_epic(&mut self, app: &Launcher) {
        if let (Some(peer), Some(h)) = (self.selected, self.epic.take()) {
            if !self.accounts.changed(app, Store::Epic) && h.current(app, Some(peer)) {
                self.remember_epic(peer, h, app.rt.prefs.epic_chat_autoload());
            } else {
                self.epic_recent.remove(&peer);
            }
        }
    }

    pub(super) fn resume_epic(&mut self, app: &Launcher) {
        if self.epic.is_some() {
            return;
        }
        let Some(peer @ (Store::Epic, _)) = self.selected else {
            return;
        };
        if let Some(h) = self.epic_recent.get(&peer) {
            if self.accounts.changed(app, Store::Epic) || !h.current(app, Some(peer)) {
                self.epic_recent.remove(&peer);
            } else if h.sending() || matches!(&h.status, Status::Unconfirmed(_)) {
                self.thread.scroll.splice(1..1, h.rows.len());
                self.epic = self.epic_recent.remove(&peer);
            } else if !h.refresh.enabled || !h.ready() {
                return;
            }
        }
        if self.epic.is_some()
            || self.accounts.changed(app, Store::Epic)
            || !app.rt.prefs.epic_chat_autoload()
        {
            return;
        }
        // Prefer a complete verified page when it already contains the
        // latest incoming row. Otherwise open on the newer notification.
        let restored = History::from_alert(app, peer, &self.thread);
        if self.epic_recent.get(&peer).is_some_and(|h| {
            h.reusable(Instant::now())
                && restored.as_ref().is_none_or(|alert| {
                    alert.pages.conversation == h.pages.conversation
                        && alert.rows.first().is_some_and(|last| h.rows.contains(last))
                })
        }) {
            if let Some(mut history) = self.epic_recent.remove(&peer) {
                let list = &self.thread.scroll;
                list.splice(1..list.item_count(), history.rows.len());
                self.thread.to_end();
                history.refresh.resume = true;
                self.epic = Some(history);
            }
        } else if restored.is_some() {
            self.epic_recent.remove(&peer);
            self.epic = restored;
        }
    }

    pub(super) fn earlier_epic(&mut self, peer: Peer, filtered: bool, cx: &mut Context<Self>) {
        if self.selected == Some(peer) {
            self.epic_earlier(filtered, cx)
        }
    }
    pub(super) fn can_load_epic(&self, app: &Launcher, peer: Peer) -> bool {
        self.selected == Some(peer)
            && !self.accounts.changed(app, Store::Epic)
            && available(app, peer)
    }

    pub(super) fn load_epic_history(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.selected == Some(peer) {
            self.epic_request(false, cx)
        }
    }
    pub(super) fn load_filtered_history(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.selected == Some(peer) {
            self.epic_request(true, cx)
        }
    }
    pub(super) fn send_epic(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.selected == Some(peer) && self.find.is_none() {
            self.epic_submit(cx)
        }
    }
    pub(super) fn watch_epic_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.epic_watch(w, cx)
    }
    #[cfg(feature = "previews")]
    pub(super) fn preview_epic_history(&mut self) {
        self.epic = Some(
            if std::env::var("DASH_PREVIEW_EPIC_CHAT").as_deref() == Ok("filter") {
                History::preview_filtered(&self.thread)
            } else if std::env::var("DASH_PREVIEW_EPIC_CHAT").as_deref() == Ok("earlier") {
                History::preview_more(&self.thread, false)
            } else {
                History::preview(&self.thread)
            },
        );
    }
}

#[cfg(feature = "previews")]
impl History {
    pub(crate) fn preview_more(thread: &Thread, filtered: bool) -> Self {
        let mut h = Self::preview(thread);
        if h.pending() {
            return h;
        }
        h.pages.conversation = Some("demo".into());
        h.pages.older = Some(epic_chat::Cursor {
            conversation: "demo".into(),
            before: "first".into(),
        });
        h.refresh.enabled = !filtered;
        h
    }

    pub(crate) fn preview_filtered(thread: &Thread) -> Self {
        let mut history = Self::preview(thread);
        history.complete(thread, Load::Manual, Err(epic_chat::FILTERED));
        history
    }
    pub(crate) fn preview(thread: &Thread) -> Self {
        let mut history = History {
            scope: Scope::Preview,
            rows: Vec::new(),
            revision: 0,
            status: Status::Ready,
            refresh: Refresh::default(),
            pages: Pages::default(),
        };
        if std::env::var("DASH_PREVIEW_EPIC_CHAT").as_deref() == Ok("loading") {
            if let Some(rt) = crate::accounts::service() {
                let pending = rt.spawn(std::future::pending::<()>());
                history.status = Status::Loading(pending.abort_handle());
                return history;
            }
        }
        let now = library::now();
        let rows = [
            (false, "Сыграем в Fortnite вечером?"),
            (true, "Давай! Как насчёт режима без строительства?"),
            (false, "Мне подходит. Собираемся в восемь?"),
            (true, "Да, как освобожусь, зайду в лобби."),
            (false, "Супер, я позову остальных."),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (sent, text))| Row {
            id: i.to_string(),
            sent,
            timestamp: now.saturating_sub((5 - i as u64) * 90),
            text: text.into(),
        })
        .collect();
        history.complete(thread, Load::Manual, Ok(rows));
        history
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::AppContext;

    fn row(id: &str) -> Row {
        Row {
            id: id.into(),
            timestamp: 1_700_000_000,
            sent: true,
            text: "Привет".into(),
        }
    }

    fn session(profile: u64, owner: String, account: String, api: &Arc<EpicGames>) -> History {
        History {
            scope: Scope::Friend {
                profile,
                owner,
                account,
                session: Arc::downgrade(api),
            },
            rows: Vec::new(),
            revision: 0,
            status: Status::Ready,
            refresh: Refresh::default(),
            pages: Pages::default(),
        }
    }

    #[gpui::test]
    fn epic_auto_open_is_per_selection_and_never_grants_filter_consent(
        cx: &mut gpui::TestAppContext,
    ) {
        let api = Arc::new(EpicGames::new());
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let account = roster.friend(peer.1).unwrap().account.clone();
        let profile = library::epic_profile_key(&owner);
        let launcher = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt.egs.id = owner.clone();
            app.rt.egs.session = Some(api.clone());
            app.rt.egs.friends = true;
            app.rt.contacts = roster.contacts.clone();
            app.rt.egs.social = roster;
            app.rt.profile_key = profile;
            app
        });
        let chat = cx.new(|cx| Messenger::build(launcher.clone(), cx));
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            assert!(!should_open(m, cx));
            m.select(Some(peer), launcher.read(cx));
            assert!(should_open(m, cx));
            let mut h = session(profile, owner.clone(), account.clone(), &api);
            h.receive(&m.thread, Load::Manual, Err(epic_chat::FILTERED));
            m.epic = Some(h);
            assert!(!should_open(m, cx));
            assert!(m.epic.as_ref().unwrap().needs_filter());
            m.epic
                .as_mut()
                .unwrap()
                .receive(&m.thread, Load::Filtered, Ok(page("room", 0..5)));
            m.select(None, launcher.read(cx));
            assert!(m.epic_recent.is_empty());
            m.select(Some(peer), launcher.read(cx));
            assert!(should_open(m, cx));
            let mut h = session(profile, owner.clone(), account.clone(), &api);
            h.receive(&m.thread, Load::Manual, Ok(page("room", 0..30)));
            m.epic = Some(h);
            m.select(None, launcher.read(cx));
            assert_eq!(m.epic_recent[&peer].rows.len(), 30);
            m.select(Some(peer), launcher.read(cx));
            assert_eq!(m.thread.scroll.item_count(), 31);
            assert_eq!(m.epic.as_ref().unwrap().more(), Some(false));
            assert!(should_open(m, cx));
            assert!(!should_open(m, cx));
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let pending = rt.spawn(std::future::pending::<()>());
            m.epic.as_mut().unwrap().status = Status::Loading(pending.abort_handle());
            m.select(None, launcher.read(cx));
            m.select(Some(peer), launcher.read(cx));
            assert_eq!(m.epic.as_ref().unwrap().rows.len(), 30);
            assert!(should_open(m, cx));
            let h = m.epic.as_mut().unwrap();
            h.receive(&m.thread, Load::Poll, Err(epic_chat::RATE_LIMIT));
            assert!(h.ready() && h.stale());
            assert_eq!(h.rows.len(), 30);
            h.receive(&m.thread, Load::Poll, Ok(page("room", 1..31)));
            m.select(None, launcher.read(cx));
        });
        launcher.update(cx, |app, _| app.rt.prefs.manual_epic_chat = true);
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            assert_eq!(m.epic_recent[&peer].rows.len(), 1);
            m.select(Some(peer), launcher.read(cx));
            assert!(m.epic.is_none());
            assert!(!should_open(m, cx));
            assert!(m.can_load_epic(launcher.read(cx), peer));
        });
        launcher.update(cx, |app, _| {
            app.rt.prefs.manual_epic_chat = false;
            app.rt.egs.generation += 1;
        });
        chat.update(cx, |m, cx| {
            assert!(!should_open(m, cx));
            m.validate(launcher.read(cx));
            assert!(m.epic_recent.is_empty() && m.selected.is_none());
        });
    }

    #[gpui::test]
    fn epic_recent_pages_are_capped_expire_and_do_not_cross_conversations(
        cx: &mut gpui::TestAppContext,
    ) {
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let chat = cx.new(|cx| Messenger::build(launcher.clone(), cx));
        let api = Arc::new(EpicGames::new());
        chat.update(cx, |m, _| {
            let now = Instant::now();
            for id in 1..=12_u64 {
                let mut h = session(123, "a".repeat(32), format!("{id:032x}"), &api);
                h.receive(&Thread::default(), Load::Manual, Ok(page("room", 0..30)));
                h.refresh.verified = Some(now - Duration::from_secs(id));
                m.remember_epic((Store::Epic, id), h, true);
            }
            assert_eq!(
                m.epic_recent.values().filter(|h| h.reusable(now)).count(),
                8
            );
            let dropped = m.epic_recent.get_mut(&(Store::Epic, 12)).unwrap();
            assert_eq!(dropped.rows.len(), 1);
            dropped.update_recent(page("room", 4..34), true);
            assert_eq!(dropped.rows.len(), 1);
            let h = m.epic_recent.get_mut(&(Store::Epic, 1)).unwrap();
            h.update_recent(page("room", 4..34), true);
            assert_eq!(h.rows.len(), 30);
            assert_eq!(h.rows.last().unwrap().id, "33");
            assert!(!h.reusable(Instant::now() + Duration::from_secs(60)));
            h.update_recent(page("new", 40..49), true);
            assert_eq!(h.rows.len(), 1);
            assert!(!h.reusable(now));
            let old = m.epic_recent.get_mut(&(Store::Epic, 2)).unwrap();
            old.refresh.verified = Some(now - Duration::from_secs(60));
            m.limit_epic_pages(true);
            assert_eq!(m.epic_recent[&(Store::Epic, 2)].rows.len(), 1);
        });
    }

    #[gpui::test]
    fn epic_history_requires_current_friend_and_is_isolated_from_steam(
        cx: &mut gpui::TestAppContext,
    ) {
        let api = Arc::new(EpicGames::new());
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let account = roster.friend(peer.1).unwrap().account.clone();
        let profile = library::epic_profile_key(&owner);
        let launcher = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt.egs.id = owner.clone();
            app.rt.egs.social = roster.clone();
            app.rt.egs.friends = true;
            app.rt.egs.session = Some(api.clone());
            app.rt.contacts = roster.contacts.clone();
            app.rt.profile_key = profile;
            app
        });
        let chat = cx.new(|cx| Messenger::build(launcher.clone(), cx));
        let attach = |m: &mut Messenger, app: &Launcher| {
            m.validate(app);
            m.select(Some(peer), app);
            assert!(m.can_load_epic(app, peer));
            assert!(m.epic.is_none());
            let mut h = session(profile, owner.clone(), account.clone(), &api);
            assert!(h.current(app, Some(peer)));
            assert!(!h.current(app, Some((Store::Steam, peer.1))));
            h.complete(&m.thread, Load::Manual, Ok(vec![row("a")]));
            m.epic = Some(h);
            assert_eq!(m.thread.scroll.item_count(), 2);
            assert!(m.thread.rows.is_empty());
            assert!(app.rt.messenger.pending.is_empty());
        };
        chat.update(cx, |m, cx| {
            attach(m, launcher.read(cx));
            m.select(None, launcher.read(cx));
            assert!(m.epic.is_none());
            assert_eq!(m.epic_preview(peer).unwrap().text, "Привет");
            assert_eq!(m.roster_activity(launcher.read(cx), peer), 1_700_000_000);
            assert!(m.epic_preview((Store::Steam, peer.1)).is_none());
            attach(m, launcher.read(cx));
            m.epic
                .as_mut()
                .unwrap()
                .complete(&m.thread, Load::Filtered, Ok(vec![row("filtered")]));
            m.select(None, launcher.read(cx));
            assert!(m.epic_preview(peer).is_none());
            attach(m, launcher.read(cx));
        });
        launcher.update(cx, |app, _| app.rt.egs.social = Default::default());
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            assert!(m.epic.is_none());
            assert!(m.epic_preview(peer).is_none());
            assert!(!m.can_load_epic(launcher.read(cx), peer));
        });
        launcher.update(cx, |app, _| app.rt.egs.social = roster);
        chat.update(cx, |m, cx| attach(m, launcher.read(cx)));
        launcher.update(cx, |app, _| {
            app.rt.egs.session = Some(Arc::new(EpicGames::new()))
        });
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            assert!(m.epic.is_none());
        });
        launcher.update(cx, |app, _| app.rt.egs.session = Some(api.clone()));
        chat.update(cx, |m, cx| attach(m, launcher.read(cx)));
        launcher.update(cx, |app, _| app.rt.egs.generation += 1);
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            assert!(m.epic.is_none() && m.selected.is_none());
        });
    }

    #[gpui::test]
    fn epic_receipt_follows_original_peer_across_selection_changes(cx: &mut gpui::TestAppContext) {
        let api = Arc::new(EpicGames::new());
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let account = roster.friend(peer.1).unwrap().account.clone();
        let profile = library::epic_profile_key(&owner);
        let launcher = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt.egs.id = owner.clone();
            app.rt.egs.social = roster.clone();
            app.rt.egs.friends = true;
            app.rt.egs.session = Some(api.clone());
            app.rt.contacts = roster.contacts.clone();
            app.rt.profile_key = profile;
            app
        });
        let chat = cx.new(|cx| Messenger::build(launcher.clone(), cx));
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            for reopen in [false, true] {
                m.select(Some(peer), launcher.read(cx));
                let revision = m.revision;
                let mut h = session(profile, owner.clone(), account.clone(), &api);
                h.complete(&m.thread, Load::Manual, Ok(vec![row("a")]));
                let job = rt.spawn(std::future::pending::<()>());
                h.status = Status::Sending(job.abort_handle());
                m.epic = Some(h);
                m.drafts.get_mut(&peer).unwrap().text = "Привет".into();
                m.select(None, launcher.read(cx));
                assert!(m.epic_posting(peer));
                if reopen {
                    m.select(Some(peer), launcher.read(cx));
                    assert!(!m.epic.as_ref().unwrap().ready());
                }
                m.finish_epic_send(
                    peer,
                    revision,
                    Sent {
                        id: job.id(),
                        original: "Привет".into(),
                        result: Ok(row("b")),
                    },
                    cx,
                );
                assert!(!m.epic_posting(peer));
                assert_eq!(m.selected, reopen.then_some(peer));
                assert_eq!(m.epic_preview(peer).unwrap().id, "b");
                assert!(m.drafts[&peer].text.is_empty());
                assert_eq!(m.thread.scroll.item_count(), if reopen { 3 } else { 1 });
            }
            m.select(None, launcher.read(cx));
            assert_eq!(m.epic_recent[&peer].rows.len(), 1);
            m.select(Some(peer), launcher.read(cx));
            let revision = m.revision;
            let mut h = session(profile, owner.clone(), account.clone(), &api);
            h.receive(&m.thread, Load::Filtered, Ok(page("filtered", 0..30)));
            let job = rt.spawn(std::future::pending::<()>());
            h.status = Status::Sending(job.abort_handle());
            m.epic = Some(h);
            m.drafts.get_mut(&peer).unwrap().text = "Привет".into();
            m.select(None, launcher.read(cx));
            assert!(m.epic_posting(peer));
            assert!(m.epic_recent[&peer].rows.is_empty());
            assert!(m.epic_recent[&peer].pages.older.is_none());
            m.finish_epic_send(
                peer,
                revision,
                Sent {
                    id: job.id(),
                    original: "Привет".into(),
                    result: Err("Таймаут"),
                },
                cx,
            );
            assert!(!m.epic_posting(peer));
            assert!(m.epic_unconfirmed(peer));
            assert!(m.epic_preview(peer).is_none());
            m.select(Some(peer), launcher.read(cx));
            assert!(m.epic_unconfirmed(peer));
            assert_eq!(m.drafts[&peer].text, "Привет");
            assert_eq!(m.thread.scroll.item_count(), 1);
            m.select(None, launcher.read(cx));
        });
        launcher.update(cx, |app, _| app.rt.egs.generation += 1);
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            assert!(m.epic_recent.is_empty());
        });
    }

    #[test]
    fn epic_search_follows_event_id_across_backfill_eviction_and_text_edits() {
        let mut h = session(1, "own".into(), "peer".into(), &Arc::new(EpicGames::new()));
        let thread = Thread::default();
        let mut find = find::Find::default();
        let message = |id: &str, body: &str| Row {
            text: body.into(),
            ..row(id)
        };
        let first = message("a", "Сегодня в Rocket League?");
        let second = message("b", "Да, Rocket сегодня!");
        let third = message("c", "Сегодня вечером rocket");
        h.replace_rows(&thread, vec![first.clone(), second.clone()], false);
        find.editor.text = "ROck  сего".into();
        assert!(find.sync_epic(&h));
        assert_eq!(find.selected(), Some(1));
        assert!(!find.sync_epic(&h));
        h.replace_rows(&thread, vec![row("0"), first.clone(), second.clone()], true);
        assert!(!find.sync_epic(&h));
        assert_eq!(find.selected(), Some(2));
        h.replace_rows(&thread, vec![first, second.clone(), third.clone()], false);
        assert!(!find.sync_epic(&h));
        assert_eq!(find.selected(), Some(1));
        assert_eq!(find.position(), (2, 3));
        h.replace_rows(
            &thread,
            vec![row("a"), message("b", "Планы поменялись"), third],
            false,
        );
        assert!(find.sync_epic(&h));
        assert_eq!(find.selected(), Some(2));
        assert_eq!(find.position(), (1, 1));
        h.replace_rows(&thread, vec![], false);
        assert!(!find.sync_epic(&h));
        assert_eq!(find.position(), (0, 0));
    }

    #[test]
    fn epic_polling_requires_visible_unfiltered_history_and_obeys_access_loss() {
        let api = Arc::new(EpicGames::new());
        let thread = history::Thread::default();
        let mut h = session(1, "a".repeat(32), "b".repeat(32), &api);
        assert!(h.delay(true, true).is_none());
        h.complete(&thread, Load::Manual, Ok(vec![row("a")]));
        assert_eq!(h.delay(true, true), Some(Duration::from_secs(15)));
        assert!(h.delay(false, true).is_none() && h.delay(true, false).is_none());
        for seconds in [30, 60, 60] {
            h.complete(&thread, Load::Poll, Err(epic_chat::NETWORK));
            assert!(h.stale() && h.rows.len() == 1);
            assert_eq!(h.delay(true, true), Some(Duration::from_secs(seconds)));
        }
        h.complete(&thread, Load::Poll, Ok(vec![row("a"), row("b")]));
        assert_eq!(h.delay(true, true), Some(Duration::from_secs(15)));
        assert!(!h.stale() && h.rows.len() == 2);
        h.acknowledge(&thread, Err("Проверьте отправку"), None, "");
        assert!(h.delay(true, true).is_none());
        h.complete(&thread, Load::Manual, Err(epic_chat::NETWORK));
        assert!(!h.ready() && h.delay(true, true).is_none());
        h.complete(&thread, Load::Manual, Ok(vec![row("b")]));
        assert!(h.ready());
        h.complete(&thread, Load::Poll, Err(epic_chat::FILTERED));
        assert!(h.needs_filter() && h.rows.is_empty() && h.delay(true, true).is_none());
        h.complete(&thread, Load::Filtered, Ok(vec![row("b")]));
        assert!(h.ready() && h.delay(true, true).is_none());
        h.complete(&thread, Load::Manual, Err("Доступ отозван"));
        assert!(h.rows.is_empty() && !h.ready() && h.delay(true, true).is_none());
    }

    fn page(id: &str, items: std::ops::Range<u32>) -> epic_chat::Page {
        let now = library::now();
        let older = Some(epic_chat::Cursor {
            conversation: id.into(),
            before: items.start.to_string(),
        });
        let rows = items
            .map(|i| Row {
                timestamp: now,
                ..row(&i.to_string())
            })
            .collect();
        epic_chat::Page {
            conversation: Some(id.into()),
            rows,
            older,
        }
    }

    #[test]
    fn epic_backfill_crosses_empty_and_overlapping_pages_but_stops_cursor_cycles() {
        let api = Arc::new(EpicGames::new());
        for filtered in [false, true] {
            let thread = Thread::default();
            let mut h = session(1, "a".repeat(32), "b".repeat(32), &api);
            let head = if filtered { Load::Filtered } else { Load::Manual };
            let earlier = Load::Earlier { filtered };
            h.receive(&thread, head, Ok(page("dm", 90..120)));
            let revision = h.revision;
            // Only service events survived this page's retention and visibility checks.
            h.receive(&thread, earlier, Ok(page("dm", 60..60)));
            assert_eq!(h.more(), Some(filtered));
            assert_eq!(h.pages.older.as_ref().unwrap().before, "60");
            let mut overlap = page("dm", 30..30);
            overlap.rows.push(h.rows[0].clone());
            h.receive(&thread, earlier, Ok(overlap));
            assert_eq!(h.pages.older.as_ref().unwrap().before, "30");
            assert_eq!(h.revision, revision);
            assert_eq!(thread.scroll.item_count(), 31);
            h.receive(&thread, earlier, Ok(page("dm", 1..30)));
            assert_eq!(h.rows.len(), 59);
            assert_eq!(h.rows[0].id, "1");
            assert_eq!(h.rows[29].id, "90");
            assert_eq!(thread.scroll.item_count(), 60);
            h.receive(&thread, earlier, Ok(page("dm", 60..60)));
            assert_eq!(h.more(), None);
            assert_eq!(h.rows.len(), 59);
            // A new conversation can legitimately reuse the previous cursor.
            h.receive(&thread, head, Ok(page("new", 90..120)));
            h.receive(&thread, earlier, Ok(page("new", 60..60)));
            assert_eq!(h.more(), Some(filtered));
            let mut other = page("new", 30..30);
            other.older.as_mut().unwrap().conversation = "dm".into();
            h.receive(&thread, earlier, Ok(other));
            assert_eq!(h.more(), None);
        }
    }

    #[test]
    fn epic_filtered_backfill_retries_only_on_click_and_drops_rows_on_access_loss() {
        let api = Arc::new(EpicGames::new());
        let thread = Thread::default();
        let mut h = session(1, "a".repeat(32), "b".repeat(32), &api);
        let earlier = Load::Earlier { filtered: true };
        h.receive(&thread, Load::Filtered, Ok(page("dm", 30..60)));
        let revision = h.revision;
        for reason in [epic_chat::NETWORK, epic_chat::RATE_LIMIT] {
            h.receive(&thread, earlier, Err(reason));
            assert!(h.ready() && h.stale());
            assert_eq!(h.revision, revision);
            assert_eq!(h.rows.len(), 30);
            assert_eq!(h.pages.older.as_ref().unwrap().before, "30");
            assert!(h.pages.consumed.is_empty());
            assert_eq!(h.more(), Some(true));
            assert_eq!(h.delay(true, true), None);
            assert!(h.preview_row().is_none());
            assert!(!h.reusable(Instant::now()));
        }
        h.receive(&thread, earlier, Ok(page("dm", 1..31)));
        assert_eq!(h.rows.len(), 59);
        assert!(!h.stale() && h.preview_row().is_none());
        assert_eq!(h.more(), Some(true));
        assert_eq!(h.delay(true, true), None);
        h.receive(&thread, earlier, Err("Доступ отозван"));
        assert!(h.rows.is_empty() && !h.ready());
        assert!(h.pages.older.is_none() && h.pages.consumed.is_empty());
        assert_eq!(thread.scroll.item_count(), 1);
    }

    #[test]
    fn epic_pagination_preserves_message_position_and_rejects_gaps() {
        let api = Arc::new(EpicGames::new());
        let thread = Thread::default();
        let mut h = session(1, "a".repeat(32), "b".repeat(32), &api);
        h.receive(&thread, Load::Manual, Ok(page("dm", 30..60)));
        assert_eq!(h.more(), Some(false));
        thread.scroll.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
        h.receive(&thread, Load::Poll, Ok(page("dm", 31..61)));
        assert_eq!(thread.scroll.logical_scroll_top().item_ix, 0);
        assert!(!thread.scroll.is_following_tail());
        h.receive(
            &thread,
            Load::Earlier { filtered: false },
            Ok(page("dm", 2..32)),
        );
        assert_eq!(h.rows.len(), 59);
        assert_eq!(h.rows[29].id, "31");
        assert_eq!(thread.scroll.logical_scroll_top().item_ix, 30);
        assert_eq!(thread.scroll.item_count(), 60);
        h.receive(&thread, Load::Poll, Ok(page("dm", 32..62)));
        assert_eq!(h.rows.len(), 60);
        assert_eq!(h.rows[0].id, "2");
        assert_eq!(thread.scroll.logical_scroll_top().item_ix, 30);
        h.receive(&thread, Load::Poll, Ok(page("dm", 100..130)));
        assert_eq!(h.rows.len(), 30);
        assert_eq!(h.rows[0].id, "100");
        assert_eq!(thread.scroll.logical_scroll_top().item_ix, 0);
        h.receive(&thread, Load::Filtered, Ok(page("second", 10..40)));
        assert_eq!(h.more(), Some(true));
        h.receive(
            &thread,
            Load::Earlier { filtered: true },
            Ok(page("second", 1..11)),
        );
        assert_eq!(h.rows.len(), 39);
        assert!(h.delay(true, true).is_none());
        h.receive(
            &thread,
            Load::Earlier { filtered: true },
            Err("Нет доступа"),
        );
        assert!(h.rows.is_empty() && h.more().is_none());
    }

    #[test]
    fn epic_recent_page_is_bounded_and_preserves_input_mode() {
        let api = Arc::new(EpicGames::new());
        let thread = Thread::default();
        let mut h = session(1, "a".repeat(32), "b".repeat(32), &api);
        h.receive(&thread, Load::Filtered, Ok(page("one", 0..30)));
        let mut draft = Editor::default();
        draft.replace("ok", 2);
        h.acknowledge(&thread, Ok(row("30")), Some(&mut draft), "ok");
        assert_eq!(h.rows.len(), 30);
        assert_eq!(h.rows[0].id, "1");
        assert_eq!(thread.scroll.item_count(), 31);
        assert_eq!(h.pages.older.unwrap().before, "1");
        assert!(draft.replace("a\nb", 3));
        assert_eq!(draft.text, "a b");
    }

    #[test]
    fn epic_only_clears_the_submitted_draft_after_a_server_receipt() {
        let api = Arc::new(EpicGames::new());
        let mut h = session(1, "a".repeat(32), "b".repeat(32), &api);
        let thread = history::Thread::default();
        let mut draft = Editor::message();
        draft.text = "Привет".into();
        h.complete(&thread, Load::Manual, Err(epic_chat::FILTERED));
        assert!(h.needs_filter() && !h.ready());
        h.complete(&thread, Load::Filtered, Ok(vec![]));
        assert!(h.ready());
        h.acknowledge(&thread, Err("Таймаут"), Some(&mut draft), "Привет");
        assert!(!h.ready() && h.rows.is_empty());
        assert_eq!(draft.text, "Привет");
        h.complete(&thread, Load::Manual, Ok(vec![]));
        h.acknowledge(&thread, Ok(row("a")), Some(&mut draft), "Привет");
        assert!(draft.text.is_empty() && h.ready());
        draft.text = "Следующее".into();
        h.acknowledge(&thread, Ok(row("a")), Some(&mut draft), "Привет");
        assert_eq!(h.rows.len(), 1);
        assert_eq!(thread.scroll.item_count(), 2);
        assert_eq!(draft.text, "Следующее");
        h.complete(&thread, Load::Manual, Err("Нет доступа"));
        assert!(!h.ready() && h.rows.is_empty());
        assert_eq!(thread.scroll.item_count(), 1);
        let max = epic_chat::MAX_CHARS;
        assert!(!allowed_text("  "));
        assert!(!allowed_text("bad\0text"));
        assert!(allowed_text("line 1\nline 2"));
        assert!(allowed_text(&"ф".repeat(max)));
        assert!(!allowed_text(&"🎮".repeat(max / 2 + 1)));
    }
}
