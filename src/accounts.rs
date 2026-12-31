//! DASH-owned sign-in. Only refresh tokens from explicit DASH authorization
//! are retained, in the current Windows user's credential manager.
use super::*;
mod avatars;
pub(crate) mod catalog;
pub mod epic;
pub(crate) mod epic_chat;
pub mod epic_social;
pub mod profiles;
#[cfg(any(test, feature = "previews"))]
mod samples;
use dash_cm::{AuthEvent, Presence, RunCommand, Status, SteamClient};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use steam_cm_protocol::GuardKind;
use steam_cm_protocol::{AuthMethod, ChatMessage, FriendsEvent, PersonaState, ProtocolGame};
use tokio::sync::{mpsc, oneshot, watch};
use windows_sys::Win32::Security::Credentials::*;
use zeroize::Zeroizing;

// All linked accounts share one async runtime. Bound the initial network burst
// when a user restores many saved logins at startup.
pub(crate) fn service() -> Option<&'static tokio::runtime::Runtime> {
    static SERVICE: std::sync::OnceLock<Option<tokio::runtime::Runtime>> =
        std::sync::OnceLock::new();
    SERVICE
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(3)
                .thread_name("dash-accounts")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
}
static SIGN_IN: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

const KEY: *const u16 = windows_sys::w!("DASH.Steam.CM.v1");
fn load_login(key: *const u16) -> Option<(String, String)> {
    if cfg!(any(test, feature = "previews")) {
        return None;
    }
    unsafe {
        let mut item = std::ptr::null_mut();
        if CredReadW(key, CRED_TYPE_GENERIC, 0, &mut item) == 0 {
            return None;
        }
        let result = if (*item).CredentialBlob.is_null() {
            None
        } else {
            serde_json::from_slice::<(String, String)>(std::slice::from_raw_parts(
                (*item).CredentialBlob,
                (*item).CredentialBlobSize as usize,
            ))
            .ok()
            .filter(|(_, token)| !token.trim().is_empty())
        };
        CredFree(item.cast());
        result
    }
}
fn save_login(key: *const u16, name: &str, token: &str) -> bool {
    let Ok(mut blob) = serde_json::to_vec(&(name, token)) else {
        return false;
    };
    if token.trim().is_empty() || blob.len() > 2560 {
        return false;
    }
    if cfg!(any(test, feature = "previews")) {
        return true;
    }
    let mut entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: key.cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        ..Default::default()
    };
    unsafe { CredWriteW(&mut entry, 0) != 0 }
}

fn delete_login(key: *const u16) -> bool {
    cfg!(any(test, feature = "previews"))
        || unsafe { CredDeleteW(key, CRED_TYPE_GENERIC, 0) != 0 }
        || std::io::Error::last_os_error().raw_os_error()
            == Some(windows_sys::Win32::Foundation::ERROR_NOT_FOUND as i32)
}

const SESSION_ONLY: &str = "Сеанс доступен до закрытия DASH";
const CLEANUP_FAILED: &str = "Не удалось удалить прежний сеанс из хранилища Windows.";

fn persist_login(
    id: &str,
    login: Option<(&str, &str)>,
    index: impl FnOnce() -> bool,
    legacy: &mut bool,
    old: *const u16,
) -> Option<&'static str> {
    let key = profiles::key(id);
    if !login.is_some_and(|(name, token)| save_login(key.as_ptr(), name, token)) {
        return Some(SESSION_ONLY);
    }
    if !index() {
        return Some(if delete_login(key.as_ptr()) {
            SESSION_ONLY
        } else {
            CLEANUP_FAILED
        });
    }
    // Only retire the v1 source of this particular restore, after both v2
    // writes. Another link, a QR cancellation or a failed write cannot do it.
    if *legacy {
        *legacy = !delete_login(old);
    }
    (*legacy).then_some(CLEANUP_FAILED)
}

#[derive(Default)]
pub struct Steam {
    pub(crate) generation: u64,
    pub busy: bool,
    pub error: Option<&'static str>,
    pub qr: Option<Arc<gpui::RenderImage>>,
    guard: Option<oneshot::Sender<Zeroizing<String>>>,
    pub id: Option<u64>,
    // A QR challenge for a linked account must not become an "add account".
    // Keep id empty until Steam confirms the owner, so cancel cannot unlink it.
    pending_owner: Option<u64>,
    legacy: bool,
    pub balance: Option<String>,
    pub(crate) wallet_currency: Option<i32>,
    country: Option<String>,
    pub(crate) social: Option<dash_cm::Social>,
    pub(crate) persona: Option<dash_cm::persona::Editor>,
    pub(crate) wishlist: Option<dash_cm::wishlist::Wishlist>,
    pub(crate) cloud: Option<dash_cm::cloud::Cloud>,
    #[cfg(any(test, feature = "previews"))]
    pub(crate) sample_cloud: bool,
    pub(crate) discovery: Option<dash_cm::discovery::Discovery>,
    pub(crate) free_license: Option<dash_cm::free_license::FreeLicense>,
    pub(crate) econ: Option<dash_cm::econ::Econ>,
    presence: Option<watch::Sender<Presence>>,
    pub name: String,
    pub(crate) account_name: Option<String>,
    pub(crate) session: Option<Arc<String>>,
    pub games: Option<Arc<Vec<ProtocolGame>>>,
    pics_received: Option<Instant>,
    pending_playtime: bool,
    pub(crate) licenses_changing: bool,
    dlc: HashMap<u32, Vec<u32>>,
    personal: steam_cm_protocol::pics::PersonalPackages,
    pub people: HashMap<u64, Contact>,
    pub avatar: Option<std::path::PathBuf>,
    photos: avatars::Photos,
    pub messages: HashMap<u64, Vec<ChatMessage>>,
    inbox: crate::messenger::SteamInbox,
    members: HashSet<u64>,
    pub(crate) social_epoch: u64,
    commands: Option<mpsc::UnboundedSender<RunCommand>>,
    stop: Option<oneshot::Sender<()>>,
}
impl Steam {
    fn accepts_identity(&self, id: u64) -> bool {
        dash_cm::is_person(id)
            && self.id.is_none_or(|known| known == id)
            && self.pending_owner.is_none_or(|expected| expected == id)
    }

    pub fn playing(&self, app: u32, started: bool) {
        if let (Some(owner), Some(presence)) = (self.id, &self.presence) {
            presence.send_if_modified(|p| p.playing(owner, app, started));
        }
    }
    pub fn connected(&self) -> bool {
        self.commands.is_some() && self.id.is_some()
    }
    pub(crate) fn waiting_for_pics(&self) -> bool {
        // Reconnecting keeps display rows but discards the previous grant.
        // An expired catalog or failed response requires an explicit retry.
        (self.licenses_changing || self.pics_received.is_none() || self.games.is_none())
            && self.error.is_none()
            && self.commands.as_ref().is_some_and(|tx| !tx.is_closed())
    }
    pub(crate) fn has_recent_pics(&self) -> bool {
        self.connected()
            && self
                .pics_received
                .is_some_and(|t| t.elapsed() < crate::install::UPDATE_INTERVAL)
    }
    fn invalidate_pics(&mut self) {
        // Leave pending_playtime intact. Reconnecting cannot turn a
        // provisional catalog into confirmed statistics.
        self.pics_received = None;
        self.dlc.clear();
        self.personal.clear();
    }
    #[cfg(test)]
    pub(crate) fn test_update_catalog(
        &mut self,
        id: u32,
        build: u64,
    ) -> mpsc::UnboundedReceiver<RunCommand> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.generation = 55;
        self.id = Some(76561198000000007);
        self.session = Some(Arc::new("offline fixture".into()));
        self.commands = Some(tx);
        self.pics_received = Some(Instant::now());
        self.games = Some(Arc::new(vec![ProtocolGame {
            appid: id,
            public_build_id: Some(build),
            name: "Test".into(),
            playtime_forever: 0,
            rtime_last_played: 0,
            img_icon_url: None,
            app_type: Some("game".into()),
            installdir: None,
            launch: vec![],
        }]));
        rx
    }
    pub(crate) fn grant_catalog_ready(&self) -> bool {
        self.has_recent_pics()
            && self.commands.as_ref().is_some_and(|tx| !tx.is_closed())
            && self.session.is_some()
            && !self.licenses_changing
            && self.games.is_some()
    }
    /// Only permanent personal packages from this login's latest PICS pass.
    /// Temporary and borrowed games can still be present in the play library.
    pub(crate) fn personal_license(&self, app: u32, package: Option<u32>) -> bool {
        self.grant_catalog_ready()
            && self.personal.get(&app).is_some_and(|ids| {
                !ids.is_empty() && package.is_none_or(|id| ids.binary_search(&id).is_ok())
            })
    }
    #[cfg(test)]
    pub(crate) fn set_test_personal(&mut self, app: u32, package: u32) {
        self.personal.insert(app, vec![package]);
    }
    /// Only positive, fresh grants from this slot. An empty set can also
    /// mean that authorization or part of PICS is unavailable.
    pub(crate) fn granted_dlc(&self, base_appid: u32) -> &[u32] {
        let Some(ids) = self.dlc.get(&base_appid) else {
            return &[];
        };
        if !self.grant_catalog_ready()
            || !self
                .games
                .as_ref()
                .is_some_and(|games| games.iter().any(|g| g.appid == base_appid))
        {
            return &[];
        }
        ids
    }
    pub(crate) fn owned_dlc(&self, base_appid: u32) -> Vec<u32> {
        self.granted_dlc(base_appid).to_vec()
    }
    pub fn send(&self, cmd: RunCommand) -> bool {
        self.commands.as_ref().is_some_and(|t| t.send(cmd).is_ok())
    }
    pub fn snapshot(&self) -> Option<SteamLibrary> {
        Some(SteamLibrary {
            id: self.id?,
            country: self.country.clone(),
            name: self.name.clone(),
            games: self
                .games
                .clone()
                .filter(|_| !self.pending_playtime)
                .unwrap_or_default(),
        })
    }
    fn reset(&mut self) {
        crate::native::steam_client::clear_sso_credentials(self.id);
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        *self = Self {
            generation: profiles::slot(),
            ..Default::default()
        };
    }
    pub(super) fn insert_messages(&mut self, id: u64, mut rows: Vec<ChatMessage>) -> bool {
        if !self.members.contains(&id) {
            return false;
        }
        rows.retain(|m| m.steamid == id);
        if rows.is_empty() {
            return false;
        }
        let items = self.messages.entry(id).or_default();
        items.extend(rows);
        items.sort_by_key(|m| (m.timestamp, m.ordinal));
        items.dedup_by_key(|m| (m.timestamp, m.ordinal));
        if items.len() > 150 {
            items.drain(..items.len() - 150);
        }
        true
    }
}

