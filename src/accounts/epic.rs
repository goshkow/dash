use super::*;
#[cfg(target_env = "gnu")]
pub(crate) mod loader;
mod window;
use std::sync::atomic::{AtomicBool, Ordering};

struct WebRequest(Arc<AtomicBool>);
impl Drop for WebRequest {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
use egs_api::{
    api::error::EpicAPIError,
    api::types::{account::UserData, asset_info::AssetInfo, epic_asset::EpicAsset},
    EpicGames,
};

const CREDENTIAL: *const u16 = windows_sys::w!("DASH.Epic.v1");
const PLAY_RENEWAL_MARGIN_SECS: u64 = 90;
const CODE_LIMIT: usize = 8192;
pub(crate) const LOGIN: &str = "https://www.epicgames.com/id/login?redirectUrl=https%3A%2F%2Fwww.epicgames.com%2Fid%2Fapi%2Fredirect%3FclientId%3D34a02cf8f4414e29b15921876da36f9a%26responseType%3Dcode";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct FriendPoll {
    serial: u64,
    changing: bool,
}

// Only the account slot owns the sender. Forgetting the account invalidates
// even a command that has already started its relationship preflight.
pub(crate) struct FriendChange {
    slot: std::sync::Weak<watch::Sender<FriendPoll>>,
    poll: FriendPoll,
}

impl FriendChange {
    pub(super) fn current(&self) -> bool {
        self.slot
            .upgrade()
            .is_some_and(|tx| *tx.borrow() == self.poll)
    }
}

impl Drop for FriendChange {
    fn drop(&mut self) {
        // Resume with a fresh read even on rejection, timeout or cancellation.
        if let Some(tx) = self.slot.upgrade() {
            tx.send_if_modified(|poll| {
                if *poll != self.poll {
                    return false;
                }
                poll.changing = false;
                true
            });
        }
    }
}

// Login associated with a live catalog. The optional item keys are only
// for display labels, never launch rights. Games require an exact library row.
struct CatalogItems {
    owner: String,
    generation: u64,
    login: std::sync::Weak<EpicGames>,
    expires: u64,
    keys: HashSet<String>,
}

#[derive(Default)]
pub struct Epic {
    pub generation: u64,
    pub(super) social_epoch: u64,
    pub id: String,
    pending_owner: String,
    legacy: bool,
    pub contacts: Vec<Contact>,
    pub social: super::epic_social::Roster,
    pub waiting: bool,
    window: Option<WebRequest>,
    pub busy: bool,
    pub error: Option<&'static str>,
    pub library: Option<Arc<Library>>,
    pub(crate) latest_catalog: Option<Instant>,
    pub(crate) pending_catalog: bool,
    catalog_items: Option<CatalogItems>,
    pub friends: bool,
    pub(crate) session: Option<Arc<EpicGames>>,
    // Only the same authenticated worker can bridge one automatic renewal.
    // A replacement login must never inherit an outstanding Play click.
    renewed_from: Option<std::sync::Weak<EpicGames>>,
    renewing_catalog: bool,
    // The signing identity and pending-delivery guard are per login. All
    // windows share them, even if a dialog closes just after submission.
    chat_sender: std::sync::OnceLock<super::epic_chat::Sender>,
    pub(super) wallet: Option<profiles::wallet::Request>,
    friend_refresh: Arc<watch::Sender<FriendPoll>>,
    refresh: Option<mpsc::Sender<()>>,
    stop: Option<oneshot::Sender<()>>,
}
impl Epic {
    pub(crate) fn chat_sender(&self) -> Option<super::epic_chat::Sender> {
        let session = self.session.as_ref()?;
        let sender = self
            .chat_sender
            .get_or_init(|| super::epic_chat::Sender::new(session));
        sender.matches(session).then(|| sender.clone())
    }
    pub(super) fn restoring(&self) -> bool {
        self.stop.is_some()
    }
    /// Only a new link accepts an arbitrary owner. Keep the requested owner
    /// separate from id during a browser challenge, including cancellation.
    fn bind_identity(&mut self, id: Option<String>) -> Result<bool, &'static str> {
        let id = id
            .filter(|id| profiles::epic_id(id))
            .ok_or("Epic Games не подтвердил аккаунт")?;
        if self.id.is_empty() {
            if !self.pending_owner.is_empty() && self.pending_owner != id {
                return Err("Получен другой аккаунт Epic Games");
            }
            self.pending_owner.clear();
            self.id = id;
            Ok(true)
        } else if self.id == id {
            Ok(false)
        } else {
            Err("Получен другой аккаунт Epic Games")
        }
    }

    pub fn refresh(&self) {
        if let Some(tx) = &self.refresh {
            let _ = tx.try_send(());
        }
    }

    fn accept_session(&mut self, session: Arc<EpicGames>) {
        self.renewed_from = self.session.as_ref().map(Arc::downgrade);
        self.renewing_catalog = self.renewed_from.is_some();
        self.session = Some(session);
        self.latest_catalog = None;
        self.pending_catalog = false;
        self.catalog_items = None;
    }

    pub(crate) fn renewed_from(&self, previous: &std::sync::Weak<EpicGames>) -> bool {
        self.renewed_from.as_ref().is_some_and(|p| p.ptr_eq(previous))
    }

    fn session_catalog(&self) -> Option<&CatalogItems> {
        let session = self.session.as_ref()?;
        self.catalog_items.as_ref().filter(|items| {
            items.generation == self.generation
                && items.owner == self.id
                && items.login.as_ptr() == Arc::as_ptr(session)
        })
    }

    pub(crate) fn can_wait_for_renewal(&self) -> bool {
        self.refresh.as_ref().is_some_and(|tx| !tx.is_closed())
            && (self.renewing_catalog && self.session.is_some()
                || self.session_catalog().is_some_and(|items| {
                    items.expires <= library::now().saturating_add(PLAY_RENEWAL_MARGIN_SECS)
                }))
    }

    // Called after the catalog and SDK owner have both been checked. Wake
    // only this slot's worker, which already owns the renewal and cancellation.
    pub(crate) fn renewal_pending(
        &self,
        expiry: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<bool, &'static str> {
        if self.renewing_catalog {
            return self.refresh.as_ref().filter(|tx| !tx.is_closed())
                .map(|_| true).ok_or("Сеанс Epic Games прерван");
        }
        if !needs_play_renewal(expiry) {
            return Ok(false);
        }
        match self.refresh.as_ref().map(|tx| tx.try_send(())) {
            Some(Ok(()) | Err(mpsc::error::TrySendError::Full(()))) => Ok(true),
            _ => Err("Сеанс истёк. Подключите аккаунт в настройках"),
        }
    }

    pub(super) fn refresh_friends(&self) {
        if self.session.is_some() {
            self.friend_refresh.send_if_modified(|poll| {
                if poll.changing {
                    return false;
                }
                poll.serial = poll.serial.wrapping_add(1);
                true
            });
        }
    }

    pub(crate) fn begin_friend_change(
        &mut self,
        peer: u64,
    ) -> Option<(Arc<EpicGames>, FriendChange)> {
        let change = self.begin_alias_change()?;
        self.social.forget(peer);
        self.contacts.retain(|p| p.id != peer);
        Some(change)
    }

    // Both changes invalidate stale polls. Renaming never removes a contact
    // or closes their chat while Epic is processing the request.
    pub(crate) fn begin_alias_change(&self) -> Option<(Arc<EpicGames>, FriendChange)> {
        let api = self.session.clone()?;
        let mut poll = *self.friend_refresh.borrow();
        if poll.changing {
            return None;
        }
        poll.serial = poll.serial.wrapping_add(1);
        poll.changing = true;
        self.friend_refresh.send_replace(poll);
        let change = FriendChange {
            slot: Arc::downgrade(&self.friend_refresh),
            poll,
        };
        Some((api, change))
    }

    fn publish_friends(
        &mut self,
        poll: FriendPoll,
        rows: Option<super::epic_social::Roster>,
    ) -> bool {
        if self.session.is_none()
            || self.id.is_empty()
            || poll.changing
            || poll != *self.friend_refresh.borrow()
        {
            return false;
        }
        self.friends = rows.is_some();
        self.social = rows.unwrap_or_default();
        self.contacts = self.social.contacts.clone();
        true
    }

    fn fail_session(&mut self, message: &'static str) {
        self.chat_sender.take();
        self.wallet = None;
        self.session = None;
        self.renewed_from = None;
        self.renewing_catalog = false;
        self.friend_refresh = Default::default();
        self.social = Default::default();
        self.contacts.clear();
        self.friends = false;
        self.latest_catalog = None;
        self.pending_catalog = false;
        self.catalog_items = None;
        self.busy = false;
        self.error = Some(message);
    }

    fn publish_catalog(
        &mut self,
        generation: u64,
        data: Arc<Library>,
        partial_metadata: bool,
        assets: &HashSet<String>,
    ) -> Option<bool> {
        if self.generation != generation
            || generation == 0
            || !profiles::epic_id(&self.id)
            || data.id != self.id
        {
            return None;
        }
        let session = self.session.as_ref()?;
        let user = session.user_details();
        if user.account_id.as_deref() != Some(self.id.as_str()) {
            return None;
        }
        // A successful inventory supplies every asset even when some titles
        // are missing. Rebuild display labels from this response alone so a
        // revoked DLC disappears even if the list of base games is unchanged.
        // The preliminary title-only snapshot supplies an empty set.
        self.catalog_items = user
            .expires_at
            .and_then(|date| u64::try_from(date.timestamp()).ok())
            .filter(|&expires| expires > library::now())
            .map(|expires| CatalogItems {
                owner: self.id.clone(),
                generation,
                login: Arc::downgrade(session),
                expires,
                keys: assets
                    .iter()
                    .filter_map(|app| crate::model::epic_item(app).map(str::to_owned))
                    .collect(),
            });
        let pending = std::mem::take(&mut self.pending_catalog);
        self.renewing_catalog = false;
        Some(self.publish_library(data, partial_metadata) || pending)
    }

    fn publish_initial(&mut self, generation: u64, data: Arc<Library>) -> bool {
        if self.library.is_some() || data.games.is_empty() {
            return false;
        }
        let error = self.error;
        if self
            .publish_catalog(generation, data, true, &HashSet::new())
            .is_none()
        {
            return false;
        }
        self.error = error;
        self.pending_catalog = true;
        true
    }

