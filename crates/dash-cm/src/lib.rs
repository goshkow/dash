//! Adapted from LargeModGames steam-cm-protocol 0.4.1, src/client.rs (MIT, see LICENSE).
//! Keep wallet events on the authenticated CM connection.
use std::collections::HashMap;
use std::sync::Arc;

use tokio::{
    sync::{Mutex, mpsc},
    time::{Duration, sleep, timeout},
};

use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::UnboundedSender;

use steam_cm_protocol::{
    auth::qr,
    chat,
    connection::Connection,
    emsg::EMsg,
    error::{Error, Result},
    friends::{self, PersonaState},
    library, pics,
    protobuf::{
        CAuthenticationDeviceDetails, CMsgClientHello, CMsgClientLicenseList, CMsgClientLogon,
        CMsgClientLogonResponse, CMsgProtoBufHeader, EAuthTokenPlatformType,
    },
    serverlist::ServerListCache,
    token::steamid_from_refresh_token,
};

/// Playtime is optional. Give it a short window concurrent with the PICS pass.
const PLAYTIME_TIMEOUT: Duration = Duration::from_secs(2);
/// Overall bound on waiting for Steam's post-login `ClientLicenseList` push (mirrors the old
/// `GetOwnedGames` 30s bound) so a stalled/missed push fails the load instead of hanging forever.
const LICENSE_LIST_TIMEOUT: Duration = Duration::from_secs(30);
use steam_cm_protocol::{
    AuthMethod,
    connection::ConnectionState,
    protobuf::{
        CMsgClientChangeStatus, CMsgClientGamesPlayed, c_msg_client_games_played::GamePlayed,
    },
};

pub enum RunCommand {
    GetLibrary,
    RequestFriendData(Vec<u64>),
}

/// A pending refresh and a license change have different semantics. A running
/// pass covers another refresh, but can never publish superseded grants.
struct LibraryRequests {
    pending: bool,
    revision: u64,
}

impl LibraryRequests {
    fn initial() -> Self {
        // Begin waiting for the first license push before polling the command
        // queue. A delayed startup command could otherwise repeat a fast pass.
        Self {
            pending: true,
            revision: 0,
        }
    }

    fn refresh(&mut self, idle: bool) {
        self.pending |= idle;
    }

    fn supersede(&mut self, available: bool) {
        self.revision = self.revision.wrapping_add(1);
        self.pending = available;
    }

    fn start(&mut self, idle: bool) -> Option<u64> {
        (idle && std::mem::take(&mut self.pending)).then_some(self.revision)
    }
}

/// Only states selectable in DASH. The numeric values are Steam's EPersonaState.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Online = 1,
    Busy = 2,
    Away = 3,
    Invisible = 7,
}

impl Status {
    pub const ALL: [Self; 4] = [Self::Online, Self::Away, Self::Busy, Self::Invisible];

    fn persona(self) -> PersonaState {
        PersonaState::from_raw(self as u32)
    }
}

/// One watch snapshot owns both status and games. A late game update cannot
/// override a concurrent switch to Invisible or cross to a different account.
#[derive(Clone, Debug)]
pub struct Presence {
    owner: u64,
    status: Status,
    games: Vec<u32>,
}

impl Presence {
    pub fn new(owner: u64, status: Status) -> Self {
        Self {
            owner,
            status,
            games: Vec::new(),
        }
    }

    pub fn set_status(&mut self, owner: u64, status: Status) -> bool {
        if self.owner != owner || self.status == status {
            return false;
        }
        self.status = status;
        if status == Status::Invisible {
            self.games.clear();
        }
        true
    }

    pub fn playing(&mut self, owner: u64, app: u32, started: bool) -> bool {
        if self.owner != owner
            || app == 0
            || self.status == Status::Invisible
            || self.games.contains(&app) == started
        {
            return false;
        }
        if started {
            self.games.push(app);
        } else {
            self.games.retain(|v| *v != app);
        }
        true
    }