#[derive(Clone)]
pub struct SteamLibrary {
    pub id: u64,
    pub country: Option<String>,
    pub name: String,
    pub games: Arc<Vec<ProtocolGame>>,
}
fn catalog_game(g: &ProtocolGame) -> bool {
    library::is_steam_game_id(g.appid)
        && !g.name.trim().is_empty()
        && g.app_type
            .as_deref()
            .is_none_or(|s| matches!(s, "game" | "demo" | "mod" | "application"))
}

// A failed optional playtime request cannot revoke games or reset the last
// known statistics. Keep only matching rows in this account's new PICS list.
fn preserve_playtime(
    previous: impl Iterator<Item = (u32, (i32, u32))>,
    games: &mut [ProtocolGame],
) {
    let times: HashMap<_, _> = previous.collect();
    for game in games.iter_mut() {
        if let Some(&stats) = times.get(&game.appid) {
            (game.playtime_forever, game.rtime_last_played) = stats;
        }
    }
    // Same order as steam_cm_protocol::library::merge_catalog_and_playtimes.
    games.sort_by(|a, b| {
        b.playtime_forever
            .cmp(&a.playtime_forever)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.appid.cmp(&b.appid))
    });
}

impl SteamLibrary {
    pub fn populate(&self, r: &mut library::Report) {
        // Keep verified installations visible even if the linked account has
        // no license. Runtime::owners only reads the authenticated catalogs.
        for g in &mut r.games {
            g.sources.retain(|source| {
                !matches!(source.target, Target::Steam(_)) || source.dir.is_absolute()
            });
            if g.sources.is_empty() {
                g.owned = false;
                g.drive = '-';
                g.gb = 0;
            } else {
                library::select(g, 0);
            }
            if r.user != self.id && g.steam != 0 {
                g.time = 0;
                g.recent = 0;
                g.stamp = 0;
                g.trophies = None;
                g.awards.clear();
                g.favorite = false;
            }
        }
        if r.user != self.id {
            r.hidden_steam.clear();
            r.favorites.clear();
            r.groups.clear();
            r.avatar = None;
            r.region = Default::default();
        }
        r.contacts.clear();
        r.user = self.id;
        r.name = self.name.clone();
        let mut ids = HashMap::with_capacity(r.games.len().max(self.games.len()));
        for (i, g) in r.games.iter().enumerate() {
            if g.steam != 0 {
                ids.insert(g.steam, i);
            }
        }
        let mut index = None;
        for game in self.games.iter().filter(|g| catalog_game(g)) {
            let id = game.appid;
            if let Some(hash) = game.img_icon_url.as_deref() {
                art::remember_steam_icon(id, hash);
            }
            let i = *ids.entry(id).or_insert_with(|| {
                index
                    .get_or_insert_with(|| library::AccountIndex::new(&r.games, Store::Steam))
                    .find_or_add(&mut r.games, id, &game.name, format!("steam:{id}"), |_| {
                        true
                    })
            });
            let g = &mut r.games[i];
            g.steam = id;
            if g.key == "custom" {
                g.key = art::register(format!("steam-{id}"), Default::default());
            }
            let target = Target::Steam(id);
            if let Some(slot) = g
                .sources
                .iter()
                .position(|s| s.dir.is_absolute() && s.target == target)
            {
                library::select(g, slot);
            } else {
                library::attach(
                    g,
                    Launch {
                        target,
                        dir: Default::default(),
                        bytes: 0,
                    },
                );
            }
            g.time = g.time.max(game.playtime_forever.max(0) as u32);
            g.stamp = g.stamp.max(game.rtime_last_played as u64);
        }
    }
}

const LIBRARY_ERROR: &str = "Не удалось обновить библиотеку Steam";
enum Event {
    LibraryUnavailable,
    LicensesChanged,
    Library {
        owner: u64,
        games: Vec<ProtocolGame>,
        dlc: HashMap<u32, Vec<u32>>,
        personal: steam_cm_protocol::pics::PersonalPackages,
        pending_playtime: bool,
        playtime_available: bool,
    },
    Challenge(Arc<gpui::RenderImage>),
    Guard(GuardKind, oneshot::Sender<Zeroizing<String>>),
    Connected(
        dash_cm::LoggedOn,
        mpsc::UnboundedSender<RunCommand>,
        oneshot::Sender<watch::Receiver<Presence>>,
        dash_cm::Social,
        dash_cm::persona::Editor,
        Option<dash_cm::wishlist::Wishlist>,
        Option<dash_cm::cloud::Cloud>,
        Option<dash_cm::discovery::Discovery>,
        Option<dash_cm::free_license::FreeLicense>,
        Option<dash_cm::econ::Econ>,
    ),
    Wallet(dash_cm::Wallet),
    Data(FriendsEvent, Instant),
    VoiceChanged,
    Reconnecting,
    Failed(&'static str),
}
impl Event {
    fn missing_playtime(&mut self) -> Option<(u64, &mut Vec<ProtocolGame>)> {
        match self {
            Self::Library {
                owner,
                games,
                pending_playtime: false,
                playtime_available: false,
                ..
            } if !games.is_empty() => Some((*owner, games)),
            _ => None,
        }
    }
}

// CM often delivers a roster in consecutive packets. Apply partial updates
// in wire order, but rebuild the directory only once per burst. Never wait
// to fill a batch or move presence past a message, deletion or reconnect.
fn join_presence(event: &mut Event, rx: &async_channel::Receiver<Event>) -> Option<Event> {
    let Event::Data(FriendsEvent::PersonaStates(rows), _) = event else {
        return None;
    };
    for _ in 1..16 {
        if rows.len() >= 512 {
            break;
        }
        match rx.try_recv().ok()? {
            Event::Data(FriendsEvent::PersonaStates(more), _) => rows.extend(more),
            other => return Some(other),
        }
    }
    None
}

// Steam sends names, avatars, status and game information independently.
// In particular, a photo-only packet is not an implicit logout.
fn apply_persona(f: &mut Contact, p: steam_cm_protocol::Persona) {
    if !p.name.is_empty() {
        f.name = p.name;
    }
    if let Some(state) = p.state {
        f.availability = match state {
            PersonaState::Offline | PersonaState::Invisible => Availability::Offline,
            PersonaState::Online => Availability::Online,
            PersonaState::Away => Availability::Away,
            PersonaState::Busy => Availability::Busy,
            PersonaState::Snooze => Availability::Snooze,
            PersonaState::LookingToTrade => Availability::LookingToTrade,
            PersonaState::LookingToPlay => Availability::LookingToPlay,
        };
    }
    if matches!(
        f.availability,
        Availability::Offline | Availability::Private
    ) {
        f.app = 0;
        f.game.clear();
        return;
    }
    if !p.game_fields_present {
        return;
    }
    if let Some(app) = p.game_app_id {
        if app == 0 || f.app != app {
            f.game.clear();
        }
        f.app = app;
    } else if p.game_name.is_none() {
        // An explicitly empty game name can be the only indication of exit.
        f.app = 0;
        f.game.clear();
    } else if !f.game.is_empty() && p.game_name.as_deref() != Some(f.game.as_str()) {
        // Never attach a different title to a previous game's app ID.
        f.app = 0;
    }
    if let Some(title) = p.game_name {
        f.game = title;
    }
}

pub(crate) fn qr_image(url: &str) -> Option<Arc<gpui::RenderImage>> {
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let size = code.width();
    let w = (size as u32 + 8) * 8;
    let data = image::RgbaImage::from_fn(w, w, |x, y| {
        let (x, y) = (x as usize / 8, y as usize / 8);
        let black = (4..size + 4).contains(&x)
            && (4..size + 4).contains(&y)
            && code[(x - 4, y - 4)] == qrcode::Color::Dark;
        let l = if black { 0 } else { 255 };
        image::Rgba([l, l, l, 255])
    });
    Some(Arc::new(gpui::RenderImage::new([image::Frame::new(data)])))
}
enum SessionError {
    Network,
    Stop(&'static str),
}
impl From<steam_cm_protocol::Error> for SessionError {
    fn from(error: steam_cm_protocol::Error) -> Self {
        use steam_cm_protocol::Error;
        match error {
            Error::Transport(_)
            | Error::Io(_)
            | Error::Closed
            | Error::WebSocket(_)
            | Error::Http(_) => Self::Network,
            Error::Authentication(message) => Self::Stop(auth_message(&message)),
            _ => Self::Stop("Сеанс Steam завершён. Войдите ещё раз"),
        }
    }
}

fn auth_message(message: &str) -> &'static str {
    // Never echo server messages into the UI or the log.
    match message.rsplit_once("eresult ").map(|(_, code)| code.trim()) {
        Some("5" | "18") => "Проверьте имя аккаунта и пароль.",
        Some("65" | "88") => "Неверный код Steam Guard. Войдите заново.",
        Some("84" | "87") => "Слишком много попыток. Попробуйте позже.",
        Some("16" | "27") => "Время входа истекло. Попробуйте снова.",
        Some("63" | "85") => "Steam не подтвердил вход. Проверьте Steam Guard.",
        _ => "Steam не подтвердил вход. Попробуйте ещё раз.",
    }
}

struct PasswordLogin {
    account: String,
    password: Zeroizing<String>,
}

async fn session(
    mut saved: Option<(String, String)>,
    mut password: Option<PasswordLogin>,
    send: async_channel::Sender<Event>,
) -> Result<(), &'static str> {
    let mut retries = 0;
    loop {
        let start = Instant::now();
        match session_attempt(&mut saved, password.take(), &send).await {
            Ok(()) => return Ok(()),
            Err(SessionError::Stop(reason)) => return Err(reason),
            Err(SessionError::Network) => {
                if start.elapsed() >= Duration::from_secs(300) {
                    retries = 0;
                }
                if saved.is_none() || retries >= 3 {
                    return Err("Нет соединения с серверами Steam");
                }
                if send.send(Event::Reconnecting).await.is_err() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_secs([2, 5, 15][retries])).await;
                retries += 1;
            }
        }
    }
}

