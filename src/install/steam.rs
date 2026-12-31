use super::*;
use steam_cm_protocol::friends::LaunchEntry;
use steam_vent::{auth::RefreshToken, Connection, ConnectionTrait, ServerList};
use steam_vent_proto::steammessages_clientserver_appinfo::{
    cmsg_client_picsproduct_info_request::AppInfo, CMsgClientPICSAccessTokenRequest,
    CMsgClientPICSAccessTokenResponse, CMsgClientPICSProductInfoRequest,
    CMsgClientPICSProductInfoResponse,
};

const CONTENT: &str = "Загрузка с сервера Steam прервана. Можно продолжить позже";

fn windows(os: &str) -> bool {
    os.trim().is_empty()
        || os
            .split(',')
            .any(|s| s.trim().eq_ignore_ascii_case("windows"))
}

// Keep all eligible entries until we know which executables are present.
pub(super) fn launches(rows: &[LaunchEntry], architecture: Option<&str>) -> Vec<Entry> {
    launch_rows(rows, architecture)
        .into_iter()
        .map(|(_, entry)| entry)
        .collect()
}

// The menu and the installer must agree on eligibility and priority.
pub(super) fn launch_rows<'a>(
    rows: &'a [LaunchEntry],
    architecture: Option<&str>,
) -> Vec<(&'a LaunchEntry, Entry)> {
    let mut list = Vec::new();
    for row in rows {
        let kind = row.launch_type.as_deref().unwrap_or_default().trim();
        let arch = row.osarch.as_deref().unwrap_or_default().trim();
        let default = kind.eq_ignore_ascii_case("default");
        let is_option = kind.split_at_checked(6).is_some_and(|(prefix, suffix)| {
            prefix.eq_ignore_ascii_case("option")
                && !suffix.is_empty()
                && suffix.bytes().all(|b| b.is_ascii_digit())
        });
        if !windows(row.oslist.as_deref().unwrap_or_default())
            || (!kind.is_empty() && !default && !kind.eq_ignore_ascii_case("none") && !is_option)
            || row.betakey.as_deref().is_some_and(|s| !s.is_empty())
            || !matches!(arch, "" | "32" | "64")
            || architecture.is_some_and(|a| !arch.is_empty() && arch != a)
        {
            continue;
        }
        let executable = row.executable.trim();
        let entry = Entry {
            exe: executable
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(executable)
                .to_owned(),
            args: row.arguments.clone().unwrap_or_default(),
            working: match row.workingdir.as_deref().unwrap_or_default().trim() {
                "." | "./" | ".\\" => String::new(),
                path => path.to_owned(),
            },
        };
        if entry.validate().is_ok() {
            let tier = if default {
                0
            } else if is_option {
                2
            } else {
                1
            };
            list.push(((arch == "32", tier), (row, entry)));
        }
    }
    list.sort_by_key(|(priority, _)| *priority);
    list.into_iter().map(|(_, entry)| entry).collect()
}

pub(super) type DlcChanges = (Vec<(u32, u32)>, Vec<(u32, u32)>);

struct Plan {
    build: String,
    depots: Vec<(u32, u64)>,
    // Direct DLC depots form the tail of depots, after all base-game files.
    dlc: Vec<(u32, u32)>,
    replaced_languages: Vec<(u32, u32)>,
    architecture: Option<&'static str>,
    launch: Option<Vec<LaunchEntry>>,
}
pub(super) mod baseline;
mod delta;
mod depots;
mod layouts;
mod partial;
pub(super) mod space;
use depots::plan;

const DLC_ACCESS: &str =
    "Steam не подтвердил доступ ко всем файлам дополнения. Проверьте аккаунт и обновите библиотеку";

pub(super) struct Access {
    pub app: u32,
    pub owner: u64,
    pub owned_dlc: Vec<u32>,
}

impl Access {
    fn verify(&self, target: &Target, connected: u64) -> Result<()> {
        if self.owner == 0 || connected != self.owner {
            return Err("Сменился аккаунт Steam");
        }
        if self.app == 0 || target != &Target::Steam(self.app) {
            return Err("Запрос установки относится к другой игре Steam");
        }
        Ok(())
    }
}

pub(super) fn require_installed_dlc(
    record: &Record,
    selected: &[(u32, u32)],
    replaced_languages: &[(u32, u32)],
) -> Result<()> {
    if record.public_steam_dlc.iter().any(|pair| {
        !selected.contains(pair)
            && !(replaced_languages.contains(pair)
                && selected.iter().any(|(app, _)| *app == pair.0))
    }) {
        return Err(DLC_ACCESS);
    }
    Ok(())
}

const PICS_ACCESS: &str =
    "Steam не подтвердил доступ к данным игры. Проверьте аккаунт и обновите библиотеку";
const PICS_INCOMPLETE: &str = "Steam прислал неполные данные игры. Повторите попытку";
const PICS_UNEXPECTED: &str =
    "Steam прислал данные другой игры или несколько ответов для одной игры";

fn app_buffer(
    response: &CMsgClientPICSProductInfoResponse,
    id: u32,
    require_full: bool,
) -> Result<&[u8]> {
    if response.unknown_appids.contains(&id) {
        return Err("Steam не нашёл игру по её идентификатору");
    }
    if response.meta_data_only() || response.response_pending() || response.apps.is_empty() {
        return Err(PICS_INCOMPLETE);
    }
    let [app] = response.apps.as_slice() else {
        return Err(PICS_UNEXPECTED);
    };
    if id == 0 || app.appid != Some(id) || !response.unknown_appids.is_empty() {
        return Err(PICS_UNEXPECTED);
    }
    if require_full && (app.missing_token() || app.only_public()) {
        return Err(PICS_ACCESS);
    }
    let data = app.buffer();
    if data.is_empty() {
        return Err(PICS_INCOMPLETE);
    }
    if require_full {
        use sha1::{Digest, Sha1};
        // PICS uses size to select HTTP delivery of metadata-only responses.
        // The text VDF digest covers the inline bytes without the final NUL.
        let text = data.strip_suffix(&[0]).unwrap_or(data);
        if let Some(sha) = app.sha.as_deref() {
            if sha != &Sha1::digest(text)[..] {
                return Err("Не совпала контрольная сумма данных игры Steam");
            }
        } else if app
            .size
            .is_some_and(|size| size as usize != data.len() && size as usize != text.len())
        {
            return Err(PICS_INCOMPLETE);
        }
    }
    Ok(data)
}

const PICS_TOKEN_IO: &str = "Не удалось запросить у Steam доступ к данным игры";
const PICS_DATA_IO: &str = "Не удалось получить от Steam данные игры";

// Only a fresh, complete response can be used to decide whether to show an
// agreement. Never interpret a missing response as "no agreement".
async fn public_info_once(id: u32) -> Result<Vec<u8>> {
    let client = connect(None).await?;
    let reply = pics_response(&client, id, false).await?;
    let data = app_buffer(&reply, id, true)?;
    if data.len() > 4 * 1024 * 1024
        || steam_cm_protocol::pics::parse_app_info(id, data).is_none_or(|app| app.appid != id)
    {
        return Err(PICS_UNEXPECTED);
    }
    Ok(data.to_vec())
}

// Fallback for owned games that have no accessible Store page. Read-only
// PICS records never authorize a download or establish ownership.
pub(crate) fn public_game_info(id: u32) -> Option<Vec<u8>> {
    if id == 0 {
        return None;
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(12), async {
                match public_info_once(id).await {
                    // One retry on a new CM after a lost response. Both reads
                    // share the existing deadline. Never retry a denial.
                    Err(PICS_TOKEN_IO | PICS_DATA_IO | PICS_INCOMPLETE) => {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        public_info_once(id).await.ok()
                    }
                    result => result.ok(),
                }
            })
            .await
            .ok()
            .flatten()
        })
}

// Both inputs are from the account selected for this game. An empty set
// still requires an authenticated reply. Only public probes use None.
#[derive(Default)]
struct InstallHints<'a> {
    owned_dlc: &'a [u32],
    launch: Vec<LaunchEntry>,
}

fn pics_plan(
    response: &CMsgClientPICSProductInfoResponse,
    id: u32,
    language: &str,
    owner: Option<InstallHints<'_>>,
) -> Result<Plan> {
    let data = app_buffer(response, id, owner.is_some())?;
    let Some(owner) = owner else {
        return plan(data, language, id, &[]);
    };
    let plan = depots::plan_with_owner(data, language, id, owner)?;
    if plan.build.is_empty() {
        return Err("Steam не указал номер публичной сборки игры");
    }
    Ok(plan)
}