    fn change(
        &self,
        state: &ConnectionState,
    ) -> Result<(CMsgProtoBufHeader, CMsgClientChangeStatus)> {
        if !is_person(self.owner) || state.steamid != Some(self.owner) {
            return Err(Error::Authentication(
                "Steam presence owner mismatch".into(),
            ));
        }
        Ok(friends::build_change_status(state, self.status.persona()))
    }

    fn activity(&self, previous: Option<&Self>) -> Option<CMsgClientGamesPlayed> {
        if previous.map_or(&[][..], |p| p.games.as_slice()) == self.games {
            return None;
        }
        let games_played = self
            .games
            .iter()
            .map(|&id| GamePlayed {
                game_id: Some(u64::from(id)),
                ..Default::default()
            })
            .collect();
        Some(CMsgClientGamesPlayed {
            games_played,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_ffff_fffe;

    #[test]
    fn first_status_packet_uses_the_account_preference() {
        let session = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(46),
            ..Default::default()
        };
        for (status, raw) in Status::ALL.into_iter().zip([1, 3, 2, 7]) {
            let current = Presence::new(OWNER, status);
            let (header, message) = current.change(&session).unwrap();
            assert_eq!(header.steamid, Some(OWNER));
            assert_eq!(header.client_sessionid, Some(46));
            assert_eq!(message.persona_state, Some(raw));
            assert!(current.activity(None).is_none());
            assert!(Presence::new(OWNER - 1, status).change(&session).is_err());
        }
    }

    #[test]
    fn invisible_clears_all_activity_and_cannot_replay_stale_apps() {
        let mut current = Presence::new(OWNER, Status::Away);
        assert!(current.playing(OWNER, 730, true));
        assert!(current.playing(OWNER, 1422450, true));
        assert!(!current.playing(OWNER, 730, true));
        assert!(!current.playing(OWNER - 1, 730, false));
        assert!(!current.set_status(OWNER - 1, Status::Online));
        let visible = current.clone();
        assert_eq!(visible.activity(None).unwrap().games_played.len(), 2);
        assert!(current.set_status(OWNER, Status::Invisible));
        assert!(
            current
                .activity(Some(&visible))
                .unwrap()
                .games_played
                .is_empty()
        );
        let hidden = current.clone();
        assert!(!current.playing(OWNER, 730, true));
        assert!(current.activity(Some(&hidden)).is_none());
        assert!(current.set_status(OWNER, Status::Busy));
        assert!(current.activity(Some(&hidden)).is_none());
        assert!(current.playing(OWNER, 730, true));
        let games = current.activity(Some(&hidden)).unwrap().games_played;
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].game_id, Some(730));
    }
}

// The store country comes from the authenticated account, independently of
// the IP address used to connect. Keep it together with its login event.
pub struct LoggedOn {
    pub steamid: u64,
    pub account_name: String,
    pub refresh_token: String,
    pub user_country: Option<String>,
}
pub enum AuthEvent {
    QrChallenge(String),
    GuardRequired(steam_cm_protocol::GuardKind),
    Success(LoggedOn),
    Failure(Error),
}

async fn drive_auth(
    events: &UnboundedSender<AuthEvent>,
    login: impl Future<Output = Result<LoggedOn>>,
) {
    let result = tokio::select! {
        biased;
        _ = events.closed() => return,
        result = login => result,
    };
    let _ = events.send(match result {
        Ok(session) => AuthEvent::Success(session),
        Err(reason) => AuthEvent::Failure(reason),
    });
}

pub enum AccountUpdate {
    Wallet(Wallet),
    LibraryUnavailable,
    LicensesChanged,
    Library {
        owner: u64,
        games: Vec<friends::ProtocolGame>,
        dlc: HashMap<u32, Vec<u32>>,
        personal: pics::PersonalPackages,
        pending_playtime: bool,
        /// A successful empty reply clears playtime. A failed query must not.
        playtime_available: bool,
    },
}
pub type Wallet = steam_cm_protocol::protobuf::CMsgClientWalletInfoUpdate;
pub mod cart;
pub mod cloud;
pub mod community_edit;
mod credentials;
pub mod discovery;
pub mod econ;
pub mod free_license;
mod handshake;
pub mod interest;
mod inventory;
pub mod persona;
pub mod profile_comments;
pub mod profile_games;
pub mod profile_modifier;
pub mod profile_people;
pub mod profile_style;
mod social;
pub mod wardrobe;
pub mod wishlist;
pub mod workshop;
pub use social::{FriendAction, Lobby, Relation, Social, SocialError, is_person, reactions, voice};

