use super::*;
use crate::voice::{Call, State as CallState};

#[derive(Clone, Copy)]
pub(super) struct VoicePanel {
    pub(super) peer: Peer,
    pub(super) copied: bool,
    pub(super) outcome: Option<Result<(), &'static str>>,
}

impl VoicePanel {
    pub(super) fn new(peer: Peer) -> Self {
        Self {
            peer,
            copied: false,
            outcome: None,
        }
    }
}

// The same game can be restarted with the same uid. Its overlay clock is
// specific to one observed run, including a brief handoff between processes.
struct GameCall {
    uid: String,
    instance: Option<Instant>,
    profile: u64,
    steam: (Option<u64>, u64),
}

impl GameCall {
    fn bind(app: &Launcher, uid: &str) -> Option<Self> {
        if uid.is_empty() || app.rt.prefs.disable_overlay {
            return None;
        }
        let instance = if app.demo && app.games.iter().any(|g| g.uid == uid) {
            None
        } else {
            Some(app.voice_game_instance(uid)?)
        };
        Some(Self {
            uid: uid.to_owned(),
            instance,
            profile: app.rt.profile_key,
            steam: (app.rt.steam.id, app.rt.steam.generation),
        })
    }

    fn current(&self, app: &Launcher) -> bool {
        !app.rt.prefs.disable_overlay
            && app.rt.messenger.game_voice.is_some()
            && self.profile == app.rt.profile_key
            && self.steam == (app.rt.steam.id, app.rt.steam.generation)
            && match self.instance {
                Some(start) => app.voice_game_instance(&self.uid) == Some(start),
                None => app.demo && app.games.iter().any(|g| g.uid == self.uid),
            }
    }
}

// One messenger owns the microphone and the weak polling task. The game and
// the optional desktop window share that entity until this exact call ends.
pub(super) struct ActiveCall {
    id: u64,
    pub(super) peer: Peer,
    pub(super) state: CallState,
    game: Option<GameCall>,
    // While deafened the UI shows the effective mute. Keep the prior value
    // for the simulated media path and to notice changes with the mic muted.
    mute_before_deafen: Option<bool>,
    remote_speaking: bool,
    sound: sound::Ring,
    media: Option<(Call, Task<()>)>,
}

impl ActiveCall {
    fn next_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    #[cfg(feature = "previews")]
    pub(super) fn preview(peer: Peer) -> Self {
        let now = Instant::now();
        Self {
            id: Self::next_id(),
            peer,
            state: CallState::Live {
                since: now.checked_sub(Duration::from_secs(83)).unwrap_or(now),
                muted: false,
            },
            game: None,
            mute_before_deafen: None,
            remote_speaking: false,
            sound: sound::Ring::default(),
            media: None,
        }
    }

    fn current(&self, app: &Launcher) -> bool {
        if self.game.as_ref().is_some_and(|game| !game.current(app)) {
            return false;
        }
        match &self.media {
            Some((call, _)) => app
                .rt
                .steam
                .social
                .as_ref()
                .is_some_and(|social| call.current(social, app.rt.user, self.peer.1)),
            None => cfg!(feature = "previews") && app.demo,
        }
    }

    pub(super) fn deafened(&self) -> bool {
        self.media.as_ref().map_or_else(
            || self.mute_before_deafen.is_some(),
            |(call, _)| call.deafened(),
        )
    }

    pub(super) fn speaking(&self) -> bool {
        self.remote_speaking && matches!(self.state, CallState::Live { .. }) && !self.deafened()
    }
}

