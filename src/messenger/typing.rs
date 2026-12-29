use super::{Cx, Launcher, Peer, Store};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const LIFETIME: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Indicators {
    deadlines: HashMap<u64, Instant>,
    timer: Option<gpui::Task<()>>,
}

impl Indicators {
    pub(crate) fn clear_peer(&mut self, id: u64) {
        self.deadlines.remove(&id);
    }

    pub(crate) fn retain(&mut self, members: &HashSet<u64>) {
        self.deadlines.retain(|id, _| members.contains(id));
    }

    fn record(&mut self, id: u64, received: Instant, now: Instant) {
        let expiry = received + LIFETIME;
        if expiry > now && received <= now {
            let deadline = self.deadlines.entry(id).or_insert(expiry);
            *deadline = (*deadline).max(expiry);
        }
    }

    fn prune(&mut self, now: Instant) -> Option<Instant> {
        self.deadlines.retain(|_, expiry| *expiry > now);
        self.deadlines.values().min().copied()
    }

    pub(crate) fn active(&self, id: u64, now: Instant) -> bool {
        self.deadlines.get(&id).is_some_and(|t| *t > now)
    }
}

impl Launcher {
    // Incoming only. Keystrokes and drafts never leave the device.
    pub(crate) fn peer_typing(&self, peer: Peer) -> bool {
        !self.rt.prefs.hide_typing
            && peer.0 == Store::Steam
            && self.rt.messenger.typing.active(peer.1, Instant::now())
            && self.can_message(peer)
    }

    pub(crate) fn typing_push(&mut self, id: u64, received: Instant, cx: &mut Cx) {
        if self.rt.prefs.hide_typing {
            return;
        }
        let indicators = &mut self.rt.messenger.typing;
        indicators.record(id, received, Instant::now());
        if indicators.timer.is_some() {
            return;
        }
        let Some(mut deadline) = indicators.prune(Instant::now()) else {
            return;
        };
        // A single wake-up handles every conversation. Dropping this session
        // cancels the timer, including on an account change or reconnection.
        indicators.timer = Some(cx.spawn(async move |owner, cx| loop {
            cx.background_executor()
                .timer(deadline.saturating_duration_since(Instant::now()))
                .await;
            let Ok(Some(next)) = owner.update(cx, |app, cx| {
                let indicators = &mut app.rt.messenger.typing;
                let before = indicators.deadlines.len();
                let next = indicators.prune(Instant::now());
                if next.is_none() {
                    indicators.timer = None;
                }
                if indicators.deadlines.len() != before {
                    cx.notify();
                }
                next
            }) else {
                break;
            };
            deadline = next;
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "previews")]
    use ::core::prelude::v1::test;

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn hiding_typing_clears_the_timer_and_ignores_new_pushes(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            app.typing_push(1, Instant::now(), cx);
            assert!(app.rt.messenger.typing.timer.is_some());
            app.rt.prefs.hide_typing = true;
            app.apply_chat_preferences(cx);
            app.typing_push(2, Instant::now(), cx);
            assert!(app.rt.messenger.typing.timer.is_none());
            assert!(app.rt.messenger.typing.deadlines.is_empty());
            app.rt.prefs.hide_typing = false;
            app.apply_chat_preferences(cx);
            app.typing_push(3, Instant::now(), cx);
            assert!(app.rt.messenger.typing.active(3, Instant::now()));
            assert_eq!(app.rt.messenger.total_unread(), 0);
        });
    }

    #[test]
    fn duplicate_typing_never_shortens_an_indicator_or_revives_old_events() {
        let start = Instant::now();
        let second = start + Duration::from_secs(1);
        let mut typing = Indicators::default();
        typing.record(1, second, second);
        typing.record(1, start, second);
        typing.record(2, start, second);
        assert_eq!(typing.prune(start + LIFETIME), Some(second + LIFETIME));
        assert!(!typing.active(2, start + LIFETIME));
        typing.record(2, start, start + LIFETIME);
        assert!(typing.active(1, start + LIFETIME));
        assert!(!typing.active(2, start + LIFETIME));
        assert_eq!(typing.prune(second + LIFETIME), None);
    }

    #[test]
    fn messages_friend_removal_and_sign_out_are_scoped() {
        let mut state = super::super::State::default();
        let now = Instant::now();
        for id in 1..=3 {
            state.typing.record(id, now, now);
        }
        assert_eq!(state.total_unread(), 0);
        state.incoming(Store::Epic, 1);
        assert!(state.typing.active(1, now));
        state.incoming(Store::Steam, 1);
        assert!(!state.typing.active(1, now));
        state.typing.retain(&HashSet::from([3]));
        assert!(!state.typing.active(2, now));
        assert!(state.typing.active(3, now));
        state.reset(Store::Steam);
        assert!(!state.typing.active(3, now));
    }
}