const PROTOCOL_VERSION: u32 = 65580;
const CLIENT_LANGUAGE: &str = "english";
const CLIENT_OS_TYPE: u32 = 20;
const DEFAULT_DEVICE_NAME: &str = "DASH";
const DEFAULT_WEBSITE_ID: &str = "Unknown";
const DEFAULT_GAMING_DEVICE_TYPE: u32 = 1;

#[derive(Debug, Default)]
pub struct SteamClient {
    servers: ServerListCache,
    connection: Option<Arc<Mutex<Connection>>>,
    account_name_hint: Option<String>,
    guard: Arc<credentials::Guard>,
    social: social::Service,
    persona: persona::Service,
}

impl SteamClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn persona(&self) -> persona::Editor {
        self.persona.editor.clone()
    }

    pub fn social(&self) -> Social {
        self.social.handle.clone()
    }

    pub fn set_account_name_hint(&mut self, account_name: impl Into<String>) {
        self.account_name_hint = Some(account_name.into());
    }

    /// Only a live email or authenticator prompt can consume a code.
    pub fn submit_guard_code(&self, code: String) -> Result<()> {
        self.guard.submit(code)
    }

    pub async fn begin_auth(
        &mut self,
        method: AuthMethod,
    ) -> Result<mpsc::UnboundedReceiver<AuthEvent>> {
        // Protect the password before the first await, including cancellation
        // during endpoint selection. The handshake never receives credentials.
        enum Login {
            Qr,
            Credentials(credentials::Input),
            RefreshToken(String),
        }
        let method = match method {
            AuthMethod::Credentials { account, password } => {
                Login::Credentials(credentials::Input::new(account, password)?)
            }
            AuthMethod::Qr => Login::Qr,
            AuthMethod::RefreshToken(token) => Login::RefreshToken(token),
        };
        let want_qr = matches!(method, Login::Qr);
        self.guard = Arc::default();
        let guard = self.guard.clone();
        let (conn, challenge) = handshake::open(&self.servers, want_qr).await?;
        let connection = Arc::new(Mutex::new(conn));
        self.connection = Some(connection.clone());
        let account_name_hint = self.account_name_hint.clone();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let login = async {
                match (method, challenge) {
                    (Login::Qr, Some(challenge)) => {
                        run_qr_auth(connection, event_tx.clone(), challenge).await
                    }
                    (Login::Credentials(input), None) => {
                        credentials::login(connection, &event_tx, guard, input).await
                    }
                    (Login::RefreshToken(token), None) => {
                        run_refresh_token_auth(connection, token, account_name_hint).await
                    }
                    _ => Err(Error::Protocol("invalid CM handshake".into())),
                }
            };
            drive_auth(&event_tx, login).await;
        });
        Ok(event_rx)
    }

    async fn publish_presence(
        &mut self,
        connection: &Mutex<Connection>,
        presence: &mut tokio::sync::watch::Receiver<Presence>,
        previous: Option<&Presence>,
    ) -> Result<Presence> {
        let conn = connection.lock().await;
        let state = conn.state_snapshot().await;
        let mut next = presence.borrow_and_update().clone();
        let (header, body) = next.change(&state)?;
        if previous.is_none() {
            self.social.set_owner(state.steamid);
        }
        if previous.is_none_or(|old| old.status != next.status) {
            conn.send_message(EMsg::ClientChangeStatus, &header, &body)
                .await?;
            self.persona.state = next.status.persona();
        }
        // The user may have hidden the profile while the status packet was
        // in flight. Never advertise an app from a superseded snapshot.
        if !next.games.is_empty() && presence.has_changed().unwrap_or(true) {
            next.games.clear();
        }
        if let Some(games) = next.activity(previous) {
            conn.send_message(EMsg::ClientGamesPlayed, &header, &games)
                .await?;
        }
        Ok(next)
    }

    pub async fn run(
        &mut self,
        mut commands: UnboundedReceiver<RunCommand>,
        events: UnboundedSender<steam_cm_protocol::friends::FriendsEvent>,
        account: UnboundedSender<AccountUpdate>,
        mut presence: tokio::sync::watch::Receiver<Presence>,
    ) -> Result<()> {
        let connection = self
            .connection
            .as_ref()
            .cloned()
            .ok_or_else(|| Error::Transport("no active connection".to_owned()))?;

        // Pull the incoming receiver out so we can select over it without
        // holding &mut connection (which would conflict with send_message &self borrows).
        let mut incoming = connection.lock().await.take_incoming();

        if presence.has_changed().is_err() {
            return Ok(());
        }
        self.social.bind_presence(presence.clone());
        let mut current = self
            .publish_presence(&connection, &mut presence, None)
            .await?;
        let _voice = self.social.voice_session(&connection).await;

        // At most one PICS pass per session. A new license list supersedes a
        // pass still reading old packages. Dropping this session cancels its job.
        let mut jobs = tokio::task::JoinSet::new();
        let mut requests = LibraryRequests::initial();
        let owner = current.owner;
        let (licenses, snapshots) = tokio::sync::watch::channel(None::<Arc<inventory::Licenses>>);
        // Only the first pass may publish before playtime. Route it through
        // this loop so a replacement or expired license list wins as usual.
        let (early, mut initial) = tokio::sync::oneshot::channel();
        let mut early = Some(early);
        let mut waiting = true;
        loop {
            // A scheduled grant can lapse during a PICS request or while the
            // connection is idle. Remove each elapsed deadline once, before
            // publishing another catalog. There is no timer for permanent grants.
            let recheck = licenses.borrow().as_ref().and_then(|l| l.recheck_after());
            if recheck == Some(Duration::ZERO) {
                if licenses.send_if_modified(|snapshot| {
                    snapshot
                        .as_mut()
                        .is_some_and(|l| Arc::make_mut(l).refresh())
                }) {
                    requests.supersede(true);
                    let _ = account.send(AccountUpdate::LicensesChanged);
                }
                continue;
            }
            if let Some(revision) = requests.start(jobs.is_empty()) {
                let conn = connection.clone();
                let grants = snapshots.clone();
                let ready = early.take();
                jobs.spawn(
                    async move { (revision, load_library(conn, owner, grants, ready).await) },
                );
            }
            tokio::select! {
                _=sleep(recheck.unwrap_or_default()), if recheck.is_some()=>continue,
                result=&mut initial, if waiting => {
                    waiting=false;
                    if let Ok(library)=result
                        && requests.revision == 0
                        && licenses.borrow().as_ref().is_some_and(|l| l.recheck_after() != Some(Duration::ZERO))
                    {
                        let _ = account.send(library);
                    }
                }
                Some(outcome)=jobs.join_next(),if !jobs.is_empty()=>{
                    waiting=false;
                    match outcome{
                        Ok((ticket,_)) if ticket!=requests.revision=>requests.pending=licenses.borrow().is_some(),
                        Ok((_,Ok(_))) if licenses.borrow().as_ref().and_then(|l| l.recheck_after()) == Some(Duration::ZERO) => requests.pending=true,
                        Ok((_,Ok(library)))=> {let _=account.send(library);}
                        _=>{
                            tracing::warn!("Steam library request failed");
                            let _=account.send(AccountUpdate::LibraryUnavailable);
                        }
                    }
                }
                changed = presence.changed() => {
                    if changed.is_err() { return Ok(()); }
                    current = self.publish_presence(&connection, &mut presence, Some(&current)).await?;
                }
                Some(change) = self.persona.requests.recv() => {
                    // A name edit can win the select race against a simultaneous status change.
                    match presence.has_changed() {
                        Err(_) => return Ok(()),
                        Ok(true) => current = self.publish_presence(&connection, &mut presence, Some(&current)).await?,
                        Ok(false) => {}
                    }
                    self.persona.submit(change, &connection).await;
                }
                () = persona::timeout(self.persona.deadline) => { self.persona.expire(); }
                Some(work) = self.social.requests.recv() => {
                    work.start(connection.clone(), self.social.handle.clone(), events.clone());
                }
                packet = incoming.recv() => {
                    match packet {
                        Some(Ok(pkt)) => {
                            self.persona.observe(&pkt);
                            self.social.observe_reaction(&pkt);
                            self.social.observe_voice(&pkt);
                            self.social.observe_nicknames(&pkt);
                            // A server-directed sign-out (ClientLoggedOff) must not
                            // trigger an automatic sign-in from cached credentials.
                            if pkt.emsg == 757 {
                                return Err(Error::Authentication("ClientLoggedOff".into()));
                            }
                            if pkt.emsg==5528 && let Ok(update)=pkt.decode_body::<Wallet>() {
                                let _=account.send(AccountUpdate::Wallet(update));
                            }
                            if pkt.emsg == EMsg::ClientLicenseList.raw() {
                                let Some(next) = decode_licenses(&pkt, owner).map(Arc::new) else {
                                    // A failed push invalidates work in flight but
                                    // cannot establish a changed or empty library.
                                    if licenses.send_replace(None).is_some() {
                                        requests.supersede(false);
                                    }
                                    let _ = account.send(AccountUpdate::LibraryUnavailable);
                                    continue;
                                };
                                // Rotate lookup tokens in this connection's snapshot
                                // without restarting a valid in-flight catalog lookup.
                                let previous = licenses.send_replace(Some(next.clone()));
                                if previous.as_ref().is_none_or(|old| !old.same_grants(&next)) {
                                    if previous.is_some() {
                                        // A license can expire while its package ID stays
                                        // unchanged. Supersede any pass using older grants.
                                        requests.supersede(true);
                                    } else {
                                        requests.refresh(jobs.is_empty());
                                    }
                                    if requests.revision != 0 {
                                        let _=account.send(AccountUpdate::LicensesChanged);
                                    }
                                }
                            }

                            if pkt.emsg == EMsg::ClientFriendsList.raw() {
                                // The upstream decoder discards pending requests and the
                                // incremental flag. Publish the complete merged roster.
                                if let Some((list, ids)) = self.social.merge(&pkt) {
                                    self.social.ensure_nicknames(connection.clone());
                                    let _ = events.send(friends::FriendsEvent::FriendsList(list));
                                    for chunk in ids.chunks(100) {
                                        let conn = connection.lock().await;
                                        let state = conn.state_snapshot().await;
                                        let (header, body) = friends::build_request_friend_data(&state, chunk.to_vec());
                                        let _ = conn.send_message(EMsg::ClientRequestFriendData, &header, &body).await;
                                    }
                                }
                            } else if let Some(event) = friends::decode(&pkt) {
                                if let friends::FriendsEvent::PersonaStates(ref people) = event {
                                    self.social.observe(&pkt, people);
                                }
                                let _ = events.send(event);
                            } else if let Some(event) = chat::decode_incoming(&pkt) {
                                // Unsolicited friend message / typing push (EMsg 146 ServiceMethod).
                                let _ = events.send(event);
                            }
                        }
                        Some(Err(e)) => return Err(e),
                        None => return Ok(()),
                    }
                }
                cmd = commands.recv() => {
                    match cmd {
                        Some(RunCommand::RequestFriendData(ids)) => {
                            let conn = connection.lock().await;
                            let conn_state = conn.state_snapshot().await;
                            let (header, body) = friends::build_request_friend_data(&conn_state, ids);
                            conn.send_message(EMsg::ClientRequestFriendData, &header, &body).await?;
                        }
                        Some(RunCommand::GetLibrary) => requests.refresh(jobs.is_empty()),
                        None => return Ok(()),
                    }
                }
            }
        }
    }
}