// Keep PICS recovery on the originating CM connection. A transient failure
// after a license change would otherwise leave grants pending until a manual
// refresh or the next periodic poll.
#[derive(Default)]
struct LibraryRetry {
    attempts: usize,
    deadline: Option<tokio::time::Instant>,
}

impl LibraryRetry {
    fn observe(&mut self, update: &dash_cm::AccountUpdate) {
        use dash_cm::AccountUpdate;
        match update {
            AccountUpdate::LibraryUnavailable if self.deadline.is_none() => {
                if let Some(&delay) = [2, 8, 30].get(self.attempts) {
                    self.deadline = Some(tokio::time::Instant::now() + Duration::from_secs(delay));
                }
            }
            AccountUpdate::Library { .. } | AccountUpdate::LicensesChanged => {
                *self = Self::default();
            }
            AccountUpdate::LibraryUnavailable | AccountUpdate::Wallet(_) => {}
        }
    }

    async fn due(&mut self) {
        let Some(deadline) = self.deadline else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until(deadline).await;
        self.deadline = None;
        self.attempts += 1;
    }
}

async fn session_attempt(
    saved: &mut Option<(String, String)>,
    mut password: Option<PasswordLogin>,
    send: &async_channel::Sender<Event>,
) -> Result<(), SessionError> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut client = SteamClient::new();
    let permit = if saved.is_some() {
        SIGN_IN.acquire().await.ok()
    } else {
        None
    };
    let method = match saved.clone() {
        None => match password.as_mut() {
            Some(data) => AuthMethod::Credentials {
                account: std::mem::take(&mut data.account),
                password: std::mem::take(&mut *data.password),
            },
            None => AuthMethod::Qr,
        },
        Some((name, token)) => {
            client.set_account_name_hint(name);
            AuthMethod::RefreshToken(token)
        }
    };
    let login = tokio::time::timeout(Duration::from_secs(150), async {
        let mut events = client
            .begin_auth(method)
            .await
            .map_err(SessionError::from)?;
        let mut reply: Option<oneshot::Receiver<Zeroizing<String>>> = None;
        loop {
            let event = tokio::select! {
                e = events.recv() => match e {Some(event)=>event,None=>break},
                result = async {reply.as_mut().unwrap().await}, if reply.is_some() => {
                    reply = None;
                    let mut code = result.map_err(|_| SessionError::Stop("Вход отменён"))?;
                    client.submit_guard_code(std::mem::take(&mut *code))?;
                    continue;
                }
            };
            match event {
                AuthEvent::GuardRequired(kind) => {
                    let (tx, rx) = oneshot::channel();
                    reply = (kind != GuardKind::DeviceConfirmation).then_some(rx);
                    send.send(Event::Guard(kind, tx))
                        .await
                        .map_err(|_| SessionError::Stop("Вход отменён"))?;
                }
                AuthEvent::QrChallenge(url) => {
                    let qr =
                        qr_image(&url).ok_or(SessionError::Stop("Не удалось создать QR-код"))?;
                    let _ = send.send(Event::Challenge(qr)).await;
                }
                AuthEvent::Success(session) => return Ok(session),
                AuthEvent::Failure(e) => return Err(e.into()),
            }
        }
        Err(SessionError::Network)
    })
    .await
    .map_err(|_| SessionError::Stop("Время входа истекло"))??;
    *saved = Some((login.account_name.clone(), login.refresh_token.clone()));
    drop(permit);
    let (commands, rx) = mpsc::unbounded_channel();
    let retry_commands = commands.downgrade();
    let mut retry = LibraryRetry::default();
    let (events, mut incoming) = mpsc::unbounded_channel();
    let _ = commands.send(RunCommand::RequestFriendData(vec![login.steamid]));
    // QR sign-in only identifies the owner here. Wait for the UI thread to
    // validate that identity and supply the latest preference for this account.
    let (ready, initial) = oneshot::channel();
    let wishlist = client.wishlist(login.steamid);
    let cloud = client.cloud(login.steamid);
    let discovery = client.discovery(login.steamid);
    let free_license = client.free_license(login.steamid);
    let econ = client.econ(login.steamid);
    let _ = send
        .send(Event::Connected(
            login,
            commands,
            ready,
            client.social(),
            client.persona(),
            wishlist,
            cloud,
            discovery,
            free_license,
            econ,
        ))
        .await;
    let Ok(presence) = initial.await else {
        return Ok(());
    };
    let (updates, mut account) = mpsc::unbounded_channel();
    let mut voice = client.social().voice_changes();
    let run = client.run(rx, events, updates, presence);
    tokio::pin!(run);
    loop {
        tokio::select! {
            result=&mut run => {result.map_err(SessionError::from)?;break;},
            ()=retry.due()=>{
                if let Some(commands) = retry_commands.upgrade() {
                    let _ = commands.send(RunCommand::GetLibrary);
                }
            },
            Ok(())=voice.changed()=>{
                if send.send(Event::VoiceChanged).await.is_err(){return Ok(())}
            },
            Some(update)=account.recv()=>{
                retry.observe(&update);
                let event=match update{
                    dash_cm::AccountUpdate::Wallet(row)=>Event::Wallet(row),
                    dash_cm::AccountUpdate::LibraryUnavailable=>Event::LibraryUnavailable,
                    dash_cm::AccountUpdate::LicensesChanged=>Event::LicensesChanged,
                    dash_cm::AccountUpdate::Library{owner,games,dlc,personal,pending_playtime,playtime_available}=>Event::Library{owner,games,dlc,personal,pending_playtime,playtime_available},
                };
                if send.send(event).await.is_err(){return Ok(())}
            },
            event=incoming.recv()=>match event{
                Some(event)=>if send.send(Event::Data(event, Instant::now())).await.is_err(){return Ok(())},
                None=>break,
            }
        }
    }
    Err(SessionError::Network)
}

impl crate::runtime::Runtime {
    fn needs_cached_playtime(&self, generation: u64, owner: u64) -> bool {
        self.all_steam().any(|s| {
            s.generation == generation
                && s.id == Some(owner)
                && (s.games.is_none() || s.pending_playtime)
        })
    }

    fn park_steam_chat(&mut self) {
        if let Some(owner) = self.steam.id {
            self.steam.inbox = self.messenger.park_steam((owner, self.steam.generation));
        } else {
            self.messenger.reset(Store::Steam);
        }
    }

    fn restore_steam_chat(&mut self) {
        let inbox = std::mem::take(&mut self.steam.inbox);
        if let Some(owner) = self.steam.id {
            inbox.restore((owner, self.steam.generation), &mut self.messenger);
        }
    }

    fn switch_steam_slot(&mut self, index: usize) {
        self.park_steam_chat();
        std::mem::swap(&mut self.steam, &mut self.accounts.steam[index]);
        self.restore_steam_chat();
    }
}

impl Launcher {
    pub fn steam_login(&mut self, restore: bool, cx: &mut Cx) {
        if !restore && self.account_change_blocked() {
            return;
        }
        if self.demo {
            return;
        }
        let saved = if restore {
            let Some(login) = load_login(KEY) else { return };
            Some(login)
        } else {
            None
        };
        self.start_steam(saved, None, cx)
    }
    fn prepare_steam_slot(&mut self) {
        self.rt.park_steam_chat();
        if self.rt.steam.id.is_some() {
            self.rt
                .accounts
                .steam
                .insert(0, std::mem::take(&mut self.rt.steam));
        }
        self.rt.steam.reset();
        self.sync_shop_audience();
    }

    fn start_steam(&mut self, saved: Option<(String, String)>, expected: Option<u64>, cx: &mut Cx) {
        if saved.is_none() {
            self.show_steam_login(expected, cx);
        } else {
            self.launch_steam(saved, expected, None, cx);
        }
    }

    pub(crate) fn manual_steam(&mut self, data: Option<(String, String)>, cx: &mut Cx) {
        let data = data.map(|(account, secret)| PasswordLogin {
            account,
            password: Zeroizing::new(secret),
        });
        if self.demo || self.account_change_blocked() || self.rt.login.pending.is_some() {
            return;
        }
        self.launch_steam(None, self.rt.login.expected, data, cx);
    }

    pub(crate) fn send_guard(&mut self, secret: String) -> bool {
        let code = Zeroizing::new(secret);
        self.rt.login.pending == Some(self.rt.steam.generation)
            && self
                .rt
                .steam
                .guard
                .take()
                .is_some_and(|tx| tx.send(code).is_ok())
    }

