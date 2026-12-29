//! Reactions live only as long as this conversation. The history page can be
//! older than a push, and a push can precede the reply to a local update.
use super::*;
use dash_cm::{
    reactions::{Actors, Change, History, Kind, Stamp, MAX_TYPES_PER_MESSAGE},
    Social,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) const COLUMNS: usize = 6;
pub(super) const PAGE: usize = COLUMNS * 2;

struct Pending {
    ticket: u64,
    add: bool,
    live: Actors,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct Group {
    confirmed: Actors,
    touched: Actors,
    pending: Option<Pending>,
}

impl Group {
    fn snapshot(&mut self, actors: Actors) {
        if !self.touched.mine {
            self.confirmed.mine = actors.mine;
        }
        if !self.touched.theirs {
            self.confirmed.theirs = actors.theirs;
        }
    }

    fn set(&mut self, mine: bool, add: bool) {
        if mine {
            self.confirmed.mine = add;
            self.touched.mine = true;
        } else {
            self.confirmed.theirs = add;
            self.touched.theirs = true;
        }
        if let Some(p) = &mut self.pending {
            p.live.mine |= mine;
            p.live.theirs |= !mine;
        }
    }

    pub(super) fn shown(&self) -> (Actors, bool) {
        let mut visible = self.confirmed;
        if let Some(p) = &self.pending {
            if !p.live.mine {
                visible.mine = p.add;
            }
        }
        (visible, self.pending.is_some())
    }

    fn begin(&mut self, add: bool, ticket: u64) -> bool {
        if self.pending.is_some() || self.confirmed.mine == add {
            return false;
        }
        self.pending = Some(Pending {
            add,
            ticket,
            live: Actors::default(),
            task: None,
        });
        true
    }

    fn finish(&mut self, ticket: u64, result: Result<Actors, SocialError>) -> Option<&'static str> {
        if !self.pending.as_ref().is_some_and(|p| p.ticket == ticket) {
            return None;
        }
        let pending = self.pending.take()?;
        match result {
            Ok(actors) => {
                if !pending.live.mine {
                    self.set(true, actors.mine);
                }
                if !pending.live.theirs {
                    self.set(false, actors.theirs);
                }
                None
            }
            Err(_) if pending.live.mine && self.confirmed.mine == pending.add => None,
            Err(error) => Some(match error {
                SocialError::Rejected(84) => "Слишком много реакций. Попробуйте позже",
                SocialError::Rejected(_) => "Steam отклонил реакцию",
                SocialError::Changed => "Изменилось подключение Steam",
                SocialError::Unconfirmed => "Steam не подтвердил реакцию. F5 · обновить",
            }),
        }
    }
}

#[derive(Clone)]
struct Scope {
    peer: Peer,
    session: Session,
    revision: u64,
    api: Social,
}

impl Scope {
    fn current(&self, chat: &Messenger, cx: &Context<Messenger>) -> bool {
        let app = chat.owner.read(cx);
        chat.selected == Some(self.peer)
            && chat.revision == self.revision
            && app.chat_account() == Some(self.session)
            && !chat.accounts.changed(app, self.peer.0)
            && app
                .rt
                .steam
                .social
                .as_ref()
                .is_some_and(|api| api.same_session(&self.api))
            && app.can_message(self.peer)
    }
}

pub(super) struct Picker {
    pub(super) stamp: Stamp,
    pub(super) choices: Vec<Kind>,
    pub(super) cursor: usize,
}

impl Picker {
    fn extend(&mut self, items: &[Kind]) {
        let existing: std::collections::BTreeSet<_> = self.choices.iter().cloned().collect();
        self.choices.extend(
            items
                .iter()
                .filter(|item| !existing.contains(*item))
                .cloned(),
        );
    }

    fn step(&mut self, delta: i32) {
        self.cursor = self
            .cursor
            .saturating_add_signed(delta as isize)
            .min(self.choices.len().saturating_sub(1));
    }
}

