//! A ring is a short-lived offer, never a request to acquire a microphone.
//! GPUI can present the same offer in multiple windows. A single-use local
//! nonce closes races between old frames and a second call from the same peer.
use super::*;
use crate::gamepad::Button as Pad;
use dash_cm::voice::Incoming;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Rings {
    offer: Option<Offer>,
    answering: Option<u64>,
    focused: Option<u64>,
    by_keyboard: bool,
    expiry: Option<Task<()>>,
    sound: sound::Ring,
}

struct Offer {
    token: u64,
    peer: Peer,
    session: Session,
    expires: Instant,
    request: Option<Incoming>,
}

impl Rings {
    pub(super) fn answering(&self) -> bool {
        self.answering.is_some()
    }
    pub(super) fn cancel_intent(&mut self) {
        self.answering = None;
    }
    fn put(
        &mut self,
        peer: Peer,
        session: Session,
        expires: Instant,
        request: Option<Incoming>,
    ) -> u64 {
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        *self = Self {
            offer: Some(Offer {
                token,
                peer,
                session,
                expires,
                request,
            }),
            ..Self::default()
        };
        token
    }
}

impl State {
    pub(crate) fn clear_rings(&mut self) {
        self.rings = Rings::default();
    }
}

impl Launcher {
    pub(crate) fn incoming_changed(&mut self, cx: &mut Cx) {
        let messenger = &mut self.rt.messenger;
        let steam = &self.rt.steam;
        let Some(request) = steam
            .social
            .as_ref()
            .filter(|_| !self.rt.prefs.hide_incoming_calls && steam.id == Some(self.rt.user))
            .and_then(|social| social.incoming_voice(self.rt.user))
        else {
            let had_offer = messenger.rings.offer.is_some();
            messenger.clear_rings();
            if had_offer {
                // Close the passive hint on a remote cancellation as soon
                // as the offer changes, even when DASH is in the tray.
                cx.notify();
            }
            return;
        };
        let rings = &mut messenger.rings;
        let session = (self.rt.user, steam.generation);
        if rings
            .offer
            .as_ref()
            .is_some_and(|o| o.session == session && o.request.as_ref() == Some(&request))
        {
            return;
        }
        let expires = request.expires();
        let token = rings.put(
            (Store::Steam, request.peer()),
            session,
            expires,
            Some(request),
        );
        // Only a live offer owns a timer. Recheck session, DND, mute and
        // visibility before repeating. Expiry never declines on other devices.
        rings.expiry = Some(cx.spawn(async move |weak, cx| loop {
            let Ok(Some(wait)) = weak.update(cx, |app, cx| {
                if app.rt.messenger.rings.offer.as_ref()?.token != token {
                    return None;
                }
                let remaining = expires.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    app.rt.messenger.clear_rings();
                    cx.notify();
                    return None;
                }
                let level = app
                    .incoming_alert()
                    .filter(|_| app.agreement.is_none())
                    .map_or(0, |(i, _)| app.call_sound_level(app.peer(i)));
                app.rt.messenger.rings.sound.incoming(level);
                Some(remaining.min(Duration::from_millis(250)))
            }) else {
                break;
            };
            cx.background_executor().timer(wait).await;
        }));
        // Only a new, live Steam offer may create a passive in-game notice.
        // Never replay it when the player returns to a game or unmutes a chat.
        self.notify_overlay_call(token, cx);
        cx.notify();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_incoming(&mut self, index: usize) -> u64 {
        let peer = self.peer(index);
        assert!(self.demo && peer.0 == Store::Steam);
        self.rt.messenger.rings.put(
            peer,
            (self.rt.user, self.rt.steam.generation),
            Instant::now() + Duration::from_secs(60),
            None,
        )
    }

