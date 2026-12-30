//! A live incoming event is the only trigger. Never turn a history sync or a
//! non-zero unread count into an alert. The popup receives no contact details.
use super::*;
use std::sync::Weak;

const BURST: Duration = Duration::from_millis(400);
// A busy foreground thread can deliver a batch several frames late. Allow
// scheduling jitter, never a new foreground registration or a history replay.
pub(super) const OPEN_WITHIN: Duration = Duration::from_secs(3);
const QUIET: Duration = Duration::from_secs(15);
pub(super) const VISIBLE: Duration = Duration::from_secs(3);
const EXPIRE: Duration = OPEN_WITHIN.saturating_add(VISIBLE);
const MAX_PEERS: usize = 8;

struct Scope {
    steam: Option<(u64, u64)>,
    epic: Option<([u8; 32], u64)>,
    instance: Instant,
    binding: Weak<hotkey::Bound>,
}

impl Scope {
    // Delivery can wait in a queue while the user changes applications.
    // Use the original arrival instant and reserve time for coalescing.
    fn accepts(&self, received: Instant, now: Instant) -> bool {
        self.instance <= received
            && self
                .binding
                .upgrade()
                .is_some_and(|active| active.registered <= received)
            && now
                .checked_duration_since(received)
                .is_some_and(|age| age < OPEN_WITHIN - BURST)
    }

    fn signed_in(&self, event: Incoming) -> bool {
        match event.source {
            Source::Steam(_) => self.steam.is_some(),
            Source::Epic => self.epic.is_some(),
        }
    }

    fn matches(&self, current: &Self, event: Incoming) -> bool {
        self.instance == current.instance
            && self.binding.ptr_eq(&current.binding)
            && self.binding.strong_count() > 0
            && match event.source {
                Source::Steam(_) => self.steam == current.steam,
                Source::Epic => self.epic == current.epic,
            }
    }
}

#[derive(Clone, Copy)]
enum Source {
    Steam((u32, u32)),
    Epic,
}

#[derive(Clone, Copy)]
struct Incoming {
    peer: u64,
    source: Source,
    received: Instant,
}

impl Incoming {
    fn key(self) -> (Store, u64) {
        let store = match self.source {
            Source::Steam(_) => Store::Steam,
            Source::Epic => Store::Epic,
        };
        (store, self.peer)
    }

    fn unread(self, app: &Launcher) -> bool {
        let peer = self.key();
        if app.chat_notifications_muted(peer.0, peer.1) {
            return false;
        }
        let count = app.rt.messenger.unread(peer.0, peer.1);
        if matches!(self.source, Source::Epic) {
            // The chat owner checks consent and the scoped live conversation.
            // Never copy the body into the alert or its popup.
            return count > 0 && app.epic_alert_text(peer).is_some();
        }
        // IncomingMessage and insert_messages already require FriendsList
        // membership. Persona names and UI contact rows can arrive later.
        // alert_scope checks the connected account and its generation.
        self.confirmed(
            app.rt
                .steam
                .social
                .as_ref()
                .and_then(|social| social.relation(self.peer)),
            count,
            app.history(peer),
        )
    }

    fn confirmed(
        self,
        relation: Option<dash_cm::Relation>,
        unread: usize,
        rows: &[steam_cm_protocol::ChatMessage],
    ) -> bool {
        relation == Some(dash_cm::Relation::Friend) && unread > 0 && self.present(rows)
    }

    fn present(self, rows: &[steam_cm_protocol::ChatMessage]) -> bool {
        let Source::Steam(stamp) = self.source else {
            return false;
        };
        stamp.0 != 0
            && rows.iter().rev().any(|m| {
                !m.from_local && m.steamid == self.peer && (m.timestamp, m.ordinal) == stamp
            })
    }
}

#[derive(Default)]
pub(super) struct Alerts {
    // Keep only an anonymous rate limit after the popup has gone away.
    last: Option<Instant>,
    pending: Option<(Scope, Vec<Incoming>)>,
    shown: Option<Instant>,
}

impl Alerts {
    pub fn dismiss(&mut self) {
        self.pending = None;
        self.shown = None;
    }

    fn presented(&mut self, ticket: Instant, start: Instant) -> bool {
        if self.last == Some(ticket) && self.pending.is_some() && self.shown.is_none() {
            self.shown = Some(start);
            return true;
        }
        false
    }