    fn launch_steam(
        &mut self,
        saved: Option<(String, String)>,
        expected: Option<u64>,
        password: Option<PasswordLogin>,
        cx: &mut Cx,
    ) {
        self.prepare_steam_slot();
        if saved.is_none() {
            self.rt.live = false;
            self.replace_contacts(Store::Steam, vec![]);
        }
        let s = &mut self.rt.steam;
        if saved.is_some() {
            s.id = expected;
            s.legacy = expected.is_none();
        } else {
            s.pending_owner = expected;
        }
        s.busy = true;
        let generation = s.generation;
        if saved.is_none() {
            self.rt.login.started(generation, password.is_some());
        }
        let (tx, rx) = async_channel::bounded(64);
        let (stop, mut cancelled) = oneshot::channel();
        s.stop = Some(stop);
        let Some(runtime) = service() else {
            s.busy = false;
            s.error = Some("Не удалось начать вход");
            self.rt.login.failed(generation, "Не удалось начать вход");
            self.resume_steam_after_failure();
            return;
        };
        runtime.spawn(async move {
            tokio::select!{
                _=&mut cancelled=>{},
                result=session(saved,password,tx.clone())=>if let Err(msg)=result{let _=tx.send(Event::Failed(msg)).await;}
            }
        });
        cx.spawn(async move |weak, cx| {
            while let Ok(mut event) = rx.recv().await {
                let mut next = join_presence(&mut event, &rx);
                // A presence burst can consume the library event immediately
                // after it. Keep the receiver ordered while the worker matches
                // cached times against this login's confirmed PICS rows.
                if let Some((owner, games)) = next.as_mut().unwrap_or(&mut event).missing_playtime()
                {
                    if weak
                        .update(cx, |app, _| app.rt.needs_cached_playtime(generation, owner))
                        .unwrap_or(false)
                    {
                        let mut rows = std::mem::take(games);
                        *games = cx
                            .background_executor()
                            .spawn(async move {
                                catalog::restore_steam_playtime(owner, &mut rows);
                                rows
                            })
                            .await;
                    }
                }
                if weak
                    .update(cx, |app, cx| {
                        if app.rt.all_steam().any(|s| s.generation == generation) {
                            app.steam_event(generation, event, cx);
                            if let Some(next) = next {
                                app.steam_event(generation, next, cx);
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn resume_steam_after_failure(&mut self) {
        if self.rt.steam.id.is_none() && !self.rt.accounts.steam.is_empty() {
            let reason = self.rt.steam.error;
            self.rt.steam = self.rt.accounts.steam.remove(0);
            self.rt.restore_steam_chat();
            self.sync_shop_audience();
            self.sync_cm_contacts();
            if let Some(reason) = reason.filter(|_| !self.rt.login.active()) {
                self.notice(reason);
            }
        }
    }

    pub fn disconnect_steam(&mut self, cx: &mut Cx) {
        if self.account_change_blocked() {
            return;
        }
        let linked = self.rt.steam.id.is_some();
        if let Some(id) = self.rt.steam.id {
            crate::messenger::forget_chats(id);
            let removed = self.rt.accounts.forget(&id.to_string());
            let migrated = !self.rt.steam.legacy || delete_login(KEY);
            if !removed || !migrated {
                self.notice("Не удалось полностью удалить данные входа Steam.");
            }
            self.stop_install_owner(self.rt.steam.generation);
        }
        self.rt.messenger.reset(Store::Steam);
        self.rt.steam.reset();
        if !self.rt.accounts.steam.is_empty() {
            self.rt.steam = self.rt.accounts.steam.remove(0);
            self.rt.restore_steam_chat();
        }
        if linked {
            self.rt.revision += 1;
            self.rt.live = false;
            self.replace_contacts(Store::Steam, vec![]);
            self.sync_account(cx);
        } else {
            self.sync_shop_audience();
            self.sync_cm_contacts();
        }
    }
    fn steam_event(&mut self, generation: u64, event: Event, cx: &mut Cx) {
        let active = self.rt.steam.generation == generation;
        let s = if active {
            &mut self.rt.steam
        } else if let Some(s) = self
            .rt
            .accounts
            .steam
            .iter_mut()
            .find(|s| s.generation == generation)
        {
            s
        } else {
            return;
        };
        match event {
            Event::Wallet(row) => {
                s.wallet_currency = row.currency.filter(|&code| {
                    row.has_wallet != Some(false) && profiles::currency_code(code).is_some()
                });
                s.balance = profiles::steam_balance(&row);
            }
            Event::Challenge(qr) => s.qr = Some(qr),
            Event::Guard(kind, sender) => {
                if active && self.rt.login.pending == Some(generation) && s.id.is_none() {
                    s.guard = Some(sender);
                    self.rt.login.challenge(kind);
                }
            }
            Event::Connected(
                login,
                commands,
                ready,
                social,
                persona,
                wishlist,
                cloud,
                discovery,
                free_license,
                econ,
            ) => {
                if !s.accepts_identity(login.steamid) {
                    let expected = s.id;
                    let had_games = s.games.is_some();
                    s.reset();
                    s.id = expected;
                    s.error = Some("Получен другой аккаунт Steam");
                    self.stop_install_owner(generation);
                    self.rt
                        .login
                        .failed(generation, "Получен другой аккаунт Steam");
                    if active {
                        self.rt.live = false;
                        self.rt.messenger.reset(Store::Steam);
                        self.replace_contacts(Store::Steam, vec![]);
                        self.resume_steam_after_failure();
                    }
                    if had_games || self.rt.boot.active() {
                        self.rt.revision += 1;
                        self.sync_account(cx);
                    }
                    return;
                }
                social.bind_wardrobe(login.steamid, s.generation);
                let status = self.rt.accounts.book.status(login.steamid);
                let (presence, current) = watch::channel(Presence::new(login.steamid, status));
                if ready.send(current).is_err() {
                    if active && self.rt.login.pending == Some(generation) {
                        s.reset();
                        self.rt
                            .login
                            .failed(generation, "Соединение прервано. Войдите ещё раз.");
                        self.resume_steam_after_failure();
                    }
                    return;
                }
                s.guard = None;
                if active && self.rt.login.pending == Some(generation) {
                    self.rt.login = Default::default();
                }
                s.invalidate_pics();
                s.presence = Some(presence);
                s.persona = Some(persona);
                s.wishlist = wishlist;
                s.cloud = cloud;
                s.discovery = discovery;
                s.free_license = free_license;
                s.econ = econ;
                s.error = None;
                s.social = Some(social);
                s.qr = None;
                s.busy = false;
                s.pending_owner = None;
                s.id = Some(login.steamid);
                s.country = login.user_country;
                s.commands = Some(commands);
                s.account_name = Some(login.account_name.clone());
                s.session = Some(Arc::new(login.refresh_token.clone()));
                crate::native::steam_client::set_sso_credentials(
                    login.steamid,
                    login.account_name.clone(),
                    login.refresh_token.clone(),
                );
                s.social_epoch = profiles::slot();
                let book = &mut self.rt.accounts.book;
                s.error = persist_login(
                    &login.steamid.to_string(),
                    Some((&login.account_name, &login.refresh_token)),
                    || book.remember_steam(login.steamid, active),
                    &mut s.legacy,
                    KEY,
                );
                if active {
                    if let Some(old) = self
                        .rt
                        .accounts
                        .steam
                        .iter()
                        .find(|other| other.id == Some(login.steamid))
                        .map(|other| other.generation)
                    {
                        self.migrate_install_owner(old, generation);
                    }
                    self.rt
                        .accounts
                        .steam
                        .retain(|other| other.id != Some(login.steamid));
                    self.rt.accounts.invalidate_owners();
                    self.rt.revision += 1;
                    self.sync_account(cx);
                }
            }
            Event::Failed(_) | Event::Reconnecting => {
                let failed_restore =
                    matches!(event, Event::Failed(_)) && s.id.is_some() && s.games.is_none();
                let reason = match event {
                    Event::Failed(reason) => reason,
                    _ => "Восстанавливаем соединение со Steam",
                };
                s.qr = None;
                s.guard = None;
                if active && matches!(event, Event::Failed(_)) {
                    self.rt.login.failed(generation, reason);
                }
                s.presence = None;
                s.busy = matches!(event, Event::Reconnecting);
                s.commands = None;
                s.invalidate_pics();
                s.social = None;
                s.persona = None;
                s.wishlist = None;
                s.cloud = None;
                s.discovery = None;
                s.free_license = None;
                s.econ = None;
                if active {
                    self.rt.messenger.clear_rings();
                    self.rt.messenger.typing = Default::default();
                    self.rt.captures.clear();
                }
                self.rt.cloud.invalidate(generation);
                s.account_name = None;
                s.session = None;
                s.social_epoch = profiles::slot();
                s.photos = Default::default();
                s.error = Some(reason);
                for f in s.people.values_mut() {
                    f.clear_presence()
                }
                if active && matches!(event, Event::Failed(_)) && s.id.is_none() {
                    self.resume_steam_after_failure();
                } else if active {
                    self.sync_shop_audience();
                    self.sync_cm_contacts();
                }
                if failed_restore {
                    self.catalog_unavailable(cx);
                }
            }
            Event::LibraryUnavailable | Event::LicensesChanged => {
                s.invalidate_pics();
                if matches!(event, Event::LibraryUnavailable) {
                    s.error = Some(LIBRARY_ERROR);
                    if s.games.is_none() {
                        self.catalog_unavailable(cx);
                    }
                } else {
                    s.licenses_changing = true;
                    self.rt.cloud.invalidate(generation);
                    self.rt.installs.licenses_changing(generation);
                }
            }
            Event::Library {
                owner,
                mut games,
                dlc,
                personal,
                pending_playtime,
                playtime_available,
            } => {
                if s.id != Some(owner) {
                    return;
                }
                if pending_playtime
                    && (s.games.is_some()
                        || s.licenses_changing
                        || !s.connected()
                        || s.session.is_none())
                {
                    return;
                }
                if s.error == Some(LIBRARY_ERROR) {
                    s.error = None;
                }
                if !pending_playtime && !playtime_available && !s.pending_playtime {
                    if let Some(previous) = &s.games {
                        preserve_playtime(
                            previous
                                .iter()
                                .map(|g| (g.appid, (g.playtime_forever, g.rtime_last_played))),
                            &mut games,
                        );
                    }
                }
                s.licenses_changing = false;
                let was_fresh = s.has_recent_pics() && !s.pending_playtime;
                s.pending_playtime = pending_playtime;
                s.pics_received = Some(Instant::now());
                let unchanged = s.dlc == dlc && s.personal == personal;
                s.dlc = dlc;
                s.personal = personal;
                if was_fresh
                    && unchanged
                    && s.games.as_deref().is_some_and(|previous| {
                        previous.len() == games.len()
                            && previous.iter().zip(&games).all(|(a, b)| {
                                a.appid == b.appid
                                    && a.playtime_forever == b.playtime_forever
                                    && a.rtime_last_played == b.rtime_last_played
                                    && a.name == b.name
                                    && a.img_icon_url == b.img_icon_url
                                    && a.installdir == b.installdir
                                    && a.launch == b.launch
                                    && a.app_type == b.app_type
                                    && a.public_build_id == b.public_build_id
                            })
                    })
                {
                    self.check_claim_inventory(generation, cx);
                    return;
                }
                s.games = Some(Arc::new(games));
                if pending_playtime {
                    // This is a complete, authenticated PICS response. Expose
                    // its owners now, but keep the existing presentation until
                    // the optional statistics arrive (or time out).
                    self.rt.accounts.invalidate_owners();
                    return;
                }
                if let Some(library) = s.snapshot() {
                    catalog::save_steam(library);
                }
                if self.rt.installs.recheck_steam(generation, |appid| {
                    s.games.as_deref()?.iter().find(|g| g.appid == appid)?;
                    Some(s.dlc.get(&appid).cloned().unwrap_or_default())
                }) {
                    // Report the pause in Downloads, as for Epic. A background
                    // inventory event must not replace the current dialog.
                    self.rt.transfer_msg =
                        "Загрузка на паузе. Steam перестал подтверждать права на игру или дополнение".into();
                }
                self.rt.revision += 1;
                self.check_claim_inventory(generation, cx);
                self.sync_account(cx);
            }
            Event::VoiceChanged if active => self.incoming_changed(cx),
            Event::Data(FriendsEvent::FriendsList(list), _) => {
                let previous = std::mem::take(&mut s.members);
                s.members = list
                    .into_iter()
                    .filter(|f| f.relationship == 3)
                    .map(|f| f.steamid)
                    .collect();
                s.people.retain(|id, _| s.members.contains(id));
                s.messages.retain(|id, _| s.members.contains(id));
                s.photos.retain(s.id, &s.members);
                if previous.is_empty() || !previous.is_subset(&s.members) {
                    if let Some(owner) = s.id {
                        crate::messenger::prune_chat_cache((owner, generation), &s.members, cx);
                    }
                }
                if active {
                    self.rt.messenger.retain_friends(&s.members, cx);
                    s.refresh_avatars(cx);
                    self.sync_cm_contacts();
                    self.preload_chats(cx);
                } else {
                    s.inbox.retain_friends(&s.members);
                }
            }
            Event::Data(FriendsEvent::PersonaStates(list), _) => {
                let mut changed = false;
                for p in list {
                    let is_owner = s.id == Some(p.steamid);
                    if !is_owner && !s.members.contains(&p.steamid) {
                        continue;
                    }
                    let photo = p.avatar_hash.as_deref().and_then(avatars::url);
                    if let Some(url) = photo.as_ref().filter(|_| is_owner) {
                        s.photos.queue(p.steamid, url);
                    }
                    if s.id == Some(p.steamid) && !p.name.is_empty() {
                        s.name = p.name.clone();
                        if active && self.rt.user == p.steamid {
                            self.rt.name = p.name.clone();
                        }
                    }
                    if !s.members.contains(&p.steamid) {
                        continue;
                    }
                    let f = s
                        .people
                        .entry(p.steamid)
                        .or_insert_with(|| avatars::roster_contact(p.steamid));
                    f.remember_game();
                    apply_persona(f, p);
                    if let Some(url) = photo {
                        if f.photo_url != url {
                            f.avatar.clear();
                        }
                        f.photo_url = url;
                    }
                    if active && f.avatar.is_empty() {
                        s.photos.queue(f.id, &f.photo_url);
                    }
                    f.remember_game();
                    changed = true;
                }
                s.load_avatars(cx);
                if changed && active {
                    self.sync_cm_contacts();
                    self.resolve_friend_titles(cx);
                    self.preload_chats(cx);
                }
            }
            Event::Data(FriendsEvent::RecentMessages { steamid, messages }, _) => {
                if s.insert_messages(steamid, messages) && active {
                    self.save_chats(cx);
                }
            }
            Event::Data(FriendsEvent::TypingNotification { steamid }, received) => {
                if active
                    && s.members.contains(&steamid)
                    && dash_cm::is_person(steamid)
                    && s.id != Some(steamid)
                {
                    self.typing_push(steamid, received, cx);
                }
            }
            Event::Data(FriendsEvent::IncomingMessage(m), received) => {
                let (peer, stamp) = (m.steamid, (m.timestamp, m.ordinal));
                let incoming = !m.from_local
                    && dash_cm::is_person(peer)
                    && stamp.0 != 0
                    && s.members.contains(&peer);
                let alert = if let Some(owner) = s.id.filter(|&id| incoming && id != peer) {
                    if active {
                        self.rt.messenger.incoming_steam(peer, stamp)
                    } else {
                        s.inbox.incoming((owner, generation), peer, stamp);
                        false
                    }
                } else {
                    false
                };
                if s.insert_messages(peer, vec![m]) && active {
                    self.save_chats(cx);
                }
                if alert {
                    if self.rt.prefs.overlay_messages {
                        self.overlay_incoming(peer, stamp, received, cx);
                    }
                    self.chat_incoming((Store::Steam, peer), received, cx);
                }
            }
            Event::Data(FriendsEvent::MessageSent(m), _) => {
                if s.insert_messages(m.steamid, vec![m]) && active {
                    self.save_chats(cx);
                }
            }
            _ => {}
        }
    }
    pub(super) fn sync_cm_contacts(&mut self) {
        if self.rt.steam.id != Some(self.rt.user) {
            return;
        }
        let mut values: Vec<_> = self
            .rt
            .steam
            .people
            .values()
            .filter(|p| !p.name.is_empty())
            .cloned()
            .collect();
        values.sort_by_key(|p| p.id);
        self.rt.live = self.rt.steam.connected();
        self.rt.steam_public = false;
        self.replace_contacts(Store::Steam, values);
        self.add_contact_games();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        library, session, Arc, ChatMessage, Duration, Event, Launch, ProtocolGame, Steam,
        SteamLibrary, Store, Target,
    };
    use steam_cm_protocol::protobuf::c_msg_client_persona_state::Friend as PersonaRow;

    fn decode_persona(mut row: PersonaRow) -> steam_cm_protocol::Persona {
        use steam_cm_protocol::{
            emsg::EMsg,
            friends::decode,
            message::{decode_frame, encode_message},
            protobuf::CMsgClientPersonaState,
            FriendsEvent,
        };
        row.friendid = Some(42);
        let body = CMsgClientPersonaState {
            friends: vec![row],
            ..Default::default()
        };
        let bytes = encode_message(EMsg::ClientPersonaState, &Default::default(), &body).unwrap();
        let frames = decode_frame(&bytes).unwrap();
        let FriendsEvent::PersonaStates(mut rows) = decode(&frames[0]).unwrap() else {
            panic!("expected a persona update");
        };
        rows.remove(0)
    }

    #[test]
    fn partial_personas_preserve_status_and_game_until_explicit_exit() {
        use super::{apply_persona, Availability};
        let mut f = crate::runtime::Runtime::preview().contacts.remove(0);
        f.clear_presence();
        let send = |f: &mut super::Contact, row| apply_persona(f, decode_persona(row));
        send(
            &mut f,
            PersonaRow {
                game_played_app_id: Some(220),
                ..Default::default()
            },
        );
        assert_eq!(f.availability, Availability::Unknown);
        assert!(!f.playing());
        send(
            &mut f,
            PersonaRow {
                persona_state: Some(3),
                ..Default::default()
            },
        );
        send(
            &mut f,
            PersonaRow {
                game_name: Some("Example".into()),
                ..Default::default()
            },
        );
        send(
            &mut f,
            PersonaRow {
                avatar_hash: Some(vec![5; 20]),
                player_name: Some("New name".into()),
                ..Default::default()
            },
        );
        assert_eq!(f.availability, Availability::Away);
        assert_eq!(f.name, "New name");
        assert_eq!((f.app, f.game.as_str()), (220, "Example"));
        assert!(f.playing());
        send(
            &mut f,
            PersonaRow {
                game_played_app_id: Some(221),
                ..Default::default()
            },
        );
        assert_eq!((f.app, f.game.as_str()), (221, ""));
        send(
            &mut f,
            PersonaRow {
                game_played_app_id: Some(0),
                ..Default::default()
            },
        );
        assert!(!f.playing() && f.availability.online());
    }

    #[test]
    fn full_personas_respect_offline_invisible_and_game_clears() {
        use super::{apply_persona, Availability};
        let mut f = crate::runtime::Runtime::preview().contacts.remove(0);
        for (row, expected) in [
            (
                PersonaRow {
                    persona_state: Some(0),
                    ..Default::default()
                },
                Availability::Offline,
            ),
            (
                PersonaRow {
                    persona_state: Some(7),
                    game_played_app_id: Some(220),
                    ..Default::default()
                },
                Availability::Offline,
            ),
            (
                PersonaRow {
                    gameid: Some(0),
                    ..Default::default()
                },
                Availability::Busy,
            ),
            (
                PersonaRow {
                    game_name: Some(String::new()),
                    ..Default::default()
                },
                Availability::Busy,
            ),
        ] {
            apply_persona(
                &mut f,
                decode_persona(PersonaRow {
                    player_name: Some("Player".into()),
                    persona_state: Some(2),
                    game_played_app_id: Some(220),
                    game_name: Some("Example".into()),
                    ..Default::default()
                }),
            );
            assert!(f.playing());
            assert_eq!(f.availability, Availability::Busy);
            apply_persona(&mut f, decode_persona(row));
            assert_eq!(f.availability, expected);
            assert!(!f.playing() && f.app == 0 && f.game.is_empty());
        }
    }

    #[test]
    fn roster_bursts_keep_partial_updates_in_order_and_stop_at_other_events() {
        use steam_cm_protocol::{FriendsEvent, Persona, PersonaState};
        let packet = |name: &str| {
            Event::Data(
                FriendsEvent::PersonaStates(vec![Persona {
                    steamid: 42,
                    name: name.into(),
                    state: Some(PersonaState::Online),
                    game_app_id: None,
                    game_name: None,
                    avatar_hash: None,
                    game_fields_present: name.is_empty(),
                }]),
                std::time::Instant::now(),
            )
        };
        let (tx, rx) = async_channel::bounded(32);
        let mut first = packet("old");
        tx.try_send(packet("")).unwrap();
        tx.try_send(Event::Reconnecting).unwrap();
        tx.try_send(packet("new")).unwrap();
        assert!(matches!(
            super::join_presence(&mut first, &rx),
            Some(Event::Reconnecting)
        ));
        let Event::Data(FriendsEvent::PersonaStates(rows), _) = first else {
            panic!()
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "old");
        assert!(rows[1].game_fields_present);
        assert_eq!(rx.len(), 1);
        for _ in 0..20 {
            tx.try_send(packet("after")).unwrap();
        }
        let mut next = rx.try_recv().unwrap();
        assert!(super::join_presence(&mut next, &rx).is_none());
        assert_eq!(rx.len(), 5);
    }

    #[test]
    fn library_recovery_coalesces_errors_and_stops_on_new_inventory() {
        use dash_cm::AccountUpdate;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let mut retry = super::LibraryRetry::default();
        for _ in 0..3 {
            retry.observe(&AccountUpdate::LibraryUnavailable);
            let deadline = retry.deadline.unwrap();
            retry.observe(&AccountUpdate::Wallet(Default::default()));
            retry.observe(&AccountUpdate::LibraryUnavailable);
            assert_eq!(retry.deadline, Some(deadline));
            retry.deadline = Some(tokio::time::Instant::now());
            runtime.block_on(retry.due());
        }
        retry.observe(&AccountUpdate::LibraryUnavailable);
        assert!(retry.deadline.is_none());
        retry.observe(&AccountUpdate::LicensesChanged);
        retry.observe(&AccountUpdate::LibraryUnavailable);
        assert!(retry.deadline.is_some());
        retry.observe(&AccountUpdate::Library {
            pending_playtime: false,
            playtime_available: true,
            owner: 76561198000000001,
            games: vec![],
            dlc: Default::default(),
            personal: Default::default(),
        });
        assert!(retry.deadline.is_none());
        assert_eq!(retry.attempts, 0);
    }

    #[test]
    #[ignore = "live Steam QR challenge without sign-in"]
    fn steam_qr_handshake() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (tx, rx) = async_channel::bounded(2);
                tokio::select! {
                result=session(None,None,tx)=>panic!("No QR: {result:?}"),
                received=rx.recv()=>assert!(matches!(received,Ok(Event::Challenge(_)))),
                _=tokio::time::sleep(Duration::from_secs(30))=>panic!("Steam connection timeout")
                }
            });
    }
    #[test]
    fn migration_keeps_legacy_until_credential_and_index_are_saved() {
        use super::{persist_login, KEY, SESSION_ONLY};
        let mut legacy = true;
        let login = Some(("fixture", "synthetic"));
        assert_eq!(
            persist_login(
                "fixture",
                None,
                || panic!("no credential"),
                &mut legacy,
                KEY
            ),
            Some(SESSION_ONLY)
        );
        assert!(legacy);
        assert_eq!(
            persist_login("fixture", login, || false, &mut legacy, KEY),
            Some(SESSION_ONLY)
        );
        assert!(legacy);
        assert_eq!(
            persist_login("fixture", login, || true, &mut legacy, KEY),
            None
        );
        assert!(!legacy);
    }

    #[gpui::test]
    fn failed_steam_reauthorization_keeps_previous_profile(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let launcher =
            cx.new(|cx| crate::Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        launcher.update(cx, |app, cx| {
            app.rt.steam.reset();
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            let previous = app.rt.steam.generation;
            assert!(app.rt.messenger.incoming_steam(42, (100, 1)));
            app.prepare_steam_slot();
            assert_eq!(app.rt.messenger.total_unread(), 0);
            assert_eq!(app.rt.account_unread(previous), 1);
            app.rt.steam.pending_owner = Some(0x0110_0001_ffff_fffd);
            app.steam_event(app.rt.steam.generation, Event::Failed("Отказ"), cx);
            assert_eq!(app.rt.steam.generation, previous);
            assert!(app.rt.accounts.steam.is_empty());
            assert_eq!(app.rt.messenger.unread(Store::Steam, 42), 1);
            assert!(!app.rt.messenger.incoming_steam(42, (100, 1)));
        });
    }

    #[test]
    fn qr_reauthorization_and_reconnect_stay_bound_to_one_owner() {
        let owner = 0x0110_0001_ffff_fffe;
        let mut link = Steam::default();
        assert!(link.accepts_identity(owner - 1));
        link.pending_owner = Some(owner);
        assert!(link.id.is_none());
        assert!(!link.accepts_identity(owner - 1));
        assert!(link.accepts_identity(owner));
        link.id = link.pending_owner.take();
        assert!(!link.accepts_identity(owner - 1));
        assert!(link.accepts_identity(owner));
        link.reset();
        assert!(link.accepts_identity(owner - 1));
    }
    #[test]
    fn only_transport_errors_reconnect() {
        use super::SessionError;
        use steam_cm_protocol::Error;
        assert!(matches!(
            SessionError::from(Error::Closed),
            SessionError::Network
        ));
        assert!(matches!(
            SessionError::from(Error::Authentication("ClientLoggedOff".into())),
            SessionError::Stop(_)
        ));
        assert!(matches!(
            SessionError::from(Error::Protocol("invalid login".into())),
            SessionError::Stop(_)
        ));
    }

    #[gpui::test]
    fn reconnect_waits_for_fresh_pics_but_surfaces_a_failed_catalog(cx: &mut gpui::TestAppContext) {
        use crate::view::home::GameAccess;
        use gpui::AppContext;
        let launcher =
            cx.new(|cx| crate::Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        launcher.update(cx, |app, cx| {
            app.demo = false;
            let _rx = app.rt.steam.test_update_catalog(42, 1);
            let slot = app.rt.steam.generation;
            let target = Target::Steam(42);
            assert_eq!(app.source_access(&target), GameAccess::Ready);
            // Connected has replaced the session, while the restored rows
            // are still waiting for the first catalog on the new connection.
            app.rt.steam.invalidate_pics();
            assert!(app.rt.steam.games.is_some());
            assert_eq!(app.source_access(&target), GameAccess::Checking);
            app.steam_event(slot, Event::LicensesChanged, cx);
            assert_eq!(app.source_access(&target), GameAccess::Checking);
            app.steam_event(slot, Event::LibraryUnavailable, cx);
            assert_eq!(app.source_access(&target), GameAccess::Retry);
        });
    }

    #[gpui::test]
    fn first_pics_unlocks_only_the_live_owner_before_playtime(cx: &mut gpui::TestAppContext) {
        use crate::view::home::GameAccess;
        use gpui::AppContext;
        use std::time::Instant;
        let launcher = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            app.demo = false;
            app.rt = crate::runtime::Runtime::default();
            app.rt.loading = true; // Keep this synthetic event test off the disk scanner.
            let rx = app.rt.steam.test_update_catalog(42, 1);
            let target = Target::Steam(42);
            let slot = app.rt.steam.generation;
            let owner = app.rt.steam.id.unwrap();
            let games = app.rt.steam.games.take().unwrap();
            app.rt.steam.invalidate_pics();
            let snapshot = |owner, pending_playtime| Event::Library {
                owner,
                pending_playtime,
                playtime_available: false,
                games: games.as_ref().clone(),
                dlc: Default::default(),
                personal: Default::default(),
            };
            let revision = app.rt.revision;
            assert_eq!(app.source_access(&target), GameAccess::Checking);
            app.steam_event(slot + 1, snapshot(owner, true), cx);
            app.steam_event(slot, snapshot(owner + 1, true), cx);
            assert_eq!(app.source_access(&target), GameAccess::Checking);
            app.steam_event(slot, snapshot(owner, true), cx);
            assert_eq!(app.source_access(&target), GameAccess::Ready);
            assert_eq!(
                app.source_access(&Target::Steam(7)),
                GameAccess::Missing(Store::Steam)
            );
            assert_eq!(app.rt.revision, revision);
            assert!(app.rt.steam.snapshot().unwrap().games.is_empty());
            // A timeout may leave every time at zero. Still publish exactly
            // one complete display catalog and replace the old warm rows.
            app.steam_event(slot, snapshot(owner, false), cx);
            assert!(app.rt.revision > revision);
            assert_eq!(app.rt.steam.snapshot().unwrap().games.len(), 1);
            assert_eq!(app.source_access(&target), GameAccess::Ready);
            app.steam_event(slot, Event::LicensesChanged, cx);
            assert_eq!(app.source_access(&target), GameAccess::Checking);
            app.steam_event(slot, snapshot(owner, true), cx);
            assert_eq!(app.source_access(&target), GameAccess::Checking);
            app.steam_event(slot, snapshot(owner, false), cx);
            assert_eq!(app.source_access(&target), GameAccess::Ready);
            app.rt.steam.pics_received =
                Instant::now().checked_sub(crate::install::UPDATE_INTERVAL);
            assert_eq!(app.source_access(&target), GameAccess::Retry);
            app.rt.steam.pics_received = Some(Instant::now());
            drop(rx);
            assert_eq!(app.source_access(&target), GameAccess::Retry);
        });
    }

    #[gpui::test]
    fn playtime_timeout_keeps_matching_statistics_but_not_revoked_games(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let launcher =
            cx.new(|cx| crate::Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        launcher.update(cx, |app, cx| {
            app.demo = false;
            app.rt = crate::runtime::Runtime::default();
            app.rt.loading = true;
            let _rx = app.rt.steam.test_update_catalog(42, 1);
            let slot = app.rt.steam.generation;
            let owner = app.rt.steam.id.unwrap();
            let row = app.rt.steam.games.as_ref().unwrap()[0].clone();
            let game = |appid, minutes| ProtocolGame {
                appid,
                playtime_forever: minutes,
                rtime_last_played: minutes as u32 * 2,
                ..row.clone()
            };
            app.rt.steam.games = Some(Arc::new(vec![game(99, 60), game(42, 30)]));
            let snapshot = |playtime_available| Event::Library {
                owner,
                games: vec![game(7, 0), game(42, 0)],
                dlc: Default::default(),
                personal: Default::default(),
                pending_playtime: false,
                playtime_available,
            };
            app.steam_event(slot, snapshot(false), cx);
            let games = app.rt.steam.games.as_ref().unwrap();
            assert_eq!(games.len(), 2);
            assert_eq!(
                (
                    games[0].appid,
                    games[0].playtime_forever,
                    games[0].rtime_last_played
                ),
                (42, 30, 60)
            );
            assert_eq!((games[1].appid, games[1].playtime_forever), (7, 0));
            app.steam_event(slot, snapshot(true), cx);
            assert!(app
                .rt
                .steam
                .games
                .as_ref()
                .unwrap()
                .iter()
                .all(|g| g.playtime_forever == 0 && g.rtime_last_played == 0));
        });
    }

    #[gpui::test]
    fn personal_license_tracks_exact_packages_for_one_fresh_login(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::{collections::HashMap, time::Instant};
        let launcher = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            app.demo = true;
            let i = app.index("arc");
            app.sample_players(i, true, cx);
            let id = app.games[i].steam;
            let user = &app.rt.steam;
            let slot = user.generation;
            let owner = user.id.unwrap();
            let other = app.rt.accounts.steam[0].id.unwrap();
            let games = user.games.as_deref().unwrap().clone();
            let dlc = user.dlc.clone();
            let inventory = |owner, packages| Event::Library {
                pending_playtime: false,
                playtime_available: true,
                owner,
                games: games.clone(),
                dlc: dlc.clone(),
                personal: HashMap::from([(id, packages)]),
            };
            assert!(user.grant_catalog_ready());
            assert!(!user.personal_license(id, None));
            app.steam_event(slot, inventory(other, vec![11]), cx);
            assert!(!app.rt.steam.personal_license(id, None));
            app.steam_event(slot, inventory(owner, vec![11, 12]), cx);
            assert!(app.rt.steam.personal_license(id, None));
            assert!(app.rt.steam.personal_license(id, Some(12)));
            assert!(!app.rt.steam.personal_license(id, Some(13)));
            assert!(!app.rt.steam.personal_license(id + 1, Some(11)));
            assert!(!app.rt.accounts.steam[0].personal_license(id, None));
            let revision = app.rt.revision;
            app.steam_event(slot, inventory(owner, vec![13]), cx);
            assert_ne!(app.rt.revision, revision);
            assert!(!app.rt.steam.personal_license(id, Some(12)));
            assert!(app.rt.steam.personal_license(id, Some(13)));
            for event in [Event::LicensesChanged, Event::LibraryUnavailable] {
                app.steam_event(slot, event, cx);
                assert!(app.rt.steam.personal.is_empty());
                assert!(!app.rt.steam.grant_catalog_ready());
                app.steam_event(slot, inventory(owner, vec![13]), cx);
                assert!(app.rt.steam.personal_license(id, Some(13)));
            }
            app.rt.steam.pics_received =
                Instant::now().checked_sub(crate::install::UPDATE_INTERVAL);
            assert!(!app.rt.steam.personal_license(id, None));
            app.steam_event(slot, inventory(owner, vec![13]), cx);
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            app.rt.steam.commands = Some(tx);
            drop(rx);
            assert!(!app.rt.steam.personal_license(id, None));
            app.steam_event(slot, Event::Reconnecting, cx);
            assert!(app.rt.steam.personal.is_empty());
            assert!(!app.rt.steam.grant_catalog_ready());
        });
    }

    #[gpui::test]
    fn steam_dlc_inventory_is_bound_to_session_game_and_fresh_pics(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Instant;
        let launcher = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let account = |slot: u64| Steam {
                generation: slot,
                id: Some(0x0110_0001_0000_0000 + slot),
                commands: Some(tx.clone()),
                session: Some(Arc::new("synthetic".into())),
                ..Default::default()
            };
            let inventory = |slot: u64, ids: Vec<u32>| Event::Library {
                pending_playtime: false,
                playtime_available: true,
                owner: 0x0110_0001_0000_0000 + slot,
                dlc: std::collections::HashMap::from([(42, ids)]),
                personal: Default::default(),
                games: vec![ProtocolGame {
                    appid: 42,
                    name: "Game".into(),
                    app_type: Some("game".into()),
                    public_build_id: Some(7),
                    playtime_forever: 0,
                    rtime_last_played: 0,
                    img_icon_url: None,
                    installdir: None,
                    launch: vec![],
                }],
            };
            app.rt.steam = account(1);
            app.rt.accounts.steam = vec![account(2)];
            app.steam_event(1, inventory(1, vec![101, 202]), cx);
            app.steam_event(2, inventory(2, vec![303]), cx);
            app.steam_event(1, inventory(2, vec![404]), cx);
            assert_eq!(app.rt.steam.owned_dlc(42), [101, 202]);
            assert_eq!(app.rt.accounts.steam[0].owned_dlc(42), [303]);
            assert!(app.rt.steam.owned_dlc(43).is_empty());
            app.steam_event(1, inventory(1, vec![202]), cx);
            assert_eq!(app.rt.steam.owned_dlc(42), [202]);
            app.steam_event(1, Event::LicensesChanged, cx);
            assert!(app.rt.steam.owned_dlc(42).is_empty());
            app.steam_event(1, inventory(1, vec![101]), cx);
            app.rt.steam.pics_received =
                Instant::now().checked_sub(crate::install::UPDATE_INTERVAL);
            assert!(app.rt.steam.owned_dlc(42).is_empty());
            app.steam_event(1, inventory(1, vec![101]), cx);
            app.steam_event(1, Event::LibraryUnavailable, cx);
            assert!(app.rt.steam.owned_dlc(42).is_empty());
            app.steam_event(1, inventory(1, vec![101]), cx);
            app.steam_event(1, Event::Reconnecting, cx);
            assert!(app.rt.steam.owned_dlc(42).is_empty());
            assert_eq!(app.rt.accounts.steam[0].owned_dlc(42), [303]);
            drop(rx);
            assert!(app.rt.accounts.steam[0].owned_dlc(42).is_empty());
        });
    }

    #[gpui::test]
    fn public_build_follows_only_the_selected_live_steam_owner(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Instant;
        let launcher = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            let profile = |slot| Steam {
                generation: slot,
                id: Some(76561198000000000 + slot),
                commands: Some(tx.clone()),
                ..Default::default()
            };
            let catalog = |slot: u64, build| Event::Library {
                pending_playtime: false,
                playtime_available: true,
                owner: 76561198000000000 + slot,
                dlc: Default::default(),
                personal: Default::default(),
                games: vec![ProtocolGame {
                    appid: 42,
                    name: "Game".into(),
                    public_build_id: Some(build),
                    playtime_forever: 0,
                    rtime_last_played: 0,
                    img_icon_url: None,
                    app_type: Some("game".into()),
                    installdir: None,
                    launch: vec![],
                }],
            };
            app.rt.steam = profile(1);
            app.rt.accounts.steam = vec![profile(2)];
            app.steam_event(1, catalog(1, 10), cx);
            app.steam_event(2, catalog(2, 20), cx);
            assert_eq!(app.owner_steam_build(42), None);
            app.rt.accounts.chosen = Some((Target::Steam(42), 1));
            assert_eq!(app.owner_steam_build(42), Some(10));
            app.steam_event(1, catalog(1, 11), cx);
            assert_eq!(app.owner_steam_build(42), Some(11));
            app.steam_event(1, Event::LibraryUnavailable, cx);
            assert_eq!(app.owner_steam_build(42), None);
            app.rt.accounts.chosen = Some((Target::Steam(42), 2));
            assert_eq!(app.owner_steam_build(42), Some(20));
            app.rt.accounts.steam[0].pics_received =
                Instant::now().checked_sub(crate::install::UPDATE_INTERVAL);
            assert_eq!(app.owner_steam_build(42), None);
            app.steam_event(2, catalog(2, 20), cx);
            assert_eq!(app.owner_steam_build(42), Some(20));
            app.steam_event(2, Event::Reconnecting, cx);
            assert_eq!(app.owner_steam_build(42), None);
        });
    }