#[derive(Default)]
pub(super) struct Board {
    rows: BTreeMap<Stamp, BTreeMap<Kind, Group>>,
    // Empty groups only need to survive an older in-flight page.
    page_before: Option<Stamp>,
    deferred: BTreeSet<Stamp>,
    watcher: Option<(Scope, Task<()>)>,
    collection: Option<Arc<[Kind]>>,
    fetching: Option<Task<()>>,
    pub(super) collection_error: bool,
    pub(super) picker: Option<Picker>,
    ticket: u64,
}

impl Board {
    pub(super) fn ready(&self) -> bool {
        self.collection.is_some()
    }

    fn slot(&mut self, stamp: Stamp, kind: Kind) -> Option<&mut Group> {
        let row = self.rows.entry(stamp).or_default();
        if row.len() >= MAX_TYPES_PER_MESSAGE && !row.contains_key(&kind) {
            return None;
        }
        Some(row.entry(kind).or_default())
    }

    fn prune(&mut self, stamp: Stamp) {
        if self.page_before.is_some_and(|cursor| stamp < cursor) {
            self.deferred.insert(stamp);
        } else if let Some(row) = self.rows.get_mut(&stamp) {
            row.retain(|_, group| group.pending.is_some() || group.confirmed.count() > 0);
            if row.is_empty() {
                self.rows.remove(&stamp);
            }
        }
    }

    fn live(&mut self, change: Change) {
        let stamp = change.stamp;
        if let Some(group) = self.slot(stamp, change.kind) {
            group.set(change.mine, change.add);
            if group.confirmed.count() == 0 && group.pending.is_none() {
                self.prune(stamp);
            }
        }
    }

    pub(super) fn start_page(&mut self, before: Option<Stamp>) {
        self.page_before = Some(before.unwrap_or((u32::MAX, u32::MAX)));
    }

    pub(super) fn page(&mut self, page: History) {
        for (stamp, groups) in page {
            for (kind, actors) in groups.into_iter().take(MAX_TYPES_PER_MESSAGE) {
                if actors.count() > 0 {
                    if let Some(group) = self.slot(stamp, kind) {
                        group.snapshot(actors);
                    }
                }
            }
        }
        self.page_before = None;
        for stamp in std::mem::take(&mut self.deferred) {
            self.prune(stamp);
        }
    }

    pub(super) fn groups(&self, stamp: Stamp) -> impl Iterator<Item = (&Kind, &Group)> {
        self.rows
            .get(&stamp)
            .into_iter()
            .flatten()
            .filter(|(_, group)| {
                let (actors, pending) = group.shown();
                pending || actors.count() > 0
            })
    }

    pub(super) fn status(&self, stamp: Stamp, kind: &Kind) -> (Actors, bool) {
        self.rows
            .get(&stamp)
            .and_then(|row| row.get(kind))
            .map(Group::shown)
            .unwrap_or_default()
    }

    fn open(&mut self, stamp: Stamp) {
        let choices = self.groups(stamp).map(|(kind, _)| kind.clone()).collect();
        let mut picker = Picker {
            stamp,
            choices,
            cursor: 0,
        };
        if let Some(items) = &self.collection {
            picker.extend(items);
        }
        self.picker = Some(picker);
    }

    #[cfg(feature = "previews")]
    pub(super) fn preview(&mut self, rows: &[ChatMessage], open: bool) {
        let items: Arc<[Kind]> = [
            "steamthumbsup",
            "steamhappy",
            "steamheart",
            "steamwow",
            "steamfacepalm",
            "steamclap",
            "steamlaugh",
            "steamcry",
            "steamsad",
            "steamthumbsdown",
            "steamstar",
            "steamwink",
        ]
        .into_iter()
        .map(|name| Kind {
            sticker: false,
            name: name.into(),
        })
        .collect();
        for (index, choice, mine) in [(0, 0, true), (2, 1, false), (2, 2, true)] {
            if let Some(row) = rows.get(index) {
                let stamp = (row.timestamp, row.ordinal);
                let group = self
                    .rows
                    .entry(stamp)
                    .or_default()
                    .entry(items[choice].clone())
                    .or_default();
                group.set(mine, true);
                if index == 0 {
                    group.set(false, true);
                }
            }
        }
        self.collection = Some(items);
        if open && !rows.is_empty() {
            self.open((rows[0].timestamp, rows[0].ordinal));
        }
    }
}

