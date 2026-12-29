//! Incoming chats use one bounded queue per launcher. Cache and history loads
//! never enqueue a toast. The queue keeps neither a name nor a message body.
use super::invite::InviteLabel;
use super::*;
use crate::{couch::ChatTarget, view::rect};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

mod desktop;
#[cfg(test)]
pub(crate) use desktop::check_desktop_popup;

static NEXT: AtomicU64 = AtomicU64::new(1);
const SETTLE: Duration = Duration::from_millis(300);
const LIFE: Duration = Duration::from_millis(5100);
const OUT: Duration = Duration::from_millis(160);
const STALE: Duration = Duration::from_secs(8);
const MAX_PENDING: usize = 4;
const QUEUE_LIMIT: Duration = Duration::from_secs(28);

#[derive(Clone, Copy)]
struct Notice {
    target: ChatTarget,
    ticket: u64,
    received: Instant,
    preview: bool,
    // Keep the original account-bound target until the game popup is visible.
    overlay: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Alerts {
    pending: VecDeque<Notice>,
    current: Option<Notice>,
    // A TV card is still queued until the visible launcher actually renders it.
    couch_ticket: Option<u64>,
    exiting: bool,
    timer: Option<Task<()>>,
}

impl Alerts {
    pub(super) fn retain(&mut self, keep: impl Fn(&Peer) -> bool) {
        self.pending.retain(|n| keep(&n.target.peer));
        if self.current.is_some_and(|n| !keep(&n.target.peer)) {
            self.current = None;
        }
        if self.pending.is_empty() && self.current.is_none() {
            self.timer = None;
        }
    }

    fn enqueue(
        &mut self,
        target: ChatTarget,
        received: Instant,
        preview: bool,
        overlay: Option<Instant>,
    ) {
        // A notification already fading out can no longer present a new
        // message. Give the next burst its own ticket so a late click or
        // close from this card cannot dismiss the next one.
        let exiting = self.exiting;
        if let Some(item) = self
            .current
            .iter_mut()
            .filter(|_| !exiting && overlay.is_none())
            .chain(self.pending.iter_mut())
            .find(|n| n.target == target)
        {
            if received >= item.received {
                item.received = received;
                item.overlay = overlay;
            }
            item.preview &= preview;
            return;
        }
        if self.pending.len() >= MAX_PENDING {
            self.pending.pop_front();
        }
        self.pending.push_back(Notice {
            target,
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            received,
            preview,
            overlay,
        });
    }