fn decode_licenses(
    packet: &steam_cm_protocol::message::Packet,
    owner: u64,
) -> Option<inventory::Licenses> {
    if packet
        .header
        .steamid
        .is_some_and(|id| id != 0 && id != owner)
    {
        return None;
    }
    let msg = packet.decode_body::<CMsgClientLicenseList>().ok()?;
    inventory::Licenses::from_message(owner, msg)
}

async fn load_library(
    connection: Arc<Mutex<Connection>>,
    owner: u64,
    mut snapshots: tokio::sync::watch::Receiver<Option<Arc<inventory::Licenses>>>,
    ready: Option<tokio::sync::oneshot::Sender<AccountUpdate>>,
) -> Result<AccountUpdate> {
    let licenses = timeout(LICENSE_LIST_TIMEOUT, snapshots.wait_for(Option::is_some))
        .await
        .map_err(|_| Error::Transport("timed out waiting for ClientLicenseList".to_owned()))?
        .map_err(|_| Error::Closed)?
        .clone()
        .ok_or(Error::Closed)?;

    let (catalog, playtimes) = {
        let conn = connection.lock().await;
        let state = conn.state_snapshot().await;
        if state.steamid != Some(owner) {
            return Err(Error::Authentication(
                "mismatched Steam inventory owner".into(),
            ));
        }
        // The socket reader routes both replies by unique job ID. Use the same
        // authenticated session for both without queuing a second lock request.
        inventory_with_playtime(
            pics::load_owned_inventory_with_tokens(
                &conn,
                &state,
                licenses.packages.clone(),
                &licenses.direct,
                |id| licenses.package_token(owner, id),
            ),
            timeout(
                PLAYTIME_TIMEOUT,
                library::get_last_played_times(&conn, &state),
            ),
            |inventory| {
                if let Some(ready) = ready
                    && licenses.confirms_catalog(inventory)
                {
                    let _ = ready.send(AccountUpdate::Library {
                        owner,
                        games: library::merge_catalog_and_playtimes(
                            inventory.games.clone(),
                            &HashMap::new(),
                        ),
                        dlc: inventory.dlc.clone(),
                        personal: inventory.personal.clone(),
                        pending_playtime: true,
                        playtime_available: false,
                    });
                }
            },
        )
        .await?
    };
    let (playtimes, playtime_available) = match playtimes {
        Ok(Ok(times)) => (times, true),
        Ok(Err(error)) => {
            tracing::warn!("ClientGetLastPlayedTimes failed: {error}");
            (HashMap::new(), false)
        }
        Err(_) => {
            tracing::warn!("ClientGetLastPlayedTimes timed out; loading library without playtime");
            (HashMap::new(), false)
        }
    };
    if !licenses.confirms_catalog(&catalog) {
        // An unresolved package catalog is not proof of revocation.
        return Err(Error::Transport(
            "PICS returned no apps for owned packages".into(),
        ));
    }
    let games = library::merge_catalog_and_playtimes(catalog.games, &playtimes);
    tracing::info!(
        games = games.len(),
        playtime_available,
        "CM library pipeline completed"
    );

    Ok(AccountUpdate::Library {
        owner,
        games,
        dlc: catalog.dlc,
        personal: catalog.personal,
        pending_playtime: false,
        playtime_available,
    })
}