    pub(crate) fn grant_catalog_ready(&self) -> bool {
        self.session_catalog()
            .is_some_and(|items| items.expires > library::now())
            && self.library.as_ref().is_some_and(|lib| lib.id == self.id)
            && self
                .latest_catalog
                .is_some_and(|t| t.elapsed() < crate::install::UPDATE_INTERVAL)
    }

    /// False also covers unknown rights. Offer IDs and titles are never proof.
    pub(crate) fn has_catalog_items(&self, namespace: &str, item_ids: &[String]) -> bool {
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        };
        let (Some(items), Some(stamp)) = (&self.catalog_items, self.latest_catalog) else {
            return false;
        };
        !self.busy
            && !item_ids.is_empty()
            && valid(namespace)
            && self.grant_catalog_ready()
            && stamp.elapsed() < Duration::from_secs(600)
            && item_ids.iter().all(|key| match key.split_once(':') {
                Some((ns, id)) => ns == namespace && valid(id) && items.keys.contains(key),
                None => valid(key) && items.keys.contains(&format!("{namespace}:{key}")),
            })
    }

    fn publish_library(&mut self, data: Arc<Library>, partial: bool) -> bool {
        self.busy = false;
        // This stamp covers builds from the asset endpoint. The metadata
        // cache retries missing titles independently on the next refresh.
        self.latest_catalog = Some(Instant::now());
        if !matches!(self.error, Some(SESSION_ONLY | CLEANUP_FAILED)) {
            self.error = partial.then_some("Часть названий Epic Games пока недоступна");
        }
        if self.library.as_ref() == Some(&data) {
            return false;
        }
        self.library = Some(data);
        true
    }

    fn reset(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        *self = Self {
            generation: profiles::slot(),
            ..Default::default()
        };
    }
}
#[derive(Clone, Default, PartialEq)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub country: String,
    pub games: Vec<GameLicense>,
}
#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GameLicense {
    pub title: String,
    pub developer: String,
    pub app: String,
    #[serde(skip)]
    pub version: String,
    pub cover: String,
    pub hero: String,
    pub logo: String,
    pub icon: String,
}

fn checked_code(code: &str) -> Option<String> {
    (code.len() == 32 && code.bytes().all(|c| c.is_ascii_hexdigit())).then(|| code.to_owned())
}

fn redirect_code(bytes: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Redirect<'a> {
        #[serde(rename = "authorizationCode")]
        code: &'a str,
    }
    if bytes.len() > CODE_LIMIT || !bytes.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let data: Redirect = serde_json::from_slice(bytes).ok()?;
    checked_code(data.code)
}

fn auth_code(value: &str) -> Option<String> {
    if value.len() > CODE_LIMIT {
        return None;
    }
    let text = value.trim();
    checked_code(text).or_else(|| redirect_code(text.as_bytes()))
}
enum Login {
    Code(String),
    Saved(String, String),
}
enum Response {
    Authenticated(
        Option<(String, String)>,
        Arc<EpicGames>,
        oneshot::Sender<()>,
    ),
    Library(LibraryUpdate),
    Initial(Arc<Library>),
    Friends(FriendPoll, Option<super::epic_social::Roster>),
    Warning(&'static str),
    Failed(&'static str),
}

fn app_key(a: &EpicAsset) -> String {
    format!("{}:{}:{}", a.namespace, a.catalog_item_id, a.app_name)
}

fn asset_id(a: &EpicAsset) -> (&str, &str, &str) {
    (&a.namespace, &a.catalog_item_id, &a.app_name)
}

fn normalize_assets(assets: &mut Vec<EpicAsset>) {
    assets.retain(|a| {
        [a.namespace.as_str(), &a.catalog_item_id, &a.app_name]
            .into_iter()
            .all(crate::install::epic::valid_asset_part)
            // Unreal Marketplace uses a dedicated namespace. The artifact
            // name alone doesn't classify items in game namespaces.
            && a.namespace != "ue"
    });
    // Keep distinct artifacts but group catalog lookups without constructing
    // a formatted launch key for every comparison.
    assets.sort_unstable_by(|a, b| asset_id(a).cmp(&asset_id(b)));
    assets.dedup_by(|a, b| {
        if asset_id(a) != asset_id(b) {
            return false;
        }
        if a.build_version.trim() != b.build_version.trim() {
            // Conflicting records still prove ownership, not a specific build.
            b.build_version.clear();
        }
        true
    });
}
// Missing metadata is distinct from a confirmed add-on. In the first case
// keep the previous title only if this exact asset is still present.
#[derive(Clone)]
enum Listing {
    Game(GameLicense),
    Other,
    MissingMetadata { version: String },
}

fn listing(info: &AssetInfo) -> Option<Listing> {
    if info.main_game_item.is_some()
        || info.categories.iter().flatten().any(|c| {
            // Catalog categories are paths. A child such as addons/consumable
            // need not list its parent or supply mainGameItem separately.
            let root = c.path.split('/').next().unwrap_or_default();
            ["addons", "dlc", "mods", "assets", "plugins", "engines"]
                .iter()
                .any(|name| root.eq_ignore_ascii_case(name))
        })
    {
        return Some(Listing::Other);
    }
    let title = info.title.as_ref()?.trim();
    if title.is_empty() || title.len() > 256 {
        return None;
    }
    let picture = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| {
                info.key_images
                    .iter()
                    .flatten()
                    .find(|i| {
                        i.type_field.eq_ignore_ascii_case(k)
                            && i.url.scheme() == "https"
                            && i.url.username().is_empty()
                            && i.url.password().is_none()
                            && i.url.port().is_none()
                            && i.url.host_str().is_some_and(|host| {
                                host.ends_with(".epicgames.com")
                                    || host.ends_with(".unrealengine.com")
                                    || host.ends_with(".epicgamescdn.com")
                            })
                    })
                    .map(|i| i.url.to_string())
            })
            .unwrap_or_default()
    };
    Some(Listing::Game(GameLicense {
        title: title.into(),
        developer: info.developer.as_deref().unwrap_or_default().trim().into(),
        app: String::new(),
        version: String::new(),
        cover: picture(&["DieselGameBoxTall", "OfferImageTall", "Thumbnail"]),
        hero: picture(&[
            "DieselStoreFrontWide",
            "DieselGameBox",
            "OfferImageWide",
            "Featured",
        ]),
        logo: picture(&["ProductLogo", "DieselGameLogo", "Logo"]),
        icon: picture(crate::art::EPIC_ICON_TYPES),
    }))
}

type ItemKey = (String, String);
const BULK_SIZE: usize = 32;
const IN_FLIGHT: usize = 3;
// Multiple restored accounts share a single limit on catalog requests.
static CATALOG_REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);

async fn request_items(
    mut api: EpicGames,
    keys: Vec<ItemKey>,
    bulk: bool,
) -> Result<Vec<(ItemKey, AssetInfo)>, EpicAPIError> {
    if bulk {
        let query: Vec<_> = keys
            .iter()
            .map(|(ns, id)| (ns.as_str(), id.as_str()))
            .collect();
        let mut rows = api.try_bulk_catalog_items(&query).await?;
        Ok(keys
            .into_iter()
            .filter_map(|key| {
                let item = rows.get_mut(&key.0)?.remove(&key.1)?;
                Some((key, item))
            })
            .collect())
    } else {
        let key = keys.into_iter().next().ok_or(EpicAPIError::InvalidParams)?;
        let asset = EpicAsset {
            namespace: key.0.clone(),
            catalog_item_id: key.1.clone(),
            ..Default::default()
        };
        Ok(api
            .try_asset_info(&asset)
            .await?
            .map(|info| (key, info))
            .into_iter()
            .collect())
    }
}

fn catalog_unavailable(error: &EpicAPIError) -> bool {
    match error {
        EpicAPIError::HttpError { status, .. } => {
            matches!(status.as_u16(), 401 | 408 | 429 | 500..=599)
        }
        EpicAPIError::NetworkError(_) | EpicAPIError::InvalidCredentials | EpicAPIError::Server => {
            true
        }
        _ => false,
    }
}

#[derive(Default)]
struct Catalog {
    items: HashMap<ItemKey, Listing>,
    last: Option<Arc<Library>>,
}

struct LibraryUpdate {
    data: Arc<Library>,
    // The full asset list is independent of the optional catalog metadata.
    // Keep it only until the queue has rechecked this session's active jobs.
    assets: HashSet<String>,
    partial: bool,
}

// Only the latest successful assets response proves ownership. Missing metadata
// can reuse a previous title, but never a previous entitlement or a different SKU.
fn reconcile(
    mut data: Library,
    last: Option<&Library>,
    active: impl IntoIterator<Item = (String, Listing)>,
) -> LibraryUpdate {
    let mut previous: HashMap<&str, &GameLicense> = last
        .filter(|g| g.id == data.id)
        .into_iter()
        .flat_map(|g| &g.games)
        .map(|g| (g.app.as_str(), g))
        .collect();
    data.games.clear();
    let mut assets = HashSet::new();
    let mut partial = false;
    for (app, item) in active {
        match item {
            Listing::Game(game) => data.games.push(game),
            Listing::Other => {}
            Listing::MissingMetadata { version } => {
                partial = true;
                if let Some(game) = previous.remove(app.as_str()) {
                    let mut retained = game.clone();
                    // Reuse presentation metadata only. An unknown current
                    // build must never become an automatic update candidate.
                    retained.version = version;
                    data.games.push(retained);
                }
            }
        }
        assets.insert(app);
    }
    LibraryUpdate {
        data: Arc::new(data),
        assets,
        partial,
    }
}

impl Catalog {
    fn missing(&self, assets: &[EpicAsset]) -> Vec<ItemKey> {
        let mut keys: Vec<_> = assets
            .iter()
            .map(|a| (a.namespace.clone(), a.catalog_item_id.clone()))
            .collect();
        keys.dedup(); // normalize_assets orders every artifact of an item together.
        keys.retain(|key| !self.items.contains_key(key));
        keys
    }

    fn remember(&mut self, key: ItemKey, info: AssetInfo) {
        if info.namespace != key.0 || info.id != key.1 {
            return;
        }
        // Avoid retaining descriptions, nested DLC trees and release histories
        // for the lifetime of the account. Only listing fields are needed.
        if let Some(item) = listing(&info) {
            self.items.insert(key, item);
        }
    }

