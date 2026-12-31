use super::*;
use egs_api::{
    api::error::EpicAPIError,
    api::types::{
        asset_manifest::{AssetManifest, Element},
        download_manifest::DownloadManifest,
    },
    EpicGames,
};
use sha1::{Digest, Sha1};
use std::collections::BTreeSet;

// Requested tags may include placeholders for packages absent from this
// build. Protect only previously matched names from silent disappearance.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Packages {
    requested: BTreeSet<String>,
    confirmed: BTreeSet<String>,
    // DASH choices describe optional *groups*. Newly added unknown tags
    // remain required, unlike an allowlist taken from an EGL installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excluded: Option<u32>,
    // The verified DASH receipt may outlive the launcher that wrote .item.
    // Do not write to that launcher's metadata or reapply an old selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external: Option<String>,
    // Only while adopting a pre-existing game without a tag list.
    #[serde(skip)]
    recover_dir: Option<PathBuf>,
    #[serde(skip)]
    fresh: bool,
    // Guard the previous installation until the journal commits. This is
    // not part of the selection published for subsequent repairs.
    #[serde(skip)]
    before: Option<selection::Baseline>,
}

const CHANGED: &str =
    "Состав игры Epic Games изменился. Проверьте выбранные компоненты и повторите обновление";

impl Packages {
    pub(super) fn is_change(&self) -> bool {
        self.before.is_some()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.requested.is_empty()
            && self.confirmed.is_empty()
            && self.excluded.is_none()
            && self.external.is_none()
    }

    fn resolve(
        app: &str,
        dir: &Path,
        previous: Option<&Record>,
        external: Option<BTreeSet<String>>,
    ) -> Result<Self> {
        let mut saved = previous
            .filter(|r| {
                !r.removed
                    && r.directory == dir
                    && matches!(&r.target, Target::Epic(key) if key == app)
            })
            .map(|r| r.epic_packages.clone())
            .unwrap_or_default();
        if let Some(requested) = external {
            saved.excluded = None;
            saved.confirmed.retain(|tag| requested.contains(tag));
            saved.requested = requested;
        }
        if saved.excluded.is_some_and(|mask| {
            mask == 0 || !saved.requested.is_empty() || !selection::allowed(app, mask)
        }) || saved.requested.len() > 4096
            || saved.requested.iter().any(|tag| !manifest::usable(tag))
            || saved.confirmed.contains("")
            || !saved.confirmed.is_subset(&saved.requested)
        {
            return Err(CHANGED);
        }
        Ok(saved)
    }

    pub(super) fn read(app: &str, dir: &Path, previous: Option<&Record>) -> Result<Self> {
        Self::from_installation(app, dir, previous, library::epic_installation(app, dir)?)
    }

    fn current(app: &str, dir: &Path) -> Result<Self> {
        let record = transaction::record(&registry(), &Target::Epic(app.to_owned()))?;
        Self::read(app, dir, record.as_ref())
    }

    pub(super) fn confirm(&self, app: &str, dir: &Path) -> Result<()> {
        if let Some(before) = &self.before {
            return before.check(app, dir);
        }
        self.require_same_selection(&Self::current(app, dir)?)
    }

    fn require_same_selection(&self, current: &Self) -> Result<()> {
        if self.fresh {
            return current.is_empty().then_some(()).ok_or(CHANGED);
        }
        if self.external != current.external
            || self.recover_dir != current.recover_dir
            || (self.recover_dir.is_none() && self.excluded != current.excluded)
            || self.requested != current.requested
            || !current.confirmed.is_subset(&self.confirmed)
        {
            return Err(CHANGED);
        }
        Ok(())
    }
}

mod delivery;
mod launch;
mod manifest;
mod mirrors;
mod ownership;
mod pending;
mod probe;
pub(crate) use probe::{alias_current, confirm_alias};
mod protection;
pub(super) use protection::{check_change, check_write_relative, check_write_root};
mod selection;
pub(crate) use selection::{
    components, installed_components, supports_components, Choice, Components,
};
pub(crate) mod reader;

pub(crate) fn matches_item(app: &str, item: &serde_json::Value) -> bool {
    let Some(name) = item["AppName"].as_str().filter(|v| !v.is_empty()) else {
        return false;
    };
    if item
        .get("bIsIncompleteInstall")
        .is_some_and(|v| v.as_bool() != Some(false))
        || (!item["MainGameAppName"].is_null() && item["MainGameAppName"] != name)
    {
        return false;
    }
    let Some((namespace, rest)) = app.split_once(':') else {
        return app == name;
    };
    let Some((product, artifact)) = rest.split_once(':') else {
        return false;
    };
    let matches_id = |primary: &str, alias: &str, expected: &str| {
        !expected.is_empty()
            && (item[primary] == expected || item[alias] == expected)
            && (item[primary].is_null() || item[primary] == expected)
            && (item[alias].is_null() || item[alias] == expected)
    };
    artifact == name
        && matches_id("CatalogNamespace", "NamespaceId", namespace)
        && matches_id("CatalogItemId", "ItemId", product)
}

// A local manifest can only establish that an installation appears to be
// present. Never return command-line options or an Entry for launching it.
// prepare_game still requires a fresh authorized descriptor and verified hash.
#[derive(Clone)]
pub(crate) struct InstallHint {
    exe: String,
    version: String,
    pub(crate) artifact: String,
    pub(crate) digest: [u8; 32],
}
impl InstallHint {
    pub(crate) fn read(data: &[u8]) -> Option<Self> {
        let meta = if data
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(data)
            .trim_ascii_start()
            .starts_with(b"{")
        {
            if data.len() > 4 * 1024 * 1024 {
                return None;
            }
            manifest::parse(data)?
        } else {
            let payload = reader::payload(data, 128 * 1024 * 1024, manifest::LATEST_GAME_VERSION)?;
            let mut body = reader::Reader(&payload);
            let meta = manifest::binary_metadata(&mut body)?;
            // Require all remaining BuildPatch sections, without allocating
            // hundreds of thousands of chunks on the library loading path.
            body.section(0)?;
            body.section(2)?;
            body.section(3)?;
            body.finish()?;
            meta
        };
        if meta.app_name_string.trim().is_empty() || meta.build_version_string.is_empty() {
            return None;
        }
        Some(Self {
            exe: meta.launch_exe_string,
            version: meta.build_version_string,
            artifact: meta.app_name_string,
            digest: <sha2::Sha256 as sha2::Digest>::digest(data).into(),
        })
    }

    pub(crate) fn matches_executable(&self, reported: &str) -> bool {
        match (relative(reported), relative(&self.exe)) {
            (Ok(a), Ok(b)) => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
            _ => false,
        }
    }

    pub(crate) fn into_metadata(self) -> (String, String) {
        (self.exe, self.version)
    }

    pub(crate) fn present(&self, dir: &Path, version: Option<&str>) -> bool {
        if version.is_some_and(|s| s != self.version) {
            return false;
        }
        let entry = Entry {
            exe: self.exe.clone(),
            args: String::new(),
            working: String::new(),
        };
        entry
            .resolve(dir)
            .is_some_and(|(path, _)| path.metadata().is_ok_and(|m| m.len() > 0))
    }
}