fn app_token(
    tokens: &CMsgClientPICSAccessTokenResponse,
    id: u32,
    authenticated: bool,
) -> Result<Option<u64>> {
    let mut matching = tokens.app_access_tokens.iter().filter(|t| t.appid() == id);
    let token = matching.next().and_then(|t| t.access_token);
    // Steam explicitly returns a present zero for public metadata (e.g. Rust).
    // Only the PICS description is public. Install still requires the bound
    // license, an unrestricted record, and Steam authorization for each depot.
    if authenticated
        && (id == 0
            || token.is_none()
            || tokens.app_denied_tokens.contains(&id)
            || matching.next().is_some())
    {
        return Err(PICS_ACCESS);
    }
    Ok(token)
}

// A PICS reply can span multiple CM messages even for a single job. Each
// app record is complete in one message, so never splice two app buffers.
fn merge_pics(
    response: &mut CMsgClientPICSProductInfoResponse,
    mut next: CMsgClientPICSProductInfoResponse,
) -> Result<()> {
    if !response.response_pending() || response.apps.len() + next.apps.len() > 1 {
        return Err(PICS_UNEXPECTED);
    }
    if response.meta_data_only() || !response.unknown_appids.is_empty() {
        return Err(PICS_INCOMPLETE);
    }
    next.apps.append(&mut response.apps);
    *response = next;
    Ok(())
}

async fn pics_response(
    c: &Connection,
    id: u32,
    authenticated: bool,
) -> Result<CMsgClientPICSProductInfoResponse> {
    use futures_util::StreamExt;
    let tokens: CMsgClientPICSAccessTokenResponse = c
        .job(CMsgClientPICSAccessTokenRequest {
            appids: vec![id],
            ..Default::default()
        })
        .await
        .map_err(|_| PICS_TOKEN_IO)?;
    let token = app_token(&tokens, id, authenticated)?;
    let request = CMsgClientPICSProductInfoRequest {
        apps: vec![AppInfo {
            appid: Some(id),
            access_token: token,
            only_public_obsolete: Some(false),
            ..Default::default()
        }],
        meta_data_only: Some(false),
        single_response: Some(true),
        ..Default::default()
    };
    let mut replies = std::pin::pin!(c.job_multi::<_, CMsgClientPICSProductInfoResponse>(request));
    let mut response = CMsgClientPICSProductInfoResponse {
        response_pending: Some(true),
        ..Default::default()
    };
    while let Some(reply) = replies.next().await {
        let next = reply.map_err(|_| PICS_DATA_IO)?;
        merge_pics(&mut response, next)?;
    }
    Ok(response)
}

async fn metadata(
    c: &Connection,
    id: u32,
    language: &str,
    owner: Option<InstallHints<'_>>,
) -> Result<Plan> {
    let response = pics_response(c, id, owner.is_some()).await?;
    pics_plan(&response, id, language, owner)
}

// A CM may close its socket before logon. Retry transport failures on a
// new connection only. A refusal or expired login must be surfaced as-is.
async fn connect(token: Option<&RefreshToken>) -> Result<Connection> {
    for attempt in 0..3 {
        if attempt != 0 {
            tokio::time::sleep(Duration::from_millis(450 * attempt)).await;
        }
        let attempt_result = tokio::time::timeout(Duration::from_secs(12), async {
            let servers = ServerList::discover().await.ok()?;
            Some(match token {
                Some(t) => {
                    Connection::login_with_refresh_token_and_logon_id(&servers, t, 0x44415348).await
                }
                None => Connection::anonymous(&servers).await,
            })
        })
        .await;
        match attempt_result {
            Ok(Some(Ok(c))) => return Ok(c),
            Ok(Some(Err(steam_vent::ConnectionError::Network(_)))) | Ok(None) | Err(_) => {
                crate::native::log("Сеть загрузок Steam временно недоступна");
            }
            Ok(Some(Err(_))) => return Err("Не удалось войти в сеть загрузок Steam"),
        }
    }
    Err("Нет соединения со Steam. Попробуйте позже")
}

const MISSING_PAYLOAD: &str = "В манифесте Steam нет сведений о размере и дате сборки";
const INCOMPLETE_PAYLOAD: &str = "Сумма размеров файлов не совпадает с размером депо Steam";
const INVALID_FILE_HASH: &str = "В манифесте Steam неверная контрольная сумма файла";
const DUPLICATE_PATH: &str =
    "В манифесте Steam несколько файлов имеют один и тот же путь в Windows";

fn check_payload(created: u32, declared: u64, mut files: impl Iterator<Item = u64>) -> Result<()> {
    // The CDN parser can supply the requested depot and manifest IDs even
    // when metadata is missing. In that case both metadata fields are zero.
    if created == 0 && declared == 0 {
        return Err(MISSING_PAYLOAD);
    }
    if files.try_fold(0u64, u64::checked_add) != Some(declared) {
        return Err(INCOMPLETE_PAYLOAD);
    }
    Ok(())
}

// This callback receives a depot path, never a trusted host path. Open a
// read-only, non-linked file. No data from it is usable without a chunk hash.
fn installed_source(root: &Path, name: &str) -> std::io::Result<Option<fs::File>> {
    let invalid = |_| std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let rel = relative(name).map_err(invalid)?;
    let path = checked(root, &rel).map_err(invalid)?;
    partial_file(&path, false).map_err(invalid)
}

#[cfg(test)]
fn logical_progress(progress: &Arc<Progress>) -> steam_cdn::ProgressFn {
    let meter = progress.clone();
    Arc::new(move |size, _local| meter.advance(size))
}

// Depot metadata is independent. Keep a small window on the shared connection,
// then restore plan order before resolving base files and conflicting DLC.
const MANIFEST_WINDOW: usize = 4;
const SERVER_TIMEOUT: &str =
    "Steam не прислал список серверов загрузки вовремя. Повторите попытку";
const MANIFEST_TIMEOUT: &str =
    "Steam не прислал список файлов игры вовремя. Повторите попытку";

enum CdnLookup {
    Servers,
    Manifest,
}