    fn delivery(&self, peer: (Store, u64), received: Instant) -> Option<(Instant, bool)> {
        let (_, events) = self.pending.as_ref()?;
        events
            .iter()
            .any(|e| e.key() == peer && e.received == received)
            .then_some((self.last?, self.shown.is_some()))
    }

    fn wait_for_popup(&mut self, ticket: Instant, now: Instant) -> Option<Duration> {
        if self.last != Some(ticket) || self.pending.is_none() || self.shown.is_some() {
            return None;
        }
        let age = now.saturating_duration_since(ticket);
        if age >= OPEN_WITHIN {
            // Invalidate a slow open_window before releasing its desktop copy.
            self.dismiss();
            return None;
        }
        Some(OPEN_WITHIN - age)
    }

    fn silence(&mut self, peer: (Store, u64)) {
        if let Some((_, events)) = &mut self.pending {
            events.retain(|e| e.key() != peer);
            if events.is_empty() {
                self.dismiss();
            }
        }
    }

    fn record(&mut self, now: Instant, scope: Scope, incoming: Incoming) -> bool {
        if !scope.signed_in(incoming) {
            return false;
        }
        if let Some(age) = self.last.map(|start| now.saturating_duration_since(start)) {
            if age < QUIET {
                if let Some((_, events)) = self
                    .pending
                    .as_mut()
                    .filter(|(old, _)| age < BURST && old.matches(&scope, incoming))
                {
                    if let Some(e) = events.iter_mut().find(|e| e.key() == incoming.key()) {
                        *e = incoming;
                    } else if events.len() < MAX_PEERS {
                        events.push(incoming);
                    }
                }
                return false;
            }
        }
        self.last = Some(now);
        self.shown = None;
        self.pending = Some((scope, vec![incoming]));
        true
    }

    fn eligible(
        &self,
        ticket: Instant,
        now: Instant,
        scope: &Scope,
        unread: impl Fn(Incoming) -> bool,
    ) -> bool {
        self.last == Some(ticket)
            && now.saturating_duration_since(ticket) < EXPIRE
            && self.pending.as_ref().is_some_and(|(active, hits)| {
                hits.iter()
                    .copied()
                    .any(|event| active.matches(scope, event) && unread(event))
            })
    }

    // Measure against the time the popup actually opened. A key pressed during
    // coalescing or queued before the card appeared remains an ordinary toggle.
    fn destination(
        &self,
        pressed: Instant,
        now: Instant,
        scope: &Scope,
        unread: impl Fn(Incoming) -> bool,
    ) -> Option<(Incoming, bool)> {
        let shown = self.shown?;
        if pressed < shown
            || pressed > now
            || now.duration_since(shown) >= VISIBLE
            || now.saturating_duration_since(self.last?) >= EXPIRE
        {
            return None;
        }
        let (active, hits) = self.pending.as_ref()?;
        let mut valid = hits
            .iter()
            .copied()
            .filter(|&e| active.matches(scope, e) && unread(e));
        Some((valid.next()?, valid.next().is_none()))
    }
}

pub(super) struct Destination {
    event: Incoming,
    target: chat::Target,
    instance: Instant,
    single: bool,
}

impl Destination {
    // Creating the overlay yields to the UI loop. An arrival for a previous
    // profile, game or friend must not open another conversation on return.
    pub(super) fn follow(self, panel: &mut Panel, window: &Window, cx: &mut Context<Panel>) {
        let app = panel.owner.read(cx);
        if clock::instance(app, &panel.session) != Some(self.instance)
            || !enabled(
                app.rt.prefs.overlay_messages,
                app.rt.prefs.disable_overlay,
                app.rt.accounts.steam_status(app.rt.user),
                false,
            )
            || !self.target.current(app)
            || !self.event.unread(app)
            || app.incoming_alert().is_some()
        {
            return;
        }
        panel.open_unread(&self.target, self.single, window, cx);
    }
}

fn enabled(opted_in: bool, disabled: bool, status: dash_cm::Status, panel: bool) -> bool {
    opted_in && !disabled && status != dash_cm::Status::Busy && !panel
}

