//! A single GPUI window shares the launcher's live accounts and server history.
//! Window-local drafts are keyed by both service and recipient, never by list position.
use super::*;
use dash_cm::{Relation, SocialError};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap, HashSet},
    time::Duration,
};
use steam_cm_protocol::ChatMessage;
mod alerts;
#[cfg(test)]
pub(crate) use alerts::check_desktop_popup;
mod cache;
mod controller;
mod editor;
pub(crate) mod epic;
mod find;
mod history;
mod invite;
mod layout;
mod reactions;
mod rings;
mod sound;
mod typing;
mod voice;
pub(crate) use cache::{forget as forget_chats, prune_friends as prune_chat_cache};
pub(crate) use editor::Editor;
pub(crate) use history::{SteamInbox, Thread};
pub(crate) use layout::{chat_bubble, compact_invite, date_divider, headset};
use voice::{ActiveCall, VoicePanel};

type Peer = (Store, u64);
type Session = (u64, u64);
pub(crate) struct Pending {
    session: Session,
    ticket: u64,
    pub(crate) body: String,
    pub(crate) error: Option<&'static str>,
    task: Option<Task<()>>,
}

#[derive(Default)]
pub(crate) struct State {
    window: Option<WindowHandle<Messenger>>,
    opening: bool,
    // The overlay can keep a single voice conversation alive without creating
    // a desktop window. Opening Messages adopts that same GPUI entity.
    game_voice: Option<Entity<Messenger>>,
    game_voice_watch: Option<gpui::Subscription>,
    game_voice_error: Option<(Instant, &'static str)>,
    alerts: alerts::Alerts,
    last_sound: Option<Instant>,
    rings: rings::Rings,
    requested: Option<Peer>,
    unread: HashMap<Peer, usize>,
    epic_alerts: epic::Inboxes,
    epic_background: epic::Background,
    pending: HashMap<Peer, Pending>,
    ticket: u64,
    recent: HashMap<u64, u32>,
    preload: Option<cache::Preload>,
    cache_write: Option<Task<()>>,
    cache_disabled: Option<Session>,
    read_until: HashMap<u64, history::SteamRead>,
    live_stamps: HashMap<u64, history::SteamPushes>,
    pub(crate) typing: typing::Indicators,
}

impl State {
    pub(crate) fn has_unsent_messages(&self, cx: &App) -> bool {
        // Steam sends outlive the window, including text awaiting recovery.
        // Epic retains the submitted draft until the server confirms it.
        !self.pending.is_empty()
            || self
                .window
                .and_then(|window| window.read(cx).ok())
                .is_some_and(|chat| {
                    chat.drafts.iter().any(|(&peer, draft)| {
                        !draft.text.trim().is_empty() || chat.epic_posting(peer)
                    })
                })
    }

    pub(crate) fn retain_friends(&mut self, members: &HashSet<u64>, cx: &mut Cx) {
        let keep = |peer: &Peer| peer.0 != Store::Steam || members.contains(&peer.1);
        self.alerts.retain(keep);
        self.requested = self.requested.filter(keep);
        self.typing.retain(members);
        self.unread.retain(|peer, _| keep(peer));
        self.pending.retain(|peer, _| keep(peer));
        self.recent.retain(|id, _| members.contains(id));
        self.read_until.retain(|id, _| members.contains(id));
        self.live_stamps.retain(|id, _| members.contains(id));
        if let Some(window) = self.window {
            let _ = window.update(cx, |chat, _, cx| {
                chat.drafts.retain(|peer, _| keep(peer));
                cx.notify();
            });
        }
    }

    pub(crate) fn retain_epic_friends(&mut self, contacts: &[Contact]) {
        if self.epic_alerts.is_empty() {
            return;
        }
        let members = contacts
            .iter()
            .map(|p| (p.store, p.id))
            .collect::<HashSet<_>>();
        let keep = |p: &Peer| p.0 != Store::Epic || members.contains(p);
        self.epic_alerts.retain(|p, _| keep(p));
        if self.epic_alerts.is_empty() {
            self.epic_background = Default::default();
        }
        self.unread.retain(|p, _| keep(p));
        self.alerts.retain(keep);
    }

    pub(crate) fn incoming(&mut self, store: Store, id: u64) {
        if store == Store::Steam {
            self.typing.clear_peer(id);
        }
        let count = self.unread.entry((store, id)).or_default();
        *count = count.saturating_add(1);
    }

    pub(crate) fn unread(&self, store: Store, id: u64) -> usize {
        self.unread.get(&(store, id)).copied().unwrap_or_default()
    }

    pub(crate) fn total_unread(&self) -> usize {
        self.unread.values().copied().sum()
    }

    fn begin_send(&mut self, peer: Peer, session: Session, body: String) -> u64 {
        self.ticket = self.ticket.wrapping_add(1);
        self.pending.insert(
            peer,
            Pending {
                session,
                ticket: self.ticket,
                body,
                error: None,
                task: None,
            },
        );
        self.ticket
    }

    fn finish_send(
        &mut self,
        peer: Peer,
        session: Session,
        ticket: u64,
        result: Result<(), SocialError>,
    ) {
        let Some(pending) = self
            .pending
            .get_mut(&peer)
            .filter(|item| item.session == session && item.ticket == ticket)
        else {
            return;
        };
        match result {
            Ok(()) => {
                self.pending.remove(&peer);
            }
            Err(error) => {
                pending.task = None;
                pending.error = Some(match error {
                    SocialError::Changed => "Изменился список друзей",
                    SocialError::Rejected(15) => "Отправка запрещена Steam",
                    SocialError::Rejected(84) => "Лимит сообщений Steam",
                    SocialError::Rejected(_) => "Steam отклонил сообщение",
                    SocialError::Unconfirmed => "Нет подтверждения Steam",
                });
            }
        }
    }

    pub(crate) fn reset(&mut self, store: Store) {
        if store == Store::Epic {
            self.epic_background = Default::default();
            self.epic_alerts.clear();
        }
        if store == Store::Steam {
            self.rings = Default::default();
            self.game_voice = None;
            self.game_voice_watch = None;
            self.game_voice_error = None;
            self.recent.clear();
            self.preload = None;
            self.cache_write = None;
            self.cache_disabled = None;
            self.read_until.clear();
            self.live_stamps.clear();
            self.typing = Default::default();
        }
        self.alerts.retain(|p| p.0 != store);
        self.requested = self.requested.filter(|p| p.0 != store);
        self.pending.retain(|p, _| p.0 != store);
        self.unread.retain(|p, _| p.0 != store);
    }
}

impl Launcher {
    pub(crate) fn chat_account(&self) -> Option<Session> {
        let steam = &self.rt.steam;
        if self.demo || steam.id != Some(self.rt.user) {
            return None;
        }
        Some((self.rt.user, steam.generation))
    }

    pub(crate) fn pending_message(&self, peer: Peer) -> Option<&Pending> {
        self.rt
            .messenger
            .pending
            .get(&peer)
            .filter(|item| Some(item.session) == self.chat_account())
    }
    pub(crate) fn take_failed_message(&mut self, peer: Peer) -> Option<String> {
        self.pending_message(peer)?.error?;
        self.rt.messenger.pending.remove(&peer).map(|p| p.body)
    }
    pub(crate) fn peer(&self, index: usize) -> Peer {
        let friend = &self.rt.contacts[index];
        // Preview fixtures have no account identifiers and cannot use the network.
        let id = if self.demo && friend.id == 0 {
            index as u64 + 1
        } else {
            friend.id
        };
        (friend.store, id)
    }