    fn finish_overlay(&mut self, ticket: Instant, shown: bool) -> bool {
        let wake = self.current.is_none()
            && self.pending.front().is_some_and(|n| n.overlay == Some(ticket));
        self.pending.retain_mut(|n| {
            if n.overlay != Some(ticket) {
                return true;
            }
            n.overlay = None;
            !shown
        });
        wake
    }
}

fn one_line(body: &str) -> String {
    let text: String = body
        .chars()
        .take(160)
        .filter(|&ch| !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn message_preview(store: Store, body: &str) -> String {
    if store == Store::Steam {
        if let Some(invite) = invite::Invite::parse(body) {
            return invite.label();
        }
    }
    one_line(body)
}

fn summary(n: usize) -> String {
    let noun = match (n % 100, n % 10) {
        (11..=14, _) => "новых сообщений",
        (_, 1) => "новое сообщение",
        (_, 2..=4) => "новых сообщения",
        _ => "новых сообщений",
    };
    if n <= 1 {
        "Новое сообщение".into()
    } else {
        format!("{n} {noun}")
    }
}

impl Launcher {
    fn chat_alert_enabled(&self, store: Store) -> bool {
        !self.rt.prefs.disable_chat_alerts
            && store != Store::Local
            && self.rt.accounts.steam_status(self.rt.user) != dash_cm::Status::Busy
            && (self.demo
                || (!self.rt.loading && self.rt.profile_key == self.rt.selected_profile_key()))
    }

    pub(crate) fn chat_incoming(&mut self, peer: Peer, received: Instant, cx: &mut Cx) {
        if self.chat_notifications_muted(peer.0, peer.1) {
            return;
        }
        if peer.0 == Store::Epic && self.rt.prefs.overlay_messages {
            self.overlay_epic_incoming(peer.1, received, cx);
        }
        if !self.chat_alert_enabled(peer.0) || received.elapsed() >= STALE || peer.1 == 0 {
            return;
        }
        let Some(i) = self.peer_index(peer) else {
            return;
        };
        let target = ChatTarget::new(self, i);
        let overlay = match self.overlay_delivery(peer, received) {
            Some((_, true)) => return,
            Some((ticket, false)) => Some(ticket),
            None => None,
        };
        self.rt
            .messenger
            .alerts
            .enqueue(target, received, self.rt.prefs.chat_alert_preview, overlay);
        if self.rt.messenger.alerts.timer.is_none() {
            self.schedule_alert(SETTLE, cx);
        }
    }

    pub(crate) fn silence_chat_alerts(&mut self, peer: Peer, cx: &mut Cx) {
        self.silence_overlay_peer(peer);
        let alerts = &mut self.rt.messenger.alerts;
        alerts.pending.retain(|n| n.target.peer != peer);
        if alerts.current.is_some_and(|n| n.target.peer == peer) {
            alerts.exiting = true;
            self.advance_alert(cx);
        } else if alerts.current.is_none() && alerts.pending.is_empty() {
            alerts.timer = None;
        }
    }

    pub(crate) fn finish_chat_delivery(&mut self, ticket: Instant, shown: bool, cx: &mut Cx) {
        if self.rt.messenger.alerts.finish_overlay(ticket, shown) {
            self.advance_alert(cx);
        }
    }

    pub(crate) fn clear_chat_alerts(&mut self, cx: &mut Cx) {
        self.rt.messenger.alerts = Alerts::default();
        cx.notify();
    }

    fn valid_notice(&self, n: Notice) -> bool {
        let (store, id) = n.target.peer;
        self.chat_alert_enabled(store)
            && !self.chat_notifications_muted(store, id)
            && (self.demo || n.received.elapsed() < QUEUE_LIMIT + LIFE)
            && self.rt.messenger.unread(store, id) != 0
            && n.target.index(self).is_some()
            && (self.demo || store != Store::Epic || self.epic_alert_text(n.target.peer).is_some())
            && !self.rt.login.active()
            && !self.needs_welcome()
            && !self.changing_profile()
            && self.agreement.is_none()
            && self.incoming_alert().is_none()
    }

    fn schedule_alert(&mut self, after: Duration, cx: &mut Cx) {
        self.rt.messenger.alerts.timer = Some(cx.spawn(async move |owner, cx| {
            cx.background_executor().timer(after).await;
            let _ = owner.update(cx, |app, cx| app.advance_alert(cx));
        }));
    }

    fn advance_alert(&mut self, cx: &mut Cx) {
        let a = &mut self.rt.messenger.alerts;
        a.timer = None;
        if a.current.is_some() && !a.exiting {
            a.exiting = true;
            self.schedule_alert(OUT, cx);
            cx.notify();
            return;
        }
        let changed = a.current.take().is_some();
        a.couch_ticket = None;
        a.exiting = false;
        if changed {
            cx.notify();
        }
        while let Some(mut n) = self.rt.messenger.alerts.pending.pop_front() {
            // Give an already open conversation a frame to mark the tail as seen.
            if n.received.elapsed() >= QUEUE_LIMIT
                || !self.valid_notice(n)
                || self.suppress_chat(n, cx)
            {
                continue;
            }
            // Opening an overlay is asynchronous. Let its first visible frame
            // consume this notice, or recheck the desktop on failure/timeout.
            if let Some(delay) = n.overlay.and_then(|ticket| self.overlay_wait(ticket)) {
                self.rt.messenger.alerts.pending.push_front(n);
                self.schedule_alert(delay, cx);
                break;
            }
            n.overlay = None;
            if let Some(delay) = SETTLE.checked_sub(n.received.elapsed()) {
                self.rt.messenger.alerts.pending.push_front(n);
                self.schedule_alert(delay, cx);
                break;
            }
            self.route_alert(n, self.overlay_in_foreground(cx), cx);
            if self.demo && self.rt.couch.active {
                self.present_couch_alert(cx);
            }
            break;
        }
    }

    fn route_alert(&mut self, n: Notice, game_foreground: bool, cx: &mut Cx) {
        if game_foreground || self.rt.couch.active {
            // Foreground can change during SETTLE. No in-game receipt means
            // the desktop copy still belongs to the unread queue.
            self.rt.messenger.alerts.pending.push_front(n);
            let remaining = QUEUE_LIMIT.saturating_sub(n.received.elapsed());
            self.schedule_alert(SETTLE.min(remaining), cx);
            if !game_foreground && self.can_open_couch_chat() {
                self.rt.messenger.alerts.couch_ticket = Some(n.ticket);
                if self.demo || cx.active_window().and_then(|w| w.downcast::<Launcher>()).is_some() {
                    cx.notify();
                }
            }
            return;
        }
        self.rt.messenger.alerts.current = Some(n);
        if self.demo {
            self.start_alert_lifetime(n, cx);
            cx.notify();
            return;
        }
        let owner = cx.weak_entity();
        cx.defer(move |cx| {
            let ready = owner
                .upgrade()
                .is_some_and(|e| e.read(cx).desktop_chat_active(n.ticket, cx));
            let opened = ready && desktop::show(owner.clone(), n.ticket, cx);
            let _ = owner.update(cx, |app, cx| {
                let alerts = &mut app.rt.messenger.alerts;
                let Some(current) = alerts.current.filter(|c| c.ticket == n.ticket && !alerts.exiting)
                else {
                    return;
                };
                if opened {
                    app.start_alert_lifetime(current, cx);
                } else {
                    // The launcher may have switched surfaces between the
                    // timer and this deferred open. No popup was created.
                    alerts.current = None;
                    if alerts.pending.len() < MAX_PENDING
                        && !alerts.pending.iter().any(|other| other.target == current.target)
                    {
                        alerts.pending.push_front(current);
                    }
                    let remaining = QUEUE_LIMIT.saturating_sub(current.received.elapsed());
                    app.schedule_alert(SETTLE.min(remaining), cx);
                }
            });
        });
    }

    fn start_alert_lifetime(&mut self, n: Notice, cx: &mut Cx) {
        self.chat_notification_sound(n.received);
        self.schedule_alert(LIFE, cx);
    }

    fn present_couch_alert(&mut self, cx: &mut Cx) {
        let alerts = &self.rt.messenger.alerts;
        let Some(n) = alerts.pending.front().copied() else {
            return;
        };
        if alerts.current.is_some()
            || alerts.couch_ticket != Some(n.ticket)
            || n.overlay.is_some()
            || !(SETTLE..QUEUE_LIMIT).contains(&n.received.elapsed())
            || !self.valid_notice(n)
            || !self.can_open_couch_chat()
        {
            return;
        }
        let alerts = &mut self.rt.messenger.alerts;
        alerts.current = alerts.pending.pop_front();
        self.start_alert_lifetime(n, cx);
    }

    fn current_notice(&self) -> Option<Notice> {
        self.rt
            .messenger
            .alerts
            .current
            .filter(|n| self.valid_notice(*n))
    }

    pub(crate) fn chat_alert_target(&self) -> Option<ChatTarget> {
        if !self.can_open_couch_chat() {
            return None;
        }
        self.couch_notice().map(|n| n.target)
    }

    fn couch_notice(&self) -> Option<Notice> {
        self.current_notice()
            .filter(|n| self.demo || self.rt.messenger.alerts.couch_ticket == Some(n.ticket))
    }

    fn desktop_chat_active(&self, ticket: u64, cx: &App) -> bool {
        !self.demo
            && !self.rt.couch.active
            && self
                .current_notice()
                .is_some_and(|n| n.ticket == ticket && !self.suppress_chat(n, cx))
            && !self.overlay_in_foreground(cx)
    }

    // Opening a different chat while talking would tear down the current call.
    // Read the chat window only from a timer or deferred handler, never inside its render.
    fn suppress_chat(&self, n: Notice, cx: &App) -> bool {
        if self.rt.messenger.game_voice.is_some() {
            return true;
        }
        let Some(chat) = self.rt.messenger.window.and_then(|w| w.read(cx).ok()) else {
            return false;
        };
        chat.call.is_some()
            || (chat.selected == Some(n.target.peer)
                && cx
                    .active_window()
                    .and_then(|w| w.downcast::<Messenger>())
                    .is_some())
    }

    fn desktop_chat_closed(&mut self, ticket: u64, cx: &mut Cx) {
        if self
            .rt
            .messenger
            .alerts
            .current
            .is_some_and(|n| n.ticket == ticket)
        {
            self.rt.messenger.alerts.exiting = true;
            self.advance_alert(cx);
        }
    }

    fn act_on_chat(&mut self, ticket: u64, background: bool, open: bool, cx: &mut Cx) {
        let Some(n) = self.current_notice().filter(|n| n.ticket == ticket) else {
            return;
        };
        // The click is deferred. Do not consume a TV notification if a
        // higher-priority surface opened or the player left Big Picture.
        if open && ((!background && !self.can_open_couch_chat()) || self.suppress_chat(n, cx)) {
            return;
        }
        if background && (!self.desktop_chat_active(ticket, cx) || !desktop::can_click(ticket, cx))
        {
            return;
        }
        self.rt.messenger.alerts.exiting = true;
        self.advance_alert(cx);
        if !open {
            return;
        }
        if background {
            let (store, id) = n.target.peer;
            self.open_messenger(store, id, cx);
            desktop::activate_chat(self, cx);
        } else {
            self.open_couch_chat(n.target, cx);
        }
    }

    fn notice_text(&self, n: Notice) -> Option<String> {
        if !n.preview || !self.rt.prefs.chat_alert_preview {
            return None;
        }
        let peer = n.target.peer;
        let msg = if self.demo {
            "Сыграем вместе сегодня вечером?"
        } else if peer.0 == Store::Epic {
            self.epic_alert_text(peer)?
        } else {
            self.rt
                .messenger
                .live_stamps
                .get(&peer.1)?
                .preview(peer.1, self.history(peer))?
        };
        let text = message_preview(peer.0, msg);
        (!text.is_empty()).then_some(text)
    }

    pub(crate) fn message_banner(
        &mut self,
        width: f32,
        height: f32,
        w: &Window,
        cx: &mut Cx,
    ) -> Option<Div> {
        if self.rt.couch.active {
            if !self.can_open_couch_chat()
                || (!self.demo && (!w.is_window_active() || !w.visibility().is_visible()))
                || width < 24. + 356. * 0.65
            {
                return None;
            }
            self.present_couch_alert(cx);
            self.couch_notice()?;
        } else if !self.demo || self.popup != D::None {
            return None;
        }
        self.chat_window_banner(cx.weak_entity(), None, width, height)
    }

    pub(super) fn chat_window_banner(
        &self,
        owner: WeakEntity<Launcher>,
        selected: Option<Peer>,
        width: f32,
        height: f32,
    ) -> Option<Div> {
        let n = self.current_notice()?;
        if selected == Some(n.target.peer) {
            return None;
        }
        let scale = if self.rt.couch.active {
            (width / 1300.).clamp(1.05, 1.65)
        } else {
            1.
        };
        let scale = scale.min((width - 24.) / 356.);
        if scale < 0.65 {
            return None;
        }
        let x = width - 356. * scale - 16. * scale;
        let bottom = if self.rt.couch.active {
            (height * 0.106).max(56.)
        } else {
            16.
        };
        let top = (height - bottom - 88. * scale).max(0.);
        Some(
            rect(x, top, 356. * scale, 88. * scale)
                .shadow_lg()
                .rounded(px(16. * scale))
                .child(self.notice_card(owner, n, false, scale)?),
        )
    }

    fn desktop_chat_card(&self, owner: WeakEntity<Launcher>, ticket: u64, cx: &App) -> Option<Div> {
        if !self.desktop_chat_active(ticket, cx) {
            return None;
        }
        self.notice_card(owner, self.current_notice()?, true, 1.)
    }

    fn notice_card(
        &self,
        owner: WeakEntity<Launcher>,
        n: Notice,
        desktop: bool,
        s: f32,
    ) -> Option<Div> {
        let peer = n.target.peer;
        let i = n.target.index(self)?;
        let text = self.notice_text(n);
        let count = self.rt.messenger.unread(peer.0, peer.1);
        let service = peer.0.label();
        let detailed = text.is_some();
        let title = if detailed {
            one_line(&self.rt.contacts[i].name)
        } else {
            summary(count)
        };
        let detail = text.unwrap_or_else(|| {
            if self.rt.couch.active && !desktop {
                "Меню  ·  Открыть чат".into()
            } else {
                "Открыть чат".into()
            }
        });
        let ticket = n.ticket;
        let action = move |open| {
            let owner = owner.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let owner = owner.clone();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |app, cx| app.act_on_chat(ticket, desktop, open, cx));
                });
            }
        };
        let area = |x: f32, y: f32, w: f32, h: f32| rect(x * s, y * s, w * s, h * s);
        let label = |y: f32, h: f32, span: f32, size: f32, color| {
            area(74., y, span, h)
                .truncate()
                .text_size(px(size * s))
                .line_height(px(h * s))
                .text_color(rgb(color))
        };
        let badge = area(15., 20., 46., 46.)
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(0x303e50))
            .overflow_hidden();
        let badge = if detailed {
            badge.child(self.avatar(i, 46. * s, false))
        } else {
            badge.child(
                svg()
                    .path(format!("icons/{}.svg", peer.0.icon()))
                    .size(px(25. * s))
                    .text_color(rgb(0xbadcff)),
            )
        };
        let card = div()
            .relative()
            .size_full()
            .rounded(px(16. * s))
            .bg(rgb(0x20232b))
            .border_1()
            .border_color(rgb(0x454954))
            .overflow_hidden()
            .occlude()
            .child(
                area(0., 0., 354., 86.)
                    .id(("chat-alert", ticket))
                    .role(Role::Alert)
                    .aria_label(format!("{service}. {title}. Открыть чат"))
                    .cursor_pointer()
                    .hover(|a| a.bg(rgb(0x292f39)))
                    .on_click(action(true))
                    .child(badge)
                    .child(
                        label(9., 17., 226., 12., 0xaed8fc)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(service),
                    )
                    .child(
                        label(27., 24., 231., 17., 0xffffff)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        label(
                            53.,
                            21.,
                            266.,
                            14.,
                            if detailed { 0xc9cfda } else { 0xb2d9ff },
                        )
                        .child(detail),
                    ),
            )
            .child(
                area(313., 7., 34., 34.)
                    .id(("chat-dismiss", ticket))
                    .role(Role::Button)
                    .aria_label("Закрыть уведомление")
                    .cursor_pointer()
                    .rounded_full()
                    .hover(|a| a.bg(rgb(0x464d59)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        svg()
                            .path("icons/x.svg")
                            .size(px(16. * s))
                            .text_color(rgb(0xd0d5df)),
                    )
                    .on_click(action(false)),
            );
        let frame = div()
            .relative()
            .w(px(356. * s))
            .h(px(88. * s))
            .font_family("Segoe UI");
        if self.demo || !self.motion {
            return Some(frame.child(card));
        }
        let exit = self.rt.messenger.alerts.exiting;
        Some(frame.child(card.with_animation(
            format!("chat-alert-motion-{ticket}-{exit}"),
            Animation::new(OUT),
            move |d, t| {
                let alpha = if exit {
                    1. - t * t
                } else {
                    1. - (1. - t).powi(3)
                };
                d.top(px((1. - alpha) * 7. * s)).opacity(alpha)
            },
        )))
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_chat_alert(&mut self, mode: &str) {
        if !self.demo || self.rt.contacts.is_empty() {
            return;
        }
        self.rt.prefs.chat_alert_preview = mode == "text";
        let index = if mode == "epic" {
            self.rt
                .contacts
                .iter()
                .position(|c| c.store == Store::Epic)
                .unwrap_or(0)
        } else {
            0
        };
        for (i, count) in [1, 12, 100]
            .into_iter()
            .enumerate()
            .take(self.rt.contacts.len())
        {
            let (store, id) = self.peer(i);
            for _ in 0..count {
                self.rt.messenger.incoming(store, id);
            }
        }
        let target = ChatTarget::new(self, index);
        if self.rt.messenger.unread(target.peer.0, target.peer.1) == 0 {
            self.rt.messenger.incoming(target.peer.0, target.peer.1);
        }
        if mode != "badges" {
            self.rt.messenger.alerts.current = Some(Notice {
                target,
                ticket: 1,
                received: Instant::now(),
                preview: mode == "text",
                overlay: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn queue_deadline_covers_every_slot_in_a_simultaneous_burst() {
        assert!(QUEUE_LIMIT > (LIFE + OUT) * MAX_PENDING as u32 + SETTLE);
    }

    #[test]
    fn only_steam_message_bodies_can_be_invites() {
        let tag = r#"[gameinvite appid="730" remoteplay="1"][/gameinvite]"#;
        assert_eq!(message_preview(Store::Epic, tag), tag);
        assert_eq!(one_line(tag), tag);
        assert_eq!(
            message_preview(Store::Steam, tag),
            "Приглашение в Remote Play · Steam #730"
        );
        assert_eq!(
            message_preview(Store::Steam, "steam://joinlobby/730/1234/5678"),
            "Приглашение в игру · Steam #730"
        );
    }

    #[test]
    fn only_a_short_single_line_can_be_previewed() {
        assert_eq!(one_line("a\r\n\t  b\u{202e}c"), "a bc");
        assert_eq!(one_line(&"д".repeat(220)).chars().count(), 160);
        assert_eq!(summary(1), "Новое сообщение");
        assert_eq!(summary(11), "11 новых сообщений");
        assert_eq!(summary(21), "21 новое сообщение");
        assert_eq!(summary(104), "104 новых сообщения");
    }

    #[cfg(feature = "previews")]
    fn setup(cx: &mut TestAppContext) -> Entity<Launcher> {
        cx.new(|cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.demo = true;
            a.rt = runtime::Runtime::preview();
            a.rt.contacts[0].id = 41;
            a.rt.contacts[0].store = Store::Steam;
            a.rt.contacts[1].id = 41;
            a.rt.contacts[1].store = Store::Epic;
            a
        })
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn delivery_visible_popup_consumes_queued_copies_even_behind_another_card(
        cx: &mut TestAppContext,
    ) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let first = ChatTarget::new(a, 0);
            let second = ChatTarget::new(a, 1);
            let t = Instant::now() - Duration::from_secs(1);
            for target in [first, second] {
                a.rt.messenger.incoming(target.peer.0, target.peer.1);
            }
            a.chat_incoming(first.peer, t, cx);
            a.advance_alert(cx);
            let current = a.current_notice().unwrap();
            let alerts = &mut a.rt.messenger.alerts;
            alerts.enqueue(first, t, false, Some(t));
            alerts.enqueue(second, t + SETTLE, false, Some(t));
            assert_eq!(alerts.pending.len(), 2);
            a.finish_chat_delivery(t + SETTLE, false, cx); // stale completion
            assert_eq!(a.rt.messenger.alerts.pending.len(), 2);
            a.finish_chat_delivery(t, true, cx);
            a.finish_chat_delivery(t, false, cx); // popup closed after Alt+Tab
            assert!(a.rt.messenger.alerts.pending.is_empty());
            assert_eq!(a.current_notice().unwrap().ticket, current.ticket);
            assert!(!a.rt.messenger.alerts.exiting);
            a.desktop_chat_closed(current.ticket, cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.alerts.timer.is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn delivery_failed_popup_rechecks_account_mute_and_unread_before_fallback(
        cx: &mut TestAppContext,
    ) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let t = Instant::now() - Duration::from_secs(1);
            let p = a.peer(0);
            a.rt.messenger.incoming(p.0, p.1);
            let reserve = |a: &mut Launcher| {
                let target = ChatTarget::new(a, 0);
                a.rt.messenger.alerts.enqueue(target, t, false, Some(t));
            };
            reserve(a);
            a.rt.profile_key += 1;
            a.finish_chat_delivery(t, false, cx);
            assert!(a.current_notice().is_none());
            reserve(a);
            a.rt.messenger.unread.remove(&p);
            a.finish_chat_delivery(t, false, cx);
            assert!(a.current_notice().is_none());
            a.rt.messenger.incoming(p.0, p.1);
            reserve(a);
            a.social_action(a.friend_mute_action(0).unwrap(), cx);
            a.social_action(a.friend_mute_action(0).unwrap(), cx);
            a.finish_chat_delivery(t, false, cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.last_sound.is_none());
            reserve(a);
            a.finish_chat_delivery(t, false, cx);
            let notice = a.current_notice().unwrap();
            assert!(notice.target.peer == p && notice.overlay.is_none());
            a.finish_chat_delivery(t, false, cx);
            assert_eq!(a.current_notice().unwrap().ticket, notice.ticket);
            assert!(!a.rt.messenger.alerts.exiting);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn mute_is_per_service_and_does_not_read_or_replay_a_chat(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let one = a.peer(0);
            let two = a.peer(1);
            let settled = Instant::now() - Duration::from_secs(1);
            for p in [one, two] {
                a.rt.messenger.incoming(p.0, p.1);
                a.chat_incoming(p, settled, cx);
            }
            a.advance_alert(cx);
            let first = a.current_notice().unwrap();
            assert!(first.target.peer == one);
            let mute = a.friend_mute_action(0).unwrap();
            a.social_action(mute, cx);
            assert!(a.friend_muted(0) && !a.friend_muted(1));
            assert!(a.current_notice().unwrap().target.peer == two);
            a.desktop_chat_closed(first.ticket, cx);
            assert!(a.current_notice().unwrap().target.peer == two);
            a.rt.messenger.incoming(one.0, one.1);
            a.chat_incoming(one, settled, cx);
            assert_eq!(a.rt.messenger.unread(one.0, one.1), 2);
            assert!(a.rt.messenger.alerts.pending.is_empty());
            a.rt.contacts.swap(0, 1);
            a.social_action(mute, cx);
            assert!(a.friend_muted(1));
            a.social_action(a.friend_mute_action(1).unwrap(), cx);
            assert!(!a.friend_muted(1));
            assert!(a.rt.messenger.alerts.pending.is_empty());
            a.chat_incoming(one, settled, cx);
            assert_eq!(a.rt.messenger.alerts.pending.len(), 1);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn new_message_while_fading_receives_a_new_ticket(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let p = a.peer(0);
            let settled = Instant::now() - Duration::from_secs(1);
            a.rt.messenger.incoming(p.0, p.1);
            a.chat_incoming(p, settled, cx);
            a.advance_alert(cx);
            let old = a.current_notice().unwrap().ticket;
            a.advance_alert(cx);
            assert!(a.rt.messenger.alerts.exiting);
            for _ in 0..2 {
                a.rt.messenger.incoming(p.0, p.1);
                a.chat_incoming(p, settled, cx);
            }
            assert_eq!(a.rt.messenger.alerts.pending.len(), 1);
            a.advance_alert(cx);
            a.desktop_chat_closed(old, cx);
            assert_ne!(a.current_notice().unwrap().ticket, old);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn incoming_burst_has_one_private_card_and_ignores_stale_clicks(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let p = a.peer(0);
            let r = Instant::now() - Duration::from_secs(1);
            for _ in 0..3 {
                a.rt.messenger.incoming(p.0, p.1);
                a.chat_incoming(p, r, cx);
            }
            assert_eq!(a.rt.messenger.alerts.pending.len(), 1);
            assert!(a.rt.messenger.last_sound.is_none());
            a.advance_alert(cx);
            let n = a.current_notice().unwrap();
            assert_eq!(a.rt.messenger.last_sound, Some(r));
            a.chat_notification_sound(r + Duration::from_millis(400));
            assert_eq!(a.rt.messenger.last_sound, Some(r));
            assert!(a.notice_text(n).is_none());
            assert!(a
                .chat_window_banner(cx.weak_entity(), Some(p), 440., 40.)
                .is_none());
            assert!(a
                .chat_window_banner(cx.weak_entity(), None, 440., 40.)
                .is_some());
            a.rt.prefs.chat_alert_preview = true;
            assert!(a.notice_text(n).is_none());
            let other = a.peer(1);
            a.rt.messenger.incoming(other.0, other.1);
            a.chat_incoming(other, r, cx);
            a.act_on_chat(n.ticket, false, false, cx);
            let next = a.current_notice().unwrap();
            assert_eq!(next.target.peer, other);
            a.desktop_chat_closed(n.ticket, cx);
            assert_eq!(a.current_notice().unwrap().ticket, next.ticket);
            assert!(a.notice_text(next).is_some());
            a.act_on_chat(n.ticket, false, true, cx);
            assert_eq!(a.current_notice().unwrap().ticket, next.ticket);
            assert!(a.rt.messenger.requested.is_none());
            assert_eq!(a.rt.messenger.unread(p.0, p.1), 3);
            a.rt.messenger.reset(Store::Steam);
            assert_eq!(a.current_notice().unwrap().ticket, next.ticket);
            a.rt.egs.generation += 1;
            assert!(a.current_notice().is_none());
            a.clear_chat_alerts(cx);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn seen_muted_expired_and_switched_chats_never_surface(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let p = a.peer(0);
            let r = Instant::now() - Duration::from_secs(1);
            a.rt.prefs.disable_chat_alerts = true;
            a.rt.messenger.incoming(p.0, p.1);
            a.chat_incoming(p, r, cx);
            a.rt.prefs.disable_chat_alerts = false;
            a.chat_incoming(p, r - STALE, cx);
            assert!(a.rt.messenger.alerts.pending.is_empty());
            a.chat_incoming(p, r, cx);
            a.rt.messenger.unread.remove(&p);
            a.advance_alert(cx);
            assert!(a.current_notice().is_none());
            a.rt.messenger.incoming(p.0, p.1);
            a.chat_incoming(p, r, cx);
            a.rt.profile_key += 1;
            a.advance_alert(cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.last_sound.is_none());
            a.chat_incoming(p, r, cx);
            a.advance_alert(cx);
            assert!(a.current_notice().is_some());
            a.advance_alert(cx);
            assert!(a.rt.messenger.alerts.exiting);
            a.advance_alert(cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.alerts.timer.is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn delivery_alt_tab_before_settle_keeps_one_unconfirmed_desktop_card(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let p = a.peer(0);
            let received = Instant::now() - Duration::from_secs(1);
            a.rt.messenger.incoming(p.0, p.1);
            a.chat_incoming(p, received, cx);
            let notice = a.rt.messenger.alerts.pending.pop_front().unwrap();
            assert!(notice.overlay.is_none());
            // The game gained focus between receipt and the first attempt.
            a.route_alert(notice, true, cx);
            a.chat_incoming(p, received, cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.last_sound.is_none());
            assert_eq!(a.rt.messenger.alerts.pending.len(), 1);
            assert!(a.rt.messenger.alerts.timer.is_some());
            a.advance_alert(cx);
            assert_eq!(a.current_notice().unwrap().ticket, notice.ticket);
            assert_eq!(a.rt.messenger.last_sound, Some(received));
            a.desktop_chat_closed(notice.ticket, cx);
            assert!(a.rt.messenger.alerts.pending.is_empty());
            assert!(a.rt.messenger.alerts.timer.is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn delivery_hidden_tv_waits_for_a_visible_frame_or_desktop_return(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            a.rt.couch.active = true;
            let p = a.peer(0);
            let received = Instant::now() - Duration::from_secs(1);
            a.rt.messenger.incoming(p.0, p.1);
            a.chat_incoming(p, received, cx);
            let notice = a.rt.messenger.alerts.pending.pop_front().unwrap();
            // No TV render while hidden. A trailer can start before focus returns.
            a.route_alert(notice, false, cx);
            assert!(a.chat_alert_target().is_none());
            a.rt.video.couch = Some(5);
            a.present_couch_alert(cx);
            a.advance_alert(cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.last_sound.is_none());
            assert_eq!(a.rt.messenger.alerts.pending.len(), 1);
            a.rt.video.couch = None;
            a.rt.couch.active = false;
            a.advance_alert(cx);
            assert_eq!(a.current_notice().unwrap().ticket, notice.ticket);
            assert_eq!(a.rt.messenger.last_sound, Some(received));
            assert!(a.rt.messenger.alerts.pending.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn delivery_tv_reservation_does_not_replay_or_outlive_the_deadline(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            a.rt.couch.active = true;
            let p = a.peer(1);
            a.rt.messenger.incoming(p.0, p.1);
            let received = Instant::now() - Duration::from_secs(1);
            a.chat_incoming(p, received, cx);
            let notice = a.rt.messenger.alerts.pending.pop_front().unwrap();
            a.route_alert(notice, false, cx);
            a.rt.messenger.alerts.pending.front_mut().unwrap().received = received - QUEUE_LIMIT;
            a.present_couch_alert(cx);
            a.advance_alert(cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.last_sound.is_none());
            assert!(a.rt.messenger.alerts.timer.is_none());
            a.chat_incoming(p, received, cx);
            let fresh = a.rt.messenger.alerts.pending.pop_front().unwrap();
            a.route_alert(fresh, false, cx);
            a.present_couch_alert(cx);
            a.present_couch_alert(cx);
            assert_eq!(a.current_notice().unwrap().ticket, fresh.ticket);
            assert_eq!(a.rt.messenger.last_sound, Some(received));
            a.rt.couch.active = false;
            a.advance_alert(cx);
            a.advance_alert(cx);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.alerts.timer.is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn deferred_tv_click_keeps_the_notice_when_focus_changed(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let peer = a.peer(0);
            a.rt.couch.active = true;
            a.rt.messenger.incoming(peer.0, peer.1);
            a.chat_incoming(peer, Instant::now() - Duration::from_secs(1), cx);
            a.advance_alert(cx);
            let n = a.current_notice().unwrap();
            assert!(a.chat_alert_target().is_some());

            a.rt.video.couch = Some(7);
            assert!(a.chat_alert_target().is_none());
            a.act_on_chat(n.ticket, false, true, cx);
            a.rt.video.couch = None;
            a.popup = D::Notice;
            a.act_on_chat(n.ticket, false, true, cx);
            a.popup = D::None;
            a.rt.couch.active = false;
            a.act_on_chat(n.ticket, false, true, cx);

            assert_eq!(a.current_notice().unwrap().ticket, n.ticket);
            assert_eq!(a.rt.messenger.unread(peer.0, peer.1), 1);
            assert!(a.rt.couch.chat.is_none());
            assert!(a.rt.messenger.window.is_none() && a.rt.messenger.requested.is_none());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn couch_opens_the_notified_chat_by_service_and_account(cx: &mut TestAppContext) {
        let owner = setup(cx);
        owner.update(cx, |a, cx| {
            let p = a.peer(0);
            a.rt.couch.active = true;
            a.rt.messenger.incoming(p.0, p.1);
            a.chat_incoming(p, Instant::now() - Duration::from_secs(1), cx);
            a.advance_alert(cx);
            let n = a.current_notice().unwrap();
            a.rt.contacts.swap(0, 1);
            a.act_on_chat(n.ticket, false, true, cx);
            assert_eq!(a.rt.couch.chat.as_ref().unwrap().target.peer, p);
            assert!(a.current_notice().is_none());
            assert!(a.rt.messenger.window.is_none());
        });
    }
}
