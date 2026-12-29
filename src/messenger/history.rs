//! The account owns a short live cache. Only the open conversation retains
//! older pages. GPUI lays out the visible rows and a small overdraw region.
use super::*;
type Stamp = (u32, u32);
#[derive(Default)]
pub(super) struct SteamRead {
    // The session index includes outgoing messages. Steam acknowledges only
    // the most recent incoming message, which can be earlier than the tail.
    pub(super) received: Stamp,
    pub(super) activity: u32,
}

#[derive(Default)]
pub(super) struct SteamPushes {
    recent: BTreeSet<Stamp>,
    first_second: u32,
    pub(super) total: usize,
}

impl SteamPushes {
    // History and disk cache may arrive after the push. They must not
    // substitute an unrelated row (or invitation) in a live alert.
    pub(super) fn preview<'a>(&self, peer: u64, rows: &'a [ChatMessage]) -> Option<&'a str> {
        let latest = *self.recent.last()?;
        rows.iter()
            .rev()
            .find(|row| row.steamid == peer && !row.from_local && stamp(row) == latest)
            .map(|row| row.message.as_str())
    }

    pub(super) fn insert(&mut self, stamp: Stamp) -> bool {
        // Match the live message window. Replaying a stamp beyond its
        // oldest retained entry must not reissue an alert after eviction.
        const LIMIT: usize = 150;
        if (self.recent.len() == LIMIT && self.recent.first().is_some_and(|&s| stamp < s))
            || !self.recent.insert(stamp)
        {
            return false;
        }
        if self.total == 0 || stamp.0 < self.first_second {
            self.first_second = stamp.0;
        }
        self.total = self.total.saturating_add(1);
        if self.recent.len() > LIMIT {
            self.recent.pop_first();
        }
        true
    }

    fn after(&self, timestamp: u32) -> usize {
        if timestamp < self.first_second {
            return self.total;
        }
        self.recent
            .iter()
            .rev()
            .take_while(|m| m.0 > timestamp)
            .count()
    }
}

// Only the selected Steam account uses the messenger's live counters. Move
// their read and deduplication state with the slot, never drafts or alerts.
#[derive(Default)]
pub(crate) struct SteamInbox {
    session: Session,
    unread: HashMap<u64, usize>,
    recent: HashMap<u64, u32>,
    read_until: HashMap<u64, SteamRead>,
    live_stamps: HashMap<u64, SteamPushes>,
}

enum Push {
    Duplicate,
    Indexed,
    New,
}

// Archive pages and disk snapshots can arrive before the corresponding
// push. A cached row by itself says nothing about read status.
fn steam_push(
    peer: u64,
    stamp: Stamp,
    read: Option<&SteamRead>,
    recent: Option<&u32>,
    count: usize,
    live_stamps: &mut HashMap<u64, SteamPushes>,
) -> Push {
    if read.is_some_and(|seen| seen.received >= stamp) {
        return Push::Duplicate;
    }
    let seen = live_stamps.entry(peer).or_default();
    if !seen.insert(stamp) {
        return Push::Duplicate;
    }
    // The session index may already include this push. Distinct ordinals
    // in the same second still count when they exceed the indexed total.
    if seen.total <= count && recent.is_some_and(|&last| stamp.0 <= last) {
        Push::Indexed
    } else {
        Push::New
    }
}

impl SteamInbox {
    pub(crate) fn incoming(&mut self, session: Session, peer: u64, stamp: Stamp) {
        if self.session != session {
            *self = Self {
                session,
                ..Default::default()
            };
        }
        let count = self.unread.get(&peer).copied().unwrap_or_default();
        if let Push::New = steam_push(
            peer,
            stamp,
            self.read_until.get(&peer),
            self.recent.get(&peer),
            count,
            &mut self.live_stamps,
        ) {
            self.unread.insert(peer, count.saturating_add(1));
        }
    }

    pub(crate) fn retain_friends(&mut self, members: &HashSet<u64>) {
        self.unread.retain(|id, _| members.contains(id));
        self.recent.retain(|id, _| members.contains(id));
        self.read_until.retain(|id, _| members.contains(id));
        self.live_stamps.retain(|id, _| members.contains(id));
    }