    fn offered(&self) -> Option<(&Offer, usize)> {
        let offer = self.rt.messenger.rings.offer.as_ref()?;
        if self.rt.prefs.hide_incoming_calls
            || self.rt.login.active()
            || self.needs_welcome()
            || self.changing_profile()
            || offer.expires <= Instant::now()
            || offer.session != (self.rt.user, self.rt.steam.generation)
        {
            return None;
        }
        if let Some(request) = &offer.request {
            if Some(offer.session) != self.chat_profile()
                || !self.can_message(offer.peer)
                || self
                    .rt
                    .steam
                    .social
                    .as_ref()?
                    .incoming_voice(self.rt.user)
                    .as_ref()
                    != Some(request)
            {
                return None;
            }
        } else if !cfg!(feature = "previews") || !self.demo {
            return None;
        }
        Some((offer, self.peer_index(offer.peer)?))
    }

    pub(crate) fn incoming_alert(&self) -> Option<(usize, u64)> {
        if self.rt.messenger.rings.answering() {
            return None;
        }
        self.offered().map(|(r, i)| (i, r.token))
    }

    pub(crate) fn voice_banner(
        &self,
        width: f32,
        top: f32,
        cx: &mut Cx,
    ) -> Option<impl IntoElement> {
        if self.agreement.is_some() {
            return None;
        }
        let (index, token) = self.incoming_alert()?;
        let owner = cx.weak_entity();
        Some(crate::incoming::alert(
            self,
            index,
            token,
            width,
            top,
            move |answer, _, cx| {
                let _ = owner.update(cx, |app, cx| app.reply_incoming(token, answer, cx));
            },
        ))
    }

