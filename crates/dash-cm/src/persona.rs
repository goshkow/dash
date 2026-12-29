//! Edit the authenticated user's display name on this CM connection only.
use super::{Connection, EMsg, PersonaState, friends, is_person};
use steam_cm_protocol::{
    connection::ConnectionState,
    message::Packet,
    protobuf::{
        CMsgClientChangeStatus, CMsgClientPersonaState, CMsgPersonaChangeResponse,
        CMsgProtoBufHeader,
    },
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    time::{Duration, Instant},
};

// enums_clientserver.proto. Not represented in steam-cm-protocol's reduced EMsg.
const CLIENT_PERSONA_CHANGE_RESPONSE: u32 = 5584;
pub const NAME_LIMIT: usize = 32;

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= NAME_LIMIT
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Disconnected,
    Busy,
    Rejected(u32),
    Unconfirmed,
}
type Outcome = Result<String, Error>;

#[derive(Debug)]
pub(super) struct Change {
    owner: u64,
    name: String,
    until: Instant,
    reply: oneshot::Sender<Outcome>,
}

#[derive(Debug, Clone)]
pub struct Editor(mpsc::Sender<Change>);

impl Editor {
    pub fn same_session(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }

    pub async fn rename(&self, owner: u64, name: String) -> Outcome {
        if !is_person(owner) || !valid_name(&name) {
            return Err(Error::Invalid);
        }
        let (reply, result) = oneshot::channel();
        self.0
            .try_send(Change {
                owner,
                name,
                until: Instant::now() + Duration::from_secs(12),
                reply,
            })
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => Error::Busy,
                mpsc::error::TrySendError::Closed(_) => Error::Disconnected,
            })?;
        result.await.unwrap_or(Err(Error::Unconfirmed))
    }
}

#[derive(Debug)]
pub(super) struct Service {
    pub editor: Editor,
    pub requests: mpsc::Receiver<Change>,
    pub state: PersonaState,
    pub deadline: Option<Instant>,
    pending: Option<Pending>,
}

impl Default for Service {
    fn default() -> Self {
        let (sender, requests) = mpsc::channel(1);
        Self {
            editor: Editor(sender),
            requests,
            state: PersonaState::Online,
            deadline: None,
            pending: None,
        }
    }
}

pub(super) async fn timeout(deadline: Option<Instant>) {
    if let Some(at) = deadline {
        tokio::time::sleep_until(at).await;
    } else {
        std::future::pending().await
    }
}

#[derive(Debug)]
struct Pending {
    change: Change,
    session: i32,
    accepted: bool,
    observed: bool,
}

fn request(
    change: &Change,
    connection: &ConnectionState,
    state: PersonaState,
) -> Result<(CMsgProtoBufHeader, CMsgClientChangeStatus), Error> {
    if connection.steamid != Some(change.owner)
        || connection.client_session_id.is_none()
        || connection.close_reason.is_some()
        || change.reply.is_closed()
        || Instant::now() >= change.until
    {
        return Err(Error::Disconnected);
    }
    let (header, mut body) = friends::build_change_status(connection, state);
    body.player_name = Some(change.name.clone());
    body.need_persona_response = Some(true);
    Ok((header, body))
}

impl Service {
    pub async fn submit(&mut self, change: Change, connection: &Mutex<Connection>) {
        if self.pending.is_some() {
            let _ = change.reply.send(Err(Error::Busy));
            return;
        }
        let sent = tokio::time::timeout_at(change.until, async {
            let conn = connection.lock().await;
            let session = conn.state_snapshot().await;
            let (header, body) = request(&change, &session, self.state.clone())?;
            conn.send_message(EMsg::ClientChangeStatus, &header, &body)
                .await
                .map_err(|_| Error::Unconfirmed)?;
            header.client_sessionid.ok_or(Error::Disconnected)
        })
        .await
        .unwrap_or(Err(Error::Unconfirmed));
        match sent {
            Ok(session) => {
                self.deadline = Some(change.until);
                self.pending = Some(Pending {
                    change,
                    session,
                    accepted: false,
                    observed: false,
                });
            }
            Err(error) => {
                let _ = change.reply.send(Err(error));
            }
        }
    }

    pub fn expire(&mut self) {
        self.finish(Err(Error::Unconfirmed));
    }

    fn finish(&mut self, outcome: Outcome) {
        self.deadline = None;
        if let Some(p) = self.pending.take() {
            let _ = p.change.reply.send(outcome);
        }
    }

