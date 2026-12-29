//! Steam delivery and receipts stay with the launcher. Epic history belongs
//! to the open conversation and is dropped when the user leaves it.
use super::*;
use crate::accounts::epic_chat::MAX_CHARS;
use crate::messenger::epic::{self, Surface as _};
use crate::messenger::{Editor, Thread};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

pub(super) mod lobby;

const LIMIT: usize = 512;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub peer: (Store, u64),
    pub slot: usize,
    profile: u64,
    user: u64,
    steam: Option<u64>,
    generation: u64,
    epic: Option<String>,
    demo_name: Option<String>,
}

impl Target {
    pub fn new(app: &Launcher, slot: usize) -> Self {
        let peer = app.peer(slot);
        let epic = peer.0 == Store::Epic;
        Self {
            peer,
            slot,
            profile: app.rt.profile_key,
            user: app.rt.user,
            steam: app.rt.steam.id,
            generation: if epic {
                app.rt.egs.generation
            } else {
                app.rt.steam.generation
            },
            epic: epic.then(|| app.rt.egs.id.clone()),
            // Fixtures can have only a positional ID. Never reuse their slot
            // for a different demo contact or a signed-in account.
            demo_name: app.demo.then(|| app.rt.contacts[slot].name.clone()),
        }
    }

    pub(super) fn current(&self, app: &Launcher) -> bool {
        self.peer.1 != 0
            && self.peer.0 != Store::Local
            && app.rt.contacts.get(self.slot).is_some()
            && *self == Self::new(app, self.slot)
    }

    pub(super) fn profile_action(&self, app: &Launcher) -> Option<A> {
        self.current(app).then(|| {
            A::Ui(Cmd::Social(app.friend_action(
                self.slot,
                crate::social_actions::FriendRoute::Profile,
            )))
        })
    }
}

#[derive(Default)]
pub(super) struct Draft {
    pub editor: Editor,
    pub others: VecDeque<Editor>,
}

// GameTime releases this map on session end. No chat text is written to disk.
#[derive(Clone, Default)]
pub(super) struct Drafts(Rc<RefCell<HashMap<(Store, u64), (Target, Draft)>>>);

#[derive(Default)]
pub(super) struct Chat {
    pub dialog: Option<Dialog>,
    saved: Drafts,
    recent: VecDeque<Target>,
    ticket: u64,
}

impl Chat {
    pub fn new(saved: Drafts) -> Self {
        Self {
            saved,
            recent: VecDeque::new(),
            dialog: None,
            ticket: 0,
        }
    }

    fn open(&mut self, target: Target) {
        self.close();
        self.ticket = self.ticket.wrapping_add(1);
        let draft = self
            .saved
            .0
            .borrow_mut()
            .remove(&target.peer)
            .and_then(|(mut old, draft)| {
                // A saved draft follows its original peer, never its position.
                old.slot = target.slot;
                (old == target).then_some(draft)
            })
            .unwrap_or_default();
        self.dialog = Some(Dialog {
            ticket: self.ticket,
            target,
            draft,
            invite: lobby::State::Idle,
            call_prompt: None,
            invite_request: None,
            steam_session: None,
            thread: Thread::default(),
            shortcuts: OnceCell::new(),
            epic: None,
            page: None,
            hint: None,
            revision: 0,
            shown: false,
        });
    }

    // Reconcile on a roster refresh only, never on a click. A stale click
    // cannot select a new occupant of a slot. Keep the dialog (including its
    // scroll, history and draft) only for one unambiguous account + service ID.
    pub(super) fn rebind(&mut self, app: &Launcher) {
        let Some(d) = self.dialog.as_mut() else {
            return;
        };
        let old = &d.target;
        if app
            .rt
            .contacts
            .get(old.slot)
            .is_some_and(|_| app.peer(old.slot) == old.peer)
        {
            return;
        }
        let mut matches = (0..app.rt.contacts.len()).filter(|&i| app.peer(i) == old.peer);
        let Some(slot) = matches.next() else { return };
        if matches.next().is_some() || app.rt.contacts[slot].id == 0 {
            return;
        }
        let mut candidate = old.clone();
        candidate.slot = slot;
        if candidate.current(app) {
            d.target = candidate;
        }
    }

    pub fn close(&mut self) {
        if let Some(dialog) = self.dialog.take() {
            self.recent.retain(|t| t.peer != dialog.target.peer);
            self.recent.push_front(dialog.target.clone());
            self.recent.truncate(6);
            let draft = dialog.draft;
            if !draft.editor.text.is_empty() || !draft.others.is_empty() {
                self.saved
                    .0
                    .borrow_mut()
                    .insert(dialog.target.peer, (dialog.target, draft));
            }
        }
    }

    pub fn shortcuts(&self, app: &Launcher, current: &Target) -> Vec<Target> {
        let mut targets = Vec::with_capacity(6);
        for target in self.recent.iter().cloned().chain(
            (0..app.rt.contacts.len())
                .filter(|&i| app.friend_starred(i))
                .map(|i| Target::new(app, i)),
        ) {
            if target.peer != current.peer
                && target.current(app)
                && !targets.iter().any(|t: &Target| t.peer == target.peer)
            {
                targets.push(target);
                if targets.len() == 6 {
                    break;
                }
            }
        }
        targets
    }

    pub fn has_draft(&self, target: &Target) -> bool {
        self.saved
            .0
            .borrow()
            .get(&target.peer)
            .is_some_and(|(saved, _)| {
                let mut original = saved.clone();
                original.slot = target.slot;
                original == *target
            })
    }
}

#[cfg(feature = "previews")]
pub(super) fn preview(app: &Launcher) -> Chat {
    let mut chat = Chat::default();
    if app.demo
        && matches!(
            app.snapshot.as_deref(),
            Some("overlay-epic-chat" | "overlay-epic-consent")
        )
    {
        if let Some(i) = app.rt.contacts.iter().position(|f| f.store == Store::Epic) {
            chat.open(Target::new(app, i));
            let d = chat.dialog.as_mut().unwrap();
            d.epic = Some(if app.snapshot.as_deref() == Some("overlay-epic-consent") {
                epic::History::preview_filtered(&d.thread)
            } else {
                epic::History::preview_more(&d.thread, false)
            });
        }
        return chat;
    }
    if app.demo
        && matches!(
            app.snapshot.as_deref(),
            Some("overlay-chat" | "overlay-invite" | "overlay-join")
        )
    {
        if let Some(i) = app.rt.contacts.iter().position(|f| f.store == Store::Steam) {
            chat.open(Target::new(app, i));
            let d = chat.dialog.as_mut().unwrap();
            let peer = d.target.peer.1;
            let now = library::now() as u32;
            let rows = [
                (false, "Жду у северного входа. У тебя есть аптечка?"),
                (true, "Есть две, поделюсь."),
                (false, "Отлично! Я тогда возьму дымовые гранаты."),
                (false, r#"[gameinvite appid="1808500"][/gameinvite]"#),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (from_local, text))| steam_cm_protocol::ChatMessage {
                steamid: peer,
                from_local,
                ordinal: 0,
                timestamp: now.saturating_sub((3 - i as u32) * 70),
                message: text.to_owned(),
            })
            .collect::<Vec<_>>();
            d.thread.merge(peer, &rows);
            if std::env::var("DASH_PREVIEW_CALL").as_deref() == Ok("confirm") {
                d.call_prompt = Some(Instant::now());
            }
            if app.snapshot.as_deref() == Some("overlay-invite") {
                d.invite = lobby::State::Example;
            }
            d.draft.editor.replace("Выдвигаюсь через минуту", LIMIT);
        }
    }
    chat
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.close();
    }
}

