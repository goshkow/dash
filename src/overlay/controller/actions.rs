use super::*;
use crate::accounts::profiles::FriendMark;
use crate::social_actions::Action as Social;
use crate::voice::State as CallState;
use chat::{
    lobby::{Action as Lobby, State as Invite},
    Command as Dialog,
};
use reading::Command as Guide;

pub(super) struct Menu {
    pub(super) title: &'static str,
    pub(super) items: Vec<(String, Command)>,
    pub(super) selected: usize,
    pub(super) shown: bool,
    window: Option<Win>,
}

pub(super) enum Command {
    Activate(Intent),
    Window(Win),
    Expand(Win),
    Move(Win),
    Capture,
    Type,
    ClearAwards(u64),
    Voice(u64, CallAction),
    Answer(u64, bool),
    Star(chat::Target, FriendMark),
    Mute(u64, chat::Target, FriendMark),
    Switch(u64, chat::Target),
    ConfirmExit,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CallAction {
    Chat,
    Mute(bool),
    Deafen(bool),
    HangUp,
    Cancel,
}

impl CallAction {
    fn choices(state: CallState, deafened: bool) -> impl Iterator<Item = Self> {
        match state {
            CallState::Live { muted, .. } => [
                Some(Self::Chat),
                (!deafened).then_some(Self::Mute(!muted)),
                Some(Self::Deafen(!deafened)),
                Some(Self::HangUp),
            ],
            CallState::Starting | CallState::Calling => [Some(Self::Cancel), None, None, None],
            CallState::Failed(_) | CallState::Ended => [None; 4],
        }
        .into_iter()
        .flatten()
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn gamepad_call_cancel_expires_on_answer_and_deafening_hides_the_mic() {
    use CallAction::*;
    for state in [CallState::Starting, CallState::Calling] {
        assert!(CallAction::choices(state, false).eq([Cancel]));
    }
    let live = CallState::Live {
        since: Instant::now(),
        muted: true,
    };
    assert!(CallAction::choices(live, false).eq([Chat, Mute(false), Deafen(true), HangUp]));
    assert!(CallAction::choices(live, true).eq([Chat, Deafen(false), HangUp]));
    for state in [CallState::Ended, CallState::Failed("offline")] {
        assert!(CallAction::choices(state, false).next().is_none());
    }
}

impl Menu {
    fn new(title: &'static str, window: Option<Win>) -> Self {
        Self {
            title,
            window,
            items: Vec::new(),
            selected: 0,
            shown: false,
        }
    }

    fn add(&mut self, label: impl Into<String>, action: Command) {
        self.items.push((label.into(), action));
    }

    fn intent(&mut self, label: impl Into<String>, intent: Intent) {
        self.add(label, Command::Activate(intent));
    }

    fn calls(&mut self, panel: &Panel, app: &Launcher, cx: &App) {
        let Some((id, i, state, deafened)) = panel.pad_call(app, cx) else {
            return;
        };
        for action in CallAction::choices(state, deafened) {
            let label = match action {
                CallAction::Chat => "Открыть чат звонка".into(),
                CallAction::Mute(true) => "Выключить микрофон".into(),
                CallAction::Mute(false) => "Включить микрофон".into(),
                CallAction::Deafen(true) => "Выключить звук звонка и микрофон".into(),
                CallAction::Deafen(false) => "Вернуть звук звонка".into(),
                CallAction::HangUp => format!("Завершить звонок · {}", app.friend_label(i)),
                CallAction::Cancel => format!("Отменить звонок · {}", app.friend_label(i)),
            };
            self.add(label, Command::Voice(id, action));
        }
    }

    fn conversation(&mut self, panel: &Panel, app: &Launcher, d: &chat::Dialog, cx: &App) {
        let t = d.ticket;
        let peer = d.target.peer;
        let action = |command| Intent::Dialog(t, command);
        if let Some(at) = d.call_prompt {
            self.title = "Включить микрофон?";
            self.intent("Отмена", action(Dialog::CancelCall(at)));
            self.intent(
                format!("Позвонить · {}", app.friend_label(d.target.slot)),
                action(Dialog::ConfirmCall(at)),
            );
            return;
        }
        let lobby = |cmd| action(Dialog::Lobby(cmd));
        match d.invite {
            Invite::Review(at, room) => {
                self.intent("Отмена", lobby(Lobby::Dismiss(at)));
                self.intent("Пригласить в лобби", lobby(Lobby::Invite(at, room)));
                return;
            }
            Invite::Checking(at) | Invite::Notice(at, ..) => {
                self.intent("Закрыть приглашение", lobby(Lobby::Dismiss(at)))
            }
            _ => {}
        }
        self.add("Изменить сообщение", Command::Type);
        let draft = &d.draft.editor.text;
        if !draft.trim().is_empty()
            && if peer.0 == Store::Steam {
                (app.demo || app.can_message(peer)) && app.pending_message(peer).is_none()
            } else {
                d.epic_ready() && crate::messenger::epic::allowed_text(draft)
            }
        {
            self.intent(
                format!("Отправить · {}", app.friend_label(d.target.slot)),
                action(Dialog::Send(d.revision)),
            );
        }
        if peer.0 == Store::Steam {
            if app.overlay_steam_call(cx).is_none() && d.invite.can_check() {
                self.intent("Голосовой звонок Steam", action(Dialog::Call));
            }
            if app.pending_message(peer).is_some_and(|p| p.error.is_some()) {
                self.intent("Вернуть текст сообщения", action(Dialog::Restore));
            }
            if !d.draft.others.is_empty() {
                self.intent("Другой черновик", action(Dialog::Swap));
            }
            if d.thread.read_error {
                self.intent("Отметить прочитанным", action(Dialog::RetryRead));
            }
            if d.invite.can_check() {
                if let Some(i) = panel.steam_dialog_game(app, d) {
                    self.intent("Пригласить в игру", lobby(Lobby::Check));
                    if let Some((stamp, room)) = d.thread.rows.iter().rev().find_map(|m| {
                        app.overlay_join_target(i, peer.1, m)
                            .map(|room| ((m.timestamp, m.ordinal), room))
                    }) {
                        self.intent("Присоединиться к лобби", lobby(Lobby::Join(stamp, room)));
                    }
                }
            }
            if d.thread.more || d.thread.error.is_some() {
                self.intent("Предыдущие сообщения", action(Dialog::Older));
            }
        } else {
            let filtered = d.needs_filter();
            self.intent(
                if filtered {
                    "Показать с фильтрами Epic"
                } else if d.epic_ready() {
                    "Обновить переписку"
                } else {
                    "Загрузить переписку"
                },
                action(Dialog::EpicHistory { filtered }),
            );
            if let Some(filtered) = d.epic.as_ref().and_then(|h| h.more()) {
                self.intent(
                    if filtered {
                        "Ещё с фильтрами Epic"
                    } else {
                        "Предыдущие сообщения"
                    },
                    action(Dialog::EpicEarlier { filtered }),
                );
            }
        }
        self.intent("К последним сообщениям", action(Dialog::Tail));
        if let Some(Social::Mute(change)) = app.friend_mute_action(d.target.slot) {
            self.add(
                app.notification_icon(d.target.slot).1,
                Command::Mute(t, d.target.clone(), change),
            );
        }
        self.intent("Открыть в отдельном окне", action(Dialog::Window));
        if d.can_switch() {
            for target in panel.chat.shortcuts(app, &d.target) {
                self.add(
                    format!("Чат · {}", app.friend_label(target.slot)),
                    Command::Switch(t, target),
                );
            }
        }
    }

    fn guides(&mut self, panel: &Panel) {
        let b = &panel.reading;
        if b.error.is_some() {
            self.intent("Повторить", Intent::Guide(Guide::Retry));
        }
        let mut add = |title: &str, action| self.intent(title, Intent::Guide(action));
        if b.image.is_some() {
            add(
                if b.zoomed {
                    "Уменьшить"
                } else {
                    "Увеличить"
                },
                Guide::Activate,
            );
        } else if b.article.is_some() {
            if !b.headings.is_empty() {
                add("Оглавление", Guide::Contents);
            }
            if !b.pictures.is_empty() {
                add("Открыть иллюстрацию", Guide::Picture);
            }
            add("К началу", Guide::Top);
            add("Увеличить текст", Guide::TextSize(1));
            add("Уменьшить текст", Guide::TextSize(-1));
        } else {
            add("Сменить язык", Guide::Language);
            add("Изменить сортировку", Guide::Sort);
            if b.query.page > 0 {
                add("Предыдущая страница", Guide::Previous);
            }
            if b.more() {
                add("Следующая страница", Guide::Next);
            }
        }
        add("Назад", Guide::Back);
    }

    fn contextual(&mut self, panel: &Panel, win: Win, app: &Launcher, cx: &App) {
        match win {
            Win::About => {
                self.intent("Игра в DASH", Intent::Game);
                if panel.guide_app(app).is_some() {
                    self.intent("Сообщество", Intent::Community);
                }
                self.add("Достижения", Command::Window(Win::Awards));
                self.add("Друзья и чат", Command::Window(Win::Friends));
                if let Some(i) = panel.session.game(app) {
                    let game = &app.games[i];
                    let mut players: Vec<_> = app.players(game).take(6).collect();
                    if players.is_empty() {
                        players.extend(app.played_before(game).into_iter().take(6).map(|(i, _)| i));
                    }
                    for i in players {
                        self.intent(
                            format!("Написать · {}", app.friend_label(i)),
                            Intent::Chat(chat::Target::new(app, i)),
                        );
                    }
                }
            }
            Win::Friends => {
                if let Some(d) = &panel.chat.dialog {
                    self.conversation(panel, app, d, cx);
                } else {
                    if let Some(target) = panel.friends.selected.as_ref().filter(|t| t.current(app))
                    {
                        let i = target.slot;
                        self.intent(
                            format!("Чат · {}", app.friend_label(i)),
                            Intent::Chat(target.clone()),
                        );
                        if let Some(Social::Star(change)) = app.friend_star_action(i) {
                            self.add(
                                if app.friend_starred(i) {
                                    "Убрать из избранного"
                                } else {
                                    "В избранное"
                                },
                                Command::Star(target.clone(), change),
                            );
                        }
                        self.intent("Профиль в DASH", Intent::Profile(target.clone()));
                    }
                    self.add("Найти друга", Command::Type);
                    if !panel.friends.editor.text.is_empty() {
                        self.intent("Очистить поиск", Intent::ClearFriendQuery);
                    }
                    self.intent(
                        if panel.friends.in_game {
                            "Из всех игр"
                        } else {
                            "В этой игре"
                        },
                        Intent::FriendsInGame(!panel.friends.in_game),
                    );
                    self.intent(
                        if panel.friends.unread_only {
                            "Все переписки"
                        } else {
                            "Только непрочитанные"
                        },
                        Intent::FriendsUnread(!panel.friends.unread_only),
                    );
                    self.intent("Все друзья в DASH", Intent::Friends);
                }
            }
            Win::Awards if panel.achievements.reading() => {}
            Win::Awards => {
                self.add("Поиск достижений", Command::Type);
                if !panel.achievements.editor.text.is_empty() {
                    self.add(
                        "Очистить поиск",
                        Command::ClearAwards(panel.achievements.version),
                    );
                }
                self.intent("Следующий фильтр", panel.achievements.cycle_filter(true));
            }
            Win::Guides => self.guides(panel),
            Win::Photos => {
                self.add("Сделать снимок", Command::Capture);
                if panel.album.gallery.selected.is_none() {
                    self.intent(
                        "Обновить снимки",
                        panel.album.action(album::Command::Reload),
                    );
                }
            }
            Win::Notes => {
                self.add("Изменить текст", Command::Type);
                if !panel.notes.editor.text.trim().is_empty() {
                    self.intent("Сохранить заметку", Intent::SaveNote);
                }
                if let Some(rows) = app.rt.prefs.overlay_notes.get(&panel.session.uid) {
                    for (i, text) in rows.iter().take(MAX_NOTES).enumerate() {
                        self.intent(
                            format!("Копировать · {text}"),
                            Intent::CopyNote(text.clone()),
                        );
                        self.intent(
                            format!("Удалить · {text}"),
                            Intent::DeleteNote(i, text.clone()),
                        );
                    }
                }
            }
            Win::Downloads => {
                for (title, action) in panel.pad_transfers(app) {
                    self.intent(title, action);
                }
                self.intent("Все загрузки в DASH", Intent::Downloads);
            }
            Win::Time => {
                let timers = clock::read(app, &panel.session);
                let mut add = |label: String, cmd| self.intent(label, Intent::Clock(cmd));
                if timers.can_select(Instant::now()) {
                    for minutes in clock::PRESETS {
                        add(
                            format!("Таймер · {minutes} мин"),
                            clock::Command::Select(minutes),
                        );
                    }
                }
                add(
                    if timers.timer.running() {
                        "Приостановить таймер"
                    } else {
                        "Запустить таймер"
                    }
                    .into(),
                    clock::Command::ToggleTimer,
                );
                add("Сбросить таймер".into(), clock::Command::ResetTimer);
                add(
                    if timers.stopwatch.running() {
                        "Приостановить секундомер"
                    } else {
                        "Запустить секундомер"
                    }
                    .into(),
                    clock::Command::ToggleWatch,
                );
                add("Сбросить секундомер".into(), clock::Command::ResetWatch);
            }
        }
    }
}

impl Panel {
    fn pad_call(&self, app: &Launcher, cx: &App) -> Option<(u64, usize, CallState, bool)> {
        if self.pad.modal()
            || self.workspace.confirm_exit.is_some()
            || self.workspace.closing_overlay.is_some()
            || self.notes.deleting.is_some()
            || self.chat.dialog.as_ref().is_some_and(|d| {
                d.call_prompt.is_some() || matches!(d.invite, Invite::Review(..))
            })
            || app.incoming_alert().is_some()
        {
            return None;
        }
        let (id, i, state) = app.overlay_call_for_game(&self.session.uid, cx)?;
        let deafened = matches!(state, CallState::Live { .. }) && app.overlay_deafened(id, cx);
        Some((id, i, state, deafened))
    }

    pub(super) fn pad_review_message(&mut self, cx: &Context<Self>) {
        self.pad_actions(true, cx);
        if let Some(menu) = &mut self.pad.menu {
            menu.items
                .retain(|(_, item)| !matches!(item, Command::Voice(..)));
            if let Some(index) = menu.items.iter().position(|(_, item)| {
                matches!(item, Command::Activate(Intent::Dialog(_, Dialog::Send(_))))
            }) {
                menu.title = "Отправить сообщение?";
                menu.selected = index;
            }
        }
    }

    fn pad_confirm(&mut self, title: &'static str, label: String, intent: Intent) {
        let mut menu = Menu::new(title, self.pad_window());
        menu.add("Отмена", Command::Cancel);
        menu.intent(label, intent);
        self.pad.menu = Some(menu);
    }

    pub(super) fn pad_confirm_exit(&mut self, ticket: Instant) {
        self.pad_confirm(
            "Выйти из игры?",
            "Выйти из игры".into(),
            Intent::ConfirmExit(ticket),
        );
    }

    pub(super) fn pad_actions(&mut self, contextual: bool, cx: &Context<Self>) {
        let app = self.owner.read(cx);
        let win = self.pad_window();
        let mut menu = Menu::new("Оверлей DASH", win);
        if let Some((i, token)) = app.incoming_alert() {
            menu.title = "Входящий звонок Steam";
            menu.add("Назад", Command::Cancel);
            menu.add(
                format!("Ответить · {}", app.friend_label(i)),
                Command::Answer(token, true),
            );
            menu.add("Отклонить", Command::Answer(token, false));
        } else if let Some(win) = win.filter(|_| contextual) {
            menu.title = win.title();
            menu.calls(self, app, cx);
            menu.contextual(self, win, app, cx);
            if self.workspace.active {
                if matches!(
                    win,
                    Win::Friends | Win::Guides | Win::Photos | Win::Awards | Win::Notes
                ) {
                    menu.add(
                        if self.workspace.expanded == Some(win) {
                            "Обычный размер"
                        } else {
                            "Развернуть окно"
                        },
                        Command::Expand(win),
                    );
                }
                if self.workspace.expanded != Some(win) {
                    menu.add("Переместить окно", Command::Move(win));
                }
                menu.intent("Закрыть окно", Intent::CloseWin(win));
            }
        } else {
            menu.intent("Вернуться в игру", Intent::Resume);
            menu.calls(self, app, cx);
            if self.album_owner(app).is_some() {
                menu.add("Сделать снимок", Command::Capture);
            }
            for section in self.pad_windows(app) {
                menu.add(section.title(), Command::Window(section));
            }
            menu.intent("Игра в DASH", Intent::Game);
            if self.guide_app(app).is_some() {
                menu.intent("Сообщество", Intent::Community);
            }
            menu.add("Закрыть игру…", Command::ConfirmExit);
        }
        if !menu.items.is_empty() {
            self.pad.menu = Some(menu);
        }
    }

    pub(super) fn menu_button(&mut self, button: Button, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut menu) = self.pad.menu.take() else {
            return;
        };
        if menu.window != self.pad_window() || matches!(button, B | Back | Y | Start) {
            self.workspace.cancel_exit();
            self.notes.deleting = None;
            return;
        }
        let n = menu.items.len();
        if button != A || !menu.shown {
            let i = menu.selected;
            menu.selected = match button {
                Up => (i + n - 1) % n,
                Down => (i + 1) % n,
                LT | Left => i.saturating_sub(5),
                RT | Right => (i + 5).min(n - 1),
                _ => i,
            };
            if i != menu.selected {
                menu.shown = false;
            }
            self.pad.menu = Some(menu);
            return;
        }
        let (_, action) = menu.items.swap_remove(menu.selected);
        match action {
            Command::Window(win) => self.pad_open(win, w, cx),
            Command::Expand(win) => self.workspace.toggle_expand(win),
            Command::Move(win) => self.pad.moving = Some((win, self.window_origin(win, w))),
            Command::Type => self.open_keyboard(cx),
            Command::ClearAwards(version) => self.set_award_query("", version, cx),
            Command::Capture => {
                let _ = self.capture_game_frame(w, cx);
            }
            Command::Voice(id, action) => {
                // A stale "Cancel" must not hang up a call answered while the menu was open.
                let Some((current, _, state, deafened)) = self.pad_call(self.owner.read(cx), cx)
                else {
                    return;
                };
                if current != id || !CallAction::choices(state, deafened).any(|a| a == action) {
                    return;
                }
                match action {
                    CallAction::Chat => self.active_call_chat(id, w, cx),
                    CallAction::Mute(mute) => self.active_call_action(id, Some(mute), w, cx),
                    CallAction::Deafen(value) => self.active_call_deafen(id, value, w, cx),
                    CallAction::HangUp | CallAction::Cancel => {
                        self.active_call_action(id, None, w, cx)
                    }
                }
            }
            Command::Answer(token, accept) => self.reply_to_call(token, accept, w, cx),
            Command::Star(target, change) => self.toggle_friend_star(&target, change, w, cx),
            Command::Mute(ticket, target, change) => {
                self.toggle_chat_notifications(ticket, &target, change, w, cx)
            }
            Command::Switch(ticket, target) => self.switch_chat(ticket, &target, w, cx),
            Command::ConfirmExit => {
                if !self.workspace.active && self.album.open() {
                    self.close_album(w, cx);
                }
                self.activate(&Intent::ExitGame, w, cx);
                if let Some(ticket) = self.workspace.confirm_exit {
                    self.pad_confirm_exit(ticket);
                }
            }
            Command::Cancel => {
                self.notes.deleting = None;
                self.workspace.cancel_exit();
            }
            Command::Activate(Intent::DeleteNote(i, text)) if !self.notes.confirming(i, &text) => {
                let action = Intent::DeleteNote(i, text.clone());
                self.activate(&action, w, cx);
                if self.notes.confirming(i, &text) {
                    self.pad_confirm("Удалить заметку?", format!("Удалить · {text}"), action);
                }
            }
            Command::Activate(intent) => self.activate(&intent, w, cx),
        }
    }
}