pub(super) fn local_entry(app: &str, dir: &Path) -> Option<(Entry, String)> {
    storage::check_root(dir).ok()?;
    // Import and version probes use the same catalog and path checks as
    // discovery. Local command lines must never reach the launch record.
    let (exe, version) = library::epic_installed_entry(app, dir)?;
    let entry = Entry {
        exe,
        ..Default::default()
    };
    entry.resolve(dir)?;
    Some((entry, version))
}

const MAX_CHUNK: usize = 16 * 1024 * 1024;
const MAX_CHUNK_BODY: usize = MAX_CHUNK + 4096;
const MAX_MANIFEST: usize = 64 * 1024 * 1024;
const CDN_TIMEOUT: Duration = Duration::from_secs(30);

fn source_url(mut url: url::Url) -> Option<url::Url> {
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let h = url.host_str()?;
    (h.ends_with(".epicgames.com")
        || h.ends_with(".epicgamescdn.com")
        || h.eq_ignore_ascii_case("egdownload.fastly-edge.com")
        || h.ends_with(".fastly-edge.com") && h.starts_with("egdownload")
        || (h.starts_with("epicgames-")
            && (h.ends_with(".akamaized.net") || h.ends_with(".fastly.net"))))
    .then_some(url)
}
fn cdn_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CDN_TIMEOUT)
        .build()
        .map_err(|_| "Нет соединения с Epic Games")
}
fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn digest_matches(data: &[u8], expected: &str) -> bool {
    expected.len() == 40 && format!("{:x}", Sha1::digest(data)).eq_ignore_ascii_case(expected)
}

// Validate the payload against the authorized manifest before caching a chunk.
// Read only the declared payload and cap decompression even for legacy headers.
pub(crate) fn decode_chunk(data: &[u8], guid: &str, expected: Option<&str>) -> Option<Vec<u8>> {
    if word(data, 0)? != 2986228386 {
        return None;
    }
    let version = word(data, 4)?;
    let header = word(data, 8)? as usize;
    let size = word(data, 12)? as usize;
    let min = match version {
        1 => 41,
        2 => 62,
        3 => 66,
        4 => 98,
        _ => return None,
    };
    if header < min || size > MAX_CHUNK || header.checked_add(size)? != data.len() {
        return None;
    }
    let id = format!(
        "{:08x}{:08x}{:08x}{:08x}",
        word(data, 16)?,
        word(data, 20)?,
        word(data, 24)?,
        word(data, 28)?
    );
    if !guid.eq_ignore_ascii_case(&id) {
        return None;
    }
    let limit = if version >= 3 {
        word(data, 62)? as usize
    } else {
        MAX_CHUNK
    };
    if limit == 0 || limit > MAX_CHUNK {
        return None;
    }
    let payload = &data[header..];
    let bytes = match data[40] {
        0 => payload.to_vec(),
        1 => {
            let mut decoded = Vec::new();
            flate2::read::ZlibDecoder::new(payload)
                .take((limit + 1) as u64)
                .read_to_end(&mut decoded)
                .ok()?;
            decoded
        }
        _ => return None,
    };
    if bytes.len() > limit || (version >= 3 && bytes.len() != limit) {
        return None;
    }
    if let Some(hash) = expected.filter(|s| s.bytes().any(|b| b != b'0')) {
        if !digest_matches(&bytes, hash) {
            return None;
        }
    } else if version >= 2 && data[61] & 2 != 0 && Sha1::digest(&bytes)[..] != data[41..61] {
        return None;
    }
    Some(bytes)
}

async fn append_body(buf: &mut Vec<u8>, bytes: &[u8], progress: &Progress) -> Result<bool> {
    // Charge retries and invalid responses too. Reserve small increments from
    // the same bucket on every stream so changes take effect mid-response.
    progress.received(bytes.len() as u64);
    let mut left = bytes.len() as u64;
    while left != 0 {
        progress.check()?;
        let rate = progress.limit.rate();
        if rate == 0 {
            break;
        }
        let step = left.min((rate / 20).max(1));
        progress.limit.acquire(step).await;
        left -= step;
    }
    progress.check()?;
    if buf.len().saturating_add(bytes.len()) > MAX_CHUNK_BODY {
        return Ok(false);
    }
    buf.extend_from_slice(bytes);
    Ok(true)
}

async fn chunk(
    client: &reqwest::Client,
    url: url::Url,
    guid: &str,
    expected: Option<&str>,
    progress: &Progress,
) -> Result<Option<Vec<u8>>> {
    // Use a per-chunk idle/stall timeout rather than a 30s total-body deadline
    // so slow healthy connections downloading 16 MiB chunks do not time out.
    let Ok(Ok(mut response)) = tokio::time::timeout(CDN_TIMEOUT, client.get(url).send()).await
    else {
        return Ok(None);
    };
    if !response.status().is_success() {
        return Ok(None);
    }
    let hard_cap = Duration::from_secs(300);
    let started_total = Instant::now();
    let mut buf = Vec::new();
    loop {
        progress.check()?;
        let remaining_cap = hard_cap.saturating_sub(started_total.elapsed());
        if remaining_cap.is_zero() {
            return Ok(None);
        }
        let idle = Duration::from_secs(25).min(remaining_cap);
        match tokio::time::timeout(idle, response.chunk()).await {
            Ok(Ok(Some(bytes))) => {
                if !append_body(&mut buf, &bytes, progress).await? {
                    return Ok(None);
                }
            }
            Ok(Ok(None)) => break,
            _ => return Ok(None),
        }
    }
    Ok(decode_chunk(&buf, guid, expected))
}

#[cfg(test)]
fn checked_manifest(
    data: Vec<u8>,
    name: &str,
    asset: &Element,
    uri: url::Url,
) -> Option<DownloadManifest> {
    checked_selected_manifest(
        &data,
        name,
        asset,
        uri,
        selection::Mode::Existing(&Packages::default()),
    )
    .ok()?
    .map(|(m, _, _)| m)
}

const UNSUPPORTED_MANIFEST: &str = "Эта версия манифеста Epic пока не поддерживается";
const WRONG_BUILD: &str = "Манифест Epic Games не соответствует заявленной версии игры";

fn checked_selected_manifest(
    data: &[u8],
    name: &str,
    asset: &Element,
    uri: url::Url,
    mode: selection::Mode<'_>,
) -> Result<Option<(DownloadManifest, Packages, Option<Components>)>> {
    if asset.app_name != name || data.len() > MAX_MANIFEST || !digest_matches(data, &asset.hash) {
        return Ok(None);
    }
    // Every mirror of this asset is pinned to the same bytes. Once those
    // bytes match, another copy cannot make an unsupported layout readable.
    let Some((mut m, selected, components)) = mode.read(data, name, &asset.hash)? else {
        return Err(UNSUPPORTED_MANIFEST);
    };
    if !asset.build_version.trim().is_empty() && asset.build_version != m.build_version_string {
        return Err(WRONG_BUILD);
    }
    // Publishers can use an internal name or GUID in BuildPatch. Only trust
    // that alias when the authenticated asset pins both these exact bytes
    // and this version. Launch with the catalog artifact, as Epic expects.
    if m.app_name_string != name {
        if m.app_name_string.trim().is_empty() || asset.build_version.trim().is_empty() {
            return Err(WRONG_BUILD);
        }
        name.clone_into(&mut m.app_name_string);
    }
    let Some(uri) = mirrors::root(uri) else {
        return Ok(None);
    };
    m.custom_fields.get_or_insert_with(Default::default).insert(
        "SourceURL".into(),
        uri.as_str().trim_end_matches('/').into(),
    );
    Ok(Some((m, selected, components)))
}