// Never pass a friend, contact index or answer capability to a passive popup.
// The hotkey stays with the game. Only the interactive panel can answer.
#[derive(Clone)]
pub(super) struct CallNotice {
    token: u64,
    instance: Instant,
    binding: Weak<hotkey::Bound>,
    pub(super) shortcut: Shortcut,
}

impl CallNotice {
    fn matches(&self, scope: &Scope, shortcut: Shortcut) -> bool {
        scope.steam.is_some()
            && self.instance == scope.instance
            && self.shortcut == shortcut
            && hotkey::Bound::current(&self.binding, &scope.binding)
    }

    pub(super) fn current(&self, app: &Launcher, game: Surface, cx: &App) -> bool {
        app.call_notice_token() == Some(self.token)
            && app.alert_scope(cx).is_some_and(|(scope, foreground)| {
                game == foreground && self.matches(&scope, app.rt.prefs.overlay_shortcut)
            })
    }
}

impl Launcher {
    fn call_notice_token(&self) -> Option<u64> {
        if self.rt.prefs.disable_chat_alerts || self.agreement.is_some() {
            return None;
        }
        // incoming_alert revalidates the Steam owner, generation, request,
        // expiry, privacy and outstanding answer intent, including remote ends.
        let (index, token) = self.incoming_alert()?;
        let (store, id) = self.peer(index);
        (store == Store::Steam && !self.chat_notifications_muted(store, id)).then_some(token)
    }

