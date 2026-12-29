//! Personal Steam friend nicknames never replace public persona names. The
//! authenticated roster owns these strings and drops them on disconnect.
use super::*;
use steam_cm_protocol::protobuf::{
    CMsgClientPlayerNicknameList, CMsgClientSetPlayerNickname, CMsgClientSetPlayerNicknameResponse,
};

const PERSON: u64 = 0x0110_0001_0000_0000;
const MAX_ROWS: usize = 8192;
const CHANGED: &str = "PlayerClient.NotifyFriendNicknameChanged#1";

#[derive(prost::Message, Clone, PartialEq)]
struct Entry {
    #[prost(fixed32, optional, tag = "1")]
    account: Option<u32>,
    #[prost(string, optional, tag = "2")]
    nickname: Option<String>,
}

#[derive(prost::Message, Clone, PartialEq)]
struct Snapshot {
    #[prost(message, repeated, tag = "1")]
    rows: Vec<Entry>,
}

type Rows = BTreeMap<u64, String>;
type Result<T> = std::result::Result<T, SocialError>;

fn safe(value: &str) -> bool {
    value.len() <= 256 && !value.chars().any(|c| c.is_control() ||
        matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
}

fn entries(rows: impl Iterator<Item = (u64, String)>) -> Option<Rows> {
    let mut result = Rows::new();
    for (id, value) in rows {
        if result.len() >= MAX_ROWS
            || !is_person(id)
            || value.len() > 256
            || result.insert(id, value).is_some()
        {
            return None;
        }
    }
    Some(result)
}

#[derive(Default)]
pub(super) struct List {
    identity: Arc<()>,
    rows: Rows,
    ready: bool,
    revision: u64,
    started: bool,
}

impl std::fmt::Debug for List {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("List")
            .field("count", &self.rows.len())
            .finish()
    }
}