    pub fn observe(&mut self, packet: &Packet) {
        let Some(p) = self.pending.as_mut() else {
            return;
        };
        if Instant::now() >= p.change.until {
            self.expire();
            return;
        }
        if packet.header.steamid.is_some_and(|id| id != p.change.owner)
            || packet
                .header
                .client_sessionid
                .is_some_and(|id| id != p.session)
        {
            return;
        }
        if packet.emsg == CLIENT_PERSONA_CHANGE_RESPONSE {
            let Ok(reply) = packet.decode_body::<CMsgPersonaChangeResponse>() else {
                return;
            };
            if let Some(result) = reply.result {
                if result != 1 {
                    self.finish(Err(Error::Rejected(result)));
                    return;
                }
                if packet.header.eresult.is_some_and(|r| r != 1) {
                    self.expire();
                    return;
                }
                match reply.player_name.as_deref() {
                    Some(name) if !name.is_empty() && name != p.change.name => return,
                    Some(name) if name == p.change.name => p.observed = true,
                    _ => {}
                }
                p.accepted = true;
            }
        } else if packet.emsg == EMsg::ClientPersonaState.raw() {
            // Some CM responses carry only a result. In that case also require
            // the new name in our own live presence, in either arrival order.
            if let Ok(data) = packet.decode_body::<CMsgClientPersonaState>() {
                p.observed |= data.friends.iter().any(|f| {
                    f.friendid == Some(p.change.owner)
                        && f.player_name.as_deref() == Some(p.change.name.as_str())
                        && f.player_name_pending_review != Some(true)
                });
            }
        }
        if p.accepted && p.observed {
            let name = p.change.name.clone();
            self.finish(Ok(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    const OWNER: u64 = 0x0110_0001_ffff_fffe;
    const NAME: &str = "Игрок 2";

    fn pending() -> (Service, oneshot::Receiver<Outcome>) {
        let (reply, result) = oneshot::channel();
        let until = Instant::now() + Duration::from_secs(12);
        let change = Change {
            name: NAME.into(),
            owner: OWNER,
            until,
            reply,
        };
        (
            Service {
                deadline: Some(until),
                pending: Some(Pending {
                    change,
                    session: 200,
                    accepted: false,
                    observed: false,
                }),
                ..Default::default()
            },
            result,
        )
    }

    fn ack(result: u32, name: Option<&str>) -> Packet {
        Packet {
            emsg: CLIENT_PERSONA_CHANGE_RESPONSE,
            header: CMsgProtoBufHeader::default(),
            body: CMsgPersonaChangeResponse {
                result: Some(result),
                player_name: name.map(str::to_owned),
            }
            .encode_to_vec()
            .into(),
        }
    }

    #[test]
    fn validates_name_and_current_owner_without_changing_visibility() {
        assert!(valid_name(&"я".repeat(32)));
        assert!(!valid_name(&"я".repeat(33)));
        for s in ["", " ", " padded", "trailing ", "A\nB", "A\0B"] {
            assert!(!valid_name(s));
        }
        let (s, _rx) = pending();
        let change = &s.pending.as_ref().unwrap().change;
        let mut state = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(200),
            ..Default::default()
        };
        let (header, request_body) = request(change, &state, PersonaState::Invisible).unwrap();
        assert_eq!(header.steamid, Some(OWNER));
        assert_eq!(request_body.persona_state, Some(7));
        assert_eq!(request_body.player_name.as_deref(), Some(NAME));
        assert_eq!(request_body.need_persona_response, Some(true));
        state.steamid = Some(OWNER - 1);
        assert_eq!(
            request(change, &state, PersonaState::Online),
            Err(Error::Disconnected)
        );
    }

    #[test]
    fn success_must_match_the_requested_name_and_session() {
        let (mut s, mut result) = pending();
        let mut packet = ack(1, Some(NAME));
        packet.header.steamid = Some(OWNER - 1);
        s.observe(&packet);
        packet.header.steamid = Some(OWNER);
        packet.header.client_sessionid = Some(123);
        s.observe(&packet);
        s.observe(&ack(1, Some("Другой игрок")));
        assert!(s.pending.is_some());
        packet.header.client_sessionid = Some(200);
        s.observe(&packet);
        assert_eq!(result.try_recv(), Ok(Ok(NAME.into())));
        assert!(s.deadline.is_none() && s.pending.is_none());
    }

    #[test]
    fn partial_response_needs_live_confirmation_from_our_own_profile() {
        use steam_cm_protocol::protobuf::c_msg_client_persona_state::Friend;
        let (mut s, mut result) = pending();
        s.observe(&ack(1, None));
        let state = |owner, review| Packet {
            emsg: EMsg::ClientPersonaState.raw(),
            header: CMsgProtoBufHeader::default(),
            body: CMsgClientPersonaState {
                friends: vec![Friend {
                    friendid: Some(owner),
                    player_name: Some(NAME.into()),
                    player_name_pending_review: Some(review),
                    ..Default::default()
                }],
                ..Default::default()
            }
            .encode_to_vec()
            .into(),
        };
        s.observe(&state(OWNER - 1, false));
        s.observe(&state(OWNER, true));
        assert!(s.pending.is_some());
        s.observe(&state(OWNER, false));
        assert_eq!(result.try_recv(), Ok(Ok(NAME.into())));
    }

    #[test]
    fn denied_and_expired_edits_never_succeed() {
        let (mut s, mut rejected) = pending();
        s.observe(&ack(84, Some(NAME)));
        assert_eq!(rejected.try_recv(), Ok(Err(Error::Rejected(84))));
        let (mut s, mut expired) = pending();
        s.expire();
        s.observe(&ack(1, Some(NAME)));
        assert_eq!(expired.try_recv(), Ok(Err(Error::Unconfirmed)));
    }
}