    pub(crate) fn total(&self, session: Session) -> usize {
        if self.session != session {
            return 0;
        }
        self.unread.values().copied().sum()
    }

    pub(crate) fn restore(self, session: Session, state: &mut State) {
        if self.session == session {
            state.unread.extend(
                self.unread
                    .into_iter()
                    .map(|(id, count)| ((Store::Steam, id), count)),
            );
            state.recent = self.recent;
            state.read_until = self.read_until;
            state.live_stamps = self.live_stamps;
        }
    }
}

impl State {
    pub(crate) fn store_unread(&self, store: Store) -> usize {
        self.unread
            .iter()
            .filter_map(|(&p, &n)| (p.0 == store).then_some(n))
            .sum()
    }

    pub(crate) fn park_steam(&mut self, session: Session) -> SteamInbox {
        let inbox = SteamInbox {
            session,
            unread: self
                .unread
                .iter()
                .filter_map(|(&p, &n)| (p.0 == Store::Steam).then_some((p.1, n)))
                .collect(),
            recent: std::mem::take(&mut self.recent),
            read_until: std::mem::take(&mut self.read_until),
            live_stamps: std::mem::take(&mut self.live_stamps),
        };
        self.reset(Store::Steam);
        inbox
    }

    pub(crate) fn incoming_steam(&mut self, peer: u64, stamp: Stamp) -> bool {
        match steam_push(
            peer,
            stamp,
            self.read_until.get(&peer),
            self.recent.get(&peer),
            self.unread(Store::Steam, peer),
            &mut self.live_stamps,
        ) {
            Push::Duplicate => return false,
            Push::Indexed => self.typing.clear_peer(peer),
            Push::New => self.incoming(Store::Steam, peer),
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Receipt {
    session: Session,
    peer: Peer,
    revision: u64,
    tail: Stamp,
    live: Option<Stamp>,
    received: Stamp,
    unread: usize,
}
pub(super) const HEADER: f32 = 38.;

fn stamp(row: &ChatMessage) -> Stamp {
    (row.timestamp, row.ordinal)
}

pub(crate) struct Thread {
    pub(super) reactions: reactions::Board,
    pub(super) visible_invite: std::cell::Cell<Option<super::invite::LibraryInvite>>,
    pub(crate) rows: Vec<ChatMessage>,
    pub(crate) scroll: ListState,
    pub(super) loading: bool,
    pub(crate) error: Option<&'static str>,
    pub(crate) more: bool,
    pub(crate) cursor: Option<Stamp>,
    pub(crate) loaded: bool,
    last_can_message: bool,
    wanted: bool,
    task: Option<Task<()>>,
    receipt: Option<Receipt>,
    receipt_task: Option<Task<()>>,
    pub(crate) read_error: bool,
}

impl Default for Thread {
    fn default() -> Self {
        let scroll = ListState::new(1, ListAlignment::Bottom, px(550.));
        scroll.set_follow_mode(FollowMode::Tail);
        Self {
            reactions: Default::default(),
            visible_invite: Default::default(),
            rows: Vec::new(),
            scroll,
            loading: false,
            error: None,
            more: false,
            cursor: None,
            loaded: false,
            last_can_message: false,
            wanted: true,
            task: None,
            receipt: None,
            receipt_task: None,
            read_error: false,
        }
    }
}

impl Thread {
    pub(crate) fn cancel_read(&mut self) {
        self.receipt_task = None;
        self.receipt = None;
        self.read_error = false;
    }

    pub(super) fn to_end(&self) {
        self.scroll.set_follow_mode(FollowMode::Tail);
    }

    pub(super) fn request_older(&mut self) {
        if self.more && !self.loading && self.error.is_none() {
            self.wanted = true;
        }
    }

    pub(super) fn retry(&mut self) {
        if !self.loading {
            self.wanted = true;
            self.error = None;
        }
    }

    /// Validate the conversation tag again when folding in live CM events.
    /// Duplicate events, cache rollover and replies racing a page are normal.
    pub(crate) fn merge(&mut self, peer: u64, rows: &[ChatMessage]) {
        let old_len = self.rows.len();
        let mut added = rows
            .iter()
            .filter(|m| {
                m.steamid == peer && self.rows.binary_search_by_key(&stamp(m), stamp).is_err()
            })
            .peekable();
        if added.peek().is_none() {
            return;
        }
        let new: Vec<_> = added.cloned().collect();
        let old_end = self.rows.last().map(stamp);
        let top = self.scroll.logical_scroll_top();
        let anchor = self.rows.get(top.item_ix.saturating_sub(1)).map(stamp);
        let following = self.scroll.is_following_tail();
        self.rows.extend(new);
        self.rows.sort_by_key(stamp);
        self.rows.dedup_by_key(|row| stamp(row));
        let count = self.rows.len();
        // Row 0 has constant height and contains the backfill action.
        if old_len == 0 || self.rows.get(old_len - 1).map(stamp) == old_end {
            self.scroll
                .splice(old_len + 1..old_len + 1, count - old_len);
        } else {
            self.scroll.splice(1..old_len + 1, count);
            if !following {
                if let Some(ix) =
                    anchor.and_then(|key| self.rows.binary_search_by_key(&key, stamp).ok())
                {
                    let offset =
                        top.offset_in_item - if top.item_ix == 0 { px(HEADER) } else { px(0.) };
                    self.scroll.scroll_to(ListOffset {
                        item_ix: ix + 1,
                        offset_in_item: offset,
                    });
                }
            }
        }
        if following {
            self.to_end();
        }
    }

    pub(crate) fn complete(
        &mut self,
        peer: u64,
        response: Result<(Vec<ChatMessage>, bool), SocialError>,
    ) {
        self.loading = false;
        match response {
            Ok((rows, more)) => {
                let cursor = rows
                    .iter()
                    .filter(|m| m.steamid == peer && m.timestamp > 0)
                    .map(stamp)
                    .min();
                if more && !cursor.is_some_and(|next| self.cursor.is_none_or(|old| next < old)) {
                    self.error = Some("Steam повторил страницу");
                    return;
                }
                self.merge(peer, &rows);
                self.cursor = cursor;
                self.more = more;
                self.loaded = true;
                self.error = None;
            }
            Err(error) => {
                self.error = Some(match error {
                    SocialError::Changed => "Изменился список друзей",
                    SocialError::Rejected(15) => "Steam ограничил доступ к истории",
                    SocialError::Rejected(84) => "Слишком много запросов к Steam",
                    SocialError::Rejected(_) => "Steam отклонил запрос истории",
                    SocialError::Unconfirmed => "Не удалось загрузить историю",
                });
            }
        }
    }
}

impl State {
    pub(super) fn sessions(&mut self, rows: Vec<(u64, u32, u32)>) {
        for (id, timestamp, count) in rows {
            if self.recent.get(&id).is_some_and(|&last| last > timestamp) {
                continue;
            }
            self.recent.insert(id, timestamp);
            if count > 0 && self.read_until.get(&id).map_or(0, |read| read.activity) < timestamp {
                // A push can beat an older index response. Only entries in
                // later seconds are guaranteed to be absent from that count.
                let newer = self.live_stamps.get(&id).map_or(0, |p| p.after(timestamp));
                let unread = self.unread.entry((Store::Steam, id)).or_default();
                *unread = (*unread).max((count as usize).saturating_add(newer));
            }
        }
    }

    fn mark_read(&mut self, seen: Receipt, current: Option<Receipt>) -> bool {
        if current != Some(seen)
            || seen.peer.0 != Store::Steam
            || self.unread(seen.peer.0, seen.peer.1) != seen.unread
        {
            return false;
        }
        let latest = self.read_until.entry(seen.peer.1).or_default();
        latest.received = latest.received.max(seen.received);
        latest.activity = latest.activity.max(seen.tail.0);
        self.live_stamps.remove(&seen.peer.1);
        self.alerts.retain(|p| *p != seen.peer);
        self.unread.remove(&seen.peer).is_some()
    }
}

impl Launcher {
    pub(super) fn last_activity(&self, key: Peer) -> u32 {
        if key.0 != Store::Steam {
            return 0;
        }
        self.history(key)
            .last()
            .map_or(0, |row| row.timestamp)
            .max(self.rt.messenger.recent.get(&key.1).copied().unwrap_or(0))
    }
}

impl Thread {
    fn read_position(&self, id: u64, live: Option<Stamp>, activity: u32) -> Option<(Stamp, Stamp)> {
        if !self.scroll.is_following_tail() {
            return None;
        }
        let tail = stamp(self.rows.last()?);
        if live.is_some_and(|last| last > tail) || activity > tail.0 {
            return None;
        }
        let incoming = self
            .rows
            .iter()
            .rev()
            .find(|m| m.steamid == id && !m.from_local && m.timestamp > 0)?;
        Some((tail, stamp(incoming)))
    }

    fn visible_receipt(&self, app: &Launcher, peer: Peer, revision: u64) -> Option<Receipt> {
        if peer.0 != Store::Steam {
            return None;
        }
        let unread = app.rt.messenger.unread(peer.0, peer.1);
        if unread == 0 || !app.can_message(peer) {
            return None;
        }
        let live = app.history(peer).last().map(stamp);
        let (tail, received) = self.read_position(peer.1, live, app.last_activity(peer))?;
        if app
            .rt
            .messenger
            .live_stamps
            .get(&peer.1)
            .and_then(|stamps| stamps.recent.last())
            .is_some_and(|&latest| latest > received)
        {
            return None;
        }
        Some(Receipt {
            session: app.chat_account()?,
            peer,
            revision,
            tail,
            live,
            received,
            unread,
        })
    }
}

// Both chat surfaces must still show the same recipient and last message
// after presentation and when Steam acknowledges the read position.
trait ReadView: Sized + 'static {
    fn thread_mut(&mut self) -> Option<&mut Thread>;
    fn receipt(&self, w: &Window, cx: &Context<Self>) -> Option<Receipt>;
    fn social(&self, cx: &Context<Self>) -> Option<dash_cm::Social>;
    fn mark_seen(&mut self, seen: Receipt, cx: &mut Context<Self>);

    fn acknowledge(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let current = self.receipt(w, cx);
        let Some(thread) = self.thread_mut() else {
            return;
        };
        if thread.receipt == current {
            return;
        }
        thread.cancel_read();
        let Some(seen) = current else {
            return;
        };
        thread.receipt = Some(seen);
        cx.on_next_frame(w, move |view, w, cx| {
            let visible = view.receipt(w, cx) == Some(seen);
            let Some(thread) = view.thread_mut().filter(|t| t.receipt == Some(seen)) else {
                return;
            };
            if !visible || thread.scroll.viewport_bounds().size.height <= px(0.) {
                thread.cancel_read();
                return;
            }
            thread.receipt_task = Some(cx.spawn_in(w, async move |weak, cx| {
                let Ok(Some(api)) = weak.update_in(cx, |view, w, cx| {
                    if view.thread_mut()?.receipt != Some(seen) || view.receipt(w, cx) != Some(seen)
                    {
                        return None;
                    }
                    view.social(cx)
                }) else {
                    return;
                };
                let accepted = api
                    .acknowledge_read(seen.session.0, seen.peer.1, seen.received.0)
                    .await
                    .is_ok();
                let _ = weak.update_in(cx, |view, w, cx| {
                    if view.receipt(w, cx) != Some(seen) {
                        return;
                    }
                    let Some(thread) = view.thread_mut().filter(|t| t.receipt == Some(seen)) else {
                        return;
                    };
                    if accepted {
                        view.mark_seen(seen, cx);
                    } else {
                        thread.read_error = true;
                        cx.notify();
                    }
                });
            }));
        });
    }
}
impl ReadView for Messenger {
    fn thread_mut(&mut self) -> Option<&mut Thread> {
        Some(&mut self.thread)
    }
    fn receipt(&self, w: &Window, cx: &Context<Self>) -> Option<Receipt> {
        if self.pad.typing
            || self.thread.reactions.picker.is_some()
            || self.find.is_some()
            || self.searching
            || !w.is_window_active()
            || !w.visibility().is_visible()
            || !self.focus.is_focused(w)
        {
            return None;
        }
        let peer = self.selected?;
        let app = self.owner.read(cx);
        if self.accounts.changed(app, peer.0) {
            return None;
        }
        self.thread.visible_receipt(app, peer, self.revision)
    }
    fn social(&self, cx: &Context<Self>) -> Option<dash_cm::Social> {
        self.owner.read(cx).rt.steam.social.clone()
    }
    fn mark_seen(&mut self, seen: Receipt, cx: &mut Context<Self>) {
        self.owner.update(cx, |app, cx| app.mark_seen(seen, cx));
    }
}
impl ReadView for crate::overlay::Panel {
    fn thread_mut(&mut self) -> Option<&mut Thread> {
        self.read_thread_mut()
    }
    fn receipt(&self, w: &Window, cx: &Context<Self>) -> Option<Receipt> {
        let (thread, peer, ticket) = self.read_dialog(w, cx)?;
        thread.visible_receipt(self.owner.read(cx), peer, ticket)
    }
    fn social(&self, cx: &Context<Self>) -> Option<dash_cm::Social> {
        self.owner.read(cx).rt.steam.social.clone()
    }
    fn mark_seen(&mut self, seen: Receipt, cx: &mut Context<Self>) {
        self.owner.update(cx, |app, cx| app.mark_seen(seen, cx));
    }
}
impl crate::overlay::Panel {
    pub(crate) fn acknowledge_overlay_chat(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.acknowledge(w, cx);
    }
}
impl ReadView for Launcher {
    fn thread_mut(&mut self) -> Option<&mut Thread> {
        Some(&mut self.rt.couch.chat.as_mut()?.thread)
    }
    fn receipt(&self, w: &Window, _cx: &Context<Self>) -> Option<Receipt> {
        if !self.rt.couch.active
            || self.popup != D::None
            || self.rt.couch.sheet.is_some()
            || !w.is_window_active()
            || !w.visibility().is_visible()
        {
            return None;
        }
        let chat = self.rt.couch.chat.as_ref()?;
        chat.index(self)?;
        chat.thread
            .visible_receipt(self, chat.target.peer, chat.ticket)
    }
    fn social(&self, _cx: &Context<Self>) -> Option<dash_cm::Social> {
        self.rt.steam.social.clone()
    }
    fn mark_seen(&mut self, seen: Receipt, cx: &mut Context<Self>) {
        if self.rt.messenger.mark_read(seen, Some(seen)) {
            cx.notify();
        }
    }
}
impl Launcher {
    pub(crate) fn acknowledge_couch_chat(&mut self, w: &mut Window, cx: &mut Cx) {
        self.acknowledge(w, cx);
    }
}
impl Messenger {
    pub(super) fn refresh_chat(&mut self, peer: Peer, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if self.selected != Some(peer) || self.accounts.changed(app, peer.0) {
            return;
        }
        if peer.0 == Store::Epic {
            self.load_epic_history(peer, cx);
        } else if self.thread.rows.is_empty() || self.thread.error.is_some() {
            // Selecting the same contact again deliberately does not fetch.
            self.thread.retry();
        } else if self.thread.read_error {
            self.thread.cancel_read();
        } else {
            // Explicit refresh starts at the newest Steam page.
            self.select(Some(peer), app);
        }
        cx.notify();
    }

    pub(super) fn acknowledge_visible(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.acknowledge(w, cx);
    }

    pub(super) fn sync_history(&mut self, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        self.validate(app);
        let account = app.chat_account();
        self.index_error = false;
        if let Some(load) = app
            .rt
            .messenger
            .preload
            .as_ref()
            .filter(|load| load.current(app))
        {
            self.index_error = load.index == Some(false);
            if load.index == Some(true) && self.indexed != account {
                self.indexed = account;
                self.reveal = true;
            }
        } else if app.rt.steam.connected() && account.is_some() {
            self.owner.update(cx, |app, cx| app.preload_chats(cx));
        }

        let Some(peer @ (Store::Steam, id)) = self.selected else {
            return;
        };
        self.watch_reactions(peer, cx);
        let app = self.owner.read(cx);
        self.thread.merge(id, app.history(peer));
        #[cfg(feature = "previews")]
        self.thread.merge(id, &self.preview_rows);
        let can_msg = app.can_message(peer);
        let reconnected = can_msg && !self.thread.last_can_message;
        self.thread.last_can_message = can_msg;
        if reconnected && self.thread.error.is_some() {
            self.thread.retry();
        } else if can_msg
            && self.thread.rows.is_empty()
            && !self.thread.loading
            && self.thread.error.is_none()
            && self.thread.cursor.is_none()
            && !self.thread.loaded
        {
            self.thread.wanted = true;
        }
        if self.pad.typing || self.thread.loading || !can_msg {
            return;
        }
        let (Some(session), Some(api)) = (account, app.rt.steam.social.clone()) else {
            return;
        };
        // Earlier pages are requested by scrolling, Home, or the history
        // button. Merely painting a search result must not fetch a page.
        if !std::mem::take(&mut self.thread.wanted) {
            return;
        }
        self.thread.loading = true;
        let revision = self.revision;
        let cursor = self.thread.cursor;
        self.thread.reactions.start_page(cursor);
        self.thread.task = Some(cx.spawn(async move |weak, cx| {
            let result = api.history(session.0, id, cursor).await;
            let _ = weak.update(cx, |chat, cx| {
                let app = chat.owner.read(cx);
                if chat.selected != Some(peer)
                    || chat.revision != revision
                    || chat.thread.cursor != cursor
                    || app.chat_account() != Some(session)
                {
                    return;
                }
                let mut groups = Default::default();
                if app.can_message(peer) {
                    match result {
                        Ok((rows, more, reactions)) => {
                            chat.thread.complete(id, Ok((rows, more)));
                            if chat.thread.error.is_none() {
                                groups = reactions;
                            }
                        }
                        Err(error) => chat.thread.complete(id, Err(error)),
                    }
                } else {
                    chat.thread.complete(id, Err(SocialError::Changed));
                }
                chat.thread.reactions.page(groups);
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{px, ChatMessage, ListOffset, Receipt, State, Store, Thread};
    use super::{Launcher, Messenger};
    use gpui::AppContext;

    #[gpui::test]
    fn empty_steam_refresh_rearms_fetch_without_reselecting_or_losing_drafts(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            app.demo = true;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.contacts[0].store = Store::Steam;
            app.rt.contacts[0].id = 42;
            app
        });
        let chat = cx.new(|cx| Messenger::build(owner.clone(), cx));
        chat.update(cx, |m, cx| {
            let peer = (Store::Steam, 42);
            m.validate(owner.read(cx));
            m.select(Some(peer), owner.read(cx));
            let revision = m.revision;
            m.drafts.get_mut(&peer).unwrap().text = "Привет".into();
            for error in [None, Some("Нет связи")] {
                m.thread.error = error;
                m.thread.wanted = false;
                m.refresh_chat((Store::Steam, 43), cx);
                assert!(!m.thread.wanted);
                m.refresh_chat(peer, cx);
                assert!(m.thread.wanted && m.thread.error.is_none());
                assert_eq!(m.revision, revision);
                assert_eq!(m.drafts[&peer].text, "Привет");
            }
        });
    }

    fn msg(timestamp: u32, ordinal: u32) -> ChatMessage {
        ChatMessage {
            steamid: 42,
            timestamp,
            ordinal,
            from_local: false,
            message: "тест".into(),
        }
    }

    #[test]
    fn notification_uses_the_live_steam_row_even_when_newer_history_arrives() {
        let mut state = State::default();
        assert!(state.incoming_steam(42, (13, 1)));
        let live = &state.live_stamps[&42];
        let mut cached = msg(13, 2);
        cached.message = "[gameinvite][/gameinvite]".into();
        assert_eq!(live.preview(42, &[msg(13, 1), cached]), Some("тест"));
        let mut local = msg(13, 1);
        local.from_local = true;
        assert_eq!(live.preview(42, &[local, msg(14, 1)]), None);
        assert_eq!(live.preview(43, &[msg(13, 1)]), None);
    }

    #[test]
    fn backfill_preserves_anchor_across_live_replies_and_duplicate_seconds() {
        let mut thread = Thread::default();
        thread.complete(42, Ok((vec![msg(10, 4), msg(10, 5), msg(11, 0)], true)));
        thread.scroll.scroll_to(ListOffset {
            item_ix: 2,
            offset_in_item: px(17.),
        });
        thread.merge(42, &[msg(11, 0), msg(12, 0)]);
        let mut stranger = msg(6, 1);
        stranger.steamid = 43;
        thread.complete(
            42,
            Ok((vec![stranger, msg(9, 0), msg(10, 1), msg(10, 4)], true)),
        );
        assert_eq!(thread.rows.len(), 6);
        assert_eq!(thread.cursor, Some((9, 0)));
        assert_eq!(
            thread.scroll.logical_scroll_top(),
            ListOffset {
                item_ix: 4,
                offset_in_item: px(17.)
            }
        );
        thread.complete(42, Ok((vec![msg(9, 0)], true)));
        thread.request_older();
        assert!(thread.error.is_some() && !thread.loading);
        thread.complete(42, Ok((vec![msg(4, 0)], false)));
        assert!(!thread.more && thread.error.is_none());
    }

    #[test]
    fn read_position_requires_the_tail_and_an_incoming_message_for_this_friend() {
        let mut t = Thread::default();
        let mut sent = msg(91, 1);
        sent.from_local = true;
        t.merge(42, &[sent.clone()]);
        assert_eq!(t.read_position(42, None, 91), None);
        t.complete(42, Ok((vec![msg(87, 0), msg(90, 1), sent], false)));
        assert_eq!(t.read_position(43, None, 91), None);
        assert_eq!(t.read_position(42, Some((91, 2)), 91), None);
        assert_eq!(t.read_position(42, None, 92), None);
        t.to_end();
        assert_eq!(
            t.read_position(42, Some((91, 1)), 91),
            Some(((91, 1), (90, 1)))
        );
        t.scroll.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(0.),
        });
        assert_eq!(t.read_position(42, None, 91), None);
    }

    #[test]
    fn parked_steam_unread_merges_the_index_and_remembers_read_receipts() {
        let session = (7, 3);
        let mut state = State::default();
        state.sessions(vec![(42, 30, 2)]);
        let mut inbox = state.park_steam(session);
        assert_eq!(state.total_unread(), 0);
        for stamp in [(30, 1), (30, 1), (30, 2), (31, 1)] {
            inbox.incoming(session, 42, stamp);
        }
        assert_eq!(inbox.total(session), 3);
        inbox.restore(session, &mut state);
        assert_eq!(state.total_unread(), 3);
        state.sessions(vec![(42, 30, 2)]);
        state.sessions(vec![(42, 31, 3)]);
        assert_eq!(state.total_unread(), 3);
        let receipt = Receipt {
            session,
            peer: (Store::Steam, 42),
            revision: 1,
            tail: (31, 1),
            live: Some((31, 1)),
            received: (31, 1),
            unread: 3,
        };
        assert!(state.mark_read(receipt, Some(receipt)));
        let mut inbox = state.park_steam(session);
        inbox.incoming(session, 42, (31, 1));
        assert_eq!(inbox.total(session), 0);
        inbox.incoming(session, 42, (31, 2));
        inbox.restore(session, &mut state);
        state.sessions(vec![(42, 31, 3)]);
        assert_eq!(state.total_unread(), 1);
    }

    #[test]
    fn parked_steam_unread_rejects_another_owner_or_generation() {
        let mut state = State::default();
        for other in [(8, 3), (7, 4)] {
            assert!(state.incoming_steam(42, (30, 1)));
            let inbox = state.park_steam((7, 3));
            assert_eq!(inbox.total(other), 0);
            inbox.restore(other, &mut state);
            assert_eq!(state.total_unread(), 0);
            assert!(state.live_stamps.is_empty());
        }
    }

    #[test]
    fn steam_unread_includes_pushes_newer_than_the_session_snapshot_in_either_order() {
        for index_first in [false, true] {
            let mut state = State::default();
            if index_first {
                state.sessions(vec![(42, 30, 2)]);
            }
            assert!(state.incoming_steam(42, (31, 1)));
            state.sessions(vec![(42, 30, 2)]);
            assert_eq!(state.unread(Store::Steam, 42), 3);
            assert!(state.incoming_steam(42, (30, 1)));
            assert!(state.incoming_steam(42, (30, 2)));
            assert!(!state.incoming_steam(42, (31, 1)));
            assert_eq!(state.total_unread(), 3);
            assert!(state.incoming_steam(42, (30, 3)));
            assert_eq!(state.total_unread(), 4);
            state.sessions(vec![(42, 31, 4), (42, 29, 10), (42, 31, 0)]);
            assert_eq!(state.recent.get(&42), Some(&31));
            assert_eq!(state.total_unread(), 4);
        }
    }

    #[test]
    fn steam_unread_survives_eviction_without_replaying_old_notifications() {
        for index_first in [false, true] {
            let mut state = State::default();
            if index_first {
                state.sessions(vec![(42, 30, 200)]);
            }
            for ordinal in 1..=200 {
                assert!(state.incoming_steam(42, (30, ordinal)));
            }
            state.sessions(vec![(42, 30, 200)]);
            assert_eq!(state.total_unread(), 200);
            assert_eq!(state.live_stamps[&42].recent.len(), 150);
            assert!(!state.incoming_steam(42, (30, 1)));
            assert!(state.incoming_steam(42, (30, 201)));
            assert_eq!(state.total_unread(), 201);
        }
    }

    #[test]
    fn outgoing_tail_does_not_acknowledge_a_delayed_incoming_push() {
        let mut state = State::default();
        assert!(state.incoming_steam(42, (100, 1)));
        let seen = Receipt {
            session: (7, 3),
            peer: (Store::Steam, 42),
            revision: 1,
            unread: 1,
            tail: (110, 0),
            live: Some((110, 0)),
            received: (100, 1),
        };
        assert!(state.mark_read(seen, Some(seen)));
        state.sessions(vec![(42, 110, 1)]);
        assert_eq!(state.total_unread(), 0);
        assert!(!state.incoming_steam(42, (100, 1)));
        assert!(state.incoming_steam(42, (100, 2)));
        assert!(state.incoming_steam(42, (109, 0)));
        assert_eq!(state.total_unread(), 2);
    }

    #[test]
    fn server_unread_does_not_double_count_live_or_reopen_seen_messages() {
        let mut state = State::default();
        state.incoming(Store::Steam, 42);
        state.sessions(vec![(42, 300, 2)]);
        assert_eq!(state.total_unread(), 2);
        let seen = Receipt {
            peer: (Store::Steam, 42),
            session: (7, 3),
            revision: 12,
            unread: 2,
            tail: (300, 1),
            live: Some((300, 1)),
            received: (300, 1),
        };
        for stale in [
            Receipt {
                session: (8, 3),
                ..seen
            },
            Receipt {
                session: (7, 4),
                ..seen
            },
            Receipt {
                revision: 13,
                ..seen
            },
            Receipt {
                peer: (Store::Steam, 43),
                ..seen
            },
            Receipt {
                live: Some((300, 2)),
                ..seen
            },
            Receipt {
                tail: (300, 2),
                ..seen
            },
        ] {
            assert!(!state.mark_read(seen, Some(stale)));
        }
        assert!(!state.mark_read(seen, None));
        assert_eq!(state.total_unread(), 2);
        assert!(state.mark_read(seen, Some(seen)));
        state.sessions(vec![(42, 300, 2)]);
        assert_eq!(state.total_unread(), 0);
        state.sessions(vec![(42, 301, 1)]);
        assert_eq!(state.total_unread(), 1);
        state.reset(Store::Steam);
        assert!(state.read_until.is_empty() && state.recent.is_empty());
    }
}