async fn cdn_lookup<T, F>(
    kind: CdnLookup,
    budget: Duration,
    mut request: impl FnMut() -> F,
) -> Result<T>
where
    F: std::future::Future<Output = std::result::Result<T, steam_cdn::Error>>,
{
    use steam_cdn::Error;
    // Discovery makes one HTTP request. Retry a lost response once. The CDN
    // already rotates hosts for a manifest, so all its retries share one limit.
    let (mut retry, timeout) = match kind {
        CdnLookup::Servers => (true, SERVER_TIMEOUT),
        CdnLookup::Manifest => (false, MANIFEST_TIMEOUT),
    };
    loop {
        match tokio::time::timeout(budget, request()).await {
            Ok(Ok(value)) => return Ok(value),
            Err(_) if !retry => return Err(timeout),
            Err(_) => {}
            Ok(Err(error)) => {
                let transient = match &error {
                    Error::Request(_) | Error::Network(_) | Error::Eof(_) => true,
                    Error::HttpStatus(code) => matches!(code.as_u16(), 408 | 429 | 500..=599),
                    _ => false,
                };
                if !retry || !transient {
                    return Err(transfer_error(error));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        retry = false;
    }
}

async fn ordered_manifests<T, F>(
    count: usize,
    progress: &Progress,
    fetch: impl Fn(usize) -> F,
) -> Result<Vec<T>>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T>> + Send + 'static,
{
    let mut pending = tokio::task::JoinSet::new();
    let mut items = Vec::with_capacity(count);
    let mut next = 0;
    while items.len() < count {
        progress.check()?;
        while next < count && pending.len() < MANIFEST_WINDOW {
            let index = next;
            let request = fetch(index);
            pending.spawn(async move { (index, request.await) });
            next += 1;
        }
        let joined = pending.join_next().await.ok_or(CONTENT)?;
        progress.check()?;
        let (index, item) = joined.map_err(|_| CONTENT)?;
        items.push((index, item?));
        progress.check_position(super::LocalCheck::Manifest, items.len() as u64, count as u64);
    }
    items.sort_unstable_by_key(|(index, _)| *index);
    Ok(items.into_iter().map(|(_, item)| item).collect())
}

fn transfer_error(error: steam_cdn::Error) -> &'static str {
    match error {
        steam_cdn::Error::Io(_) => DISK_ERROR,
        steam_cdn::Error::Manifest(_) => "Не удалось прочитать манифест файлов Steam",
        steam_cdn::Error::Decompress(_) => "Не удалось распаковать или проверить данные Steam",
        steam_cdn::Error::HttpStatus(status) => match status.as_u16() {
            401 | 403 => "Сервер Steam отклонил запрос файлов. Повторите попытку",
            404 => "Сервер Steam не нашёл запрошенные файлы. Обновите библиотеку",
            _ => CONTENT,
        },
        _ => CONTENT,
    }
}

const EMPTY_SHA1: [u8; 20] = [
    0xda, 0x39, 0xa3, 0xee, 0x5e, 0x6b, 0x4b, 0x0d, 0x32, 0x55, 0xbf, 0xef, 0x95, 0x60, 0x18,
    0x90, 0xaf, 0xd8, 0x07, 0x09,
];

fn manifest_hash_bytes(raw: &[u8], size: u64) -> Result<[u8; 20]> {
    if size == 0 && (raw.is_empty() || raw.iter().all(|&b| b == 0)) {
        // Real SteamPipe manifests frequently store all-zero or empty sha_content
        // for 0-byte placeholder files. Normalize to canonical SHA-1("").
        return Ok(EMPTY_SHA1);
    }
    raw.try_into().map_err(|_| INVALID_FILE_HASH)
}

fn manifest_hash(raw: Vec<u8>, size: u64) -> Result<String> {
    let bytes = manifest_hash_bytes(&raw, size)?;
    let digest = sha1::digest::Output::<sha1::Sha1>::from(bytes);
    Ok(format!("{digest:x}"))
}

async fn fetch_manifest(
    client: Arc<steam_cdn::CDNClient>,
    id: u32,
    (depot, gid): (u32, u64),
    is_dlc: bool,
) -> Result<(steam_cdn::DepotManifest, [u8; 32])> {
    let denied = if is_dlc {
        DLC_ACCESS
    } else {
        "Steam не подтвердил доступ к файлам игры"
    };
    // A transport failure does not establish that Steam refused access.
    let (access, code) = tokio::time::timeout(Duration::from_secs(30), async {
        let access = client
            .get_depot_decryption_key(id, depot)
            .await
            .map_err(|_| CONTENT)?
            .ok_or(denied)?;
        let code = client
            .get_manifest_request_code(id, depot, gid)
            .await
            .map_err(|_| CONTENT)?;
        Ok::<_, &'static str>((access, code))
    })
    .await
    .map_err(|_| MANIFEST_TIMEOUT)??;
    let manifest = cdn_lookup(CdnLookup::Manifest, Duration::from_secs(60), || {
        client.get_manifest(id, depot, gid, Some(code), Some(access))
    })
    .await?;
    if manifest.depot_id() != depot || manifest.manifest_gid() != gid {
        return Err("Steam прислал манифест другого депо или другой версии игры");
    }
    check_payload(
        manifest.creatime_time(),
        manifest.original_size(),
        manifest
            .files()
            .iter()
            .filter(|f| f.flags() & 64 == 0)
            .map(|f| f.size()),
    )?;
    // Entitlement-only / empty placeholder DLC depots are valid on Steam.
    Ok((manifest, access))
}

// Steam publishes base depots in mounting order, so the last base depot
// containing a file supplies its final bytes. Resolve this before writing a
// single partial file. Owned DLC depots mount after the base game.
#[derive(Default)]
struct Mounts {
    paths: std::collections::HashMap<String, usize>,
    executables: std::collections::HashSet<std::ffi::OsString>,
    bytes: u64,
}

impl Mounts {
    fn claim(&mut self, depot: usize, name: &str, size: u64, hash: &[u8]) -> Result<bool> {
        manifest_hash_bytes(hash, size)?;
        let rel = relative(name)?;
        let key = rel.to_string_lossy().to_lowercase();
        if let Some(last) = self.paths.get_mut(&key) {
            // A single depot cannot declare the same Windows path twice,
            // including when both entries are hidden by a higher-priority depot.
            if *last == depot {
                return Err(DUPLICATE_PATH);
            }
            *last = depot;
            // First-seen winner (iterated in reverse mount order) already holds
            // the final bytes and size.
            return Ok(false);
        }
        self.bytes = self
            .bytes
            .checked_add(size)
            .ok_or("Суммарный размер файлов Steam превышает допустимый предел")?;
        if rel
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            self.executables
                .insert(rel.as_os_str().to_ascii_lowercase());
        }
        self.paths.insert(key, depot);
        Ok(true)
    }

    // Keep launch priority independent of the order of files and depots.
    // Use the same ASCII-only comparison as the launch and patch checks.
    fn launch(&self, candidates: Vec<Entry>) -> Option<(Entry, PathBuf)> {
        candidates.into_iter().find_map(|entry| {
            let exe = entry.validate().ok()?;
            self.executables
                .contains(&exe.as_os_str().to_ascii_lowercase())
                .then_some((entry, exe))
        })
    }
}

fn mounted_files(
    items: &[&steam_cdn::DepotManifest],
    progress: &Progress,
) -> Result<(Mounts, Vec<Vec<bool>>)> {
    let mut mounts = Mounts::default();
    let mut selected = vec![Vec::new(); items.len()];
    // Iterate in reverse mount order (DLCs first, then base depots reversed) so
    // the highest-priority provider wins cleanly with exactly one include=true.
    for i in (0..items.len()).rev() {
        let files = items[i].files();
        let mut keep = Vec::with_capacity(files.len());
        for file in files {
            progress.check()?;
            if file.flags() & 512 != 0 || !file.linktarget().is_empty() {
                return Err("Символические ссылки в установке не поддерживаются");
            }
            keep.push(
                file.flags() & 64 == 0
                    && mounts.claim(i, &file.full_path(), file.size(), &file.sha_content())?,
            );
        }
        selected[i] = keep;
    }
    Ok((mounts, selected))
}

// A failed verification can leave a newly written, byte-identical index
// behind. Only a later commit of the installation record vouches for it.
fn published_index_time(
    indexed: std::time::SystemTime,
    committed: std::time::SystemTime,
) -> Option<std::time::SystemTime> {
    // The index is prepared before incoming files are renamed. Only the
    // transaction's publication record is written after the last rename.
    (indexed > std::time::UNIX_EPOCH
        && indexed <= committed
        && committed <= std::time::SystemTime::now()).then_some(committed)
}

// On the first patch of an imported game only Steam's old manifest knows
// the previous filenames. Both inventories supply hints, never trusted bytes.
fn previous_paths<'a>(
    previous: Option<&'a Inventory>,
    imported: Option<&'a baseline::Baseline>,
) -> std::collections::HashMap<(u64, &'a str), &'a Path> {
    previous
        .into_iter()
        .flatten()
        .map(|(rel, (size, hash))| ((*size, hash.as_str()), rel.as_path()))
        .chain(imported.into_iter().flat_map(baseline::Baseline::paths))
        .collect()
}

pub(super) async fn download(
    job: &Install,
    rights: Access,
    session: Arc<String>,
    fallback: Vec<LaunchEntry>,
    language: &str,
) -> Result<()> {
    let progress = &job.progress;
    let id = rights.app;
    progress.check_position(super::LocalCheck::Manifest, 0, 0);
    let (connection, plan) = tokio::time::timeout(Duration::from_secs(60), async {
        let token =
            RefreshToken::new(session.as_ref().clone()).map_err(|_| "Войдите в Steam ещё раз")?;
        let c = connect(Some(&token)).await?;
        progress.check()?;
        rights.verify(&job.target, u64::from(c.steam_id()))?;
        let owner = InstallHints {
            owned_dlc: &rights.owned_dlc,
            launch: fallback,
        };
        let plan = metadata(&c, id, language, Some(owner)).await?;
        job.check_offer(&plan.build)?;
        progress.select_dlc(&plan.dlc)?;
        Ok::<_, &'static str>((Arc::new(c), plan))
    })
    .await
    .map_err(|_| "Steam не ответил вовремя")??;
    let installed = Record::load(&job.target).filter(|r| r.directory == job.dir);
    if let Some(record) = &installed {
        require_installed_dlc(record, &plan.dlc, &plan.replaced_languages)?;
    }
    let candidates = launches(
        plan.launch.as_deref().unwrap_or_default(),
        plan.architecture,
    );
    if candidates.is_empty() {
        return Err(NO_ENTRY);
    }
    progress.check()?;
    let client = cdn_lookup(CdnLookup::Servers, Duration::from_secs(12), || {
        steam_cdn::CDNClient::discover(connection.clone())
    })
    .await?;
    let client = Arc::new(client);
    let base_count = plan.depots.len() - plan.dlc.len();
    let items = ordered_manifests(plan.depots.len(), progress, |i| {
        fetch_manifest(client.clone(), id, plan.depots[i], i >= base_count)
    })
    .await?;
    let client = Arc::into_inner(client).ok_or(CONTENT)?;
    let (mounts, selected) = mounted_files(
        &items
            .iter()
            .map(|(manifest, _)| manifest)
            .collect::<Vec<_>>(),
        progress,
    )?;
    let total = mounts.bytes;
    if total == 0 {
        return Err("Steam вернул пустой набор файлов для установки");
    }
    let (entry, launch_path) = mounts.launch(candidates).ok_or(NO_ENTRY)?;
    drop(mounts);
    progress.total.store(total, Ordering::Relaxed);
    *progress.local_check.lock().unwrap() = None;
    // Attach after manifest lookup. Only content traffic belongs in the
    // displayed network rate, including retries and compressed transfers.
    // The files hold the same CDN client that fetched their manifest.
    let _client = client.with_rate_limiter(progress.limit.clone());
    let previous = installed.as_ref().and_then(|r| storage::read_index(r).ok());
    // Keep an explicit verification a full read, including after a pause.
    // The metadata path applies only when advancing to a newer Steam build.
    let patch = installed.as_ref().filter(|old| {
        !job.verify_files && plan.build.parse::<u64>().ok()
            .zip(old.version.parse::<u64>().ok())
            .is_some_and(|(new, old)| old > 0 && new > old)
    });
    let imported = patch.filter(|old| old.index.is_empty() && old.transaction.is_empty())
        .and_then(|old| baseline::Baseline::load(&job.dir, id, &old.version, &plan.depots));
    let indexed_at = patch.filter(|old| previous.is_some() && !old.transaction.is_empty())
        .and_then(|old| {
            let index = fs::metadata(storage::index_path(old).ok()?).ok()?;
            let record = fs::metadata(Record::path(&old.target)).ok()?;
            published_index_time(index.modified().ok()?, record.modified().ok()?)
        });
    let previous_ci: Option<std::collections::HashMap<String, &(u64, String)>> = previous
        .as_ref()
        .map(|files| {
            files
                .iter()
                .map(|(p, v)| (p.to_string_lossy().replace('/', "\\").to_lowercase(), v))
                .collect()
        });
    let old_layouts = layouts::Layouts::load(id);
    let mut layouts = layouts::Layouts::default();
    let mut space = space::Budget::new(&job.stage);
    let mut staged = Vec::new();
    let mut changed = Vec::new();
    let mut empty_dirs = Vec::new();
    let mut payload = transaction::Payload::default();
    let mut requests = delta::Batch::default();
    let mut examined = 0u64;
    for (depot_index, ((manifest, access), keep)) in items.iter().zip(selected).enumerate() {
        progress.check()?;
        for (f, include) in manifest.files().iter().zip(keep) {
            if f.flags() & 64 != 0 {
                if let Ok(rel) = relative(&f.full_path()) {
                    empty_dirs.push(rel);
                }
                continue;
            }
            if !include {
                continue;
            }
            progress.check()?;
            let rel = relative(&f.full_path())?;
            let hash = manifest_hash(f.sha_content(), f.size())?;
            let chunks = f.checked_chunks().map_err(|_| INCOMPLETE_PAYLOAD)?;
            layouts.record(&hash, chunks.iter().map(|chunk| chunk.original_size()));
            let parts = chunks
                .into_iter()
                .map(|chunk| delta::Part::from_manifest(f, access, chunk))
                .collect::<Result<Vec<_>>>()?;
            let rel_key = rel.to_string_lossy().replace('/', "\\").to_lowercase();
            let original = previous_ci
                .as_ref()
                .and_then(|files| files.get(&rel_key))
                .copied();
            let installed_at = indexed_at.filter(|_| {
                original.is_some_and(|(size, old)| *size == f.size() && old == &hash)
            }).or_else(|| {
                let at = imported.as_ref()?.unchanged(plan.depots[depot_index], &rel, f.size(), &hash)?;
                std::time::UNIX_EPOCH.checked_add(Duration::from_secs(at))
            });
            let unchanged = if let Some(at) = installed_at {
                !rel.as_os_str().eq_ignore_ascii_case(launch_path.as_os_str())
                    && payload.reuse_steam_data(&job.dir, &rel, f.size(), &hash, at, progress)?
            } else {
                false
            };
            let reuse = unchanged || delta::reuse_current(
                &job.dir,
                &rel,
                (f.size(), &hash),
                original,
                &parts,
                &mut payload,
                progress,
            )?;
            // Missing, resized and mismatched files are decisions in this
            // pass too. Only reused files contribute to local progress.
            examined = examined.saturating_add(f.size());
            progress.scanning.store(examined, Ordering::Relaxed);
            if reuse {
                requests.verified(&job.dir, &rel, parts.iter());
                progress.verified(f.size());
                continue;
            }
            space.reserve(&rel, f.size())?;
            changed.push((rel, hash, f.size(), parts));
        }
    }
    // Reserve all growth before writing the first local range. A renamed
    // file may still exist under an old, validated inventory path.
    let old_paths = if changed.is_empty() {
        Default::default()
    } else {
        previous_paths(previous.as_ref(), imported.as_ref())
    };
    requests.begin_matching(changed.iter().map(|(_, _, size, _)| *size).sum(), progress);
    for (rel, hash, size, parts) in changed {
        progress.check()?;
        let rel_key = rel.to_string_lossy().replace('/', "\\").to_lowercase();
        let original = previous_ci
            .as_ref()
            .and_then(|files| files.get(&rel_key))
            .copied();
        let source = delta::prior(
            &job.dir,
            &rel,
            old_paths.get(&(size, hash.as_str())).copied(),
            old_layouts.get(original).or_else(|| imported.as_ref()?.layout(&rel_key)),
        )?;
        delta::plan_file(
            &job.stage,
            &rel,
            source,
            size,
            parts,
            progress,
            &mut requests,
        )?;
        staged.push(rel);
    }
    drop(old_paths);
    drop(imported);
    drop(previous_ci);
    drop(previous);
    drop(old_layouts);
    // A previous Steam transfer may have stopped halfway through a patch.
    // Reuse only independently verified blocks left over after DASH's own pass.
    requests.include_partial(&job.dir, id);
    // Resolve every mounted depot before publishing a single network total.
    delta::transfer(
        &job.stage,
        requests,
        progress,
        |(file, key, chunk)| async move {
            file.download_chunk(*key, chunk)
                .await
                .map_err(transfer_error)
        },
    )
    .await?;
    drop(items);
    // The journal verifies each assembled file against the manifest and
    // keeps that exact handle locked through commit. A separate unlocked
    // read here would duplicate the full scan without protecting the data.
    staged.sort_unstable();
    job.publish(
        staged,
        entry,
        plan.build,
        total,
        payload,
        (plan.dlc, plan.replaced_languages),
    )?;
    for rel in empty_dirs {
        if let Ok(dir) = checked(&job.dir, &rel) {
            let _ = fs::create_dir_all(dir);
        }
    }
    if partial::installed_copy(&job.dir, id) {
        if let Some(root) = crate::native::steam_runtime::resolve_steam_root() {
            crate::native::steam_client::register_library_folder(&root, &job.dir);
        }
    }
    layouts.save(id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        anonymous_build, connect, metadata, plan, require_installed_dlc, update_available, Access,
        Duration, Entry, Mounts, Record, Target, DLC_ACCESS,
    };

    #[test]
    fn interrupted_verification_cannot_refresh_an_older_installation() {
        let saved = std::time::UNIX_EPOCH + Duration::from_secs(12345);
        let rewritten = saved + Duration::from_nanos(100);
        assert_eq!(super::published_index_time(rewritten, saved), None);
        assert_eq!(super::published_index_time(saved, rewritten), Some(rewritten));
        assert_eq!(super::published_index_time(std::time::UNIX_EPOCH, saved), None);
    }

    #[test]
    fn steam_cdn_lookup_bounds_stalled_requests_without_replaying_manifest_retries() {
        use super::{cdn_lookup, CdnLookup, MANIFEST_TIMEOUT, SERVER_TIMEOUT};
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                for (kind, message, attempts) in [
                    (CdnLookup::Servers, SERVER_TIMEOUT, 2),
                    (CdnLookup::Manifest, MANIFEST_TIMEOUT, 1),
                ] {
                    let mut calls = 0;
                    let stalled = cdn_lookup(kind, Duration::ZERO, || {
                        calls += 1;
                        std::future::pending::<std::result::Result<(), steam_cdn::Error>>()
                    });
                    let result = tokio::time::timeout(Duration::from_secs(2), stalled)
                        .await
                        .unwrap();
                    assert_eq!(result, Err(message));
                    assert_eq!(calls, attempts);
                }
                let mut calls = 0;
                let denied = cdn_lookup(CdnLookup::Servers, Duration::from_secs(1), || {
                    calls += 1;
                    let status = 403u16.try_into().unwrap();
                    std::future::ready(Err::<(), _>(steam_cdn::Error::HttpStatus(status)))
                })
                .await;
                assert!(denied.is_err());
                assert_eq!(calls, 1);
            });
    }

    #[test]
    fn manifest_requests_refill_free_slots_and_keep_base_before_dlc() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let progress = super::super::tests::progress();
        let active = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let count = super::MANIFEST_WINDOW + 2;
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let requests = super::ordered_manifests(count, &progress, |index| {
                    let active = active.clone();
                    let gate = gate.clone();
                    assert!(active.fetch_add(1, Ordering::SeqCst) < super::MANIFEST_WINDOW);
                    async move {
                        // The first base depot cannot finish until the window refills.
                        if index == 0 {
                            gate.notified().await;
                        } else if index == super::MANIFEST_WINDOW {
                            gate.notify_one();
                        }
                        active.fetch_sub(1, Ordering::SeqCst);
                        Ok(index)
                    }
                });
                let result = tokio::time::timeout(Duration::from_secs(2), requests)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(result, (0..count).collect::<Vec<_>>());
                assert_eq!(
                    *progress.local_check.lock().unwrap(),
                    Some((super::LocalCheck::Manifest, count as u64, count as u64))
                );
                assert_eq!(active.load(Ordering::SeqCst), 0);
                assert_eq!(Arc::strong_count(&gate), 1);
            });
    }

    #[test]
    fn denied_or_paused_manifest_requests_never_continue_the_plan() {
        use std::cell::Cell;
        let progress = super::super::tests::progress();
        let started = Cell::new(0);
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let requests = super::ordered_manifests(12, &progress, |index| {
                    started.set(started.get() + 1);
                    async move {
                        if index == 0 {
                            Err::<(), _>(DLC_ACCESS)
                        } else {
                            std::future::pending().await
                        }
                    }
                });
                let result = tokio::time::timeout(Duration::from_secs(2), requests)
                    .await
                    .unwrap();
                assert_eq!(result, Err(DLC_ACCESS));
                assert_eq!(started.get(), super::MANIFEST_WINDOW);
                progress.stop.store(true, super::Ordering::Release);
                let paused = super::ordered_manifests(1, &progress, |_| {
                    started.set(started.get() + 1);
                    async { Ok(()) }
                })
                .await;
                assert_eq!(paused, Err(super::STOP));
                assert_eq!(started.get(), super::MANIFEST_WINDOW);
            });
    }

    #[test]
    fn steam_transfer_errors_distinguish_disk_and_transport_failures() {
        let full = steam_cdn::Error::Io(std::io::ErrorKind::StorageFull.into());
        assert_eq!(super::transfer_error(full), super::DISK_ERROR);
        let reset = steam_cdn::Error::Network("reset".into());
        assert_eq!(super::transfer_error(reset), super::CONTENT);
        let http = |code: u16| {
            super::transfer_error(steam_cdn::Error::HttpStatus(code.try_into().unwrap()))
        };
        assert_eq!(http(503), super::CONTENT);
        assert_eq!(http(401), http(403));
        assert_ne!(http(403), super::CONTENT);
        assert_ne!(http(403), http(404));
        assert_ne!(http(404), super::CONTENT);
        let corrupt = steam_cdn::Error::Decompress("internal details".into());
        let message = super::transfer_error(corrupt);
        assert_ne!(message, super::CONTENT);
        assert!(!message.contains("internal details"));
    }

    #[test]
    fn one_manifest_cannot_write_the_same_partial_twice() {
        let mut mounts = Mounts::default();
        let mut claim = |name| mounts.claim(0, name, 5, &[1; 20]);
        assert!(claim("Bin/Game.dat").unwrap());
        assert_eq!(claim("bin\\GAME.dat"), Err(super::DUPLICATE_PATH));
        assert!(claim("Bin/./Game.dat").is_err());
        assert!(claim("../other.bin").is_err());
        assert!(claim("Bin/Game2.dat").unwrap());
    }

    #[test]
    fn launch_priority_uses_only_winning_executables_and_valid_options() {
        let mut mounts = Mounts::default();
        assert!(mounts.claim(1, "other.exe", 1, &[1; 20]).unwrap());
        assert!(mounts.claim(1, "Bin/Game.EXE", 5, &[2; 20]).unwrap());
        assert!(!mounts.claim(0, "BIN/game.exe", 7, &[3; 20]).unwrap());
        assert_eq!(
            mounts.claim(0, "other.exe", 7, &[3; 19]),
            Err(super::INVALID_FILE_HASH)
        );
        let entry = |exe: &str| Entry {
            exe: exe.to_owned(),
            args: String::new(),
            working: String::new(),
        };
        let mut invalid = entry("other.exe");
        invalid.args = "\n".to_owned();
        let (chosen, path) = mounts
            .launch(vec![
                entry("missing.exe"),
                invalid,
                entry("bin/game.exe"),
                entry("other.exe"),
            ])
            .unwrap();
        assert_eq!(chosen.exe, "bin/game.exe");
        assert_eq!(path, std::path::Path::new(r"bin\game.exe"));
        assert_eq!(mounts.bytes, 6);
    }

    #[test]
    fn overlapping_base_files_only_count_and_download_the_last_version() {
        let mut m = Mounts::default();
        // Later base claims first. The DLC repeats the winning file.
        assert!(m.claim(1, "Data/patch.dat", 12, &[2; 20]).unwrap());
        assert!(!m.claim(0, "data\\PATCH.dat", 18, &[1; 20]).unwrap());
        assert!(m.claim(0, "common.dat", 40, &[9; 20]).unwrap());
        assert!(!m.claim(2, "DATA/Patch.dat", 12, &[2; 20]).unwrap());
        assert_eq!(m.bytes, 52);
        assert_eq!(
            m.claim(2, "Data/patch.dat", 12, &[2; 20]),
            Err(super::DUPLICATE_PATH)
        );
        assert!(!m.claim(3, "Data/patch.dat", 18, &[1; 20]).unwrap());
        assert!(m.claim(3, "other.dat", u64::MAX, &[3; 20]).is_err());
        assert_eq!(m.bytes, 52);
    }

    #[test]
    fn manifest_digest_must_be_a_complete_lowercase_sha1() {
        use sha1::{Digest, Sha1};
        let digest = Sha1::digest(b"abc");
        assert_eq!(
            super::manifest_hash(digest.to_vec(), 1).unwrap(),
            format!("{digest:x}")
        );
        for n in [0, 19, 21] {
            assert_eq!(
                super::manifest_hash(vec![0; n], 1),
                Err(super::INVALID_FILE_HASH)
            );
        }
    }

    #[test]
    fn a_partial_depot_cannot_be_hidden_by_the_size_of_another_depot() {
        assert!(super::check_payload(123, 10, [2, 8].into_iter()).is_ok());
        assert_eq!(
            super::check_payload(123, 10, [2].into_iter()),
            Err(super::INCOMPLETE_PAYLOAD)
        );
        assert!(super::check_payload(123, 10, [].into_iter()).is_err());
        assert_eq!(
            super::check_payload(0, 0, [].into_iter()),
            Err(super::MISSING_PAYLOAD)
        );
        assert!(super::check_payload(123, 0, [].into_iter()).is_ok());
        assert!(super::check_payload(123, 0, [u64::MAX, 1].into_iter()).is_err());
        let gib = 1u64 << 30;
        assert!(super::check_payload(123, 51 * gib, [7 * gib, 44 * gib].into_iter()).is_ok());
    }

    #[test]
    fn authenticated_plan_requires_a_single_grant_for_the_requested_app() {
        use steam_vent_proto::steammessages_clientserver_appinfo::cmsg_client_picsaccess_token_response::AppToken;
        let mut response = super::CMsgClientPICSAccessTokenResponse::default();
        assert_eq!(super::app_token(&response, 7, false), Ok(None));
        assert!(super::app_token(&response, 7, true).is_err());
        response.app_access_tokens.push(AppToken {
            appid: Some(7),
            access_token: Some(123),
            ..Default::default()
        });
        assert_eq!(super::app_token(&response, 7, true), Ok(Some(123)));
        assert!(super::app_token(&response, 8, true).is_err());
        response.app_denied_tokens.push(7);
        assert!(super::app_token(&response, 7, true).is_err());
        response.app_denied_tokens.clear();
        response
            .app_access_tokens
            .push(response.app_access_tokens[0].clone());
        assert!(super::app_token(&response, 7, true).is_err());
        response.app_access_tokens.pop();
        response.app_access_tokens[0].access_token = Some(0);
        assert_eq!(super::app_token(&response, 7, true), Ok(Some(0)));
        response.app_denied_tokens.push(7);
        assert!(super::app_token(&response, 7, true).is_err());
        response.app_denied_tokens.clear();
        response.app_access_tokens[0].access_token = None;
        assert!(super::app_token(&response, 7, true).is_err());
    }

    #[test]
    fn pics_waits_for_the_last_message_and_rejects_conflicting_parts() {
        use super::{merge_pics, CMsgClientPICSProductInfoResponse as Response};
        use steam_vent_proto::steammessages_clientserver_appinfo::cmsg_client_picsproduct_info_response::AppInfo;
        let part = Response {
            apps: vec![AppInfo {
                appid: Some(7),
                ..Default::default()
            }],
            response_pending: Some(true),
            ..Default::default()
        };
        let mut reply = Response {
            response_pending: Some(true),
            ..Default::default()
        };
        merge_pics(&mut reply, part.clone()).unwrap();
        assert!(reply.response_pending());
        assert_eq!(
            merge_pics(&mut reply, part.clone()),
            Err(super::PICS_UNEXPECTED)
        );
        merge_pics(&mut reply, Response::default()).unwrap();
        assert!(!reply.response_pending());
        assert_eq!(reply.apps, part.apps);
        assert!(merge_pics(&mut reply, Response::default()).is_err());
        for mut blocked in [
            Response {
                meta_data_only: Some(true),
                ..Default::default()
            },
            Response {
                unknown_appids: vec![7],
                ..Default::default()
            },
        ] {
            blocked.response_pending = Some(true);
            assert_eq!(
                merge_pics(&mut blocked, part.clone()),
                Err(super::PICS_INCOMPLETE)
            );
        }
    }

    #[test]
    fn installation_rejects_restricted_partial_or_ambiguous_pics_responses() {
        use steam_vent_proto::steammessages_clientserver_appinfo::cmsg_client_picsproduct_info_response::AppInfo;
        let data = br#""appinfo" { "depots" {
            "branches" { "public" { "buildid" "500" } }
            "10" { "manifests" { "public" "100" } }
        } }"#;
        let complete = super::CMsgClientPICSProductInfoResponse {
            apps: vec![AppInfo {
                appid: Some(7),
                buffer: Some(data.to_vec()),
                size: Some(data.len() as u32),
                ..Default::default()
            }],
            ..Default::default()
        };
        let install = |r: &super::CMsgClientPICSProductInfoResponse| {
            super::pics_plan(r, 7, "english", Some(Default::default()))
        };
        assert_eq!(install(&complete).unwrap().depots, [(10, 100)]);
        let mut restricted = complete.clone();
        restricted.apps[0].missing_token = Some(true);
        assert_eq!(install(&restricted).err(), Some(super::PICS_ACCESS));
        restricted.apps[0].missing_token = None;
        restricted.apps[0].only_public = Some(true);
        assert_eq!(install(&restricted).err(), Some(super::PICS_ACCESS));
        assert!(super::pics_plan(&restricted, 7, "english", None).is_ok());
        let mut reply = complete.clone();
        reply.apps[0].appid = Some(8);
        assert_eq!(install(&reply).err(), Some(super::PICS_UNEXPECTED));
        reply.apps[0].appid = Some(7);
        reply.response_pending = Some(true);
        assert_eq!(install(&reply).err(), Some(super::PICS_INCOMPLETE));
        reply.response_pending = None;
        reply.meta_data_only = Some(true);
        assert_eq!(install(&reply).err(), Some(super::PICS_INCOMPLETE));
        reply.meta_data_only = None;
        reply.unknown_appids.push(7);
        assert!(install(&reply).is_err());
        reply.unknown_appids.clear();
        reply.apps.push(complete.apps[0].clone());
        assert!(install(&reply).is_err());
        reply.apps.pop();
        reply.apps[0].size = Some(data.len() as u32 + 50);
        assert!(install(&reply).is_err());
        use sha1::{Digest, Sha1};
        reply.apps[0].sha = Some(Sha1::digest(data).to_vec());
        assert_eq!(install(&reply).unwrap().depots, [(10, 100)]);
        reply.apps[0].buffer.as_mut().unwrap().push(0);
        assert!(install(&reply).is_ok());
        reply.apps[0].size = Some(reply.apps[0].buffer().len() as u32);
        reply.apps[0].sha = Some(Sha1::digest(reply.apps[0].buffer()).to_vec());
        assert!(install(&reply).is_err());
        reply.apps[0].sha = Some(vec![0; 20]);
        assert!(install(&reply).is_err());
        reply.apps[0].sha = None;
        reply.apps[0].size = None;
        reply.apps[0].buffer =
            Some(br#""appinfo" { "depots" { "10" { "manifests" { "public" "100" } } } }"#.to_vec());
        assert!(install(&reply).is_err());
    }

    #[test]
    fn resumed_dlc_requires_the_same_user_game_and_all_previously_published_depots() {
        let access = Access {
            app: 7,
            owner: 42,
            owned_dlc: vec![20],
        };
        assert!(access.verify(&Target::Steam(7), 42).is_ok());
        assert!(access.verify(&Target::Steam(8), 42).is_err());
        assert!(access.verify(&Target::Steam(7), 43).is_err());
        let mut previous = Record {
            title: String::new(),
            target: Target::Steam(7),
            directory: "C:\\Games\\Example".into(),
            entry: Entry::default(),
            version: "500".into(),
            bytes: 42,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: String::new(),
        };
        let legacy = serde_json::to_value(&previous).unwrap();
        assert!(legacy.get("public_steam_dlc").is_none());
        let legacy: Record = serde_json::from_value(legacy).unwrap();
        assert!(require_installed_dlc(&legacy, &[], &[]).is_ok());
        previous.public_steam_dlc = vec![(20, 11), (20, 12)];
        let restored: Record =
            serde_json::from_slice(&serde_json::to_vec(&previous).unwrap()).unwrap();
        assert_eq!(require_installed_dlc(&restored, &[], &[]), Err(DLC_ACCESS));
        assert_eq!(
            require_installed_dlc(&restored, &[(20, 11), (21, 12)], &[]),
            Err(DLC_ACCESS)
        );
        assert!(require_installed_dlc(&restored, &[(20, 11), (20, 12), (21, 13)], &[]).is_ok());
        assert!(require_installed_dlc(&restored, &[(20, 11), (20, 13)], &[(20, 12)]).is_ok());
        assert!(require_installed_dlc(&restored, &[(21, 13)], &[(20, 11), (20, 12)]).is_err());
    }

    #[test]
    fn dlc_files_override_base_game_files_in_reverse_mount_order() {
        let mut m = Mounts::default();
        // Reverse mount order: DLC (depot 2) claims first, base (depot 0) skips.
        assert!(m.claim(2, "bin/game.exe", 10, &[2; 20]).unwrap());
        assert!(!m.claim(0, "Bin/Game.exe", 7, &[1; 20]).unwrap());
        assert!(m.claim(2, "dlc.dat", 4, &[3; 20]).unwrap());
        assert_eq!(m.bytes, 14);
        // Same depot duplicate path is always rejected.
        assert!(m.claim(2, "DLC.dat", 4, &[3; 20]).is_err());
        // Lower-priority duplicate across depots is ignored cleanly.
        assert!(!m.claim(1, "DLC.DAT", 5, &[4; 20]).unwrap());
        assert_eq!(m.bytes, 14);
    }

    #[test]
    fn zero_byte_steam_files_accept_empty_or_zero_sha1() {
        let empty = "da39a3ee5e6b4b0d3255bfef95601890afd80709";
        assert_eq!(super::manifest_hash(vec![], 0).unwrap(), empty);
        assert_eq!(super::manifest_hash(vec![0; 20], 0).unwrap(), empty);
        assert!(super::manifest_hash(vec![0; 20], 1).is_ok());
        assert!(super::manifest_hash(vec![], 1).is_err());
        assert_eq!(super::manifest_hash_bytes(&[], 0).unwrap(), super::EMPTY_SHA1);
        assert_eq!(
            super::manifest_hash_bytes(&[0; 20], 0).unwrap(),
            super::EMPTY_SHA1
        );
    }
    #[test]
    fn pics_keeps_only_the_public_build_for_an_owned_game() {
        use steam_cm_protocol::{library, pics::parse_app_info};
        let data = r#""appinfo" {
            "common" { "name" "Game" "type" "game" }
            "depots" { "branches" {
                "beta" { "buildid" "999" }
                "public" { "buildid" "42" }
            } }
        }"#;
        let app = parse_app_info(7, data.as_bytes()).unwrap();
        let games = library::merge_catalog_and_playtimes(vec![app], &Default::default());
        assert_eq!(games[0].public_build_id, Some(42));
        assert_eq!(anonymous_build(7, data.as_bytes()), Some(42));
        for bad in ["", "0", "-2", "+2", "1.5", "18446744073709551616"] {
            let bad = data.replace("42", bad);
            assert_eq!(
                parse_app_info(7, bad.as_bytes()).unwrap().public_build_id,
                None
            );
        }
        let beta = data.replace("public", "private");
        assert_eq!(
            parse_app_info(7, beta.as_bytes()).unwrap().public_build_id,
            None
        );
        let binary = b"\0appinfo\0\0common\0\x01name\0Game\0\x08\0depots\0\0branches\0\0public\0\x02buildid\0\x2a\0\0\0\x08\x08\x08\x08";
        assert_eq!(parse_app_info(7, binary).unwrap().public_build_id, Some(42));
    }

    #[test]
    fn steam_update_uses_the_newer_public_build_and_never_downgrades() {
        assert_eq!(update_available("98", Some(100), None), Some(true));
        assert_eq!(update_available("98", None, Some(100)), Some(true));
        assert_eq!(update_available("98", Some(97), Some(100)), Some(true));
        assert_eq!(update_available("98", Some(100), Some(97)), Some(true));
        assert_eq!(update_available("100", Some(100), Some(99)), Some(false));
        assert_eq!(update_available("101", Some(100), Some(99)), Some(false));
        assert_eq!(update_available("98", None, None), None);
        assert_eq!(update_available("unknown", Some(100), None), None);
    }

    #[test]
    fn owner_launch_fallback_guides_base_and_dlc_only_when_pics_omits_launch() {
        use steam_vent_proto::steammessages_clientserver_appinfo::cmsg_client_picsproduct_info_response::AppInfo;
        let response = |config: &str| {
            let data = r#""appinfo" {
                "appid" "7"
                CONFIG
                "depots" {
                    "branches" { "public" { "buildid" "500" } }
                    "10" { "manifests" { "public" "100" } }
                    "11" { "config" { "osarch" "32" } "manifests" { "public" "110" } }
                    "12" { "config" { "osarch" "64" } "manifests" { "public" "120" } }
                    "13" { "dlcappid" "20" "config" { "osarch" "32" } "manifests" { "public" "130" } }
                    "14" { "dlcappid" "20" "config" { "osarch" "64" } "manifests" { "public" "140" } }
                    "15" { "dlcappid" "21" "config" { "osarch" "32" } "manifests" { "public" "150" } }
                }
            }"#.replace("CONFIG", config);
            super::CMsgClientPICSProductInfoResponse {
                apps: vec![AppInfo {
                    appid: Some(7),
                    buffer: Some(data.into_bytes()),
                    ..Default::default()
                }],
                ..Default::default()
            }
        };
        let owner = || super::InstallHints {
            owned_dlc: &[20],
            launch: vec![
                super::LaunchEntry {
                    executable: "linux.exe".into(),
                    oslist: Some("linux".into()),
                    osarch: Some("64".into()),
                    ..Default::default()
                },
                super::LaunchEntry {
                    executable: "old.exe".into(),
                    osarch: Some("32".into()),
                    ..Default::default()
                },
            ],
        };
        let select = |config: &str| {
            super::pics_plan(&response(config), 7, "english", Some(owner())).unwrap()
        };
        let entries = |p: &super::Plan| {
            super::launches(p.launch.as_deref().unwrap_or_default(), p.architecture)
        };
        for config in ["", r#""config" { "installdir" "Game" }"#] {
            let p = select(config);
            assert_eq!(p.architecture, Some("32"));
            assert_eq!(p.depots, [(10, 100), (11, 110), (13, 130)]);
            assert_eq!(p.dlc, [(20, 13)]);
            assert_eq!(entries(&p)[0].exe, "old.exe");
        }
        let fresh = select(
            r#""config" { "launch" {
            "0" { "executable" "new.exe" "config" { "osarch" "64" } }
        } }"#,
        );
        assert_eq!(fresh.architecture, Some("64"));
        assert_eq!(fresh.depots, [(10, 100), (12, 120), (14, 140)]);
        assert_eq!(fresh.dlc, [(20, 14)]);
        assert_eq!(entries(&fresh)[0].exe, "new.exe");
        for restricted in [
            r#""config" { "launch" {} }"#,
            r#""config" { "launch" { "0" { "executable" "test.exe" "config" { "betakey" "test" } } } }"#,
        ] {
            assert!(entries(&select(restricted)).is_empty());
        }
        let mut denied = response("");
        denied.apps[0].only_public = Some(true);
        assert_eq!(
            super::pics_plan(&denied, 7, "english", Some(owner())).err(),
            Some(super::PICS_ACCESS)
        );
    }

    #[test]
    fn steam_launch_rejects_malformed_unicode_types_without_losing_valid_options() {
        let rows = ["optioя", "option", "option０", "Option42"].map(|kind| super::LaunchEntry {
            executable: "play.exe".into(),
            launch_type: Some(kind.into()),
            arguments: Some(kind.into()),
            ..Default::default()
        });
        let entries = super::launches(&rows, None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].args, "Option42");
    }

    #[test]
    fn x86_only_depots_and_native_x64_depots_never_overlap() {
        let text = r#""appinfo" {
            "config" { "launch" {
                "0" { "type" "default" "executable" "bin/shared.exe" "arguments" "--x86" "config" { "osarch" "32" } }
                "1" { "type" "none" "executable" "bin/shared.exe" "arguments" "--x64" "config" { "osarch" "64" } }
                "2" { "executable" "beta.exe" "config" { "betakey" "test" } }
                "3" { "executable" "mac.exe" "config" { "oslist" "macos" } }
            } }
            "depots" {
                "10" { "manifests" { "public" "1" } }
                "11" { "config" { "osarch" "32" "oslist" "Windows" } "manifests" { "public" "2" } }
                "12" { "config" { "osarch" "64" "oslist" "windows" } "manifests" { "public" "3" } }
            }
        }"#;
        let both = plan(text.as_bytes(), "english", 7, &[]).unwrap();
        assert_eq!(both.depots, vec![(10, 1), (12, 3)]);
        let rows = both.launch.as_ref().unwrap();
        let entries = super::launches(rows, both.architecture);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].args, "--x64");
        assert_eq!(super::launches(rows, None)[0].args, "--x64");
        let old = text.replace(
            "\"12\" { \"config\"",
            "\"12\" { \"optional\" \"1\" \"config\"",
        );
        let legacy = plan(old.as_bytes(), "english", 7, &[]).unwrap();
        assert_eq!(legacy.depots, vec![(10, 1), (11, 2)]);
        let entries = super::launches(legacy.launch.as_ref().unwrap(), legacy.architecture);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].args, "--x86");
    }

    #[test]
    fn installed_game_uses_next_supported_executable_if_default_is_missing() {
        use super::LaunchEntry;
        let row = |exe: &str| LaunchEntry {
            executable: exe.into(),
            oslist: Some("Windows".into()),
            ..Default::default()
        };
        let mut game = steam_cm_protocol::ProtocolGame {
            appid: 7,
            public_build_id: None,
            name: "Example".into(),
            playtime_forever: 0,
            rtime_last_played: 0,
            app_type: None,
            img_icon_url: None,
            installdir: None,
            launch: vec![
                LaunchEntry {
                    launch_type: Some("default".into()),
                    ..row("missing.exe")
                },
                LaunchEntry {
                    workingdir: Some("../other".into()),
                    ..row("unsafe.exe")
                },
                LaunchEntry {
                    workingdir: Some(".\\".into()),
                    ..row("\"Game.exe\"")
                },
            ],
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Game.exe"), b"fixture").unwrap();
        let entry = super::super::steam_entry(&game, dir.path(), None).unwrap();
        assert_eq!(entry.exe, "Game.exe");
        assert!(entry.working.is_empty());
        game.launch = ["32", "64"]
            .map(|arch| LaunchEntry {
                osarch: Some(arch.into()),
                arguments: Some(arch.into()),
                ..row("Game.exe")
            })
            .into();
        let installed = super::launches(&game.launch, Some("32")).pop().unwrap();
        assert_eq!(
            super::super::steam_entry(&game, dir.path(), None)
                .unwrap()
                .args,
            "64"
        );
        assert_eq!(
            super::super::steam_entry(&game, dir.path(), Some(&installed))
                .unwrap()
                .args,
            "32"
        );
        // An update can change the arguments without changing the active
        // x86 executable. A leftover x64 copy must not become the default.
        std::fs::write(dir.path().join("Old64.exe"), b"old").unwrap();
        game.launch[1].executable = "Old64.exe".into();
        game.launch[0].arguments = Some("revised".into());
        let current = super::super::steam_entry(&game, dir.path(), Some(&installed)).unwrap();
        assert_eq!(current.exe, "Game.exe");
        assert_eq!(current.args, "revised");
    }

    #[test]
    fn only_windows_public_depots() {
        let text = br#""appinfo" { "depots" {
        "10" { "manifests" { "public" { "gid" "123" } } }
        "11" { "config" {"oslist" "linux"} "manifests" { "public" "456" } }
        "12" { "config" {"language" "russian"} "manifests" { "public" "789" } }
        "13" { "config" {"language" "english"} "manifests" { "public" "88" } }
        "14" { "dlcappid" "200" "manifests" { "public" "100" } }
        "branches" { "public" { "buildid" "500" } }
        } }"#;
        let info = plan(text, "russian", 7, &[]).unwrap();
        assert_eq!(anonymous_build(7, text), Some(500));
        assert_eq!(info.build, "500");
        assert_eq!(info.depots, vec![(10, 123), (12, 789)]);
        assert_eq!(
            plan(text, "japanese", 7, &[]).unwrap().depots,
            vec![(10, 123), (13, 88)]
        );
    }
    #[test]
    fn update_sources_are_read_only_and_confined_to_nonshared_files() {
        use std::{fs, io::Write};
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old.bin");
        fs::write(&old, b"saved").unwrap();
        let open = |name| super::installed_source(root.path(), name);
        assert!(open("old.bin")
            .unwrap()
            .unwrap()
            .write_all(b"oops")
            .is_err());
        assert_eq!(fs::read(&old).unwrap(), b"saved");
        assert!(open("missing.bin").unwrap().is_none());
        assert!(open("../other/game.bin").is_err());
        assert!(open("C:/unrelated").is_err());
        fs::hard_link(&old, root.path().join("link.bin")).unwrap();
        assert!(open("link.bin").is_err());
    }

    #[test]
    #[ignore = "anonymous Steam CDN, one small text file in an isolated temporary directory"]
    fn public_cdn_transfer() {
        use std::sync::{atomic::Ordering, Arc};
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(90), async {
                    // Valve's publicly distributed TF2 dedicated server. No user login, no launch.
                    let id = 232250;
                    let c = connect(None).await.unwrap();
                    let p = metadata(&c, id, "english", None).await.unwrap();
                    let client = steam_cdn::CDNClient::discover(Arc::new(c)).await.unwrap();
                    for (depot, gid) in p.depots {
                        let Ok(Some(key)) = client.get_depot_decryption_key(id, depot).await else {
                            continue;
                        };
                        let code = client
                            .get_manifest_request_code(id, depot, gid)
                            .await
                            .unwrap();
                        let manifest = client
                            .get_manifest(id, depot, gid, Some(code), Some(key))
                            .await
                            .unwrap();
                        assert_eq!((manifest.depot_id(), manifest.manifest_gid()), (depot, gid));
                        if manifest.files().iter().any(|f| f.flags() & 512 != 0) {
                            continue;
                        }
                        let Some(f) = manifest.files().iter().find(|f| {
                            f.flags() & 64 == 0
                                && (1..=16_384).contains(&f.size())
                                && f.full_path().to_ascii_lowercase().ends_with(".txt")
                        }) else {
                            continue;
                        };
                        let dir = tempfile::tempdir().unwrap();
                        let rel = super::relative(&f.full_path()).unwrap();
                        let path = super::checked(dir.path(), &rel).unwrap();
                        let hash = super::manifest_hash(f.sha_content(), f.size()).unwrap();
                        let meter = super::super::tests::progress();
                        // Fully overlapping depots exercise the production
                        // preflight with real filenames and chunk metadata.
                        let (mounts, included) = super::mounted_files(
                            &[&manifest, &manifest, &manifest], &meter,
                        ).unwrap();
                        assert_eq!(mounts.bytes, manifest.original_size());
                        assert!(included[0].iter().all(|v| !v));
                        // In reverse mount order the last depot wins, even
                        // when its contents match both base depots exactly.
                        assert!(included[1].iter().all(|v| !v));
                        assert!(included[2].iter().zip(manifest.files())
                            .all(|(&active, file)| active == (file.flags() & 64 == 0)));
                        let cb = super::logical_progress(&meter);
                        let client = client.with_rate_limiter(meter.limit.clone())
                            .with_only_files(Arc::new([f.full_path()].into_iter().collect()));
                        client
                            .download_from_manifest(
                                &manifest,
                                key,
                                dir.path(),
                                true,
                                Some(meter.stop.clone()),
                                Some(cb),
                            )
                            .await
                            .unwrap();
                        assert!(super::valid_file(&path, f.size(), &hash, &meter).unwrap());
                        let transferred = meter.transferred();
                        assert!(transferred > 0);
                        let logical = manifest.original_size();
                        let size = f.size();
                        assert_eq!(meter.done.load(Ordering::Relaxed), logical);
                        let before = std::fs::read(&path).unwrap();
                        let stage = tempfile::tempdir().unwrap();
                        let staged = stage.path().join(&rel);
                        // A partial with a bad checksum must be repaired from the
                        // good installation without another network response.
                        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
                        std::fs::write(&staged, vec![0xA5; before.len()]).unwrap();
                        meter.done.store(0, Ordering::Relaxed);
                        client.download_reusing(manifest, key, stage.path(), Some(meter.stop.clone()),
                            Some(super::logical_progress(&meter)), &|name| super::installed_source(dir.path(), name)).await.unwrap();
                        assert_eq!(meter.transferred(), transferred);
                        // Only the selected file is reported by the seeded API.
                        // Other files were already accounted for during preflight.
                        assert_eq!(meter.done.load(Ordering::Relaxed), size);
                        assert_eq!(std::fs::read(&staged).unwrap(), before);
                        assert_eq!(std::fs::read(&path).unwrap(), before);
                        println!("Steam CDN: {transferred} received bytes, {size} verified, 0 extra bytes on repair");
                        return;
                    }
                    panic!("No tiny public text fixture available");
                })
                .await
                .unwrap()
            });
    }

    #[test]
    #[ignore = "anonymous Steam PICS metadata for Rust, no content download"]
    fn public_rust_pics() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(60), async {
                    let c = connect(None).await.unwrap();
                    // Use the installer metadata path, including the strict token,
                    // identity, checksum and Windows checks. No depot requests.
                    let p = super::metadata(&c, 252490, "russian", Some(Default::default()))
                        .await
                        .unwrap();
                    assert!(!p.build.is_empty());
                    assert!(p.dlc.is_empty());
                    for id in [252494, 252495] {
                        assert!(p.depots.iter().any(|&(d, gid)| d == id && gid != 0));
                    }
                    let entries = super::launches(p.launch.as_deref().unwrap_or_default(), None);
                    assert!(entries.iter().any(|e| e.validate().is_ok_and(|path| path
                        .as_os_str()
                        .eq_ignore_ascii_case(std::ffi::OsStr::new("Rust.exe")))));
                    println!(
                        "Rust build {} • {} Windows depots • Rust.exe",
                        p.build,
                        p.depots.len()
                    );
                })
                .await
                .unwrap()
            });
    }

    #[test]
    #[ignore = "read-only public Steam product metadata"]
    fn public_app_plans() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(60), async {
                    let c = connect(None).await.unwrap();
                    for id in [730, 440, 252490, 1091500] {
                        let p = metadata(&c, id, "russian", None).await.unwrap();
                        assert!(!p.depots.is_empty());
                        println!("{id}: {} depots", p.depots.len());
                    }
                })
                .await
                .unwrap()
            });
    }
}