// Keep the full playtime request alive for the final presentation pass.
// The common case (statistics already available) needs no second copy.
async fn inventory_with_playtime<T>(
    inventory: impl Future<Output = Result<pics::OwnedInventory>>,
    times: impl Future<Output = T>,
    ready: impl FnOnce(&pics::OwnedInventory),
) -> Result<(pics::OwnedInventory, T)> {
    tokio::pin!(inventory, times);
    tokio::select! {
        biased;
        stats = &mut times => Ok((inventory.await?, stats)),
        result = &mut inventory => {
            let catalog = result?;
            ready(&catalog);
            Ok((catalog, times.await))
        }
    }
}

async fn run_qr_auth(
    connection: Arc<Mutex<Connection>>,
    event_tx: mpsc::UnboundedSender<AuthEvent>,
    mut challenge: qr::QrChallenge,
) -> Result<LoggedOn> {
    let _ = event_tx.send(AuthEvent::QrChallenge(challenge.challenge_url.clone()));

    loop {
        sleep(challenge.interval).await;
        let poll_result = {
            let connection = connection.lock().await;
            qr::poll(&connection, &mut challenge).await?
        };

        match poll_result {
            qr::PollState::Pending { challenge_changed } => {
                if challenge_changed {
                    let _ = event_tx.send(AuthEvent::QrChallenge(challenge.challenge_url.clone()));
                }
            }
            qr::PollState::Complete(completed) => {
                let mut connection = connection.lock().await;
                return log_on_with_token(
                    &mut connection,
                    &completed.refresh_token,
                    Some(completed.account_name),
                )
                .await;
            }
        }
    }
}

