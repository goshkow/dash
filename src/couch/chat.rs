//! Steam shares the launcher queue. Epic history stays local to the open dialog.
use super::*;
use crate::messenger::epic::{self, Surface};
use crate::messenger::{Editor, Thread};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use steam_cm_protocol::ChatMessage;

const LIMIT: usize = 512;
const SYMBOLS: &str = ".,!?:;()…←→";
static NEXT_CHAT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ChatTarget {
    pub peer: (Store, u64),
    profile: u64,
    user: u64,
    steam: Option<u64>,
    epic: Option<[u8; 32]>,
    generation: u64,
    demo: bool,
}

impl ChatTarget {
    pub(crate) fn new(app: &Launcher, i: usize) -> Self {
        let peer = app.peer(i);
        let epic = peer.0 == Store::Epic;
        Self {
            peer,
            profile: app.rt.profile_key,
            user: app.rt.user,
            steam: app.rt.steam.id,
            epic: epic
                .then(|| app.rt.egs.id.as_bytes().try_into().ok())
                .flatten(),
            generation: if epic {
                app.rt.egs.generation
            } else {
                app.rt.steam.generation
            },
            demo: app.demo,
        }
    }

    pub(crate) fn index(self, app: &Launcher) -> Option<usize> {
        let i = app.peer_index(self.peer)?;
        if Self::new(app, i) != self || self.peer.0 == Store::Local || self.peer.1 == 0 {
            return None;
        }
        if self.peer.0 == Store::Epic {
            return (self.demo || (self.epic.is_some() && epic::available(app, self.peer)))
                .then_some(i);
        }
        if !self.demo
            && (app.chat_account() != Some((self.user, self.generation))
                || !app.can_message(self.peer))
        {
            return None;
        }
        Some(i)
    }
}

#[derive(Default)]
pub(super) struct Drafts(HashMap<ChatTarget, Saved>);

struct Saved {
    name: String,
    draft: Editor,
    others: VecDeque<Editor>,
}

#[derive(Clone, Copy)]
pub(crate) enum ChatCommand {
    Button(Pad),
    Key(usize),
    Place(Pixels),
    Load,
    Filter,
    Refresh,
    Earlier(bool),
}

pub(crate) struct Chat {
    pub ticket: u64,
    pub target: ChatTarget,
    pub name: String,
    pub draft: Editor,
    pub thread: Thread,
    pub epic: Option<epic::History>,
    pub key: usize,
    pub latin: bool,
    pub upper: bool,
    pub hint: Option<&'static str>,
    others: VecDeque<Editor>,
    page: Option<Task<()>>,
    pub shown: bool,
    consent_shown: bool,
    pub earlier_focus: Option<bool>,
    pub earlier_shown: Rc<Cell<Option<(bool, bool)>>>,
}

impl Chat {
    pub const COLS: usize = CouchSearch::COLS;
    pub const ROWS: usize = CouchSearch::ROWS + 1;

    pub fn keys(&self) -> impl Iterator<Item = char> {
        let alphabet = if self.latin { search::EN } else { search::RU };
        let upper = self.upper;
        alphabet.chars().chain(SYMBOLS.chars()).map(move |c| {
            if upper {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            }
        })
    }

    pub fn loading(&self) -> bool {
        self.page.is_some()
            || self
                .epic
                .as_ref()
                .is_some_and(|h| matches!(&h.status, epic::Status::Loading(_)))
    }

    pub fn waiting_for_history(&self) -> bool {
        self.loading() && self.epic.as_ref().is_some_and(|h| h.rows.is_empty())
    }

    pub fn other_draft(&self) -> bool {
        !self.others.is_empty()
    }

    fn has_drafts(&self) -> bool {
        !self.draft.text.is_empty() || self.other_draft()
    }

    pub fn index(&self, app: &Launcher) -> Option<usize> {
        if self
            .epic
            .as_ref()
            .is_some_and(|h| !h.current(app, Some(self.target.peer)))
        {
            return None;
        }
        self.target
            .index(app)
            .filter(|&i| app.rt.contacts[i].id != 0 || app.rt.contacts[i].name == self.name)
    }

    pub fn is_epic(&self) -> bool {
        self.target.peer.0 == Store::Epic
    }

    pub fn prompt(&self) -> bool {
        // A pending read keeps the composer and its cursor in place. Only
        // manual loading, recovery and explicit consent need a separate page.
        self.is_epic()
            && self
                .epic
                .as_ref()
                .is_none_or(|h| !h.ready() && !h.pending())
    }

    pub fn earlier(&self) -> Option<bool> {
        self.epic.as_ref().and_then(epic::History::more)
    }

    // Clicks carry the displayed type of request. Controller View requires
    // an extra focus step with LT and a fully painted header.
    fn earlier_request(&self, command: ChatCommand) -> Option<bool> {
        let (filtered, focused) = self.earlier_shown.get()?;
        if !self.shown || self.earlier() != Some(filtered) {
            return None;
        }
        match command {
            ChatCommand::Earlier(kind) if kind == filtered => Some(filtered),
            ChatCommand::Button(Pad::Back) if focused && self.earlier_focus == Some(filtered) => {
                Some(filtered)
            }
            _ => None,
        }
    }