impl Launcher {
    fn dial_steam_friend(&self, peer: Peer) -> Result<Call, &'static str> {
        let social = self.rt.steam.social.clone().ok_or("Нет связи со Steam")?;
        let result = crate::voice::start(social, self.rt.user, peer.1);
        if result.is_err() {
            self.chat_failure_sound(peer);
        }
        result
    }

    fn voice_messenger(&self, cx: &App) -> Option<Entity<Messenger>> {
        self.rt.messenger.game_voice.clone().or_else(|| {
            self.rt
                .messenger
                .window
                .and_then(|window| window.entity(cx).ok())
        })
    }

    // Called at an explicit exit or final shutdown, never just on hide. An
    // outstanding save or Steam handoff can keep the process alive afterwards.
    pub(crate) fn end_voice_on_quit(&mut self, cx: &mut Cx) {
        let owner = cx.entity();
        let chat = self.voice_messenger(cx);
        self.rt.messenger.clear_rings();
        self.rt.messenger.game_voice_watch = None;
        self.rt.messenger.game_voice = None;
        self.rt.messenger.game_voice_error = None;
        if let Some(chat) = chat {
            chat.update(cx, |chat, cx| {
                if chat.owner == owner {
                    chat.call = None;
                    chat.voice = None;
                    cx.notify();
                }
            });
        }
    }

    pub(crate) fn overlay_call_error(&self) -> Option<&'static str> {
        self.rt
            .messenger
            .game_voice_error
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(12))
            .map(|(_, error)| error)
    }

    /// Called only on a confirmed outgoing call or an explicit answer.
    /// Keep the messenger alive even if its desktop window closes mid-call.
    pub(crate) fn connect_overlay_call(
        &mut self,
        peer: Peer,
        game: &str,
        answer: Option<u64>,
        cx: &mut Cx,
    ) -> Result<(), &'static str> {
        const OFFLINE: &str = "Нет связи со Steam";
        const BUSY: &str = "Уже идёт звонок";
        if peer.0 != Store::Steam || self.peer_index(peer).is_none() {
            return Err(OFFLINE);
        }
        let binding = GameCall::bind(self, game).ok_or("Игра уже завершена")?;
        if self.rt.messenger.opening || self.rt.messenger.rings.answering() {
            return Err("Мессенджер занят. Повторите попытку");
        }
        if let Some(token) = answer {
            if self
                .incoming_alert()
                .is_none_or(|(i, t)| t != token || self.peer(i) != peer)
            {
                return Err("Звонок уже завершён");
            }
        } else {
            if self.demo || cfg!(any(test, feature = "previews")) {
                return Err("В демонстрации звонки отключены");
            }
            if self.incoming_alert().is_some() {
                return Err("Сначала ответьте на входящий звонок");
            }
            if !self.can_message(peer) || self.rt.user == peer.1 || !dash_cm::is_person(peer.1) {
                return Err(OFFLINE);
            }
        }
        let owner = cx.entity();
        let chat = self
            .voice_messenger(cx)
            .unwrap_or_else(|| cx.new(|cx| Messenger::build(owner.clone(), cx)));
        self.rt.messenger.game_voice_error = None;
        let result = chat.update(cx, |chat, cx| {
            if chat.owner != owner || chat.call.is_some() {
                return Err(BUSY);
            }
            chat.validate(self);
            // The game confirmed this friend independently of the desktop
            // text editor. Never retarget an open draft or start a history read.
            if chat.call_contact(self, peer).is_none() {
                return Err(OFFLINE);
            }
            if let Some(token) = answer {
                self.answer_in_game(token, peer, chat, cx);
            } else {
                let call = self.dial_steam_friend(peer)?;
                chat.install_call(peer, Ok(call), cx);
            }
            if let Some(active) = &mut chat.call {
                active.game = Some(binding);
                Ok(active.id)
            } else {
                Err(chat.voice.and_then(|v| v.outcome?.err()).unwrap_or(OFFLINE))
            }
        });
        let id = result.inspect_err(|&error| {
            self.rt.messenger.game_voice_error = Some((Instant::now(), error));
            cx.notify();
        })?;
        self.rt.messenger.game_voice = Some(chat.clone());
        let mut observed = None;
        self.rt.messenger.game_voice_watch = Some(cx.observe(&chat, move |app, chat, cx| {
            if app.rt.messenger.game_voice.as_ref() != Some(&chat) {
                return;
            }
            let chat = chat.read(cx);
            if let Some(active) = chat.call.as_ref().filter(|active| active.id == id) {
                // Owner notifications also validate the messenger. Repaint the
                // overlay only on a real audio change to avoid a feedback loop.
                let state = (active.state, active.deafened());
                if observed != Some(state) {
                    observed = Some(state);
                    cx.notify();
                }
            } else {
                app.rt.messenger.game_voice = None;
                app.rt.messenger.game_voice_watch = None;
                cx.notify();
            }
        }));
        cx.notify();
        Ok(())
    }

    // The overlay only borrows a snapshot. Keeping the audio engine in the
    // messenger also keeps hang-up and account changes single-sourced.
    pub(crate) fn overlay_steam_call(&self, cx: &App) -> Option<(u64, usize, CallState)> {
        self.voice_messenger(cx)?.read(cx).overlay_call_snapshot(self)
    }

    // A desktop call still belongs to the selected thread, so opening
    // another contact would hang up. Game calls keep their own recipient.
    pub(crate) fn desktop_call_blocks_chat(&self, peer: Peer, cx: &App) -> bool {
        self.voice_messenger(cx).is_some_and(|chat| {
            let chat = chat.read(cx);
            chat.call
                .as_ref()
                .is_some_and(|active| active.game.is_none() && active.peer != peer)
                && chat.overlay_call_snapshot(self).is_some()
        })
    }

    pub(crate) fn overlay_call_for_game(
        &self,
        uid: &str,
        cx: &App,
    ) -> Option<(u64, usize, CallState)> {
        let chat = self.voice_messenger(cx)?;
        let chat = chat.read(cx);
        if chat
            .call
            .as_ref()?
            .game
            .as_ref()
            .is_some_and(|game| game.uid != uid)
        {
            return None;
        }
        chat.overlay_call_snapshot(self)
    }

    pub(crate) fn overlay_deafened(&self, id: u64, cx: &App) -> bool {
        self.live_call_flag(id, cx, ActiveCall::deafened)
    }

    pub(crate) fn overlay_speaking(&self, id: u64, cx: &App) -> bool {
        self.live_call_flag(id, cx, ActiveCall::speaking)
    }

    fn live_call_flag(&self, id: u64, cx: &App, flag: fn(&ActiveCall) -> bool) -> bool {
        self.voice_messenger(cx).is_some_and(|chat| {
            let chat = chat.read(cx);
            matches!(chat.overlay_call_snapshot(self), Some((current, _, CallState::Live { .. })) if current == id)
                && chat.call.as_ref().is_some_and(flag)
        })
    }

    pub(crate) fn deafen_overlay_call(
        owner: &Entity<Self>,
        id: u64,
        deafened: bool,
        cx: &mut App,
    ) -> bool {
        let Some(chat) = owner.read(cx).voice_messenger(cx) else {
            return false;
        };
        chat.update(cx, |chat, cx| {
            chat.owner == *owner && chat.apply_deafen(id, deafened, cx)
        })
    }

    pub(crate) fn control_overlay_call(
        owner: &Entity<Self>,
        id: u64,
        mute: Option<bool>,
        cx: &mut App,
    ) -> bool {
        let Some(chat) = owner.read(cx).voice_messenger(cx) else {
            return false;
        };
        chat.update(cx, |chat, cx| {
            chat.owner == *owner && chat.apply_overlay_control(id, mute, cx)
        })
    }
}