    pub(crate) fn peer_index(&self, peer: Peer) -> Option<usize> {
        (0..self.rt.contacts.len()).find(|&i| self.peer(i) == peer)
    }

    // An Epic friendship alone must never expose an unrelated Steam chat.
    fn linked_conversation(&self, peer: Peer) -> Option<Peer> {
        if peer.0 != Store::Epic {
            return None;
        }
        let contact = &self.rt.contacts[self.peer_index(peer)?];
        let steam = contact.linked_steam.filter(|id| dash_cm::is_person(*id))?;
        let target = (Store::Steam, steam);
        self.peer_index(target)?;
        if !self.demo && (self.rt.egs.social.friend(peer.1).is_none() || !self.can_message(target))
        {
            return None;
        }
        Some(target)
    }

    pub(crate) fn history(&self, peer: Peer) -> &[ChatMessage] {
        if peer.0 != Store::Steam || (!self.demo && self.rt.steam.id != Some(self.rt.user)) {
            return &[];
        }
        self.rt
            .steam
            .messages
            .get(&peer.1)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn can_message(&self, peer: Peer) -> bool {
        let steam = &self.rt.steam;
        peer.0 == Store::Steam
            && steam.connected()
            && self.chat_account().is_some()
            && steam.people.contains_key(&peer.1)
            && self.peer_index(peer).is_some()
            && steam
                .social
                .as_ref()
                .and_then(|social| social.relation(peer.1))
                == Some(Relation::Friend)
    }

    pub(crate) fn queue_message(&mut self, peer: Peer, text: String, cx: &mut Cx) -> bool {
        if !self.can_message(peer) || self.pending_message(peer).is_some() {
            return false;
        }
        let (Some(session), Some(social)) = (self.chat_account(), self.rt.steam.social.clone())
        else {
            return false;
        };
        let ticket = self.rt.messenger.begin_send(peer, session, text.clone());
        // The launcher owns the operation across child-window closes. Resetting
        // this account cancels it, closing the CM reply before queued writes.
        let task = cx.spawn(async move |owner, cx| {
            let current = owner.update(cx, |app, _| {
                app.chat_account() == Some(session)
                    && app.can_message(peer)
                    && app
                        .pending_message(peer)
                        .is_some_and(|p| p.ticket == ticket)
            });
            let result = if matches!(current, Ok(true)) {
                social.send_text(session.0, peer.1, text).await
            } else {
                Err(SocialError::Changed)
            };
            let _ = owner.update(cx, |app, cx| {
                if app.chat_account() == Some(session) {
                    app.rt.messenger.finish_send(peer, session, ticket, result);
                    cx.notify();
                }
            });
        });
        if let Some(item) = self.rt.messenger.pending.get_mut(&peer) {
            item.task = Some(task);
        }
        cx.notify();
        true
    }

    #[cfg(test)]
    fn conversations(&self, search: &str) -> Vec<usize> {
        self.ranked_conversations(search, |peer| self.last_activity(peer).into())
    }

    fn ranked_conversations(&self, search: &str, activity: impl Fn(Peer) -> u64) -> Vec<usize> {
        let query = search.trim().to_lowercase();
        let mut rows: Vec<_> = (0..self.rt.contacts.len())
            .filter(|&i| {
                let f = &self.rt.contacts[i];
                f.store != Store::Local && self.peer(i).1 != 0 && self.contact_matches(i, &query)
            })
            .collect();
        rows.sort_by_cached_key(|&i| {
            let f = &self.rt.contacts[i];
            let key = self.peer(i);
            let last = activity(key);
            (
                self.rt.messenger.unread(key.0, key.1) == 0,
                !self.friend_starred(i),
                Reverse(last),
                !f.availability.online(),
                f.name.to_lowercase(),
            )
        });
        rows
    }

    pub(crate) fn open_messenger(&mut self, store: Store, id: u64, cx: &mut Cx) {
        self.rt.messenger.rings.cancel_intent();
        self.open_conversation(store, id, cx);
    }

    fn open_conversation(&mut self, store: Store, id: u64, cx: &mut Cx) {
        let requested = (id != 0).then_some((store, id));
        if let Some(window) = self.rt.messenger.window {
            if window
                .update(cx, |chat, w, cx| {
                    chat.validate(self);
                    if chat.selected.is_none() || requested.is_some() && requested != chat.selected
                    {
                        chat.select(requested, self);
                    } else if requested.is_some() {
                        // Bringing the same conversation forward must preserve
                        // downloaded pages and the user's reading position.
                        chat.clear_search();
                        chat.pad.typing = false;
                        chat.resume_epic(self);
                    }
                    self.connect_answer(chat, cx);
                    if !cfg!(any(test, feature = "previews")) {
                        crate::overlay::activate_dash_window(w, cx);
                    }
                    w.focus(&chat.focus, cx);
                    cx.notify();
                })
                .is_ok()
            {
                return;
            }
            self.rt.messenger.window = None;
        }
        self.rt.messenger.requested = requested;
        if self.rt.messenger.opening {
            return;
        }
        self.rt.messenger.opening = true;
        let owner = cx.entity();
        let screen = cx
            .primary_display()
            .map(|d| d.visible_bounds().size)
            .unwrap_or(size(px(1024.), px(768.)));
        let size_w = (f32::from(screen.width) * 0.9).clamp(640., 940.);
        let size_h = (f32::from(screen.height) * 0.9).clamp(440., 682.);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("DASH · Сообщения".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(size_w), px(size_h)),
                cx,
            ))),
            window_min_size: Some(size(px(640.), px(440.))),
            app_id: Some("DASH.Launcher".into()),
            show: !cfg!(feature = "previews"),
            focus: !cfg!(feature = "previews"),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |w, cx| {
            let background = owner.read(cx).rt.messenger.game_voice.clone();
            if let Some(chat) = background {
                chat.update(cx, |chat, cx| {
                    let app = owner.read(cx);
                    chat.validate(app);
                    if let Some(peer) = app.rt.messenger.requested {
                        if chat.selected != Some(peer) {
                            chat.select(Some(peer), app);
                        }
                    }
                    // Reads may have belonged to a previous, closed window.
                    chat.thread.cancel_read();
                    if let Some(h) = chat.epic.as_mut() {
                        h.pause_refresh();
                    }
                    chat.bind_window(w, cx);
                });
                chat
            } else {
                cx.new(|cx| Messenger::new(owner, w, cx))
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = opening.await;
            let _ = weak.update(cx, |app, cx| {
                app.rt.messenger.opening = false;
                let target = app.rt.messenger.requested.take();
                match result {
                    Ok(handle) => {
                        app.rt.messenger.window = Some(handle);
                        // A game call keeps this same entity alive after the window closes.
                        if app.rt.messenger.rings.answering() {
                            if handle
                                .update(cx, |chat, _, cx| {
                                    chat.validate(app);
                                    if chat.selected != target {
                                        chat.select(target, app);
                                    }
                                    app.connect_answer(chat, cx);
                                })
                                .is_err()
                            {
                                app.rt.messenger.rings.cancel_intent();
                            }
                        }
                    }
                    Err(_) => {
                        app.rt.messenger.rings.cancel_intent();
                        app.notice("Не удалось открыть окно сообщений.");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Default)]
struct Accounts {
    steam: (Option<u64>, u64),
    epic: (String, u64),
    profile: u64,
}

impl Accounts {
    fn changed(&self, app: &Launcher, store: Store) -> bool {
        match store {
            Store::Steam => self.steam != (app.rt.steam.id, app.rt.steam.generation),
            Store::Epic => {
                self.epic.0 != app.rt.egs.id
                    || self.epic.1 != app.rt.egs.generation
                    || self.profile != app.rt.profile_key
            }
            Store::Local => false,
        }
    }
}

// Keep the outgoing panel for painting only. Closing removes the actual
// action target synchronously, including while reversing an entrance.
#[derive(Default)]
struct PanelMotion {
    revision: u64,
    voice: Option<VoicePanel>,
    picker: Option<reactions::Picker>,
    position: f32,
    frame: Option<Instant>,
}

impl PanelMotion {
    fn advance(&mut self, now: Instant, open: bool, animated: bool) -> bool {
        let target = if open { 1. } else { 0. };
        if !animated {
            self.position = target;
        } else if let Some(last) = self.frame {
            let dt = now.saturating_duration_since(last).as_secs_f32();
            let duration = if open { 0.16 } else { -0.12 };
            self.position = (self.position + dt / duration).clamp(0., 1.);
        }
        self.frame = (self.position != target).then_some(now);
        self.frame.is_some()
    }

    fn opacity(&self) -> f32 {
        let p = self.position;
        p * p * (3. - 2. * p)
    }
}

struct Messenger {
    owner: Entity<Launcher>,
    accounts: Accounts,
    focus: FocusHandle,
    pad: controller::Pad,
    selected: Option<Peer>,
    search: Editor,
    find: Option<find::Find>,
    searching: bool,
    highlight: Option<Peer>,
    dragging: bool,
    drafts: HashMap<Peer, Editor>,
    recovery: layout::Recovery,
    list: UniformListScrollHandle,
    thread: history::Thread,
    epic: Option<epic::History>,
    epic_recent: HashMap<Peer, epic::History>,
    revision: u64,
    indexed: Option<Session>,
    index_error: bool,
    reveal: bool,
    hint: Option<&'static str>,
    voice: Option<VoicePanel>,
    call: Option<ActiveCall>,
    panel_motion: PanelMotion,
    #[cfg(feature = "previews")]
    preview_rows: Vec<ChatMessage>,
}

#[cfg(feature = "previews")]
pub(crate) fn preview(app: &Launcher, cx: &mut Cx) -> impl IntoElement {
    let owner = cx.entity();
    cx.new(|cx| {
        let mut chat = Messenger::build(owner, cx);
        chat.validate(app);
        if app.demo {
            let store = if matches!(
                app.snapshot.as_deref(),
                Some("messenger-epic" | "messenger-epic-find")
            ) {
                Store::Epic
            } else {
                Store::Steam
            };
            let peer = app
                .rt
                .contacts
                .iter()
                .position(|f| f.store == store)
                .map(|i| app.peer(i));
            chat.select(peer, app);
            if let Some((Store::Epic, _)) = peer {
                chat.preview_epic_history();
                if app.snapshot.as_deref() == Some("messenger-epic-find") {
                    chat.begin_find();
                    if let Some(find) = chat.find.as_mut() {
                        find.editor.replace("Fortnite", find::LIMIT);
                    }
                }
            }
            if app.snapshot.as_deref() == Some("messenger-voice") {
                chat.voice = peer.map(VoicePanel::new);
            } else if app.snapshot.as_deref() == Some("messenger-call") {
                chat.call = peer.map(ActiveCall::preview);
            }
            if let Some((Store::Steam, steamid)) = peer {
                let now = library::now() as u32;
                chat.preview_rows = [
                    (false, "Привет! Сегодня идём в ARC Raiders?"),
                    (true, "Да, давай после восьми. Кого ещё позовём?"),
                    (false, "Мира тоже собиралась. Подожду вас в лобби."),
                    (true, "Отлично, я возьму аптечки и дымовые гранаты."),
                    (
                        false,
                        r#"[gameinvite appid="1808500" lobby="1"][/gameinvite]"#,
                    ),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (from_local, body))| ChatMessage {
                    steamid,
                    from_local,
                    ordinal: 0,
                    timestamp: now.saturating_sub((5 - i as u32) * 90),
                    message: body.into(),
                })
                .collect();
                if app.snapshot.as_deref() == Some("messenger-find") {
                    chat.begin_find();
                    if let Some(find) = chat.find.as_mut() {
                        find.editor.replace("в лобби", find::LIMIT);
                    }
                }
                chat.thread.reactions.preview(
                    &chat.preview_rows,
                    app.snapshot.as_deref() == Some("messenger-reactions"),
                );
            }
        }
        chat
    })
}

impl Messenger {
    fn new(owner: Entity<Launcher>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut chat = Self::build(owner.clone(), cx);
        chat.bind_window(w, cx);
        let target = owner.read(cx).rt.messenger.requested;
        chat.validate(owner.read(cx));
        chat.select(target, owner.read(cx));
        chat
    }

    fn bind_window(&self, w: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(w, |me, window, cx| {
            if !window.is_window_active() {
                me.thread.cancel_read();
                me.owner.update(cx, |a, cx| a.unfocus_call(cx));
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(w, |me, visibility, _, cx| {
            if !visibility.is_visible() {
                me.thread.cancel_read();
                if !me.owner.read(cx).epic_poll_enabled() {
                    if let Some(h) = me.epic.as_mut() {
                        h.pause_refresh();
                    }
                }
            }
            cx.notify();
        })
        .detach();
        w.focus(&self.focus, cx);
    }

    fn build(owner: Entity<Launcher>, cx: &mut Context<Self>) -> Self {
        // Register once per conversation host. Reopening its window must
        // not stack observers or leave a hidden game call unvalidated.
        cx.observe(&owner, |chat, app, cx| {
            chat.validate(app.read(cx));
            cx.notify();
        })
        .detach();
        Self {
            owner,
            accounts: Accounts::default(),
            focus: cx.focus_handle(),
            pad: Default::default(),
            selected: None,
            search: Editor::default(),
            find: None,
            searching: false,
            highlight: None,
            dragging: false,
            drafts: HashMap::new(),
            recovery: Default::default(),
            list: UniformListScrollHandle::new(),
            thread: history::Thread::default(),
            epic: None,
            epic_recent: HashMap::new(),
            revision: 0,
            indexed: None,
            index_error: false,
            reveal: false,
            hint: None,
            voice: None,
            call: None,
            panel_motion: PanelMotion::default(),
            #[cfg(feature = "previews")]
            preview_rows: Vec::new(),
        }
    }

    fn validate(&mut self, app: &Launcher) {
        let selected = self.selected;
        for store in [Store::Steam, Store::Epic] {
            if self.accounts.changed(app, store) {
                if store == Store::Steam {
                    self.indexed = None;
                    self.index_error = false;
                } else {
                    self.epic_recent.clear();
                    self.recovery = Default::default();
                }
                self.drafts.retain(|key, _| key.0 != store);
                self.search = Editor::default();
                self.highlight = None;
                if self.selected.is_some_and(|p| p.0 == store) {
                    self.selected = None;
                }
            }
        }
        self.accounts.steam = (app.rt.steam.id, app.rt.steam.generation);
        if self.accounts.epic.0 != app.rt.egs.id {
            self.accounts.epic.0.clone_from(&app.rt.egs.id);
        }
        self.accounts.epic.1 = app.rt.egs.generation;
        self.accounts.profile = app.rt.profile_key;
        if self.recovery.peer != 0 && app.peer_index((Store::Epic, self.recovery.peer)).is_some() {
            self.recovery = Default::default();
        }
        self.epic_recent
            .retain(|&peer, h| h.current(app, Some(peer)));
        self.limit_epic_pages(app.rt.prefs.epic_chat_autoload());
        if self.selected.is_some_and(|p| app.peer_index(p).is_none()) {
            self.selected = None;
        }
        // The dashboard may still show a cached contact when Epic's live
        // friend list or session has changed. Drop the private rows first.
        if self
            .epic
            .as_ref()
            .is_some_and(|h| !h.current(app, self.selected))
        {
            self.epic = None;
            self.close_find();
            self.thread = history::Thread::default();
            self.revision = self.revision.wrapping_add(1);
        }
        self.validate_voice(app);
        if self.selected.is_none() && selected.is_some() {
            self.panel_motion = PanelMotion::default();
            self.find = None;
            self.thread = history::Thread::default();
            self.revision = self.revision.wrapping_add(1);
            self.searching = true;
            self.dragging = false;
            self.pad.typing = false;
        }
    }

    fn select(&mut self, target: Option<Peer>, app: &Launcher) {
        self.leave_epic(app);
        self.selected = match target {
            Some(p) => app
                .peer_index(p)
                .filter(|_| p.0 != Store::Local && p.1 != 0)
                .map(|_| p),
            // Opening the inbox does not mean the first conversation was read.
            None => None,
        };
        self.search = Editor::default();
        self.highlight = None;
        self.searching = self.selected.is_none();
        self.pad.typing = false;
        self.dragging = false;
        self.reveal = true;
        self.find = None;
        self.thread = history::Thread::default();
        self.resume_epic(app);
        self.revision = self.revision.wrapping_add(1);
        self.hint = None;
        self.voice = None;
        // Game calls follow their game session. Desktop calls follow the selected thread.
        self.validate_voice(app);
        self.panel_motion = PanelMotion::default();
        if let Some(p) = self.selected {
            self.drafts.entry(p).or_insert_with(Editor::message);
        }
    }

    fn choose(&mut self, target: Peer, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if self.accounts.changed(app, target.0) {
            return;
        }
        if self.selected == Some(target) {
            // Clicking the active contact (including from contact search)
            // must not abort a pending Epic send or discard older pages.
            self.clear_search();
            self.pad.typing = false;
            self.resume_epic(app);
        } else {
            self.select(Some(target), app);
        }
        cx.notify();
    }

    fn closing_panel(&self) -> bool {
        self.voice.is_none()
            && self.thread.reactions.picker.is_none()
            && self.panel_motion.position > 0.
    }

    fn update_panel_motion(&mut self, app: &Launcher, w: &mut Window) {
        if self.panel_motion.revision != self.revision {
            self.panel_motion = PanelMotion {
                revision: self.revision,
                ..Default::default()
            };
        }
        let picker = self.thread.reactions.picker.as_ref();
        let open = self.voice.is_some() || picker.is_some();
        if !open && self.panel_motion.position == 0. && self.panel_motion.frame.is_none() {
            return;
        }
        let animated = app.motion && !app.demo;
        if !open
            && (self
                .panel_motion
                .voice
                .is_some_and(|p| self.voice_friend(app, p.peer).is_none())
                || self.panel_motion.picker.is_some()
                    && self.selected.is_none_or(|peer| !app.can_message(peer)))
        {
            self.panel_motion = PanelMotion::default();
            return;
        }
        let motion = &mut self.panel_motion;
        if motion.advance(Instant::now(), open, animated) {
            w.request_animation_frame();
        }
        if !animated || (!open && motion.position == 0.) {
            motion.voice = None;
            motion.picker = None;
        } else if let Some(panel) = self.voice {
            motion.voice = Some(panel);
            motion.picker = None;
        } else if let Some(p) = picker {
            motion.voice = None;
            // Cursor changes are frequent. Copy the collection only on open
            // or when the target or collection changes.
            if let Some(old) = motion
                .picker
                .as_mut()
                .filter(|old| old.stamp == p.stamp && old.choices.len() == p.choices.len())
            {
                old.cursor = p.cursor;
            } else {
                motion.picker = Some(reactions::Picker {
                    stamp: p.stamp,
                    choices: p.choices.clone(),
                    cursor: p.cursor,
                });
            }
        }
    }

    fn open_linked_chat(&mut self, from: Peer, to: Peer, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if self.selected == Some(from)
            && !self.accounts.changed(app, from.0)
            && !self.accounts.changed(app, to.0)
            && app.linked_conversation(from) == Some(to)
        {
            self.choose(to, cx);
        }
    }

    fn roster_activity(&self, app: &Launcher, peer: Peer) -> u64 {
        if peer.0 == Store::Epic {
            self.epic_roster_row(app, peer)
                .map_or(0, |row| row.timestamp)
        } else {
            app.last_activity(peer).into()
        }
    }

    fn roster(&self, app: &Launcher) -> Vec<usize> {
        app.ranked_conversations(&self.search.text, |peer| self.roster_activity(app, peer))
    }

    fn search_step(&mut self, step: i32, cx: &Context<Self>) {
        let app = self.owner.read(cx);
        let rows = self.roster(app);
        let at = rows
            .iter()
            .position(|&i| self.highlight == Some(app.peer(i)))
            .unwrap_or(0);
        let next = if step == 0 {
            0
        } else {
            at.saturating_add_signed(step as isize)
                .min(rows.len().saturating_sub(1))
        };
        self.highlight = rows.get(next).map(|&i| app.peer(i));
        if self.highlight.is_some() {
            self.list.scroll_to_item(next, ScrollStrategy::Nearest);
        }
    }

    fn accept_search(&mut self, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        let rows = self.roster(app);
        if let Some(&i) = rows
            .iter()
            .find(|&&i| self.highlight == Some(app.peer(i)))
            .or_else(|| rows.first())
        {
            self.choose(app.peer(i), cx);
        }
    }

    fn profile(&mut self, peer: Peer, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if self.selected != Some(peer) || self.accounts.changed(app, peer.0) || peer.1 == 0 {
            return;
        }
        let Some(i) = app.peer_index(peer) else {
            return;
        };
        // A cached contact may outlive the authenticated roster. Never treat
        // an Epic contact handle (even a linked one) as a Steam identity.
        let available = match peer.0 {
            Store::Steam => {
                dash_cm::is_person(peer.1)
                    && app
                        .rt
                        .steam
                        .id
                        .is_some_and(|id| dash_cm::is_person(id) && id != peer.1)
                    && (app.demo
                        || app.chat_profile().is_some()
                            && app.current_friend(Store::Steam, peer.1).is_some())
            }
            Store::Epic => {
                app.demo || app.rt.epic_live || app.current_friend(Store::Epic, peer.1).is_some()
            }
            Store::Local => false,
        };
        if !available {
            self.hint = Some("Профиль недоступен. Проверьте подключение и список друзей.");
            cx.notify();
            return;
        }
        // A conversation can be opened from this same contact card. Other
        // dialogs and in-progress edits belong to the launcher window.
        if app.agreement.is_some()
            || (app.popup != D::None && app.popup != D::Friend(i))
            || app.rt.decorations.editing
            || app.profile_comments().is_some_and(|t| t.composing())
            || app.rt.couch.active
            || app.rt.video.fullscreen
        {
            self.hint = Some("Сначала завершите действие в окне DASH.");
            cx.notify();
            return;
        }
        self.hint = None;
        self.owner.update(cx, |app, cx| {
            if peer.0 == Store::Steam
                && app.page == P::Showcase
                && app.rt.decorations.friend == Some(peer.1)
            {
                app.popup = D::None;
                // This visit can be showing a photo inside an album.
                // Unwind both levels without adding a duplicate visit.
                if app.profile_gallery_back() {
                    app.profile_gallery_back();
                } else {
                    app.profile_shelf_back();
                }
                cx.notify();
            } else if app.open_friend_profile(i, cx) {
                app.update_page(cx);
            }
        });
        self.focus_launcher(cx);
    }

    fn focus_launcher(&self, cx: &mut Context<Self>) {
        if let Some(handle) = cx.windows().iter().find_map(|h| h.downcast::<Launcher>()) {
            let _ = handle.update(cx, |app, w, cx| {
                if !cfg!(any(test, feature = "previews")) {
                    crate::overlay::activate_dash_window(w, cx);
                }
                w.focus(&app.focus, cx);
            });
        }
    }

    fn submit(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.find.is_some() {
            return;
        }
        let app = self.owner.read(cx);
        if self.selected != Some(peer)
            || self.accounts.changed(app, peer.0)
            || app.pending_message(peer).is_some()
            || app.peer_index(peer).is_none()
        {
            return;
        }
        let Some(draft) = self.drafts.get_mut(&peer) else {
            return;
        };
        let message = draft.text.trim().to_owned();
        if message.is_empty() {
            return;
        }
        if peer.0 == Store::Epic {
            cx.write_to_clipboard(ClipboardItem::new_string(message));
            self.hint = Some("Текст скопирован");
        } else {
            let queued = self
                .owner
                .update(cx, |app, cx| app.queue_message(peer, message, cx));
            if queued {
                *draft = Editor::message();
                self.hint = None;
                self.thread.to_end();
            } else {
                self.hint = Some("Не отправлено. Проверьте подключение к Steam.");
            }
        }
        cx.notify();
    }

    fn recover(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.selected != Some(peer) || self.accounts.changed(self.owner.read(cx), peer.0) {
            return;
        }
        let Some(draft) = self.drafts.get_mut(&peer) else {
            return;
        };
        let text = self.owner.update(cx, |app, _| {
            if app
                .pending_message(peer)
                .is_some_and(|item| item.error.is_some())
            {
                return app.rt.messenger.pending.remove(&peer).map(|item| item.body);
            }
            None
        });
        if let Some(text) = text {
            if draft.text.is_empty() {
                draft.replace(&text, 512);
                self.hint = Some("Черновик восстановлен. Проверьте историю перед отправкой.");
            } else {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.hint = Some("Текст без подтверждения скопирован");
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SocialError, State, Store};

    #[test]
    fn panel_reverses_without_jumping_and_stops_requesting_frames() {
        use super::{Duration, Instant, PanelMotion};
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut motion = PanelMotion::default();
        assert!(motion.advance(start, true, true));
        assert!(motion.advance(at(80), true, true));
        let half = motion.opacity();
        assert!((half - 0.5).abs() < 0.001);
        assert!(motion.advance(at(80), false, true));
        assert_eq!(motion.opacity(), half);
        assert!(motion.advance(at(110), false, true));
        assert!(motion.opacity() < half);
        assert!(motion.advance(at(126), true, true));
        assert!(!motion.advance(at(330), true, true));
        assert_eq!(motion.opacity(), 1.);
        assert!(motion.advance(at(900), false, true));
        assert!(!motion.advance(at(1030), false, true));
        assert_eq!(motion.opacity(), 0.);
        assert!(!motion.advance(at(1050), true, false));
        assert_eq!(motion.opacity(), 1.);
        assert!(!motion.advance(at(1060), false, false));
        assert_eq!(motion.opacity(), 0.);
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn find_in_conversation_preserves_drafts_and_never_acts_as_send(cx: &mut gpui::TestAppContext) {
        use super::{runtime, ChatMessage, Instant, Launcher, Messenger};
        use gpui::{point, px, size, AppContext, Modifiers};
        let steam = (Store::Steam, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].id = steam.1;
            app.rt.messenger.requested = Some(steam);
            app
        });
        let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
        ui.simulate_resize(size(px(640.), px(440.)));
        chat.update(ui, |chat, cx| {
            chat.preview_rows = (0..35)
                .map(|i| ChatMessage {
                    steamid: steam.1,
                    timestamp: 100 + i,
                    ordinal: 1,
                    from_local: false,
                    message: if i == 2 || i == 30 {
                        "Invite".into()
                    } else {
                        "other".into()
                    },
                })
                .collect();
            cx.notify();
        });
        ui.simulate_keystrokes("d");
        ui.simulate_click(point(px(460.), px(71.)), Modifiers::default());
        ui.simulate_keystrokes("i n v");
        chat.read_with(ui, |me, _| {
            let find = me.find.as_ref().unwrap();
            assert_eq!(find.selected(), Some(30));
            assert_eq!(find.position(), (1, 2));
        });
        ui.simulate_keystrokes("enter");
        chat.read_with(ui, |me, _| {
            assert_eq!(me.find.as_ref().unwrap().selected(), Some(2));
            assert!(me.thread.scroll.logical_scroll_top().item_ix <= 3);
            assert!(me.hint.is_none());
            assert_eq!(me.drafts[&steam].text, "d");
        });
        ui.simulate_keystrokes("down escape");
        ui.simulate_keystrokes("x f3 v");
        chat.read_with(ui, |me, _| {
            assert_eq!(me.find.as_ref().unwrap().editor.text, "v");
            assert_eq!(me.drafts[&steam].text, "dx");
        });
        owner.update(ui, |app, cx| {
            app.rt.steam.generation += 1;
            cx.notify();
        });
        chat.update(ui, |chat, cx| {
            chat.validate(owner.read(cx));
            assert!(chat.find.is_none());
            assert!(chat.thread.rows.is_empty() && chat.drafts.is_empty());
            assert!(owner.read(cx).rt.messenger.pending.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_find_stays_in_its_dialog_and_reselect_keeps_loaded_pages(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{epic::History, runtime, Instant, Launcher, Messenger};
        use gpui::{point, px, size, AppContext, Modifiers};
        let peer = (Store::Epic, 45);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.snapshot = Some("messenger-epic".into());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[1].id = peer.1;
            app.rt.messenger.requested = Some(peer);
            app
        });
        let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
        ui.simulate_resize(size(px(640.), px(440.)));
        ui.simulate_keystrokes("f3");
        chat.update(ui, |me, cx| {
            // Opening search is never a request to read a private Epic chat.
            assert!(me.find.is_none() && me.epic.is_none());
            me.epic = Some(History::preview_more(&me.thread, true));
            me.drafts.get_mut(&peer).unwrap().text = "Черновик".into();
            cx.notify();
        });
        ui.simulate_click(point(px(460.), px(71.)), Modifiers::default());
        ui.simulate_keystrokes("f o r t enter");
        chat.update(ui, |me, cx| {
            let find = me.find.as_ref().unwrap();
            assert_eq!(find.selected(), Some(0));
            assert_eq!(find.position(), (1, 1));
            assert_eq!(me.drafts[&peer].text, "Черновик");
            let before = me.revision;
            me.choose(peer, cx);
            assert_eq!(me.revision, before);
            assert!(me.find.is_none());
            assert_eq!(me.epic.as_ref().unwrap().more(), Some(true));
            assert_eq!(me.thread.scroll.item_count(), 6);
            assert_eq!(me.drafts[&peer].text, "Черновик");
        });
        ui.simulate_keystrokes("f3 f o");
        chat.read_with(ui, |me, _| {
            assert_eq!(me.find.as_ref().unwrap().position(), (1, 1))
        });
        owner.update(ui, |app, cx| {
            app.rt.egs.generation += 1;
            cx.notify();
        });
        chat.update(ui, |me, cx| {
            me.validate(owner.read(cx));
            assert!(me.epic.is_none() && me.find.is_none());
            assert!(!me.drafts.contains_key(&peer));
            assert!(owner.read(cx).rt.messenger.pending.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn profile_button_opens_steam_in_dash_and_keeps_chat_and_scroll(cx: &mut gpui::TestAppContext) {
        use super::{runtime, Instant, Launcher, Messenger, D, P};
        use gpui::{point, px, size, AppContext, Modifiers};

        let steam = (Store::Steam, 76561197960265772);
        let epic = (Store::Epic, steam.1);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.steam.id = Some(steam.1 + 1);
            app.rt.contacts[0].id = steam.1;
            app.rt.contacts[1].id = epic.1;
            app.rt.contacts[1].linked_steam = Some(steam.1);
            app.rt.messenger.requested = Some(steam);
            app.popup = D::Friend(0);
            app
        });
        let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
        ui.simulate_resize(size(px(640.), px(440.)));
        ui.simulate_keystrokes("d");
        ui.simulate_click(point(px(565.), px(71.)), Modifiers::default());
        owner.update(ui, |app, _| {
            assert!(app.page == P::Showcase && app.popup == D::None);
            assert_eq!(app.profile_id(), Some(steam.1));
            assert_eq!(app.history.len(), 1);
            app.scroll = 339.;
            app.rt.contacts.swap(0, 1);
        });
        chat.update(ui, |me, cx| {
            assert_eq!(me.selected, Some(steam));
            assert_eq!(me.drafts[&steam].text, "d");
            me.profile(steam, cx);
            me.choose(epic, cx);
            me.profile(epic, cx);
            assert_eq!(me.drafts[&steam].text, "d");
        });
        owner.update(ui, |app, _| {
            assert!(matches!(app.page, P::EpicFriend(_)) && app.popup == D::None);
            assert_eq!(app.epic_friend_index(), Some(0));
            app.go_back();
            assert!(app.page == P::Showcase && app.profile_id() == Some(steam.1));
            assert_eq!(app.scroll, 339.);
            assert_eq!(app.history.len(), 1);
            assert!(app.rt.opened.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn profile_button_unwinds_the_same_friends_album_and_shelf(cx: &mut gpui::TestAppContext) {
        use super::{runtime, Instant, Launcher, Messenger, P};
        use gpui::AppContext;
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.demo = true;
            app.profile_preview();
            app.friend_profile_preview();
            app.rt.messenger.requested = Some(app.peer(0));
            app
        });
        let chat = cx.new(|cx| Messenger::build(owner.clone(), cx));
        let (peer, visits) = owner.update(cx, |app, _| {
            app.snapshot = Some("profile-photo".into());
            app.preview_profile_gallery();
            assert!(app.profile_gallery().unwrap().selected.is_some());
            app.scroll = 330.;
            (app.peer(0), app.history.len())
        });
        chat.update(cx, |me, cx| {
            me.validate(owner.read(cx));
            me.choose(peer, cx);
            me.profile(peer, cx);
        });
        owner.update(cx, |app, cx| {
            assert!(app.profile_gallery().is_none());
            assert_eq!(app.scroll, 0.);
            app.scroll = 221.;
            app.open_profile_shelf(peer.1, crate::profile::shelves::Kind::Badges, cx);
            assert!(app.profile_shelf().is_some());
            app.scroll = 471.;
        });
        chat.update(cx, |me, cx| me.profile(peer, cx));
        owner.read_with(cx, |app, _| {
            assert!(app.page == P::Showcase && app.profile_shelf().is_none());
            assert_eq!(app.scroll, 221.);
            assert_eq!(app.history.len(), visits);
            assert!(app.rt.opened.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn chat_profile_rejects_stale_contacts_and_protects_launcher_edits(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{runtime, Instant, Launcher, Messenger, D, P};
        use gpui::AppContext;
        let peer = (Store::Steam, 76561197960265772);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.steam.id = Some(peer.1 + 1);
            app.rt.contacts[0].id = peer.1;
            app
        });
        let chat = cx.new(|cx| Messenger::build(owner.clone(), cx));
        chat.update(cx, |me, cx| {
            me.validate(owner.read(cx));
            me.profile(peer, cx); // no longer selected
            me.choose(peer, cx);
            owner.update(cx, |app, _| app.popup = D::SteamMini);
            me.profile(peer, cx);
            owner.update(cx, |app, _| {
                assert!(app.popup == D::SteamMini);
                app.popup = D::None;
                app.rt.decorations.editing = true;
            });
            me.profile(peer, cx);
            owner.update(cx, |app, _| {
                assert!(app.rt.decorations.editing);
                app.rt.decorations.editing = false;
                app.preview_agreement("agreement-loading");
            });
            me.profile(peer, cx);
            owner.update(cx, |app, _| {
                assert!(app.agreement.take().is_some());
                app.rt.contacts.remove(0);
            });
            me.profile(peer, cx);
            owner.update(cx, |app, _| {
                app.rt.contacts = runtime::Runtime::preview().contacts;
                app.rt.contacts[0].id = peer.1;
                app.rt.steam.generation += 1;
            });
            me.profile(peer, cx);
            owner.update(cx, |app, _| {
                app.rt.steam.generation -= 1;
                app.demo = false;
                app.rt.user = peer.1 + 1;
                app.rt.profile_key = app.rt.user;
            });
            me.profile(peer, cx); // cached contact only, no current Steam roster
        });
        owner.read_with(cx, |app, _| {
            assert!(app.page == P::Home && app.popup == D::None);
            assert!(app.history.is_empty() && app.rt.opened.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn favorites_keep_unread_first_and_separate_the_two_rosters(cx: &mut gpui::TestAppContext) {
        use super::{runtime, Instant, Launcher};
        use gpui::AppContext;
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, _| {
            a.rt = runtime::Runtime::preview();
            a.rt.contacts.truncate(5);
            for (i, person) in a.rt.contacts.iter_mut().enumerate() {
                person.id = [41, 41, 42, 43, 44][i];
                person.name = format!("Friend {i}");
                person.store = if i == 1 { Store::Epic } else { Store::Steam };
            }
            a.preview_friend_stars(&[1, 2]);
            a.rt.messenger
                .recent
                .extend([(41, 95), (42, 75), (43, 90), (44, 80)]);
            assert_eq!(a.conversations(""), [2, 1, 0, 3, 4]);
            a.rt.messenger.incoming(Store::Steam, 43);
            assert_eq!(a.conversations(""), [3, 2, 1, 0, 4]);
            a.rt.messenger.incoming(Store::Epic, 41);
            assert_eq!(a.conversations(""), [1, 3, 2, 0, 4]);
            assert_eq!(a.conversations("steam friend"), [3, 2, 0, 4]);
            assert_eq!(a.conversations("FRIEND epic"), [1]);
            assert_eq!(a.rt.messenger.total_unread(), 2);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn favorite_header_keeps_the_open_thread_and_draft(cx: &mut gpui::TestAppContext) {
        use super::{runtime, Instant, Launcher, Messenger};
        use gpui::{point, px, size, AppContext, Modifiers};

        for (i, store, x) in [(0, Store::Steam, 416.), (1, Store::Epic, 462.)] {
            let peer = (store, 41);
            let owner = cx.new(|cx| {
                let mut a = Launcher::new(cx.focus_handle(), Instant::now());
                a.rt = runtime::Runtime::preview();
                a.rt.contacts[0].id = 41;
                a.rt.contacts[1].id = 41;
                a.rt.messenger.requested = Some(peer);
                a
            });
            let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
            ui.simulate_resize(size(px(640.), px(440.)));
            let revision = chat.update(ui, |me, cx| {
                me.drafts.get_mut(&peer).unwrap().text = "черновик".into();
                if store == Store::Steam {
                    me.begin_find();
                }
                cx.notify();
                me.revision
            });
            ui.run_until_parked();
            for saved in [true, false] {
                ui.simulate_click(point(px(x), px(71.)), Modifiers::default());
                ui.run_until_parked();
                owner.read_with(ui, |a, _| {
                    assert_eq!(a.friend_starred(i), saved);
                    assert!(!a.friend_starred(1 - i));
                    assert!(a.rt.opened.is_empty() && a.rt.messenger.pending.is_empty());
                });
                chat.read_with(ui, |me, _| {
                    assert_eq!(me.revision, revision);
                    assert_eq!(me.selected, Some(peer));
                    assert_eq!(me.drafts[&peer].text, "черновик");
                    assert_eq!(me.find.is_some(), store == Store::Steam);
                    assert!(me.voice.is_none());
                });
            }
        }
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn voice_requires_a_current_steam_friend_and_explicit_web_click(cx: &mut gpui::TestAppContext) {
        use super::{runtime, Instant, Launcher, Messenger};
        use gpui::{point, px, size, AppContext, Modifiers};

        let steam = (Store::Steam, 41);
        let epic = (Store::Epic, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].id = steam.1;
            app.rt.contacts[0].name = "Саша".into();
            app.rt.contacts[1].id = epic.1;
            app.rt.messenger.requested = Some(steam);
            app
        });
        let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
        ui.simulate_resize(size(px(640.), px(440.)));
        ui.simulate_keystrokes("x");
        ui.simulate_click(point(px(505.), px(71.)), Modifiers::default());
        ui.simulate_click(point(px(533.), px(172.)), Modifiers::default());
        // The native button is inert in tests and must never fall back to a
        // different Steam account in the browser on its own.
        ui.simulate_click(point(px(431.), px(268.)), Modifiers::default());
        chat.update(ui, |me, cx| {
            assert!(me.voice.is_some_and(|p| p.copied && p.peer == steam));
            assert!(me.call.is_none());
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("Саша"));
        });
        ui.simulate_keystrokes("enter escape");
        chat.read_with(ui, |me, _| {
            assert!(me.voice.is_none());
            assert_eq!(me.drafts[&steam].text, "x");
        });
        owner.read_with(ui, |app, _| assert!(app.rt.opened.is_empty()));
        ui.simulate_resize(size(px(940.), px(682.)));
        ui.simulate_click(point(px(753.), px(71.)), Modifiers::default());
        ui.simulate_click(point(px(842.), px(329.)), Modifiers::default());
        chat.update(ui, |me, cx| {
            assert!(me.voice.is_none());
            assert_eq!(me.drafts[&steam].text, "x");
            me.open_web_chat(steam, cx);
            me.show_voice(steam, cx);
            owner.update(cx, |app, _| app.rt.steam.generation += 1);
            me.open_web_chat(steam, cx);
            me.validate(owner.read(cx));
            assert!(me.voice.is_none());
            me.choose(epic, cx);
            me.show_voice(epic, cx);
            assert!(me.voice.is_none());
        });
        owner.read_with(ui, |app, _| {
            assert_eq!(app.rt.opened, ["https://steamcommunity.com/chat/"]);
            assert!(app.rt.messenger.pending.is_empty());
        });
    }

    #[test]
    fn indexed_and_live_unread_overlap_without_losing_same_second_replies() {
        let mut state = State::default();
        state.sessions(vec![(42, 30, 1)]);
        assert!(state.incoming_steam(42, (30, 1)));
        assert!(!state.incoming_steam(42, (30, 1)));
        assert_eq!(state.unread(Store::Steam, 42), 1);
        assert!(state.incoming_steam(42, (30, 2)));
        assert!(!state.incoming_steam(42, (30, 2)));
        assert_eq!(state.unread(Store::Steam, 42), 2);
        assert!(state.incoming_steam(42, (31, 1)));
    }

    #[test]
    fn unread_and_acknowledgements_are_scoped_to_service_account_and_request() {
        let mut state = State::default();
        let key = (Store::Steam, 42);
        state.incoming(Store::Steam, 42);
        state.incoming(Store::Steam, 42);
        state.incoming(Store::Epic, 42);
        assert_eq!(state.total_unread(), 3);
        let token = state.begin_send(key, (7, 3), "тест".into());
        state.finish_send(key, (7, 4), token, Ok(()));
        state.finish_send((Store::Epic, 42), (7, 3), token, Ok(()));
        state.finish_send(key, (7, 3), token + 1, Ok(()));
        assert!(state.pending.contains_key(&key));
        state.finish_send(key, (7, 3), token, Err(SocialError::Rejected(15)));
        assert!(state.pending[&key].error.is_some());
        let next = state.begin_send(key, (7, 3), "ещё".into());
        state.finish_send(key, (7, 3), token, Ok(()));
        assert_eq!(state.pending[&key].body, "ещё");
        state.finish_send(key, (7, 3), next, Ok(()));
        assert!(!state.pending.contains_key(&key));
        state.reset(Store::Steam);
        assert_eq!(state.unread(Store::Steam, 42), 0);
        assert_eq!(state.total_unread(), 1);
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn inbox_waits_for_a_selection_and_unfriending_clears_only_the_steam_peer(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{runtime, HashSet, Instant, Launcher};
        use gpui::AppContext;
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].id = 41;
            app.rt.contacts[1].id = 41;
            app.rt.messenger.incoming_steam(41, (30, 2));
            app
        });
        owner.update(cx, |app, cx| app.open_messenger(Store::Steam, 0, cx));
        cx.run_until_parked();
        let handle = owner.read_with(cx, |app, _| app.rt.messenger.window.unwrap());
        let chat = handle.entity(cx).unwrap();
        let steam = (Store::Steam, 41);
        let epic = (Store::Epic, 41);
        chat.update(cx, |chat, cx| {
            assert!(chat.selected.is_none());
            for peer in [steam, epic] {
                chat.select(Some(peer), owner.read(cx));
                chat.drafts.get_mut(&peer).unwrap().text = "draft".into();
            }
        });
        owner.update(cx, |app, cx| {
            let state = &mut app.rt.messenger;
            assert_eq!(state.unread(Store::Steam, 41), 1);
            state.incoming(Store::Epic, 41);
            state.incoming_steam(42, (60, 2));
            state.requested = Some(steam);
            state.begin_send(steam, (7, 3), "pending".into());
            state.recent.insert(41, 30);
            state.read_until.insert(
                41,
                super::history::SteamRead {
                    received: (33, 3),
                    activity: 33,
                },
            );
            assert!(!state.incoming_steam(41, (33, 2)));
            state.retain_friends(&HashSet::from([42]), cx);
            assert_eq!(state.unread(Store::Steam, 41), 0);
            assert_eq!(state.unread(Store::Steam, 42), 1);
            assert_eq!(state.unread(Store::Epic, 41), 1);
            assert!(state.requested.is_none() && state.pending.is_empty());
            assert!(state.read_until.is_empty() && state.recent.is_empty());
            assert!(!state.live_stamps.contains_key(&41));
        });
        chat.read_with(cx, |chat, _| {
            assert!(!chat.drafts.contains_key(&steam));
            assert_eq!(chat.drafts[&epic].text, "draft");
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn account_reset_cancels_the_queued_operation(cx: &mut gpui::TestAppContext) {
        use std::{cell::Cell, rc::Rc};

        let mut state = State::default();
        let peer = (Store::Steam, 42);
        state.begin_send(peer, (7, 3), "тест".into());
        let started = Rc::new(Cell::new(false));
        let marker = started.clone();
        state.pending.get_mut(&peer).unwrap().task =
            Some(cx.spawn(move |_| async move { marker.set(true) }));
        state.reset(Store::Steam);
        cx.run_until_parked();
        assert!(state.pending.is_empty());
        assert!(!started.get());
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn linked_dialog_requires_an_explicit_link_and_keeps_drafts_separate(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{runtime, Instant, Launcher, Messenger};
        use gpui::AppContext;
        let steam = (Store::Steam, 76561197960265772);
        let epic = (Store::Epic, 411);
        let owner = cx.new(|cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.rt = runtime::Runtime::preview();
            a.rt.contacts[0].id = steam.1;
            a.rt.contacts[1].id = epic.1;
            a.rt.contacts[1].name = a.rt.contacts[0].name.clone();
            a
        });
        let chat = cx.new(|cx| Messenger::build(owner.clone(), cx));
        owner.update(cx, |app, _| {
            assert!(app.linked_conversation(epic).is_none());
            app.rt.contacts[1].linked_steam = Some(steam.1);
            assert_eq!(app.linked_conversation(epic), Some(steam));
        });
        chat.update(cx, |m, cx| {
            m.validate(owner.read(cx));
            m.select(Some(epic), owner.read(cx));
            m.drafts.get_mut(&epic).unwrap().text = "Для Epic".into();
            m.open_linked_chat(epic, steam, cx);
            assert_eq!(m.selected, Some(steam));
            assert_eq!(m.drafts[&epic].text, "Для Epic");
            assert!(m.drafts[&steam].text.is_empty());
            m.select(Some(epic), owner.read(cx));
        });
        owner.update(cx, |app, _| app.rt.contacts[1].linked_steam = None);
        chat.update(cx, |m, cx| {
            m.open_linked_chat(epic, steam, cx);
            assert_eq!(m.selected, Some(epic));
            assert!(owner.read(cx).rt.messenger.pending.is_empty());
        });
    }
    #[cfg(feature = "previews")]
    #[gpui::test]
    fn reuses_window_and_preserves_only_the_current_accounts_drafts(cx: &mut gpui::TestAppContext) {
        use super::{runtime, Instant, Launcher};
        use gpui::{AppContext, ClipboardItem};

        let app = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].id = 41;
            app.rt.contacts[1].id = 41;
            app.rt.contacts[1].name = "Cloud".into();
            app
        });
        let steam = (Store::Steam, 41);
        let epic = (Store::Epic, 41);
        app.update(cx, |app, cx| app.open_messenger(steam.0, steam.1, cx));
        cx.run_until_parked();
        let handle = app.read_with(cx, |app, _| app.rt.messenger.window.unwrap());
        assert!(!app.read_with(cx, |app, cx| app.rt.messenger.has_unsent_messages(cx)));
        let chat = handle.entity(cx).unwrap();
        cx.simulate_keystrokes(handle.into(), "space shift-enter");
        chat.read_with(cx, |chat, _| assert_eq!(chat.drafts[&steam].text, " \n"));
        assert!(!app.read_with(cx, |app, cx| app.rt.messenger.has_unsent_messages(cx)));
        cx.write_to_clipboard(ClipboardItem::new_string("Привет 🙂".into()));
        cx.simulate_keystrokes(handle.into(), "ctrl-a ctrl-v shift-enter x enter");
        // No live transport. Enter must leave the unsent draft intact.
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.drafts[&steam].text, "Привет 🙂\nx")
        });
        cx.simulate_keystrokes(handle.into(), "ctrl-f c l o u d enter");
        assert!(app.read_with(cx, |app, cx| app.rt.messenger.has_unsent_messages(cx)));
        let revision = chat.read_with(cx, |chat, _| {
            assert_eq!(chat.selected, Some(epic));
            assert!(!chat.searching);
            chat.revision
        });
        app.update(cx, |app, cx| app.open_messenger(epic.0, epic.1, cx));
        cx.simulate_keystrokes(handle.into(), "a b c enter");
        app.read_with(cx, |app, _| {
            assert_eq!(app.rt.messenger.window, Some(handle));
            assert!(app.rt.messenger.pending.is_empty());
            assert!(app.rt.steam.messages.is_empty());
        });
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.selected, Some(epic));
            assert_eq!(chat.revision, revision);
            assert_eq!(chat.drafts[&epic].text, "abc");
            assert_eq!(chat.drafts[&steam].text, "Привет 🙂\nx");
        });
        app.update(cx, |app, cx| {
            app.rt.steam.generation += 1;
            app.rt.contacts.swap(0, 1);
            cx.notify();
        });
        cx.run_until_parked();
        chat.read_with(cx, |chat, _| {
            assert!(!chat.drafts.contains_key(&steam));
            assert_eq!(chat.selected, Some(epic));
            assert_eq!(chat.drafts[&epic].text, "abc");
        });
        handle
            .update(cx, |chat, w, cx| {
                use crate::gamepad::Button as Pad;
                for button in [
                    Pad::A,
                    Pad::A,
                    Pad::Y,
                    Pad::LB,
                    Pad::RB,
                    Pad::A,
                    Pad::RT,
                    Pad::B,
                ] {
                    chat.pad_input(button, w, cx);
                }
                assert_eq!(chat.drafts[&epic].text, "abcй Q\n");
                assert!(!chat.pad.typing);
            })
            .unwrap();
        app.read_with(cx, |app, _| {
            assert!(app.rt.messenger.pending.is_empty());
            assert!(app.rt.steam.messages.is_empty());
        });
    }
}