async fn run_refresh_token_auth(
    connection: Arc<Mutex<Connection>>,
    refresh_token: String,
    account_name_hint: Option<String>,
) -> Result<LoggedOn> {
    let mut connection = connection.lock().await;
    log_on_with_token(&mut connection, &refresh_token, account_name_hint).await
}

async fn log_on_with_token(
    connection: &mut Connection,
    refresh_token: &str,
    account_name: Option<String>,
) -> Result<LoggedOn> {
    let steamid = steamid_from_refresh_token(refresh_token).ok_or_else(|| {
        Error::Authentication("refresh token did not contain a valid steamid".to_owned())
    })?;
    let account_name = account_name.unwrap_or_default();

    let header = CMsgProtoBufHeader {
        steamid: Some(steamid),
        ..Default::default()
    };
    let body = CMsgClientLogon {
        protocol_version: Some(PROTOCOL_VERSION),
        client_language: Some(CLIENT_LANGUAGE.to_owned()),
        client_os_type: Some(CLIENT_OS_TYPE),
        client_supplied_steam_id: Some(steamid),
        machine_id: Some(machine_id()),
        account_name: if account_name.is_empty() {
            None
        } else {
            Some(account_name.clone())
        },
        should_remember_password: Some(true),
        supports_rate_limit_response: Some(true),
        access_token: Some(refresh_token.to_owned()),
        gaming_device_type: Some(DEFAULT_GAMING_DEVICE_TYPE),
        // Opt into Steam's "new chat" (unified ChatRoom/FriendMessages). This is the *only*
        // opt-in for real-time message pushes: without it Steam does not push
        // `FriendMessagesClient.IncomingMessage#1` to this session (matches node-steam-user, which
        // sets `chat_mode: 2`). Sending and history fetch work without it; live receive does not.
        chat_mode: Some(2),
        ..Default::default()
    };

    connection
        .send_message(EMsg::ClientLogon, &header, &body)
        .await?;

    loop {
        let packet = connection.next_event().await.ok_or(Error::Closed)??;
        if packet.emsg != EMsg::ClientLogOnResponse.raw() {
            continue;
        }

        let response = packet.decode_body::<CMsgClientLogonResponse>()?;
        if response.eresult.unwrap_or_default() != 1 {
            return Err(Error::Authentication(format!(
                "ClientLogOn failed with eresult {}",
                response.eresult.unwrap_or_default()
            )));
        }

        let client_session_id = packet.header.client_sessionid.ok_or(Error::MissingField(
            "ClientLogOnResponse proto header client_sessionid",
        ))?;
        let heartbeat_seconds = heartbeat_interval(&response)?;

        connection
            .set_logged_on(steamid, client_session_id, heartbeat_seconds)
            .await?;

        return Ok(LoggedOn {
            user_country: response.user_country,
            steamid,
            account_name,
            refresh_token: refresh_token.to_owned(),
        });
    }
}