pub(super) struct Dialog {
    pub target: Target,
    pub ticket: u64,
    pub thread: Thread,
    pub(super) shortcuts: OnceCell<Vec<Target>>,
    pub epic: Option<epic::History>,
    pub draft: Draft,
    pub invite: lobby::State,
    pub call_prompt: Option<Instant>,
    // Dropping an obsolete chat cancels a send still waiting in the CM queue.
    invite_request: Option<Task<()>>,
    // Reconnects can retain the account's generation but replace the CM session.
    steam_session: Option<dash_cm::Social>,
    pub page: Option<Task<()>>,
    pub hint: Option<&'static str>,
    pub revision: u64,
    shown: bool,
}

impl Dialog {
    fn merge_live(&mut self, live: &[steam_cm_protocol::ChatMessage]) {
        // The common case is a contiguous, unchanged tail. Compare all
        // message keys, not only the newest, since a gap may have filled.
        let rows = &self.thread.rows;
        if rows.len() >= live.len()
            && rows[rows.len() - live.len()..]
                .iter()
                .zip(live)
                .all(|(a, b)| {
                    (a.steamid, a.timestamp, a.ordinal) == (b.steamid, b.timestamp, b.ordinal)
                })
        {
            return;
        }
        self.thread.merge(self.target.peer.1, live);
    }

    pub fn can_switch(&self) -> bool {
        self.call_prompt.is_none()
            && self.invite.can_check()
            && !self
                .epic
                .as_ref()
                .is_some_and(|h| matches!(h.status, epic::Status::Sending(_)))
    }

    pub(super) fn bound_to(&self, app: &Launcher) -> bool {
        self.target.current(app)
            && self.steam_session.as_ref().is_none_or(|api| {
                app.rt
                    .steam
                    .social
                    .as_ref()
                    .is_some_and(|s| s.same_session(api))
            })
            && self
                .epic
                .as_ref()
                .is_none_or(|h| h.current(app, Some(self.target.peer)))
    }

    pub fn epic_ready(&self) -> bool {
        self.epic.as_ref().is_some_and(epic::History::ready)
    }

    pub fn needs_filter(&self) -> bool {
        self.epic.as_ref().is_some_and(epic::History::needs_filter)
    }

    fn allow_request(&self, filtered: bool) -> bool {
        self.target.peer.0 == Store::Epic
            && filtered == self.needs_filter()
            && !self.epic.as_ref().is_some_and(epic::History::pending)
    }

    fn allow_earlier(&self, filtered: bool) -> bool {
        self.target.peer.0 == Store::Epic
            && self.epic.as_ref().and_then(epic::History::more) == Some(filtered)
    }

    fn change_draft(&mut self, next: Editor) {
        let old = std::mem::replace(&mut self.draft.editor, next);
        if !old.text.is_empty() {
            self.draft.others.push_back(old);
        }
        self.revision = self.revision.wrapping_add(1);
        self.shown = false;
    }

    fn restore(&mut self, text: &str) {
        let mut editor = Editor::default();
        if editor.replace(text, LIMIT) {
            self.change_draft(editor);
            self.hint = Some("Текст возвращён. Проверьте историю перед отправкой.");
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    Back,
    Window,
    Call,
    ConfirmCall(Instant),
    CancelCall(Instant),
    Lobby(lobby::Action),
    Older,
    EpicHistory { filtered: bool },
    EpicEarlier { filtered: bool },
    Tail,
    Place(Pixels, bool),
    Send(u64),
    Restore,
    Swap,
    RetryRead,
}

impl epic::Surface for Panel {
    fn epic_apply(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Launcher, &mut Cx)) {
        self.owner.update(cx, f);
    }

    fn epic_focused(&self, w: &Window, cx: &Context<Self>) -> bool {
        let Some(d) = &self.chat.dialog else {
            return false;
        };
        if d.target.peer.0 != Store::Epic || !d.shown || self.pad.modal() {
            return false;
        }
        let app = self.owner.read(cx);
        app.incoming_alert().is_none()
            && self.chat_focused(w, app)
            && self.chat_session(app)
            && d.bound_to(app)
    }

    fn epic_target<'a>(
        &'a self,
        cx: &'a Context<Self>,
    ) -> Option<(&'a Launcher, (Store, u64), u64)> {
        let app = self.owner.read(cx);
        let d = self.current_chat(app)?;
        (d.target.peer.0 == Store::Epic).then_some((app, d.target.peer, d.ticket))
    }

    fn epic_parts(&mut self) -> Option<epic::Parts<'_>> {
        let d = self
            .chat
            .dialog
            .as_mut()
            .filter(|d| d.target.peer.0 == Store::Epic)?;
        Some(epic::Parts {
            history: &mut d.epic,
            thread: &d.thread,
            draft: Some(&mut d.draft.editor),
            hint: &mut d.hint,
        })
    }
}

impl Panel {
    pub(super) fn watch_epic_chat(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.epic_focused(w, cx) {
            self.epic_watch(w, cx);
        } else if let Some(history) = self.chat.dialog.as_mut().and_then(|d| d.epic.as_mut()) {
            // A visible GPUI window can be behind the game. Stop polling but
            // keep the open conversation, its draft and any explicit send.
            history.pause_refresh();
        }
    }

    fn chat_session(&self, app: &Launcher) -> bool {
        let friends_open = if self.workspace.active {
            self.workspace.is_open(workspace::Win::Friends)
        } else {
            self.tab == Tab::Friends && !self.reading.open
        };
        if !friends_open || self.session.game(app).is_none() {
            return false;
        }
        #[cfg(feature = "previews")]
        if app.demo
            && matches!(
                app.snapshot.as_deref(),
                Some(
                    "overlay-chat"
                        | "overlay-invite"
                        | "overlay-join"
                        | "overlay-epic-chat"
                        | "overlay-epic-consent"
                )
            )
        {
            return true;
        }
        (app.demo || self.game.visible()) && clock::attached(app, &self.session, self.game)
    }

    pub(super) fn chat_in_front(&self) -> bool {
        if self.workspace.active {
            self.workspace.top() == Some(workspace::Win::Friends)
                && self.workspace.closing_overlay.is_none()
        } else {
            self.tab == Tab::Friends && !self.album.open() && !self.reading.open
        }
    }

    fn chat_focused(&self, window: &Window, app: &Launcher) -> bool {
        self.chat_in_front()
            && self.focus.is_focused(window)
            && (app.demo
                || (window.is_window_active()
                    && window.visibility().is_visible()
                    && Surface::of(window).is_some_and(Surface::focused)))
    }

    fn current_chat(&self, app: &Launcher) -> Option<&Dialog> {
        self.chat
            .dialog
            .as_ref()
            .filter(|d| self.chat_session(app) && d.bound_to(app))
    }