struct Download {
    manifest: DownloadManifest,
    selected: Packages,
    components: Option<Components>,
    mirrors: Arc<mirrors::Mirrors>,
    client: reqwest::Client,
}

const MANIFEST_TIMEOUT: &str =
    "Epic Games не ответил вовремя. Проверьте подключение и продолжите загрузку";

// Bound authorization and all mirror attempts together. A stalled metadata
// request holds the sole download worker, even when other stores are online.
async fn bounded_manifest<T>(
    limit: Duration,
    request: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(limit, request)
        .await
        .map_err(|_| MANIFEST_TIMEOUT)?
}

async fn game_manifest(
    api: &mut EpicGames,
    app: &str,
    mode: selection::Mode<'_>,
) -> Result<Download> {
    let meta = authorized_assets(api, app).await?;
    let owner = api.user_details().account_id;
    load_manifest(meta, app, owner.as_deref(), mode, launch::install_manifest).await
}

// egs-api interpolates these values directly into path segments.
pub(crate) fn valid_asset_part(s: &str) -> bool {
    !s.trim().is_empty()
        && !matches!(s, "." | "..")
        && !s.contains([':', '/', '\\', '?', '#', '%'])
        && !s.chars().any(char::is_control)
}

fn asset_identity(app: &str) -> Result<(&str, &str, &str)> {
    let mut parts = app.splitn(3, ':');
    let (Some(ns), Some(id), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(PATH_ERROR);
    };
    if ![ns, id, name].into_iter().all(valid_asset_part) {
        return Err(PATH_ERROR);
    }
    Ok((ns, id, name))
}

async fn authorized_assets(api: &mut EpicGames, app: &str) -> Result<AssetManifest> {
    request_assets(api, asset_identity(app)?)
        .await
        .map_err(|_| "Нет доступа к установке Epic Games. Проверьте лицензию и вход")
}

type AssetResponse = std::result::Result<AssetManifest, EpicAPIError>;

async fn request_assets(api: &mut EpicGames, (ns, id, name): (&str, &str, &str)) -> AssetResponse {
    // Keep the default route explicit. egs-api records the supplied arguments
    // on AssetManifest, leaving omitted defaults unset in the response.
    api.try_asset_manifest(
        Some("Windows".into()),
        Some("Live".into()),
        Some(ns.into()),
        Some(id.into()),
        Some(name.into()),
    )
    .await
}

fn manifest_urls(element: &Element) -> Vec<url::Url> {
    let mut urls = Vec::new();
    if usable_digest(Some(&element.hash)).is_none()
        || !element.hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return urls;
    }
    for mirror in &element.manifests {
        let Some(mut url) = source_url(mirror.uri.clone()) else {
            continue;
        };
        for param in &mirror.query_params {
            url.query_pairs_mut().append_pair(&param.name, &param.value);
        }
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    urls
}

async fn load_manifest(
    meta: AssetManifest,
    app: &str,
    owner: Option<&str>,
    mode: selection::Mode<'_>,
    cached: impl Fn(&str) -> Option<Vec<u8>>,
) -> Result<Download> {
    let name = app.rsplit_once(':').ok_or(PATH_ERROR)?.1;
    let mut error = "Не удалось загрузить и проверить список файлов Epic Games";
    for element in meta.elements.into_iter().filter(|e| e.app_name == name) {
        let urls = manifest_urls(&element);
        if urls.is_empty() {
            continue;
        }
        // The picker already pinned the exact build. A newer manifest
        // cannot be applied to that choice, even if its download succeeds.
        if let Err(e) = mode.check_hash(&element.hash) {
            error = e;
            continue;
        }
        let cache_key = pending::key(owner, app, &element);
        match load_element(&element, &urls, cache_key.as_deref(), mode, &cached).await {
            Ok(Some(download)) => return Ok(download),
            Ok(None) => {}
            Err(e @ (UNSUPPORTED_MANIFEST | WRONG_BUILD)) => error = e,
            Err(e) => return Err(e),
        }
    }
    Err(error)
}

async fn load_element(
    element: &Element,
    urls: &[url::Url],
    cache_key: Option<&str>,
    mode: selection::Mode<'_>,
    cached: impl Fn(&str) -> Option<Vec<u8>>,
) -> Result<Option<Download>> {
    // Never pass account headers to the CDN. Stop at the first matching,
    // verified mirror instead of downloading every replica of the manifest.
    let client = cdn_client()?;
    let mut local = cache_key;
    for url in urls {
        // Look up only after retrieving fresh authorization and mirrors.
        // A hit still passes the identical digest, entry and plan checks.
        let parse = |raw: Vec<u8>, from_disk: bool| -> Result<Option<Download>> {
            let Some((manifest, selected, components)) =
                checked_selected_manifest(&raw, &element.app_name, element, url.clone(), mode)?
            else {
                return Ok(None);
            };
            let mirrors = Arc::new(mirrors::Mirrors::new(url, urls)?);
            if let Some(key) = cache_key {
                if components.is_some() {
                    pending::store(key.to_owned(), raw);
                } else if !from_disk {
                    launch::remember(key, &manifest, raw);
                }
            }
            Ok(Some(Download {
                manifest,
                selected,
                components,
                mirrors,
                client: client.clone(),
            }))
        };
        if let Some(key) = local.take() {
            if matches!(
                mode,
                selection::Mode::Confirmed(_) | selection::Mode::Imported(_, _)
            ) {
                if let Some(raw) = pending::take(key) {
                    if let Some(download) = parse(raw, false)? {
                        return Ok(Some(download));
                    }
                }
            }
            if let Some(raw) = cached(key) {
                if let Some(download) = parse(raw, true)? {
                    return Ok(Some(download));
                }
            }
        }
        let Ok(mut response) = client.get(url.clone()).timeout(CDN_TIMEOUT).send().await else {
            continue;
        };
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|s| s > MAX_MANIFEST as u64)
        {
            continue;
        }
        let mut buf = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(data)) if buf.len() + data.len() <= MAX_MANIFEST => {
                    buf.extend_from_slice(&data)
                }
                Ok(None) => {
                    if let Some(download) = parse(buf, false)? {
                        return Ok(Some(download));
                    }
                    break;
                }
                _ => break,
            }
        }
    }
    Ok(None)
}

// Keep the verified image open without write or delete sharing while the
// exchange code is in flight. Validate the path again immediately before spawn.
struct VerifiedImage {
    handle: fs::File,
    root: PathBuf,
    rel: PathBuf,
}