fn heartbeat_interval(response: &CMsgClientLogonResponse) -> Result<i32> {
    // The timer rejects a zero interval and the wire values are signed.
    response
        .heartbeat_seconds
        .filter(|&seconds| seconds > 0)
        .or(response
            .legacy_out_of_game_heartbeat_seconds
            .filter(|&seconds| seconds > 0))
        .ok_or(Error::InvalidResponse("invalid Steam heartbeat interval"))
}

#[test]
fn heartbeat_uses_a_positive_server_interval() {
    let mut response = CMsgClientLogonResponse::default();
    assert!(heartbeat_interval(&response).is_err());
    response.heartbeat_seconds = Some(0);
    response.legacy_out_of_game_heartbeat_seconds = Some(-1);
    assert!(heartbeat_interval(&response).is_err());
    response.legacy_out_of_game_heartbeat_seconds = Some(30);
    assert_eq!(heartbeat_interval(&response).unwrap(), 30);
    response.heartbeat_seconds = Some(20);
    assert_eq!(heartbeat_interval(&response).unwrap(), 20);
}

fn build_device_details() -> CAuthenticationDeviceDetails {
    CAuthenticationDeviceDetails {
        device_friendly_name: Some(DEFAULT_DEVICE_NAME.to_owned()),
        platform_type: Some(EAuthTokenPlatformType::KEAuthTokenPlatformTypeSteamClient as i32),
        os_type: Some(CLIENT_OS_TYPE as i32),
        gaming_device_type: Some(DEFAULT_GAMING_DEVICE_TYPE),
        client_count: Some(1),
        machine_id: Some(machine_id()),
        app_type: None,
    }
}