    async fn fetch<F>(&mut self, mut requests: impl Iterator<Item = F>) -> bool
    where
        F: std::future::Future<Output = Result<Vec<(ItemKey, AssetInfo)>, EpicAPIError>>
            + Send
            + 'static,
    {
        let mut work = tokio::task::JoinSet::new();
        let mut available = true;
        loop {
            while available && work.len() < IN_FLIGHT {
                let Some(request) = requests.next() else {
                    break;
                };
                work.spawn(async move {
                    let _permit = CATALOG_REQUESTS.acquire().await.ok()?;
                    tokio::time::timeout(Duration::from_secs(6), request)
                        .await
                        .ok()
                });
            }
            let Some(result) = work.join_next().await else {
                break;
            };
            match result {
                Ok(Some(Ok(rows))) => {
                    for (key, info) in rows {
                        self.remember(key, info);
                    }
                }
                // Drain requests already running, but do not turn a rate limit
                // or service outage into hundreds of single-item requests.
                Ok(Some(Err(error))) if catalog_unavailable(&error) => available = false,
                Ok(Some(Err(_))) => {}
                Ok(None) | Err(_) => available = false,
            }
        }
        available
    }

    fn merge(&self, data: Library, assets: &[EpicAsset]) -> LibraryUpdate {
        reconcile(
            data,
            self.last.as_deref(),
            assets.iter().map(|a| {
                let key = (a.namespace.clone(), a.catalog_item_id.clone());
                let app = app_key(a);
                let mut entry =
                    self.items
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| Listing::MissingMetadata {
                            version: a.build_version.trim().to_owned(),
                        });
                if let Listing::Game(game) = &mut entry {
                    game.app.clone_from(&app);
                    game.version = a.build_version.trim().to_owned();
                }
                (app, entry)
            }),
        )
    }

    async fn update(
        &mut self,
        api: &mut EpicGames,
        country: &mut String,
        refresh_country: bool,
        tx: &async_channel::Sender<Response>,
    ) -> Result<LibraryUpdate, &'static str> {
        let mut profile = api.clone();
        let details = async {
            if refresh_country {
                if let Ok(Ok(a)) =
                    tokio::time::timeout(Duration::from_secs(8), profile.try_account_details())
                        .await
                {
                    *country = a.country;
                }
            }
        };
        let ((), result) = tokio::join!(details, self.inventory(api, tx));
        let mut update = result?;
        Arc::make_mut(&mut update.data).country.clone_from(country);
        Ok(update)
    }

    async fn inventory(
        &mut self,
        api: &mut EpicGames,
        tx: &async_channel::Sender<Response>,
    ) -> Result<LibraryUpdate, &'static str> {
        let user = api.user_details();
        let mut assets =
            tokio::time::timeout(Duration::from_secs(25), api.try_list_assets(None, None))
                .await
                .map_err(|_| "Epic Games не ответил вовремя")?
                .map_err(|_| "Не удалось получить игры Epic Games")?;
        let id = user
            .account_id
            .ok_or("Epic Games не вернул идентификатор")?;
        normalize_assets(&mut assets);
        let data = Library {
            id,
            name: user.display_name.unwrap_or_else(|| "Epic Games".into()),
            ..Default::default()
        };
        // Finish the bulk pass first. A slow per-item fallback in the first
        // namespace must not delay every subsequent batch of 32 games.
        let missing = self.missing(&assets);
        if !missing.is_empty() {
            let bulk_result = tokio::time::timeout(Duration::from_secs(22), async {
                let bulk = missing
                    .chunks(BULK_SIZE)
                    .map(|batch| request_items(api.clone(), batch.to_vec(), true));
                let available = self.fetch(bulk).await;
                // Before falling back to slow per-item queries, only publish
                // games classified by this login's live bulk replies. No
                // cached title, add-on or other artifact can qualify here.
                if self.last.is_none() && !self.items.is_empty() {
                    let initial = self.merge(data.clone(), &assets);
                    if !initial.data.games.is_empty() {
                        let _ = tx.try_send(Response::Initial(initial.data.clone()));
                    }
                    // Keep the fast first display even when the profile request
                    // is still pending. A complete inventory needs no second merge.
                    if !initial.partial {
                        return Some(initial);
                    }
                }
                if available {
                    let remaining: Vec<_> = missing
                        .iter()
                        .filter(|key| !self.items.contains_key(*key))
                        .cloned()
                        .collect();
                    let requests = remaining
                        .into_iter()
                        .map(|key| request_items(api.clone(), vec![key], false));
                    self.fetch(requests).await;
                }
                None
            })
            .await;
            if let Ok(Some(update)) = bulk_result {
                return Ok(update);
            }
            if self.last.is_none() && missing.iter().any(|key| !self.items.contains_key(key)) {
                // A first partial response after restart may reuse display fields
                // only for this owner's freshly confirmed, exact asset keys.
                let owner = data.id.clone();
                self.last =
                    tokio::task::spawn_blocking(move || super::catalog::cached_epic(&owner))
                        .await
                        .ok()
                        .flatten()
                        .map(Arc::new);
            }
        }
        Ok(self.merge(data, &assets))
    }
}

fn expired(expiry: Option<chrono::DateTime<chrono::Utc>>) -> bool {
    expiry.is_some_and(|at| at <= chrono::Utc::now())
}

fn needs_play_renewal(expiry: Option<chrono::DateTime<chrono::Utc>>) -> bool {
    let margin = chrono::Duration::seconds(PLAY_RENEWAL_MARGIN_SECS as i64);
    expiry.is_some_and(|exp| exp <= chrono::Utc::now() + margin)
}

fn renewal_delay(user: &UserData, now: chrono::DateTime<chrono::Utc>) -> Option<Duration> {
    // expires_in may still describe the original grant after a session resume.
    let remaining = user.expires_at.map_or_else(
        || user.expires_in.unwrap_or(3600),
        |at| (at - now).num_seconds(),
    );
    if remaining <= 0 {
        return None;
    }
    // Keep the normal nine-minute margin within the SDK's ten-minute
    // renewal window. Short grants must not wait a full minute to renew.
    let floor = (remaining / 2).clamp(1, 60);
    Some(Duration::from_secs(
        (remaining - 540).clamp(floor, 86400) as u64,
    ))
}

fn renewal_retry(login: Option<&Login>, retries: usize) -> Option<Duration> {
    // Both Saved and a running worker use a refresh grant. Never replay a code.
    if matches!(login, Some(Login::Code(_))) {
        return None;
    }
    [2, 5, 15].get(retries).copied().map(Duration::from_secs)
}

fn transient_login_error(error: &EpicAPIError) -> bool {
    match error {
        // egs-api 0.9 handles HTTP 500 separately but tries to decode other
        // gateway replies as JSON, including HTML error pages and empty bodies.
        EpicAPIError::NetworkError(_)
        | EpicAPIError::Server
        | EpicAPIError::DeserializationError(_) => true,
        EpicAPIError::HttpError { status, .. } => {
            matches!(status.as_u16(), 408 | 429 | 500..=599)
        }
        _ => false,
    }
}

async fn worker(
    login: Login,
    mut rx: mpsc::Receiver<()>,
    mut friend_refresh: watch::Receiver<FriendPoll>,
    tx: async_channel::Sender<Response>,
) -> Result<(), &'static str> {
    use tokio::time::{timeout, timeout_at};
    const LOGIN_FAILED: &str = "Проверьте соединение и войдите в Epic Games ещё раз";
    const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
    let mut api = EpicGames::new();
    let mut permit = if matches!(login, Login::Saved(..)) {
        SIGN_IN.acquire().await.ok()
    } else {
        None
    };
    // A restore shares one time budget across all attempts, starting once
    // the initial sign-in slot is available.
    let mut restore_until = permit.as_ref().map(|_| tokio::time::Instant::now() + LOGIN_TIMEOUT);
    let mut pending = Some(login);
    let mut country = String::new();
    let mut cache = Catalog::default();
    let mut roster_cache = super::epic_social::Cache::default();
    let mut retry_secs = 30;
    let mut retries = 0;
    loop {
        let retry = renewal_retry(pending.as_ref(), retries);
        let until = restore_until.unwrap_or_else(|| tokio::time::Instant::now() + LOGIN_TIMEOUT);
        let result = timeout_at(until, async {
            match pending.take() {
                Some(Login::Code(code)) => api.try_auth_code(None, Some(code)).await,
                Some(Login::Saved(stamp, token)) => {
                    let mut saved = UserData::new();
                    saved.set_refresh_token(Some(token));
                    saved.refresh_expires_at = stamp.parse().ok();
                    api.set_user_details(saved);
                    api.try_login().await
                }
                None => api.try_login().await,
            }
        })
        .await;
        // Retry transient network timeouts and 5xx server failures with backoff
        // instead of permanently destroying a valid refresh token on a blip.
        let transient_failure = match &result {
            Err(_) => true,
            Ok(Err(error)) => transient_login_error(error),
            Ok(Ok(_)) => false,
        };
        if let Some(delay) = retry.filter(|_| transient_failure) {
            retries += 1;
            if let Some(deadline) = restore_until {
                // Let other saved accounts sign in during backoff.
                permit.take();
                permit = timeout_at(deadline, async {
                    tokio::time::sleep(delay).await;
                    SIGN_IN.acquire().await.ok()
                })
                .await
                .map_err(|_| LOGIN_FAILED)?;
            } else {
                tokio::time::sleep(delay).await;
            }
            continue;
        }
        if !matches!(result, Ok(Ok(true))) {
            return Err(LOGIN_FAILED);
        }
        retries = 0;
        restore_until = None;
        let user = api.user_details();
        let expiry = user.expires_at;
        let refresh_at = Instant::now()
            + renewal_delay(&user, chrono::Utc::now())
                .ok_or("Сеанс Epic Games истёк. Войдите ещё раз")?;
        permit.take();
        let saved = user
            .refresh_expires_at
            .as_ref()
            .zip(user.refresh_token())
            .map(|(stamp, token)| (stamp.to_rfc3339(), token.to_owned()));
        // Wait for the requested ID and slot to be checked before accessing
        // the account's catalog or contacts.
        let (ready, accepted) = oneshot::channel();
        let session = Arc::new(api.clone());
        if tx
            .send(Response::Authenticated(saved, session.clone(), ready))
            .await
            .is_err()
            || accepted.await.is_err()
        {
            return Ok(());
        }

        // The first catalog fetch below already covers any requests queued
        // while this slot's previous session was being renewed.
        let _ = rx.try_recv();
        let due = || Instant::now() >= refresh_at || expired(expiry);
        // Keep both polls under this worker's cancellation and token lifetime.
        // A friend action must not wait behind a catalog fetch or trigger one.
        let friends = async {
            loop {
                if due() {
                    return true;
                }
                let poll = *friend_refresh.borrow_and_update();
                if poll.changing {
                    if friend_refresh.changed().await.is_err() {
                        return false;
                    }
                    continue;
                }
                let rows = tokio::select! {
                    changed = friend_refresh.changed() => {
                        if changed.is_err() { return false; }
                        continue;
                    }
                    rows = super::epic_social::load(&session, &mut roster_cache) => rows,
                };
                if rows.is_none() {
                    roster_cache = Default::default();
                }
                if tx.send(Response::Friends(poll, rows)).await.is_err() {
                    return false;
                }
                if let Ok(Err(_)) =
                    timeout(Duration::from_secs(120), friend_refresh.changed()).await
                {
                    return false;
                }
            }
        };
        let catalog = async {
            let mut first = true;
            loop {
                if due() {
                    return true;
                }
                let result = timeout(
                    Duration::from_secs(55),
                    cache.update(&mut api, &mut country, first, &tx),
                )
                .await;
                first = false;
                let mut next = refresh_at;
                if matches!(&result, Ok(Ok(update)) if !update.partial) {
                    retry_secs = 30;
                } else {
                    next = next.min(Instant::now() + Duration::from_secs(retry_secs));
                    retry_secs = (retry_secs * 4).min(600);
                }
                let event = match result {
                    Ok(Ok(update)) => {
                        cache.last = Some(update.data.clone());
                        Response::Library(update)
                    }
                    Ok(Err(reason)) => Response::Warning(reason),
                    Err(_) => Response::Warning("Истекло время ожидания каталога Epic Games"),
                };
                if tx.send(event).await.is_err() {
                    return false;
                }
                let delay = next.saturating_duration_since(Instant::now());
                match timeout(delay, rx.recv()).await {
                    Ok(None) => return false,
                    // A Play request may wake a short grant before refresh_at.
                    // Renew once instead of fetching the expiring inventory twice.
                    Ok(Some(())) if needs_play_renewal(expiry) => return true,
                    _ => {}
                }
            }
        };
        let renew = tokio::select! {
            result = friends => result,
            result = catalog => result,
        };
        if !renew {
            return Ok(());
        }
    }
}

