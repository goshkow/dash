//! A session-bound view of the Steam roster. All writes stay on the authenticated
//! connection and require the relationship seen on the confirmation screen.
use super::{Connection, EMsg, Presence, Status, community_edit, friends, wardrobe};
use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};
use steam_cm_protocol::{
    ChatMessage,
    connection::ConnectionState,
    message::Packet,
    protobuf::{
        CFriendMessagesSendMessageRequest, CFriendMessagesSendMessageResponse,
        CMsgClientFriendsList, CMsgClientGetUserStats, CMsgClientGetUserStatsResponse,
        CMsgClientPersonaState, CMsgProtoBufHeader,
    },
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(10);
const FRIEND_LOBBY_TTL: Duration = Duration::from_secs(3 * 60);
mod messages;
mod nicknames;
pub mod reactions;
pub mod voice;

/// Public universe, individual account, desktop instance, nonzero account ID.
pub fn is_person(id: u64) -> bool {
    id >> 32 == 0x0110_0001 && id as u32 != 0
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Relation {
    None,
    Incoming,
    Friend,
    Outgoing,
    Restricted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lobby {
    pub app: u32,
    id: u64,
    owner: u64,
}

impl Lobby {
    fn new(owner: u64, app: u32, id: u64) -> Option<Self> {
        // Public chat account with Lobby, optionally also MmsLobby.
        (is_person(owner)
            && app != 0
            && app != u32::MAX
            && matches!(id >> 48, 0x0184 | 0x0186)
            && id as u32 != 0)
            .then_some(Self { app, id, owner })
    }

    pub fn id(self) -> u64 {
        self.id
    }

    /// Steamworks startup arguments. A command string from chat is never involved.
    pub fn launch_args(self) -> [String; 2] {
        ["+connect_lobby".to_owned(), self.id.to_string()]
    }
}

// steammessages_clientserver_mms.proto, CMsgClientMMSInviteToLobby. As in
// SteamKit's SteamMatchmaking.InviteToLobby the header routes by game AppID.
// This EMsg is one-way. A successful socket write does not prove delivery.
#[derive(Clone, prost::Message)]
struct InviteToLobby {
    #[prost(uint32, required, tag = "1")]
    app_id: u32,
    #[prost(fixed64, required, tag = "2")]
    steam_id_lobby: u64,
    #[prost(fixed64, required, tag = "3")]
    steam_id_user_invited: u64,
}

fn invitation(
    state: &ConnectionState,
    id: u64,
    lobby: Lobby,
) -> Result<(CMsgProtoBufHeader, InviteToLobby), SocialError> {
    if state.steamid != Some(lobby.owner)
        || state.client_session_id.is_none()
        || !is_person(id)
        || id == lobby.owner
        || Lobby::new(lobby.owner, lobby.app, lobby.id) != Some(lobby)
    {
        return Err(SocialError::Changed);
    }
    let header = CMsgProtoBufHeader {
        steamid: state.steamid,
        client_sessionid: state.client_session_id,
        routing_appid: Some(lobby.app),
        ..Default::default()
    };
    Ok((
        header,
        InviteToLobby {
            app_id: lobby.app,
            steam_id_lobby: lobby.id,
            steam_id_user_invited: id,
        },
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendAction {
    Add,
    Accept,
    Decline,
    Cancel,
    Remove,
    Invite(Lobby),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocialError {
    Unconfirmed,
    Changed,
    Rejected(i32),
}

type Outcome = Result<(), SocialError>;

#[derive(Default, Debug)]
struct Roster {
    owner: Option<u64>,
    ready: bool,
    people: BTreeMap<u64, (Relation, String)>,
    pending: [usize; 2],
    lobby: Option<(Lobby, Instant)>,
    owner_visible_in_lobby: bool,
    friend_lobbies: BTreeMap<u64, (Lobby, Instant)>,
    nicknames: nicknames::List,
    presence: Option<tokio::sync::watch::Receiver<Presence>>,
}

impl Roster {
    fn relation(&self, id: u64) -> Option<Relation> {
        if !self.ready || !is_person(id) || self.owner == Some(id) {
            return None;
        }
        Some(self.people.get(&id).map_or(Relation::None, |p| p.0))
    }

    fn lobby(&self) -> Option<Lobby> {
        self.current_lobby(None)
    }

    fn current_lobby(&self, external: Option<Instant>) -> Option<Lobby> {
        let (lobby, seen) = self.lobby?;
        let presence = self.presence.as_ref()?;
        // A stop and restart can leave exactly the same set of running apps.
        // Require Steam to publish the lobby again after any presence change.
        if presence.has_changed().ok()? {
            return None;
        }
        let active = presence.borrow();
        (!active.has_changed()
            && self.owner == Some(lobby.owner)
            && active.owner == lobby.owner
            && active.status != Status::Invisible
            && match external {
                None => active.games.contains(&lobby.app),
                // A separate Steam client owns the launch. Require a *new*
                // online persona row, never infer a running game from silence.
                Some(opened) => {
                    active.games.is_empty()
                        && self.owner_visible_in_lobby
                        && seen >= opened
                        && opened.elapsed() < Duration::from_secs(45)
                }
            }
            && seen.elapsed() < Duration::from_secs(90))
        .then_some(lobby)
    }

    fn external_lobby(&self, owner: u64, opened: Instant, activity: (u32, u32)) -> Option<Lobby> {
        let lobby = self.current_lobby(Some(opened))?;
        (self.ready && lobby.owner == owner && activity == (lobby.app, owner as u32))
            .then_some(lobby)
    }

    fn observe_lobby(&mut self, lobby: Option<Lobby>, visible: bool) {
        if let Some(presence) = &mut self.presence {
            presence.mark_unchanged();
        }
        self.lobby = lobby.map(|l| (l, Instant::now()));
        self.owner_visible_in_lobby = lobby.is_some() && visible;
    }

    fn permits(&self, owner: u64, id: u64, action: FriendAction) -> bool {
        if Some(owner) != self.owner || !is_person(owner) {
            return false;
        }
        let expected = match action {
            FriendAction::Add => Relation::None,
            FriendAction::Accept | FriendAction::Decline => Relation::Incoming,
            FriendAction::Cancel => Relation::Outgoing,
            FriendAction::Remove => Relation::Friend,
            FriendAction::Invite(lobby) if self.lobby() == Some(lobby) => Relation::Friend,
            FriendAction::Invite(_) => return false,
        };
        self.relation(id) == Some(expected)
    }

    fn permits_queued(
        &self,
        owner: u64,
        id: u64,
        action: FriendAction,
        external: Option<(Instant, (u32, u32))>,
    ) -> bool {
        match (external, action) {
            (None, _) => self.permits(owner, id, action),
            (Some((opened, activity)), FriendAction::Invite(lobby)) => {
                self.relation(id) == Some(Relation::Friend)
                    && self.external_lobby(owner, opened, activity) == Some(lobby)
            }
            _ => false,
        }
    }

    fn merge(&mut self, data: CMsgClientFriendsList) -> (Vec<friends::Friend>, Vec<u64>) {
        if !data.bincremental() {
            self.people.clear();
            self.friend_lobbies.clear();
            self.ready = true;
        }
        let mut changed = Vec::new();
        for row in data.friends {
            let id = row.ulfriendid();
            if !is_person(id) || self.owner == Some(id) {
                continue;
            }
            let relation = match row.efriendrelationship() {
                0 => Relation::None,
                2 => Relation::Incoming,
                3 => Relation::Friend,
                4 => Relation::Outgoing,
                _ => Relation::Restricted,
            };
            if relation != Relation::Friend {
                self.friend_lobbies.remove(&id);
                self.nicknames.forget(id);
            }
            if relation == Relation::None {
                self.people.remove(&id);
                continue;
            }
            self.people.entry(id).or_insert((relation, String::new())).0 = relation;
            if relation != Relation::Restricted {
                changed.push(id);
            }
        }
        self.pending = [0; 2];
        if !data.bincremental.unwrap_or(false) {
            self.nicknames.retain_friends(&self.people);
        }
        for (relation, _) in self.people.values() {
            match relation {
                Relation::Incoming => self.pending[0] += 1,
                Relation::Outgoing => self.pending[1] += 1,
                _ => {}
            }
        }
        let members = self
            .people
            .iter()
            .filter(|(_, row)| row.0 == Relation::Friend)
            .map(|(&steamid, _)| friends::Friend {
                steamid,
                relationship: 3,
            })
            .collect();
        (members, changed)
    }
}

#[derive(Clone, Debug)]
pub struct Social {
    roster: Arc<RwLock<Roster>>,
    sender: mpsc::Sender<Work>,
    reactions: Arc<reactions::Feed>,
    voice: Arc<voice::Hub>,
    pub(crate) wardrobe: Arc<wardrobe::Gate>,
}

impl Social {
    pub fn same_session(&self, other: &Self) -> bool {
        self.sender.same_channel(&other.sender)
    }

    pub(crate) fn wardrobe_owner(&self, owner: u64) -> bool {
        !self.sender.is_closed()
            && is_person(owner)
            && self.roster.read().is_ok_and(|r| r.owner == Some(owner))
    }

    pub(crate) fn queue_wardrobe(&self, request: wardrobe::Request) -> Result<(), wardrobe::Error> {
        self.sender
            .try_send(Work::Wardrobe(request))
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => wardrobe::Error::Busy,
                mpsc::error::TrySendError::Closed(_) => wardrobe::Error::Unavailable,
            })
    }

    pub(crate) fn queue_community(&self, request: community_edit::Request) -> bool {
        self.sender.try_send(Work::Community(request)).is_ok()
    }

    pub fn relation(&self, id: u64) -> Option<Relation> {
        self.roster.read().ok()?.relation(id)
    }

    pub fn lobby(&self) -> Option<Lobby> {
        self.roster.read().ok()?.lobby()
    }

    /// Only Steam's live persona data can supply a join target. Recheck at launch.
    pub fn friend_lobby(&self, owner: u64, peer: u64, app: u32) -> Option<Lobby> {
        let roster = self.roster.read().ok()?;
        if self.sender.is_closed()
            || !is_person(owner)
            || roster.owner != Some(owner)
            || roster.relation(peer) != Some(Relation::Friend)
        {
            return None;
        }
        let &(lobby, seen) = roster.friend_lobbies.get(&peer)?;
        (lobby.owner == peer && lobby.app == app && seen.elapsed() < FRIEND_LOBBY_TTL)
            .then_some(lobby)
    }

    pub fn lobby_since(&self, opened: Instant) -> Option<Lobby> {
        let roster = self.roster.read().ok()?;
        if roster.lobby?.1 < opened {
            return None;
        }
        roster.lobby()
    }

    /// An explicit overlay check for a game owned by the desktop Steam client.
    /// This does not publish or alter this connection's games.
    pub fn external_lobby_since(
        &self,
        owner: u64,
        opened: Instant,
        activity: (u32, u32),
    ) -> Option<Lobby> {
        if self.sender.is_closed() {
            return None;
        }
        self.roster
            .read()
            .ok()?
            .external_lobby(owner, opened, activity)
    }

    pub fn pending(&self, outgoing: bool) -> Vec<(u64, String)> {
        let wanted = if outgoing {
            Relation::Outgoing
        } else {
            Relation::Incoming
        };
        let Ok(roster) = self.roster.read() else {
            return vec![];
        };
        if !roster.ready || self.sender.is_closed() {
            return vec![];
        }
        roster
            .people
            .iter()
            .filter(|(_, row)| row.0 == wanted)
            .map(|(&id, row)| (id, row.1.clone()))
            .collect()
    }

    pub fn pending_count(&self, outgoing: bool) -> usize {
        self.roster.read().map_or(0, |r| {
            if r.ready && !self.sender.is_closed() {
                r.pending[outgoing as usize]
            } else {
                0
            }
        })
    }

    /// Enqueue once from the confirmation callback. A full or disconnected
    /// queue is distinguishable from a write whose result became unknown.
    pub fn submit(
        &self,
        owner: u64,
        id: u64,
        action: FriendAction,
    ) -> Option<oneshot::Receiver<Outcome>> {
        self.enqueue(owner, id, action, None)
    }

    /// Check the local window and Steam client again after acquiring the
    /// connection. A queued invite must not outlive the verified external game.
    pub fn submit_external_invite(
        &self,
        owner: u64,
        peer: u64,
        lobby: Lobby,
        opened: Instant,
        activity: impl FnOnce() -> (u32, u32) + Send + 'static,
    ) -> Option<oneshot::Receiver<Outcome>> {
        self.enqueue(
            owner,
            peer,
            FriendAction::Invite(lobby),
            Some((opened, Box::new(activity))),
        )
    }

    fn enqueue(
        &self,
        owner: u64,
        id: u64,
        action: FriendAction,
        external: Option<ExternalCheck>,
    ) -> Option<oneshot::Receiver<Outcome>> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .try_send(Work::Change(
                owner,
                id,
                action,
                external,
                Instant::now(),
                tx,
            ))
            .ok()?;
        Some(rx)
    }

    /// Only read the current user's stats. Never advertise a game as running
    /// to obtain them, even if the server responds with an access error.
    pub async fn stats(&self, app: u32) -> Option<CMsgClientGetUserStatsResponse> {
        if app == 0 {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        self.sender.try_send(Work::Stats(app, tx)).ok()?;
        rx.await.ok().flatten()
    }
}

#[derive(Debug)]
pub(super) struct Service {
    pub handle: Social,
    pub requests: mpsc::Receiver<Work>,
}

impl Default for Service {
    fn default() -> Self {
        let (sender, requests) = mpsc::channel(8);
        Self {
            handle: Social {
                roster: Default::default(),
                sender,
                reactions: Default::default(),
                voice: Default::default(),
                wardrobe: Default::default(),
            },
            requests,
        }
    }
}

impl Service {
    pub fn bind_presence(&self, presence: tokio::sync::watch::Receiver<Presence>) {
        if let Ok(mut roster) = self.handle.roster.write() {
            roster.presence = Some(presence);
        }
    }

    pub fn set_owner(&self, owner: Option<u64>) {
        self.handle.reactions.reset();
        self.handle.voice.reset();
        if let Ok(mut roster) = self.handle.roster.write() {
            *roster = Roster {
                owner,
                presence: roster.presence.take(),
                ..Default::default()
            };
        }
    }

    pub fn merge(&self, packet: &Packet) -> Option<(Vec<friends::Friend>, Vec<u64>)> {
        let data = packet.decode_body::<CMsgClientFriendsList>().ok()?;
        let mut roster = self.handle.roster.write().ok()?;
        // A delta before the first full roster (for example during reconnect)
        // cannot confirm that any of the other friends have been removed.
        if data.bincremental() && !roster.ready {
            return None;
        }
        let merged = roster.merge(data);
        self.handle.voice.retain_friend(&roster);
        Some(merged)
    }

    pub fn observe(&self, packet: &Packet, people: &[friends::Persona]) {
        if packet.emsg != EMsg::ClientPersonaState.raw() {
            return;
        }
        let Ok(data) = packet.decode_body::<CMsgClientPersonaState>() else {
            return;
        };
        let Ok(mut roster) = self.handle.roster.write() else {
            return;
        };
        let Some(owner) = roster.owner.filter(|&id| is_person(id)) else {
            return;
        };
        if packet
            .header
            .steamid
            .is_some_and(|id| id != 0 && id != owner)
        {
            return;
        }
        for p in people {
            if !p.name.is_empty()
                && let Some((Relation::Incoming | Relation::Outgoing, name)) =
                    roster.people.get_mut(&p.steamid)
            {
                *name = p.name.chars().take(80).collect();
            }
        }
        // Persona omits lobby IDs. Never assemble a target across rows or
        // packets, or interpret rich presence, game blobs or invitation text.
        for row in data.friends {
            let id = row.friendid();
            let offline = row.persona_state.is_some_and(|s| !(1..=6).contains(&s));
            if !offline
                && row.game_played_app_id.is_none()
                && row.game_lobby_id.is_none()
                && row.gameid.is_none()
                && row.game_name.is_none()
            {
                continue;
            }
            let app = row.game_played_app_id();
            let lobby = Lobby::new(id, app, row.game_lobby_id())
                .filter(|_| !offline && row.gameid.is_none_or(|game| game == u64::from(app)));
            if id == owner {
                roster.observe_lobby(lobby, row.persona_state.is_some());
            } else if roster.relation(id) == Some(Relation::Friend) {
                if let Some(lobby) = lobby {
                    roster.friend_lobbies.insert(id, (lobby, Instant::now()));
                } else {
                    roster.friend_lobbies.remove(&id);
                }
            }
        }
    }
}

type ExternalCheck = (Instant, Box<dyn FnOnce() -> (u32, u32) + Send>);

pub(super) enum Work {
    Change(
        u64,
        u64,
        FriendAction,
        Option<ExternalCheck>,
        Instant,
        oneshot::Sender<Outcome>,
    ),
    Stats(u32, oneshot::Sender<Option<CMsgClientGetUserStatsResponse>>),
    Chat(messages::Request),
    Reactions(reactions::Request),
    Wardrobe(wardrobe::Request),
    Community(community_edit::Request),
    Nickname(nicknames::Request),
}

impl Work {
    pub fn start(
        self,
        connection: Arc<Mutex<Connection>>,
        handle: Social,
        events: mpsc::UnboundedSender<friends::FriendsEvent>,
    ) {
        tokio::spawn(async move {
            match self {
                Self::Chat(request) => request.run(&connection, &handle, &events).await,
                Self::Reactions(request) => request.run(&connection, &handle).await,
                Self::Wardrobe(request) => request.run(&connection, &handle).await,
                Self::Community(request) => request.run(&connection, &handle).await,
                Self::Nickname(request) => request.run(&connection, &handle).await,
                Self::Stats(app, response) => {
                    let result = timeout(WAIT, stats(&connection, app)).await.ok().flatten();
                    let _ = response.send(result);
                }
                Self::Change(owner, id, action, external, queued, response) => {
                    let result = timeout(WAIT, async {
                        let conn = connection.lock().await;
                        let state = conn.state_snapshot().await;
                        let external = external.map(|(opened, activity)| (opened, activity()));
                        if queued.elapsed() >= WAIT
                            || response.is_closed()
                            || handle.sender.is_closed()
                            || state.client_session_id.is_none()
                            || state.steamid != Some(owner)
                            || !handle
                                .roster
                                .read()
                                .is_ok_and(|r| r.permits_queued(owner, id, action, external))
                        {
                            return Err(SocialError::Changed);
                        }
                        if let FriendAction::Invite(lobby) = action {
                            let (header, invite) = invitation(&state, id, lobby)?;
                            return conn
                                .send_message(EMsg::ClientMMSInviteToLobby, &header, &invite)
                                .await
                                .map_err(|_| SocialError::Unconfirmed);
                        }
                        change(&conn, &state, id, action).await
                    })
                    .await
                    .unwrap_or(Err(SocialError::Unconfirmed));
                    let _ = response.send(result);
                }
            }
        });
    }
}

async fn stats(connection: &Mutex<Connection>, app: u32) -> Option<CMsgClientGetUserStatsResponse> {
    let response = {
        let conn = connection.lock().await;
        let state = conn.state_snapshot().await;
        let owner = state.steamid.filter(|&s| is_person(s))?;
        let request = CMsgClientGetUserStats {
            game_id: Some(app.into()),
            steam_id_for_user: Some(owner),
            crc_stats: Some(0),
            ..Default::default()
        };
        let header = CMsgProtoBufHeader {
            steamid: Some(owner),
            client_sessionid: state.client_session_id,
            routing_appid: Some(app),
            ..Default::default()
        };
        conn.send_request(EMsg::ClientGetUserStats, header, &request)
            .await
            .ok()?
    };
    let packet = response.await.ok()?.ok()?;
    if packet.emsg != EMsg::ClientGetUserStatsResponse.raw() {
        return None;
    }
    let data = packet
        .decode_body::<CMsgClientGetUserStatsResponse>()
        .ok()?;
    (data.game_id == Some(app.into())).then_some(data)
}

// steammessages_player.steamclient.proto. The upstream crate ships a reduced
// Player service schema without these three message types.
#[derive(Clone, prost::Message)]
struct Target {
    #[prost(fixed64, required, tag = "1")]
    id: u64,
}
#[derive(Clone, prost::Message)]
struct Added {
    #[prost(bool, optional, tag = "1")]
    sent: Option<bool>,
    #[prost(uint32, optional, tag = "2")]
    relationship: Option<u32>,
    #[prost(int32, optional, tag = "3")]
    result: Option<i32>,
}
#[derive(Clone, prost::Message)]
struct Removed {
    #[prost(uint32, optional, tag = "1")]
    relationship: Option<u32>,
}

async fn call(
    conn: &Connection,
    state: &ConnectionState,
    name: &'static str,
    request: &impl prost::Message,
) -> Result<Packet, SocialError> {
    let header = CMsgProtoBufHeader {
        steamid: state.steamid,
        client_sessionid: state.client_session_id,
        target_job_name: Some(name.into()),
        ..Default::default()
    };
    let packet = conn
        .request(EMsg::ServiceMethodCallFromClient, header, request)
        .await
        .map_err(|_| SocialError::Unconfirmed)?;
    confirmed(packet)
}

fn confirmed(packet: Packet) -> Result<Packet, SocialError> {
    if packet.emsg != EMsg::ServiceMethodResponse.raw() {
        return Err(SocialError::Unconfirmed);
    }
    match packet.header.eresult {
        Some(1) => Ok(packet),
        Some(code) => Err(SocialError::Rejected(code)),
        None => Err(SocialError::Unconfirmed),
    }
}

async fn change(
    conn: &Connection,
    state: &ConnectionState,
    id: u64,
    action: FriendAction,
) -> Outcome {
    if matches!(action, FriendAction::Add | FriendAction::Accept) {
        let packet = call(conn, state, "Player.AddFriend#1", &Target { id }).await?;
        let data = packet
            .decode_body::<Added>()
            .map_err(|_| SocialError::Unconfirmed)?;
        if let Some(code) = data.result.filter(|&code| code != 1) {
            return Err(SocialError::Rejected(code));
        }
        if (action == FriendAction::Accept && data.relationship == Some(3))
            || (action == FriendAction::Add
                && (data.sent == Some(true) || data.relationship == Some(4)))
        {
            return Ok(());
        }
    } else if matches!(
        action,
        FriendAction::Decline | FriendAction::Cancel | FriendAction::Remove
    ) {
        let packet = call(conn, state, "Player.RemoveFriend#1", &Target { id }).await?;
        let data = packet
            .decode_body::<Removed>()
            .map_err(|_| SocialError::Unconfirmed)?;
        if data.relationship == Some(0) {
            return Ok(());
        }
    }
    Err(SocialError::Unconfirmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use steam_cm_protocol::protobuf::c_msg_client_friends_list::Friend;
    use steam_cm_protocol::protobuf::c_msg_client_persona_state::Friend as PersonaRow;

    const OWNER: u64 = 76561197960265770;
    const FRIEND: u64 = OWNER + 1;
    const PENDING: u64 = OWNER + 2;
    const LOBBY: u64 = 0x0186_0000_0000_0123;

    fn list(incremental: bool, rows: &[(u64, u32)]) -> CMsgClientFriendsList {
        CMsgClientFriendsList {
            bincremental: Some(incremental),
            friends: rows
                .iter()
                .map(|&(id, relation)| Friend {
                    ulfriendid: Some(id),
                    efriendrelationship: Some(relation),
                })
                .collect(),
            ..Default::default()
        }
    }

    fn playing(id: u64) -> PersonaRow {
        PersonaRow {
            friendid: Some(id),
            persona_state: Some(1),
            game_played_app_id: Some(123),
            game_lobby_id: Some(LOBBY),
            ..Default::default()
        }
    }

    fn personas(service: &Service, owner: u64, rows: Vec<PersonaRow>) {
        use prost::Message;
        let packet = Packet {
            emsg: EMsg::ClientPersonaState.raw(),
            header: CMsgProtoBufHeader {
                steamid: Some(owner),
                ..Default::default()
            },
            body: CMsgClientPersonaState {
                friends: rows,
                ..Default::default()
            }
            .encode_to_vec()
            .into(),
        };
        let Some(friends::FriendsEvent::PersonaStates(people)) = friends::decode(&packet) else {
            panic!("expected a persona update");
        };
        service.observe(&packet, &people);
    }

    #[test]
    fn friend_lobby_requires_the_authenticated_owner_friend_and_app() {
        let service = Service::default();
        service.set_owner(Some(OWNER));
        let api = &service.handle;
        personas(&service, OWNER, vec![playing(FRIEND)]);
        api.roster
            .write()
            .unwrap()
            .merge(list(false, &[(FRIEND, 3), (PENDING, 2)]));
        personas(&service, PENDING, vec![playing(FRIEND)]);
        personas(&service, OWNER, vec![playing(OWNER), playing(PENDING)]);
        assert_eq!(api.friend_lobby(OWNER, FRIEND, 123), None);
        assert_eq!(api.friend_lobby(OWNER, OWNER, 123), None);
        assert_eq!(api.friend_lobby(OWNER, PENDING, 123), None);
        personas(&service, OWNER, vec![playing(FRIEND)]);
        assert_eq!(api.friend_lobby(PENDING, FRIEND, 123), None);
        assert_eq!(api.friend_lobby(OWNER, FRIEND, 456), None);
        let lobby = api.friend_lobby(OWNER, FRIEND, 123).unwrap();
        assert_eq!(lobby, Lobby::new(FRIEND, 123, LOBBY).unwrap());
        assert_eq!(
            lobby.launch_args(),
            ["+connect_lobby".to_owned(), LOBBY.to_string()]
        );
        assert!(
            !api.roster
                .read()
                .unwrap()
                .permits(OWNER, FRIEND, FriendAction::Invite(lobby))
        );
    }

    #[test]
    fn friend_lobby_never_combines_partial_updates_or_parses_connection_data() {
        let service = Service::default();
        service.set_owner(Some(OWNER));
        let api = &service.handle;
        api.roster
            .write()
            .unwrap()
            .merge(list(false, &[(FRIEND, 3)]));
        let mut game = playing(FRIEND);
        game.game_lobby_id = None;
        game.game_data_blob = Some(format!("+connect_lobby {LOBBY}").into_bytes());
        let mut lobby = playing(FRIEND);
        lobby.game_played_app_id = None;
        let mut changed = playing(FRIEND);
        changed.gameid = Some(456);
        let mut invalid = playing(FRIEND);
        invalid.game_lobby_id = Some(OWNER);
        let mut offline = playing(FRIEND);
        offline.persona_state = Some(0);
        let mut invisible = playing(FRIEND);
        invisible.persona_state = Some(7);
        for row in [game, lobby, changed, invalid, offline, invisible] {
            personas(&service, OWNER, vec![playing(FRIEND), row]);
            assert_eq!(api.friend_lobby(OWNER, FRIEND, 123), None);
        }
    }

    #[test]
    fn friend_lobby_cannot_survive_removal_expiration_or_relogin() {
        let service = Service::default();
        let api = service.handle.clone();
        let merge = |full: bool, relation| {
            api.roster
                .write()
                .unwrap()
                .merge(list(!full, &[(FRIEND, relation)]));
        };
        let current = || api.friend_lobby(OWNER, FRIEND, 123);
        service.set_owner(Some(OWNER));
        merge(true, 3);
        for relation in [0, 1, 2, 4] {
            personas(&service, OWNER, vec![playing(FRIEND)]);
            assert!(current().is_some());
            merge(false, relation);
            merge(false, 3);
            assert_eq!(current(), None);
        }
        personas(&service, OWNER, vec![playing(FRIEND)]);
        api.roster
            .write()
            .unwrap()
            .friend_lobbies
            .get_mut(&FRIEND)
            .unwrap()
            .1 = Instant::now() - FRIEND_LOBBY_TTL;
        assert_eq!(current(), None);
        personas(&service, OWNER, vec![playing(FRIEND)]);
        service.set_owner(Some(OWNER));
        merge(true, 3);
        assert_eq!(current(), None);
        personas(&service, OWNER, vec![playing(FRIEND)]);
        assert!(current().is_some());
        drop(service);
        assert_eq!(current(), None);
    }

    #[test]
    fn roster_merges_deltas_without_promoting_nonfriends() {
        let mut r = Roster {
            owner: Some(OWNER),
            ..Default::default()
        };
        assert!(!r.permits(OWNER, FRIEND, FriendAction::Add));
        let (members, changed) = r.merge(list(
            false,
            &[
                (FRIEND, 3),
                (PENDING, 2),
                (OWNER, 3),
                (LOBBY, 3),
                (PENDING + 1, 1),
            ],
        ));
        assert_eq!(members.len(), 1);
        assert_eq!(changed, [FRIEND, PENDING]);
        assert_eq!(r.pending, [1, 0]);
        assert!(r.permits(OWNER, PENDING, FriendAction::Accept));
        assert!(!r.permits(OWNER, PENDING, FriendAction::Remove));
        assert!(!r.permits(OWNER, PENDING + 1, FriendAction::Add));
        assert!(!r.permits(FRIEND, PENDING, FriendAction::Accept));
        let (members, changed) = r.merge(list(true, &[(PENDING, 3)]));
        assert_eq!(members.len(), 2);
        assert_eq!(changed, [PENDING]);
        assert!(!r.permits(OWNER, PENDING, FriendAction::Decline));
        r.merge(list(true, &[(FRIEND, 0), (PENDING + 2, 4)]));
        assert_eq!(r.relation(FRIEND), Some(Relation::None));
        assert!(r.permits(OWNER, PENDING + 2, FriendAction::Cancel));
        assert_eq!(r.pending, [0, 1]);
        r.merge(list(false, &[]));
        assert!(r.people.is_empty());
        assert_eq!(r.pending, [0, 0]);
    }

    #[test]
    fn only_a_current_owner_lobby_can_be_invited_to() {
        assert!(Lobby::new(OWNER, 123, 0x0184_0000_0000_0123).is_some());
        assert!(Lobby::new(OWNER, 123, 0x0188_0000_0000_0123).is_none());
        assert!(Lobby::new(OWNER, 0, LOBBY).is_none());
        assert!(Lobby::new(OWNER, 123, FRIEND).is_none());
        assert!(Lobby::new(LOBBY, 123, LOBBY).is_none());
        let lobby = Lobby::new(OWNER, 123, LOBBY).unwrap();
        let (tx, rx) = tokio::sync::watch::channel(Presence::new(OWNER, Status::Online));
        let mut r = Roster {
            owner: Some(OWNER),
            presence: Some(rx),
            ..Default::default()
        };
        r.merge(list(false, &[(FRIEND, 3), (PENDING, 4)]));
        let action = FriendAction::Invite(lobby);
        assert!(!r.permits(OWNER, FRIEND, action));
        r.lobby = Some((lobby, Instant::now()));
        assert!(!r.permits(OWNER, FRIEND, action));
        tx.send_modify(|p| {
            p.playing(OWNER, 456, true);
        });
        assert!(!r.permits(OWNER, FRIEND, action));
        tx.send_modify(|p| {
            p.playing(OWNER, 123, true);
        });
        assert!(!r.permits(OWNER, FRIEND, action));
        r.observe_lobby(Some(lobby), true);
        assert!(r.permits(OWNER, FRIEND, action));
        assert!(!r.permits(OWNER, PENDING, action));
        assert!(!r.permits(
            OWNER,
            FRIEND,
            FriendAction::Invite(Lobby {
                id: LOBBY + 1,
                ..lobby
            })
        ));
        assert!(!r.permits(
            OWNER,
            FRIEND,
            FriendAction::Invite(Lobby { app: 456, ..lobby })
        ));
        r.lobby = Some((lobby, Instant::now() - Duration::from_secs(91)));
        assert!(!r.permits(OWNER, FRIEND, action));
        r.lobby = Some((lobby, Instant::now()));
        tx.send_modify(|p| {
            p.set_status(OWNER, Status::Invisible);
        });
        assert!(!r.permits(OWNER, FRIEND, action));
    }

    #[test]
    fn external_invite_requires_a_fresh_visible_owner_and_the_same_live_client() {
        let service = Service::default();
        let (tx, rx) = tokio::sync::watch::channel(Presence::new(OWNER, Status::Online));
        service.bind_presence(rx);
        service.set_owner(Some(OWNER));
        let api = &service.handle;
        api.roster
            .write()
            .unwrap()
            .merge(list(false, &[(FRIEND, 3), (PENDING, 4)]));
        let activity = (123, OWNER as u32);
        let opened = Instant::now();
        let observed = || api.external_lobby_since(OWNER, opened, activity);
        let lobby = Lobby::new(OWNER, 123, LOBBY).unwrap();
        let action = FriendAction::Invite(lobby);
        let allows = |peer, game| {
            api.roster
                .read()
                .unwrap()
                .permits_queued(OWNER, peer, action, Some((opened, game)))
        };
        let mut partial = playing(OWNER);
        partial.persona_state = None;
        personas(&service, OWNER, vec![partial]);
        assert_eq!(observed(), None);
        personas(&service, OWNER, vec![playing(OWNER)]);
        assert_eq!(observed(), Some(lobby));
        assert!(allows(FRIEND, activity));
        assert!(!allows(PENDING, activity));
        assert!(!allows(FRIEND, (456, OWNER as u32)));
        assert!(!allows(FRIEND, (123, FRIEND as u32)));
        assert!(!allows(FRIEND, (0, 0)));
        assert_eq!(api.external_lobby_since(FRIEND, opened, activity), None);
        assert_eq!(
            api.external_lobby_since(OWNER, opened + Duration::from_secs(1), activity),
            None
        );
        assert_eq!(
            api.external_lobby_since(OWNER, opened - Duration::from_secs(46), activity),
            None
        );
        // A separate client never enables ordinary DASH invitation submission.
        assert_eq!(api.lobby(), None);
        assert!(tx.borrow().games.is_empty());
        assert!(!api.roster.read().unwrap().permits(OWNER, FRIEND, action));
        let mut other = playing(OWNER);
        other.game_lobby_id = Some(LOBBY + 1);
        personas(&service, OWNER, vec![other]);
        assert!(!allows(FRIEND, activity));
        tx.send_modify(|p| {
            p.playing(OWNER, 456, true);
        });
        personas(&service, OWNER, vec![playing(OWNER)]);
        assert_eq!(observed(), None);
        tx.send_modify(|p| {
            p.set_status(OWNER, Status::Invisible);
        });
        personas(&service, OWNER, vec![playing(OWNER)]);
        assert_eq!(observed(), None);
        tx.send_modify(|p| {
            p.set_status(OWNER, Status::Online);
        });
        assert_eq!(observed(), None);
        personas(&service, OWNER, vec![playing(OWNER)]);
        assert_eq!(observed(), Some(lobby));
        api.roster
            .write()
            .unwrap()
            .merge(list(true, &[(FRIEND, 0)]));
        assert!(!allows(FRIEND, activity));
        service.set_owner(Some(FRIEND));
        assert_eq!(observed(), None);
    }

    #[test]
    fn invite_wire_format_has_only_the_matchmaking_fields_and_game_route() {
        use steam_cm_protocol::message::{decode_frame, encode_message};
        let mut state = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(9),
            ..Default::default()
        };
        let lobby = Lobby::new(OWNER, 123, LOBBY).unwrap();
        let (header, body) = invitation(&state, FRIEND, lobby).unwrap();
        let frame = encode_message(EMsg::ClientMMSInviteToLobby, &header, &body).unwrap();
        let packets = decode_frame(&frame).unwrap();
        assert_eq!(packets.len(), 1);
        let packet = &packets[0];
        assert_eq!(packet.emsg, 6621);
        assert_eq!(packet.header.steamid, Some(OWNER));
        assert_eq!(packet.header.client_sessionid, Some(9));
        assert_eq!(packet.header.routing_appid, Some(123));
        assert_eq!(packet.header.target_job_name, None);
        assert_eq!(packet.header.jobid_source, None);
        let mut bytes = vec![0x08, 123, 0x11];
        bytes.extend(LOBBY.to_le_bytes());
        bytes.push(0x19);
        bytes.extend(FRIEND.to_le_bytes());
        assert_eq!(packet.body.as_ref(), bytes.as_slice());
        assert!(invitation(&state, OWNER, lobby).is_err());
        assert!(invitation(&state, LOBBY, lobby).is_err());
        state.steamid = Some(PENDING);
        assert!(invitation(&state, FRIEND, lobby).is_err());
        state.steamid = Some(OWNER);
        state.client_session_id = None;
        assert!(invitation(&state, FRIEND, lobby).is_err());
    }

    #[test]
    fn lobby_requires_fresh_observation_and_a_live_game_session() {
        let service = Service::default();
        let mut presence = Presence::new(OWNER, Status::Online);
        presence.playing(OWNER, 123, true);
        let (tx, rx) = tokio::sync::watch::channel(presence);
        service.bind_presence(rx);
        service.set_owner(Some(OWNER));
        let lobby = Lobby::new(OWNER, 123, LOBBY).unwrap();
        let opened = Instant::now();
        let api = &service.handle;
        api.roster.write().unwrap().lobby = Some((lobby, opened - Duration::from_secs(1)));
        assert_eq!(api.lobby_since(opened), None);
        api.roster.write().unwrap().lobby = Some((lobby, opened));
        assert_eq!(api.lobby_since(opened), Some(lobby));
        tx.send_modify(|p| {
            p.playing(OWNER, 123, false);
        });
        assert_eq!(api.lobby(), None);
        tx.send_modify(|p| {
            p.playing(OWNER, 123, true);
        });
        assert_eq!(api.lobby(), None);
        api.roster.write().unwrap().observe_lobby(Some(lobby), true);
        assert_eq!(api.lobby(), Some(lobby));
        drop(tx);
        assert_eq!(api.lobby(), None);
    }

    #[test]
    fn pending_requests_require_a_complete_live_roster_and_correct_direction() {
        let service = Service::default();
        service.set_owner(Some(OWNER));
        let api = service.handle.clone();
        api.roster
            .write()
            .unwrap()
            .merge(list(true, &[(PENDING, 2)]));
        assert!(api.pending(false).is_empty());
        assert_eq!(api.pending_count(false), 0);
        api.roster
            .write()
            .unwrap()
            .merge(list(false, &[(PENDING, 2), (FRIEND, 4)]));
        assert_eq!(api.pending(false), [(PENDING, String::new())]);
        assert_eq!(api.pending(true), [(FRIEND, String::new())]);
        assert!(
            !api.roster
                .read()
                .unwrap()
                .permits(OWNER, FRIEND, FriendAction::Accept)
        );
        assert!(
            !api.roster
                .read()
                .unwrap()
                .permits(OWNER, PENDING, FriendAction::Cancel)
        );
        drop(service);
        assert!(api.pending(true).is_empty());
        assert_eq!(api.pending_count(false), 0);
    }

    #[test]
    fn full_or_closed_queue_never_reports_an_invitation_as_sent() {
        let service = Service::default();
        let api = service.handle.clone();
        let action = FriendAction::Invite(Lobby::new(OWNER, 123, LOBBY).unwrap());
        for _ in 0..api.sender.capacity() {
            assert!(api.submit(OWNER, FRIEND, action).is_some());
        }
        assert!(api.submit(OWNER, FRIEND, action).is_none());
        drop(service);
        assert!(api.submit(OWNER, FRIEND, action).is_none());
    }

    #[test]
    fn reconnect_delta_cannot_publish_an_empty_roster() {
        use prost::Message;
        let service = Service::default();
        let packet = |list: CMsgClientFriendsList| Packet {
            emsg: EMsg::ClientFriendsList.raw(),
            header: CMsgProtoBufHeader::default(),
            body: list.encode_to_vec().into(),
        };
        assert!(service.merge(&packet(list(true, &[(FRIEND, 0)]))).is_none());
        assert_eq!(
            service
                .merge(&packet(list(false, &[(FRIEND, 3)])))
                .unwrap()
                .0
                .len(),
            1
        );
        assert!(
            service
                .merge(&packet(list(true, &[(FRIEND, 0)])))
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn sent_invites_strip_both_original_and_modified_connection_parameters() {
        use prost::Message;
        let invite = "[gameinvite\r\n appid = 730\r\n connect=\"hidden\"][/gameinvite]";
        for modified in [None, Some(invite.to_owned())] {
            let response = CFriendMessagesSendMessageResponse {
                server_timestamp: Some(33),
                modified_message: modified.clone(),
                ..Default::default()
            };
            let packet = Packet {
                emsg: EMsg::ServiceMethodResponse.raw(),
                header: CMsgProtoBufHeader::default(),
                body: response.encode_to_vec().into(),
            };
            let original = if modified.is_some() {
                "original"
            } else {
                invite
            };
            let sent = sent_message(packet, text_request(FRIEND, original.into())).unwrap();
            assert_eq!(sent.message, r#"[gameinvite appid="730"][/gameinvite]"#);
        }
    }

    #[test]
    fn missing_or_failed_unified_service_headers_are_not_success() {
        let mut packet = Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader::default(),
            body: Default::default(),
        };
        assert_eq!(confirmed(packet.clone()), Err(SocialError::Unconfirmed));
        packet.header.eresult = Some(15);
        assert_eq!(confirmed(packet.clone()), Err(SocialError::Rejected(15)));
        packet.header.eresult = Some(1);
        assert!(confirmed(packet.clone()).is_ok());
        packet.emsg = EMsg::ServiceMethod.raw();
        assert_eq!(confirmed(packet), Err(SocialError::Unconfirmed));
    }
}

fn text_request(id: u64, message: String) -> CFriendMessagesSendMessageRequest {
    CFriendMessagesSendMessageRequest {
        steamid: Some(id),
        chat_entry_type: Some(steam_cm_protocol::chat::CHAT_ENTRY_TEXT),
        message: Some(message),
        contains_bbcode: Some(false),
        ..Default::default()
    }
}

fn sent_message(
    packet: Packet,
    request: CFriendMessagesSendMessageRequest,
) -> Result<ChatMessage, SocialError> {
    let data = packet
        .decode_body::<CFriendMessagesSendMessageResponse>()
        .map_err(|_| SocialError::Unconfirmed)?;
    let timestamp = data
        .server_timestamp
        .filter(|&t| t != 0)
        .ok_or(SocialError::Unconfirmed)?;
    Ok(ChatMessage {
        steamid: request.steamid.ok_or(SocialError::Changed)?,
        message: steam_cm_protocol::chat::GameInvite::display_message(
            data.modified_message
                .filter(|s| !s.is_empty())
                .or(request.message)
                .unwrap_or_default(),
            false,
        ),
        timestamp,
        ordinal: data.ordinal.unwrap_or_default(),
        from_local: true,
    })
}