pub(super) fn update_available(
    installed: &str,
    owner: Option<u64>,
    anonymous: Option<u64>,
) -> Option<bool> {
    let installed = installed.parse::<u64>().ok().filter(|n| *n > 0)?;
    let latest = owner.max(anonymous).filter(|n| *n > 0)?;
    Some(latest > installed)
}

fn anonymous_build(id: u32, data: &[u8]) -> Option<u64> {
    // Branch metadata may be public even when all game depots are hidden.
    if let Some(app) = steam_cm_protocol::pics::parse_app_info(id, data) {
        return app.public_build_id;
    }
    // Keep supporting depot-only replies without the catalog's common section.
    let build = plan(data, "english", id, &[]).ok()?.build;
    if !build.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    build.parse().ok().filter(|n| *n > 0)
}

pub(super) async fn public_builds(ids: Vec<u32>) -> std::collections::HashMap<u32, u64> {
    use futures_util::StreamExt;
    let mut versions = std::collections::HashMap::new();
    if ids.is_empty() {
        return versions;
    }
    let Ok(c) = connect(None).await else {
        return versions;
    };
    for group in ids.chunks(12) {
        let mut stream = std::pin::pin!(
            c.job_multi::<_, CMsgClientPICSProductInfoResponse>(CMsgClientPICSProductInfoRequest {
                apps: group
                    .iter()
                    .map(|id| AppInfo {
                        appid: Some(*id),
                        only_public_obsolete: Some(true),
                        ..Default::default()
                    })
                    .collect(),
                single_response: Some(true),
                ..Default::default()
            })
        );
        while let Ok(Some(Ok(response))) =
            tokio::time::timeout(Duration::from_secs(10), stream.next()).await
        {
            let pending = response.response_pending();
            for app in response.apps {
                let id = app.appid();
                if !group.contains(&id) {
                    continue;
                }
                if let Some(build) = anonymous_build(id, app.buffer()) {
                    let latest = versions.entry(id).or_insert(build);
                    *latest = (*latest).max(build);
                }
            }
            if !pending {
                break;
            }
        }
    }
    versions
}