impl Launcher {
    fn finish_epic_link(&mut self, cx: &mut Cx) {
        if let Some(old) = self
            .rt
            .accounts
            .epic
            .iter()
            .find(|other| other.id == self.rt.egs.id)
            .map(|other| other.generation)
        {
            self.migrate_install_owner(old, self.rt.egs.generation);
        }
        let id = &self.rt.egs.id;
        self.rt.accounts.epic.retain(|other| other.id != *id);
        self.rt.accounts.invalidate_owners();
        if self.rt.selected_profile_key() != self.rt.profile_key {
            // Invalidate any outstanding scan of the previous profile before
            // accepting contacts. A catalog timeout may never yield Library.
            self.rt.revision += 1;
            self.sync_account(cx);
        }
    }

    fn resume_epic_after_failure(&mut self, reason: &'static str) {
        if self.rt.egs.id.is_empty() && !self.rt.accounts.epic.is_empty() {
            self.rt.egs = self.rt.accounts.epic.remove(0);
            self.sync_shop_audience();
            self.replace_contacts(Store::Epic, self.rt.egs.contacts.clone());
            self.notice(reason);
        }
    }

    pub fn begin_epic_login(&mut self, cx: &mut Cx) {
        self.begin_epic_for(String::new(), cx)
    }

    pub(super) fn prepare_epic_slot(&mut self) {
        if !self.rt.egs.id.is_empty() {
            self.rt
                .accounts
                .epic
                .insert(0, std::mem::take(&mut self.rt.egs));
        }
        self.rt.egs.reset();
        self.sync_shop_audience();
    }

    pub(super) fn begin_epic_for(&mut self, expected: String, cx: &mut Cx) {
        if self.demo || self.account_change_blocked() {
            return;
        }
        self.prepare_epic_slot();
        self.reset_epic_contacts();
        self.popup = D::None;
        self.editing = false;
        self.rt.egs.pending_owner = expected;
        self.rt.egs.waiting = true;
        let slot = self.rt.egs.generation;
        self.rt.login.epic(slot);
        let cancel = Arc::new(AtomicBool::new(false));
        self.rt.egs.window = Some(WebRequest(cancel.clone()));
        cx.notify();
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let parent = self.rt.window_handle;
        let (send, recv) = oneshot::channel();
        if std::thread::Builder::new()
            .name("dash-epic-login".into())
            .spawn(move || {
                let result = window::run(cancel, parent);
                let _ = send.send(result);
            })
            .is_err()
        {
            self.epic_web_result(slot, Err("Не удалось открыть окно Epic Games."), cx);
            return;
        }
        cx.spawn(async move |weak, cx| {
            let result = recv.await.unwrap_or(Err("Вход в Epic Games прерван."));
            let _ = weak.update(cx, |a, cx| a.epic_web_result(slot, result, cx));
        })
        .detach();
    }

    fn epic_web_result(
        &mut self,
        slot: u64,
        result: Result<Option<String>, &'static str>,
        cx: &mut Cx,
    ) {
        if self.rt.egs.generation != slot
            || !self.rt.login.embedded(slot)
            || !self.rt.egs.waiting
            || self.rt.egs.window.is_none()
            || !self.rt.egs.id.is_empty()
        {
            return;
        }
        self.rt.egs.window.take();
        match result {
            Ok(Some(code)) if code.len() == 32 && code.bytes().all(|b| b.is_ascii_hexdigit()) => {
                // A game may have started while the sign-in window was open.
                if self.account_change_blocked() {
                    self.rt.login.epic_error(slot, "Повторите вход после выхода из игры.");
                } else {
                    let expected = std::mem::take(&mut self.rt.egs.pending_owner);
                    self.login_epic(Login::Code(code), expected, cx);
                }
            }
            Ok(Some(_)) => self
                .rt
                .login
                .epic_error(slot, "Epic Games не подтвердил вход."),
            Ok(None) => self.rt.login.epic_error(slot, "Окно входа закрыто."),
            Err(reason) => self.rt.login.epic_error(slot, reason),
        }
        cx.notify();
    }

    pub(crate) fn external_epic_signin(&mut self, cx: &mut Cx) {
        if !self.rt.egs.waiting
            || !self.rt.egs.id.is_empty()
            || !self.rt.login.browser(self.rt.egs.generation)
        {
            return;
        }
        self.rt.egs.window.take();
        self.rt.egs.error = None;
        self.open_link(LOGIN.to_owned(), cx);
        cx.notify();
    }

    pub(crate) fn retry_epic_signin(&mut self, cx: &mut Cx) {
        if !self.rt.egs.waiting || !self.rt.egs.id.is_empty() {
            return;
        }
        // A blocked retry must leave the existing challenge bound to its owner.
        self.begin_epic_for(self.rt.egs.pending_owner.clone(), cx);
    }

    fn epic_exchange_failed(&mut self, reason: &'static str) {
        // Discard the spent code and invalidate all callbacks from its worker.
        // A new code must still confirm the original, explicitly chosen owner.
        let link = &mut self.rt.egs;
        let expected = std::mem::take(&mut link.pending_owner);
        link.reset();
        link.pending_owner = expected;
        link.waiting = true;
        self.rt.login.epic(link.generation);
        self.rt.login.epic_error(link.generation, reason);
    }