impl Messenger {
    pub(super) fn overlay_call_snapshot(&self, app: &Launcher) -> Option<(u64, usize, CallState)> {
        let active = self.call.as_ref()?;
        let index = self.voice_target(app, active.peer)?;
        if !active.current(app) {
            return None;
        }
        let state = active
            .media
            .as_ref()
            .map_or(active.state, |(call, _)| call.state());
        match state {
            CallState::Ended | CallState::Failed(_) => None,
            _ => Some((active.id, index, state)),
        }
    }

    pub(super) fn apply_deafen(
        &mut self,
        id: u64,
        deafened: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((current, _, CallState::Live { muted, .. })) =
            self.overlay_call_snapshot(self.owner.read(cx))
        else {
            return false;
        };
        let Some(active) = &mut self.call else {
            return false;
        };
        if current != id || active.deafened() == deafened {
            return false;
        }
        if let Some((call, _)) = &active.media {
            call.deafen(deafened);
        } else if let CallState::Live { muted: mic, .. } = &mut active.state {
            *mic = deafened || active.mute_before_deafen.unwrap_or(muted);
            active.mute_before_deafen = deafened.then_some(muted);
        }
        cx.notify();
        true
    }

    pub(super) fn apply_overlay_control(
        &mut self,
        id: u64,
        mute: Option<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((current, _, state)) = self.overlay_call_snapshot(self.owner.read(cx)) else {
            return false;
        };
        if current != id {
            return false;
        }
        let Some(active) = &self.call else {
            return false;
        };
        let peer = active.peer;
        match mute {
            Some(_) if active.deafened() => return false,
            Some(value) if matches!(state, CallState::Live { muted, .. } if muted != value) => {
                self.mute_call(peer, value, cx)
            }
            Some(_) => return false,
            None => self.hang_up(peer, cx),
        }
        true
    }

    fn voice_target(&self, app: &Launcher, peer: Peer) -> Option<usize> {
        let in_game = self
            .call
            .as_ref()
            .is_some_and(|active| active.game.is_some() && active.peer == peer);
        if !in_game && self.selected != Some(peer) {
            return None;
        }
        self.call_contact(app, peer)
    }

    fn call_contact(&self, app: &Launcher, peer: Peer) -> Option<usize> {
        if peer.0 != Store::Steam || self.accounts.changed(app, Store::Steam) {
            return None;
        }
        if !app.demo {
            let (owner, _) = app.chat_profile()?;
            if owner == peer.1 || !dash_cm::is_person(peer.1) || !app.can_message(peer) {
                return None;
            }
            let friend = app.rt.steam.people.get(&peer.1)?;
            if (friend.store, friend.id) != peer {
                return None;
            }
        }
        app.peer_index(peer)
    }