impl VerifiedImage {
    fn for_launch(
        root: &Path,
        entry: &Entry,
        size: u64,
        hash: &str,
        installed: Option<(PathBuf, u64, String)>,
        deadline: launch::Deadline,
    ) -> Result<Self> {
        let rel = entry.validate()?;
        // A pending manual update may still use the installed build, but
        // only its own executable can be authenticated by the old index.
        let (size, hash) = match &installed {
            Some((path, bytes, digest)) if path == &rel => (*bytes, digest.as_str()),
            _ => (size, hash),
        };
        Self::verify(root, rel, size, hash, deadline)
    }

    fn open(root: &Path, rel: &Path) -> Result<fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        storage::check_root(root)?;
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(checked(root, rel)?)
            .map_err(|_| "Закройте игру и дождитесь завершения обновления")?;
        file_info(&file).map_err(|_| PATH_ERROR)?;
        Ok(file)
    }

    fn verify(
        root: &Path,
        rel: PathBuf,
        size: u64,
        hash: &str,
        deadline: launch::Deadline,
    ) -> Result<Self> {
        deadline.check()?;
        let mut handle = Self::open(root, &rel)?;
        if handle.metadata().map_err(|_| DISK_ERROR)?.len() != size
            || !matches_contents_while(&mut handle, hash, None, || deadline.check())?
        {
            return Err("Версия файла запуска отличается. Обновите игру или проверьте файлы");
        }
        Ok(Self {
            handle,
            root: root.to_owned(),
            rel,
        })
    }

    fn current(&self) -> std::io::Result<fs::File> {
        let current =
            Self::open(&self.root, &self.rel).map_err(|_| std::io::ErrorKind::PermissionDenied)?;
        let saved = file_info(&self.handle)?;
        let live = file_info(&current)?;
        if saved.dwVolumeSerialNumber != live.dwVolumeSerialNumber
            || saved.nFileIndexHigh != live.nFileIndexHigh
            || saved.nFileIndexLow != live.nFileIndexLow
        {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(current)
    }
}

// No Debug or serialization of the command: it carries a short-lived secret.
pub(crate) struct PreparedGame {
    command: std::process::Command,
    image: VerifiedImage,
    deadline: launch::Deadline,
}

impl PreparedGame {
    pub(crate) fn executable(&self) -> &Path {
        &self.image.rel
    }

    fn ready(&self) -> std::io::Result<fs::File> {
        let check = || {
            self.deadline
                .check()
                .map_err(|_| std::io::ErrorKind::TimedOut)
        };
        check()?;
        if self.command.get_program() != self.image.root.join(&self.image.rel).as_os_str() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let current = self.image.current()?;
        check()?;
        Ok(current)
    }

    pub(crate) fn spawn(&mut self) -> std::io::Result<std::process::Child> {
        let _current = self.ready()?;
        self.command.spawn()
    }
}

pub(crate) fn prepare_game(
    api: Arc<EpicGames>,
    app: String,
    dir: PathBuf,
    language: Option<String>,
    extras: String,
) -> Result<PreparedGame> {
    let deadline = launch::Deadline::start();
    transaction::ready(&Target::Epic(app.clone()))?;
    let options = launch::Options::parse(language, &extras)?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let user = api.user_details();
        let deadline = deadline.for_session(user.expires_at)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Не удалось начать запуск Epic Games")?;
        rt.block_on(async move {
            tokio::time::timeout_at(deadline.0.into(), async move {
                let mut api = api.as_ref().clone();
                let account = user.account_id.ok_or("Войдите в Epic Games")?;
                super::storage::check_root(&dir)?;
                let info = launch::descriptor(&mut api, &app, &account, &dir, deadline).await?;
                deadline.check()?;
                let paths = info
                    .entry
                    .resolve(&dir)
                    .ok_or("Не найден файл запуска. Проверьте файлы игры")?;
                let installed = Record::load(&Target::Epic(app.clone()))
                    .filter(|r| !r.removed && r.directory == dir)
                    .and_then(|r| {
                        let rel = r.entry.validate().ok()?;
                        let inv = storage::read_index(&r).ok()?;
                        let (size, hash) = inv
                            .iter()
                            .find(|(p, _)| p.as_os_str().eq_ignore_ascii_case(rel.as_os_str()))?
                            .1
                            .clone();
                        Some((rel, size, hash))
                    });
                let image = VerifiedImage::for_launch(
                    &dir, &info.entry, info.size, &info.hash, installed, deadline,
                )?;
                deadline.check()?;
                let requested = Instant::now();
                let exchange = api
                    .try_game_token()
                    .await
                    .map_err(|_| "Epic Games не подтвердил запуск. Проверьте подключение аккаунта")?;
                let deadline = deadline.for_exchange(requested, exchange.expires_in_seconds);
                deadline.check()?;
                let command = options.command(
                    paths,
                    &info.entry.args,
                    &app,
                    &account,
                    user.display_name.as_deref(),
                    &exchange.code,
                )?;
                deadline.check()?;
                Ok(PreparedGame {
                    command,
                    image,
                    deadline,
                })
            })
            .await
            .map_err(|_| launch::TIMEOUT)?
        })
    }))
    .unwrap_or(Err("Не удалось прочитать данные запуска Epic Games"))
}
// A chunk digest only proves a complete chunk. Re-fetch slices and ranges
// without a digest. The final file hash remains mandatory for publication.
fn usable_digest(expected: Option<&str>) -> Option<&str> {
    expected.filter(|s| s.len() == 40 && s.bytes().any(|b| b != b'0'))
}

// A repair may scan gigabytes without finding a single reusable chunk.
// Count all reads as disk work, including rejected ranges, but leave
// completion to the caller once the digest or the replacement write succeeds.
fn read_candidate(
    file: &mut impl Read,
    mut remaining: &mut [u8],
    progress: &Progress,
) -> Result<bool> {
    while !remaining.is_empty() {
        progress.check()?;
        let size = remaining.len().min(256 * 1024);
        match file.read(&mut remaining[..size]) {
            Ok(0) => return Ok(false),
            Ok(n) => {
                progress.processed.fetch_add(n as u64, Ordering::Relaxed);
                remaining = &mut remaining[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(false),
        }
    }
    progress.check()?;
    Ok(true)
}

fn reuse_chunk(
    file: &mut fs::File,
    position: u64,
    length: usize,
    expected: Option<&str>,
    buf: &mut Vec<u8>,
    progress: &Progress,
) -> Result<bool> {
    use std::io::{Seek, SeekFrom};
    let Some(hash) = usable_digest(expected) else {
        return Ok(false);
    };
    if length == 0 || length > MAX_CHUNK {
        return Ok(false);
    }
    buf.resize(length, 0);
    if read_candidate(file, buf, progress)? && digest_matches(buf, hash) {
        return Ok(true);
    }
    file.seek(SeekFrom::Start(position))
        .map_err(|_| DISK_ERROR)?;
    Ok(false)
}

fn write_part(
    out: &mut impl Write,
    chunk: &[u8],
    start: usize,
    len: usize,
    progress: &Progress,
) -> Result<()> {
    let data = chunk
        .get(start..start.checked_add(len).ok_or(PATH_ERROR)?)
        .ok_or(PATH_ERROR)?;
    out.write_all(data).map_err(|_| DISK_ERROR)?;
    progress.advance(len as u64);
    Ok(())
}

fn launch_file<'a>(
    manifest: &'a DownloadManifest,
    rel: &Path,
) -> Option<&'a egs_api::api::types::download_manifest::FileManifestList> {
    manifest.file_manifest_list.iter().find(|f| {
        relative(&f.filename).is_ok_and(|p| p.as_os_str().eq_ignore_ascii_case(rel.as_os_str()))
    })
}