fn machine_id() -> Vec<u8> {
    b"dash".to_vec()
}

#[test]
fn startup_refresh_and_first_license_list_share_one_pass() {
    let mut requests = LibraryRequests::initial();
    let first = requests.start(true).unwrap();
    // The first push unblocks snapshots.wait_for in the running job.
    requests.refresh(false);
    assert_eq!(requests.start(true), None);

    requests.refresh(true);
    assert_eq!(requests.start(true), Some(first));
    requests.supersede(true);
    requests.refresh(false);
    assert_eq!(requests.start(false), None);
    requests.supersede(true);
    let latest = requests.start(true).unwrap();
    assert_ne!(first, latest);
    assert_eq!(requests.start(true), None);

    requests.supersede(true);
    requests.supersede(false);
    assert_eq!(requests.start(true), None);
    assert_ne!(requests.revision, latest);
}

#[tokio::test]
async fn startup_inventory_does_not_wait_for_optional_playtime() {
    let (release, delayed) = tokio::sync::oneshot::channel();
    let pending = inventory_with_playtime(
        async {
            Ok(pics::OwnedInventory {
                complete: true,
                ..Default::default()
            })
        },
        delayed,
        |catalog| {
            assert!(catalog.complete);
            release.send(123).unwrap();
        },
    );
    let (inventory, times) = timeout(Duration::from_secs(1), pending)
        .await
        .expect("inventory waited for playtime")
        .unwrap();
    assert!(inventory.complete);
    assert_eq!(times.unwrap(), 123);

    let failed = inventory_with_playtime(
        async { Err(Error::Closed) },
        std::future::pending::<()>(),
        |_| panic!("failed inventory must not be published"),
    );
    assert!(matches!(
        timeout(Duration::from_secs(1), failed).await,
        Ok(Err(Error::Closed))
    ));

    let inventory = inventory_with_playtime(
        async { Ok(pics::OwnedInventory::default()) },
        async {},
        |_| panic!("a completed playtime query needs no early publication"),
    )
    .await;
    assert!(inventory.is_ok());
}

#[test]
fn an_error_is_not_an_empty_license_list() {
    let owner = 0x0110_0001_0000_0001;
    for result in [None, Some(2), Some(3), Some(16)] {
        assert!(
            inventory::Licenses::from_message(
                owner,
                CMsgClientLicenseList {
                    eresult: result,
                    ..Default::default()
                }
            )
            .is_none()
        );
    }
    let empty = inventory::Licenses::from_message(
        owner,
        CMsgClientLicenseList {
            eresult: Some(1),
            ..Default::default()
        },
    )
    .expect("a successful empty list must remain authoritative");
    assert!(empty.packages.is_empty() && empty.direct.is_empty());
}