impl List {
    pub(super) fn forget(&mut self, peer: u64) {
        if self.rows.remove(&peer).is_some() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn retain_friends(&mut self, people: &BTreeMap<u64, (Relation, String)>) {
        self.rows
            .retain(|id, _| people.get(id).is_some_and(|p| p.0 == Relation::Friend));
    }

    fn apply(&mut self, rows: Rows, full: bool) {
        if full {
            self.rows.clear();
            self.ready = true;
        }
        for (id, name) in rows {
            if name.is_empty() {
                self.rows.remove(&id);
            } else if self.rows.len() < MAX_ROWS || self.rows.contains_key(&id) {
                self.rows.insert(id, name);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Roster {
    fn nickname(&self, owner: u64, peer: u64) -> Option<&str> {
        if self.owner != Some(owner) || self.relation(peer) != Some(Relation::Friend) {
            return None;
        }
        // A nickname created in another client may contain characters that
        // DASH can't safely display. That one entry is unavailable, not blank
        // (which would permit overwriting it), and other friends still work.
        match self.nicknames.rows.get(&peer) {
            Some(value) => safe(value).then_some(value.as_str()),
            None => self.nicknames.ready.then_some(""),
        }
    }

    fn merge_nicknames(&mut self, mut rows: Rows, full: bool) {
        if self.ready {
            rows.retain(|&id, _| self.relation(id) == Some(Relation::Friend));
        }
        self.nicknames.apply(rows, full);
    }
}

impl Service {
    pub(crate) fn observe_nicknames(&self, packet: &Packet) {
        let legacy = packet.emsg == EMsg::ClientPlayerNicknameList.raw();
        if !legacy
            && !([
                EMsg::ServiceMethod.raw(),
                EMsg::ServiceMethodSendToClient.raw(),
            ]
            .contains(&packet.emsg)
                && packet.header.target_job_name.as_deref() == Some(CHANGED))
        {
            return;
        }
        let (rows, full) = if legacy {
            let Ok(list) = packet.decode_body::<CMsgClientPlayerNicknameList>() else {
                return;
            };
            let removal = list.removal();
            let full = !removal && !list.incremental();
            (
                entries(list.nicknames.into_iter().map(|row| {
                    (
                        row.steamid(),
                        if removal {
                            String::new()
                        } else {
                            row.nickname.unwrap_or_default()
                        },
                    )
                })),
                full,
            )
        } else {
            let Ok(e) = packet.decode_body::<Entry>() else {
                return;
            };
            (
                entries(std::iter::once((
                    PERSON | u64::from(e.account()),
                    e.nickname.unwrap_or_default(),
                ))),
                false,
            )
        };
        let (Some(rows), Ok(mut r)) = (rows, self.handle.roster.write()) else {
            return;
        };
        if r.owner.is_none()
            || packet
                .header
                .steamid
                .is_some_and(|id| id != 0 && Some(id) != r.owner)
        {
            return;
        }
        r.merge_nicknames(rows, full);
    }

    // Not every session gets a full push or another FriendsList. A single
    // bounded task per login also handles transient failure and racing deltas.
    pub(crate) fn ensure_nicknames(&self, connection: Arc<Mutex<Connection>>) {
        let Some(load) = Load::start(&self.handle) else {
            return;
        };
        let connection = Arc::downgrade(&connection);
        tokio::spawn(async move {
            load.run(Duration::from_secs(3), || async {
                let conn = connection.upgrade().ok_or(SocialError::Changed)?;
                fetch(&conn, load.owner).await
            })
            .await;
        });
    }
}

struct Load {
    social: Social,
    owner: u64,
    identity: Arc<()>,
}

impl Load {
    fn start(social: &Social) -> Option<Self> {
        let mut r = social.roster.write().ok()?;
        let owner = r.owner?;
        if !r.ready || r.nicknames.ready || r.nicknames.started {
            return None;
        }
        r.nicknames.started = true;
        Some(Self {
            social: social.clone(),
            owner,
            identity: r.nicknames.identity.clone(),
        })
    }

    fn active(&self, r: &Roster) -> bool {
        !self.social.sender.is_closed()
            && r.owner == Some(self.owner)
            && Arc::ptr_eq(&self.identity, &r.nicknames.identity)
            && !r.nicknames.ready
    }

    async fn run<F: std::future::Future<Output = Result<Rows>>>(
        &self,
        backoff: Duration,
        mut read: impl FnMut() -> F,
    ) {
        for delay in [Duration::ZERO, backoff, backoff * 4] {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let revision = {
                let Ok(r) = self.social.roster.read() else {
                    return;
                };
                if !self.active(&r) {
                    return;
                }
                r.nicknames.revision
            };
            let rows = match timeout(WAIT, read()).await {
                Ok(Ok(rows)) => rows,
                Ok(Err(SocialError::Unconfirmed)) | Err(_) => continue,
                Ok(Err(_)) => return,
            };
            let Ok(mut r) = self.social.roster.write() else {
                return;
            };
            if !self.active(&r) {
                return;
            }
            if r.nicknames.revision == revision {
                r.merge_nicknames(rows, true);
                return;
            }
        }
    }
}

async fn fetch(connection: &Mutex<Connection>, owner: u64) -> Result<Rows> {
    let reply = {
        let conn = connection.lock().await;
        let state = conn.state_snapshot().await;
        if state.steamid != Some(owner) || state.client_session_id.is_none() {
            return Err(SocialError::Changed);
        }
        let header = CMsgProtoBufHeader {
            steamid: Some(owner),
            client_sessionid: state.client_session_id,
            target_job_name: Some("Player.GetNicknameList#1".into()),
            ..Default::default()
        };
        conn.send_request(EMsg::ServiceMethodCallFromClient, header, &())
            .await
            .map_err(|_| SocialError::Unconfirmed)?
    };
    let packet = reply
        .await
        .ok()
        .and_then(|v| v.ok())
        .ok_or(SocialError::Unconfirmed)?;
    let snapshot = confirmed(packet)?
        .decode_body::<Snapshot>()
        .map_err(|_| SocialError::Unconfirmed)?;
    entries(snapshot.rows.into_iter().map(|e| {
        (
            PERSON | u64::from(e.account()),
            e.nickname.unwrap_or_default(),
        )
    }))
    .ok_or(SocialError::Unconfirmed)
}

impl Social {
    /// An empty value is a known friend without a nickname. None is unknown.
    pub fn nickname(&self, owner: u64, peer: u64) -> Option<String> {
        if self.sender.is_closed() {
            return None;
        }
        self.roster
            .read()
            .ok()?
            .nickname(owner, peer)
            .map(str::to_owned)
    }

    pub fn submit_nickname(
        &self,
        owner: u64,
        peer: u64,
        before: &str,
        after: &str,
    ) -> Option<oneshot::Receiver<Outcome>> {
        let r = self.roster.read().ok()?;
        if r.nickname(owner, peer) != Some(before)
            || before == after
            || !safe(after)
            || after.trim() != after
            || after.chars().count() > 32
        {
            return None;
        }
        let (reply, rx) = oneshot::channel();
        let request = Request {
            owner,
            peer,
            identity: r.nicknames.identity.clone(),
            before: before.into(),
            after: after.into(),
            queued: Instant::now(),
            reply,
        };
        self.sender.try_send(Work::Nickname(request)).ok()?;
        Some(rx)
    }
}

pub(crate) struct Request {
    owner: u64,
    peer: u64,
    identity: Arc<()>,
    before: String,
    after: String,
    queued: Instant,
    reply: oneshot::Sender<Outcome>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Nickname edit")
    }
}

fn receipt(packet: Packet) -> Outcome {
    if packet.emsg != EMsg::AMClientSetPlayerNicknameResponse.raw() {
        return Err(SocialError::Unconfirmed);
    }
    if let Some(code) = packet.header.eresult.filter(|v| *v != 1) {
        return Err(SocialError::Rejected(code));
    }
    let response = packet
        .decode_body::<CMsgClientSetPlayerNicknameResponse>()
        .map_err(|_| SocialError::Unconfirmed)?;
    match response.eresult {
        Some(1) => Ok(()),
        Some(n) => Err(SocialError::Rejected(n as i32)),
        None => Err(SocialError::Unconfirmed),
    }
}

impl Request {
    pub(super) async fn run(self, connection: &Mutex<Connection>, social: &Social) {
        let result = timeout(WAIT, self.write(connection, social))
            .await
            .unwrap_or(Err(SocialError::Unconfirmed));
        let _ = self.reply.send(result);
    }

    fn current(&self, r: &Roster) -> bool {
        Arc::ptr_eq(&self.identity, &r.nicknames.identity)
            && r.nickname(self.owner, self.peer) == Some(&self.before)
    }

    async fn write(&self, connection: &Mutex<Connection>, social: &Social) -> Outcome {
        if self.reply.is_closed() || !social.roster.read().is_ok_and(|r| self.current(&r)) {
            return Err(SocialError::Changed);
        }
        let before = fetch(connection, self.owner).await?;
        let current = before.get(&self.peer).map_or("", String::as_str);
        if current != self.before {
            if let Ok(mut r) = social.roster.write()
                && self.current(&r)
            {
                r.nicknames
                    .apply([(self.peer, current.to_owned())].into(), false);
            }
            return Err(SocialError::Changed);
        }
        let reply = {
            let conn = connection.lock().await;
            let state = conn.state_snapshot().await;
            if state.steamid != Some(self.owner)
                || state.client_session_id.is_none()
                || social.sender.is_closed()
                || self.reply.is_closed()
                || self.queued.elapsed() >= WAIT
                || !social.roster.read().is_ok_and(|r| self.current(&r))
            {
                return Err(SocialError::Changed);
            }
            let header = CMsgProtoBufHeader {
                steamid: state.steamid,
                client_sessionid: state.client_session_id,
                ..Default::default()
            };
            let body = CMsgClientSetPlayerNickname {
                steamid: Some(self.peer),
                nickname: Some(self.after.clone()),
            };
            conn.send_request(EMsg::AMClientSetPlayerNickname, header, &body)
                .await
                .map_err(|_| SocialError::Unconfirmed)?
        };
        let packet = reply
            .await
            .ok()
            .and_then(|v| v.ok())
            .ok_or(SocialError::Unconfirmed)?;
        receipt(packet)?;
        let mut r = social
            .roster
            .write()
            .map_err(|_| SocialError::Unconfirmed)?;
        if self.current(&r) {
            r.nicknames
                .apply([(self.peer, self.after.clone())].into(), false);
        }
        if !Arc::ptr_eq(&self.identity, &r.nicknames.identity)
            || r.nickname(self.owner, self.peer) != Some(&self.after)
        {
            return Err(SocialError::Changed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use steam_cm_protocol::protobuf::c_msg_client_player_nickname_list::PlayerNickname;
    const OWNER: u64 = PERSON + 45;
    const PEER: u64 = PERSON + 46;

    fn setup() -> Service {
        let service = Service::default();
        service.set_owner(Some(OWNER));
        let mut r = service.handle.roster.write().unwrap();
        r.ready = true;
        r.people.insert(PEER, (Relation::Friend, "Atlas".into()));
        r.people
            .insert(PEER + 1, (Relation::Incoming, "Other".into()));
        drop(r);
        service
    }

    fn packet(emsg: EMsg, body: &impl Message) -> Packet {
        Packet {
            emsg: emsg.raw(),
            header: CMsgProtoBufHeader {
                steamid: Some(OWNER),
                ..Default::default()
            },
            body: body.encode_to_vec().into(),
        }
    }

    fn snapshot() -> Packet {
        packet(
            EMsg::ClientPlayerNicknameList,
            &CMsgClientPlayerNicknameList {
                nicknames: vec![PlayerNickname {
                    steamid: Some(PEER),
                    nickname: Some("Саша".into()),
                }],
                ..Default::default()
            },
        )
    }

    #[test]
    fn steam_nicknames_do_not_change_personas_and_expire_on_logout() {
        let service = setup();
        let handle = &service.handle;
        assert!(handle.nickname(OWNER, PEER).is_none());
        service.observe_nicknames(&snapshot());
        assert_eq!(handle.nickname(OWNER, PEER).as_deref(), Some("Саша"));
        assert!(
            handle.nickname(OWNER + 6, PEER).is_none()
                && handle.nickname(OWNER, PEER + 1).is_none()
        );
        let mut push = packet(
            EMsg::ServiceMethod,
            &Entry {
                account: Some(PEER as u32),
                nickname: Some("Мой друг".into()),
            },
        );
        push.header.target_job_name = Some(CHANGED.into());
        service.observe_nicknames(&push);
        assert_eq!(handle.nickname(OWNER, PEER).as_deref(), Some("Мой друг"));
        service.observe_nicknames(&packet(
            EMsg::ClientPlayerNicknameList,
            &CMsgClientPlayerNicknameList {
                removal: Some(true),
                incremental: Some(true),
                nicknames: vec![PlayerNickname {
                    steamid: Some(PEER),
                    nickname: None,
                }],
            },
        ));
        assert_eq!(handle.nickname(OWNER, PEER).as_deref(), Some(""));
        assert_eq!(handle.roster.read().unwrap().people[&PEER].1, "Atlas");
        service.set_owner(None);
        assert!(handle.nickname(OWNER, PEER).is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nickname_load_retries_a_transient_failure_and_a_racing_delta_without_another_roster() {
        let service = setup();
        let handle = &service.handle;
        let load = Load::start(handle).unwrap();
        assert!(Load::start(handle).is_none());
        let mut calls = 0;
        load.run(Duration::ZERO, || {
            calls += 1;
            std::future::ready(match calls {
                1 => Err(SocialError::Unconfirmed),
                2 => {
                    let mut r = handle.roster.write().unwrap();
                    r.merge_nicknames([(PEER, "Новое".into())].into(), false);
                    Ok([(PEER, "Старое".into())].into())
                }
                _ => {
                    assert_eq!(handle.nickname(OWNER, PEER).as_deref(), Some("Новое"));
                    Ok([(PEER, "Новое".into())].into())
                }
            })
        })
        .await;
        assert_eq!(calls, 3);
        assert!(handle.roster.read().unwrap().nicknames.ready);
        assert_eq!(handle.nickname(OWNER, PEER).as_deref(), Some("Новое"));
        assert!(Load::start(handle).is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nickname_retries_stop_on_a_full_push_logout_rejection_or_limit() {
        for scenario in ["push", "logout", "rejection", "timeout"] {
            let service = setup();
            let handle = &service.handle;
            let load = Load::start(handle).unwrap();
            let mut calls = 0;
            load.run(Duration::ZERO, || {
                calls += 1;
                let mut error = SocialError::Unconfirmed;
                match scenario {
                    "push" => service.observe_nicknames(&snapshot()),
                    "logout" => service.set_owner(None),
                    "rejection" => error = SocialError::Rejected(84),
                    _ => {}
                }
                std::future::ready(Err(error))
            })
            .await;
            assert_eq!(
                calls,
                if scenario == "timeout" { 3 } else { 1 },
                "{scenario}"
            );
            assert!(Load::start(handle).is_none());
        }
    }

    #[test]
    fn unsupported_nickname_does_not_disable_other_friends_or_allow_overwriting_it() {
        let service = setup();
        let handle = &service.handle;
        {
            let mut r = handle.roster.write().unwrap();
            r.people
                .insert(PEER + 1, (Relation::Friend, "Other".into()));
            let values = [
                (PEER, "Саша".to_owned()),
                (PEER + 1, "a\u{202e}b".to_owned()),
            ];
            r.merge_nicknames(entries(values.into_iter()).unwrap(), true);
        }
        assert_eq!(handle.nickname(OWNER, PEER).as_deref(), Some("Саша"));
        assert!(handle.nickname(OWNER, PEER + 1).is_none());
        assert!(
            handle
                .submit_nickname(OWNER, PEER + 1, "", "Новое")
                .is_none()
        );
    }

    #[test]
    fn stale_or_malformed_nickname_edits_never_reach_the_wire() {
        let mut service = setup();
        service.observe_nicknames(&snapshot());
        let handle = &service.handle;
        for after in ["Саша", "Привет\n", " abc", "a\u{202e}b", &"a".repeat(33)] {
            assert!(handle.submit_nickname(OWNER, PEER, "Саша", after).is_none());
        }
        assert!(
            handle
                .submit_nickname(OWNER, PEER, "Друг", "Новое")
                .is_none()
        );
        assert!(
            handle
                .submit_nickname(OWNER, PEER + 1, "", "Друг")
                .is_none()
        );
        let _reply = handle.submit_nickname(OWNER, PEER, "Саша", "").unwrap();
        let Work::Nickname(request) = service.requests.try_recv().unwrap() else {
            panic!()
        };
        assert!(request.current(&handle.roster.read().unwrap()));
        service.set_owner(Some(OWNER));
        let mut r = handle.roster.write().unwrap();
        r.ready = true;
        r.people.insert(PEER, (Relation::Friend, "Atlas".into()));
        r.nicknames.apply([(PEER, "Саша".into())].into(), true);
        assert!(!request.current(&r));
    }

    #[test]
    fn nickname_receipt_requires_matching_message_and_explicit_success() {
        let ack = |code| {
            packet(
                EMsg::AMClientSetPlayerNicknameResponse,
                &CMsgClientSetPlayerNicknameResponse { eresult: code },
            )
        };
        assert_eq!(receipt(ack(Some(1))), Ok(()));
        assert!(receipt(ack(None)).is_err());
        assert_eq!(receipt(ack(Some(84))), Err(SocialError::Rejected(84)));
        let mut wrong = ack(Some(1));
        wrong.emsg = EMsg::ClientPlayerNicknameList.raw();
        assert!(receipt(wrong).is_err());
        assert_eq!(EMsg::AMClientSetPlayerNickname.raw(), 5588);
    }
}