fn stamp(row: &ChatMessage) -> Stamp {
    (row.timestamp, row.ordinal)
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Open,
    Retry,
    Move(i32),
    Target(i32),
    Choose,
    Close,
}

impl Messenger {
    pub(super) fn watch_reactions(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        if let Some((scope, _)) = &self.thread.reactions.watcher {
            if scope.current(self, cx) {
                return;
            }
            // An account can reconnect under the same ID. Don't keep tasks or
            // page cursors from the previous CM connection.
            self.find = None;
            self.thread = history::Thread::default();
            self.revision = self.revision.wrapping_add(1);
            self.indexed = None;
        }
        let app = self.owner.read(cx);
        let (Some(session), Some(api)) = (app.chat_account(), app.rt.steam.social.clone()) else {
            return;
        };
        if !app.can_message(peer) {
            return;
        }
        let scope = Scope {
            session,
            peer,
            revision: self.revision,
            api,
        };
        let mut events = scope.api.reaction_events();
        let current = scope.clone();
        let task = cx.spawn(async move |weak, cx| {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                let change = match events.recv().await {
                    Ok(change) if change.owner == session.0 && change.peer == peer.1 => {
                        Some(change)
                    }
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => return,
                };
                if !matches!(
                    weak.update(cx, |chat, cx| {
                        if !current.current(chat, cx) {
                            return false;
                        }
                        if let Some(change) = change {
                            let map = &chat.thread.reactions.rows;
                            // Keep pushes racing a page or the first message event.
                            if map.len() < chat.thread.rows.len() + 256
                                || map.contains_key(&change.stamp)
                                || chat
                                    .thread
                                    .rows
                                    .binary_search_by_key(&change.stamp, stamp)
                                    .is_ok()
                            {
                                chat.thread.reactions.live(change);
                            }
                        } else {
                            chat.hint = Some("Часть реакций не загружена. F5 · обновить");
                        }
                        cx.notify();
                        true
                    }),
                    Ok(true)
                ) {
                    return;
                }
            }
        });
        self.thread.reactions.watcher = Some((scope, task));
    }

    pub(super) fn toggle_reaction(
        &mut self,
        target: Stamp,
        kind: Kind,
        add: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((scope, _)) = &self.thread.reactions.watcher else {
            return;
        };
        if !scope.current(self, cx)
            || target.0 == 0
            || self
                .thread
                .rows
                .binary_search_by_key(&target, stamp)
                .is_err()
        {
            return;
        }
        let scope = scope.clone();
        let board = &mut self.thread.reactions;
        let (actors, pending) = board.status(target, &kind);
        if pending || actors.mine == add {
            return;
        }
        board.picker = None;
        board.ticket = board.ticket.wrapping_add(1);
        let ticket = board.ticket;
        let Some(group) = board.slot(target, kind.clone()) else {
            self.hint = Some("Достигнут лимит реакций на сообщение");
            cx.notify();
            return;
        };
        if !group.begin(add, ticket) {
            return;
        }
        self.hint = None;
        let change = Change {
            owner: scope.session.0,
            peer: scope.peer.1,
            stamp: target,
            kind: kind.clone(),
            add,
            mine: true,
        };
        group.pending.as_mut().unwrap().task = Some(cx.spawn(async move |weak, cx| {
            if !matches!(weak.update(cx, |me, cx| scope.current(me, cx)), Ok(true)) {
                return;
            }
            let result = scope.api.update_reaction(change).await;
            let _ = weak.update(cx, |me, cx| {
                if !scope.current(me, cx) {
                    return;
                }
                if let Some(group) = me
                    .thread
                    .reactions
                    .rows
                    .get_mut(&target)
                    .and_then(|row| row.get_mut(&kind))
                {
                    if let Some(error) = group.finish(ticket, result) {
                        me.hint = Some(error);
                    }
                    if group.confirmed.count() == 0 && group.pending.is_none() {
                        me.thread.reactions.prune(target);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn open_reactions(&mut self, target: Stamp, cx: &mut Context<Self>) {
        if target.0 == 0
            || self
                .thread
                .rows
                .binary_search_by_key(&target, stamp)
                .is_err()
        {
            return;
        }
        let Some((scope, _)) = &self.thread.reactions.watcher else {
            return;
        };
        if !scope.current(self, cx) {
            return;
        }
        let scope = scope.clone();
        self.thread.cancel_read();
        self.clear_search();
        let board = &mut self.thread.reactions;
        board.open(target);
        if board.collection.is_none() && board.fetching.is_none() {
            board.collection_error = false;
            board.fetching = Some(cx.spawn(async move |weak, cx| {
                let result = scope
                    .api
                    .reaction_collection(scope.session.0, scope.peer.1)
                    .await;
                let _ = weak.update(cx, |me, cx| {
                    if !scope.current(me, cx) {
                        return;
                    }
                    let board = &mut me.thread.reactions;
                    board.fetching = None;
                    if let Ok(items) = result {
                        if let Some(picker) = &mut board.picker {
                            picker.extend(&items);
                        }
                        board.collection = Some(items);
                    } else {
                        board.collection_error = true;
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub(super) fn reaction_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if let Action::Open = action {
            if let Some(row) = self.thread.rows.last() {
                self.open_reactions(stamp(row), cx);
            }
            return;
        }
        let Some(picker) = &mut self.thread.reactions.picker else {
            return;
        };
        let target = picker.stamp;
        match action {
            Action::Open | Action::Close => self.thread.reactions.picker = None,
            Action::Retry => {
                if self.thread.reactions.collection_error {
                    self.open_reactions(target, cx);
                }
            }
            Action::Move(delta) => picker.step(delta),
            Action::Target(delta) => {
                if let Ok(index) = self.thread.rows.binary_search_by_key(&target, stamp) {
                    let ix = index
                        .saturating_add_signed(delta as isize)
                        .min(self.thread.rows.len() - 1);
                    self.open_reactions(stamp(&self.thread.rows[ix]), cx);
                }
            }
            Action::Choose => {
                if let Some(kind) = picker.choices.get(picker.cursor).cloned() {
                    let (actors, pending) = self.thread.reactions.status(target, &kind);
                    if !pending {
                        self.toggle_reaction(target, kind, !actors.mine, cx);
                    }
                } else if self.thread.reactions.collection_error {
                    self.open_reactions(target, cx);
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Actors, BTreeMap, Board, Change, Group, History, Kind, SocialError, COLUMNS,
        MAX_TYPES_PER_MESSAGE, PAGE,
    };

    fn kind(i: usize) -> Kind {
        Kind {
            sticker: false,
            name: format!("icon{i}"),
        }
    }

    fn event(i: usize, add: bool) -> Change {
        Change {
            owner: 1,
            peer: 2,
            stamp: (10, 4),
            kind: kind(i),
            mine: true,
            add,
        }
    }

    #[test]
    fn a_single_message_cannot_collect_unbounded_kinds_or_empty_groups() {
        let mut board = Board::default();
        let key = (10, 4);
        for i in 0..MAX_TYPES_PER_MESSAGE * 4 {
            board.live(event(i, true));
        }
        assert_eq!(board.rows[&key].len(), MAX_TYPES_PER_MESSAGE);
        for i in 0..MAX_TYPES_PER_MESSAGE * 4 {
            board.live(event(i, false));
        }
        assert!(board.rows.is_empty());
        // A request for older rows cannot race the selected timestamp.
        board.start_page(Some(key));
        board.live(event(1, false));
        assert!(board.rows.is_empty() && board.deferred.is_empty());
        board.page(History::new());
    }

    #[test]
    fn removals_are_retained_only_until_the_pending_page_settles() {
        let mut board = Board::default();
        let key = (10, 4);
        for success in [true, false] {
            board.start_page(None);
            for i in 0..MAX_TYPES_PER_MESSAGE * 2 {
                board.live(event(i, false));
            }
            assert_eq!(board.rows[&key].len(), MAX_TYPES_PER_MESSAGE);
            assert_eq!(board.groups(key).count(), 0);
            let mut rows = History::new();
            if success {
                rows.entry(key).or_default().insert(
                    kind(1),
                    Actors {
                        mine: true,
                        theirs: false,
                    },
                );
            }
            board.page(rows);
            assert!(board.deferred.is_empty() && board.rows.is_empty());
        }
    }

    #[test]
    fn optimistic_toggles_preserve_live_peer_and_ignore_stale_completions() {
        let mut group = Group::default();
        assert!(group.begin(true, 10));
        assert!(group.shown().0.mine && group.shown().1);
        assert!(!group.begin(true, 11) && !group.begin(false, 11));
        group.set(false, true);
        group.set(false, true);
        assert_eq!(group.shown().0.count(), 2);
        group.finish(
            10,
            Ok(Actors {
                mine: true,
                theirs: false,
            }),
        );
        assert_eq!(group.shown().0.count(), 2);
        assert!(!group.shown().1);
        assert!(group.begin(false, 11));
        assert_eq!(group.shown().0.count(), 1);
        group.finish(10, Err(SocialError::Unconfirmed));
        assert!(group.shown().1);
        assert!(group.finish(11, Err(SocialError::Rejected(15))).is_some());
        assert_eq!(group.shown().0.count(), 2);
        assert!(!group.shown().1);
    }

    #[test]
    fn live_removal_beats_late_history_and_a_duplicate_echo_is_idempotent() {
        let mut board = Board::default();
        let key = kind(1);
        let target = (10, 4);
        let group = board
            .rows
            .entry(target)
            .or_default()
            .entry(key.clone())
            .or_default();
        group.set(true, false);
        group.set(true, false);
        let both = Actors {
            mine: true,
            theirs: true,
        };
        let groups = BTreeMap::from([(key.clone(), both)]);
        board.page(History::from([(target, groups.clone()), ((10, 5), groups)]));
        assert_eq!(
            board.status(target, &key).0,
            Actors {
                mine: false,
                theirs: true
            }
        );
        assert_eq!(board.status((10, 5), &key).0, both);
        let group = board.rows.get_mut(&target).unwrap().get_mut(&key).unwrap();
        assert!(group.begin(true, 3));
        group.set(true, true);
        group.set(true, true);
        assert_eq!(group.finish(3, Err(SocialError::Unconfirmed)), None);
        assert_eq!(group.shown(), (both, false));
        assert!(group.begin(false, 4));
        group.set(false, false);
        group.finish(
            4,
            Ok(Actors {
                mine: false,
                theirs: true,
            }),
        );
        assert_eq!(board.groups(target).count(), 0);
    }

    #[test]
    fn picker_keeps_existing_reactions_and_paginates_without_duplicates() {
        let mut board = Board::default();
        board.collection = Some((0..PAGE + 1).map(kind).collect());
        board
            .rows
            .entry((10, 1))
            .or_default()
            .entry(kind(8))
            .or_default()
            .set(false, true);
        board.open((10, 1));
        let picker = board.picker.as_mut().unwrap();
        assert_eq!(picker.choices[0], kind(8));
        assert_eq!(picker.choices.len(), PAGE + 1);
        picker.step(PAGE as i32);
        assert_eq!(picker.cursor, PAGE);
        picker.step(COLUMNS as i32);
        assert_eq!(picker.cursor, PAGE);
        picker.step(-100);
        assert_eq!(picker.cursor, 0);
    }
}