fn install_size(manifest: &DownloadManifest, progress: &Progress) -> Result<u64> {
    checked_size(manifest, || progress.check())
}

fn checked_size(manifest: &DownloadManifest, check: impl Fn() -> Result<()>) -> Result<u64> {
    let mut names = std::collections::HashSet::new();
    let mut size = 0u64;
    for file in &manifest.file_manifest_list {
        check()?;
        let rel = relative(&file.filename)?;
        check_write_relative(&rel)?;
        if !names.insert(rel.to_str().ok_or(PATH_ERROR)?.to_lowercase())
            || file.file_hash.len() != 40
            || !file.file_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Неполный список файлов Epic Games");
        }
        for part in &file.file_chunk_parts {
            if part.size == 0
                || part
                    .offset
                    .checked_add(part.size)
                    .is_none_or(|end| end > MAX_CHUNK as u128)
                || !manifest.chunk_hash_list.contains_key(&part.guid)
                || !manifest.data_group_list.contains_key(&part.guid)
            {
                return Err("Неполный список частей файла Epic Games");
            }
            size = size.checked_add(part.size as u64).ok_or(PATH_ERROR)?;
        }
    }
    if size == 0 || manifest.b_is_file_data {
        return Err(UNSUPPORTED_MANIFEST);
    }
    Ok(size)
}

