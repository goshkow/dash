//! One-to-one Steam calls. CM carries signaling only. The caller
//! owns the microphone, WebRTC transport, user consent and UI timeouts.
//! Interoperability reference: https://github.com/vaporlens/vaporchat
//! (packages/vaporchat/client/voiceSession.ts). No client code is embedded.
use super::{
    Connection, EMsg, Mutex, Packet, Relation, Roster, Service, Social, is_person, mpsc, oneshot,
};
use std::sync::{Arc, RwLock, Weak};
use tokio::runtime::Handle;

mod call;
mod incoming;
mod wire;

pub use incoming::Incoming;

type Result<T> = std::result::Result<T, &'static str>;
type Reply<T> = oneshot::Sender<Result<T>>;
const CLOSED: &str = "Соединение со Steam прервано";
const BAD_DATA: &str = "Не удалось согласовать параметры звука со Steam";
const BUSY: &str = "Голосовой чат Steam занят";
const CAPACITY: usize = 32;

/// Opaque proof of the relay connection, valid only for this Link.
#[derive(Clone)]
pub struct Connected(Arc<wire::Session>);

pub enum Event {
    Connected(Connected),
    Accepted(u64),
    Declined(u64),
    Ended(u64),
    Description {
        version: u64,
        sdp: String,
        peer_ssrcs: Vec<u32>,
    },
    Disconnected,
}

enum Command {
    Initiate(String, String, Reply<String>),
    Answer(bool, Reply<u64>),
    Request(Reply<u64>),
    Bind(u64, Connected, Reply<()>),
    Ack(u64, Reply<()>),
    Status(u64, bool, Reply<()>),
    End(u64, Reply<()>),
}

/// Dropping the sole handle cancels the link. If Steam has already issued
/// a chat ID, the CM worker can still release it after a late RPC reply.
pub struct Link {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
}

impl Link {
    fn queue<T>(
        &self,
        make: impl FnOnce(Reply<T>) -> Command,
    ) -> Result<oneshot::Receiver<Result<T>>> {
        let (tx, rx) = oneshot::channel();
        self.commands.try_send(make(tx)).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => BUSY,
            mpsc::error::TrySendError::Closed(_) => CLOSED,
        })?;
        Ok(rx)
    }

    async fn send<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> Result<T> {
        self.queue(make)?.await.unwrap_or(Err(CLOSED))
    }

    /// Raw, candidate-free offer SDP in, raw answer SDP out.
    pub async fn initiate(&self, offer: String, version: String) -> Result<String> {
        self.send(|tx| Command::Initiate(offer, version, tx)).await
    }

    /// Call only after both local ICE and Event::Connected.
    pub async fn request(&self) -> Result<u64> {
        self.send(Command::Request).await
    }

    pub async fn bind(&self, chat: u64, connection: Connected) -> Result<()> {
        self.send(|tx| Command::Bind(chat, connection, tx)).await
    }

    pub fn queue_ack(&self, version: u64) -> Result<oneshot::Receiver<Result<()>>> {
        self.queue(|tx| Command::Ack(version, tx))
    }

    /// Advertises mute status. The media engine must mute its track first.
    pub fn queue_status(&self, chat: u64, muted: bool) -> Result<oneshot::Receiver<Result<()>>> {
        self.queue(|tx| Command::Status(chat, muted, tx))
    }

    /// Releases the local call without waiting for the server to respond.
    /// Success means the authenticated socket accepted the hangup request.
    pub async fn end(&self, chat: u64) -> Result<()> {
        self.send(|tx| Command::End(chat, tx)).await
    }

    pub async fn recv(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}

// Neither WebRTC push contains a partner or chat ID. Permit exactly one
// subscriber on the CM session and never retain pushes between attempts.
pub(super) struct Hub(RwLock<Option<Session>>, tokio::sync::watch::Sender<u64>);

impl Default for Hub {
    fn default() -> Self {
        Self(RwLock::new(None), tokio::sync::watch::channel(0).0)
    }
}

struct Session {
    runtime: Handle,
    connection: Weak<Mutex<Connection>>,
    owner: u64,
    id: i32,
    route: Option<(u64, mpsc::Sender<Packet>)>,
    // Keep the reservation through cleanup even when the push route is gone.
    // EndOneOnOneChat has no chat ID and must never cancel a later attempt.
    lease: Weak<()>,
    inbox: incoming::Inbox,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Voice")
    }
}

impl Hub {
    fn changed(&self) {
        self.1.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub(super) fn reset(&self) {
        if self
            .0
            .write()
            .is_ok_and(|mut slot| slot.take().is_some_and(|s| s.inbox.pending.is_some()))
        {
            self.changed();
        }
    }

    pub(super) fn retain_friend(&self, roster: &Roster) {
        let Ok(mut slot) = self.0.write() else { return };
        let Some(session) = slot.as_mut() else { return };
        let removed = |peer| {
            roster.owner != Some(session.owner) || roster.relation(peer) != Some(Relation::Friend)
        };
        if session
            .route
            .as_ref()
            .is_some_and(|(peer, _)| removed(*peer))
        {
            session.route = None;
        }
        if session
            .inbox
            .pending
            .as_ref()
            .is_some_and(|v| removed(v.peer()))
        {
            session.inbox.pending = None;
            drop(slot);
            self.changed();
        }
    }
}

pub(crate) struct Guard(Arc<Hub>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.reset();
    }
}