    pub(crate) fn reply_incoming(&mut self, token: u64, accept: bool, cx: &mut Cx) -> bool {
        if self.rt.messenger.rings.answering() {
            return false;
        }
        let Some((offer, _)) = self.offered().filter(|(o, _)| o.token == token) else {
            return false;
        };
        if !accept {
            if let Some(request) = &offer.request {
                if !self
                    .rt
                    .steam
                    .social
                    .as_ref()
                    .is_some_and(|api| api.decline_voice(self.rt.user, request))
                {
                    self.notice("Не удалось отклонить звонок. Проверьте соединение со Steam.");
                    cx.notify();
                    return false;
                }
            }
            self.rt.messenger.clear_rings();
        } else {
            // If invoked from the chat or overlay itself the window is still
            // borrowed. Re-enter only after GPUI finishes dispatching the click.
            self.rt.messenger.rings.answering = Some(token);
            self.rt.messenger.rings.sound = sound::Ring::default();
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |app, cx| {
                    if app.rt.messenger.rings.answering != Some(token) {
                        return;
                    }
                    if let Some((o, _)) = app.offered().filter(|(o, _)| o.token == token) {
                        let peer = o.peer;
                        app.open_conversation(peer.0, peer.1, cx);
                    } else {
                        app.rt.messenger.rings.cancel_intent();
                    }
                    cx.notify();
                });
            });
        }
        cx.notify();
        true
    }

    // The overlay owns a different GPUI entity, so this path can atomically
    // revalidate and consume the same offer without a desktop focus handoff.
    pub(super) fn answer_in_game(
        &mut self,
        token: u64,
        peer: Peer,
        chat: &mut Messenger,
        cx: &mut Context<Messenger>,
    ) {
        if self.rt.messenger.rings.answering()
            || self
                .offered()
                .is_none_or(|(offer, _)| offer.token != token || offer.peer != peer)
        {
            return;
        }
        self.rt.messenger.rings.answering = Some(token);
        self.rt.messenger.rings.sound = sound::Ring::default();
        self.connect_answer_for(Some(peer), chat, cx);
    }

    pub(super) fn connect_answer(&mut self, chat: &mut Messenger, cx: &mut Context<Messenger>) {
        self.connect_answer_for(chat.selected, chat, cx);
    }

    fn connect_answer_for(
        &mut self,
        target: Option<Peer>,
        chat: &mut Messenger,
        cx: &mut Context<Messenger>,
    ) {
        let Some(token) = self.rt.messenger.rings.answering.take() else {
            return;
        };
        let Some((offer, _)) = self.offered().filter(|(o, _)| o.token == token) else {
            return;
        };
        let peer = offer.peer;
        if chat.call.is_some()
            || target != Some(peer)
            || chat.accounts.changed(self, Store::Steam)
        {
            return;
        }
        if chat.selected == Some(peer) {
            chat.voice = None;
            chat.panel_motion = PanelMotion::default();
            chat.thread.reactions.picker = None;
        }
        if let Some(req) = &offer.request {
            if self.demo || cfg!(any(test, feature = "previews")) {
                return;
            }
            let Some(social) = self.rt.steam.social.clone() else {
                return;
            };
            let result = crate::voice::answer(social, self.rt.user, req);
            if result.is_ok() {
                self.rt.messenger.clear_rings();
            } else {
                self.chat_failure_sound(peer);
            }
            chat.install_call(peer, result, cx);
        } else {
            #[cfg(feature = "previews")]
            if self.demo {
                self.rt.messenger.clear_rings();
                chat.call = Some(ActiveCall::preview(peer));
            }
        }
        cx.notify();
    }

    pub(crate) fn controller_call_focus(&self) -> Option<u64> {
        self.rt.messenger.rings.focused
    }

    pub(crate) fn incoming_focused(&self, token: u64) -> bool {
        self.rt.couch.active && self.controller_call_focus() == Some(token)
    }

    pub(crate) fn unfocus_call(&mut self, cx: &mut Cx) {
        if self.rt.messenger.rings.focused.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn incoming_key(&mut self, e: &KeyDownEvent, cx: &mut Cx) -> bool {
        if e.keystroke.modifiers.control || e.keystroke.modifiers.alt {
            self.unfocus_call(cx);
            return false;
        }
        let key = e.keystroke.key.as_str();
        let focusing = self
            .incoming_alert()
            .is_some_and(|(_, token)| self.incoming_focused(token));
        if !focusing && key != "f10" {
            return false;
        }
        if e.is_held {
            return focusing;
        }
        // A controller selection cannot grant consent to a separate keyboard
        // user typing in chat, and Space is always text, never an answer.
        let button = match key {
            "f10" => Pad::Start,
            "escape" => Pad::B,
            "enter" if self.rt.messenger.rings.by_keyboard => Pad::A,
            "x" if self.rt.messenger.rings.by_keyboard => Pad::X,
            _ => {
                self.unfocus_call(cx);
                return false;
            }
        };
        let handled = self.route_pad(button, true, cx);
        if handled {
            self.rt.couch.keyboard = true;
        }
        handled
    }
    pub(crate) fn incoming_pad(&mut self, button: Pad, cx: &mut Cx) -> bool {
        let handled = self.route_pad(button, false, cx);
        if handled {
            self.rt.couch.keyboard = false;
        }
        handled
    }
    fn route_pad(&mut self, button: Pad, keyboard: bool, cx: &mut Cx) -> bool {
        if !self.rt.couch.active || self.agreement.is_some() {
            return false;
        }
        let Some((_, token)) = self.incoming_alert() else {
            return false;
        };
        if !self.incoming_focused(token) {
            if button != Pad::Start {
                return false;
            }
            self.rt.messenger.rings.focused = Some(token);
            self.rt.messenger.rings.by_keyboard = keyboard;
        } else if self.rt.messenger.rings.by_keyboard != keyboard {
            self.unfocus_call(cx);
        } else {
            match button {
                Pad::A | Pad::X => {
                    self.reply_incoming(token, button == Pad::A, cx);
                }
                Pad::B | Pad::Back | Pad::Start => self.rt.messenger.rings.focused = None,
                _ => {}
            }
        }
        cx.notify();
        true
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::{Duration, Instant, Launcher, Pad, Store};
    use gpui::{point, px, size, AppContext, Modifiers, TestAppContext};

    fn fixture(cx: &mut gpui::Context<Launcher>) -> Launcher {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.rt = crate::runtime::Runtime::preview();
        a.rt.contacts[0].id = 41;
        a.rt.contacts[1].id = 41; // Same number, different service.
        a.rt.prefs.top_nav = true;
        a.motion = false;
        a
    }

    #[gpui::test]
    fn click_routes_to_exact_steam_conversation_and_leaves_other_drafts(cx: &mut TestAppContext) {
        let (owner, ui) = cx.add_window_view(|_, cx| {
            let mut a = fixture(cx);
            a.preview_incoming(0);
            a
        });
        ui.simulate_resize(size(px(1120.), px(744.)));
        ui.run_until_parked();
        let top = crate::view::TOP_NAV + 12.;
        ui.simulate_click(
            point(px(1120. - 293.), px(top + 129.)),
            Modifiers::default(),
        );
        ui.run_until_parked();
        owner.update(ui, |a, cx| {
            assert!(a.incoming_alert().is_none() && a.rt.messenger.window.is_none());
            a.preview_incoming(0);
            cx.notify();
        });
        ui.run_until_parked();
        ui.simulate_click(
            point(px(1120. - 118.), px(top + 129.)),
            Modifiers::default(),
        );
        ui.run_until_parked();
        let window = owner.read_with(ui, |a, _| a.rt.messenger.window.expect("chat window"));
        let peer = (Store::Steam, 41);
        window
            .update(ui, |chat, _, cx| {
                assert_eq!(chat.selected, Some(peer));
                assert_eq!(chat.call.as_ref().map(|c| c.peer), Some(peer));
                chat.hang_up(peer, cx);
            })
            .unwrap();
        owner.update(ui, |a, cx| a.open_messenger(Store::Epic, 41, cx));
        window
            .update(ui, |chat, _, _| {
                chat.drafts.get_mut(&(Store::Epic, 41)).unwrap().text = "черновик".into();
            })
            .unwrap();
        owner.update(ui, |a, cx| {
            let token = a.preview_incoming(0);
            assert!(a.reply_incoming(token, true, cx));
            assert!(!a.reply_incoming(token, false, cx));
        });
        ui.run_until_parked();
        window
            .update(ui, |chat, _, _| {
                assert_eq!(chat.drafts[&(Store::Epic, 41)].text, "черновик");
                assert_eq!(chat.call.as_ref().map(|c| c.peer), Some(peer));
            })
            .unwrap();
        owner.read_with(ui, |a, _| {
            assert!(a.rt.messenger.pending.is_empty() && a.rt.opened.is_empty())
        });
    }

    #[gpui::test]
    fn old_alert_cant_answer_a_second_call_or_a_new_session(cx: &mut TestAppContext) {
        let owner = cx.new(fixture);
        owner.update(cx, |a, cx| {
            let first = a.preview_incoming(0);
            let second = a.preview_incoming(0);
            assert!(!a.reply_incoming(first, true, cx));
            a.rt.prefs.hide_incoming_calls = true;
            assert!(a.incoming_alert().is_none());
            assert!(!a.reply_incoming(second, true, cx));
            a.rt.prefs.hide_incoming_calls = false;
            a.rt.steam.generation += 1;
            assert!(!a.reply_incoming(second, true, cx));
            let stale = a.preview_incoming(0);
            a.rt.messenger.rings.offer.as_mut().unwrap().expires =
                Instant::now() - Duration::from_secs(1);
            assert!(!a.reply_incoming(stale, true, cx));
            let third = a.preview_incoming(0);
            assert!(a.reply_incoming(third, true, cx));
            // Account switch while GPUI is still dispatching the click.
            a.rt.messenger.reset(Store::Steam);
        });
        cx.run_until_parked();
        owner.read_with(cx, |a, _| {
            assert!(a.rt.messenger.window.is_none() && a.incoming_alert().is_none())
        });
    }

    #[gpui::test]
    fn controller_must_focus_each_call_before_confirming(cx: &mut TestAppContext) {
        let owner = cx.new(fixture);
        owner.update(cx, |a, cx| {
            a.rt.couch.active = true;
            let old = a.preview_incoming(0);
            assert!(!a.incoming_pad(Pad::A, cx));
            assert!(!a.incoming_pad(Pad::X, cx));
            assert!(a.incoming_pad(Pad::Start, cx) && a.incoming_focused(old));
            assert!(a.incoming_pad(Pad::B, cx) && !a.incoming_focused(old));
            assert!(a.incoming_pad(Pad::Start, cx));
            let new = a.preview_incoming(0);
            assert!(!a.incoming_focused(new) && !a.incoming_pad(Pad::A, cx));
            assert!(a.incoming_pad(Pad::Start, cx) && a.incoming_pad(Pad::X, cx));
            assert!(a.incoming_alert().is_none());
        });
    }
}