pub(super) async fn download(
    job: &Install,
    mut api: EpicGames,
    app: &str,
    choice: Option<&Choice>,
) -> Result<()> {
    check_write_root(&job.dir)?;
    let guidance = |message| {
        match (message, choice) {
        (CHANGED, Some(c)) if c.is_change() => "Состав игры изменился. Отмените эту загрузку и заново выберите компоненты в свойствах игры",
        (CHANGED, Some(_)) => "Версия игры изменилась. Отмените эту загрузку и начните установку заново",
        _ => message,
    }
    };
    let packages;
    let mode = if let Some(choice) = choice {
        packages = choice.check_source(app, &job.dir).map_err(guidance)?;
        if packages.requested.is_empty() {
            selection::Mode::Confirmed(choice)
        } else {
            selection::Mode::Imported(choice, &packages)
        }
    } else {
        packages = Packages::current(app, &job.dir)?;
        selection::Mode::Existing(&packages)
    };
    let Download {
        manifest,
        selected,
        mirrors,
        client,
        ..
    } = bounded_manifest(Duration::from_secs(60), game_manifest(&mut api, app, mode))
        .await
        .map_err(guidance)?;
    job.check_offer(&manifest.build_version_string)?;
    let entry = Entry {
        exe: manifest.launch_exe_string.clone(),
        args: manifest.launch_command.clone(),
        working: String::new(),
    };
    entry.validate()?;
    if launch_file(&manifest, &relative(&entry.exe)?).is_none() {
        return Err(if selected.is_empty() {
            NO_ENTRY
        } else {
            CHANGED
        });
    }
    let size = install_size(&manifest, &job.progress)?;
    let progress = &job.progress;
    progress.total.store(size, Ordering::Relaxed);
    let mut payload = transaction::Payload::default();
    payload.epic_packages = selected;
    let mut space = steam::space::Budget::new(&job.stage);
    let mut plan = delivery::Plan::default();
    let stage = plan.prepare(job, &manifest, &mut payload, |rel, bytes| {
        space.reserve(rel, bytes)
    })?;
    let result = plan
        .transfer(job, &manifest, |part, expected| {
            let link = manifest::link(&manifest, &part.guid);
            let guid = part.guid.clone();
            let expected = expected.map(str::to_owned);
            let client = client.clone();
            let mirrors = mirrors.clone();
            let progress = progress.clone();
            async move {
                mirrors
                    .fetch(&link.ok_or(PATH_ERROR)?, &progress, |url| {
                        chunk(&client, url, &guid, expected.as_deref(), &progress)
                    })
                    .await
            }
        })
        .await;
    progress.fetching.store(false, Ordering::Release);
    progress.check()?;
    result?;
    // Journal::prepare verifies all incoming files under lock, including
    // completed partials whose handles were released during the transfer.
    let staged = stage.finish(job)?;
    // Catch a changed EGL selection before preparing to retire any local
    // files. Install::publish repeats this inside the rollback boundary.
    payload
        .epic_packages
        .confirm(app, &job.dir)
        .map_err(guidance)?;
    job.publish(
        staged,
        entry,
        manifest.build_version_string,
        size,
        payload,
        Default::default(),
    )
    .map_err(guidance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_manifest_releases_the_worker_without_masking_epic_errors() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let timeout = Duration::from_millis(5);
        let stalled = std::future::pending::<Result<()>>();
        assert_eq!(
            rt.block_on(bounded_manifest(timeout, stalled)),
            Err(MANIFEST_TIMEOUT)
        );
        let denied = std::future::ready(Err::<(), _>(CHANGED));
        assert_eq!(rt.block_on(bounded_manifest(timeout, denied)), Err(CHANGED));
    }

    /// Exercise the exact installer parser against an offline installation's
    /// BuildPatch metadata. Reads one manifest, never scans or starts the game.
    #[test]
    #[ignore = "requires a Windows .egstore manifest and corresponding installed version"]
    fn local_epic_buildpatch_manifest() {
        let path = PathBuf::from(std::env::var_os("DASH_EPIC_MANIFEST").unwrap());
        let meta = path.symlink_metadata().unwrap();
        assert!(
            meta.is_file()
                && meta.file_attributes() & 0x400 == 0
                && meta.len() <= MAX_MANIFEST as u64
        );
        let bytes = fs::read(path).unwrap();
        let m = manifest::parse(&bytes).expect("valid BuildPatch metadata");
        let version = std::env::var("DASH_EPIC_BUILD_VERSION").unwrap();
        assert!(
            !version.is_empty() && m.build_version_string == version,
            "BuildVersion must match the installed version"
        );
        let entry = relative(&m.launch_exe_string).unwrap();
        assert!(m.file_manifest_list.iter().any(|f| relative(&f.filename)
            .is_ok_and(|path| path.as_os_str().eq_ignore_ascii_case(entry.as_os_str()))));
        let size = install_size(&m, &super::super::tests::progress()).unwrap();
        eprintln!(
            "Verified Epic build, executable, {} files, {} chunks, {size} bytes in full manifest",
            m.file_manifest_list.len(),
            m.chunk_hash_list.len()
        );
        if let Ok(json) = std::env::var("DASH_EPIC_TAGS") {
            let app = std::env::var("DASH_EPIC_APP").unwrap();
            let dir = PathBuf::from(std::env::var_os("DASH_EPIC_DIR").unwrap());
            let tags = library::epic_installed_tags(&app, &dir)
                .unwrap()
                .expect("installed selection");
            assert!(tags == serde_json::from_str::<BTreeSet<String>>(&json).unwrap());
            let packages = Packages {
                requested: tags,
                ..Default::default()
            };
            let (selected, verified) = manifest::plan(&bytes, &packages).unwrap().unwrap();
            assert!(verified.confirmed.is_subset(&verified.requested));
            assert!(launch_file(&selected, &entry).is_some());
            let kept = install_size(&selected, &super::super::tests::progress()).unwrap();
            assert!(kept > 0 && kept <= size);
            eprintln!(
                "Selected Epic packages: {} files, {kept} bytes, {} bytes excluded",
                selected.file_manifest_list.len(),
                size - kept
            );
            if app.ends_with(":Fortnite") {
                // A read-only dry run using a synthetic receipt. Inspect actual
                // names and lengths but never publish, stage, or modify files.
                use selection::{Mode, Snapshot};
                let hash = format!("{:x}", Sha1::digest(&bytes));
                let copy = Snapshot::fixture(&dir, verified.clone(), &selected);
                let mut picker = Mode::Installed(&app, &dir, &copy)
                    .read(&bytes, "Fortnite", &hash)
                    .unwrap()
                    .unwrap()
                    .2
                    .unwrap();
                assert_eq!(picker.bytes(), kept);
                assert_eq!(picker.download_bytes(), Some(0));
                assert!(picker.toggle(0));
                eprintln!(
                    "High texture estimated encoded download: {:?} bytes",
                    picker.download_bytes()
                );
                assert!(picker.download_bytes().is_some_and(|n| n > 0));
                let choice = picker.choice().unwrap();
                let (after, updated, _) = Mode::Imported(&choice, &verified)
                    .read(&bytes, "Fortnite", &hash)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    install_size(&after, &super::super::tests::progress()).unwrap(),
                    picker.bytes()
                );
                let (repaired, _, _) = Mode::Existing(&updated)
                    .read(&bytes, "Fortnite", &hash)
                    .unwrap()
                    .unwrap();
                assert!(repaired
                    .file_manifest_list
                    .iter()
                    .map(|f| &f.filename)
                    .eq(after.file_manifest_list.iter().map(|f| &f.filename)));
                eprintln!("Fortnite imported plan: {kept} bytes -> {} bytes, {} extra disk bytes, same selection on repair", picker.bytes(), picker.required());
            }
            drop((m, selected));
            if app.ends_with(":Fortnite") {
                let hash = format!("{:x}", Sha1::digest(&bytes));
                let mut c = selection::Mode::Inspect(&app, &dir)
                    .read(&bytes, "Fortnite", &hash)
                    .unwrap()
                    .unwrap()
                    .2
                    .unwrap();
                assert_eq!(c.tags(), &["high_assets", "epic_assets", "streamed"]);
                assert_eq!(c.full(), size);
                c.all(false);
                assert!(c.base() >= kept && c.base() < size);
                let mut sample = c.clone();
                let mut counts = vec![sample.download_bytes()];
                for i in 0..3 {
                    sample.toggle(i);
                    counts.push(sample.download_bytes());
                }
                eprintln!("Encoded download by cumulative selection: {counts:?}");
                let choice = c.choice().unwrap();
                assert!(choice.suitable(&app, &dir));
                let (base, _, _) = selection::Mode::Confirmed(&choice)
                    .read(&bytes, "Fortnite", &hash)
                    .unwrap()
                    .unwrap();
                assert!(launch_file(&base, &entry).is_some());
                assert_eq!(
                    install_size(&base, &super::super::tests::progress()).unwrap(),
                    c.base()
                );
                eprintln!(
                    "Fortnite fresh plan: {} required files, {} bytes base, {} high, {} prefetch",
                    base.file_manifest_list.len(),
                    c.base(),
                    c.delta(0),
                    c.delta(2)
                );
                c.toggle(0);
                eprintln!("Epic tier adds {} bytes to high", c.delta(1));
            }
        }
    }

    #[test]
    fn launch_deadline_stops_hashing_between_reads_and_rechecks_after_ui_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Game.exe");
        fs::write(&path, vec![7u8; 1024 * 1024]).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        let mut calls = 0;
        let result = matches_contents_while(&mut file, "", None, || {
            calls += 1;
            if calls == 1 {
                Ok(())
            } else {
                Err(launch::TIMEOUT)
            }
        });
        assert_eq!(result, Err(launch::TIMEOUT));
        assert_eq!(calls, 2);
        assert_eq!(
            std::io::Seek::stream_position(&mut file).unwrap(),
            256 * 1024
        );
        drop(file);
        fs::write(&path, b"abc").unwrap();
        let deadline = launch::Deadline::start();
        let hash = format!("{:x}", Sha1::digest(b"abc"));
        let image =
            VerifiedImage::verify(root.path(), "Game.exe".into(), 3, &hash, deadline).unwrap();
        let mut prepared = PreparedGame {
            command: std::process::Command::new(&path),
            image,
            deadline,
        };
        assert!(prepared.ready().is_ok());
        prepared.deadline = deadline.for_exchange(Instant::now(), 0);
        assert_eq!(
            prepared.ready().unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn epic_changed_executable_uses_the_new_digest_and_locks_the_launched_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let old = dir.join("Old.exe");
        let new = dir.join("New.exe");
        fs::write(&old, b"old").unwrap();
        fs::write(&new, b"bad").unwrap();
        let installed = || ("Old.exe".into(), 3, format!("{:x}", Sha1::digest(b"old")));
        let deadline = launch::Deadline::start();
        let verify = |exe: &str| {
            let entry = Entry {
                exe: exe.into(),
                ..Default::default()
            };
            let hash = format!("{:x}", Sha1::digest(b"new"));
            VerifiedImage::for_launch(dir, &entry, 3, &hash, Some(installed()), deadline)
        };
        assert!(verify("Old.exe").is_ok());
        assert!(verify("New.exe").is_err());
        fs::write(&new, b"new").unwrap();
        let mut prepared = PreparedGame {
            command: std::process::Command::new(&new),
            image: verify("New.exe").unwrap(),
            deadline,
        };
        assert_eq!(prepared.executable(), Path::new("New.exe"));
        assert!(prepared.ready().is_ok());
        assert!(fs::OpenOptions::new().write(true).open(&new).is_err());
        prepared.command = std::process::Command::new(&old);
        assert_eq!(
            prepared.ready().unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn verified_image_stays_locked_and_must_match_at_spawn() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Game.exe");
        fs::write(&path, b"abc").unwrap();
        fs::write(root.path().join("Other.exe"), b"abc").unwrap();
        let hash = format!("{:x}", Sha1::digest(b"abc"));
        let deadline = launch::Deadline::start();
        assert!(VerifiedImage::verify(root.path(), "Game.exe".into(), 3, "bad", deadline).is_err());
        let mut verified =
            VerifiedImage::verify(root.path(), "Game.exe".into(), 3, &hash, deadline).unwrap();
        assert!(verified.current().is_ok());
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        verified.rel = "Other.exe".into();
        assert!(verified.current().is_err());
        drop(verified);
        assert!(fs::OpenOptions::new().write(true).open(&path).is_ok());
    }

    #[test]
    fn imported_epic_arguments_are_never_written_into_the_install_record() {
        let record = Record {
            title: String::new(),
            target: Target::Epic("namespace:catalog:game".into()),
            directory: PathBuf::new(),
            entry: Entry {
                exe: "Game.exe".into(),
                args: "-AUTH_PASSWORD=example-only".into(),
                ..Default::default()
            },
            version: "2".into(),
            bytes: 3,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: String::new(),
        };
        let data = record.encoded().unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("example-only"));
        let loaded: Record = serde_json::from_slice(&data).unwrap();
        assert_eq!(loaded.entry.exe, "Game.exe");
        assert!(loaded.entry.args.is_empty());
    }
    #[test]
    fn epic_component_record_survives_move_and_absence_of_external_launcher() {
        let temp = tempfile::tempdir().unwrap();
        let app = "ns:catalog:game";
        let old = temp.path().join("old");
        let moved = temp.path().join("moved");
        let mut r = Record {
            title: "Game".into(),
            target: Target::Epic(app.into()),
            directory: old.clone(),
            entry: Entry::default(),
            version: "2".into(),
            bytes: 3,
            index: "index".into(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: String::new(),
        };
        let legacy = r.encoded().unwrap();
        assert!(!String::from_utf8_lossy(&legacy).contains("epic_packages"));
        assert!(serde_json::from_slice::<Record>(&legacy)
            .unwrap()
            .epic_packages
            .is_empty());
        r.epic_packages = Packages::resolve(
            app,
            &old,
            Some(&r),
            Some(["", "HD", "ru"].map(String::from).into()),
        )
        .unwrap();
        r.epic_packages.confirmed.insert("ru".into());
        r.directory.clone_from(&moved);
        let path = temp.path().join(format!("{}.json", key(&r.target)));
        transaction::write(&path, &r.encoded().unwrap(), false).unwrap();
        let saved = transaction::record(temp.path(), &r.target)
            .unwrap()
            .unwrap();
        let load = |app, path: &Path| Packages::resolve(app, path, Some(&saved), None).unwrap();
        assert_eq!(load(app, &moved), r.epic_packages);
        assert!(load(app, &old).is_empty());
        assert!(load("ns:other:game", &moved).is_empty());
        let all = Packages::resolve(app, &moved, Some(&saved), Some(BTreeSet::new())).unwrap();
        assert!(all.is_empty());
        let base = Packages::resolve(app, &moved, Some(&saved), Some(["".into()].into())).unwrap();
        assert!(!base.is_empty());
        assert!(base.confirmed.is_empty());
        assert_eq!(r.epic_packages.require_same_selection(&base), Err(CHANGED));
        assert_eq!(
            r.epic_packages.require_same_selection(&load(app, &moved)),
            Ok(())
        );
        r.removed = true;
        assert!(Packages::resolve(app, &moved, Some(&r), None)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn resume_reuses_matching_ranges_and_rewinds_bad_chunks() {
        use std::io::Seek;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("partial");
        fs::write(&path, b"abcBADxyz").unwrap();
        let mut out = partial_file(&path, true).unwrap().unwrap();
        let mut buf = vec![];
        let meter = crate::install::tests::progress();
        let expected = format!("{:x}", Sha1::digest(b"abc"));
        assert!(reuse_chunk(&mut out, 0, 3, Some(&expected), &mut buf, &meter).unwrap());
        assert!(!reuse_chunk(&mut out, 3, 3, Some(&expected), &mut buf, &meter).unwrap());
        assert_eq!(out.stream_position().unwrap(), 3);
        out.write_all(b"def").unwrap();
        assert!(!reuse_chunk(&mut out, 6, 3, None, &mut buf, &meter).unwrap());
        let tail = format!("{:x}", Sha1::digest(b"xyz"));
        assert!(reuse_chunk(&mut out, 6, 3, Some(&tail), &mut buf, &meter).unwrap());
        assert_eq!(meter.processed.load(Ordering::Relaxed), 9);
        assert_eq!(meter.done.load(Ordering::Relaxed), 0);
        drop(out);
        assert_eq!(fs::read(path).unwrap(), b"abcdefxyz");
    }
    #[test]
    fn imported_item_must_match_the_epic_product() {
        let app = "store:game:artifact";
        let valid = serde_json::json!({
            "AppName": "artifact", "CatalogNamespace": "store", "CatalogItemId": "game"
        });
        assert!(matches_item(app, &valid));
        assert!(!matches_item("other:game:artifact", &valid));
        assert!(!matches_item("store:other:artifact", &valid));
        assert!(!matches_item("store:game:other", &valid));
        for (field, value) in [
            ("bIsIncompleteInstall", serde_json::json!(true)),
            ("bIsIncompleteInstall", serde_json::json!("false")),
            ("MainGameAppName", serde_json::json!("another")),
            ("NamespaceId", serde_json::json!("another")),
            ("CatalogItemId", serde_json::Value::Null),
        ] {
            let mut item = valid.clone();
            item[field] = value;
            assert!(!matches_item(app, &item));
        }
    }

    #[test]
    fn only_epic_delivery_links_are_accepted() {
        for value in [
            "https://dl.epicgames.com/path/chunk",
            "http://epicgames-download1.akamaized.net/x",
        ] {
            let url = source_url(value.parse().unwrap()).unwrap();
            assert_eq!(url.scheme(), "https");
        }
        for value in [
            "https://other.invalid",
            "https://cdn.epicgames.com.invalid/x",
            "https://a@cdn.epicgames.com/file",
            "https://other.akamaized.net/file",
            "https://cdn.epicgames.com:3000/x",
            "file:///local",
        ] {
            assert!(source_url(value.parse().unwrap()).is_none());
        }
    }

    #[test]
    fn manifest_requests_keep_distinct_tickets_and_require_a_usable_digest() {
        use egs_api::api::types::asset_manifest::{Manifest, QueryParam};
        let mirror = |scheme: &str, ticket: &str| Manifest {
            uri: format!("{scheme}://cdn.epicgames.com/a.manifest")
                .parse()
                .unwrap(),
            query_params: vec![QueryParam {
                name: "ticket".into(),
                value: ticket.into(),
            }],
        };
        let mut asset = Element {
            manifests: vec![
                mirror("http", "one"),
                mirror("https", "one"),
                mirror("https", "two"),
            ],
            hash: "A".repeat(40),
            ..Default::default()
        };
        let urls = manifest_urls(&asset);
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0].query(), Some("ticket=one"));
        assert_eq!(urls[1].query(), Some("ticket=two"));
        for hash in [String::new(), "0".repeat(40), "x".repeat(40)] {
            asset.hash = hash;
            assert!(manifest_urls(&asset).is_empty());
        }
    }

    #[test]
    fn stale_component_choice_stops_before_cache_or_cdn() {
        let app = "ns:item:Fortnite";
        let choice = Components::tiny(app, Path::new(r"D:\Games\Example"))
            .choice()
            .unwrap();
        let meta = AssetManifest {
            elements: vec![Element {
                app_name: "Fortnite".into(),
                hash: "2".repeat(40),
                build_version: "v2".into(),
                manifests: vec![egs_api::api::types::asset_manifest::Manifest {
                    uri: "https://cdn.epicgames.com/a.manifest".parse().unwrap(),
                    query_params: vec![],
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let load = load_manifest(
            meta,
            app,
            Some("player"),
            selection::Mode::Confirmed(&choice),
            |_| panic!("a different build cannot use the picker cache"),
        );
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(matches!(rt.block_on(load), Err(CHANGED)));
    }

    #[test]
    fn only_a_bad_copy_of_the_manifest_needs_another_mirror() {
        let raw = b"unsupported BuildPatch layout";
        let asset = Element {
            app_name: "Game".into(),
            hash: format!("{:x}", Sha1::digest(raw)),
            ..Default::default()
        };
        let read = |bytes: &[u8]| {
            checked_selected_manifest(
                bytes,
                "Game",
                &asset,
                "https://cdn.epicgames.com/a.manifest".parse().unwrap(),
                selection::Mode::Existing(&Packages::default()),
            )
        };
        assert!(matches!(read(b"truncated"), Ok(None)));
        assert!(matches!(read(raw), Err(UNSUPPORTED_MANIFEST)));
    }

    #[test]
    fn manifest_requires_matching_title_and_digest_and_drops_query() {
        let data = DownloadManifest {
            app_name_string: "Example".into(),
            manifest_file_version: 18,
            ..Default::default()
        }
        .to_vec();
        let mut asset = Element {
            app_name: "Example".into(),
            hash: format!("{:x}", Sha1::digest(&data)),
            ..Default::default()
        };
        let url =
            url::Url::parse("https://cdn.epicgames.com/builds/folder/game.manifest?name=value")
                .unwrap();
        assert!(checked_manifest(data.clone(), "Wrong", &asset, url.clone()).is_none());
        let m = checked_manifest(data.clone(), "Example", &asset, url.clone()).unwrap();
        asset.hash = "0".repeat(40);
        assert!(checked_manifest(data, "Example", &asset, url).is_none());
        assert_eq!(
            m.custom_field("SourceURL").as_deref(),
            Some("https://cdn.epicgames.com/builds/folder")
        );
    }

    pub(super) fn encoded_chunk(text: &[u8], compression: u8) -> Vec<u8> {
        let payload = if compression == 1 {
            let mut stream =
                flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
            stream.write_all(text).unwrap();
            stream.finish().unwrap()
        } else {
            text.to_vec()
        };
        let mut chunk = Vec::new();
        for n in [2986228386u32, 3, 66, payload.len() as u32, 1, 2, 3, 4, 0, 0] {
            chunk.extend(n.to_le_bytes());
        }
        chunk.push(compression);
        chunk.extend(Sha1::digest(text));
        chunk.push(2);
        chunk.extend((text.len() as u32).to_le_bytes());
        chunk.extend(payload);
        chunk
    }

    #[test]
    fn response_bytes_are_counted_once_across_cached_slices() {
        let text = vec![b'x'; 1024 * 1024];
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        for compression in [0, 1] {
            let encoded = encoded_chunk(&text, compression);
            let received = encoded.len() as u64;
            let meter = crate::install::tests::progress();
            meter.limit.set_rate(received * 100);
            let mut buf = Vec::new();
            let started = Instant::now();
            for bytes in encoded.chunks(encoded.len().div_ceil(2)) {
                assert!(rt.block_on(append_body(&mut buf, bytes, &meter)).unwrap());
                assert_eq!(meter.network.load(Ordering::Relaxed), buf.len() as u64);
                assert_eq!(meter.done.load(Ordering::Relaxed), 0);
            }
            assert!(started.elapsed() >= Duration::from_millis(10));
            let data = decode_chunk(&buf, "00000001000000020000000300000004", None).unwrap();
            let mut out = Vec::new();
            write_part(&mut out, &data, 0, 4096, &meter).unwrap();
            assert_eq!(meter.done.load(Ordering::Relaxed), 4096);
            assert_eq!(meter.network.load(Ordering::Relaxed), received);
            write_part(&mut out, &data, 4096, data.len() - 4096, &meter).unwrap();
            assert_eq!(meter.done.load(Ordering::Relaxed), text.len() as u64);
            assert_eq!(meter.network.load(Ordering::Relaxed), received);
            assert_eq!(out, text);
        }
    }

    #[test]
    fn response_cap_is_shared_across_streams_and_can_change_or_pause() {
        let meter = crate::install::tests::progress();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            meter.limit.set_rate(8_000);
            let started = Instant::now();
            let mut streams = tokio::task::JoinSet::new();
            for _ in 0..4 {
                let meter = meter.clone();
                streams.spawn(async move { append_body(&mut Vec::new(), &[0; 40], &meter).await });
            }
            while let Some(stream) = streams.join_next().await {
                assert_eq!(stream.unwrap(), Ok(true));
            }
            assert!(started.elapsed() >= Duration::from_millis(20));
            meter.limit.set_rate(0);
            let mut buf = Vec::new();
            assert!(append_body(&mut buf, b"abcd", &meter).await.unwrap());
            meter.limit.set_rate(4);
            meter.stop.store(true, Ordering::Release);
            assert_eq!(append_body(&mut buf, b"efgh", &meter).await, Err(STOP));
            assert_eq!(buf, b"abcd");
            assert_eq!(meter.network.load(Ordering::Relaxed), 168);
            assert_eq!(meter.done.load(Ordering::Relaxed), 0);
        });
    }

    #[test]
    fn bad_responses_cost_bandwidth_but_never_advance_file_progress() {
        let meter = crate::install::tests::progress();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut buf = Vec::new();
            assert!(append_body(&mut buf, b"bad", &meter).await.unwrap());
            assert!(decode_chunk(&buf, "bad", None).is_none());
            buf.clear();
            let oversized = vec![0; MAX_CHUNK_BODY + 1];
            assert!(!append_body(&mut buf, &oversized, &meter).await.unwrap());
            assert!(buf.is_empty());
            assert_eq!(
                meter.network.load(Ordering::Relaxed),
                3 + oversized.len() as u64
            );
            assert_eq!(
                write_part(&mut buf, b"x", usize::MAX, 1, &meter),
                Err(PATH_ERROR)
            );
            let mut full: &mut [u8] = &mut [];
            assert_eq!(write_part(&mut full, b"x", 0, 1, &meter), Err(DISK_ERROR));
            assert_eq!(meter.done.load(Ordering::Relaxed), 0);
        });
    }

    #[test]
    fn only_complete_matching_chunks_reach_the_cache() {
        let text = b"Test Epic Games file";
        let hash = format!("{:x}", Sha1::digest(text));
        let id = "00000001000000020000000300000004";
        for compression in [0u8, 1] {
            let mut chunk = encoded_chunk(text, compression);
            assert_eq!(decode_chunk(&chunk, id, Some(&hash)).unwrap(), text);
            assert_eq!(decode_chunk(&chunk, id, None).unwrap(), text);
            assert!(decode_chunk(&chunk, "different", Some(&hash)).is_none());
            assert!(decode_chunk(&chunk, id, Some(&"1".repeat(40))).is_none());
            for n in 0..chunk.len() {
                assert!(decode_chunk(&chunk[..n], id, Some(&hash)).is_none());
            }
            chunk[62] = 1;
            assert!(decode_chunk(&chunk, id, Some(&hash)).is_none());
        }
    }
}