    // Keep the action of a previously rendered button. A stale pointer event
    // meant to reload an unfiltered conversation must never become consent.
    fn history_request(&self, command: ChatCommand) -> Option<bool> {
        let history = self.epic.as_ref();
        if !self.is_epic() || history.is_some_and(epic::History::pending) {
            return None;
        }
        let filter = history.is_some_and(epic::History::needs_filter);
        if filter && !self.consent_shown {
            return None;
        }
        let ready = history.is_some_and(epic::History::ready);
        match command {
            ChatCommand::Load | ChatCommand::Button(Pad::A) if !filter && !ready => Some(false),
            ChatCommand::Filter if filter => Some(true),
            ChatCommand::Refresh if ready => Some(false),
            ChatCommand::Button(Pad::Back) if self.earlier_focus.is_none() && (filter || ready) => {
                Some(filter)
            }
            _ => None,
        }
    }

    pub fn limit(&self) -> usize {
        if self.is_epic() {
            crate::accounts::epic_chat::MAX_CHARS
        } else {
            LIMIT
        }
    }

    pub fn units(&self) -> usize {
        if self.is_epic() {
            self.draft.text.encode_utf16().count()
        } else {
            self.draft.text.chars().count()
        }
    }

    fn limit_notice(&self) -> &'static str {
        if self.is_epic() {
            "В Epic Games доступно до 256 знаков"
        } else {
            "В сообщении может быть до 512 знаков"
        }
    }

    fn press(&mut self, button: Pad, cx: &mut Cx) {
        let cols = Self::COLS;
        let len = Self::ROWS * cols;
        self.hint = None;
        if matches!(button, Pad::A | Pad::Y | Pad::X) {
            self.shown = false;
        }
        match button {
            Pad::Left => self.key = self.key / cols * cols + (self.key + cols - 1) % cols,
            Pad::Right => self.key = self.key / cols * cols + (self.key + 1) % cols,
            Pad::Up => self.key = (self.key + len - cols) % len,
            Pad::Down => self.key = (self.key + cols) % len,
            Pad::LB => self.latin = !self.latin,
            Pad::RB => self.upper = !self.upper,
            Pad::X => self.draft.erase(false, false),
            Pad::Y | Pad::A => {
                let c = if button == Pad::Y {
                    ' '
                } else {
                    self.keys().nth(self.key).unwrap_or(' ')
                };
                if matches!(c, '←' | '→') {
                    if let Ok(key) = Keystroke::parse(if c == '←' { "left" } else { "right" }) {
                        self.draft.edit(&key, self.limit(), cx);
                    }
                } else if !self.draft.replace(&c.to_string(), self.limit())
                    || self.units() > self.limit()
                {
                    self.hint = Some(self.limit_notice());
                }
            }
            _ => {}
        }
    }

    fn change_draft(&mut self, next: Editor) {
        self.shown = false;
        let previous = std::mem::replace(&mut self.draft, next);
        if !previous.text.is_empty() {
            self.others.push_back(previous);
        }
    }

    fn restore(&mut self, text: &str) {
        let mut next = Editor::default();
        if next.replace(text, LIMIT) {
            self.change_draft(next);
            self.hint = Some("Текст восстановлен. Проверьте историю перед отправкой.");
        }
    }
}

impl Surface for Launcher {
    fn epic_apply(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Launcher, &mut Cx)) {
        f(self, cx);
    }

    fn epic_focused(&self, _: &Window, _: &Context<Self>) -> bool {
        self.rt.couch.chat.as_ref().is_some_and(|chat| chat.shown)
    }

    fn epic_target<'a>(
        &'a self,
        _: &'a Context<Self>,
    ) -> Option<(&'a Launcher, (Store, u64), u64)> {
        let chat = self.rt.couch.chat.as_ref()?;
        (self.rt.couch.active && chat.is_epic() && chat.index(self).is_some()).then_some((
            self,
            chat.target.peer,
            chat.ticket,
        ))
    }

    fn epic_parts(&mut self) -> Option<epic::Parts<'_>> {
        let chat = self.rt.couch.chat.as_mut().filter(|chat| chat.is_epic())?;
        Some(epic::Parts {
            history: &mut chat.epic,
            thread: &chat.thread,
            draft: Some(&mut chat.draft),
            hint: &mut chat.hint,
        })
    }
}