    pub(crate) fn read_thread_mut(&mut self) -> Option<&mut Thread> {
        let dialog = self.chat.dialog.as_mut()?;
        (dialog.target.peer.0 == Store::Steam).then_some(&mut dialog.thread)
    }

    pub(crate) fn read_dialog(
        &self,
        w: &Window,
        cx: &Context<Self>,
    ) -> Option<(&Thread, (Store, u64), u64)> {
        let dialog = self.chat.dialog.as_ref()?;
        let peer = dialog.target.peer;
        let app = self.owner.read(cx);
        if peer.0 != Store::Steam
            || app.demo
            || !dialog.shown
            || self.pad.modal()
            || dialog.call_prompt.is_some()
            || app.rt.messenger.unread(peer.0, peer.1) == 0
            || app.incoming_alert().is_some()
            || !self.chat_focused(w, app)
            || !self.chat_session(app)
            || !dialog.bound_to(app)
        {
            return None;
        }
        Some((&dialog.thread, dialog.target.peer, dialog.ticket))
    }

    pub(super) fn prepare_chat(&mut self, cx: &mut Context<Self>) {
        if self.chat.dialog.is_none() {
            return;
        }
        let app = self.owner.read(cx);
        self.chat.rebind(app);
        if self.current_chat(app).is_none() {
            self.chat.close();
            return;
        }
        self.update_invitation(app);
        let ready = self.chat_in_front() && app.incoming_alert().is_none();
        let mut should_load = false;
        if let Some(dialog) = &mut self.chat.dialog {
            if !ready
                || dialog
                    .call_prompt
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(30))
            {
                dialog.call_prompt = None;
            }
            let peer = dialog.target.peer;
            if peer.0 == Store::Steam {
                dialog.merge_live(app.history(peer));
                if !dialog.thread.loaded
                    && dialog.page.is_none()
                    && dialog.thread.error.is_none()
                    && app.can_message(peer)
                {
                    should_load = true;
                }
            }
            dialog.shown = true;
        }
        if should_load {
            self.load_chat(cx);
        }
    }

    fn open_window_chat(&self, target: &Target, cx: &mut Context<Self>) {
        self.owner.update(cx, |app, cx| {
            if target.current(app) && self.chat_session(app) {
                app.open_messenger(target.peer.0, target.peer.1, cx);
            }
        });
    }

    pub(super) fn can_act_on_friend(&self, app: &Launcher, target: &Target, w: &Window) -> bool {
        self.chat.dialog.is_none()
            && (!self.album.open() || self.workspace.active)
            && self.chat_session(app)
            && self.chat_focused(w, app)
            && target.current(app)
    }

    pub(super) fn open_unread(
        &mut self,
        target: &Target,
        single: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.tab;
        let was_open = self.workspace.is_open(workspace::Win::Friends);
        self.tab = Tab::Friends;
        if self.workspace.active {
            self.workspace.open_and_focus(workspace::Win::Friends);
        }
        if !self.can_act_on_friend(self.owner.read(cx), target, w) {
            self.tab = previous;
            if self.workspace.active && !was_open {
                self.workspace.close(workspace::Win::Friends);
            }
            return;
        }
        if single {
            self.open_chat(target, w, cx);
        } else {
            self.friends.unread_only = true;
            cx.notify();
        }
    }

    pub(super) fn open_chat(&mut self, target: &Target, w: &Window, cx: &mut Context<Self>) {
        if self.workspace.active {
            self.tab = Tab::Friends;
            self.workspace.open_and_focus(workspace::Win::Friends);
        }
        let app = self.owner.read(cx);
        if !self.can_act_on_friend(app, target, w) {
            return;
        }
        self.chat.open(target.clone());
        if target.peer.0 == Store::Steam {
            if let Some(dialog) = &mut self.chat.dialog {
                dialog.steam_session = app.rt.steam.social.clone();
            }
            self.refresh_friend_lobby(app);
            self.load_chat(cx);
        } else if let Some(dialog) = &mut self.chat.dialog {
            // An unfiltered inbox can seed the first frame. The shared watcher
            // requests missing history only once the dialog is actually shown.
            dialog.epic = epic::History::from_alert(app, target.peer, &dialog.thread);
        }
        cx.notify();
    }

    pub(super) fn switch_chat(
        &mut self,
        ticket: u64,
        next: &Target,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let app = self.owner.read(cx);
        if !self.chat_focused(w, app)
            || !next.current(app)
            || !self.current_chat(app).is_some_and(|d| {
                d.shown && d.ticket == ticket && d.target.peer != next.peer && d.can_switch()
            })
        {
            return;
        }
        self.chat.close();
        self.open_chat(next, w, cx);
    }

    fn current_page(&self, ticket: u64, cursor: Option<(u32, u32)>, cx: &Context<Self>) -> bool {
        let app = self.owner.read(cx);
        self.current_chat(app).is_some_and(|d| {
            d.ticket == ticket && d.thread.cursor == cursor && app.can_message(d.target.peer)
        })
    }

    fn load_chat(&mut self, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if app.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(dialog) = self
            .current_chat(app)
            .filter(|d| d.page.is_none() && app.can_message(d.target.peer))
        else {
            return;
        };
        let Some(api) = app.rt.steam.social.clone() else {
            return;
        };
        let (ticket, cursor) = (dialog.ticket, dialog.thread.cursor);
        let (user, peer) = (dialog.target.user, dialog.target.peer.1);
        let page = cx.spawn(async move |panel, cx| {
            let result = if matches!(
                panel.update(cx, |p, cx| p.current_page(ticket, cursor, cx)),
                Ok(true)
            ) {
                api.history(user, peer, cursor)
                    .await
                    .map(|(rows, more, _)| (rows, more))
            } else {
                Err(dash_cm::SocialError::Changed)
            };
            let _ = panel.update(cx, |p, cx| {
                let current = p.current_page(ticket, cursor, cx);
                if let Some(d) = p
                    .chat
                    .dialog
                    .as_mut()
                    .filter(|d| d.ticket == ticket && d.thread.cursor == cursor)
                {
                    d.page = None;
                    d.thread.complete(
                        peer,
                        if current {
                            result
                        } else {
                            Err(dash_cm::SocialError::Changed)
                        },
                    );
                    cx.notify();
                }
            });
        });
        if let Some(d) = &mut self.chat.dialog {
            d.page = Some(page);
        }
    }

    fn send_chat(&mut self, revision: u64, w: &Window, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        let Some(dialog) = self.current_chat(app) else {
            return;
        };
        let peer = dialog.target.peer;
        if !dialog.shown
            || dialog.call_prompt.is_some()
            || dialog.revision != revision
            || !self.chat_focused(w, app)
        {
            return;
        }
        if peer.0 == Store::Epic {
            if !dialog.epic_ready() || !epic::allowed_text(&dialog.draft.editor.text) {
                return;
            }
            if app.demo || cfg!(any(test, feature = "previews")) {
                if let Some(d) = &mut self.chat.dialog {
                    d.hint = Some("В демонстрации отправка отключена");
                }
            } else {
                self.epic_submit(cx);
            }
            return;
        }
        if app.pending_message(peer).is_some() {
            return;
        }
        let text = dialog.draft.editor.text.trim().to_owned();
        let hint = if text.is_empty() {
            Some("Сначала введите сообщение")
        } else if app.demo || cfg!(any(test, feature = "previews")) {
            Some("В демонстрации отправка отключена")
        } else if app.can_message(peer)
            && self
                .owner
                .update(cx, |app, cx| app.queue_message(peer, text, cx))
        {
            None
        } else {
            Some("Не отправлено. Проверьте подключение к Steam.")
        };
        if let Some(dialog) = &mut self.chat.dialog {
            dialog.hint = hint;
            if hint.is_none() {
                dialog.draft.editor = Editor::default();
                let next = dialog.draft.others.pop_front().unwrap_or_default();
                dialog.change_draft(next);
                dialog.thread.scroll.set_follow_mode(FollowMode::Tail);
            }
        }
    }

    pub(super) fn toggle_chat_notifications(
        &self,
        ticket: u64,
        target: &Target,
        change: crate::accounts::profiles::FriendMark,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.owner.update(cx, |app, cx| {
            if self.chat_focused(w, app)
                && self
                    .current_chat(app)
                    .is_some_and(|d| d.ticket == ticket && &d.target == target)
            {
                // The original action validates its owner, service and version.
                // Never reselect the friend or reset an in-progress reply.
                app.social_action(crate::social_actions::Action::Mute(change), cx);
            }
        });
    }

    pub(super) fn dialog_command(
        &mut self,
        ticket: u64,
        command: Command,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let app = self.owner.read(cx);
        let Some(dialog) = self.current_chat(app) else {
            self.chat.close();
            cx.notify();
            return;
        };
        if dialog.ticket != ticket || !self.chat_focused(w, app) {
            return;
        }
        let peer = dialog.target.peer;
        if let Some(started) = dialog.call_prompt {
            let confirm = match command {
                Command::ConfirmCall(t) if t == started => true,
                Command::CancelCall(t) if t == started => false,
                Command::Back => false,
                _ => return,
            };
            let can_call = confirm
                && dialog.shown
                && peer.0 == Store::Steam
                && started.elapsed() < Duration::from_secs(30)
                && app.incoming_alert().is_none()
                && app.overlay_steam_call(cx).is_none();
            let hint = if can_call {
                self.owner.update(cx, |app, cx| {
                    app.connect_overlay_call(peer, &self.session.uid, None, cx)
                        .err()
                })
            } else {
                None
            };
            if let Some(d) = self.chat.dialog.as_mut() {
                d.call_prompt = None;
                d.hint = hint;
            }
            cx.notify();
            return;
        }
        match command {
            Command::Window => {
                if app.desktop_call_blocks_chat(peer, cx) {
                    if let Some(d) = self.chat.dialog.as_mut() {
                        d.hint = Some("Сначала завершите звонок Steam");
                    }
                } else {
                    self.open_window_chat(&dialog.target, cx);
                }
            }
            Command::Call
                if peer.0 == Store::Steam
                    && dialog.shown
                    && dialog.invite.can_check()
                    && app.incoming_alert().is_none()
                    && app.overlay_steam_call(cx).is_none() =>
            {
                let available = app.demo || app.can_message(peer);
                if let Some(d) = self.chat.dialog.as_mut() {
                    if available {
                        d.call_prompt = Some(Instant::now());
                        d.hint = None;
                    } else {
                        d.hint = Some("Для звонка подключите Steam");
                    }
                }
            }
            Command::Call | Command::ConfirmCall(_) | Command::CancelCall(_) => return,
            Command::Back => self.back_from_chat(),
            Command::Lobby(action) => self.lobby_action(action, cx),
            Command::Send(revision) => self.send_chat(revision, w, cx),
            Command::Older if peer.0 == Store::Steam => self.load_chat(cx),
            Command::EpicHistory { filtered } if dialog.allow_request(filtered) => {
                // F5 and stale normal-load clicks must never imply consent.
                if !app.demo && !cfg!(any(test, feature = "previews")) {
                    self.epic_request(filtered, cx);
                }
            }
            Command::EpicEarlier { filtered } if dialog.allow_earlier(filtered) => {
                if !app.demo && !cfg!(any(test, feature = "previews")) {
                    self.epic_earlier(filtered, cx);
                }
            }
            Command::Tail => dialog.thread.scroll.set_follow_mode(FollowMode::Tail),
            Command::Restore if peer.0 == Store::Steam => {
                if let Some(text) = self
                    .owner
                    .update(cx, |app, _| app.take_failed_message(peer))
                {
                    if let Some(d) = &mut self.chat.dialog {
                        d.restore(&text);
                    }
                }
            }
            Command::Place(x, extend) => {
                if let Some(d) = &mut self.chat.dialog {
                    d.draft.editor.place(x, extend);
                }
            }
            Command::Swap if peer.0 == Store::Steam => {
                if let Some(d) = &mut self.chat.dialog {
                    if let Some(other) = d.draft.others.pop_front() {
                        d.change_draft(other);
                        d.hint = None;
                    }
                }
            }
            Command::RetryRead if peer.0 == Store::Steam => {
                if let Some(d) = &mut self.chat.dialog {
                    d.thread.cancel_read();
                }
            }
            Command::Older
            | Command::Restore
            | Command::Swap
            | Command::RetryRead
            | Command::EpicEarlier { .. }
            | Command::EpicHistory { .. } => return,
        }
        cx.notify();
    }

    pub(super) fn chat_key(&mut self, event: &KeyDownEvent, w: &Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let app = self.owner.read(cx);
        let Some(dialog) = self.current_chat(app) else {
            self.chat.close();
            cx.notify();
            return;
        };
        if !self.chat_focused(w, app) || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let ticket = dialog.ticket;
        if dialog.call_prompt.is_some() {
            if key.key == "escape" && !event.is_held {
                self.dialog_command(ticket, Command::Back, w, cx);
            }
            return;
        }
        let is_epic = dialog.target.peer.0 == Store::Epic;
        match key.key.as_str() {
            "escape" if !event.is_held => self.back_from_chat(),
            "i" if key.modifiers.control && !event.is_held && !is_epic => {
                self.dialog_command(ticket, Command::Lobby(lobby::Action::Check), w, cx);
            }
            "f5" if is_epic && !event.is_held => {
                self.dialog_command(ticket, Command::EpicHistory { filtered: false }, w, cx);
            }
            "enter" if !event.is_held && !key.modifiers.control && !key.modifiers.shift => {
                self.send_chat(dialog.revision, w, cx);
            }
            "escape" | "enter" => return,
            "pageup" | "pagedown" | "up" | "down" => {
                if is_epic && !dialog.epic_ready() {
                    return;
                }
                let scroll = &dialog.thread.scroll;
                let older = matches!(key.key.as_str(), "pageup" | "up");
                let amount = if older && scroll.logical_scroll_top().item_ix == scroll.item_count()
                {
                    -1.85
                } else if older {
                    -0.85
                } else {
                    0.85
                };
                scroll.scroll_by(scroll.viewport_bounds().size.height * amount);
                if !is_epic
                    && older
                    && scroll.logical_scroll_top().item_ix < 3
                    && dialog.thread.more
                {
                    self.dialog_command(ticket, Command::Older, w, cx);
                }
            }
            _ => {
                if let Some(d) = &mut self.chat.dialog {
                    d.revision = d.revision.wrapping_add(1);
                    d.hint = if is_epic {
                        (!d.draft.editor.edit(key, MAX_CHARS, cx)
                            || d.draft.editor.text.trim().encode_utf16().count() > MAX_CHARS)
                            .then_some("Сократите сообщение")
                    } else {
                        (!d.draft.editor.edit(key, LIMIT, cx))
                            .then_some("В сообщении может быть до 512 знаков")
                    };
                }
            }
        }
        cx.notify();
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;
    use steam_cm_protocol::ChatMessage;

    fn message(id: u64, timestamp: u32) -> ChatMessage {
        ChatMessage {
            steamid: id,
            timestamp,
            from_local: false,
            ordinal: 0,
            message: format!("Ответ {timestamp}"),
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<Launcher>, Session, Target) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            for (i, contact) in app.rt.contacts.iter_mut().take(2).enumerate() {
                contact.store = Store::Steam;
                contact.id = 42 + i as u64;
                contact.name = "Друг".into();
            }
            app.rt
                .steam
                .messages
                .insert(42, (1..25).map(|t| message(42, t)).collect());
            app
        });
        let (session, target) = owner.read_with(cx, |app, _| {
            (
                Session {
                    uid: app.games[0].uid.clone(),
                    profile: app.rt.profile_key,
                    store: app.games[0].store,
                },
                Target::new(app, 0),
            )
        });
        (owner, session, target)
    }

    #[gpui::test]
    fn live_tail_detects_late_messages_with_unchanged_length_and_end(cx: &mut TestAppContext) {
        let (_owner, _, target) = setup(cx);
        let mut chat = Chat::default();
        chat.open(target);
        let dialog = chat.dialog.as_mut().unwrap();
        let initial = [message(42, 1), message(42, 3), message(42, 4)];
        dialog.merge_live(&initial);
        dialog.merge_live(&initial);
        dialog.merge_live(&[message(42, 1), message(42, 2), message(42, 4)]);
        assert_eq!(dialog.thread.rows.len(), 4);
        assert_eq!(dialog.thread.rows[1].timestamp, 2);
    }

    #[gpui::test]
    fn quick_switch_keeps_drafts_and_rejects_stale_clicks(cx: &mut TestAppContext) {
        let (owner, session, first) = setup(cx);
        let second = owner.read_with(cx, |a, _| Target::new(a, 1));
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&first, w, cx)));
        ui.simulate_keystrokes("a b");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let ticket = p.chat.dialog.as_ref().unwrap().ticket;
                p.switch_chat(ticket, &second, w, cx);
                p.prepare_chat(cx);
                p.switch_chat(ticket, &first, w, cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert_eq!(d.target.peer, second.peer);
                assert!(p.chat.has_draft(&first));
                assert!(!p.chat.has_draft(&second));
                assert_eq!(
                    p.chat.shortcuts(owner.read(cx), &d.target)[0].peer,
                    first.peer
                );
            })
        });
        ui.simulate_keystrokes("x");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let ticket = p.chat.dialog.as_ref().unwrap().ticket;
                p.switch_chat(ticket, &first, w, cx);
                p.prepare_chat(cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert_eq!(d.draft.editor.text, "ab");
                let ticket = d.ticket;
                owner.update(cx, |app, _| app.rt.contacts[1].id += 1);
                assert!(!p.chat.has_draft(&Target::new(owner.read(cx), 1)));
                p.switch_chat(ticket, &second, w, cx);
                assert_eq!(p.chat.dialog.as_ref().unwrap().target.peer, first.peer);
            })
        });
    }

    #[gpui::test]
    fn game_call_allows_opening_another_chat_without_ending_the_call(cx: &mut TestAppContext) {
        let (owner, session, caller) = setup(cx);
        let other = owner.read_with(cx, |a, _| Target::new(a, 1));
        let uid = session.uid.clone();
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&other, w, cx)));
        ui.simulate_keystrokes("a b");
        let id = owner.update(ui, |a, cx| {
            let token = a.preview_incoming(caller.slot);
            a.connect_overlay_call(caller.peer, &uid, Some(token), cx).unwrap();
            a.overlay_call_for_game(&uid, cx).unwrap().0
        });
        ui.run_until_parked();
        let before = ui.update(|w, cx| {
            let count = cx.windows().len();
            panel.update(cx, |p, cx| {
                let ticket = p.chat.dialog.as_ref().unwrap().ticket;
                p.dialog_command(ticket, Command::Window, w, cx);
            });
            count
        });
        ui.run_until_parked();
        ui.update(|_, cx| {
            assert_eq!(cx.windows().len(), before + 1);
            let dialog = panel.read(cx).chat.dialog.as_ref().unwrap();
            assert_eq!(dialog.target.peer, other.peer);
            assert_eq!(dialog.draft.editor.text, "ab");
            let (current, i, _) = owner.read(cx).overlay_call_for_game(&uid, cx).unwrap();
            assert_eq!((current, owner.read(cx).peer(i)), (id, caller.peer));
            assert!(Launcher::control_overlay_call(&owner, id, None, cx));
        });
    }

    #[gpui::test]
    fn call_needs_a_current_confirmation_and_never_uses_media_in_preview(cx: &mut TestAppContext) {
        let (owner, session, target) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(338.), px(400.)));
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&target, w, cx)));
        ui.simulate_keystrokes("h i");
        let (ticket, prompt) = ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let ticket = p.chat.dialog.as_ref().unwrap().ticket;
                p.dialog_command(ticket, Command::Call, w, cx);
                let prompt = p.chat.dialog.as_ref().unwrap().call_prompt.unwrap();
                p.dialog_command(
                    ticket,
                    Command::ConfirmCall(prompt + Duration::from_secs(1)),
                    w,
                    cx,
                );
                assert!(p.chat.dialog.as_ref().unwrap().call_prompt.is_some());
                (ticket, prompt)
            })
        });
        ui.simulate_keystrokes("x enter");
        ui.run_until_parked();
        #[cfg(debug_assertions)]
        {
            let button = ui.debug_bounds("overlay-start-call").unwrap();
            assert!(button.origin.y + button.size.height <= px(400.));
            assert!(ui.debug_bounds("overlay-chat-input").is_none());
        }
        ui.simulate_keystrokes("escape");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.dialog_command(ticket, Command::ConfirmCall(prompt), w, cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(d.call_prompt.is_none() && d.hint.is_none());
                assert_eq!(d.draft.editor.text, "hi");
                p.dialog_command(ticket, Command::Call, w, cx);
                let prompt = p.chat.dialog.as_ref().unwrap().call_prompt.unwrap();
                p.dialog_command(ticket, Command::ConfirmCall(prompt), w, cx);
                assert!(p
                    .chat
                    .dialog
                    .as_ref()
                    .unwrap()
                    .hint
                    .unwrap()
                    .contains("отключены"));
                assert!(owner.read(cx).overlay_steam_call(cx).is_none());
            })
        });
    }

    #[gpui::test]
    fn notification_toggle_respects_ticket_platform_and_draft(cx: &mut TestAppContext) {
        let (owner, session, steam) = setup(cx);
        let epic = owner.update(cx, |app, _| {
            app.rt.contacts[1].store = Store::Epic;
            app.rt.contacts[1].id = steam.peer.1;
            app.preview_friend_stars(&[0, 1]);
            Target::new(app, 1)
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        for (target, width, offset) in [(&steam, 468., 128.), (&epic, 338., 79.)] {
            ui.simulate_resize(size(px(width), px(608.)));
            ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(target, w, cx)));
            ui.simulate_keystrokes("d m");
            ui.run_until_parked();
            #[cfg(debug_assertions)]
            {
                let bell = ui.debug_bounds("dialog-notifications").unwrap();
                let expand = ui.debug_bounds("dialog-detach").unwrap();
                assert_eq!(bell.size, size(px(36.), px(36.)));
                assert!(bell.origin.x + bell.size.width <= expand.origin.x);
                assert!(expand.origin.x + expand.size.width <= px(width));
            }
            let ticket = panel.read_with(ui, |p, _| p.chat.dialog.as_ref().unwrap().ticket);
            let change = owner.read_with(ui, |app, _| match app.friend_mute_action(target.slot) {
                Some(crate::social_actions::Action::Mute(c)) => c,
                _ => panic!("missing friend settings"),
            });
            ui.update(|w, cx| {
                panel.update(cx, |p, cx| {
                    p.toggle_chat_notifications(ticket.wrapping_add(1), target, change, w, cx);
                    assert!(!owner.read(cx).friend_muted(target.slot));
                })
            });
            for muted in [true, false] {
                ui.simulate_click(point(px(width - offset), px(126.)), Modifiers::default());
                ui.run_until_parked();
                panel.read_with(ui, |p, cx| {
                    let app = owner.read(cx);
                    assert_eq!(app.friend_muted(target.slot), muted);
                    assert!(app.friend_starred(target.slot));
                    assert!(!app.friend_muted(1 - target.slot));
                    let d = p.chat.dialog.as_ref().unwrap();
                    assert_eq!(d.ticket, ticket);
                    assert_eq!(d.draft.editor.text, "dm");
                    assert!(d.epic.is_none());
                });
            }
            ui.update(|w, cx| {
                panel.update(cx, |p, cx| {
                    p.toggle_chat_notifications(ticket, target, change, w, cx);
                    assert!(!owner.read(cx).friend_muted(target.slot));
                })
            });
            ui.simulate_keystrokes("escape");
        }
    }

    #[gpui::test]
    fn alert_shortcut_preserves_a_draft_and_bursts_never_choose_a_sender(cx: &mut TestAppContext) {
        let (owner, session, target) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.tab = Tab::Time;
                p.open_unread(&target, true, w, cx);
                assert!(p.tab == Tab::Friends);
                assert_eq!(
                    p.chat.dialog.as_ref().unwrap().target.peer,
                    (Store::Steam, 42)
                );
            })
        });
        ui.simulate_keystrokes("d m escape");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.open_unread(&target, false, w, cx);
                assert!(p.friends.unread_only && p.chat.dialog.is_none());
                p.friends.unread_only = false;
                p.open_unread(&target, true, w, cx);
                assert_eq!(p.chat.dialog.as_ref().unwrap().draft.editor.text, "dm");
                let other = Target::new(owner.read(cx), 1);
                p.open_unread(&other, true, w, cx);
                assert_eq!(p.chat.dialog.as_ref().unwrap().target.peer, target.peer);
                p.chat.close();
                p.tab = Tab::Time;
                owner.update(cx, |app, _| app.rt.contacts.swap(0, 1));
                p.open_unread(&target, true, w, cx);
                assert!(p.tab == Tab::Time && p.chat.dialog.is_none());
            })
        });
    }

    #[gpui::test]
    fn russian_keyboard_send_click_scroll_and_escape(cx: &mut TestAppContext) {
        let (owner, session, target) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&target, w, cx)));
        for (physical, character) in [("l", "д"), ("f", "а")] {
            let mut keystroke = Keystroke::parse(physical).unwrap();
            keystroke.key_char = Some(character.into());
            ui.simulate_event(KeyDownEvent {
                keystroke,
                is_held: false,
                prefer_character_input: false,
            });
        }
        ui.simulate_keystrokes("pageup pagedown shift-enter ctrl-enter");
        ui.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert_eq!(d.draft.editor.text, "да");
            assert!(d.hint.is_none());
            assert_eq!(d.thread.rows.len(), 24);
            assert!(d.page.is_none());
        });
        ui.simulate_click(point(px(398.), px(544.)), Modifiers::default());
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert!(d.hint.is_some_and(|s| s.contains("отключена")));
            assert_eq!(d.draft.editor.text, "да");
        });
        ui.simulate_keystrokes("space x enter");
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert!(d.hint.is_some_and(|s| s.contains("отключена")));
            assert_eq!(d.draft.editor.text, "да x");
        });
        ui.simulate_keystrokes("escape");
        panel.read_with(ui, |p, _| {
            assert!(p.chat.dialog.is_none() && p.tab == Tab::Friends)
        });
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&target, w, cx)));
        panel.read_with(ui, |p, _| {
            assert_eq!(p.chat.dialog.as_ref().unwrap().draft.editor.text, "да x");
        });
        owner.read_with(ui, |app, _| {
            assert!(app.pending_message(target.peer).is_none())
        });
    }

    #[gpui::test]
    fn epic_stays_inside_overlay_and_cannot_use_steam_history_or_receipts(cx: &mut TestAppContext) {
        let (owner, session, _) = setup(cx);
        let target = owner.update(cx, |app, _| {
            // Same numeric ID as a populated Steam conversation.
            app.rt.contacts[0].store = Store::Epic;
            app.snapshot = Some("overlay-epic-chat".into());
            Target::new(app, 0)
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&target, w, cx)));
        ui.simulate_keystrokes("h i enter pageup f5");
        panel.update(ui, |p, cx| {
            let d = p.chat.dialog.as_mut().unwrap();
            assert_eq!(d.target.peer, (Store::Epic, 42));
            assert!(d.epic.is_none() && d.page.is_none() && d.thread.rows.is_empty());
            assert!(d.allow_request(false) && !d.allow_request(true));
            assert_eq!(d.draft.editor.text, "hi");
            d.epic = Some(epic::History::preview(&d.thread));
            cx.notify();
        });
        ui.simulate_keystrokes("pageup pagedown enter");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(d.epic_ready());
                assert!(!d.epic.as_ref().unwrap().rows.is_empty());
                assert!(d.thread.rows.is_empty());
                assert_eq!(d.draft.editor.text, "hi");
                assert!(d.hint.is_some_and(|s| s.contains("отключена")));
                assert!(p.read_dialog(w, cx).is_none());
                assert!(p.read_thread_mut().is_none());
                assert!(owner.read(cx).pending_message((Store::Steam, 42)).is_none());
            })
        });
        ui.simulate_keystrokes("escape");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.open_chat(&target, w, cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(d.epic.is_none());
                assert_eq!(d.draft.editor.text, "hi");
                owner.update(cx, |app, _| app.rt.egs.id = "different owner".into());
                p.prepare_chat(cx);
                assert!(p.chat.dialog.is_none());
                let next = Target::new(owner.read(cx), 0);
                p.open_chat(&next, w, cx);
                assert!(p.chat.dialog.as_ref().unwrap().draft.editor.text.is_empty());
            })
        });
    }

    #[gpui::test]
    fn epic_watch_needs_a_shown_focused_dialog_and_stops_on_focus_loss(cx: &mut TestAppContext) {
        let (owner, session, _) = setup(cx);
        let target = owner.update(cx, |app, _| {
            app.rt.contacts[0].store = Store::Epic;
            app.snapshot = Some("overlay-epic-chat".into());
            Target::new(app, 0)
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let window = cx.add_window(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        window
            .update(cx, |p, w, cx| {
                assert!(!p.epic_focused(w, cx));
                p.open_chat(&target, w, cx);
                assert!(!p.epic_focused(w, cx));
                p.prepare_chat(cx);
                assert!(p.epic_focused(w, cx));
                p.workspace.active = true;
                p.workspace.open_and_focus(workspace::Win::Notes);
                assert!(!p.epic_focused(w, cx));
                p.workspace.open_and_focus(workspace::Win::Friends);
                assert!(p.epic_focused(w, cx));
                p.workspace.active = false;
                let d = p.chat.dialog.as_mut().unwrap();
                let mut h = epic::History::preview(&d.thread);
                let poll = rt.spawn(std::future::pending::<()>());
                h.status = epic::Status::Polling(poll.abort_handle());
                d.epic = Some(h);
                let other = cx.focus_handle();
                w.focus(&other, cx);
                assert!(!p.epic_focused(w, cx));
                p.watch_epic_chat(w, cx);
                let history = p.chat.dialog.as_ref().unwrap().epic.as_ref().unwrap();
                assert!(matches!(&history.status, epic::Status::Ready));
                assert!(!history.rows.is_empty());
                w.focus(&p.focus, cx);
                assert!(p.epic_focused(w, cx));
                p.chat.close();
                assert!(!p.epic_focused(w, cx));
            })
            .unwrap();
    }

    #[gpui::test]
    fn epic_loading_keeps_the_draft_and_exit_usable_on_short_windows(cx: &mut TestAppContext) {
        let (owner, session, _) = setup(cx);
        let target = owner.update(cx, |app, _| {
            app.rt.contacts[0].store = Store::Epic;
            app.snapshot = Some("overlay-epic-chat".into());
            Target::new(app, 0)
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.open_chat(&target, w, cx);
                let d = p.chat.dialog.as_mut().unwrap();
                let mut h = epic::History::preview(&Thread::default());
                h.rows.clear();
                let load = rt.spawn(std::future::pending::<()>());
                h.status = epic::Status::Loading(load.abort_handle());
                d.epic = Some(h);
                cx.notify();
            })
        });
        for (width, height) in [(468., 608.), (338., 400.)] {
            ui.simulate_resize(size(px(width), px(height)));
            ui.run_until_parked();
            #[cfg(debug_assertions)]
            {
                let area = ui.debug_bounds("overlay-epic-loading").unwrap();
                let input = ui.debug_bounds("overlay-chat-input").unwrap();
                assert!(area.size.height > px(0.));
                assert!(area.origin.y + area.size.height <= input.origin.y);
                assert!(input.origin.y + input.size.height <= px(height));
                assert!(ui.debug_bounds("overlay-epic-request").is_none());
            }
        }
        ui.simulate_keystrokes("d m f5 enter");
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert!(!d.epic_ready() && !d.allow_request(false) && !d.allow_request(true));
            assert!(d.hint.is_none());
            assert_eq!(d.draft.editor.text, "dm");
        });
        ui.simulate_keystrokes("escape");
        panel.read_with(ui, |p, _| assert!(p.chat.dialog.is_none()));
        ui.update(|w, cx| panel.update(cx, |p, cx| p.open_chat(&target, w, cx)));
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert!(d.epic.is_none());
            assert_eq!(d.draft.editor.text, "dm");
        });
    }

    #[gpui::test]
    fn epic_earlier_page_click_must_match_filter_and_current_dialog(cx: &mut TestAppContext) {
        let (owner, session, _) = setup(cx);
        let target = owner.update(cx, |app, _| {
            app.rt.contacts[0].store = Store::Epic;
            app.snapshot = Some("overlay-epic-chat".into());
            Target::new(app, 0)
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        for filtered in [false, true] {
            ui.update(|w, cx| {
                panel.update(cx, |p, cx| {
                    p.open_chat(&target, w, cx);
                    let d = p.chat.dialog.as_mut().unwrap();
                    assert!(!d.allow_earlier(false) && !d.allow_earlier(true));
                    d.epic = Some(epic::History::preview_more(&d.thread, filtered));
                    assert!(d.allow_earlier(filtered) && !d.allow_earlier(!filtered));
                    cx.notify();
                })
            });
            ui.simulate_keystrokes("pageup up");
            let ticket = panel.read_with(ui, |p, _| {
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(d.allow_earlier(filtered));
                assert_eq!(
                    d.thread.scroll.item_count(),
                    d.epic.as_ref().unwrap().rows.len() + 1
                );
                d.ticket
            });
            ui.simulate_keystrokes("escape");
            ui.update(|w, cx| {
                panel.update(cx, |p, cx| {
                    p.open_chat(&target, w, cx);
                    p.dialog_command(ticket, Command::EpicEarlier { filtered }, w, cx);
                    let d = p.chat.dialog.as_ref().unwrap();
                    assert_ne!(d.ticket, ticket);
                    assert!(d.epic.is_none());
                    p.chat.close();
                })
            });
        }
    }

    #[gpui::test]
    fn epic_filter_prompt_requires_an_explicit_action(cx: &mut TestAppContext) {
        let (owner, session, _) = setup(cx);
        let target = owner.update(cx, |app, _| {
            app.rt.contacts[0].store = Store::Epic;
            app.snapshot = Some("overlay-epic-consent".into());
            Target::new(app, 0)
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner, session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(392.), px(504.)));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.open_chat(&target, w, cx);
                let d = p.chat.dialog.as_mut().unwrap();
                d.epic = Some(epic::History::preview_filtered(&d.thread));
                cx.notify();
            })
        });
        ui.simulate_keystrokes("f5 x enter");
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert!(d.needs_filter() && !d.epic_ready());
            assert!(!d.allow_request(false) && d.allow_request(true));
            assert_eq!(d.draft.editor.text, "x");
            assert!(d.hint.is_none());
        });
    }

    #[gpui::test]
    fn invitation_review_preserves_draft_and_cannot_follow_a_stale_dialog(cx: &mut TestAppContext) {
        let (owner, session, target) = setup(cx);
        owner.update(cx, |app, _| app.snapshot = Some("overlay-invite".into()));
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(368.), px(522.)));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.open_chat(&target, w, cx);
                let d = p.chat.dialog.as_mut().unwrap();
                d.invite = lobby::State::Example;
                d.draft.editor.replace("Черновик", LIMIT);
                cx.notify();
            })
        });
        ui.simulate_keystrokes("escape");
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(d.invite.can_check());
                assert_eq!(d.draft.editor.text, "Черновик");
                let old = d.ticket;
                p.chat.close();
                p.open_chat(&target, w, cx);
                let now = Instant::now();
                p.chat.dialog.as_mut().unwrap().invite = lobby::State::Checking(now);
                p.dialog_command(old, Command::Lobby(lobby::Action::Dismiss(now)), w, cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(matches!(d.invite, lobby::State::Checking(_)));
                assert!(p.steam_dialog_game(owner.read(cx), d).is_some());
                assert_eq!(d.draft.editor.text, "Черновик");
                p.session.store = Store::Epic;
                assert!(p.steam_dialog_game(owner.read(cx), d).is_none());
                owner.update(cx, |app, _| app.rt.steam.generation += 1);
                p.prepare_chat(cx);
                assert!(p.chat.dialog.is_none());
            })
        });
    }

    #[gpui::test]
    fn refreshing_the_other_roster_keeps_the_same_chat_and_draft(cx: &mut TestAppContext) {
        for store in [Store::Steam, Store::Epic] {
            let (owner, session, _) = setup(cx);
            let target = owner.update(cx, |a, _| {
                a.rt.contacts[0].store = store;
                a.rt.contacts[1].store = if store == Store::Steam {
                    Store::Epic
                } else {
                    Store::Steam
                };
                a.rt.contacts[1].id = 42;
                if store == Store::Epic {
                    a.snapshot = Some("overlay-epic-chat".into());
                }
                Target::new(a, 0)
            });
            let window =
                cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
            window
                .update(cx, |panel, w, cx| {
                    panel.open_chat(&target, w, cx);
                    let d = panel.chat.dialog.as_mut().unwrap();
                    d.draft.editor.replace("Тот же собеседник", LIMIT);
                    if store == Store::Epic {
                        d.epic = Some(epic::History::preview(&d.thread));
                    }
                    let ticket = d.ticket;
                    owner.update(cx, |a, _| a.rt.contacts.swap(0, 1));
                    panel.prepare_chat(cx);
                    let d = panel.chat.dialog.as_ref().unwrap();
                    assert_eq!(d.ticket, ticket);
                    assert_eq!(d.target.slot, 1);
                    assert_eq!(d.target.peer, (store, 42));
                    assert_eq!(d.draft.editor.text, "Тот же собеседник");
                    assert_eq!(d.epic_ready(), store == Store::Epic);
                    assert_eq!(d.thread.rows.is_empty(), store == Store::Epic);
                    assert!(!target.current(owner.read(cx)));
                    owner.update(cx, |a, _| {
                        a.rt.contacts.swap(0, 1);
                        if store == Store::Epic {
                            a.rt.egs.generation += 1;
                        } else {
                            a.rt.steam.generation += 1;
                        }
                    });
                    panel.prepare_chat(cx);
                    assert!(panel.chat.dialog.is_none());
                    w.remove_window();
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn ambiguous_peer_never_rebinds_by_name_or_position(cx: &mut TestAppContext) {
        let (owner, _, target) = setup(cx);
        owner.update(cx, |a, _| {
            let mut chat = Chat::default();
            chat.open(target);
            let duplicate = a.rt.contacts[0].clone();
            a.rt.contacts.swap(0, 1);
            a.rt.contacts.push(duplicate);
            chat.rebind(a);
            assert!(!chat.dialog.as_ref().unwrap().bound_to(a));
        });
    }

    #[gpui::test]
    fn stale_click_lost_focus_or_changed_session_cannot_submit(cx: &mut TestAppContext) {
        let (owner, session, target) = setup(cx);
        let window =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        window
            .update(cx, |p, w, cx| {
                p.open_chat(&target, w, cx);
                let first = p.chat.dialog.as_mut().unwrap();
                first.draft.editor.replace("Только этому другу", LIMIT);
                let old = first.ticket;
                p.chat.close();
                p.open_chat(&target, w, cx);
                p.prepare_chat(cx);
                let ticket = p.chat.dialog.as_ref().unwrap().ticket;
                p.dialog_command(old, Command::Send(0), w, cx);
                p.dialog_command(ticket, Command::Send(1), w, cx);
                let other = cx.focus_handle();
                w.focus(&other, cx);
                p.dialog_command(ticket, Command::Send(0), w, cx);
                assert!(p.chat.dialog.as_ref().unwrap().hint.is_none());
                assert!(p.read_dialog(w, cx).is_none());
                w.focus(&p.focus, cx);
                owner.update(cx, |app, _| app.rt.contacts.swap(0, 1));
                p.dialog_command(ticket, Command::Send(0), w, cx);
                assert!(p.chat.dialog.is_none());
                p.open_chat(&target, w, cx);
                assert!(p.chat.dialog.is_none());
                owner.update(cx, |app, _| {
                    app.rt.contacts.swap(0, 1);
                    app.rt.steam.generation = app.rt.steam.generation.wrapping_add(1);
                });
                p.open_chat(&target, w, cx);
                assert!(p.chat.dialog.is_none());
                let fresh = Target::new(owner.read(cx), 0);
                p.open_chat(&fresh, w, cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert!(d.draft.editor.text.is_empty());
                let ticket = d.ticket;
                owner.update(cx, |app, _| app.rt.overlay.times.clear());
                p.dialog_command(ticket, Command::Send(0), w, cx);
                assert!(p.chat.dialog.is_none());
                assert!(owner.read(cx).pending_message(target.peer).is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn restore_keeps_the_new_draft_and_history_is_peer_specific(cx: &mut TestAppContext) {
        let (owner, session, target) = setup(cx);
        let window = cx.add_window(|w, cx| {
            Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
        });
        window
            .update(cx, |p, w, cx| {
                p.open_chat(&target, w, cx);
                p.prepare_chat(cx);
                let d = p.chat.dialog.as_mut().unwrap();
                d.thread.complete(
                    42,
                    Ok((
                        vec![message(43, 26), message(42, 24), message(42, 25)],
                        false,
                    )),
                );
                assert_eq!(d.thread.rows.len(), 25);
                assert!(d.thread.rows.iter().all(|m| m.steamid == 42));
                d.draft.editor.replace("Новый черновик", LIMIT);
                d.restore("Не доставлено");
                let ticket = d.ticket;
                assert_eq!(d.draft.editor.text, "Не доставлено");
                assert!(!d.shown);
                p.dialog_command(ticket, Command::Swap, w, cx);
                let d = p.chat.dialog.as_ref().unwrap();
                assert_eq!(d.draft.editor.text, "Новый черновик");
                assert_eq!(d.draft.others[0].text, "Не доставлено");
                p.chat.close();
                w.remove_window();
            })
            .unwrap();
        let next =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        next.update(cx, |p, w, cx| {
            p.open_chat(&target, w, cx);
            assert_eq!(
                p.chat.dialog.as_ref().unwrap().draft.editor.text,
                "Новый черновик"
            );
            owner.update(cx, |app, _| {
                app.rt.profile_key = app.rt.profile_key.wrapping_add(1)
            });
            p.prepare_chat(cx);
            assert!(p.chat.dialog.is_none());
        })
        .unwrap();
    }
}