    pub(super) fn voice_friend(&self, app: &Launcher, peer: Peer) -> Option<usize> {
        if self.call.is_some() || self.pad.typing || self.thread.reactions.picker.is_some() {
            return None;
        }
        self.voice_target(app, peer)
    }

    pub(super) fn validate_voice(&mut self, app: &Launcher) {
        if self.call.as_ref().is_some_and(|active| {
            self.voice_target(app, active.peer).is_none() || !active.current(app)
        }) {
            self.call = None;
        }
        if self
            .voice
            .is_some_and(|panel| self.voice_friend(app, panel.peer).is_none())
        {
            self.voice = None;
        }
    }

    pub(super) fn show_voice(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.voice.is_none() && self.voice_friend(self.owner.read(cx), peer).is_some() {
            self.thread.cancel_read();
            self.voice = Some(VoicePanel::new(peer));
            cx.notify();
        }
    }

    pub(super) fn dismiss_voice(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.voice.is_some_and(|panel| panel.peer == peer) {
            self.voice = None;
            cx.notify();
        }
    }

    pub(super) fn start_call(&mut self, peer: Peer, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        if cfg!(any(test, feature = "previews"))
            || app.demo
            || !self.voice.is_some_and(|panel| panel.peer == peer)
            || self.voice_friend(app, peer).is_none()
        {
            return;
        }
        let result = app.dial_steam_friend(peer);
        self.install_call(peer, result, cx);
    }