    #[gpui::test]
    fn failed_refresh_keeps_owners_but_successful_empty_response_revokes_one_account(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let launcher =
            cx.new(|cx| crate::Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        launcher.update(cx, |app, cx| {
            let game = ProtocolGame {
                appid: 42,
                public_build_id: None,
                name: "Game".into(),
                playtime_forever: 0,
                rtime_last_played: 0,
                img_icon_url: None,
                app_type: Some("game".into()),
                installdir: None,
                launch: vec![],
            };
            let account = |slot| Steam {
                generation: slot,
                id: Some(76561198000000000 + slot),
                games: Some(Arc::new(vec![game.clone()])),
                ..Default::default()
            };
            app.rt.steam = account(1);
            app.rt.accounts.steam = vec![account(2)];
            let id = Target::Steam(42);
            assert_eq!(app.rt.owners(&id), vec![1, 2]);
            app.steam_event(1, Event::LibraryUnavailable, cx);
            assert_eq!(app.rt.owners(&id), vec![1, 2]);
            assert_eq!(app.rt.steam.error, Some(super::LIBRARY_ERROR));
            let empty = || Event::Library {
                pending_playtime: false,
                playtime_available: true,
                owner: 76561198000000001,
                games: vec![],
                dlc: Default::default(),
                personal: Default::default(),
            };
            app.steam_event(9, empty(), cx);
            assert_eq!(app.rt.owners(&id), vec![1, 2]);
            app.steam_event(1, empty(), cx);
            assert_eq!(app.rt.owners(&id), vec![2]);
            assert!(app.rt.steam.error.is_none());
        })
    }

    #[test]
    fn separate_steam_licenses_from_installed_files() {
        let mut report = library::Report {
            user: 11,
            ..Default::default()
        };
        for id in [123, 456] {
            let i = library::index(
                &mut report.games,
                id,
                &format!("Test {id}"),
                Store::Steam,
                format!("steam:{id}"),
            );
            library::attach(
                &mut report.games[i],
                Launch {
                    target: Target::Steam(id),
                    dir: "D:/Games".into(),
                    bytes: 321,
                },
            );
            report.games[i].time = 500;
        }
        let game = ProtocolGame {
            appid: 123,
            public_build_id: None,
            name: "Test 123".into(),
            playtime_forever: 12,
            rtime_last_played: 44,
            img_icon_url: None,
            app_type: Some("game".into()),
            installdir: None,
            launch: vec![],
        };
        let other = ProtocolGame {
            appid: 789,
            name: "Another game".into(),
            ..game.clone()
        };
        let lib = SteamLibrary {
            id: 22,
            country: Some("UA".into()),
            name: "New".into(),
            games: Arc::new(vec![
                game.clone(),
                other,
                ProtocolGame {
                    appid: u32::MAX,
                    name: "Invalid".into(),
                    ..game.clone()
                },
                ProtocolGame {
                    appid: library::COMMON_REDISTRIBUTABLES,
                    name: "Shared".into(),
                    ..game.clone()
                },
                game,
            ]),
        };
        lib.populate(&mut report);
        assert_eq!(report.user, 22);
        assert_eq!(report.games.len(), 3);
        assert_eq!(report.games[0].sources.len(), 1);
        assert_eq!(report.games[0].sources[0].bytes, 321);
        assert_eq!(report.games[0].time, 12);
        assert!(report.games[1].owned && report.games[1].installed());
        assert_eq!(report.games[1].sources[0].target, Target::Steam(456));
        assert_eq!(report.games[1].time, 0);
        let mut rt = crate::runtime::Runtime::default();
        rt.steam.id = Some(lib.id);
        rt.steam.games = Some(lib.games.clone());
        assert!(rt.owners(&Target::Steam(456)).is_empty());
        assert!(rt.owners(&Target::Steam(u32::MAX)).is_empty());
        assert!(rt
            .owners(&Target::Steam(library::COMMON_REDISTRIBUTABLES))
            .is_empty());
        assert_eq!(rt.owners(&Target::Steam(123)).len(), 1);
        assert!(report.games[2].owned && !report.games[2].installed());
    }

    #[gpui::test]
    fn failed_first_catalog_invalidates_only_a_waiting_boot_scan(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let launcher =
            cx.new(|cx| crate::Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        launcher.update(cx, |app, cx| {
            app.rt.boot.started = Some(std::time::Instant::now());
            app.rt.loading = true;
            app.rt.accounts.steam.push(Steam {
                generation: 18,
                id: Some(76561198000000018),
                ..Default::default()
            });
            let revision = app.rt.revision;
            app.steam_event(18, Event::LibraryUnavailable, cx);
            assert_eq!(app.rt.revision, revision + 1);
            app.steam_event(18, Event::Failed("Offline"), cx);
            assert_eq!(app.rt.revision, revision + 2);
            app.rt.boot.skip = true;
            app.steam_event(18, Event::Failed("Offline"), cx);
            assert_eq!(app.rt.revision, revision + 2);
        })
    }
    #[gpui::test]
    fn live_unread_waits_for_membership_but_not_for_persona(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Instant;
        use steam_cm_protocol::FriendsEvent;
        let launcher = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            app.sample_players(app.index("arc"), true, cx);
            let peer = 0x0110_0001_0000_0003;
            let primary = app.rt.steam.generation;
            let other = app.rt.accounts.steam[0].generation;
            app.rt.steam.members.insert(peer);
            app.rt.accounts.steam[0].members.insert(peer);
            assert!(!app.rt.steam.people.contains_key(&peer));
            let message = |id, ordinal, from_local| ChatMessage {
                steamid: id,
                message: "test".into(),
                timestamp: 8,
                ordinal,
                from_local,
            };
            let live = |m| Event::Data(FriendsEvent::IncomingMessage(m), Instant::now());
            let typing =
                |steamid| Event::Data(FriendsEvent::TypingNotification { steamid }, Instant::now());
            app.steam_event(other, typing(peer), cx);
            app.steam_event(primary, typing(peer + 1), cx);
            assert!(!app.rt.messenger.typing.active(peer, Instant::now()));
            assert!(!app.rt.messenger.typing.active(peer + 1, Instant::now()));
            app.steam_event(primary, typing(peer), cx);
            assert!(app.rt.messenger.typing.active(peer, Instant::now()));
            app.steam_event(primary, live(message(peer + 1, 1, false)), cx);
            app.steam_event(primary, live(message(peer, 2, true)), cx);
            app.steam_event(other, live(message(peer + 1, 1, false)), cx);
            app.steam_event(other, live(message(peer, 2, true)), cx);
            app.steam_event(other, live(message(peer, 3, false)), cx);
            app.steam_event(other, live(message(peer, 3, false)), cx);
            assert_eq!(app.rt.account_unread(other), 1);
            app.steam_event(
                primary,
                Event::Data(
                    FriendsEvent::RecentMessages {
                        steamid: peer,
                        messages: vec![message(peer, 4, false)],
                    },
                    Instant::now(),
                ),
                cx,
            );
            assert_eq!(app.rt.messenger.total_unread(), 0);
            // The archive beat this live push to the UI. Repeated delivery
            // still counts once, and the next ordinal counts independently.
            for _ in 0..2 {
                app.steam_event(primary, live(message(peer, 4, false)), cx);
            }
            assert_eq!(app.rt.messenger.unread(Store::Steam, peer), 1);
            for _ in 0..2 {
                app.steam_event(primary, live(message(peer, 5, false)), cx);
            }
            assert_eq!(app.rt.messenger.unread(Store::Steam, peer), 2);
            assert!(!app.rt.messenger.typing.active(peer, Instant::now()));
            assert_eq!(app.rt.steam.messages[&peer].len(), 3);
            app.steam_event(primary, Event::Reconnecting, cx);
            assert_eq!(app.rt.messenger.unread(Store::Steam, peer), 2);
            assert_eq!(app.rt.steam.messages[&peer].len(), 3);
            let empty = || Event::Data(FriendsEvent::FriendsList(vec![]), Instant::now());
            app.steam_event(other, empty(), cx);
            assert_eq!(app.rt.account_unread(other), 0);
            assert_eq!(app.rt.messenger.unread(Store::Steam, peer), 2);
            app.steam_event(primary, empty(), cx);
            assert_eq!(app.rt.messenger.unread(Store::Steam, peer), 0);
            assert!(!app.rt.steam.messages.contains_key(&peer));
        });
    }

    #[test]
    fn message_history_and_events_overlap() {
        let mut s = Steam::default();
        s.members.insert(1);
        let row = |id, n| ChatMessage {
            steamid: id,
            message: "test".into(),
            timestamp: 2,
            ordinal: n,
            from_local: false,
        };
        s.insert_messages(1, vec![row(2, 0), row(1, 2)]);
        s.insert_messages(1, vec![row(1, 1), row(1, 2)]);
        assert_eq!(s.messages[&1].len(), 2);
        assert_eq!(s.messages[&1][0].ordinal, 1);
        assert!(!s.insert_messages(1, Vec::new()));
        assert!(!s.insert_messages(1, vec![row(2, 30)]));
        assert!(!s.insert_messages(2, vec![row(2, 30)]));
        assert!(!s.messages.contains_key(&2));
    }
}
