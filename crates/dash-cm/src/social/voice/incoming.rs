//! A ring is a single-use local capability. A second phone or desktop may
//! answer it while our dialog is still open, even on the same Steam account.
use super::*;
use std::{
    collections::VecDeque,
    fmt,
    time::{Duration, Instant},
};
use tokio::sync::watch;

const RING_TIME: Duration = Duration::from_secs(45);

#[derive(Clone)]
pub struct Incoming(Arc<Ring>);
struct Ring {
    owner: u64,
    peer: u64,
    chat: u64,
    expires: Instant,
}

impl PartialEq for Incoming {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Incoming {}
impl fmt::Debug for Incoming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Incoming(..)")
    }
}
impl Incoming {
    pub fn owner(&self) -> u64 {
        self.0.owner
    }
    pub fn peer(&self) -> u64 {
        self.0.peer
    }
    pub fn chat(&self) -> u64 {
        self.0.chat
    }
    pub fn expires(&self) -> Instant {
        self.0.expires
    }
    pub(super) fn current(&self) -> bool {
        Instant::now() < self.expires()
    }
}

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) pending: Option<Incoming>,
    pub(super) claimed: Option<Incoming>,
    seen: VecDeque<u64>,
    pub(super) crossed: bool,
}

impl Inbox {
    fn remember(&mut self, chat: u64) -> bool {
        if self.seen.contains(&chat) {
            return false;
        }
        if self.seen.len() == 64 {
            self.seen.pop_front();
        }
        self.seen.push_back(chat);
        true
    }

    pub(super) fn request(
        &mut self,
        roster: &Roster,
        owner: u64,
        ring: wire::Requested,
        busy: bool,
        active_peer: Option<u64>,
    ) -> bool {
        if !is_person(owner)
            || roster.owner != Some(owner)
            || ring.chat == 0
            || roster.relation(ring.peer) != Some(Relation::Friend)
            || !self.remember(ring.chat)
        {
            return false;
        }
        // Never auto-answer a crossed call. Partner-only End would hang up
        // their other ring too, so require a chat-scoped release instead.
        if busy {
            self.crossed |= active_peer == Some(ring.peer);
            return false;
        }
        if self.pending.as_ref().is_some_and(Incoming::current) {
            return false;
        }
        self.pending = Some(Incoming(Arc::new(Ring {
            owner,
            peer: ring.peer,
            chat: ring.chat,
            expires: Instant::now() + RING_TIME,
        })));
        true
    }

    pub(super) fn ended(&mut self, end: &wire::Ended) -> bool {
        let matches = |call: &Incoming| end.matches(call.owner(), call.peer(), call.chat());
        if self.claimed.as_ref().is_some_and(matches) {
            self.claimed = None;
        }
        if self.pending.as_ref().is_some_and(matches) {
            self.pending = None;
            return true;
        }
        false
    }

    pub(super) fn member(&mut self, member: &wire::Member, joined: bool) -> bool {
        let matches = |call: &Incoming| {
            member.user == if joined { call.owner() } else { call.peer() }
                && member.matches(call.owner(), call.peer(), call.chat())
        };
        // Our own Join can race the reply to a locally confirmed Answer.
        // Only use it to withdraw an as-yet unclaimed ring.
        if !joined && self.claimed.as_ref().is_some_and(matches) {
            self.claimed = None;
        }
        if self.pending.as_ref().is_some_and(matches) {
            self.pending = None;
            return true;
        }
        false
    }

    pub(super) fn claim(&mut self, peer: u64, request: Option<&Incoming>) -> bool {
        let current = self.pending.as_ref().filter(|v| v.current());
        if request.is_some() && current != request
            || request.is_none() && current.is_some_and(|v| v.peer() == peer)
        {
            return false;
        }
        self.claimed = request.cloned();
        self.pending = None;
        self.crossed = false;
        true
    }
}

impl Social {
    /// Subscribe before checking incoming_voice. Expiry is local, so the UI
    /// also schedules one wakeup at the returned invitation's deadline.
    pub fn voice_changes(&self) -> watch::Receiver<u64> {
        self.voice.1.subscribe()
    }

    pub fn incoming_voice(&self, owner: u64) -> Option<Incoming> {
        let roster = self.roster.read().ok()?;
        let slot = self.voice.0.read().ok()?;
        let session = slot.as_ref()?;
        let call = session.inbox.pending.as_ref()?;
        (call.owner() == owner
            && call.current()
            && session.owner == owner
            && session.connection.strong_count() > 0
            && !self.sender.is_closed()
            && roster.owner == Some(owner)
            && roster.relation(call.peer()) == Some(Relation::Friend))
        .then(|| call.clone())
    }

    /// Reserve exactly the ring the user selected. Answering on Steam is
    /// deferred until Link::answer; dropping the link before then is silent.
    pub fn answer_voice(&self, owner: u64, call: &Incoming) -> Option<Link> {
        self.reserve(owner, call.peer(), Some(call))
            .map(|(link, _)| link)
    }

    /// Returns whether the user's decline was queued, not a server receipt.
    pub fn decline_voice(&self, owner: u64, call: &Incoming) -> bool {
        let Some((link, runtime)) = self.reserve(owner, call.peer(), Some(call)) else {
            return false;
        };
        runtime.spawn(async move {
            let _ = link.send(|tx| Command::Answer(false, tx)).await;
        });
        true
    }
}

impl Link {
    /// Call once after explicit consent, before requesting a microphone or
    /// initiating WebRTC. Bind the returned ID after both ICE and Connected.
    pub async fn answer(&self) -> Result<u64> {
        self.send(|tx| Command::Answer(true, tx)).await
    }
}