    pub(crate) fn notify_overlay_call(&self, token: u64, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) || self.call_notice_token() != Some(token) {
            return;
        }
        let Some((scope, game)) = self.alert_scope(cx) else { return };
        if scope.steam.is_none() {
            return;
        }
        let notice = CallNotice {
            token,
            instance: scope.instance,
            binding: scope.binding,
            shortcut: self.rt.prefs.overlay_shortcut,
        };
        layout::notify_call(game, notice, cx);
    }

    /// Desktop previews must also stay off a game for which there is no
    /// registered shortcut (disabled, conflicting, or an ambiguous match).
    pub(crate) fn overlay_in_foreground(&self, cx: &App) -> bool {
        if overlay_window(cx).is_some()
            || self
                .rt
                .overlay
                .bound
                .upgrade()
                .is_some_and(|active| active.game.visible_foreground())
        {
            return true;
        }
        if self.rt.playing.is_empty() && self.rt.steam_game == 0 && self.rt.external_games.is_empty()
        {
            return false;
        }
        Surface::foreground_game(self.games.iter().filter(|g| self.game_in_use(g)).flat_map(
            |game| {
                game.sources
                    .iter()
                    .filter(move |s| self.playing_source(game, s)
                        || matches!(s.target, Target::Steam(id) if id != 0 && id == self.rt.steam_game))
                    .filter_map(move |source| self.window_candidate(game, source))
            },
        ))
    }

    fn alert_scope(&self, cx: &App) -> Option<(Scope, Surface)> {
        if self.demo
            || self.rt.loading
            || self.rt.overlay.watch.shortcut != self.rt.prefs.overlay_shortcut
        {
            return None;
        }
        if !enabled(
            self.rt.prefs.overlay_messages,
            self.rt.prefs.disable_overlay,
            self.rt.accounts.steam_status(self.rt.user),
            overlay_window(cx).is_some(),
        ) {
            return None;
        }
        let binding = self.rt.overlay.bound.clone();
        let active = binding.upgrade()?;
        active.session.game(self)?;
        let instance = clock::instance(self, &active.session)?;
        active.game.visible_foreground().then_some((
            Scope {
                steam: self.chat_account().filter(|_| self.rt.steam.connected()),
                epic: self
                    .rt
                    .egs
                    .id
                    .as_bytes()
                    .try_into()
                    .ok()
                    .map(|id| (id, self.rt.egs.generation)),
                instance,
                binding,
            },
            active.game,
        ))
    }

    pub(super) fn overlay_alert_game(&self, ticket: Instant, cx: &App) -> Option<Surface> {
        // A message queued before the call must not open over its answer hint.
        if self.call_notice_token().is_some() {
            return None;
        }
        let (scope, game) = self.alert_scope(cx)?;
        self.rt
            .overlay
            .alerts
            .eligible(ticket, Instant::now(), &scope, |e| e.unread(self))
            .then_some(game)
    }

    pub(super) fn overlay_destination(
        &self,
        binding: &Weak<hotkey::Bound>,
        pressed: Instant,
        cx: &App,
    ) -> Option<Destination> {
        let (scope, _) = self.alert_scope(cx)?;
        if !scope.binding.ptr_eq(binding) {
            return None;
        }
        let (event, single) =
            self.rt
                .overlay
                .alerts
                .destination(pressed, Instant::now(), &scope, |e| e.unread(self))?;
        let (store, id) = event.key();
        let mut slots = self
            .rt
            .contacts
            .iter()
            .enumerate()
            .filter(|(_, c)| c.store == store && c.id == id && id != 0);
        let (slot, _) = slots.next()?;
        if slots.next().is_some() {
            return None;
        }
        Some(Destination {
            event,
            target: chat::Target::new(self, slot),
            instance: scope.instance,
            single,
        })
    }

    pub(super) fn prune_overlay_alerts(&mut self, cx: &App) {
        let gate = &self.rt.overlay.alerts;
        let Some(ticket) = gate.last else { return };
        if ticket.elapsed() >= QUIET {
            self.rt.overlay.alerts = Alerts::default();
        } else if gate.pending.is_some() && self.overlay_alert_game(ticket, cx).is_none() {
            self.rt.overlay.alerts.dismiss();
        }
    }

    pub(crate) fn overlay_delivery(
        &self,
        peer: (Store, u64),
        received: Instant,
    ) -> Option<(Instant, bool)> {
        self.rt.overlay.alerts.delivery(peer, received)
    }

    pub(crate) fn overlay_wait(&mut self, ticket: Instant) -> Option<Duration> {
        self.rt.overlay.alerts.wait_for_popup(ticket, Instant::now())
    }

    pub(crate) fn silence_overlay_peer(&mut self, peer: (Store, u64)) {
        self.rt.overlay.alerts.silence(peer);
    }

    pub(super) fn overlay_message_shown(&mut self, ticket: Instant, start: Instant, cx: &mut Cx) {
        if self.rt.overlay.alerts.presented(ticket, start) {
            self.finish_chat_delivery(ticket, true, cx);
            if self.incoming_alert().is_none() && self.overlay_steam_call(cx).is_none() {
                self.chat_notification_sound(ticket);
            }
        }
    }

    pub(super) fn dismiss_overlay_alert(&mut self, ticket: Instant, cx: &mut Cx) {
        if self.rt.overlay.alerts.last == Some(ticket) {
            self.rt.overlay.alerts.dismiss();
        }
        // A successful presentation already removed the matching reservation.
        // On failed activation the ordinary desktop rules decide whether to show.
        self.finish_chat_delivery(ticket, false, cx);
    }

    pub(crate) fn overlay_incoming(
        &mut self,
        peer: u64,
        stamp: (u32, u32),
        received: Instant,
        cx: &mut Cx,
    ) {
        self.queue_overlay_message(
            Incoming {
                peer,
                source: Source::Steam(stamp),
                received,
            },
            cx,
        );
    }

    pub(crate) fn overlay_epic_incoming(&mut self, peer: u64, received: Instant, cx: &mut Cx) {
        self.queue_overlay_message(
            Incoming {
                peer,
                source: Source::Epic,
                received,
            },
            cx,
        );
    }

    fn queue_overlay_message(&mut self, event: Incoming, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let ticket = event.received;
        if self.rt.overlay.alerts.last.is_some_and(|last| {
            ticket < last || (BURST..QUIET).contains(&ticket.saturating_duration_since(last))
        }) {
            return;
        }
        let Some((scope, _)) = self.alert_scope(cx) else {
            return;
        };
        if !scope.accepts(ticket, Instant::now())
            || !event.unread(self)
            || !self.rt.overlay.alerts.record(ticket, scope, event)
        {
            return;
        }
        cx.spawn(async move |owner, cx| {
            cx.background_executor().timer(BURST).await;
            let _ = owner.update(cx, |app, cx| {
                let opened = ticket.elapsed() < OPEN_WITHIN
                    && app.overlay_alert_game(ticket, cx).is_some_and(|game| {
                        layout::notify_message(game, ticket, app.rt.prefs.overlay_shortcut, cx)
                    });
                if !opened {
                    app.dismiss_overlay_alert(ticket, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use dash_cm::Status;

    #[test]
    fn requires_opt_in_active_overlay_support_and_no_dnd_or_open_panel() {
        assert!(enabled(true, false, Status::Online, false));
        assert!(!enabled(false, false, Status::Online, false));
        assert!(!enabled(true, true, Status::Online, false));
        assert!(!enabled(true, false, Status::Busy, false));
        assert!(!enabled(true, false, Status::Online, true));
    }

    fn event(peer: u64, ordinal: u32) -> Incoming {
        Incoming {
            peer,
            source: Source::Steam((20, ordinal)),
            received: Instant::now(),
        }
    }

    #[test]
    fn requires_exact_live_incoming_stamp_not_an_older_or_local_message() {
        let row = |id, time, ordinal, local| steam_cm_protocol::ChatMessage {
            steamid: id,
            timestamp: time,
            ordinal,
            from_local: local,
            message: String::new(),
        };
        let hit = event(42, 3);
        assert!(!hit.present(&[]));
        assert!(!hit.present(&[
            row(43, 20, 3, false),
            row(42, 20, 3, true),
            row(42, 20, 2, false),
            row(42, 19, 3, false),
        ]));
        assert!(hit.present(&[row(42, 20, 3, false)]));
    }

    #[test]
    fn confirmed_friend_does_not_need_persona_or_ui_contact_metadata() {
        use dash_cm::Relation;
        let hit = event(42, 3);
        let rows = [steam_cm_protocol::ChatMessage {
            steamid: 42,
            timestamp: 20,
            ordinal: 3,
            from_local: false,
            message: String::new(),
        }];
        assert!(hit.confirmed(Some(Relation::Friend), 1, &rows));
        assert!(!hit.confirmed(Some(Relation::Friend), 0, &rows));
        assert!(!hit.confirmed(Some(Relation::Friend), 1, &[]));
        for relation in [
            None,
            Some(Relation::None),
            Some(Relation::Incoming),
            Some(Relation::Outgoing),
            Some(Relation::Restricted),
        ] {
            assert!(!hit.confirmed(relation, 1, &rows));
        }
    }

    fn binding() -> std::sync::Arc<hotkey::Bound> {
        std::sync::Arc::new(hotkey::Bound {
            session: Session {
                profile: 1,
                uid: "synthetic".into(),
                store: Store::Steam,
            },
            game: Surface::PREVIEW,
            registered: Instant::now(),
        })
    }

    #[test]
    fn call_notice_cannot_follow_a_new_binding_game_or_shortcut() {
        let active = binding();
        let registration = std::sync::Arc::downgrade(&active);
        let mut scope = Scope {
            steam: Some((7, 9)),
            epic: None,
            instance: active.registered,
            binding: registration.clone(),
        };
        let notice = CallNotice {
            token: 42,
            instance: scope.instance,
            binding: registration.clone(),
            shortcut: Shortcut::ShiftTab,
        };
        assert!(notice.matches(&scope, Shortcut::ShiftTab));
        assert!(!notice.matches(&scope, Shortcut::CtrlF2));
        scope.steam = None;
        assert!(!notice.matches(&scope, notice.shortcut));
        scope.steam = Some((7, 9));
        scope.instance += Duration::from_secs(1);
        assert!(!notice.matches(&scope, notice.shortcut));
        scope.instance = notice.instance;
        let returned = binding();
        scope.binding = std::sync::Arc::downgrade(&returned);
        assert!(!notice.matches(&scope, notice.shortcut));
        scope.binding = registration;
        drop(active);
        assert!(!notice.matches(&scope, notice.shortcut));
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn call_notice_requires_a_current_unmuted_unanswered_offer(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = true;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.contacts[0].id = 41;
            app.rt.contacts[0].store = Store::Steam;
            app
        });
        owner.update(cx, |app, cx| {
            assert_eq!(app.call_notice_token(), None);
            let first = app.preview_incoming(0);
            assert_eq!(app.call_notice_token(), Some(first));
            app.rt.prefs.hide_incoming_calls = true;
            assert_eq!(app.call_notice_token(), None);
            app.rt.prefs.hide_incoming_calls = false;
            app.rt.prefs.disable_chat_alerts = true;
            assert_eq!(app.call_notice_token(), None);
            app.rt.prefs.disable_chat_alerts = false;
            app.social_action(app.friend_mute_action(0).unwrap(), cx);
            assert_eq!(app.call_notice_token(), None);
            app.social_action(app.friend_mute_action(0).unwrap(), cx);
            assert_eq!(app.call_notice_token(), Some(first));
            app.rt.steam.generation += 1;
            assert_eq!(app.call_notice_token(), None);
            let next = app.preview_incoming(0);
            assert_ne!(first, next);
            assert_eq!(app.call_notice_token(), Some(next));
            app.rt.messenger.clear_rings();
            assert_eq!(app.call_notice_token(), None);
            let answering = app.preview_incoming(0);
            assert!(app.reply_incoming(answering, true, cx));
            assert_eq!(app.call_notice_token(), None);
            // Drop this synthetic offer before the deferred handoff runs.
            app.rt.messenger.clear_rings();
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn timer_expiry_preserves_pending_chat_and_visible_shortcut(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, cx| {
            let source = Launch {
                target: Target::Steam(1),
                dir: r"D:\Games\Demo".into(),
                bytes: 42,
            };
            let game = Candidate::new(app.rt.profile_key, &app.games[0], &source).unwrap();
            let active = binding();
            app.rt.loading = false;
            app.rt.prefs.disable_overlay = false;
            for shown in [false, true] {
                let start = Instant::now();
                app.demo = true;
                clock::attach(app, &game.session, Surface::PREVIEW);
                clock::command(app, &game.session, clock::Command::ToggleTimer, start);
                assert!(clock::read(app, &game.session).timer.running());
                let alarm = start + clock::read(app, &game.session).limit();
                let ticket = alarm - BURST;
                let scope = || Scope {
                    steam: Some((7, 9)),
                    epic: None,
                    instance: start,
                    binding: std::sync::Arc::downgrade(&active),
                };
                let hit = Incoming { received: ticket, ..event(42, 1) };
                let alerts = &mut app.rt.overlay.alerts;
                *alerts = Alerts::default();
                assert!(alerts.record(ticket, scope(), hit));
                if shown {
                    assert!(alerts.presented(ticket, alarm));
                }
                app.demo = false;
                clock::tick_at(app, std::slice::from_ref(&game), alarm, |_| true, cx);
                assert!(!clock::read(app, &game.session).timer.running());
                let alerts = &app.rt.overlay.alerts;
                assert_eq!(alerts.delivery(hit.key(), ticket), Some((ticket, shown)));
                assert_eq!(alerts.destination(alarm, alarm, &scope(), |_| true).is_some(), shown);
            }
        });
    }

    #[test]
    fn delivery_releases_an_unopened_popup_on_focus_loss_or_timeout() {
        let active = binding();
        let t = active.registered;
        let scope = || Scope {
            steam: Some((7, 9)),
            epic: None,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let hit = Incoming {
            received: t,
            ..event(42, 1)
        };
        let settle = Duration::from_millis(300);
        for lost_focus in [true, false] {
            let mut alerts = Alerts::default();
            assert!(alerts.record(t, scope(), hit));
            assert_eq!(alerts.delivery((Store::Steam, 42), t), Some((t, false)));
            assert!(alerts.delivery((Store::Epic, 42), t).is_none());
            assert!(alerts.delivery((Store::Steam, 42), t + settle).is_none());
            assert_eq!(alerts.wait_for_popup(t, t + settle), Some(OPEN_WITHIN - settle));
            let wake = if lost_focus {
                alerts.dismiss(); // Alt+Tab between the desktop and overlay timers.
                t + BURST
            } else {
                t + OPEN_WITHIN
            };
            assert_eq!(alerts.wait_for_popup(t, wake), None);
            assert!(!alerts.presented(t, wake));
            assert!(alerts.delivery((Store::Steam, 42), t).is_none());
        }
    }

    #[test]
    fn delivery_confirms_a_burst_once_and_mutes_only_the_matching_service() {
        let active = binding();
        let t = active.registered;
        let scope = || Scope {
            steam: Some((7, 9)),
            epic: Some(([b'a'; 32], 3)),
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        let steam = Incoming {
            received: t,
            ..event(42, 1)
        };
        let epic = Incoming {
            received: t + Duration::from_millis(12),
            peer: 42,
            source: Source::Epic,
        };
        assert!(alerts.record(t, scope(), steam));
        assert!(!alerts.record(epic.received, scope(), epic));
        assert_eq!(alerts.delivery(epic.key(), epic.received), Some((t, false)));
        alerts.silence(steam.key());
        assert!(alerts.delivery(steam.key(), t).is_none());
        assert!(!alerts.presented(epic.received, t + BURST));
        assert!(alerts.presented(t, t + BURST));
        assert!(!alerts.presented(t, t + BURST));
        assert_eq!(alerts.delivery(epic.key(), epic.received), Some((t, true)));
        alerts.silence(epic.key());
        assert!(alerts.destination(t + BURST, t + BURST, &scope(), |_| true).is_none());
    }

    #[test]
    fn only_a_key_pressed_during_the_visible_card_can_open_a_chat() {
        let active = binding();
        let t = active.registered;
        let scope = || Scope {
            steam: Some((7, 9)),
            epic: None,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        let start = t + BURST;
        let tap = start + Duration::from_millis(10);
        assert!(alerts.record(t, scope(), event(42, 2)));
        alerts.presented(start, start); // stale completion for a different ticket
        assert!(alerts.destination(tap, tap, &scope(), |_| true).is_none());
        alerts.presented(t, start);
        assert!(alerts.destination(t, tap, &scope(), |_| true).is_none());
        let (target, single) = alerts.destination(tap, tap, &scope(), |_| true).unwrap();
        assert!(single);
        assert_eq!(target.key(), (Store::Steam, 42));
        assert!(alerts.destination(tap, tap, &scope(), |_| false).is_none());
        let mut changed = scope();
        changed.steam = Some((7, 10));
        assert!(alerts.destination(tap, tap, &changed, |_| true).is_none());
        assert!(alerts
            .destination(tap, start + VISIBLE, &scope(), |_| true)
            .is_none());
        alerts.dismiss();
        alerts.presented(t, tap);
        assert!(alerts.destination(tap, tap, &scope(), |_| true).is_none());
    }

    #[test]
    fn coincident_service_ids_open_unread_list_until_only_one_peer_remains() {
        let active = binding();
        let t = active.registered;
        let scope = || Scope {
            steam: Some((7, 9)),
            epic: Some(([b'a'; 32], 3)),
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        assert!(alerts.record(t, scope(), event(42, 2)));
        let epic = Incoming {
            peer: 42,
            source: Source::Epic,
            received: t,
        };
        assert!(!alerts.record(t, scope(), epic));
        alerts.presented(t, t + BURST);
        let tap = t + Duration::from_secs(1);
        assert!(!alerts.destination(tap, tap, &scope(), |_| true).unwrap().1);
        let (dest, single) = alerts
            .destination(tap, tap, &scope(), |e| e.key().0 != Store::Steam)
            .unwrap();
        assert!(single);
        assert_eq!(dest.key(), (Store::Epic, 42));
        let mut changed = scope();
        changed.binding = std::sync::Arc::downgrade(&binding());
        assert!(alerts.destination(tap, tap, &changed, |_| true).is_none());
    }

    #[test]
    fn a_queued_message_cannot_follow_the_user_into_a_new_game_or_binding() {
        let mut active = binding();
        let t = active.registered;
        std::sync::Arc::get_mut(&mut active).unwrap().registered = t + Duration::from_millis(25);
        let mut scope = Scope {
            steam: Some((7, 2)),
            epic: None,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let bound = active.registered;
        assert!(!scope.accepts(t, bound));
        assert!(scope.accepts(bound, bound + Duration::from_millis(30)));
        assert!(scope.accepts(bound, bound + Duration::from_millis(1200)));
        assert!(!scope.accepts(bound, bound + OPEN_WITHIN - BURST));
        assert!(!scope.accepts(bound + BURST, bound));
        scope.instance = bound + Duration::from_millis(10);
        assert!(!scope.accepts(bound, bound + Duration::from_millis(20)));
        drop(active);
        assert!(!scope.accepts(scope.instance, scope.instance));
    }

    #[test]
    fn coalesces_bursts_without_extending_lifetime_or_replaying_after_dismissal() {
        let active = binding();
        let t = Instant::now();
        let scope = || Scope {
            steam: Some((7, 4)),
            epic: None,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        assert!(alerts.record(t, scope(), event(1, 0)));
        for i in 1..50 {
            assert!(!alerts.record(t + Duration::from_millis(i), scope(), event(i, 1)));
        }
        assert_eq!(alerts.pending.as_ref().unwrap().1.len(), MAX_PEERS);
        assert!(alerts.eligible(t, t + BURST, &scope(), |e| e.peer == 2));
        assert!(!alerts.eligible(t, t + BURST, &scope(), |e| matches!(
            e.source,
            Source::Steam((_, 0))
        )));
        assert!(!alerts.eligible(t, t + EXPIRE, &scope(), |_| true));
        alerts.dismiss();
        assert!(!alerts.eligible(t, t + BURST, &scope(), |_| true));
        assert!(!alerts.record(t + Duration::from_secs(14), scope(), event(1, 3)));
        assert!(alerts.pending.is_none());
        assert!(alerts.record(t + QUIET, scope(), event(1, 4)));
        assert!(!alerts.eligible(t, t + QUIET, &scope(), |_| true));
    }

    #[test]
    fn epic_without_steam_requires_the_same_epic_owner_generation_and_unread() {
        let active = binding();
        let t = active.registered;
        let scope = |epic| Scope {
            steam: None,
            epic,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        let msg = Incoming {
            peer: 42,
            source: Source::Epic,
            received: t,
        };
        let owner = Some(([b'a'; 32], 3));
        assert!(!alerts.record(t, scope(None), msg));
        assert!(!alerts.record(t, scope(owner), event(42, 0)));
        assert!(alerts.record(t, scope(owner), msg));
        let valid = |current| alerts.eligible(t, t + BURST, &scope(current), |_| true);
        assert!(valid(owner));
        assert!(!valid(None));
        assert!(!valid(Some(([b'b'; 32], 3))));
        assert!(!valid(Some(([b'a'; 32], 4))));
        assert!(!alerts.eligible(t, t + BURST, &scope(owner), |_| false));
    }

    #[test]
    fn identical_numeric_ids_from_two_services_share_one_popup_but_not_read_state() {
        let active = binding();
        let t = active.registered;
        let scope = || Scope {
            steam: Some((7, 9)),
            epic: Some(([b'a'; 32], 3)),
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        let msg = Incoming {
            peer: 42,
            source: Source::Epic,
            received: t,
        };
        assert!(alerts.record(t, scope(), event(42, 2)));
        for i in 1..4 {
            assert!(!alerts.record(t + Duration::from_millis(i), scope(), msg));
        }
        assert_eq!(alerts.pending.as_ref().unwrap().1.len(), 2);
        for service in [Store::Steam, Store::Epic] {
            assert!(alerts.eligible(t, t + BURST, &scope(), |e| e.key() == (service, 42)));
        }
        let mut current = scope();
        current.steam = None;
        assert!(!alerts.eligible(t, t + BURST, &current, |e| e.key().0 == Store::Steam));
        assert!(alerts.eligible(t, t + BURST, &current, |e| e.key().0 == Store::Epic));
    }

    #[test]
    fn stale_account_game_window_and_read_receipts_cancel_queued_alerts() {
        let active = binding();
        let t = Instant::now();
        let original = Scope {
            steam: Some((7, 2)),
            epic: None,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let mut alerts = Alerts::default();
        assert!(alerts.record(t, original, event(42, 1)));
        let mut current = Scope {
            steam: Some((7, 2)),
            epic: None,
            instance: t,
            binding: std::sync::Arc::downgrade(&active),
        };
        let valid = |current: &Scope| alerts.eligible(t, t + BURST, current, |_| true);
        assert!(valid(&current));
        assert!(!alerts.eligible(t, t + BURST, &current, |_| false));
        current.steam = Some((8, 2));
        assert!(!valid(&current));
        current.steam = Some((7, 3));
        assert!(!valid(&current));
        current.steam = Some((7, 2));
        current.instance = t + Duration::from_millis(1);
        assert!(!valid(&current));
        current.instance = t;
        let new_binding = binding();
        current.binding = std::sync::Arc::downgrade(&new_binding);
        assert!(!valid(&current));
        current.binding = std::sync::Arc::downgrade(&active);
        drop(active);
        assert!(!valid(&current));
    }
}