impl Service {
    /// The guard also closes the route on early return or task cancellation.
    pub(crate) async fn voice_session(&self, connection: &Arc<Mutex<Connection>>) -> Guard {
        let hub = &self.handle.voice;
        let state = connection.lock().await.state_snapshot().await;
        if let (Some(owner), Some(id)) = (state.steamid, state.client_session_id)
            && let Ok(mut slot) = hub.0.write()
        {
            *slot = Some(Session {
                runtime: Handle::current(),
                connection: Arc::downgrade(connection),
                owner,
                id,
                route: None,
                lease: Weak::new(),
                inbox: Default::default(),
            });
        }
        Guard(hub.clone())
    }

    pub(crate) fn observe_voice(&self, packet: &Packet) {
        if !matches!(
            packet.target_job_name(),
            Some(
                wire::SESSION
                    | wire::UPDATE
                    | wire::RESPONSE
                    | wire::ENDED
                    | wire::REQUESTED
                    | wire::LEFT
                    | wire::JOINED
            )
        ) || ![
            EMsg::ServiceMethod.raw(),
            EMsg::ServiceMethodSendToClient.raw(),
        ]
        .contains(&packet.emsg)
            || packet.body.len() > wire::MAX_PUSH
        {
            return;
        }
        // Keep the roster -> voice lock order used by account updates and
        // local button actions. Never run network or UI work on this path.
        let Ok(roster) = self.handle.roster.read() else {
            return;
        };
        let hub = &self.handle.voice;
        let Ok(mut slot) = hub.0.write() else { return };
        let Some(session) = slot.as_mut() else { return };
        if !addressed(packet, session.owner, session.id) {
            return;
        }
        let changed = match packet.target_job_name() {
            Some(wire::REQUESTED) => packet.decode_body::<wire::Requested>().is_ok_and(|ring| {
                session.inbox.request(
                    &roster,
                    session.owner,
                    ring,
                    session.lease.strong_count() != 0,
                    session.route.as_ref().map(|(peer, _)| *peer),
                )
            }),
            Some(wire::ENDED) => packet
                .decode_body::<wire::Ended>()
                .is_ok_and(|end| session.inbox.ended(&end)),
            Some(wire::JOINED | wire::LEFT) => {
                packet.decode_body::<wire::Member>().is_ok_and(|member| {
                    session
                        .inbox
                        .member(&member, packet.target_job_name() == Some(wire::JOINED))
                })
            }
            _ => false,
        };
        if !matches!(
            packet.target_job_name(),
            Some(wire::REQUESTED | wire::JOINED)
        ) && let Some((_, tx)) = &session.route
            && tx.try_send(packet.clone()).is_err()
        {
            // Never block the shared CM event loop or silently skip an SDP.
            session.route = None;
        }
        drop(slot);
        drop(roster);
        if changed {
            hub.changed();
        }
    }
}

fn addressed(packet: &Packet, owner: u64, session: i32) -> bool {
    packet.header.steamid.is_none_or(|id| id == owner)
        && packet
            .header
            .client_sessionid
            .is_none_or(|id| id == session)
}

impl Social {
    /// Reserve a single outgoing call on the current authenticated session.
    /// This does no network or audio work until the caller submits an offer.
    pub fn voice(&self, owner: u64, peer: u64) -> Option<Link> {
        self.reserve(owner, peer, None).map(|(link, _)| link)
    }

    fn reserve(&self, owner: u64, peer: u64, request: Option<&Incoming>) -> Option<(Link, Handle)> {
        let roster = self.roster.read().ok()?;
        if self.sender.is_closed()
            || !is_person(owner)
            || roster.owner != Some(owner)
            || roster.relation(peer) != Some(Relation::Friend)
        {
            return None;
        }
        let mut slot = self.voice.0.write().ok()?;
        let session = slot.as_mut()?;
        let clear = session.inbox.pending.is_some();
        if session.owner != owner
            || session.connection.strong_count() == 0
            || session.lease.strong_count() != 0
            || !session.inbox.claim(peer, request)
        {
            return None;
        }
        let (pushes, incoming) = mpsc::channel(CAPACITY);
        let (commands, requests) = mpsc::channel(8);
        let (events, rx) = mpsc::channel(CAPACITY);
        session.route = Some((peer, pushes));
        let lease = Arc::new(());
        session.lease = Arc::downgrade(&lease);
        let worker = Worker {
            lease,
            owner,
            peer,
            session: session.id,
            social: self.clone(),
            connection: session.connection.clone(),
            incoming,
            requests,
            events,
            call: call::State::new(request.cloned()),
        };
        let runtime = session.runtime.clone();
        drop(slot);
        drop(roster);
        if clear {
            self.voice.changed();
        }
        runtime.spawn(worker.run());
        Some((
            Link {
                commands,
                events: rx,
            },
            runtime,
        ))
    }
}

struct Worker {
    lease: Arc<()>,
    owner: u64,
    peer: u64,
    session: i32,
    social: Social,
    connection: Weak<Mutex<Connection>>,
    incoming: mpsc::Receiver<Packet>,
    requests: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    call: call::State,
}