impl Launcher {
    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_chat(&mut self, cx: &mut Cx) {
        self.toggle_couch(cx);
        self.couch_tab(Tab::Friends, cx);
        let consent = self.snapshot.as_deref() == Some("couch-chat-consent");
        let epic = consent
            || self
                .snapshot
                .as_deref()
                .is_some_and(|s| s.ends_with("couch-chat-epic"));
        let store = if epic { Store::Epic } else { Store::Steam };
        let Some(i) = self.rt.contacts.iter().position(|f| f.store == store) else {
            return;
        };
        self.open_couch_chat(ChatTarget::new(self, i), cx);
        let Some(chat) = self.rt.couch.chat.as_mut() else {
            return;
        };
        if epic {
            chat.epic = Some(if consent {
                epic::History::preview_filtered(&chat.thread)
            } else {
                chat.draft.replace("Увидимся в восемь!", chat.limit());
                chat.key = 46;
                let filtered = self.snapshot.as_deref() == Some("compact-couch-chat-epic");
                let h = epic::History::preview_more(&chat.thread, filtered);
                if h.ready() {
                    chat.earlier_focus = Some(filtered);
                    chat.thread.scroll.scroll_to(ListOffset::default());
                }
                h
            });
            return;
        }
        let now = library::now() as u32;
        let messages = [
            (true, "Да, я уже в лобби."),
            (false, "Возьму аптечки. У тебя остались дымовые гранаты?"),
            (true, "Две. Давай через северный вход."),
            (false, r#"[gameinvite appid="1808500"][/gameinvite]"#),
            (false, "Договорились. Мира тоже идёт с нами?"),
        ];
        let rows = messages
            .into_iter()
            .enumerate()
            .map(|(i, (from_local, body))| ChatMessage {
                steamid: chat.target.peer.1,
                from_local,
                ordinal: 0,
                timestamp: now.saturating_sub((messages.len() - i) as u32 * 83),
                message: body.to_owned(),
            })
            .collect::<Vec<_>>();
        chat.thread.merge(chat.target.peer.1, &rows);
        chat.draft.replace("Да, будет через пять минут", LIMIT);
        chat.key = 46;
    }

    fn couch_chat_notice(&mut self, title: &str, detail: &str) {
        if self.popup != D::None {
            return;
        }
        let mut sheet = Sheet::new(title, detail);
        sheet.push("back", "Назад", Order::Dismiss);
        self.rt.couch.sheet = Some(sheet);
    }

    pub(super) fn check_couch_chat(&mut self) -> bool {
        if !self.rt.couch.drafts.0.is_empty() {
            let mut drafts = std::mem::take(&mut self.rt.couch.drafts);
            drafts.0.retain(|target, saved| {
                target.index(self).is_some_and(|i| {
                    self.rt.contacts[i].id != 0 || saved.name == self.rt.contacts[i].name
                })
            });
            self.rt.couch.drafts = drafts;
        }
        if self
            .rt
            .couch
            .chat
            .as_ref()
            .is_some_and(|chat| chat.index(self).is_none())
        {
            self.rt.couch.chat = None;
            self.couch_chat_notice(
                "Диалог закрыт",
                "Изменился аккаунт или список друзей. Откройте диалог заново.",
            );
            return false;
        }
        true
    }

    // These surfaces own both rendering and controller input ahead of chat.
    // A deferred notification click must not open a hidden conversation.
    pub(crate) fn can_open_couch_chat(&self) -> bool {
        let state = &self.rt.couch;
        state.active
            && self.popup == D::None
            && state.sheet.is_none()
            && self.rt.video.couch.is_none()
            && state.addons.is_none()
            && state.photos.is_none()
            && state.awards.is_none()
            && state.chat.is_none()
    }

    pub(crate) fn open_couch_chat(&mut self, target: ChatTarget, cx: &mut Cx) {
        if !self.can_open_couch_chat() {
            return;
        }
        let Some(i) = target.index(self) else {
            let store = target.peer.0.label();
            self.couch_chat_notice(
                &format!("Чат {store} недоступен"),
                &format!("Проверьте подключение к {store} и список друзей."),
            );
            return;
        };
        let name = self.rt.contacts[i].name.clone();
        let saved = self
            .rt
            .couch
            .drafts
            .0
            .remove(&target)
            .filter(|s| self.rt.contacts[i].id != 0 || s.name == name);
        let (draft, others) = saved.map(|s| (s.draft, s.others)).unwrap_or_default();
        let mut thread = Thread::default();
        if target.peer.0 == Store::Steam {
            thread.merge(target.peer.1, self.history(target.peer));
        }
        let epic = epic::History::from_alert(self, target.peer, &thread);
        self.rt.couch.chat = Some(Chat {
            ticket: NEXT_CHAT.fetch_add(1, Ordering::Relaxed),
            target,
            name,
            draft,
            others,
            thread,
            epic,
            page: None,
            key: 0,
            latin: false,
            upper: false,
            hint: None,
            shown: false,
            consent_shown: false,
            earlier_focus: None,
            earlier_shown: Default::default(),
        });
        if target.peer.0 == Store::Steam {
            self.load_couch_chat(cx);
        }
        cx.notify();
    }

    pub(crate) fn has_couch_drafts(&self) -> bool {
        let couch = &self.rt.couch;
        !couch.drafts.0.is_empty() || couch.chat.as_ref().is_some_and(|chat| chat.has_drafts())
    }

    pub(super) fn close_couch_chat(&mut self) {
        let Some(chat) = self.rt.couch.chat.take() else {
            return;
        };
        if chat.index(self).is_some() && chat.has_drafts() {
            self.rt.couch.drafts.0.insert(
                chat.target,
                Saved {
                    name: chat.name,
                    draft: chat.draft,
                    others: chat.others,
                },
            );
        }
    }

    pub(super) fn prepare_couch_chat(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.check_couch_chat() {
            return false;
        }
        let Some(mut chat) = self.rt.couch.chat.take() else {
            return false;
        };
        chat.shown = w.is_window_active()
            && w.visibility().is_visible()
            && self.rt.couch.sheet.is_none()
            && self.popup == D::None;
        if chat.is_epic() {
            let visible = chat.shown;
            chat.earlier_shown.set(None);
            if chat.earlier_focus != chat.earlier() {
                chat.earlier_focus = None;
            }
            chat.consent_shown =
                visible && chat.epic.as_ref().is_some_and(epic::History::needs_filter);
            if !visible {
                if let Some(history) = &mut chat.epic {
                    history.pause_refresh();
                }
            }
            self.rt.couch.chat = Some(chat);
            if visible {
                self.epic_watch(w, cx);
            }
            return true;
        }
        chat.thread
            .merge(chat.target.peer.1, self.history(chat.target.peer));
        let should_load = !chat.thread.loaded
            && !chat.loading()
            && chat.thread.error.is_none()
            && chat.index(self).is_some();
        self.rt.couch.chat = Some(chat);
        if should_load {
            self.load_couch_chat(cx);
        }
        self.acknowledge_couch_chat(w, cx);
        true
    }

    fn current_couch_page(&self, ticket: u64, cursor: Option<(u32, u32)>) -> bool {
        self.rt.couch.active
            && self.rt.couch.chat.as_ref().is_some_and(|chat| {
                !chat.is_epic()
                    && chat.ticket == ticket
                    && chat.thread.cursor == cursor
                    && chat.index(self).is_some()
            })
    }

    fn complete_couch_page(
        &mut self,
        ticket: u64,
        cursor: Option<(u32, u32)>,
        result: Result<(Vec<ChatMessage>, bool), dash_cm::SocialError>,
    ) {
        if !self.current_couch_page(ticket, cursor) {
            return;
        }
        if let Some(chat) = self.rt.couch.chat.as_mut() {
            chat.page = None;
            chat.thread.complete(chat.target.peer.1, result);
        }
    }

    fn load_couch_chat(&mut self, cx: &mut Cx) {
        if self.demo || cfg!(test) {
            return;
        }
        let Some(chat) = self
            .rt
            .couch
            .chat
            .as_ref()
            .filter(|chat| !chat.is_epic() && !chat.loading() && chat.index(self).is_some())
        else {
            return;
        };
        let Some(api) = self.rt.steam.social.clone() else {
            return;
        };
        let (ticket, cursor, target) = (chat.ticket, chat.thread.cursor, chat.target);
        let task = cx.spawn(async move |weak, cx| {
            if !matches!(
                weak.update(cx, |app, _| app.current_couch_page(ticket, cursor)),
                Ok(true)
            ) {
                return;
            }
            let result = api
                .history(target.user, target.peer.1, cursor)
                .await
                .map(|(rows, more, _)| (rows, more));
            let _ = weak.update(cx, |app, cx| {
                app.complete_couch_page(ticket, cursor, result);
                cx.notify();
            });
        });
        if let Some(chat) = self.rt.couch.chat.as_mut() {
            chat.page = Some(task);
        }
    }

    fn send_couch_chat(&mut self, cx: &mut Cx) {
        let Some(chat) = self.rt.couch.chat.as_ref() else {
            return;
        };
        let peer = chat.target.peer;
        if chat.is_epic() {
            if !chat.shown || !chat.epic.as_ref().is_some_and(epic::History::ready) {
                return;
            }
            let hint = if chat.draft.text.trim().is_empty() {
                "Сначала введите сообщение"
            } else if !epic::allowed_text(&chat.draft.text) {
                chat.limit_notice()
            } else if self.demo || cfg!(any(test, feature = "previews")) {
                "В демонстрации отправка отключена"
            } else {
                self.epic_submit(cx);
                return;
            };
            if let Some(chat) = &mut self.rt.couch.chat {
                chat.hint = Some(hint);
            }
            return;
        }
        let text = chat.draft.text.trim().to_owned();
        let outcome = if text.is_empty() {
            Some("Сначала введите сообщение")
        } else if self.demo || cfg!(test) {
            Some("В демонстрации отправка отключена")
        } else if !chat.shown || chat.index(self).is_none() || self.pending_message(peer).is_some()
        {
            return;
        } else if self.queue_message(peer, text, cx) {
            None
        } else {
            Some("Не отправлено. Проверьте подключение к Steam.")
        };
        if let Some(chat) = self.rt.couch.chat.as_mut() {
            chat.hint = outcome;
            if outcome.is_none() {
                chat.draft = chat.others.pop_front().unwrap_or_default();
                chat.thread.scroll.set_follow_mode(FollowMode::Tail);
                chat.shown = false;
            }
        }
    }

    pub(crate) fn couch_chat_command(&mut self, ticket: u64, command: ChatCommand, cx: &mut Cx) {
        if !self.rt.couch.active
            || self.rt.couch.sheet.is_some()
            || self.popup != D::None
            || !self.check_couch_chat()
        {
            cx.notify();
            return;
        }
        let Some(chat) = self
            .rt
            .couch
            .chat
            .as_mut()
            .filter(|chat| chat.ticket == ticket)
        else {
            return;
        };
        let peer = chat.target.peer;
        if let Some(filtered) = chat.earlier_request(command) {
            chat.earlier_shown.set(None);
            chat.earlier_focus = None;
            if !self.demo && !cfg!(any(test, feature = "previews")) {
                self.epic_earlier(filtered, cx);
            }
            cx.notify();
            return;
        }
        if let Some(filtered) = chat.history_request(command) {
            if chat.shown && !self.demo && !cfg!(any(test, feature = "previews")) {
                chat.consent_shown = false;
                self.epic_request(filtered, cx);
            }
            return;
        }
        if (chat.prompt() && !matches!(command, ChatCommand::Button(Pad::B)))
            || (chat.is_epic() && matches!(command, ChatCommand::Button(Pad::Back)))
        {
            return;
        }
        if !matches!(command, ChatCommand::Button(Pad::LT)) {
            chat.earlier_focus = None;
        }
        match command {
            ChatCommand::Load
            | ChatCommand::Filter
            | ChatCommand::Refresh
            | ChatCommand::Earlier(_) => return,
            ChatCommand::Place(x) => chat.draft.place(x, false),
            ChatCommand::Key(index) if index < Chat::COLS * Chat::ROWS => {
                chat.key = index;
                chat.press(Pad::A, cx);
            }
            ChatCommand::Key(_) => return,
            ChatCommand::Button(Pad::B) => self.close_couch_chat(),
            ChatCommand::Button(Pad::Start) => self.send_couch_chat(cx),
            ChatCommand::Button(Pad::Back) => {
                let failed = self.take_failed_message(peer);
                if let Some(chat) = self.rt.couch.chat.as_mut() {
                    if let Some(body) = failed {
                        chat.restore(&body);
                    } else if let Some(other) = chat.others.pop_front() {
                        chat.change_draft(other);
                        chat.hint = None;
                    } else if chat.thread.error.is_some() {
                        self.load_couch_chat(cx);
                    } else if chat.thread.read_error {
                        chat.thread.cancel_read();
                    }
                }
            }
            ChatCommand::Button(button @ (Pad::LT | Pad::RT)) => {
                if chat.waiting_for_history() {
                    // Keep the first page attached to the newest messages.
                    return;
                }
                let list = &chat.thread.scroll;
                let older = button == Pad::LT;
                let amount = if older && list.logical_scroll_top().item_ix == list.item_count() {
                    -1.85
                } else if older {
                    -0.85
                } else {
                    0.85
                };
                list.scroll_by(list.viewport_bounds().size.height * amount);
                if chat.is_epic() {
                    if older
                        && (list.logical_scroll_top().item_ix == 0
                            || chat.earlier_shown.get().is_some())
                    {
                        chat.earlier_focus = chat.earlier();
                    }
                    chat.earlier_shown.set(None);
                } else if older
                    && list.logical_scroll_top().item_ix < 3
                    && chat.thread.more
                    && chat.thread.error.is_none()
                {
                    self.load_couch_chat(cx);
                }
            }
            ChatCommand::Button(button) => chat.press(button, cx),
        }
        cx.notify();
    }

    pub(super) fn couch_chat_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) -> bool {
        if self.rt.couch.chat.is_none() || self.rt.couch.sheet.is_some() || self.popup != D::None {
            return false;
        }
        if !self.check_couch_chat() {
            cx.notify();
            return true;
        }
        let Some(chat) = self.rt.couch.chat.as_mut() else {
            return true;
        };
        let ticket = chat.ticket;
        let key = &event.keystroke;
        if key.modifiers.alt || key.modifiers.platform {
            return true;
        }
        let command = match key.key.as_str() {
            "escape" => Some(Pad::B),
            "enter" if key.modifiers.control => Some(Pad::Start),
            "enter" if chat.prompt() => Some(Pad::A),
            "enter" => return true,
            "f1" => Some(Pad::Back),
            "pageup" | "up" => Some(Pad::LT),
            "pagedown" | "down" => Some(Pad::RT),
            "tab" if key.modifiers.shift => Some(Pad::RB),
            "tab" => Some(Pad::LB),
            _ => None,
        };
        if let Some(button) = command {
            if !event.is_held || matches!(button, Pad::LT | Pad::RT) {
                self.couch_chat_command(ticket, ChatCommand::Button(button), cx);
            }
        } else if !chat.prompt() {
            self.rt.couch.gesture.typing();
            chat.shown = false;
            chat.earlier_focus = None;
            chat.hint = (!chat.draft.edit(key, chat.limit(), cx) || chat.units() > chat.limit())
                .then_some(chat.limit_notice());
        }
        self.rt.couch.keyboard = true;
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn setup(app: &mut Launcher, cx: &mut Cx) {
        app.rt = runtime::Runtime::preview();
        for (i, c) in app.rt.contacts.iter_mut().take(2).enumerate() {
            c.id = 42 + i as u64;
            c.store = Store::Steam;
            c.name = "Друг".into();
        }
        app.begin_couch(cx);
        app.couch_tab(Tab::Friends, cx);
    }

    fn chat_from_actions(app: &mut Launcher, cx: &mut Cx) {
        app.couch_input(Pad::X, cx);
        let menu = app.rt.couch.sheet.as_ref().unwrap();
        assert!(matches!(menu.choices[menu.selected].2, Order::Chat(_)));
        menu.simulate_paint();
        app.couch_input(Pad::A, cx);
    }

    fn message(id: u64, time: u32) -> ChatMessage {
        ChatMessage {
            steamid: id,
            timestamp: time,
            ordinal: 0,
            from_local: false,
            message: format!("Текст {time}"),
        }
    }

    #[gpui::test]
    fn a_sheet_keeps_focus_until_the_chat_action_is_confirmed(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            app.couch_input(Pad::X, cx);
            let menu = app.rt.couch.sheet.as_ref().unwrap();
            let Order::Chat(target) = menu.choices[menu.selected].2 else {
                panic!("expected chat action");
            };
            menu.simulate_paint();
            assert!(!app.can_open_couch_chat());
            app.open_couch_chat(target, cx);
            assert!(app.rt.couch.chat.is_none());
            app.couch_input(Pad::A, cx);
            assert!(app.rt.couch.sheet.is_none());
            assert_eq!(app.rt.couch.chat.as_ref().unwrap().target.peer, target.peer);
            assert!(!app.can_open_couch_chat());
            app.couch_input(Pad::B, cx);
            assert!(app.can_open_couch_chat());
        });
    }

    #[gpui::test]
    fn controller_edits_both_scripts_and_never_uses_a_for_send(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            chat_from_actions(app, cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            let ticket = chat.ticket;
            assert_eq!(chat.keys().count(), Chat::COLS * Chat::ROWS);
            for b in [Pad::A, Pad::LB, Pad::RB, Pad::A, Pad::Y, Pad::Right, Pad::A] {
                app.couch_input(b, cx);
            }
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert_eq!(chat.draft.text, "йQ W");
            let left = chat.keys().position(|c| c == '←').unwrap();
            app.couch_chat_command(ticket, ChatCommand::Key(left), cx);
            app.couch_input(Pad::X, cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert_eq!(chat.draft.text, "йQW");
            assert!(chat.hint.is_none());
            app.couch_input(Pad::Start, cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert_eq!(chat.draft.text, "йQW");
            assert!(chat.hint.unwrap().contains("отключена"));
            assert!(app.pending_message((Store::Steam, 42)).is_none());
        });
    }

    #[gpui::test]
    fn reorder_reopen_and_steam_reconnect_do_not_retarget_drafts(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            chat_from_actions(app, cx);
            let chat = app.rt.couch.chat.as_mut().unwrap();
            let first = chat.ticket;
            assert!(chat.draft.replace("Личное", LIMIT));
            app.rt.contacts.swap(0, 1);
            app.couch_refresh();
            assert_eq!(app.rt.couch.chat.as_ref().unwrap().index(app), Some(1));
            app.couch_input(Pad::B, cx);
            app.open_couch_chat(ChatTarget::new(app, 0), cx);
            app.couch_chat_command(first, ChatCommand::Button(Pad::Start), cx);
            let second = app.rt.couch.chat.as_mut().unwrap();
            assert!(second.draft.text.is_empty() && second.hint.is_none());
            second.draft.replace("Другое", LIMIT);
            app.couch_input(Pad::B, cx);
            app.open_couch_chat(ChatTarget::new(app, 1), cx);
            app.complete_couch_page(first, None, Ok((vec![message(42, 5)], false)));
            let reopened = app.rt.couch.chat.as_ref().unwrap();
            assert_ne!(reopened.ticket, first);
            assert_eq!(reopened.draft.text, "Личное");
            assert!(reopened.thread.rows.is_empty());
            app.rt.steam.generation = app.rt.steam.generation.wrapping_add(1);
            app.couch_input(Pad::Start, cx);
            assert!(app.rt.couch.chat.is_none() && app.rt.couch.drafts.0.is_empty());
            assert!(app.rt.couch.sheet.is_some());
        });
    }

    #[gpui::test]
    fn pages_merge_only_this_friend_and_recovery_keeps_unsent_edits(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            app.rt
                .steam
                .messages
                .insert(42, vec![message(42, 20), message(43, 15)]);
            chat_from_actions(app, cx);
            let ticket = app.rt.couch.chat.as_ref().unwrap().ticket;
            app.complete_couch_page(
                ticket,
                None,
                Ok((
                    vec![message(42, 10), message(42, 20), message(43, 18)],
                    true,
                )),
            );
            app.complete_couch_page(ticket, None, Ok((vec![message(42, 9)], false)));
            let chat = app.rt.couch.chat.as_mut().unwrap();
            assert_eq!(
                chat.thread
                    .rows
                    .iter()
                    .map(|m| m.timestamp)
                    .collect::<Vec<_>>(),
                [10, 20]
            );
            assert!(chat.thread.more);
            chat.draft.replace("Новый черновик", LIMIT);
            chat.restore("Прежний текст");
            assert_eq!(chat.draft.text, "Прежний текст");
            app.couch_input(Pad::Back, cx);
            assert_eq!(
                app.rt.couch.chat.as_ref().unwrap().draft.text,
                "Новый черновик"
            );
            app.rt.contacts.remove(0);
            app.couch_input(Pad::Start, cx);
            assert!(app.rt.couch.chat.is_none() && app.rt.couch.drafts.0.is_empty());
        });
    }

    #[gpui::test]
    fn epic_open_is_opt_in_and_cannot_reach_a_linked_steam_chat(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            app.rt.prefs.manual_epic_chat = true;
            app.rt.contacts[0].store = Store::Epic;
            app.rt.contacts[0].linked_steam = Some(43);
            app.rt.steam.messages.insert(42, vec![message(42, 3)]);
            app.couch_refresh();
            chat_from_actions(app, cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            let ticket = chat.ticket;
            assert_eq!(chat.target.peer, (Store::Epic, 42));
            assert!(chat.prompt() && chat.epic.is_none());
            assert_eq!(
                chat.history_request(ChatCommand::Button(Pad::A)),
                Some(false)
            );
            assert_eq!(chat.history_request(ChatCommand::Filter), None);
            app.complete_couch_page(ticket, None, Ok((vec![message(42, 5)], false)));
            app.couch_input(Pad::Start, cx);
            app.couch_chat_command(ticket, ChatCommand::Key(4), cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert!(chat.draft.text.is_empty() && chat.thread.rows.is_empty());
            assert!(app.pending_message((Store::Steam, 43)).is_none());
            app.couch_input(Pad::B, cx);
            app.couch_input(Pad::Right, cx);
            app.couch_input(Pad::X, cx);
            assert!(matches!(app.popup, D::Friend(1)));
            app.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            app.rt.profile_key = app.rt.profile_key.wrapping_add(1);
            app.couch_input(Pad::A, cx);
            assert!(app.rt.couch.chat.is_none() && app.rt.couch.sheet.is_some());
            assert!(app.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn epic_owner_and_contact_changes_clear_the_dialog_and_saved_draft(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            let (owner, roster) = crate::accounts::epic_social::Roster::preview();
            app.demo = false;
            app.rt.egs.id = owner.clone();
            app.rt.egs.session = Some(std::sync::Arc::new(egs_api::EpicGames::new()));
            app.rt.egs.friends = true;
            app.rt.contacts = roster.contacts.clone();
            app.rt.egs.social = roster;
            app.rt.profile_key = library::epic_profile_key(&owner);
            app.rt.couch.active = true;
            let target = ChatTarget::new(app, 0);
            app.open_couch_chat(target, cx);
            assert!(!app.has_couch_drafts());
            let chat = app.rt.couch.chat.as_mut().unwrap();
            assert!(chat.draft.replace("Личный текст", chat.limit()));
            assert!(app.has_couch_drafts());
            app.close_couch_chat();
            assert!(app.has_couch_drafts());
            assert_eq!(app.rt.couch.drafts.0.len(), 1);
            app.rt.egs.generation = app.rt.egs.generation.wrapping_add(1);
            app.check_couch_chat();
            assert!(!app.has_couch_drafts());
            assert!(app.rt.couch.drafts.0.is_empty() && target.index(app).is_none());
            app.open_couch_chat(ChatTarget::new(app, 0), cx);
            assert!(app.rt.couch.chat.as_ref().unwrap().draft.text.is_empty());
            app.rt.egs.social = Default::default();
            assert!(!app.check_couch_chat());
            assert!(app.rt.couch.chat.is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_initial_read_keeps_input_and_back_without_sending_or_consent(cx: &mut TestAppContext) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let loading = || {
            let mut h = epic::History::preview(&Thread::default());
            h.rows.clear();
            h.status = epic::Status::Loading(rt.spawn(std::future::pending::<()>()).abort_handle());
            h
        };
        let (entity, ui) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut app = Launcher::new(focus, Instant::now());
            setup(&mut app, cx);
            app.motion = false;
            app.snapshot = Some("couch-chat-epic".into());
            app.rt.prefs.manual_epic_chat = false;
            app.rt.contacts[0].store = Store::Epic;
            app.open_couch_chat(ChatTarget::new(&app, 0), cx);
            app.rt.couch.chat.as_mut().unwrap().epic = Some(loading());
            app
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        ui.simulate_keystrokes("q e tab pageup pagedown enter ctrl-enter");
        let (target, ticket, draft) = entity.update(ui, |app, cx| {
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert!(chat.waiting_for_history() && !chat.prompt() && chat.latin);
            assert_eq!(chat.draft.text, "qe");
            assert!(chat.hint.is_none() && chat.earlier_focus.is_none());
            for command in [
                ChatCommand::Load,
                ChatCommand::Filter,
                ChatCommand::Refresh,
                ChatCommand::Button(Pad::Back),
                ChatCommand::Button(Pad::A),
            ] {
                assert_eq!(chat.history_request(command), None);
            }
            app.couch_input(Pad::Right, cx);
            app.couch_input(Pad::A, cx);
            let chat = app.rt.couch.chat.as_mut().unwrap();
            assert_eq!(chat.key, 1);
            assert_eq!(chat.draft.text.chars().count(), 3);
            let draft = chat.draft.text.clone();
            chat.epic = Some(epic::History::preview(&chat.thread));
            cx.notify();
            (chat.target, chat.ticket, draft)
        });
        ui.run_until_parked();
        entity.update(ui, |app, cx| {
            let chat = app.rt.couch.chat.as_mut().unwrap();
            assert!(!chat.waiting_for_history() && !chat.prompt());
            assert_eq!(chat.draft.text, draft);
            assert!(chat.latin && chat.key == 1 && chat.hint.is_none());
            chat.epic = Some(loading());
            cx.notify();
        });
        ui.simulate_keystrokes("escape");
        entity.update(ui, |app, cx| {
            assert!(app.rt.couch.chat.is_none() && app.rt.couch.tab == Tab::Friends);
            app.open_couch_chat(target, cx);
            app.couch_chat_command(ticket, ChatCommand::Button(Pad::Start), cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert_ne!(chat.ticket, ticket);
            assert_eq!(chat.draft.text, draft);
            assert!(chat.hint.is_none());
            assert!(app.pending_message((Store::Steam, 42)).is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_filter_consent_and_controller_text_have_distinct_commands(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            app.snapshot = Some("couch-chat-epic".into());
            app.rt.contacts[0].store = Store::Epic;
            app.open_couch_chat(ChatTarget::new(app, 0), cx);
            let chat = app.rt.couch.chat.as_mut().unwrap();
            chat.epic = Some(epic::History::preview_filtered(&chat.thread));
            assert!(chat.prompt());
            assert_eq!(chat.history_request(ChatCommand::Button(Pad::Back)), None);
            assert_eq!(chat.history_request(ChatCommand::Filter), None);
            chat.consent_shown = true;
            for command in [
                ChatCommand::Button(Pad::A),
                ChatCommand::Load,
                ChatCommand::Refresh,
                ChatCommand::Button(Pad::Start),
            ] {
                assert_eq!(chat.history_request(command), None);
            }
            assert_eq!(
                chat.history_request(ChatCommand::Button(Pad::Back)),
                Some(true)
            );
            assert_eq!(chat.history_request(ChatCommand::Filter), Some(true));
            chat.epic = Some(epic::History::preview(&chat.thread));
            assert!(!chat.prompt());
            assert_eq!(chat.history_request(ChatCommand::Filter), None);
            assert_eq!(
                chat.history_request(ChatCommand::Button(Pad::Back)),
                Some(false)
            );
            app.couch_input(Pad::A, cx);
            app.couch_input(Pad::Start, cx);
            let chat = app.rt.couch.chat.as_mut().unwrap();
            assert_eq!(chat.draft.text, "й");
            assert_eq!(chat.limit(), 256);
            assert!(chat.draft.replace(&"🎉".repeat(128), chat.limit()));
            assert_eq!(chat.units(), 257);
            assert!(!epic::allowed_text(&chat.draft.text));
            assert!(chat.thread.rows.is_empty());
            assert!(app.pending_message((Store::Steam, 42)).is_none());
        });
    }

    #[gpui::test]
    fn leaving_big_picture_keeps_only_the_same_steam_sessions_draft(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            setup(app, cx);
            chat_from_actions(app, cx);
            app.couch_input(Pad::A, cx);
            app.toggle_couch(cx);
            assert!(!app.rt.couch.active && app.rt.couch.chat.is_none());
            app.toggle_couch(cx);
            app.couch_tab(Tab::Friends, cx);
            chat_from_actions(app, cx);
            assert_eq!(app.rt.couch.chat.as_ref().unwrap().draft.text, "й");
            app.toggle_couch(cx);
            app.rt.steam.generation = app.rt.steam.generation.wrapping_add(1);
            app.toggle_couch(cx);
            app.couch_tab(Tab::Friends, cx);
            chat_from_actions(app, cx);
            assert!(app.rt.couch.chat.as_ref().unwrap().draft.text.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_earlier_requires_a_visible_offer_and_exact_filter_choice(cx: &mut TestAppContext) {
        let (entity, ui) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut app = Launcher::new(focus, Instant::now());
            setup(&mut app, cx);
            app.snapshot = Some("couch-chat-epic".into());
            app.rt.contacts[0].store = Store::Epic;
            app.open_couch_chat(ChatTarget::new(&app, 0), cx);
            let chat = app.rt.couch.chat.as_mut().unwrap();
            chat.epic = Some(epic::History::preview_more(&chat.thread, true));
            assert_eq!(chat.earlier_request(ChatCommand::Earlier(true)), None);
            app
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        ui.simulate_keystrokes("pageup pageup");
        entity.update(ui, |app, cx| {
            let chat = app.rt.couch.chat.as_mut().unwrap();
            let ticket = chat.ticket;
            let view = ChatCommand::Button(Pad::Back);
            assert_eq!(chat.earlier_shown.get(), Some((true, true)));
            chat.shown = true;
            assert_eq!(chat.earlier_request(view), Some(true));
            assert_eq!(chat.earlier_request(ChatCommand::Button(Pad::LT)), None);
            assert_eq!(chat.earlier_request(ChatCommand::Earlier(false)), None);
            assert_eq!(chat.earlier_request(ChatCommand::Earlier(true)), Some(true));
            assert_eq!(chat.history_request(view), None);
            chat.shown = false;
            assert_eq!(chat.earlier_request(view), None);
            chat.shown = true;
            chat.epic = Some(epic::History::preview_more(&chat.thread, false));
            assert_eq!(chat.earlier_request(view), None);
            assert_eq!(chat.earlier_request(ChatCommand::Earlier(true)), None);
            app.couch_chat_command(ticket, ChatCommand::Button(Pad::RT), cx);
            assert_eq!(app.rt.couch.chat.as_ref().unwrap().earlier_focus, None);
            app.close_couch_chat();
            app.open_couch_chat(ChatTarget::new(app, 0), cx);
            app.couch_chat_command(ticket, ChatCommand::Earlier(true), cx);
            assert!(app.rt.couch.chat.as_ref().unwrap().epic.is_none());
        });
    }

    #[gpui::test]
    fn compact_chat_accepts_text_and_requires_an_unheld_control_enter(cx: &mut TestAppContext) {
        let (entity, ui) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut app = Launcher::new(focus, Instant::now());
            setup(&mut app, cx);
            app.rt
                .steam
                .messages
                .insert(42, (1..25).map(|t| message(42, t)).collect());
            chat_from_actions(&mut app, cx);
            app
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        ui.simulate_keystrokes("q e x y space z backspace pageup pagedown enter");
        entity.update(ui, |app, cx| {
            let held = KeyDownEvent {
                keystroke: Keystroke::parse("ctrl-enter").unwrap(),
                is_held: true,
                prefer_character_input: false,
            };
            app.couch_key(&held, cx);
            let chat = app.rt.couch.chat.as_ref().unwrap();
            assert_eq!(chat.draft.text, "qexy ");
            assert!(chat.hint.is_none());
        });
        ui.simulate_keystrokes("ctrl-enter");
        assert!(entity.read_with(ui, |app, _| app
            .rt
            .couch
            .chat
            .as_ref()
            .is_some_and(|c| c.hint.is_some() && c.draft.text == "qexy ")));
        ui.simulate_keystrokes("escape");
        assert!(
            entity.read_with(ui, |app, _| app.rt.couch.tab == Tab::Friends
                && app.rt.couch.chat.is_none())
        );
    }
}