    pub(super) fn install_call(
        &mut self,
        peer: Peer,
        result: Result<Call, &'static str>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(call) => {
                let poll = cx.spawn(async move |weak, cx| {
                    let mut elapsed = 0;
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;
                        if !matches!(
                            weak.update(cx, |chat, cx| chat.poll_call(&mut elapsed, cx)),
                            Ok(true)
                        ) {
                            break;
                        }
                    }
                });
                self.voice = None;
                self.call = Some(ActiveCall {
                    id: ActiveCall::next_id(),
                    peer,
                    state: call.state(),
                    game: None,
                    mute_before_deafen: None,
                    remote_speaking: false,
                    sound: sound::Ring::default(),
                    media: Some((call, poll)),
                });
            }
            Err(error) => {
                self.voice = Some(VoicePanel {
                    outcome: Some(Err(error)),
                    ..VoicePanel::new(peer)
                });
            }
        }
        cx.notify();
    }

    fn poll_call(&mut self, elapsed: &mut u64, cx: &mut Context<Self>) -> bool {
        self.validate_voice(self.owner.read(cx));
        let Some(active) = &mut self.call else {
            cx.notify();
            return false;
        };
        let (state, deafened) = active.media.as_ref().map_or_else(
            || (active.state, active.deafened()),
            |(call, _)| call.snapshot(),
        );
        let speaking = matches!(state, CallState::Live { .. })
            && !deafened
            && active.media.as_ref().is_some_and(|(call, _)| call.speaking());
        let speech_changed = speaking != active.remote_speaking;
        if speech_changed {
            active.remote_speaking = speaking;
            // Speech is ephemeral. Invalidate only the open panel, after GPUI
            // releases this messenger, without waking the launcher's observers.
            if let Some(panel) = crate::overlay::overlay_window(cx) {
                cx.defer(move |cx| {
                    let _ = panel.update(cx, |_, _, cx| cx.notify());
                });
            }
        }
        let sound_changed = deafened != active.mute_before_deafen.is_some();
        if sound_changed {
            active.mute_before_deafen =
                deafened.then_some(matches!(active.state, CallState::Live { muted: true, .. }));
        }
        let level = if state == CallState::Calling {
            self.owner.read(cx).call_sound_level(active.peer)
        } else {
            0
        };
        active.sound.outgoing(level);
        let seconds = match state {
            CallState::Live { since, .. } => since.elapsed().as_secs(),
            _ => 0,
        };
        // Check for mute acknowledgements promptly. Repaint the conversation
        // only for a state change or a new second on the timer.
        if active.state != state
            || sound_changed
            || *elapsed != seconds
            || (speech_changed
                && self.owner.read(cx).rt.messenger.window.is_some()
                && cx.windows().into_iter().any(|w| w.downcast::<Messenger>().is_some()))
        {
            active.state = state;
            *elapsed = seconds;
            cx.notify();
        }
        let outcome = match state {
            CallState::Starting | CallState::Calling | CallState::Live { .. } => return true,
            CallState::Failed(error) => Err(error),
            CallState::Ended => Ok(()),
        };
        let peer = active.peer;
        let in_game = active.game.is_some();
        self.call = None;
        if let Err(error) = outcome {
            self.owner.read(cx).chat_failure_sound(peer);
            if in_game {
                let chat = cx.entity();
                self.owner.update(cx, |app, _| {
                    if app.rt.messenger.game_voice.as_ref() == Some(&chat) {
                        app.rt.messenger.game_voice_error = Some((Instant::now(), error));
                    }
                });
            }
        }
        // A game call can finish while the user is composing a message to
        // somebody else. Its result belongs to the overlay, not that editor.
        if in_game {
            cx.notify();
            return false;
        }
        if self.voice_friend(self.owner.read(cx), peer).is_some() {
            self.thread.cancel_read();
            self.voice = Some(VoicePanel {
                outcome: Some(outcome),
                ..VoicePanel::new(peer)
            });
        } else {
            self.hint = Some(outcome.err().unwrap_or("Звонок завершён"));
        }
        cx.notify();
        false
    }

    pub(super) fn mute_call(&mut self, peer: Peer, muted: bool, cx: &mut Context<Self>) {
        self.validate_voice(self.owner.read(cx));
        if let Some(active) = self.call.as_mut().filter(|active| active.peer == peer) {
            if active.deafened() {
                return;
            }
            if let Some((call, _)) = &active.media {
                if matches!(call.state(), CallState::Live { .. }) {
                    call.mute(muted);
                    active.state = call.state();
                }
            } else if let CallState::Live { muted: value, .. } = &mut active.state {
                *value = muted;
            }
        }
        cx.notify();
    }

    pub(super) fn hang_up(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.call.as_ref().is_some_and(|active| active.peer == peer) {
            self.call = None;
            cx.notify();
        }
    }

    pub(super) fn copy_voice_name(&mut self, peer: Peer, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        let Some(i) = self.voice_friend(app, peer) else {
            return;
        };
        if let Some(panel) = self.voice.as_mut().filter(|v| v.peer == peer) {
            let name = app.rt.contacts[i].name.clone();
            cx.write_to_clipboard(ClipboardItem::new_string(name));
            panel.copied = true;
            cx.notify();
        }
    }

    pub(super) fn open_web_chat(&mut self, peer: Peer, cx: &mut Context<Self>) {
        if self.voice.is_some_and(|v| v.peer == peer)
            && self.voice_friend(self.owner.read(cx), peer).is_some()
        {
            self.dismiss_voice(peer, cx);
            // Steam Chat picks its account in the browser. Never append the
            // contact, credentials, conversation or draft to this URL.
            self.owner.update(cx, |app, cx| {
                app.open_link("https://steamcommunity.com/chat/".into(), cx);
            });
        }
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::{runtime, ActiveCall, CallState, Instant, Launcher, Messenger, Store};
    use gpui::{point, px, size, AppContext, Modifiers};

    #[gpui::test]
    fn background_call_releases_media_when_game_session_ends(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].store = Store::Steam;
            app.rt.contacts[0].id = 41;
            app
        });
        let chat = owner.update(cx, |a, cx| {
            let token = a.preview_incoming(0);
            let game = a.games[0].uid.clone();
            a.connect_overlay_call(a.peer(0), &game, Some(token), cx)
                .unwrap();
            a.rt.messenger.game_voice.as_ref().unwrap().downgrade()
        });
        cx.run_until_parked();
        assert!(chat.upgrade().is_some());
        owner.update(cx, |a, cx| {
            a.rt.prefs.disable_overlay = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(chat.upgrade().is_none());
        owner.read_with(cx, |a, cx| {
            assert!(a.overlay_steam_call(cx).is_none());
            assert!(a.rt.messenger.game_voice_watch.is_none());
        });
    }

    #[gpui::test]
    fn game_call_uses_no_window_and_messages_adopts_it(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].store = Store::Steam;
            app.rt.contacts[0].id = 41;
            app.rt.contacts[1].store = Store::Epic;
            app.rt.contacts[1].id = 41;
            app
        });
        let (peer, id, entity) = owner.update(cx, |a, cx| {
            let peer = a.peer(0);
            let uid = a.games[0].uid.clone();
            let token = a.preview_incoming(0);
            assert!(a
                .connect_overlay_call(peer, &uid, Some(token + 1), cx)
                .is_err());
            assert!(a
                .connect_overlay_call(peer, "missing-game", Some(token), cx)
                .is_err());
            assert!(a.rt.messenger.game_voice.is_none());
            a.connect_overlay_call(peer, &uid, Some(token), cx).unwrap();
            assert!(a.rt.messenger.window.is_none());
            let id = a.overlay_steam_call(cx).unwrap().0;
            let entity = a.rt.messenger.game_voice.as_ref().unwrap().entity_id();
            (peer, id, entity)
        });
        cx.run_until_parked();
        for target in [peer, (Store::Epic, peer.1)] {
            owner.update(cx, |a, cx| a.open_messenger(target.0, target.1, cx));
            cx.run_until_parked();
            let handle = owner.read_with(cx, |a, cx| {
                let handle = a.rt.messenger.window.unwrap();
                assert_eq!(handle.entity(cx).unwrap().entity_id(), entity);
                assert_eq!(handle.read(cx).unwrap().selected, Some(target));
                let uid = &a.games[0].uid;
                let (current, i, _) = a.overlay_call_for_game(uid, cx).unwrap();
                assert_eq!((current, a.peer(i)), (id, peer));
                assert!(a.overlay_call_for_game("other-game", cx).is_none());
                handle
            });
            handle.update(cx, |_, w, _| w.remove_window()).unwrap();
            cx.run_until_parked();
            owner.read_with(cx, |a, cx| {
                assert_eq!(a.rt.messenger.game_voice.as_ref().unwrap().entity_id(), entity);
                assert_eq!(a.overlay_steam_call(cx).unwrap().0, id);
            });
        }
        cx.update(|cx| assert!(Launcher::control_overlay_call(&owner, id, Some(true), cx)));
        cx.update(|cx| assert!(Launcher::control_overlay_call(&owner, id, None, cx)));
        cx.run_until_parked();
        owner.read_with(cx, |a, cx| {
            assert!(a.overlay_steam_call(cx).is_none());
            assert!(a.rt.messenger.game_voice.is_none());
            assert!(a.rt.messenger.game_voice_watch.is_none());
        });
    }

    #[gpui::test]
    fn game_call_answer_preserves_the_open_desktop_recipient_and_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        let caller = (Store::Steam, 41);
        let recipient = (Store::Epic, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].store = caller.0;
            app.rt.contacts[0].id = caller.1;
            app.rt.contacts[1].store = recipient.0;
            app.rt.contacts[1].id = recipient.1;
            app
        });
        owner.update(cx, |a, cx| a.open_messenger(recipient.0, recipient.1, cx));
        cx.run_until_parked();
        let handle = owner.read_with(cx, |a, _| a.rt.messenger.window.unwrap());
        let chat = handle.entity(cx).unwrap();
        let revision = chat.update(cx, |m, _| {
            m.drafts.get_mut(&recipient).unwrap().text = "Только для Epic".into();
            m.search.text = "друг".into();
            m.revision
        });
        let id = owner.update(cx, |a, cx| {
            let uid = a.games[0].uid.clone();
            let token = a.preview_incoming(0);
            assert!(a
                .connect_overlay_call(caller, &uid, Some(token + 1), cx)
                .is_err());
            a.connect_overlay_call(caller, &uid, Some(token), cx).unwrap();
            let (id, index, _) = a.overlay_call_for_game(&uid, cx).unwrap();
            assert_eq!(a.peer(index), caller);
            assert!(!a.desktop_call_blocks_chat(recipient, cx));
            id
        });
        cx.run_until_parked();
        let unchanged = |m: &Messenger| {
            assert_eq!(m.selected, Some(recipient));
            assert_eq!(m.revision, revision);
            assert_eq!(m.search.text, "друг");
            assert_eq!(m.drafts[&recipient].text, "Только для Epic");
        };
        chat.read_with(cx, |m, _| unchanged(m));
        cx.update(|cx| {
            assert!(Launcher::control_overlay_call(&owner, id, Some(true), cx));
            assert!(Launcher::control_overlay_call(&owner, id, None, cx));
        });
        cx.run_until_parked();
        owner.read_with(cx, |a, cx| {
            let current = a.rt.messenger.window.unwrap();
            assert_eq!(current.entity(cx).unwrap().entity_id(), chat.entity_id());
            unchanged(current.read(cx).unwrap());
            assert!(a.overlay_steam_call(cx).is_none());
        });
        owner.update(cx, |a, cx| {
            let uid = a.games[0].uid.clone();
            let token = a.preview_incoming(0);
            a.connect_overlay_call(caller, &uid, Some(token), cx).unwrap();
        });
        chat.update(cx, |m, cx| {
            m.hint = Some("Подсказка переписки");
            m.call.as_mut().unwrap().state = CallState::Failed("Обрыв связи");
            assert!(!m.poll_call(&mut 0, cx));
        });
        cx.run_until_parked();
        chat.read_with(cx, |m, _| {
            unchanged(m);
            assert!(m.voice.is_none());
            assert_eq!(m.hint, Some("Подсказка переписки"));
        });
        owner.read_with(cx, |a, _| {
            assert_eq!(a.overlay_call_error(), Some("Обрыв связи"));
            assert!(a.rt.messenger.game_voice.is_none());
        });
    }

    #[gpui::test]
    fn game_call_in_existing_window_stops_on_account_or_game_change(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].store = Store::Steam;
            app.rt.contacts[0].id = 41;
            app
        });
        owner.update(cx, |a, cx| a.open_messenger(Store::Steam, 41, cx));
        cx.run_until_parked();
        let handle = owner.read_with(cx, |a, _| a.rt.messenger.window.unwrap());
        for change_game in [false, true] {
            let id = owner.update(cx, |a, cx| {
                let uid = a.games[0].uid.clone();
                let token = a.preview_incoming(0);
                a.connect_overlay_call(a.peer(0), &uid, Some(token), cx).unwrap();
                assert_eq!(
                    handle.entity(cx).unwrap().entity_id(),
                    a.rt.messenger.game_voice.as_ref().unwrap().entity_id()
                );
                a.overlay_steam_call(cx).unwrap().0
            });
            handle
                .update(cx, |chat, _, cx| {
                    chat.select(None, owner.read(cx));
                    assert_eq!(chat.call.as_ref().unwrap().id, id);
                })
                .unwrap();
            owner.update(cx, |a, cx| {
                if change_game {
                    a.games.remove(0);
                } else {
                    a.rt.steam.generation += 1;
                }
                cx.notify();
            });
            cx.run_until_parked();
            owner.read_with(cx, |a, cx| {
                assert!(a.overlay_steam_call(cx).is_none());
                assert!(a.rt.messenger.game_voice.is_none());
                assert!(a.rt.messenger.game_voice_watch.is_none());
                assert!(handle.read(cx).unwrap().call.is_none());
            });
            cx.update(|cx| assert!(!Launcher::deafen_overlay_call(&owner, id, true, cx)));
        }
    }

    #[gpui::test]
    fn game_call_quit_drops_media_even_with_messages_open(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].store = Store::Steam;
            app.rt.contacts[0].id = 41;
            app
        });
        owner.update(cx, |a, cx| a.open_messenger(Store::Steam, 41, cx));
        cx.run_until_parked();
        let id = owner.update(cx, |a, cx| {
            let uid = a.games[0].uid.clone();
            let token = a.preview_incoming(0);
            a.connect_overlay_call(a.peer(0), &uid, Some(token), cx).unwrap();
            a.overlay_steam_call(cx).unwrap().0
        });
        owner.update(cx, |a, cx| {
            a.end_voice_on_quit(cx);
            a.end_voice_on_quit(cx);
            assert!(a.overlay_steam_call(cx).is_none());
            assert!(a.rt.messenger.game_voice.is_none());
            assert!(a.rt.messenger.game_voice_watch.is_none());
            assert!(a.rt.messenger.window.unwrap().read(cx).unwrap().call.is_none());
            a.preview_incoming(0);
            assert!(a.incoming_alert().is_some());
            a.end_voice_on_quit(cx);
            assert!(a.incoming_alert().is_none());
        });
        cx.run_until_parked();
        cx.update(|cx| assert!(!Launcher::control_overlay_call(&owner, id, Some(false), cx)));
    }

    #[gpui::test]
    fn overlay_controls_are_bound_to_this_call_and_its_steam_session(
        cx: &mut gpui::TestAppContext,
    ) {
        let peer = (Store::Steam, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].id = peer.1;
            app
        });
        owner.update(cx, |app, cx| app.open_messenger(peer.0, peer.1, cx));
        cx.run_until_parked();
        let handle = owner.read_with(cx, |a, _| a.rt.messenger.window.unwrap());
        let chat = handle.entity(cx).unwrap();
        let make_call = |m: &mut Messenger, _: &mut gpui::Context<Messenger>| {
            let call = ActiveCall::preview(peer);
            let id = call.id;
            m.call = Some(call);
            id
        };
        let old = chat.update(cx, make_call);
        let id = chat.update(cx, make_call);
        assert_ne!(old, id);
        owner.read_with(cx, |a, cx| {
            assert!(!a.desktop_call_blocks_chat(peer, cx));
            assert!(a.desktop_call_blocks_chat((Store::Epic, peer.1), cx));
        });
        assert!(!owner.read_with(cx, |a, cx| a.overlay_speaking(id, cx)));
        chat.update(cx, |m, _| m.call.as_mut().unwrap().remote_speaking = true);
        cx.update(|cx| {
            assert!(!Launcher::control_overlay_call(&owner, old, None, cx));
            assert!(!Launcher::control_overlay_call(&owner, old, Some(true), cx));
            assert!(!Launcher::deafen_overlay_call(&owner, old, true, cx));
            assert!(!owner.read(cx).overlay_speaking(old, cx));
            assert!(owner.read(cx).overlay_speaking(id, cx));
            assert_eq!(owner.read(cx).overlay_call_for_game("game", cx).unwrap().0, id);
            assert!(Launcher::deafen_overlay_call(&owner, id, true, cx));
            assert!(owner.read(cx).overlay_deafened(id, cx));
            assert!(!owner.read(cx).overlay_speaking(id, cx));
            assert!(!owner.read(cx).overlay_deafened(old, cx));
            assert!(!Launcher::deafen_overlay_call(&owner, id, true, cx));
            assert!(!Launcher::control_overlay_call(&owner, id, Some(false), cx));
            assert!(Launcher::deafen_overlay_call(&owner, id, false, cx));
            assert!(!owner.read(cx).overlay_deafened(id, cx));
            assert!(Launcher::control_overlay_call(&owner, id, Some(true), cx));
            // A muted local microphone does not silence the remote speaker.
            assert!(owner.read(cx).overlay_speaking(id, cx));
            chat.update(cx, |m, cx| assert!(m.poll_call(&mut 0, cx)));
            assert!(!owner.read(cx).overlay_speaking(id, cx));
            assert!(Launcher::deafen_overlay_call(&owner, id, true, cx));
            assert!(Launcher::deafen_overlay_call(&owner, id, false, cx));
            assert!(matches!(
                owner.read(cx).overlay_steam_call(cx),
                Some((_, _, CallState::Live { muted: true, .. }))
            ));
            assert!(!Launcher::control_overlay_call(&owner, id, Some(true), cx));
            assert!(Launcher::control_overlay_call(&owner, id, Some(false), cx));
            assert!(Launcher::control_overlay_call(&owner, id, None, cx));
            assert!(owner.read(cx).overlay_steam_call(cx).is_none());
        });
        let next = chat.update(cx, make_call);
        owner.update(cx, |a, _| a.rt.steam.generation += 1);
        cx.update(|cx| {
            assert!(owner.read(cx).overlay_steam_call(cx).is_none());
            assert!(!Launcher::control_overlay_call(&owner, next, None, cx));
            assert!(!Launcher::control_overlay_call(
                &owner,
                next,
                Some(false),
                cx
            ));
        });
    }

    #[gpui::test]
    fn voice_controls_keep_drafts_and_drop_on_target_changes(cx: &mut gpui::TestAppContext) {
        let peer = (Store::Steam, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[0].id = peer.1;
            app.rt.contacts[1].id = peer.1;
            app.rt.messenger.requested = Some(peer);
            app
        });
        let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
        chat.update(ui, |me, cx| {
            me.call = Some(ActiveCall::preview(peer));
            me.show_voice(peer, cx);
            assert!(me.voice.is_none());
            cx.notify();
        });
        ui.simulate_resize(size(px(640.), px(440.)));
        ui.simulate_keystrokes("x");
        ui.simulate_click(point(px(456.), px(72.)), Modifiers::default());
        chat.update(ui, |me, cx| {
            assert_eq!(me.drafts[&peer].text, "x");
            me.select(Some(peer), owner.read(cx));
            assert!(matches!(
                me.call.as_ref().unwrap().state,
                CallState::Live { muted: true, .. }
            ));
            cx.notify();
        });
        ui.simulate_click(point(px(576.), px(72.)), Modifiers::default());
        chat.update(ui, |me, cx| {
            assert!(me.call.is_none());
            assert_eq!(me.drafts[&peer].text, "x");
            let mut elapsed = 0;
            for state in [CallState::Failed("Нет микрофона"), CallState::Ended] {
                let mut call = ActiveCall::preview(peer);
                call.state = state;
                me.call = Some(call);
                assert!(!me.poll_call(&mut elapsed, cx));
                assert!(me.call.is_none());
                assert!(me
                    .voice
                    .is_some_and(|p| p.peer == peer && p.outcome.is_some()));
                me.dismiss_voice(peer, cx);
            }
            me.call = Some(ActiveCall::preview(peer));
            me.choose((Store::Epic, peer.1), cx);
            assert!(me.call.is_none());
            me.choose(peer, cx);
            me.call = Some(ActiveCall::preview(peer));
            owner.update(cx, |app, _| app.rt.steam.generation += 1);
            me.validate(owner.read(cx));
            assert!(me.call.is_none() && me.voice.is_none());
        });
        owner.read_with(ui, |app, _| {
            assert!(app.rt.opened.is_empty() && app.rt.messenger.pending.is_empty());
        });
    }
}