    pub fn paste_epic_code(&mut self, cx: &mut Cx) {
        if self.demo
            || !self.rt.egs.waiting
            || self.rt.egs.window.is_some()
            || self.account_change_blocked()
        {
            return;
        }
        if let Some(code) = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .and_then(|s| auth_code(&s))
        {
            let expected = std::mem::take(&mut self.rt.egs.pending_owner);
            self.login_epic(Login::Code(code), expected, cx);
        } else {
            self.rt.egs.error = Some("Скопируйте authorizationCode со страницы Epic Games");
        }
    }
    pub fn restore_epic(&mut self, cx: &mut Cx) {
        if !self.demo {
            if let Some((stamp, token)) = load_login(CREDENTIAL) {
                self.login_epic(Login::Saved(stamp, token), String::new(), cx)
            }
        }
    }
    pub(super) fn restore_epic_login(
        &mut self,
        (stamp, token): (String, String),
        id: String,
        cx: &mut Cx,
    ) {
        self.login_epic(Login::Saved(stamp, token), id, cx)
    }
    pub fn forget_epic(&mut self, cx: &mut Cx) {
        // Cancelling an unbound prompt must always stop its window or
        // exchange worker, even if a game started after the prompt opened.
        if !self.rt.egs.id.is_empty() && self.account_change_blocked() {
            return;
        }
        self.reset_epic_contacts();
        if !self.rt.egs.id.is_empty() {
            self.rt.cloud.invalidate(self.rt.egs.generation);
            self.stop_install_owner(self.rt.egs.generation);
            let removed = self.rt.accounts.forget(&self.rt.egs.id);
            let migrated = !self.rt.egs.legacy || delete_login(CREDENTIAL);
            if !removed || !migrated {
                self.notice("Не удалось полностью удалить данные входа Epic Games.");
            }
        }
        let linked = !self.rt.egs.id.is_empty() || !self.rt.accounts.epic.is_empty();
        self.rt.egs.reset();
        if !self.rt.accounts.epic.is_empty() {
            self.rt.egs = self.rt.accounts.epic.remove(0);
        }
        self.sync_shop_audience();
        if !self.rt.epic_live {
            self.replace_contacts(Store::Epic, self.rt.egs.contacts.clone());
        }
        if linked {
            self.rt.revision += 1;
            self.sync_account(cx);
        }
        cx.notify();
    }
    fn login_epic(&mut self, login: Login, id: String, cx: &mut Cx) {
        self.prepare_epic_slot();
        let link = &mut self.rt.egs;
        if matches!(login, Login::Code(_)) {
            self.rt.login.exchange(link.generation);
            link.pending_owner = id;
        } else {
            link.legacy = id.is_empty();
            link.id = id;
        }
        link.busy = true;
        let generation = link.generation;
        let (stop, mut cancelled) = oneshot::channel();
        link.stop = Some(stop);
        let (requests, rx) = mpsc::channel(1);
        link.refresh = Some(requests);
        let friend_refresh = link.friend_refresh.subscribe();
        let (tx, events) = async_channel::bounded(8);
        let Some(rt) = service() else {
            let reason = "Не удалось подключиться к Epic Games";
            if self.rt.login.exchanging(generation) {
                self.epic_exchange_failed(reason);
                cx.notify();
                return;
            }
            link.busy = false;
            link.error = Some(reason);
            self.rt.login.finish_epic(generation);
            self.resume_epic_after_failure(reason);
            return;
        };
        rt.spawn(async move {
            tokio::select! {
                _ = &mut cancelled => {},
                result = worker(login, rx, friend_refresh, tx.clone()) => {
                    if let Err(reason) = result {
                        let _ = tx.send(Response::Failed(reason)).await;
                    }
                }
            }
        });
        cx.spawn(async move |weak, cx| {
            while let Ok(event) = events.recv().await {
                if weak
                    .update(cx, |app, cx| {
                        // Do not infer a sole owner from the first account
                        // to reply while another account may own this title.
                        if matches!(event, Response::Initial(_)) && app.rt.all_epic()
                            .any(|e| e.generation != generation && (e.busy || !e.id.is_empty())) {
                            return;
                        }
                        let active = app.rt.egs.generation == generation;
                        let exchange = active && app.rt.login.exchanging(generation);
                        if exchange && matches!(event, Response::Authenticated(..))
                            && app.account_change_blocked()
                        {
                            app.epic_exchange_failed("Повторите вход после выхода из игры.");
                            cx.notify();
                            return;
                        }
                        let state = if active {
                            &mut app.rt.egs
                        } else if let Some(s) = app
                            .rt
                            .accounts
                            .epic
                            .iter_mut()
                            .find(|s| s.generation == generation)
                        {
                            s
                        } else {
                            return;
                        };
                        match event {
                            Response::Authenticated(saved, api, ready) => {
                                app.rt.cloud.invalidate(generation);
                                let owner = api.user_details().account_id.clone();
                                let first = match state.bind_identity(owner) {
                                    Ok(first) => first,
                                    Err(reason) if exchange => {
                                        app.epic_exchange_failed(reason);
                                        cx.notify();
                                        return;
                                    }
                                    Err(reason) => {
                                        let expected = std::mem::take(&mut state.id);
                                        let had_library = state.library.is_some();
                                        state.reset();
                                        state.id = expected;
                                        state.error = Some(reason);
                                        if active {
                                            app.reset_epic_contacts();
                                            app.resume_epic_after_failure(reason);
                                        }
                                        if had_library || app.rt.boot.active() {
                                            app.rt.revision += 1;
                                            app.sync_account(cx);
                                        }
                                        cx.notify();
                                        return;
                                    }
                                };
                                app.rt.login.finish_epic(generation);
                                let id = state.id.clone();
                                state.chat_sender.take();
                                state.wallet = None;
                                if active { app.rt.wishlist.detach_epic(); }
                                state.accept_session(api);
                                state.social_epoch = super::profiles::slot();
                                let book = &mut app.rt.accounts.book;
                                state.error = persist_login(
                                    &id,
                                    saved
                                        .as_ref()
                                        .map(|(stamp, token)| (stamp.as_str(), token.as_str())),
                                    || book.remember_epic(&id, active),
                                    &mut state.legacy,
                                    CREDENTIAL,
                                );
                                if first && active {
                                    app.finish_epic_link(cx);
                                }
                                let _ = ready.send(());
                            }
                            Response::Initial(data) => {
                                if state.publish_initial(generation, data) {
                                    app.rt.accounts.invalidate_owners();
                                }
                            }
                            Response::Library(LibraryUpdate { data, partial, assets }) => {
                                let Some(changed) = state.publish_catalog(generation, data.clone(), partial, &assets) else {
                                    return;
                                };
                                if changed {
                                    super::catalog::save_epic(data);
                                }
                                if app.rt.installs.recheck_epic(generation, &assets) {
                                    app.rt.transfer_msg = "Загрузка на паузе. Epic Games больше не подтверждает лицензию на игру".into();
                                }
                                if changed {
                                    app.rt.revision += 1;
                                    app.sync_account(cx);
                                }
                            }
                            Response::Friends(poll, rows) => {
                                // The UI can receive an already-queued snapshot after a change.
                                if !state.publish_friends(poll, rows) {
                                    return;
                                }
                                if active && !app.rt.epic_live {
                                    let contacts = state.contacts.clone();
                                    app.replace_contacts(Store::Epic, contacts);
                                    app.sync_epic_notifications(cx);
                                }
                            }
                            Response::Failed(msg) if exchange => app.epic_exchange_failed(msg),
                            Response::Failed(msg) => {
                                app.rt.login.finish_epic(generation);
                                app.rt.cloud.invalidate(generation);
                                let failed_restore = !state.id.is_empty() && state.library.is_none();
                                state.fail_session(msg);
                                if active {
                                    app.reset_epic_contacts();
                                    app.resume_epic_after_failure(msg);
                                    app.sync_shop_audience();
                                }
                                if failed_restore {
                                    app.catalog_unavailable(cx);
                                }
                            }
                            Response::Warning(msg) => {
                                state.busy = false;
                                state.renewing_catalog = false;
                                state.latest_catalog = None;
                                state.pending_catalog = false;
                                state.catalog_items = None;
                                state.error = Some(msg);
                                if state.library.is_none() {
                                    app.catalog_unavailable(cx);
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{auth_code, Epic};
    use crate::{library, Launcher, D};
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    fn catalog_account() -> (Epic, super::Arc<super::Library>) {
        let id = format!("{:032x}", 19);
        let mut user = super::UserData::new();
        user.account_id = Some(id.clone());
        user.expires_at = chrono::DateTime::from_timestamp(library::now() as i64 + 3600, 0);
        let mut api = super::EpicGames::new();
        api.set_user_details(user);
        let state = Epic {
            id: id.clone(),
            generation: 19,
            session: Some(super::Arc::new(api)),
            ..Default::default()
        };
        (
            state,
            super::Arc::new(super::Library {
                id,
                ..Default::default()
            }),
        )
    }

    #[test]
    fn initial_epic_results_unlock_only_live_classified_games() {
        use super::{AssetInfo, Catalog, EpicAsset, HashSet};
        let (mut link, library) = catalog_account();
        let mut catalog = Catalog::default();
        let assets = ["base", "unknown"].map(|item| EpicAsset {
            namespace: "ns".into(),
            catalog_item_id: item.into(),
            app_name: "live".into(),
            ..Default::default()
        });
        link.busy = true;
        assert!(!link.publish_initial(19, catalog.merge((*library).clone(), &assets).data));
        catalog.remember(
            ("ns".into(), "base".into()),
            AssetInfo {
                id: "base".into(),
                namespace: "ns".into(),
                title: Some("Game".into()),
                ..Default::default()
            },
        );
        let data = catalog.merge((*library).clone(), &assets).data;
        assert_eq!(data.games.len(), 1);
        assert_eq!(data.games[0].app, "ns:base:live");
        assert!(!link.publish_initial(20, data.clone()));
        assert!(!link.grant_catalog_ready());
        assert!(link.publish_initial(19, data.clone()));
        assert!(link.grant_catalog_ready() && link.pending_catalog && !link.busy);
        assert!(link.error.is_none());
        assert!(!link.has_catalog_items("ns", &["base".into()]));
        assert_eq!(
            link.publish_catalog(19, data, true, &HashSet::new()),
            Some(true)
        );
        assert!(!link.pending_catalog && link.grant_catalog_ready());
        link.latest_catalog = Instant::now().checked_sub(crate::install::UPDATE_INTERVAL);
        assert!(!link.grant_catalog_ready());
        link.latest_catalog = Some(Instant::now());
        link.session = catalog_account().0.session;
        assert!(!link.grant_catalog_ready());
    }

    #[test]
    fn add_on_labels_require_all_exact_items_and_track_removed_assets_without_new_titles() {
        let (mut link, library) = catalog_account();
        let mut assets = super::HashSet::from([
            "ns:a:game".to_owned(),
            "ns:b:expansion".into(),
            "other:c:bonus".into(),
        ]);
        let bundle = ["a".to_owned(), "b".into()];
        assert_eq!(
            link.publish_catalog(19, library.clone(), false, &assets),
            Some(true)
        );
        assert!(link.has_catalog_items("ns", &bundle));
        assert!(link.has_catalog_items("ns", &["ns:a".into(), "ns:b".into()]));
        assert!(!link.has_catalog_items("ns", &[]));
        for id in ["", "c", "ns:b:expansion", "other:c", "game", "A", " b"] {
            assert!(!link.has_catalog_items("ns", &["a".into(), id.into()]));
        }
        assert!(!link.has_catalog_items("other", &bundle));
        assets.remove("ns:b:expansion");
        assert_eq!(
            link.publish_catalog(19, library.clone(), false, &assets),
            Some(false)
        );
        assert!(!link.has_catalog_items("ns", &bundle));
        assert!(link.has_catalog_items("ns", &bundle[..1]));
        assert_eq!(
            link.publish_catalog(19, library, true, &assets),
            Some(false)
        );
        assert!(link.has_catalog_items("ns", &bundle[..1]));
        assert!(!link.has_catalog_items("ns", &bundle));
    }

    #[test]
    fn add_on_labels_follow_live_assets_even_when_catalog_titles_are_missing() {
        use super::{reconcile, Listing};
        let (mut link, library) = catalog_account();
        let addon = ["expansion".to_owned()];
        let missing = || {
            (
                "ns:other:game".to_owned(),
                Listing::MissingMetadata {
                    version: String::new(),
                },
            )
        };
        let current = reconcile(
            (*library).clone(),
            None,
            [missing(), ("ns:expansion:dlc".into(), Listing::Other)],
        );
        assert!(current.partial && current.data.games.is_empty());
        assert_eq!(
            link.publish_catalog(19, current.data.clone(), current.partial, &current.assets),
            Some(true)
        );
        assert!(link.has_catalog_items("ns", &addon));
        assert!(!link.has_catalog_items("other", &addon));
        assert!(link.error.is_some());
        assert!(link.library.as_ref().unwrap().games.is_empty());

        let revoked = reconcile((*library).clone(), Some(&current.data), [missing()]);
        assert!(revoked.partial);
        assert_eq!(
            link.publish_catalog(19, revoked.data, revoked.partial, &revoked.assets),
            Some(false)
        );
        assert!(!link.has_catalog_items("ns", &addon));
    }

    #[test]
    fn add_on_labels_do_not_cross_owners_sessions_or_expiry() {
        let (mut link, library) = catalog_account();
        let assets = super::HashSet::from(["ns:a:game".into()]);
        let visible = |link: &Epic| link.has_catalog_items("ns", &["a".into()]);
        link.library = Some(library.clone());
        assert!(!visible(&link));
        assert_eq!(
            link.publish_catalog(20, library.clone(), false, &assets),
            None
        );
        assert_eq!(
            link.publish_catalog(19, library.clone(), false, &assets),
            Some(false)
        );
        assert!(visible(&link));
        link.generation += 1;
        assert!(!visible(&link));
        link.generation -= 1;
        link.id = format!("{:032x}", 20);
        assert!(!visible(&link));
        assert_eq!(
            link.publish_catalog(19, library.clone(), false, &assets),
            None
        );
        link.id = library.id.clone();
        link.session = catalog_account().0.session;
        assert!(!visible(&link));
        link.publish_catalog(19, library.clone(), true, &assets)
            .unwrap();
        assert!(visible(&link));
        link.latest_catalog = Some(Instant::now() - super::Duration::from_secs(601));
        assert!(!visible(&link));
        link.latest_catalog = Some(Instant::now());
        link.catalog_items.as_mut().unwrap().expires = library::now();
        assert!(!visible(&link));
        link.publish_catalog(19, library, false, &assets).unwrap();
        link.fail_session("unavailable");
        assert!(!visible(&link) && link.catalog_items.is_none());
    }

    #[gpui::test]
    fn epic_profile_changes_before_catalog_and_only_on_new_identity(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |app, cx| {
            assert!(app.demo);
            let a = format!("{:032x}", 17);
            let b = format!("{:032x}", 29);
            let mut old = Epic::default();
            assert_eq!(old.bind_identity(Some(a.clone())), Ok(true));
            app.rt.accounts.epic.push(old);
            app.rt.profile_key = library::epic_profile_key(&a);
            app.rt.egs.busy = true;
            app.popup = D::Notice;
            assert!(app.refresh_ticket().is_none());
            assert_eq!(app.rt.selected_profile_key(), app.rt.profile_key);

            let revision = app.rt.revision;
            assert_eq!(app.rt.egs.bind_identity(Some(b.clone())), Ok(true));
            app.finish_epic_link(cx);
            assert_eq!(app.rt.revision, revision + 1);
            assert_eq!(app.rt.selected_profile_key(), library::epic_profile_key(&b));
            assert_ne!(app.rt.profile_key, app.rt.selected_profile_key());
            assert!(app.rt.egs.library.is_none());
            assert_eq!(app.rt.snapshots().1[0].id, b);

            assert_eq!(app.rt.egs.bind_identity(Some(b.clone())), Ok(false));
            assert!(app.rt.egs.bind_identity(Some(a)).is_err());
            assert!(app.rt.egs.bind_identity(None).is_err());
            assert_eq!(app.rt.egs.id, b);
            assert_eq!(app.rt.revision, revision + 1);
        });
    }

    #[gpui::test]
    fn failed_epic_addition_keeps_previous_profile(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |app, _| {
            let mut previous = Epic::default();
            previous.reset();
            previous.id = format!("{:032x}", 17);
            let slot = previous.generation;
            app.rt.profile_key = library::epic_profile_key(&previous.id);
            app.rt.accounts.epic.push(previous);
            assert!(app.rt.egs.bind_identity(Some("invalid".into())).is_err());
            app.resume_epic_after_failure("Вход не выполнен");
            assert_eq!(app.rt.egs.generation, slot);
            assert!(app.rt.accounts.epic.is_empty());
            assert_eq!(app.rt.profile_key, app.rt.selected_profile_key());
        });
    }

    #[test]
    fn failed_session_clears_contacts_and_links_but_keeps_library() {
        let mut link = Epic::default();
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        link.id = owner.clone();
        link.session = Some(super::Arc::new(super::EpicGames::new()));
        link.library = Some(super::Arc::new(super::Library::default()));
        link.contacts = roster.contacts.clone();
        link.social = roster;
        link.friends = true;
        let peer = link.contacts[0].id;
        assert!(link.social.profile(&owner, peer).is_some());

        link.fail_session("Войдите ещё раз");
        assert!(link.session.is_none());
        assert!(link.contacts.is_empty() && !link.friends);
        assert!(link.social.friend(peer).is_none());
        assert!(link.social.profile(&owner, peer).is_none());
        assert_eq!(link.id, owner);
        assert!(link.library.is_some());
    }

    #[test]
    fn epic_renewal_uses_absolute_expiry_and_handles_short_grants() {
        let now = chrono::Utc::now();
        let mut user = super::UserData::new();
        user.expires_in = Some(3600);
        for (remaining, expected) in [(1800, 1260), (600, 60), (40, 20)] {
            user.expires_at = Some(now + chrono::Duration::seconds(remaining));
            assert_eq!(
                super::renewal_delay(&user, now),
                Some(super::Duration::from_secs(expected))
            );
        }
        user.expires_at = Some(now);
        assert!(super::renewal_delay(&user, now).is_none());
        user.expires_at = None;
        assert_eq!(
            super::renewal_delay(&user, now),
            Some(super::Duration::from_secs(3060))
        );
        user.expires_in = Some(i64::MIN);
        assert!(super::renewal_delay(&user, now).is_none());
    }

    #[test]
    fn play_wakeup_renews_a_short_grant_before_its_regular_timer() {
        let (mut owner, mut rx) = Epic::test_play_owner(11, "ns:base:live", false);
        for (seconds, renew) in [(3600, false), (60, true)] {
            owner.test_play_login(seconds);
            owner.test_play_catalog("ns:base:live");
            let user = owner.session.as_ref().unwrap().user_details();
            assert!(
                super::renewal_delay(&user, chrono::Utc::now()).unwrap() > super::Duration::ZERO
            );
            assert_eq!(owner.renewal_pending(user.expires_at), Ok(renew));
            assert_eq!(rx.try_recv().is_ok(), renew);
            assert_eq!(super::needs_play_renewal(user.expires_at), renew);
        }
    }

    #[test]
    fn epic_login_retries_gateway_failures_but_not_rejected_credentials() {
        use super::{transient_login_error, EpicAPIError};
        for (code, transient) in [
            ("400", false),
            ("401", false),
            ("403", false),
            ("408", true),
            ("429", true),
            ("502", true),
            ("503", true),
        ] {
            let error = EpicAPIError::HttpError {
                status: code.parse().unwrap(),
                body: String::new(),
            };
            assert_eq!(transient_login_error(&error), transient);
        }
        assert!(transient_login_error(&EpicAPIError::Server));
        assert!(transient_login_error(&EpicAPIError::DeserializationError(
            String::new()
        )));
        assert!(!transient_login_error(&EpicAPIError::InvalidCredentials));
        assert!(!transient_login_error(&EpicAPIError::APIError(String::new())));
    }

    #[test]
    fn epic_renewal_retries_saved_and_active_sessions_but_never_a_code() {
        let code = super::Login::Code(String::new());
        let saved = super::Login::Saved(String::new(), String::new());
        assert_eq!(super::renewal_retry(Some(&code), 0), None);
        for login in [Some(&saved), None] {
            for (attempt, delay) in [2, 5, 15].into_iter().enumerate() {
                assert_eq!(
                    super::renewal_retry(login, attempt),
                    Some(super::Duration::from_secs(delay))
                );
            }
            assert_eq!(super::renewal_retry(login, 3), None);
        }
    }

    impl Epic {
        pub(crate) fn test_play_login(&mut self, seconds: i64) {
            let mut user = super::UserData::new();
            user.account_id = Some(self.id.clone());
            user.expires_at = Some(chrono::Utc::now() + chrono::Duration::seconds(seconds));
            let mut api = super::EpicGames::new();
            api.set_user_details(user);
            self.accept_session(super::Arc::new(api));
        }

        pub(crate) fn test_play_catalog(&mut self, app: &str) {
            let data = super::Arc::new(super::Library {
                id: self.id.clone(),
                games: vec![super::GameLicense {
                    app: app.into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
            self.publish_catalog(self.generation, data, false, &Default::default()).unwrap();
        }

        pub(crate) fn test_play_owner(
            slot: u64,
            app: &str,
            expired: bool,
        ) -> (Epic, super::mpsc::Receiver<()>) {
            let (tx, rx) = super::mpsc::channel(1);
            let mut account = Epic {
                generation: slot,
                id: format!("{slot:032x}"),
                refresh: Some(tx),
                ..Default::default()
            };
            account.test_play_login(3600);
            account.test_play_catalog(app);
            if expired {
                // Simulate the passage of time without sleeping or using a real login.
                let mut items = account.catalog_items.take().unwrap();
                let api = super::Arc::make_mut(account.session.as_mut().unwrap());
                let mut user = api.user_details();
                user.expires_at = Some(chrono::Utc::now() - chrono::Duration::seconds(1));
                api.set_user_details(user);
                items.expires = library::now() - 1;
                items.login = super::Arc::downgrade(account.session.as_ref().unwrap());
                account.catalog_items = Some(items);
            }
            (account, rx)
        }
    }

    #[gpui::test]
    fn expired_epic_launch_wakes_only_the_verified_owner_after_slot_swap(cx: &mut TestAppContext) {
        use crate::model::Target;
        const APP: &str = "sandbox:catalog:artifact";
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let target = Target::Epic(APP.into());
            let (first, mut requested) = Epic::test_play_owner(11, APP, true);
            let (second, other) = Epic::test_play_owner(12, APP, true);
            let previous = first.session.clone().unwrap();
            a.rt.egs = first;
            a.rt.accounts.epic = vec![second];
            a.rt.accounts.invalidate_owners();
            for _ in 0..2 {
                assert!(a.epic_game_session(&target, Some(11), None).is_err());
                std::mem::swap(&mut a.rt.egs, &mut a.rt.accounts.epic[0]);
            }
            assert!(requested.try_recv().is_ok());
            assert!(requested.is_empty() && other.is_empty());

            a.rt.egs.session = a.rt.accounts.epic[0].session.clone();
            assert!(a.epic_game_session(&target, Some(11), None).is_err());
            assert!(requested.is_empty() && other.is_empty());
            a.rt.egs.session = Some(previous.clone());
            a.rt.egs.test_play_login(3600);
            a.rt.egs.test_play_catalog(APP);
            assert!(a.epic_game_session(&target, Some(11), Some(&previous)).is_err());
            assert!(a.epic_game_session(&target, Some(11), None).is_ok());
            assert!(requested.is_empty() && other.is_empty());
        });
    }

    #[test]
    fn friend_refresh_follows_the_original_slot_and_skips_catalog() {
        let mut active = Epic::default();
        let mut other = Epic::default();
        let (catalog, rx) = super::mpsc::channel(1);
        active.refresh = Some(catalog);
        active.session = Some(super::Arc::new(super::EpicGames::new()));
        let mut refresh = active.friend_refresh.subscribe();
        let idle = other.friend_refresh.subscribe();
        let (_, change) = active.begin_friend_change(1).unwrap();
        assert!(refresh.borrow_and_update().changing);
        std::mem::swap(&mut active, &mut other);
        assert!(change.current());
        drop(change);
        assert!(refresh.has_changed().unwrap());
        assert!(!refresh.borrow().changing);
        assert!(!idle.has_changed().unwrap());
        assert!(rx.is_empty());
    }

    #[test]
    fn manual_refresh_only_polls_active_friends_and_licenses_do_not_poll_them() {
        let mut runtime = crate::runtime::Runtime::default();
        let api = super::Arc::new(super::EpicGames::new());
        runtime.egs.session = Some(api.clone());
        let (catalog, mut rx) = super::mpsc::channel(1);
        runtime.egs.refresh = Some(catalog);
        let mut other = Epic::default();
        other.session = Some(api);
        let mut first = runtime.egs.friend_refresh.subscribe();
        let second = other.friend_refresh.subscribe();
        runtime.accounts.epic.push(other);

        runtime.refresh_linked(false);
        assert!(rx.try_recv().is_ok());
        assert!(!first.has_changed().unwrap() && !second.has_changed().unwrap());
        runtime.refresh_linked(true);
        assert!(first.has_changed().unwrap() && !second.has_changed().unwrap());
        first.borrow_and_update();
        std::mem::swap(&mut runtime.egs, &mut runtime.accounts.epic[0]);
        runtime.refresh_linked(true);
        assert!(!first.has_changed().unwrap() && second.has_changed().unwrap());
    }

    #[test]
    fn nickname_change_keeps_friend_available_but_excludes_stale_polls() {
        let mut link = Epic::default();
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        link.id = owner.clone();
        link.session = Some(super::Arc::new(super::EpicGames::new()));
        let peer = roster.contacts[0].id;
        let old = *link.friend_refresh.borrow();
        assert!(link.publish_friends(old, Some(roster)));
        let (_, change) = link.begin_alias_change().unwrap();
        assert!(change.current());
        assert!(link.begin_friend_change(peer).is_none());
        assert!(!link.publish_friends(old, None));
        assert_eq!(link.contacts[0].id, peer);
        assert_eq!(link.social.alias(&owner, peer), Some("Мира"));
        drop(change);
        assert!(!link.publish_friends(old, None));
        let (_, change) = link.begin_alias_change().unwrap();
        drop(link);
        assert!(!change.current());
    }

    #[test]
    fn failed_relationship_read_and_late_poll_cannot_republish_old_links() {
        let mut link = Epic::default();
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        link.id = owner.clone();
        link.session = Some(super::Arc::new(super::EpicGames::new()));
        let peer = roster.contacts[0].id;
        let old = *link.friend_refresh.borrow();
        assert!(link.publish_friends(old, Some(roster.clone())));
        assert!(link.social.profile(&owner, peer).is_some());
        let (_, change) = link.begin_friend_change(peer).unwrap();
        assert!(link.social.profile(&owner, peer).is_none());
        assert!(!link.publish_friends(old, Some(roster.clone())));
        link.refresh_friends();
        assert!(change.current());
        drop(change);
        assert!(!link.publish_friends(old, Some(roster.clone())));
        let current = *link.friend_refresh.borrow();
        assert!(link.publish_friends(current, None));
        assert!(!link.friends && link.contacts.is_empty());
        assert!(link.session.is_some());
        assert!(link.publish_friends(current, Some(roster)));
        assert!(link.friends && !link.contacts.is_empty());
        assert!(link.publish_friends(current, None));
        assert!(link.social.profile(&owner, peer).is_none());
    }

    #[test]
    fn losing_the_original_slot_cancels_the_write_preflight() {
        for logout in [true, false] {
            let mut link = Epic::default();
            link.session = Some(super::Arc::new(super::EpicGames::new()));
            let (_, change) = link.begin_friend_change(1).unwrap();
            assert!(change.current());
            if logout {
                link.reset();
            } else {
                link.fail_session("Войдите ещё раз");
            }
            assert!(!change.current());
            let replacement = link.friend_refresh.subscribe();
            drop(change);
            assert!(!replacement.has_changed().unwrap());
        }
    }

    #[test]
    fn browser_reauthorization_preserves_requested_account_until_confirmation() {
        let a = format!("{:032x}", 17);
        let b = format!("{:032x}", 29);
        let mut link = Epic::default();
        link.pending_owner = a.clone();
        assert!(link.bind_identity(Some(b.clone())).is_err());
        assert!(link.id.is_empty());
        assert_eq!(link.pending_owner, a);
        assert_eq!(link.bind_identity(Some(a.clone())), Ok(true));
        assert!(link.pending_owner.is_empty());
        assert!(link.bind_identity(Some(b.clone())).is_err());
        assert_eq!(link.id, a);
        link.reset();
        assert_eq!(link.bind_identity(Some(b)), Ok(true));
    }

    #[test]
    fn partial_catalog_preserves_only_still_owned_matching_assets() {
        use super::{reconcile, GameLicense, Library, Listing};
        let game = |app: &str| GameLicense {
            app: app.into(),
            ..Default::default()
        };
        let last = Library {
            id: "a".into(),
            games: vec![game("s:1:x"), game("s:2:y"), game("s:3:z")],
            ..Default::default()
        };
        let assets = || {
            [
                ("s:4:b".into(), Listing::Game(game("s:4:b"))),
                (
                    "s:2:y".into(),
                    Listing::MissingMetadata {
                        version: "fresh-build".into(),
                    },
                ),
                ("s:3:z".into(), Listing::Other),
                (
                    "s:1:other".into(),
                    Listing::MissingMetadata {
                        version: String::new(),
                    },
                ),
            ]
        };
        let account = |id: &str| Library {
            id: id.into(),
            ..Default::default()
        };
        let update = reconcile(account("a"), Some(&last), assets());
        assert!(update.partial);
        assert_eq!(update.data.games[1].version, "fresh-build");
        assert_eq!(
            update
                .data
                .games
                .iter()
                .map(|g| g.app.as_str())
                .collect::<Vec<_>>(),
            ["s:4:b", "s:2:y"]
        );
        // Missing metadata for other items cannot protect a revoked SKU.
        assert!(!update.assets.contains("s:1:x"));
        assert!(update.assets.contains("s:1:other"));
        assert!(update.assets.contains("s:2:y"));
        assert!(update.assets.contains("s:3:z"));
        assert_eq!(update.assets.len(), 4);
        let other = reconcile(account("b"), Some(&last), assets());
        assert_eq!(other.data.games.len(), 1);
        assert_eq!(other.data.games[0].app, "s:4:b");
        let empty = reconcile(account("a"), Some(&last), []);
        assert!(empty.data.games.is_empty() && empty.assets.is_empty() && !empty.partial);
    }

    #[test]
    fn invalid_metadata_keeps_the_exact_epic_asset_and_last_known_title() {
        use super::{app_key, AssetInfo, Catalog, EpicAsset, GameLicense, Library};
        let asset = EpicAsset {
            namespace: "studio".into(),
            catalog_item_id: "base".into(),
            app_name: "artifact".into(),
            ..Default::default()
        };
        let key = app_key(&asset);
        let previous = Library {
            id: "owner".into(),
            games: vec![GameLicense {
                app: key.clone(),
                title: "Game".into(),
                version: "obsolete-build".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        for title in [None, Some("  ".into()), Some("x".repeat(257))] {
            let metadata = AssetInfo {
                namespace: asset.namespace.clone(),
                id: asset.catalog_item_id.clone(),
                title,
                ..Default::default()
            };
            let mut catalog = Catalog {
                last: Some(previous.clone().into()),
                ..Default::default()
            };
            let item_key = (asset.namespace.clone(), asset.catalog_item_id.clone());
            catalog.remember(item_key.clone(), metadata);
            let update = catalog.merge(
                Library {
                    id: previous.id.clone(),
                    ..Default::default()
                },
                std::slice::from_ref(&asset),
            );
            assert!(update.partial);
            assert!(!catalog.items.contains_key(&item_key));
            assert!(update.assets.contains("studio:base:artifact"));
            assert_eq!(update.data.games[0].title, "Game");
            assert!(update.data.games[0].version.is_empty());
        }
    }

    #[test]
    fn fresh_asset_builds_are_available_while_metadata_is_retried() {
        use super::{app_key, AssetInfo, Catalog, EpicAsset, GameLicense, Library};
        let account = || Library {
            id: "owner".into(),
            ..Default::default()
        };
        let mut state = Epic::default();
        let mut asset = EpicAsset {
            namespace: "studio".into(),
            catalog_item_id: "base".into(),
            app_name: "artifact".into(),
            build_version: "v2".into(),
            ..Default::default()
        };
        let mut catalog = Catalog::default();
        catalog.last = Some(
            Library {
                games: vec![GameLicense {
                    app: app_key(&asset),
                    title: "Game".into(),
                    version: "v1".into(),
                    ..Default::default()
                }],
                ..account()
            }
            .into(),
        );
        let update = catalog.merge(account(), std::slice::from_ref(&asset));
        assert!(update.partial);
        assert!(state.publish_library(update.data, update.partial));
        assert!(state.latest_catalog.is_some() && state.error.is_some());
        assert_eq!(state.library.as_ref().unwrap().games[0].version, "v2");
        catalog.last = state.library.clone();
        asset.build_version = "  ".into();
        let missing = catalog.merge(account(), std::slice::from_ref(&asset));
        assert!(state.publish_library(missing.data, missing.partial));
        assert!(state.library.as_ref().unwrap().games[0].version.is_empty());
        catalog.last = state.library.clone();
        catalog.remember(
            (asset.namespace.clone(), asset.catalog_item_id.clone()),
            AssetInfo {
                namespace: asset.namespace.clone(),
                id: asset.catalog_item_id.clone(),
                title: Some("New title".into()),
                ..Default::default()
            },
        );
        asset.build_version = "v3".into();
        let complete = catalog.merge(account(), &[asset]);
        assert!(!complete.partial);
        assert!(state.publish_library(complete.data, complete.partial));
        assert!(state.latest_catalog.is_some() && state.error.is_none());
        let game = &state.library.as_ref().unwrap().games[0];
        assert_eq!(
            (game.title.as_str(), game.version.as_str()),
            ("New title", "v3")
        );
    }

    #[test]
    fn rate_limit_stops_scheduling_and_retains_concurrent_successes() {
        use super::{AssetInfo, Catalog, EpicAPIError, IN_FLIGHT};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let mut issued = 0;
        let requests = (0..100).map(|_| {
            issued += 1;
            async move {
                Err(EpicAPIError::HttpError {
                    status: "429".parse().unwrap(),
                    body: String::new(),
                })
            }
        });
        let mut catalog = Catalog::default();
        assert!(!rt.block_on(catalog.fetch(requests)));
        assert_eq!(issued, IN_FLIGHT);
        let mixed = (0..IN_FLIGHT).map(|i| async move {
            if i == 0 {
                return Err(EpicAPIError::Server);
            }
            let info = AssetInfo {
                namespace: "ns".into(),
                id: i.to_string(),
                title: Some("Orbit".into()),
                ..Default::default()
            };
            Ok(vec![(("ns".into(), i.to_string()), info)])
        });
        assert!(!rt.block_on(catalog.fetch(mixed)));
        assert_eq!(catalog.items.len(), IN_FLIGHT - 1);
    }

    #[test]
    fn catalog_backoff_distinguishes_item_failures_from_service_outages() {
        use super::{catalog_unavailable, EpicAPIError};
        for (code, unavailable) in [
            ("401", true),
            ("404", false),
            ("408", true),
            ("429", true),
            ("503", true),
        ] {
            let error = EpicAPIError::HttpError {
                status: code.parse().unwrap(),
                body: String::new(),
            };
            assert_eq!(catalog_unavailable(&error), unavailable);
        }
        assert!(!catalog_unavailable(&EpicAPIError::DeserializationError(
            String::new()
        )));
    }

    #[test]
    fn catalog_excludes_marketplace_and_rejects_non_addressable_asset_keys() {
        use super::{normalize_assets, EpicAsset};
        let asset = |ns: &str, id: &str, app: &str| EpicAsset {
            namespace: ns.into(),
            catalog_item_id: id.into(),
            app_name: app.into(),
            ..Default::default()
        };
        let mut assets = vec![
            asset("ue", "tool", "Plugin"),
            asset("fn", "base", "UE_Game"),
            asset("ns", "base", "Game With Spaces"),
        ];
        for part in [
            "", " ", ".", "..", "a:b", "a/b", "a\\b", "a?", "a#1", "%20", "a\0",
        ] {
            assets.push(asset(part, "base", "live"));
            assets.push(asset("ns", part, "live"));
            assets.push(asset("ns", "base", part));
        }
        normalize_assets(&mut assets);
        assert_eq!(
            assets.iter().map(super::app_key).collect::<Vec<_>>(),
            ["fn:base:UE_Game", "ns:base:Game With Spaces"]
        );
    }

    #[test]
    fn nested_add_on_categories_stay_owned_without_becoming_games() {
        use super::{listing, AssetInfo, Listing};
        use egs_api::api::types::asset_info::Category;
        let classify = |path: &str| {
            listing(&AssetInfo {
                title: Some("Pack".into()),
                categories: Some(vec![Category { path: path.into() }]),
                ..Default::default()
            })
        };
        for path in [
            "addons/consumable",
            "AddOns/VirtualCurrency",
            "mods/pack",
            "dlc",
        ] {
            assert!(matches!(classify(path), Some(Listing::Other)), "{path}");
        }
        for path in ["games/edition", "addonsgame", "games/addons"] {
            assert!(matches!(classify(path), Some(Listing::Game(_))), "{path}");
        }
    }

    #[test]
    fn shared_catalog_metadata_preserves_each_artifact_and_build() {
        use super::{normalize_assets, AssetInfo, Catalog, EpicAsset, Library};
        let asset = |name: &str, build: &str| EpicAsset {
            namespace: "studio".into(),
            catalog_item_id: "base".into(),
            app_name: name.into(),
            build_version: build.into(),
            ..Default::default()
        };
        let mut assets = vec![
            asset("live", "v2"),
            asset("beta", "v3"),
            asset("live", "v2"),
            asset("broken:id", "v0"),
            asset("preview", "v5"),
            asset("preview", "v4"),
        ];
        normalize_assets(&mut assets);
        assert_eq!(assets.len(), 3);
        let mut catalog = Catalog::default();
        let key = ("studio".to_owned(), "base".to_owned());
        assert_eq!(catalog.missing(&assets), [key.clone()]);
        let info = |ns: &str| AssetInfo {
            namespace: ns.into(),
            id: "base".into(),
            title: Some("Orbit".into()),
            ..Default::default()
        };
        catalog.remember(key.clone(), info("other"));
        assert_eq!(catalog.missing(&assets).len(), 1);
        catalog.remember(key, info("studio"));
        assert!(catalog.missing(&assets).is_empty());
        let result = catalog.merge(Library::default(), &assets);
        assert!(!result.partial);
        assert_eq!(result.assets.len(), 3);
        assert_eq!(
            result
                .data
                .games
                .iter()
                .map(|g| (g.app.as_str(), g.version.as_str()))
                .collect::<Vec<_>>(),
            [
                ("studio:base:beta", "v3"),
                ("studio:base:live", "v2"),
                ("studio:base:preview", "")
            ]
        );
    }

    #[test]
    fn partial_first_refresh_restores_only_verified_titles_from_disk() {
        use super::{Catalog, EpicAsset, GameLicense, Library};
        let games = ["studio:base:live", "studio:revoked:other"].map(|app| GameLicense {
            title: "Known title".into(),
            app: app.into(),
            version: "obsolete".into(),
            ..Default::default()
        });
        let cached = serde_json::to_vec(&games).unwrap();
        let account = || Library {
            id: "owner".into(),
            ..Default::default()
        };
        let catalog = Catalog {
            last: Some(
                Library {
                    games: serde_json::from_slice(&cached).unwrap(),
                    ..account()
                }
                .into(),
            ),
            ..Default::default()
        };
        let assets = [EpicAsset {
            namespace: "studio".into(),
            catalog_item_id: "base".into(),
            app_name: "live".into(),
            build_version: "current".into(),
            ..Default::default()
        }];
        let update = catalog.merge(account(), &assets);
        assert!(update.partial);
        assert_eq!(update.data.games.len(), 1);
        assert_eq!(update.data.games[0].version, "current");
        assert_eq!(update.data.games[0].title, "Known title");
        assert!(!update.assets.contains("studio:revoked:other"));
        let other = Library {
            id: "someone-else".into(),
            ..Default::default()
        };
        assert!(catalog.merge(other, &assets).data.games.is_empty());
    }
    #[test]
    fn only_explicit_codes() {
        let code = "0123456789abcdef0123456789abcdef";
        assert_eq!(auth_code(code).as_deref(), Some(code));
        assert_eq!(
            auth_code(&format!(r#"{{"authorizationCode":"{code}"}}"#)).as_deref(),
            Some(code)
        );
        assert_eq!(auth_code(&format!(r#"{{"access_token":"{code}"}}"#)), None);
        assert!(auth_code(&format!(
            r#"{{"authorizationCode":"{code}","authorizationCode":"{code}"}}"#
        ))
        .is_none());
        assert!(auth_code("https://www.epicgames.com").is_none());
    }
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn failed_epic_exchange_stops_the_worker_and_retries_the_same_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            let owner = "a".repeat(32);
            a.begin_epic_for(owner.clone(), cx);
            let pending = std::mem::take(&mut a.rt.egs.pending_owner);
            a.prepare_epic_slot();
            let slot = a.rt.egs.generation;
            a.rt.login.exchange(slot);
            a.rt.egs.pending_owner = pending;
            a.rt.egs.busy = true;
            let (stop, mut cancelled) = oneshot::channel();
            a.rt.egs.stop = Some(stop);
            assert!(a.rt.login.exchanging(slot));
            a.epic_exchange_failed("Время ожидания истекло");
            assert!(cancelled.try_recv().is_ok());
            assert!(a.rt.egs.waiting && !a.rt.egs.busy && a.rt.egs.session.is_none());
            assert_ne!(a.rt.egs.generation, slot);
            a.rt.login.finish_epic(slot);
            assert!(a.rt.login.active());
            a.retry_epic_signin(cx);
            assert!(a.rt.login.embedded(a.rt.egs.generation));
            assert!(a.rt.egs.bind_identity(Some("b".repeat(32))).is_err());
            assert_eq!(a.rt.egs.bind_identity(Some(owner)), Ok(true));
        });
    }

    #[gpui::test]
    fn blocked_epic_retry_preserves_the_requested_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            let owner = "a".repeat(32);
            a.begin_epic_for(owner.clone(), cx);
            let slot = a.rt.egs.generation;
            a.epic_web_result(slot, Ok(None), cx);
            a.rt.playing.insert("other".into());
            a.retry_epic_signin(cx);
            assert_eq!(a.rt.egs.generation, slot);
            assert_eq!(a.rt.egs.pending_owner, owner);
            a.rt.playing.clear();
            a.retry_epic_signin(cx);
            assert_ne!(a.rt.egs.generation, slot);
            assert!(a.rt.egs.bind_identity(Some("b".repeat(32))).is_err());
            assert_eq!(a.rt.egs.bind_identity(Some(owner)), Ok(true));
        });
    }

    #[gpui::test]
    fn changing_windows_invalidates_the_first_redirect(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = false;
            let expected = "a".repeat(32);
            a.begin_epic_for(expected.clone(), cx);
            let slot = a.rt.egs.generation;
            assert!(a.rt.login.embedded(slot) && a.rt.opened.is_empty());
            let cancelled = a.rt.egs.window.as_ref().unwrap().0.clone();
            a.external_epic_signin(cx);
            assert!(cancelled.load(Ordering::Acquire));
            assert!(a.rt.opened.len() == 1 && a.rt.egs.waiting);
            a.epic_web_result(slot, Ok(Some("b".repeat(32))), cx);
            assert!(a.rt.egs.waiting && a.rt.egs.pending_owner == expected && !a.rt.egs.busy);
            a.retry_epic_signin(cx);
            let next = a.rt.egs.generation;
            assert!(next != slot && a.rt.login.embedded(next));
            a.epic_web_result(slot, Err("stale"), cx);
            assert!(a.rt.login.embedded(next) && a.rt.egs.pending_owner == expected);
            a.epic_web_result(next, Ok(Some("invalid".into())), cx);
            assert!(a.rt.egs.session.is_none() && !a.rt.egs.busy);
        });
    }
}
