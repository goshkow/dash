//! DASH uses a dedicated Steam runtime, even when system Steam is installed.
//! Download Valve's packages and verify their lengths and SHA-256 digests
//! before changing the live installation.
use flate2::read::DeflateDecoder;
use keyvalues_parser::{Obj, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
mod display;
mod ownership;
#[cfg(any(test, not(feature = "previews")))]
mod recovery;
pub(crate) use display::is_installed_for_display;
#[cfg(any(test, not(feature = "previews")))]
mod packages;
#[cfg(any(test, not(feature = "previews")))]
mod vz;
#[cfg(any(test, not(feature = "previews")))]
mod wire;
const RECEIPT: &str = "dash-steam-files.v1";
#[cfg(any(test, not(feature = "previews")))]
const INDEX: &str = "dash-steam-packages.v1";
#[cfg(not(any(test, feature = "previews")))]
use std::sync::Mutex;
#[cfg(any(test, not(feature = "previews")))]
use std::time::{Duration, Instant};

#[cfg(any(test, not(feature = "previews")))]
pub(crate) const MANIFEST_URL: &str =
    "https://client-update.fastly.steamstatic.com/steam_client_win64";
#[cfg(any(test, not(feature = "previews")))]
const CDN_BASE: &str = "https://client-update.fastly.steamstatic.com/";
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_INSTALLED_BYTES: u64 = 16 * 1024 * 1024;
const MANIFEST: &str = "steam_client_win64.manifest";
const INSTALLED: &str = "steam_client_win64.installed";
const PENDING: &str = "dash-steam-install.pending";
const CORE_IMAGES: [&str; 2] = ["steam.exe", "steamclient64.dll"];
const REPARSE_POINT: u32 = 0x400;

#[cfg(any(test, not(feature = "previews")))]
const DOWNLOAD_FAILED: &str =
    "Не удалось скачать встроенный модуль Steam. Проверьте подключение к интернету.";
const MANIFEST_FAILED: &str =
    "Не удалось прочитать список пакетов модуля Steam с сервера Valve. Файлы не изменены.";
const VERIFY_FAILED: &str = "Проверка целостности пакета Steam не пройдена. Повторите загрузку.";
const EXTRACT_FAILED: &str = "Не удалось распаковать встроенный модуль Steam.";
const DISK_FAILED: &str = "Не удалось записать файлы встроенного модуля Steam.";
const BUSY: &str = "Встроенный Steam занят. Дождитесь окончания его работы и повторите подготовку.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupProgress {
    Packages(usize, usize),
    // Absolute archive positions, including any valid resumed prefixes.
    Bytes(u64, u64),
    Unpack(usize, usize),
    Applying,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub name: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExtractedEntry {
    pub rel_path: String,
    pub size: i64,
    pub mtime: u64,
    pub crc32: u32,
}

fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    // Existing callers keep the unfinalized register between chunks.
    let mut hasher = crc32fast::Hasher::new_with_initial(!crc);
    hasher.update(data);
    !hasher.finalize()
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// Private receipt bound to this exact upstream manifest. Only the Valve
// bootstrapper owns .installed, including its format and verification data.
fn format_receipt(raw: &str, entries: &[ExtractedEntry]) -> String {
    receipt_for_digest(&hex_lower(&Sha256::digest(raw.as_bytes())), entries)
}

fn receipt_for_digest(digest: &str, entries: &[ExtractedEntry]) -> String {
    let mut map: std::collections::BTreeMap<String, &ExtractedEntry> =
        std::collections::BTreeMap::new();
    for entry in entries {
        map.insert(entry.rel_path.to_lowercase(), entry);
    }
    let mut out = String::new();
    for entry in map.values() {
        out.push_str(&format!(
            "{},{};{};{}\r\n",
            entry.rel_path, entry.size, entry.mtime, entry.crc32
        ));
    }
    out.push_str(&format!("DASH1={digest}\r\n"));
    out
}

/// Format Valve's `package\steam_client_win64.installed` inventory so the
/// bootstrapper accepts the extracted runtime immediately without re-verifying
/// or self-restarting under a new PID.
/// Valve computes SHA1 (uppercase hex) over the LF-normalized bytes preceding `SHA1=`.
#[cfg(any(test, not(feature = "previews")))]
fn format_valve_installed(entries: &[ExtractedEntry]) -> String {
    use sha1::{Digest as _, Sha1};
    let mut map: std::collections::BTreeMap<String, &ExtractedEntry> =
        std::collections::BTreeMap::new();
    for entry in entries {
        map.insert(entry.rel_path.to_lowercase(), entry);
    }
    let mut lf = String::new();
    let mut crlf = String::new();
    for entry in map.values() {
        let line = format!(
            "{},{};{};{}",
            entry.rel_path, entry.size, entry.mtime, entry.crc32
        );
        lf.push_str(&line);
        lf.push('\n');
        crlf.push_str(&line);
        crlf.push_str("\r\n");
    }
    lf.push_str("OSVER=20\nVERSION=3\n");
    crlf.push_str("OSVER=20\r\nVERSION=3\r\n");
    let digest = Sha1::digest(lf.as_bytes());
    crlf.push_str("SHA1=");
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut crlf, "{b:02X}");
    }
    crlf.push_str("\r\n");
    crlf
}

pub(crate) fn local_manifest_version(root: &Path) -> Option<String> {
    let raw = read_metadata(
        &root.join("package").join(MANIFEST),
        MAX_MANIFEST_BYTES as u64,
    )?;
    parse_manifest(&raw).ok().map(|(ver, _)| ver)
}

// Manifest versions are decimal strings. Do not compare timestamps
// lexicographically or let an overflowing integer turn into version zero.
fn newer_version(candidate: &str, installed: &str) -> bool {
    let a = candidate.trim_start_matches('0');
    let b = installed.trim_start_matches('0');
    (a.len(), a) > (b.len(), b)
}

fn regular_size(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.file_attributes() & REPARSE_POINT == 0).then_some(meta.len())
}

fn read_metadata(path: &Path, limit: u64) -> Option<String> {
    if regular_size(path)? > limit {
        return None;
    }
    // The file may grow after the metadata check.
    let mut raw = String::new();
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut raw)
        .ok()?;
    (raw.len() as u64 <= limit).then_some(raw)
}

#[derive(Clone, Copy, PartialEq)]
enum Inventory {
    All,
    Core,
}

// Launch only needs two rows. Still validate the entire bounded UTF-8 input
// and its final receipt marker, using one reusable line buffer in both modes.
fn read_inventory(
    path: &Path,
    manifest: Option<&str>,
    scope: Inventory,
) -> Option<Vec<ExtractedEntry>> {
    if regular_size(path)? > MAX_INSTALLED_BYTES {
        return None;
    }
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    crate::install::file_info(&file).ok()?;
    let mut reader = BufReader::with_capacity(64 * 1024, file.take(MAX_INSTALLED_BYTES + 1));
    let marker = manifest.map(|raw| format!("DASH1={}", hex_lower(&Sha256::digest(raw.as_bytes()))));
    let mut valid = false;
    let mut saw_entry = false;
    let mut buffer = String::new();
    let mut entries = Vec::new();
    loop {
        buffer.clear();
        if reader.read_line(&mut buffer).ok()? == 0 {
            break;
        }
        let line = match buffer.strip_suffix('\n') {
            Some(line) => line.strip_suffix('\r').unwrap_or(line),
            None => buffer.as_str(),
        };
        if let Some(marker) = &marker {
            valid = line == marker;
        } else {
            valid |= line.trim() == "VERSION=3";
        }
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("OSVER=")
            || line.starts_with("VERSION=")
            || line.starts_with("SHA1=")
        {
            continue;
        }
        let Some((rel_path, rest)) = line.rsplit_once(',') else {
            continue;
        };
        let keep = scope == Inventory::All
            || CORE_IMAGES.iter().any(|name| rel_path.eq_ignore_ascii_case(name));
        if !keep && saw_entry {
            continue;
        }
        let mut parts = rest.split(';');
        let (Some(size_s), Some(mtime_s), Some(crc_s)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Ok(size), Ok(mtime), Ok(crc32)) = (size_s.parse(), mtime_s.parse(), crc_s.parse())
        else {
            continue;
        };
        // A nonempty receipt takes precedence over Valve's legacy list, even
        // if its only valid rows describe files outside our current scope.
        saw_entry = true;
        if keep {
            entries.push(ExtractedEntry {
                rel_path: rel_path.to_owned(),
                size,
                mtime,
                crc32,
            });
        }
    }
    (valid && saw_entry && reader.get_ref().limit() != 0).then_some(entries)
}

#[cfg(test)]
fn parse_existing_installed(path: &Path, manifest: Option<&str>) -> Vec<ExtractedEntry> {
    read_inventory(path, manifest, Inventory::All).unwrap_or_default()
}

fn diff_packages<'a>(old_packages: &[Package], new_packages: &'a [Package]) -> Vec<&'a Package> {
    let old_map: std::collections::HashMap<String, (&str, u64, &str)> = old_packages
        .iter()
        .map(|p| {
            (
                p.name.to_lowercase(),
                (p.file.as_str(), p.size, p.sha256.as_str()),
            )
        })
        .collect();
    new_packages
        .iter()
        .filter(|p| {
            old_map.get(&p.name.to_lowercase())
                != Some(&(p.file.as_str(), p.size, p.sha256.as_str()))
        })
        .collect()
}

#[cfg(any(test, not(feature = "previews")))]
struct UpdateCheck {
    at: Instant,
    local: String,
    target: String,
}

#[cfg(any(test, not(feature = "previews")))]
impl UpdateCheck {
    fn fresh_for(&self, version: &str, now: Instant) -> bool {
        self.local == version && now.duration_since(self.at) < Duration::from_secs(30 * 60)
    }

    fn available(&self) -> Option<String> {
        newer_version(&self.target, &self.local).then(|| self.target.clone())
    }
}

#[cfg(not(any(test, feature = "previews")))]
static UPDATE_CACHE: Mutex<Option<UpdateCheck>> = Mutex::new(None);

#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn invalidate_update_cache() {
    if let Ok(mut guard) = UPDATE_CACHE.lock() {
        *guard = None;
    }
    display::invalidate();
}

#[cfg(any(test, not(feature = "previews")))]
async fn download_manifest(client: &reqwest::Client) -> Result<String, &'static str> {
    let mut resp = client
        .get(MANIFEST_URL)
        .send()
        .await
        .map_err(|_| DOWNLOAD_FAILED)?;
    if !resp.status().is_success() {
        return Err(DOWNLOAD_FAILED);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| DOWNLOAD_FAILED)? {
        if chunk.len() > MAX_MANIFEST_BYTES - bytes.len() {
            return Err(MANIFEST_FAILED);
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| MANIFEST_FAILED)
}

/// Checks if the DASH-managed Steam runtime has a newer manifest on Valve's CDN.
/// Cached for 30 minutes. A complete installation is usable offline.
pub(crate) fn check_managed_update_needed() -> Option<String> {
    #[cfg(any(test, feature = "previews"))]
    {
        None
    }
    #[cfg(not(any(test, feature = "previews")))]
    {
        let root = managed_root();
        if !owns_installation(&root) {
            return None;
        }
        let local = installed_version(&root)?;
        if let Ok(guard) = UPDATE_CACHE.lock() {
            if let Some(check) = guard.as_ref().filter(|c| c.fresh_for(&local, Instant::now())) {
                return check.available();
            }
        }
        let rt = crate::accounts::service()?;
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(Duration::from_secs(5))
            .build()
            .ok()?;
        // Transient network errors leave the cache empty for the next launch.
        let text = rt.block_on(download_manifest(&client)).ok()?;
        let (target, _) = parse_manifest(&text).ok()?;
        let check = UpdateCheck {
            at: Instant::now(),
            local,
            target,
        };
        let result = check.available();
        // Another installer may have finished while the CDN was responding.
        if result.is_some()
            && (!publication_finished(&root)
                || local_manifest_version(&root).as_deref() != Some(check.local.as_str()))
        {
            return None;
        }
        if let Ok(mut guard) = UPDATE_CACHE.lock() {
            *guard = Some(check);
        }
        result
    }
}

pub(crate) fn managed_root() -> PathBuf {
    #[cfg(any(test, feature = "previews"))]
    { crate::library::data_path().join("steam-runtime") }
    #[cfg(not(any(test, feature = "previews")))]
    {
        static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        ROOT.get_or_init(|| recovery::select(&crate::library::data_path(), recovery::usable_legacy)).clone()
    }
}

// Hold across download and publication. A second DASH process (including
// installer warm-up) waits here, then rechecks the completed installation.
// Windows releases the file lock if the owning process exits unexpectedly.
pub(crate) fn setup_lock(root: &Path) -> Result<File, &'static str> {
    let guard = setup_guard(root)?;
    guard.lock().map_err(|_| DISK_FAILED)?;
    Ok(guard)
}

pub(super) fn try_setup_lock(root: &Path) -> Result<File, &'static str> {
    let guard = setup_guard(root)?;
    guard.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => BUSY,
        std::fs::TryLockError::Error(_) => DISK_FAILED,
    })?;
    Ok(guard)
}

fn setup_guard(root: &Path) -> Result<File, &'static str> {
    let parent = root.parent().ok_or(DISK_FAILED)?;
    if !parent.exists() && parent.parent().is_some_and(crate::install::is_local_folder) {
        match fs::create_dir(parent) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(DISK_FAILED),
            _ => {}
        }
    }
    if !crate::install::is_local_folder(parent) {
        return Err(DISK_FAILED);
    }
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(parent.join(".steam-runtime.lock"))
        .map_err(|_| DISK_FAILED)?;
    if crate::install::file_info(&guard)
        .map_err(|_| DISK_FAILED)?
        .nNumberOfLinks
        != 1
    {
        return Err(DISK_FAILED);
    }
    Ok(guard)
}

#[derive(PartialEq, Eq)]
struct Record {
    version: String,
    packages: Vec<Package>,
    entries: Vec<ExtractedEntry>,
}

fn read_record(root: &Path, scope: Inventory) -> Option<Record> {
    let dir = root.join("package");
    if !crate::install::is_local_folder(&dir) {
        return None;
    }
    let raw = read_metadata(&dir.join(MANIFEST), MAX_MANIFEST_BYTES as u64)?;
    let (version, packages) = parse_manifest(&raw).ok()?;
    let entries = read_inventory(&dir.join(RECEIPT), Some(&raw), scope)
        .or_else(|| read_inventory(&dir.join(INSTALLED), None, scope))?;
    if !lists_core_images(&entries) {
        return None;
    }
    Some(Record {
        version,
        packages,
        entries,
    })
}

fn lists_core_images(entries: &[ExtractedEntry]) -> bool {
    CORE_IMAGES.iter().all(|name| {
        entries.iter().any(|e| e.rel_path.eq_ignore_ascii_case(name) && e.size > 0)
    })
}

// A missing or truncated core image prevents launch, but the receipt can
// still identify its package for repair via the manifest-bound index.
fn installation_record(root: &Path) -> Option<(Vec<Package>, Vec<ExtractedEntry>)> {
    let record = read_record(root, Inventory::All)?;
    Some((record.packages, record.entries))
}

// A crash during publication can leave mixed versions. Never use that
// inventory for incremental repair, even if both core images look intact.
fn publication_finished(root: &Path) -> bool {
    let pending = root.join("package").join(PENDING);
    matches!(fs::symlink_metadata(pending), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn published_record(root: &Path) -> Option<(Vec<Package>, Vec<ExtractedEntry>)> {
    publication_finished(root).then_some(())?;
    installation_record(root)
}

fn core_images_present(root: &Path, entries: &[ExtractedEntry]) -> bool {
    CORE_IMAGES.into_iter().all(|name| {
        let Some(size) = regular_size(&root.join(name)) else {
            return false;
        };
        size > 0
            && entries
                .iter()
                .any(|e| e.rel_path.eq_ignore_ascii_case(name) && u64::try_from(e.size) == Ok(size))
    })
}

fn complete_install(root: &Path) -> Option<(Vec<Package>, Vec<ExtractedEntry>)> {
    published_record(root).filter(|(_, entries)| core_images_present(root, entries))
}

fn installed_version(root: &Path) -> Option<String> {
    publication_finished(root).then_some(())?;
    let record = read_record(root, Inventory::Core)?;
    core_images_present(root, &record.entries).then_some(record.version)
}

pub(crate) fn is_installed(root: &Path) -> bool {
    installed_version(root).is_some()
}

// Only for an independently verified, already running managed client held
// under the setup lock. A Valve self-update may precede the next DASH receipt.
// Never use this relaxed size check for installation or process creation.
pub(super) fn published_for_live_client(root: &Path) -> bool {
    owns_installation(root) && live_files_present(root)
}

fn live_files_present(root: &Path) -> bool {
    publication_finished(root)
        && read_record(root, Inventory::Core).is_some()
        && CORE_IMAGES.into_iter().all(|name| {
            File::options()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(root.join(name))
                .and_then(|file| crate::install::file_info(&file))
                .is_ok_and(|info| {
                    info.nNumberOfLinks == 1 && (info.nFileSizeHigh != 0 || info.nFileSizeLow != 0)
                })
        })
}

// Only setup performs this full inventory. Rehash the two core images and any file that changed
// since DASH recorded its Windows last-write time. Older receipts used seconds.
#[cfg(any(test, not(feature = "previews")))]
fn damaged_files(root: &Path, entries: &[ExtractedEntry]) -> std::collections::HashSet<String> {
    const UNIX_EPOCH_FILETIME: u64 = 116_444_736_000_000_000;
    let mut damaged = std::collections::HashSet::new();
    let mut dirs = std::collections::HashMap::new();
    for entry in entries.iter().filter(|e| e.size >= 0) {
        let name = entry.rel_path.to_lowercase();
        let mut valid = || -> Option<()> {
            let rel = crate::install::relative(&entry.rel_path).ok()?;
            let parent = rel.parent()?;
            if !*dirs
                .entry(parent.to_path_buf())
                .or_insert_with(|| ensure_safe_parent(root, parent).is_ok())
            {
                return None;
            }
            let path = root.join(rel);
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file()
                || meta.file_attributes() & REPARSE_POINT != 0
                || meta.len() != entry.size as u64
            {
                return None;
            }
            if CORE_IMAGES.contains(&name.as_str())
                || (entry.mtime >= UNIX_EPOCH_FILETIME && entry.mtime != meta.last_write_time())
            {
                let mut file = File::open(path).ok()?.take(entry.size as u64 + 1);
                let mut hash = crc32fast::Hasher::new();
                let mut buf = vec![0; 128 * 1024];
                loop {
                    let n = file.read(&mut buf).ok()?;
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                }
                if hash.finalize() != entry.crc32 {
                    return None;
                }
            }
            Some(())
        };
        if valid().is_none() {
            damaged.insert(name);
        }
    }
    damaged
}

pub(crate) fn is_managed_root(root: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(root) == norm(&managed_root())
}

// Directory ownership is independent of receipt completeness, running
// process identity and permission to use a Steam account.
pub(super) fn owns_installation(root: &Path) -> bool {
    is_managed_root(root) && ownership::owned(root)
}

pub(crate) fn resolve_steam_root() -> Option<PathBuf> {
    if cfg!(any(test, feature = "previews")) {
        return None;
    }
    let managed = managed_root();
    (owns_installation(&managed) && is_installed(&managed)).then_some(managed)
}

fn valid_package_file(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.contains(['/', '\\', ':', '\0', '\r', '\n', '?', '#'])
        && !name.contains("..")
        && !name.chars().any(char::is_control)
}

fn valid_sha256(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn one<'a>(obj: &'a Obj<'_>, key: &str) -> Result<Option<&'a Value<'a>>, &'static str> {
    let mut values = obj
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .flat_map(|(_, values)| values);
    let first = values.next();
    if values.next().is_some() {
        return Err(MANIFEST_FAILED);
    }
    Ok(first)
}

fn selected<'a>(obj: &'a Obj<'_>, name: &str) -> Result<&'a Obj<'a>, &'static str> {
    let sub = if name.eq_ignore_ascii_case("steam_win64") {
        one(obj, "steamrow")?
    } else {
        one(obj, "win10")?.or(one(obj, "win7-64")?)
    };
    sub.map_or(Ok(obj), |value| value.get_obj().ok_or(MANIFEST_FAILED))
}

fn parse_package_obj(name: &str, obj: &Obj<'_>) -> Result<Package, &'static str> {
    let field = |k: &str| one(obj, k)?.and_then(|v| v.get_str()).ok_or(MANIFEST_FAILED);
    let file = field("file")?;
    let size: u64 = field("size")?.trim().parse().map_err(|_| MANIFEST_FAILED)?;
    let sha256 = field("sha2")?.trim().to_ascii_lowercase();
    if !valid_package_file(file) || size == 0 || size > MAX_PACKAGE_BYTES || !valid_sha256(&sha256)
    {
        return Err(MANIFEST_FAILED);
    }
    Ok(Package {
        name: name.to_owned(),
        file: file.to_owned(),
        size,
        sha256,
    })
}

pub(crate) fn parse_manifest(raw: &str) -> Result<(String, Vec<Package>), &'static str> {
    parse_manifest_with(raw, |_, _| Ok(()))
}

// Inspect the exact same platform entry for the plain ZIP and its optional
// VZ transport. Installed-version probes only need the plain inventory.
fn parse_manifest_with(
    raw: &str,
    mut inspect: impl FnMut(&Package, &Obj<'_>) -> Result<(), &'static str>,
) -> Result<(String, Vec<Package>), &'static str> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(MANIFEST_FAILED);
    }
    // Valve publishes a VDF document with several adjacent roots. The
    // KeyValues parser accepts a single pair. Wrap only the parsing view:
    // keep the exact downloaded bytes and signature blocks for Steam.
    let text = raw.trim_start_matches('\u{feff}').trim_end_matches('\0');
    let document = format!("\"manifest\"\n{{\n{text}\n}}\n");
    let kv = keyvalues_parser::parse(&document).map_err(|_| MANIFEST_FAILED)?;
    if !kv.bases.is_empty() {
        return Err(MANIFEST_FAILED);
    }
    let sections = kv.value.get_obj().ok_or(MANIFEST_FAILED)?;
    let mut names = std::collections::HashSet::new();
    let mut windows = None;
    for (name, values) in sections.iter() {
        let section = name.to_ascii_lowercase();
        if values.len() != 1 || !names.insert(section.clone()) {
            return Err(MANIFEST_FAILED);
        }
        let obj = values[0].get_obj().ok_or(MANIFEST_FAILED)?;
        match section.as_str() {
            "win64" => windows = Some(obj),
            "kvsign2" | "kvsignatures" => {}
            _ => return Err(MANIFEST_FAILED),
        }
    }
    let root = windows.ok_or(MANIFEST_FAILED)?;
    names.clear();
    if root
        .iter()
        .any(|(name, values)| values.len() != 1 || !names.insert(name.to_ascii_lowercase()))
    {
        return Err(MANIFEST_FAILED);
    }
    let version = root
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("version"))
        .and_then(|(_, vals)| vals.first())
        .and_then(|v| v.get_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(MANIFEST_FAILED)?
        .to_owned();

    let mut packages = Vec::new();
    for (name, vals) in root.iter() {
        let Some(obj) = vals.first().and_then(|v| v.get_obj()) else {
            continue;
        };
        let chosen = selected(obj, name)?;
        let package = parse_package_obj(name, chosen)?;
        inspect(&package, chosen)?;
        packages.push(package);
    }
    if packages.is_empty()
        || !packages
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case("steam_win64"))
    {
        return Err(MANIFEST_FAILED);
    }
    Ok((version, packages))
}

fn safe_rel_path(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains(['\0', ':']) {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return None;
    }
    if !out.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(out)
}

fn ensure_safe_parent(root: &Path, rel: &Path) -> Result<PathBuf, &'static str> {
    let mut cur = root.to_path_buf();
    for c in rel.components() {
        let Component::Normal(name) = c else {
            return Err(EXTRACT_FAILED);
        };
        cur.push(name);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_attributes() & REPARSE_POINT != 0 => return Err(EXTRACT_FAILED),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(DISK_FAILED),
            _ => {}
        }
    }
    Ok(cur)
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, &'static str> {
    let b = buf.get(off..off + 2).ok_or(EXTRACT_FAILED)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, &'static str> {
    let b = buf.get(off..off + 4).ok_or(EXTRACT_FAILED)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Safe pure-Rust ZIP extractor supporting Stored (0) and Deflate (8) methods
/// via `flate2`, reading sizes from the Central Directory (handles data
/// descriptors) and strictly blocking zip-slip / symlink entries.
#[cfg(test)]
fn extract_zip_safe(zip_path: &Path, dest: &Path) -> Result<Vec<ExtractedEntry>, &'static str> {
    extract_zip_file(File::open(zip_path).map_err(|_| EXTRACT_FAILED)?, dest)
}

fn extract_zip_file(mut file: File, dest: &Path) -> Result<Vec<ExtractedEntry>, &'static str> {
    fs::create_dir_all(dest).map_err(|_| DISK_FAILED)?;
    let file_len = file.metadata().map_err(|_| EXTRACT_FAILED)?.len();
    if file_len < 22 {
        return Err(EXTRACT_FAILED);
    }
    let tail_len = file_len.min(65_557) as usize;
    file.seek(SeekFrom::Start(file_len - tail_len as u64))
        .map_err(|_| EXTRACT_FAILED)?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail).map_err(|_| EXTRACT_FAILED)?;

    let eocd_sig = [0x50, 0x4B, 0x05, 0x06];
    let mut eocd_off = None;
    for i in (0..=tail.len().saturating_sub(22)).rev() {
        if tail[i..i + 4] == eocd_sig {
            eocd_off = Some(i);
            break;
        }
    }
    let eocd = eocd_off.ok_or(EXTRACT_FAILED)?;
    let eocd_comment_len = read_u16_le(&tail, eocd + 20)? as usize;
    if eocd + 22 + eocd_comment_len != tail.len() {
        return Err(EXTRACT_FAILED);
    }
    let entry_count = read_u16_le(&tail, eocd + 10)? as usize;
    let cd_size = read_u32_le(&tail, eocd + 12)? as usize;
    let cd_offset = read_u32_le(&tail, eocd + 16)? as u64;
    if cd_offset.saturating_add(cd_size as u64) > file_len {
        return Err(EXTRACT_FAILED);
    }
    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|_| EXTRACT_FAILED)?;
    let mut cd = vec![0u8; cd_size];
    file.read_exact(&mut cd).map_err(|_| EXTRACT_FAILED)?;

    let mtime = now_unix_secs();
    let mut extracted = Vec::new();
    let mut seen_dirs = std::collections::HashSet::<String>::new();
    let mut record_dir = |rel_dir: &Path, out: &mut Vec<ExtractedEntry>| {
        let mut prefix = String::new();
        for c in rel_dir.components() {
            if let Component::Normal(name) = c {
                prefix.push_str(&name.to_string_lossy());
                prefix.push('\\');
                if seen_dirs.insert(prefix.to_lowercase()) {
                    out.push(ExtractedEntry {
                        rel_path: prefix.clone(),
                        size: -1,
                        mtime,
                        crc32: 0,
                    });
                }
            }
        }
    };

    let mut pos = 0usize;
    let mut buf = [0u8; 32 * 1024];
    for _ in 0..entry_count {
        if read_u32_le(&cd, pos)? != 0x0201_4B50 {
            return Err(EXTRACT_FAILED);
        }
        let made_by = read_u16_le(&cd, pos + 4)?;
        let method = read_u16_le(&cd, pos + 10)?;
        let expected_crc = read_u32_le(&cd, pos + 16)?;
        let comp_size = read_u32_le(&cd, pos + 20)? as u64;
        let uncomp_size = read_u32_le(&cd, pos + 24)? as u64;
        let name_len = read_u16_le(&cd, pos + 28)? as usize;
        let extra_len = read_u16_le(&cd, pos + 30)? as usize;
        let comment_len = read_u16_le(&cd, pos + 32)? as usize;
        let ext_attr = read_u32_le(&cd, pos + 38)?;
        let local_off = read_u32_le(&cd, pos + 42)? as u64;

        let name_end = pos + 46 + name_len;
        let raw_name = std::str::from_utf8(cd.get(pos + 46..name_end).ok_or(EXTRACT_FAILED)?)
            .map_err(|_| EXTRACT_FAILED)?;
        pos = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or(EXTRACT_FAILED)?;
        if pos > cd.len() {
            return Err(EXTRACT_FAILED);
        }

        // Skip Unix symlinks (S_IFLNK = 0o120000).
        if (made_by >> 8) == 3 && ((ext_attr >> 16) & 0o170000) == 0o120000 {
            continue;
        }
        let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
        let rel = safe_rel_path(raw_name).ok_or(EXTRACT_FAILED)?;
        // Never let an archive target the updater's own cache or metadata.
        if crate::install::relative(raw_name).is_err()
            || rel
                .components()
                .next()
                .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case("package"))
        {
            return Err(EXTRACT_FAILED);
        }
        let target = ensure_safe_parent(dest, &rel)?;
        if is_dir {
            fs::create_dir_all(&target).map_err(|_| DISK_FAILED)?;
            record_dir(&rel, &mut extracted);
            continue;
        }
        if let Some(parent_rel) = rel.parent().filter(|p| !p.as_os_str().is_empty()) {
            record_dir(parent_rel, &mut extracted);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|_| DISK_FAILED)?;
        }

        file.seek(SeekFrom::Start(local_off))
            .map_err(|_| EXTRACT_FAILED)?;
        let mut lfh = [0u8; 30];
        file.read_exact(&mut lfh).map_err(|_| EXTRACT_FAILED)?;
        if read_u32_le(&lfh, 0)? != 0x0403_4B50 {
            return Err(EXTRACT_FAILED);
        }
        let lfh_name_len = read_u16_le(&lfh, 26)? as u64;
        let lfh_extra_len = read_u16_le(&lfh, 28)? as u64;
        let data_off = local_off
            .checked_add(30)
            .and_then(|v| v.checked_add(lfh_name_len))
            .and_then(|v| v.checked_add(lfh_extra_len))
            .ok_or(EXTRACT_FAILED)?;
        if data_off.saturating_add(comp_size) > file_len {
            return Err(EXTRACT_FAILED);
        }
        file.seek(SeekFrom::Start(data_off))
            .map_err(|_| EXTRACT_FAILED)?;

        let mut out = tempfile::NamedTempFile::new_in(target.parent().ok_or(EXTRACT_FAILED)?)
            .map_err(|_| DISK_FAILED)?;
        let limited = (&mut file).take(comp_size);
        let mut written = 0u64;
        let mut crc = 0xFFFF_FFFFu32;
        match method {
            0 => {
                let mut reader = limited;
                loop {
                    let n = reader.read(&mut buf).map_err(|_| EXTRACT_FAILED)?;
                    if n == 0 {
                        break;
                    }
                    written = written.saturating_add(n as u64);
                    if written > uncomp_size {
                        return Err(EXTRACT_FAILED);
                    }
                    crc = crc32_update(crc, &buf[..n]);
                    out.write_all(&buf[..n]).map_err(|_| DISK_FAILED)?;
                }
            }
            8 => {
                let mut decoder = DeflateDecoder::new(limited);
                loop {
                    let n = decoder.read(&mut buf).map_err(|_| EXTRACT_FAILED)?;
                    if n == 0 {
                        break;
                    }
                    written = written.saturating_add(n as u64);
                    if written > uncomp_size {
                        return Err(EXTRACT_FAILED);
                    }
                    crc = crc32_update(crc, &buf[..n]);
                    out.write_all(&buf[..n]).map_err(|_| DISK_FAILED)?;
                }
            }
            _ => return Err(EXTRACT_FAILED),
        }
        if written != uncomp_size || !crc != expected_crc {
            return Err(EXTRACT_FAILED);
        }
        drop(out.persist(&target).map_err(|_| DISK_FAILED)?);
        // Windows finalizes last-write time when the writer closes. Moving
        // from the private stage on this same volume preserves that value.
        let mtime = fs::symlink_metadata(&target)
            .map_err(|_| DISK_FAILED)?
            .last_write_time();
        let rel_str = rel.to_string_lossy().replace('/', "\\");
        extracted.push(ExtractedEntry {
            rel_path: rel_str,
            size: written as i64,
            mtime,
            crc32: !crc,
        });
    }
    Ok(extracted)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[cfg(test)]
fn cached_package(path: &Path, pkg: &Package) -> Result<bool, &'static str> {
    Ok(packages::cached(path, pkg)?.is_some())
}

#[cfg(test)]
fn install_packages(
    root: &Path,
    manifest_raw: &str,
    busy: impl Fn(&Path) -> bool,
    progress: impl Fn(usize, usize),
    mut download_verified: impl FnMut(&Package, &Path) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    install_with(
        root,
        manifest_raw,
        busy,
        |stage| {
            if let SetupProgress::Packages(done, total) = stage {
                progress(done, total);
            }
        },
        |archives, idle, progress| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(packages::acquire(archives, idle, progress, |pkg, part| {
                std::future::ready((|| {
                    if let Some(file) = packages::cached(part, pkg)? {
                        return Ok(file);
                    }
                    download_verified(pkg, part)?;
                    packages::cached(part, pkg)?.ok_or(VERIFY_FAILED)
                })())
            }))
        },
    )
}

#[cfg(any(test, not(feature = "previews")))]
fn install_with(
    root: &Path,
    manifest_raw: &str,
    busy: impl Fn(&Path) -> bool,
    progress: impl Fn(SetupProgress),
    acquire: impl FnOnce(
        &[(&Package, PathBuf)],
        &dyn Fn() -> Result<(), &'static str>,
        &dyn Fn(usize, usize),
    ) -> Result<Vec<File>, &'static str>,
) -> Result<(), &'static str> {
    install_from(root, manifest_raw, busy, progress, acquire, recovery::usable_legacy)
}

#[cfg(any(test, not(feature = "previews")))]
fn install_from(
    root: &Path,
    manifest_raw: &str,
    busy: impl Fn(&Path) -> bool,
    progress: impl Fn(SetupProgress),
    acquire: impl FnOnce(
        &[(&Package, PathBuf)],
        &dyn Fn() -> Result<(), &'static str>,
        &dyn Fn(usize, usize),
    ) -> Result<Vec<File>, &'static str>,
    legacy: impl Fn(&Path) -> bool,
) -> Result<(), &'static str> {
    let (version, packages, wire) = wire::manifest(manifest_raw)?;
    let dir = root.join("package");
    let pending = dir.join(PENDING);
    let idle = || if busy(root) { Err(BUSY) } else { Ok(()) };
    idle()?;
    let mut setup = match ownership::Setup::begin(root) {
        Ok(setup) => setup,
        Err(_) if legacy(root) => ownership::Setup::recover(root, &legacy)?,
        Err(err) => return Err(err),
    };
    let previous = read_metadata(&dir.join(MANIFEST), MAX_MANIFEST_BYTES as u64);
    let previous_manifest = previous.as_deref().and_then(|raw| parse_manifest(raw).ok());
    if previous_manifest.as_ref().is_some_and(|(local, _)| newer_version(local, &version)) {
        return Err("Установлена более новая версия модуля Steam. Файлы не изменены.");
    }
    // Never use an unrelated or Valve-replaced inventory to authorize
    // skipping a verification, or to construct the list of files to remove.
    let (old, entries) = previous.as_deref()
        .filter(|_| !setup.recovering && publication_finished(root))
        .and_then(|raw| {
            let entries = read_inventory(&dir.join(RECEIPT), Some(raw), Inventory::All)?;
            lists_core_images(&entries).then_some(())?;
            let (_, packages) = previous_manifest?;
            Some((packages, entries))
        })
        .unwrap_or_default();
    let damaged = damaged_files(root, &entries);
    let current = !old.is_empty() && damaged.is_empty() && previous.as_deref() == Some(manifest_raw);
    let mut plan = wire::Plan::new(
        &dir,
        previous.as_deref(),
        &old,
        entries,
        &damaged,
        &packages,
        &wire,
    );
    let mut groups = Vec::new();
    let mut seen = std::collections::HashMap::new();
    let mut publication = Vec::new();
    let mut archives = Vec::new();
    for (plain, pkg) in packages.iter().zip(&wire) {
        if current || !plan.needed(plain) {
            // Maintenance checks what Steam kept. A missing optional cache
            // entry is not a reason to redownload a healthy installation.
            let path = dir.join(&pkg.file);
            if path.try_exists().map_err(|_| DISK_FAILED)?
                && packages::verified_copy(&dir, &[pkg])?.is_none()
            {
                archives.push((pkg, path));
            }
            continue;
        }
        // Distinct names can identify one physical archive. Never give two
        // requests write access to the same content-addressed partial.
        let index = *seen.entry(&pkg.sha256).or_insert_with(|| {
            groups.push(vec![pkg]);
            groups.len() - 1
        });
        publication.push((index, plain, pkg));
    }
    // An unchanged package may own the only surviving copy after an update.
    // Include all names for a requested digest, keeping the requested one first.
    for pkg in &wire {
        if let Some(&index) = seen.get(&pkg.sha256) {
            let names = &mut groups[index];
            if names[0].size != pkg.size {
                return Err(MANIFEST_FAILED);
            }
            if names[0].file != pkg.file {
                names.push(pkg);
            }
        }
    }
    // A Valve update can leave a launchable installation without our flat
    // receipt. Keep it usable through acquisition and staging. Its inventory
    // still cannot authorize reusing or retiring any files.
    let defer_pending = !old.is_empty() || (!setup.recovering && is_installed(root));
    if !defer_pending && !setup.recovering {
        // An incomplete installation must never be launched.
        ownership::mark_pending(&pending)?;
    }
    // Keep handles open without write or deletion sharing until extraction.
    // A verified copy counts once and never enters the downloader again.
    let total = groups.len() + archives.len();
    let mut sources = Vec::with_capacity(groups.len());
    let mut verified = Vec::new();
    if total > 0 {
        progress(SetupProgress::Packages(0, total));
    }
    for names in groups {
        idle()?;
        if let Some((source, file)) = packages::verified_copy(&dir, &names)? {
            sources.push(source);
            verified.push(file);
            progress(SetupProgress::Packages(verified.len(), total));
            continue;
        }
        let pkg = names[0];
        let path = dir.join(&pkg.file);
        if root.ends_with("steam-runtime-repair") {
            if let Some(source) = root.parent()
                .and_then(|base| packages::reuse_archive(&base.join("steam-runtime"), &path, pkg)) {
                sources.push(path);
                verified.push(source);
                progress(SetupProgress::Packages(verified.len(), total));
                continue;
            }
        }
        sources.push(path.clone());
        archives.push((pkg, path));
    }
    let cached = verified.len();
    let needed_bytes: u64 = archives.iter().map(|(pkg, _)| pkg.size).sum();
    check_runtime_disk_space(root, needed_bytes)?;
    // Even an entirely cached update must claim the publication guard.
    if !current || total > 0 {
        verified.extend(acquire(&archives, &idle, &|done, _| {
            if done > 0 {
                progress(SetupProgress::Packages(cached + done, total));
            }
        })?);
    }
    if verified.len() != total {
        return Err(VERIFY_FAILED);
    }

    // Validate every member of every changed archive away from the working
    // installation. A bad final ZIP or CRC leaves the previous version usable.
    idle()?;
    if current {
        if previous != read_metadata(&dir.join(MANIFEST), MAX_MANIFEST_BYTES as u64)
            || !ownership::owned(root)
        {
            return Err(BUSY);
        }
        prune_package_cache(&dir, &wire);
        return Ok(());
    }
    let stage = tempfile::tempdir_in(&dir).map_err(|_| DISK_FAILED)?;
    let members = publication.len();
    for (done, (index, plain, transport)) in publication.into_iter().enumerate() {
        progress(SetupProgress::Unpack(done, members));
        let part = &sources[index];
        idle()?;
        // Keep Valve's verified archive, including its original file name.
        // A VZ is only expanded to an ephemeral file during extraction.
        if part.file_name() != Some(std::ffi::OsStr::new(&transport.file)) {
            let alias = dir.join(&transport.file);
            let mut other = tempfile::NamedTempFile::new_in(&dir).map_err(|_| DISK_FAILED)?;
            std::io::copy(&mut File::open(part).map_err(|_| DISK_FAILED)?, &mut other)
                .map_err(|_| DISK_FAILED)?;
            other.persist(alias).map_err(|_| DISK_FAILED)?;
        }
        let mut archive = File::open(part).map_err(|_| DISK_FAILED)?;
        if plain.file != transport.file {
            let mut output = tempfile::tempfile_in(&dir).map_err(|_| DISK_FAILED)?;
            vz::expand(transport, &mut archive, &mut output)?;
            archive = output;
        }
        let extracted = extract_zip_file(archive, stage.path()).inspect_err(|err| {
            #[cfg(not(test))]
            super::log(&format!(
                "Steam runtime archive {} failed, {}",
                part.file_name().unwrap_or_default().to_string_lossy(),
                err
            ));
            #[cfg(test)]
            eprintln!("Archive {part:?}: {err}");
        })?;
        plan.record(plain, extracted);
    }
    progress(SetupProgress::Applying);
    let prepared = plan.finish(manifest_raw, &packages)?;
    for (rel, directory) in &prepared.writes {
        let dest = ensure_safe_parent(root, rel)?;
        match fs::symlink_metadata(&dest) {
            Ok(meta) if meta.is_dir() != *directory => return Err(DISK_FAILED),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(DISK_FAILED),
            _ => {}
        }
    }
    idle()?;
    if previous != read_metadata(&dir.join(MANIFEST), MAX_MANIFEST_BYTES as u64) {
        return Err(BUSY);
    }
    if setup.recovering && !legacy(root) {
        return Err(BUSY);
    }
    idle()?;
    setup.before_publication()?;
    if defer_pending {
        ownership::mark_pending(&pending)?;
    }
    for (rel, directory) in &prepared.writes {
        let dest = ensure_safe_parent(root, rel)?;
        if *directory {
            fs::create_dir_all(dest).map_err(|_| DISK_FAILED)?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|_| DISK_FAILED)?;
            }
            setup.publish_file(&stage.path().join(rel), &dest)?;
        }
    }
    idle()?;
    setup.publish_metadata(&dir.join(INDEX), &prepared.index)?;
    setup.publish_metadata(&dir.join(RECEIPT), prepared.receipt.as_bytes())?;
    setup.publish_metadata(&dir.join(INSTALLED), prepared.valve_installed.as_bytes())?;
    setup.publish_metadata(&dir.join(MANIFEST), manifest_raw.as_bytes())?;
    installation_record(root)
        .filter(|(_, entries)| core_images_present(root, entries))
        .ok_or(EXTRACT_FAILED)?;
    fs::remove_file(pending).map_err(|_| DISK_FAILED)?;
    // Only the trusted previous inventory can retire files. Never follow
    // reparse points or clear a read-only bit on another hard link.
    for rel in &prepared.obsolete_files {
        if let Ok(path) = ensure_safe_parent(root, rel) {
            let _ = crate::install::discard_partial(&path);
        }
    }
    prune_package_cache(&dir, &wire);
    drop(verified);
    Ok(())
}

#[cfg(any(test, not(feature = "previews")))]
fn prune_package_cache(dir: &Path, active_wire: &[Package]) {
    let keep: std::collections::HashSet<_> = active_wire
        .iter().map(|p| p.file.to_ascii_lowercase()).collect();
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if wire::archive_name(name) && !keep.contains(&name.to_ascii_lowercase()) {
            let _ = crate::install::discard_partial(&entry.path());
        }
    }
}

#[cfg(any(test, not(feature = "previews")))]
fn check_runtime_disk_space(root: &Path, needed_wire_bytes: u64) -> Result<(), &'static str> {
    if needed_wire_bytes == 0 {
        return Ok(());
    }
    let anchor = if root.exists() {
        root
    } else {
        root.parent().unwrap_or(root)
    };
    let required = needed_wire_bytes
        .saturating_mul(5)
        .saturating_div(2)
        .saturating_add(128 * 1024 * 1024);
    if let Some((_, free)) = crate::native::capacity(crate::library::drive(anchor)) {
        if free < required {
            return Err("Недостаточно свободного места на диске для встроенного модуля Steam.");
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupIntent {
    Install,
    ManualUpdate,
    UpdateBeforePlay,
}

#[cfg(any(test, not(feature = "previews")))]
fn previous_for_play(root: &Path, intent: SetupIntent) -> Option<Record> {
    if intent != SetupIntent::UpdateBeforePlay
        || !publication_finished(root)
        || !ownership::owned(root)
    {
        return None;
    }
    read_record(root, Inventory::All).filter(|r| core_images_present(root, &r.entries))
}

#[cfg(any(test, not(feature = "previews")))]
fn can_keep_previous(
    root: &Path,
    previous: Option<&Record>,
    error: &'static str,
    busy: impl FnOnce(&Path) -> bool,
) -> bool {
    // A failed optional transfer must not turn a verified, unchanged runtime
    // into a failed launch. No fallback on repair, verification or write errors.
    error == DOWNLOAD_FAILED
        && previous.is_some_and(|record| {
            previous_for_play(root, SetupIntent::UpdateBeforePlay).as_ref() == Some(record)
                && damaged_files(root, &record.entries).is_empty()
                && !busy(root)
        })
}

pub(crate) fn ensure_installed_or_updated<T>(
    intent: SetupIntent,
    progress: impl Fn(SetupProgress),
    begin_write: impl FnOnce() -> Option<T>,
) -> Result<PathBuf, &'static str> {
    #[cfg(any(test, feature = "previews"))]
    {
        let _ = (intent, progress, begin_write);
        Err("Недоступно в тестовом режиме.")
    }
    #[cfg(not(any(test, feature = "previews")))]
    {
        let root = managed_root();
        let _guard = setup_lock(&root)?;
        // A Steam self-update can replace everything in package/. Rebuild
        // our inventory instead of treating a valid old installation as a
        // cache hit (which would return without ever making it launchable).
        if let Err(error) = ownership::check_destination(&root) {
            if !recovery::usable_legacy(&root) {
                return Err(error);
            }
        }
        if intent == SetupIntent::Install
            && owns_installation(&root)
            && complete_install(&root)
                .is_some_and(|(_, entries)| damaged_files(&root, &entries).is_empty())
        {
            return Ok(root);
        }
        if super::steam_client::runtime_busy(&root) {
            return Err(BUSY);
        }
        let fresh = super::steam_client::fresh_install(&root, &_guard);
        let rt = crate::accounts::service().ok_or(DOWNLOAD_FAILED)?;
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(35))
            .build()
            .map_err(|_| DOWNLOAD_FAILED)?;

        let previous = previous_for_play(&root, intent);
        let manifest = rt.block_on(async {
            match download_manifest(&client).await {
                Err(DOWNLOAD_FAILED) if previous.is_none() => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    download_manifest(&client).await
                }
                other => other,
            }
        });
        // Hold the guard across unpack, publication, and final verification.
        // A final exit during download may instead withdraw the reservation.
        let mut _write = None;
        let result = manifest.and_then(|raw| {
            install_with(
                &root,
                &raw,
                super::steam_client::runtime_busy,
                &progress,
                |archives, idle, pkg_progress| {
                    let verified = rt.block_on(packages::fetch(
                        &client, archives, idle, pkg_progress, &progress,
                    ))?;
                    _write = Some(begin_write().ok_or(
                        "Установка модуля Steam остановлена при закрытии DASH.",
                    )?);
                    Ok(verified)
                },
            )
        });
        invalidate_update_cache();
        if let Err(error) = result {
            if can_keep_previous(&root, previous.as_ref(), error, super::steam_client::runtime_busy)
            {
                return Ok(root);
            }
            return Err(error);
        }
        if !owns_installation(&root) || !is_installed(&root) {
            return Err(VERIFY_FAILED);
        }
        if let Some(fresh) = fresh {
            fresh.finish();
        }
        Ok(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn build_zip(entries: &[(&str, &[u8], u16)]) -> Vec<u8> {
        use flate2::{write::DeflateEncoder, Compression};
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, body, method) in entries {
            let compressed = match method {
                0 => body.to_vec(),
                8 => {
                    let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
                    enc.write_all(body).unwrap();
                    enc.finish().unwrap()
                }
                _ => panic!("unsupported test method"),
            };
            let crc = crc32(body);
            let local_off = out.len() as u32;
            let name_b = name.as_bytes();
            // Local file header
            out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(&compressed);
            // Central directory entry
            cd.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(body.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_b);
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn parse_manifest_selects_steamrow_and_skips_steamchina() {
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let sha_c = "c".repeat(64);
        let raw = format!(
            "\"win64\"\n{{\n\
             \t\"version\"\t\"1797911173\"\n\
             \t\"ostype\"\t\"win10\"\n\
             \t\"steam_win64\"\n\t{{\n\
             \t\t\"steamrow\"\n\t\t{{\n\t\t\t\"file\"\t\"steam_row.zip.1\"\n\t\t\t\"size\"\t\"100\"\n\t\t\t\"sha2\"\t\"{sha_a}\"\n\t\t}}\n\
             \t\t\"steamchina\"\n\t\t{{\n\t\t\t\"file\"\t\"steam_cn.zip.1\"\n\t\t\t\"size\"\t\"99\"\n\t\t\t\"sha2\"\t\"{sha_c}\"\n\t\t}}\n\
             \t}}\n\
             \t\"bins_cef_win64\"\n\t{{\n\
             \t\t\"file\"\t\"cef_64.zip.1\"\n\t\t\"size\"\t\"200\"\n\t\t\"sha2\"\t\"{sha_b}\"\n\t}}\n\
             }}\n"
        );
        let (ver, pkgs) = parse_manifest(&raw).unwrap();
        assert_eq!(ver, "1797911173");
        assert_eq!(pkgs.len(), 2);
        let steam = pkgs.iter().find(|p| p.name == "steam_win64").unwrap();
        assert_eq!(steam.file, "steam_row.zip.1");
        assert_eq!(steam.size, 100);
        let cef = pkgs.iter().find(|p| p.name == "bins_cef_win64").unwrap();
        assert_eq!(cef.file, "cef_64.zip.1");
        assert_eq!(cef.size, 200);
    }

    #[test]
    fn parse_manifest_rejects_traversal_and_invalid_hashes() {
        let bad_file = format!(
            "\"win64\"\n{{\n\"version\"\t\"1\"\n\"steam_win64\"\n{{\n\"file\"\t\"../evil.zip\"\n\"size\"\t\"10\"\n\"sha2\"\t\"{}\"\n}}\n}}",
            "a".repeat(64)
        );
        assert!(parse_manifest(&bad_file).is_err());
        let bad_sha = "\"win64\"\n{\n\"version\"\t\"1\"\n\"steam_win64\"\n{\n\"file\"\t\"a.zip\"\n\"size\"\t\"10\"\n\"sha2\"\t\"1234\"\n}\n}";
        assert!(parse_manifest(bad_sha).is_err());
        assert!(parse_manifest("\"win64\"\n{\n\"version\"\t\"1\"\n}").is_err());
        assert!(parse_manifest("\"win32\"\n{\n\"version\"\t\"1\"\n}").is_err());
    }

    #[test]
    fn extract_zip_safe_extracts_stored_and_deflated_and_blocks_zip_slip() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("good.zip");
        let dest = dir.path().join("out");
        let body_a = b"stored payload";
        let body_b = b"deflated payload repeated repeated repeated";
        let bytes = build_zip(&[("steam.exe", body_a, 0), ("bin/cef/helper.dll", body_b, 8)]);
        fs::write(&zip_path, bytes).unwrap();
        let entries = extract_zip_safe(&zip_path, &dest).unwrap();
        assert_eq!(fs::read(dest.join("steam.exe")).unwrap(), body_a);
        assert_eq!(fs::read(dest.join("bin/cef/helper.dll")).unwrap(), body_b);

        let manifest = format_receipt("test", &entries);
        assert!(manifest.contains(&format!("steam.exe,{};", body_a.len())));
        assert!(manifest.contains(&format!(";{}\r\n", crc32(body_a))));
        assert!(manifest.contains("bin\\,-1;"));
        assert!(manifest.contains("bin\\cef\\,-1;"));
        assert!(manifest.contains(&format!("bin\\cef\\helper.dll,{};", body_b.len())));
        assert!(manifest.contains(&format!(";{}\r\n", crc32(body_b))));
        assert!(manifest.contains("DASH1="));

        let evil_path = dir.path().join("evil.zip");
        let evil_bytes = build_zip(&[("../escape.txt", b"nope", 0)]);
        fs::write(&evil_path, evil_bytes).unwrap();
        assert!(extract_zip_safe(&evil_path, &dest).is_err());
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn incremental_update_helpers_diff_and_parse_existing_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let pkg_dir = dir.path().join("package");
        fs::create_dir_all(&pkg_dir).unwrap();
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let manifest_raw = format!(
            "\"win64\"\n{{\n\t\"version\"\t\"1797911173\"\n\t\"steam_win64\"\n\t{{\n\t\t\"file\"\t\"steam.zip.1\"\n\t\t\"size\"\t\"10\"\n\t\t\"sha2\"\t\"{sha_a}\"\n\t}}\n}}\n"
        );
        fs::write(pkg_dir.join("steam_client_win64.manifest"), &manifest_raw).unwrap();
        assert_eq!(
            local_manifest_version(dir.path()).as_deref(),
            Some("1797911173")
        );

        let installed_path = pkg_dir.join("steam_client_win64.installed");
        fs::write(
            &installed_path,
            "steam.exe,10;1700000000;12345\r\nbin\\,-1;1700000000;0\r\nOSVER=20\r\nVERSION=3\r\nSHA1=ABC\r\n",
        )
        .unwrap();
        let existing = parse_existing_installed(&installed_path, None);
        assert_eq!(existing.len(), 2);
        assert_eq!(existing[0].rel_path, "steam.exe");
        assert_eq!(existing[0].size, 10);
        assert_eq!(existing[1].size, -1);

        let old = vec![
            Package {
                name: "steam_win64".into(),
                file: "s1.zip".into(),
                size: 10,
                sha256: sha_a.clone(),
            },
            Package {
                name: "bins_win64".into(),
                file: "b1.zip".into(),
                size: 20,
                sha256: sha_a.clone(),
            },
        ];
        let new = vec![
            Package {
                name: "steam_win64".into(),
                file: "s1.zip".into(),
                size: 10,
                sha256: sha_a,
            },
            Package {
                name: "bins_win64".into(),
                file: "b2.zip".into(),
                size: 22,
                sha256: sha_b,
            },
        ];
        let diff = diff_packages(&old, &new);
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].name, "bins_win64");
    }

    fn runtime_fixture(version: u32) -> (String, Vec<u8>) {
        let exe = version.to_string();
        let zip = build_zip(&[
            ("steam.exe", exe.as_bytes(), 0),
            ("steamclient64.dll", b"dll", 8),
        ]);
        let manifest = format!(
            r#""win64" {{
                "version" "{version}"
                "steam_win64" {{
                    "file" "steam.zip.{version:040x}"
                    "size" "{}"
                    "sha2" "{}"
                }}
            }}"#,
            zip.len(),
            hex_lower(&Sha256::digest(&zip))
        );
        (manifest, zip)
    }

    fn archive_entry(name: &str, data: &[u8]) -> String {
        let hash = hex_lower(&Sha256::digest(data));
        format!(
            r#""{name}" {{ "file" "{name}.zip.{}" "size" "{}" "sha2" "{hash}" }}"#,
            &hash[..40],
            data.len()
        )
    }

    #[test]
    fn managed_steam_setup_and_launch_cannot_overlap() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let setup = setup_lock(&root).unwrap();
        assert_eq!(try_setup_lock(&root).unwrap_err(), BUSY);
        drop(setup);
        let launch = try_setup_lock(&root).unwrap();
        assert_eq!(try_setup_lock(&root).unwrap_err(), BUSY);
        drop(launch);
        drop(setup_lock(&root).unwrap());
    }

    fn legacy_copy(base: &Path) -> (PathBuf, String, Vec<u8>) {
        let root = base.join("steam-runtime");
        let (raw, zip) = runtime_fixture(1);
        install_packages(&root, &raw, |_| false, |_, _| {}, |_, part| {
            fs::write(part, &zip).map_err(|_| DISK_FAILED)
        }).unwrap();
        let package = root.join("package");
        for name in [ownership::OWNER, RECEIPT, INDEX] {
            fs::remove_file(package.join(name)).unwrap();
        }
        assert!(is_installed(&root));
        assert!(!ownership::owned(&root));
        (root, raw, zip)
    }

    #[test]
    fn legacy_runtime_rebuilds_private_inventory_without_download_and_keeps_user_data() {
        let temp = tempfile::tempdir().unwrap();
        let (root, raw, _) = legacy_copy(temp.path());
        let dir = root.join("package");
        for name in ["config", "userdata", "steamapps"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("keep.txt"), name).unwrap();
        }
        let stale = dir.join(format!("old.zip.{:040x}", 7));
        fs::write(&stale, b"old").unwrap();
        fs::write(dir.join("steam_client_metrics.bin"), b"keep").unwrap();
        let trusted = |p: &Path| recovery::legacy_at(p, temp.path(), |_| true);
        assert_eq!(recovery::select(temp.path(), trusted), root);
        assert_eq!(recovery::select(temp.path(), |_| false), temp.path().join("steam-runtime-repair"));
        assert!(!recovery::legacy_at(&root, temp.path(), |_| false));
        // A same-size damaged DLL cannot be blessed by the Valve listing.
        fs::write(root.join("steamclient64.dll"), b"bad").unwrap();
        install_from(&root, &raw, |_| false, |_| {}, |archives, _, _| {
            assert!(archives.is_empty());
            Ok(vec![])
        }, trusted).unwrap();
        assert_eq!(fs::read(root.join("steamclient64.dll")).unwrap(), b"dll");
        assert!(ownership::owned(&root) && is_installed(&root));
        assert!(!stale.exists());
        assert_eq!(fs::read(dir.join("steam_client_metrics.bin")).unwrap(), b"keep");
        for name in ["config", "userdata", "steamapps"] {
            assert_eq!(fs::read_to_string(root.join(name).join("keep.txt")).unwrap(), name);
        }
        install_packages(&root, &raw, |_| false, |_, _| panic!("unnecessary work"),
            |_, _| panic!("duplicate download")).unwrap();
    }

    #[test]
    fn runtime_update_and_recovery_never_publish_over_game_profiles() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (initial, archive) = runtime_fixture(1);
        let install = |raw: &str, zip: &[u8]| {
            install_packages(&root, raw, |_| false, |_, _| {}, |_, path| {
                fs::write(path, zip).map_err(|_| DISK_FAILED)
            }).unwrap();
        };
        install(&initial, &archive);
        let files = [
            "userdata/18/1422450/local/cfg/video.txt",
            "userdata/18/1422450/remote/settings.cfg",
            "config/loginusers.vdf",
            "steamapps/appmanifest_1422450.acf",
        ];
        for path in files {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, path).unwrap();
        }
        let update = build_zip(&[
            ("steam.exe", b"2", 0),
            ("steamclient64.dll", b"dll", 8),
            ("UserData/18/1422450/local/cfg/video.txt", b"default", 0),
            (files[1], b"default", 8),
            (files[2], b"default", 0),
            (files[3], b"default", 0),
        ]);
        let raw = format!(r#""win64" {{ "version" "2" {} }}"#, archive_entry("steam_win64", &update));
        let verify = || {
            assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"2");
            for path in files {
                assert_eq!(fs::read_to_string(root.join(path)).unwrap(), path);
            }
            let (_, inventory) = installation_record(&root).unwrap();
            assert_eq!(inventory.len(), CORE_IMAGES.len());
        };
        install(&raw, &update);
        verify();
        for name in [ownership::OWNER, RECEIPT, INDEX] {
            fs::remove_file(root.join("package").join(name)).unwrap();
        }
        install_from(&root, &raw, |_| false, |_| {}, |archives, _, _| {
            assert!(archives.is_empty());
            Ok(vec![])
        }, |path| recovery::legacy_at(path, temp.path(), |_| true)).unwrap();
        verify();
        install_packages(&root, &raw, |_| false, |_, _| panic!("unnecessary repair"),
            |_, _| panic!("unnecessary download")).unwrap();
    }

    #[test]
    fn legacy_runtime_does_not_claim_a_changed_registration_or_broken_archive() {
        let temp = tempfile::tempdir().unwrap();
        let (root, raw, zip) = legacy_copy(temp.path());
        let dir = root.join("package");
        let archive = dir.join(&parse_manifest(&raw).unwrap().1[0].file);
        let same = |p: &Path| recovery::legacy_at(p, temp.path(), |_| true);
        let before = fs::read(dir.join(INSTALLED)).unwrap();
        let allowed = std::cell::Cell::new(true);
        assert!(install_from(&root, &raw, |_| false, |_| {}, |_, _, _| {
            allowed.set(false);
            Ok(vec![])
        }, |p| same(p) && allowed.get()).is_err());
        assert!(!ownership::owned(&root));
        fs::write(&archive, vec![1; zip.len()]).unwrap();
        assert_eq!(install_from(&root, &raw, |_| false, |_| {}, |archives, _, _| {
            assert_eq!(archives.len(), 1);
            Err(DOWNLOAD_FAILED)
        }, same), Err(DOWNLOAD_FAILED));
        assert_eq!(fs::read(dir.join(INSTALLED)).unwrap(), before);
        assert!(!dir.join(PENDING).exists());
        assert!(!dir.join(ownership::OWNER).exists());
        assert!(same(&root));
        install_from(&root, &raw, |_| false, |_| {}, |archives, _, _| {
            assert_eq!(archives.len(), 1);
            let (pkg, path) = &archives[0];
            fs::write(path, &zip).unwrap();
            Ok(vec![packages::cached(path, pkg)?.unwrap()])
        }, same).unwrap();
        assert!(ownership::owned(&root));
    }

    #[test]
    fn interrupted_legacy_claim_is_retried_without_trusting_local_inventory() {
        let temp = tempfile::tempdir().unwrap();
        let (root, raw, _) = legacy_copy(temp.path());
        let dir = root.join("package");
        ownership::mark_pending(&dir.join(PENDING)).unwrap();
        assert!(!is_installed(&root));
        let trusted = |p: &Path| recovery::legacy_at(p, temp.path(), |_| true);
        assert_eq!(recovery::select(temp.path(), trusted), root);
        install_from(&root, &raw, |_| false, |_| {}, |archives, _, _| {
            assert!(archives.is_empty());
            Ok(vec![])
        }, trusted).unwrap();
        assert!(is_installed(&root) && ownership::owned(&root));
    }

    #[test]
    fn optional_steam_update_keeps_only_the_same_intact_idle_runtime_on_network_failure() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let intent = SetupIntent::UpdateBeforePlay;
        assert!(previous_for_play(&root, intent).is_none());
        let (raw, zip) = runtime_fixture(1);
        install_packages(&root, &raw, |_| false, |_, _| {}, |_, part| {
            fs::write(part, &zip).map_err(|_| DISK_FAILED)
        }).unwrap();
        assert!(previous_for_play(&root, SetupIntent::Install).is_none());
        assert!(previous_for_play(&root, SetupIntent::ManualUpdate).is_none());
        let mut previous = previous_for_play(&root, intent).unwrap();
        let resume = |record: Option<&Record>, error| {
            can_keep_previous(&root, record, error, |_| false)
        };
        assert!(!resume(None, DOWNLOAD_FAILED));
        assert!(resume(Some(&previous), DOWNLOAD_FAILED));
        for error in [BUSY, VERIFY_FAILED, MANIFEST_FAILED, DISK_FAILED] {
            assert!(!resume(Some(&previous), error));
        }
        assert!(!can_keep_previous(&root, Some(&previous), DOWNLOAD_FAILED, |_| true));
        previous.version.push('0');
        assert!(!resume(Some(&previous), DOWNLOAD_FAILED));
        let previous = previous_for_play(&root, intent).unwrap();
        fs::write(root.join("steam.exe"), b"2").unwrap();
        assert!(!resume(Some(&previous), DOWNLOAD_FAILED));
    }

    #[test]
    fn maintenance_repairs_only_damaged_archives_and_prunes_after_success() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (raw, zip) = runtime_fixture(1);
        let dir = root.join("package");
        let install = || install_packages(&root, &raw, |_| false, |_, _| {}, |_, part| {
            fs::write(part, &zip).map_err(|_| DISK_FAILED)
        }).unwrap();
        install();
        let before = fs::read(dir.join(RECEIPT)).unwrap();
        let archive = dir.join(&wire::packages(&raw).unwrap().1[0].file);
        let old = dir.join(format!("old.zip.{:040x}", 7));
        fs::write(&old, b"old").unwrap();
        fs::write(&archive, vec![7; zip.len()]).unwrap();
        // A failed CDN request leaves a partial file for the next run.
        assert_eq!(install_packages(&root, &raw, |_| false, |_, _| {},
            |_, part| {
                fs::write(part, &zip[..3]).unwrap();
                Err(DOWNLOAD_FAILED)
            }), Err(DOWNLOAD_FAILED));
        assert!(old.exists() && is_installed(&root));
        install();
        assert_eq!(fs::read(&archive).unwrap(), zip);
        assert!(!old.exists());
        fs::remove_file(&archive).unwrap();
        fs::write(&old, b"stale").unwrap();
        install_packages(&root, &raw, |_| false, |_, _| {}, |_, _| panic!("unneeded download")).unwrap();
        assert!(!old.exists() && !archive.exists());
        assert_eq!(fs::read(dir.join(RECEIPT)).unwrap(), before);
    }

    #[test]
    fn runtime_without_private_receipt_stays_usable_until_publication() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let dir = root.join("package");
        let (first, zip) = runtime_fixture(1);
        install_packages(&root, &first, |_| false, |_, _| {}, |_, part| {
            fs::write(part, &zip).map_err(|_| DISK_FAILED)
        }).unwrap();
        fs::remove_file(dir.join(RECEIPT)).unwrap();
        assert!(ownership::owned(&root) && is_installed(&root));

        let (next, zip) = runtime_fixture(2);
        let failed = install_with(&root, &next, |_| false, |_| {}, |archives, _, _| {
            assert!(!archives.is_empty());
            assert!(!dir.join(PENDING).exists());
            Err(DOWNLOAD_FAILED)
        });
        assert_eq!(failed, Err(DOWNLOAD_FAILED));
        assert!(ownership::owned(&root) && is_installed(&root));
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"1");

        // Once the first replacement lands, interruptions must block launch.
        let busy = |root: &Path| fs::read(root.join("steam.exe")).unwrap() == b"2";
        let interrupted = install_packages(&root, &next, busy, |_, _| {}, |_, part| {
            fs::write(part, &zip).map_err(|_| DISK_FAILED)
        });
        assert_eq!(interrupted, Err(BUSY));
        assert!(dir.join(PENDING).exists());
        assert!(!is_installed(&root));
    }

    #[test]
    fn valve_inventory_is_never_used_for_retiring_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let dir = root.join("package");
        for version in [1, 2] {
            let (raw, zip) = runtime_fixture(version);
            install_packages(&root, &raw, |_| false, |_, _| {}, |_, part| {
                fs::write(part, &zip).map_err(|_| DISK_FAILED)
            }).unwrap();
            if version == 1 {
                fs::write(root.join("my-file"), b"keep").unwrap();
                fs::remove_file(dir.join(RECEIPT)).unwrap();
                let valve = fs::read_to_string(dir.join(INSTALLED)).unwrap();
                fs::write(dir.join(INSTALLED), format!("my-file,4;1;0\r\n{valve}")).unwrap();
                assert!(ownership::owned(&root) && is_installed(&root));
            }
        }
        assert_eq!(fs::read(root.join("my-file")).unwrap(), b"keep");
    }

    #[test]
    fn legacy_runtime_spare_reuses_only_verified_bytes_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let (root, raw, zip) = legacy_copy(temp.path());
        let path = root.join("package").join(&parse_manifest(&raw).unwrap().1[0].file);
        let spare = recovery::select(temp.path(), |_| false);
        assert_ne!(root, spare);
        install_packages(&spare, &raw, |_| false, |_, _| {}, |_, _| panic!("download")).unwrap();
        assert!(ownership::owned(&spare));
        assert_eq!(fs::read(&path).unwrap(), zip);
        assert!(!ownership::owned(&root));
        assert_eq!(recovery::select(temp.path(), |_| true), spare);
    }

    #[test]
    fn managed_runtime_rejects_downgrade_and_bad_late_member_before_publication() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let cache = root.join("package");
        let (old, zip) = runtime_fixture(12);
        install_packages(
            &root,
            &old,
            |_| false,
            |_, _| {},
            |_, path| fs::write(path, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        let receipt = fs::read(cache.join(RECEIPT)).unwrap();
        let (stale, _) = runtime_fixture(9);
        assert!(install_packages(
            &root,
            &stale,
            |_| false,
            |_, _| panic!("stale setup"),
            |_, _| panic!("downgrade download")
        )
        .is_err());
        assert!(newer_version("12", "0009"));
        assert!(!newer_version("0012", "12"));
        let mut bad = build_zip(&[
            ("steam.exe", b"13", 0),
            ("steamclient64.dll", b"late-invalid", 0),
        ]);
        let pos = bad.windows(12).position(|w| w == b"late-invalid").unwrap();
        bad[pos] ^= 1;
        // The archive hash is valid, but the second member's CRC is wrong.
        let next = format!(
            r#""win64" {{ "version" "13" {} }}"#,
            archive_entry("steam_win64", &bad)
        );
        assert_eq!(
            install_packages(
                &root,
                &next,
                |_| false,
                |_, _| {},
                |_, path| { fs::write(path, &bad).map_err(|_| DISK_FAILED) }
            ),
            Err(EXTRACT_FAILED)
        );
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"12");
        assert_eq!(fs::read(root.join("steamclient64.dll")).unwrap(), b"dll");
        assert_eq!(fs::read(cache.join(RECEIPT)).unwrap(), receipt);
        assert_eq!(fs::read(cache.join(MANIFEST)).unwrap(), old.as_bytes());
        assert!(!cache.join(PENDING).exists());
        assert!(is_installed(&root));
    }

    #[test]
    fn managed_runtime_tracks_wire_changes_even_with_an_identical_plain_zip() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (old, zip) = runtime_fixture(1);
        install_packages(
            &root,
            &old,
            |_| false,
            |_, _| {},
            |_, path| fs::write(path, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        let next = old.replace(
            "\"size\"",
            &format!(
                r#""zipvz" "steam.zip.vz.{}_64" "sha2vz" "{}" "size""#,
                "b".repeat(40),
                "c".repeat(64)
            ),
        );
        let result = install_packages(
            &root,
            &next,
            |_| false,
            |_, _| {},
            |pkg, _| {
                assert!(pkg.file.contains(".zip.vz."));
                assert_eq!(pkg.size, 64);
                Err(DOWNLOAD_FAILED)
            },
        );
        assert_eq!(result, Err(DOWNLOAD_FAILED));
        assert_eq!(
            fs::read(root.join("package").join(MANIFEST)).unwrap(),
            old.as_bytes()
        );
        assert!(is_installed(&root));
    }

    #[test]
    fn managed_runtime_reordered_winner_comes_from_one_cached_archive() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let dir = root.join("package");
        let (_, core) = runtime_fixture(1);
        let a = build_zip(&[("shared", b"first", 0)]);
        let b = build_zip(&[("shared", b"second", 0)]);
        let manifest = format!(
            r#""win64" {{ "version" "1" {} {} {} }}"#,
            archive_entry("aa", &a),
            archive_entry("bb", &b),
            archive_entry("steam_win64", &core)
        );
        install_packages(
            &root,
            &manifest,
            |_| false,
            |_, _| {},
            |p, path| {
                let bytes = match p.name.as_str() {
                    "aa" => &a,
                    "bb" => &b,
                    _ => &core,
                };
                fs::write(path, bytes).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        assert_eq!(fs::read(root.join("shared")).unwrap(), b"second");
        let (old, entries) = complete_install(&root).unwrap();
        // The VDF parser currently sorts its keys. Exercise the ordered plan
        // directly so the regression does not rely on a parser's map type.
        let mut next = old.clone();
        next.swap(0, 1);
        let mut plan = wire::Plan::new(
            &dir,
            Some(&manifest),
            &old,
            entries,
            &Default::default(),
            &next,
            &next,
        );
        let needed: Vec<_> = next.iter().filter(|p| plan.needed(p)).collect();
        assert_eq!(needed, [&old[0]]);
        let winner = needed[0];
        let file = packages::cached(&dir.join(&winner.file), winner)
            .unwrap()
            .unwrap();
        let stage = tempfile::tempdir_in(&dir).unwrap();
        plan.record(winner, extract_zip_file(file, stage.path()).unwrap());
        let prepared = plan.finish(&manifest, &next).unwrap();
        assert_eq!(prepared.writes, [(PathBuf::from("shared"), false)]);
        assert_eq!(fs::read(stage.path().join("shared")).unwrap(), b"first");
        assert!(prepared
            .receipt
            .contains(&format!(";{}\r\n", crc32(b"first"))));
    }

    #[test]
    fn managed_runtime_incomplete_index_cannot_publish_over_a_missing_winner() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let dir = root.join("package");
        let (_, core) = runtime_fixture(1);
        let a = build_zip(&[("shared", b"first", 0)]);
        let changed = build_zip(&[("shared", b"changed", 0)]);
        let b = build_zip(&[("shared", b"second", 0)]);
        let manifest = |n: u32, first: &[u8]| {
            format!(
                r#""win64" {{ "version" "{n}" {} {} {} }}"#,
                archive_entry("aa", first),
                archive_entry("bb", &b),
                archive_entry("steam_win64", &core)
            )
        };
        let old = manifest(1, &a);
        install_packages(
            &root,
            &old,
            |_| false,
            |_, _| {},
            |p, path| {
                let bytes = match p.name.as_str() {
                    "aa" => &a,
                    "bb" => &b,
                    _ => &core,
                };
                fs::write(path, bytes).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        let next = manifest(2, &changed);
        let (_, packages) = wire::packages(&next).unwrap();
        let path = |name| dir.join(&packages.iter().find(|p| p.name == name).unwrap().file);
        fs::write(path("aa"), &changed).unwrap();
        fs::remove_file(path("bb")).unwrap();
        let index = dir.join(INDEX);
        let mut partial: serde_json::Value =
            serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
        partial["files"].as_object_mut().unwrap().remove("bb");
        fs::write(&index, serde_json::to_vec(&partial).unwrap()).unwrap();
        let result = install_packages(
            &root,
            &next,
            |_| false,
            |_, _| {},
            |p, _| {
                assert_eq!(p.name, "bb");
                Err(DOWNLOAD_FAILED)
            },
        );
        assert_eq!(result, Err(DOWNLOAD_FAILED));
        assert_eq!(fs::read(root.join("shared")).unwrap(), b"second");
        assert_eq!(fs::read(dir.join(MANIFEST)).unwrap(), old.as_bytes());
        assert!(is_installed(&root));
        let mut fetched = Vec::new();
        install_packages(
            &root,
            &next,
            |_| false,
            |_, _| {},
            |p, path| {
                fetched.push(p.name.clone());
                fs::write(path, &b).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        assert_eq!(fetched, ["bb"]);
        assert_eq!(fs::read(root.join("shared")).unwrap(), b"second");
    }

    #[test]
    fn managed_runtime_delta_preserves_the_winning_package_and_repairs_from_cache() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (_, core) = runtime_fixture(1);
        let lower = build_zip(&[("bin/shared", b"lower", 0)]);
        let changed = build_zip(&[("bin/shared", b"changed", 0), ("bin/new", b"new", 8)]);
        let upper = build_zip(&[("bin/shared", b"upper", 8)]);
        let manifest = |n: u32, first: &[u8], override_file: bool| {
            format!(
                r#""win64" {{ "version" "{n}" {} {} {} }}"#,
                archive_entry("aa", first),
                if override_file {
                    archive_entry("bb", &upper)
                } else {
                    String::new()
                },
                archive_entry("steam_win64", &core)
            )
        };
        install_packages(
            &root,
            &manifest(1, &lower, true),
            |_| false,
            |_, _| {},
            |pkg, path| {
                let bytes = match pkg.name.as_str() {
                    "aa" => &lower,
                    "bb" => &upper,
                    _ => &core,
                };
                fs::write(path, bytes).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        fs::write(root.join("bin/user"), b"mine").unwrap();
        let mut requests = Vec::new();
        install_packages(
            &root,
            &manifest(2, &changed, true),
            |_| false,
            |_, _| {},
            |pkg, path| {
                requests.push(pkg.name.clone());
                fs::write(path, &changed).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        assert_eq!(requests, ["aa"]);
        assert_eq!(fs::read(root.join("bin/shared")).unwrap(), b"upper");
        assert_eq!(fs::read(root.join("bin/new")).unwrap(), b"new");
        let latest = manifest(3, &changed, false);
        let repeat = || {
            install_packages(
                &root,
                &latest,
                |_| false,
                |_, _| {},
                |_, _| panic!("unexpected download"),
            )
            .unwrap()
        };
        repeat();
        assert_eq!(fs::read(root.join("bin/shared")).unwrap(), b"changed");
        fs::write(root.join("bin/shared"), b"broken!").unwrap();
        File::options()
            .write(true)
            .open(root.join("bin/shared"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        repeat();
        assert_eq!(fs::read(root.join("bin/shared")).unwrap(), b"changed");
        fs::remove_file(root.join("bin/new")).unwrap();
        fs::write(root.join("steam.exe"), b"x").unwrap();
        repeat();
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"1");
        assert_eq!(fs::read(root.join("bin/new")).unwrap(), b"new");
        assert_eq!(fs::read(root.join("bin/user")).unwrap(), b"mine");
    }

    #[test]
    fn managed_runtime_repairs_only_the_damaged_core_package() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let cache = root.join("package");
        let (_, core) = runtime_fixture(1);
        let assets = build_zip(&[("bin/asset", b"intact", 0)]);
        let raw = format!(
            r#""win64" {{ "version" "1" {} {} }}"#,
            archive_entry("assets", &assets),
            archive_entry("steam_win64", &core)
        );
        install_packages(
            &root,
            &raw,
            |_| false,
            |_, _| {},
            |pkg, path| {
                let data = if pkg.name == "assets" { &assets } else { &core };
                fs::write(path, data).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        let (_, packages) = wire::packages(&raw).unwrap();
        let archive = |name| cache.join(&packages.iter().find(|p| p.name == name).unwrap().file);
        fs::remove_file(archive("assets")).unwrap();
        let exe = root.join("steam.exe");
        let dll = root.join("steamclient64.dll");
        let repair = |expected_downloads| {
            let reports = std::cell::RefCell::new(Vec::new());
            let mut downloads = 0;
            install_packages(
                &root,
                &raw,
                |_| false,
                |n, total| reports.borrow_mut().push((n, total)),
                |pkg, path| {
                    assert_eq!(pkg.name, "steam_win64");
                    downloads += 1;
                    fs::write(path, &core).map_err(|_| DISK_FAILED)
                },
            )
            .unwrap();
            assert_eq!(downloads, expected_downloads);
            assert_eq!(*reports.borrow(), [(0, 1), (1, 1)]);
            assert_eq!(fs::read(&exe).unwrap(), b"1");
            assert_eq!(fs::read(&dll).unwrap(), b"dll");
            assert_eq!(fs::read(root.join("bin/asset")).unwrap(), b"intact");
            assert!(!archive("assets").exists());
            assert!(is_installed(&root));
        };

        fs::remove_file(&exe).unwrap();
        assert!(!is_installed(&root));
        repair(0);

        fs::remove_file(archive("steam_win64")).unwrap();
        fs::write(&dll, b"d").unwrap();
        assert!(!is_installed(&root));
        repair(1);

        // Even a same-length change with the original timestamp needs repair.
        let modified = fs::metadata(&dll).unwrap().modified().unwrap();
        fs::write(&dll, b"bad").unwrap();
        File::options()
            .write(true)
            .open(&dll)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        repair(0);
    }

    #[test]
    fn valve_multi_root_manifest_keeps_the_original_bytes_and_rejects_ambiguous_platforms() {
        let (win64, zip) = runtime_fixture(11);
        let suffix = r#"
"kvsign2" { "win64" "aabbcc" }
"kvsignatures" { "win64" "001122" }
"#;
        let document = format!("{win64}{suffix}");
        assert!(keyvalues_parser::parse(&document).is_err());
        assert_eq!(parse_manifest(&win64), parse_manifest(&document));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        install_packages(
            &root,
            &document,
            |_| false,
            |_, _| {},
            |_, part| fs::write(part, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        assert_eq!(
            fs::read(root.join("package").join(MANIFEST)).unwrap(),
            document.as_bytes()
        );
        assert!(is_installed(&root));
        for other in [
            &win64[..],
            r#""WIN64" {}"#,
            r#""untrusted" {}"#,
            r#""kvsign2" {}"#,
            r#""kvsign2" "value""#,
            r#""kvsignatures" {"#,
        ] {
            assert_eq!(
                parse_manifest(&format!("{document}\n{other}")),
                Err(MANIFEST_FAILED)
            );
        }
        assert!(parse_manifest(&document.replace("\"size\"", "\"SIZE\" \"4\" \"size\"")).is_err());
        assert_eq!(
            parse_manifest(&document.replace("\"sha2\"", "\"other\"")),
            Err(MANIFEST_FAILED)
        );
    }

    #[test]
    fn corrupt_entry_preserves_previous_runtime_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("steam.exe");
        fs::write(&target, b"previous").unwrap();
        let mut data = build_zip(&[("steam.exe", b"new", 0)]);
        data[30 + "steam.exe".len()] ^= 1;
        let path = dir.path().join("payload.zip");
        fs::write(&path, data).unwrap();
        assert_eq!(extract_zip_safe(&path, dir.path()), Err(EXTRACT_FAILED));
        assert_eq!(fs::read(target).unwrap(), b"previous");
    }

    #[test]
    #[ignore = "downloads the official Windows Steam runtime into a temporary directory, never starts it"]
    fn live_steam_runtime_clean_install() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(std::time::Duration::from_secs(300))
            .build()
            .unwrap();
        let manifest = rt.block_on(download_manifest(&client)).unwrap();
        let (version, packages) = parse_manifest(&manifest).unwrap();
        let (_, wire) = wire::packages(&manifest).unwrap();
        eprintln!(
            "Valve {version} packages={} bytes={} legacy_single_root={}",
            packages.len(),
            wire.iter().map(|p| p.size).sum::<u64>(),
            keyvalues_parser::parse(&manifest).is_ok()
        );
        let downloaded = std::cell::Cell::new(0u64);
        let report = |event| {
            if let SetupProgress::Bytes(position, _) = event {
                downloaded.set(position);
            }
        };
        install_with(
            &root,
            &manifest,
            |_| false,
            report,
            |archives, idle, pkg_progress| {
                rt.block_on(packages::fetch(&client, archives, idle, pkg_progress, &report))
            },
        )
        .unwrap();
        assert_eq!(
            downloaded.get(),
            wire.iter().map(|pkg| pkg.size).sum::<u64>()
        );
        assert!(root.join("package").join(INSTALLED).is_file());
        for pkg in wire {
            assert!(cached_package(&root.join("package").join(&pkg.file), &pkg).unwrap());
        }
        let (installed, entries) = complete_install(&root).expect("complete runtime");
        assert_eq!(installed, packages);
        assert!(is_installed(&root));
        assert_eq!(
            local_manifest_version(&root).as_deref(),
            Some(version.as_str())
        );
        assert_eq!(
            fs::read(root.join("package").join(MANIFEST)).unwrap(),
            manifest.as_bytes()
        );
        install_packages(
            &root,
            &manifest,
            |_| false,
            |_, _| panic!("unexpected progress"),
            |_, _| panic!("duplicate download"),
        )
        .unwrap();
        eprintln!("Complete {} entries, verified warm start", entries.len());
    }

    #[test]
    #[ignore = "DASH_RUNTIME_FIXTURE is a Valve package directory, read-only"]
    fn valve_cache_roundtrip_matches_native_files() {
        let fixture = PathBuf::from(std::env::var_os("DASH_RUNTIME_FIXTURE").unwrap());
        let manifest = fs::read_to_string(fixture.join(MANIFEST)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        let target = root.join("package");
        fs::create_dir_all(&target).unwrap();
        let (_, wire) = wire::packages(&manifest).unwrap();
        for p in &wire {
            fs::copy(fixture.join(&p.file), target.join(&p.file)).unwrap();
        }
        // Exercise the real asynchronous verifier and progress channel from
        // a copy of the user's cache. The test must never access the CDN.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
            .build()
            .unwrap();
        let run = || {
            let history = std::cell::RefCell::new(Vec::new());
            let record = |event| history.borrow_mut().push(event);
            install_with(
                &root,
                &manifest,
                |_| false,
                record,
                |archives, idle, pkg_progress| {
                    rt.block_on(packages::fetch(&client, archives, idle, pkg_progress, &record))
                },
            )
            .unwrap();
            history.into_inner()
        };
        let history = run();
        assert!(!history.iter().any(|e| matches!(e, SetupProgress::Bytes(..))),
            "a fully cached install must not report network traffic");
        assert!(history.contains(&SetupProgress::Packages(wire.len(), wire.len())));
        assert!(history.contains(&SetupProgress::Unpack(0, wire.len())));
        assert_eq!(history.last(), Some(&SetupProgress::Applying));
        assert!(run().is_empty(), "intact module requested work");
        fs::remove_file(root.join("steam.exe")).unwrap();
        let repair = run();
        assert!(repair.contains(&SetupProgress::Packages(0, 1)));
        assert!(!repair.iter().any(|e| matches!(e, SetupProgress::Bytes(..))));
        assert!(repair.contains(&SetupProgress::Unpack(0, 1)));
        assert!(run().is_empty(), "repair did not restore the warm path");
        eprintln!("Verified cold cache, one-package repair and both warm checks offline");
        assert!(target.join(INSTALLED).is_file());
        let (_, entries) = complete_install(&root).expect("complete");
        let official = parse_existing_installed(&fixture.join(INSTALLED), None);
        assert!(official.len() > 100);
        let ours: std::collections::BTreeMap<_, _> = entries
            .iter()
            .map(|e| (e.rel_path.to_ascii_lowercase(), (e.size, e.crc32)))
            .collect();
        let files = official.iter().filter(|e| e.size > 0).collect::<Vec<_>>();
        let mut matched = 0;
        for entry in &files {
            if ours.get(&entry.rel_path.to_ascii_lowercase()) == Some(&(entry.size, entry.crc32)) {
                matched += 1;
            }
        }
        eprintln!("Verified {} official archives ({} B). Same size + CRC: {matched}/{} Valve files. DASH receipt {} entries.",wire.len(),wire.iter().map(|p|p.size).sum::<u64>(),files.len(),ours.len());
        for name in ["steam.exe", "steamclient64.dll"] {
            let item = official
                .iter()
                .find(|e| e.rel_path.eq_ignore_ascii_case(name))
                .unwrap();
            assert_eq!(ours.get(name), Some(&(item.size, item.crc32)));
        }
        assert_eq!(matched, files.len());
        install_packages(
            &root,
            &manifest,
            |_| false,
            |_, _| panic!("unexpected progress"),
            |_, _| panic!("duplicate download"),
        )
        .unwrap();
        // Valve owns its receipt. DASH must also recognize a completed Valve
        // install when its own cache no longer exists.
        fs::copy(fixture.join(INSTALLED), target.join(INSTALLED)).unwrap();
        fs::remove_file(target.join(RECEIPT)).unwrap();
        assert!(is_installed(&root));
        // Recreate the private receipt from verified bytes, never by
        // adopting file paths from Valve as a DASH deletion inventory.
        install_packages(
            &root,
            &manifest,
            |_| false,
            |_, _| {},
            |_, _| panic!("duplicate download"),
        )
        .unwrap();
    }

    #[test]
    fn update_cache_is_bound_to_the_installed_version() {
        let now = Instant::now();
        let mut check = UpdateCheck {
            at: now,
            local: "9".into(),
            target: "10".into(),
        };
        assert!(check.fresh_for("9", now));
        assert_eq!(check.available().as_deref(), Some("10"));
        assert!(!check.fresh_for("10", now));
        assert!(!check.fresh_for("9", now + Duration::from_secs(1800)));
        check.local = "10".into();
        assert!(check.available().is_none());
        assert!(!check.fresh_for("9", now));
    }

    fn sample_record(root: &Path) -> (PathBuf, String) {
        let dir = root.join("package");
        fs::create_dir(&dir).unwrap();
        let (raw, _) = runtime_fixture(1);
        fs::write(dir.join(MANIFEST), &raw).unwrap();
        fs::write(root.join("steam.exe"), b"1").unwrap();
        fs::write(root.join("steamclient64.dll"), b"dll").unwrap();
        let rows = "Steam.EXE,1;1;0\r\nsteamclient64.dll,3;1;0\r\n";
        fs::write(
            dir.join(RECEIPT),
            format!("{rows}{}", format_receipt(&raw, &[])),
        )
        .unwrap();
        (dir, raw)
    }

    #[test]
    fn runtime_ownership_rejects_foreign_steam_even_if_its_inventory_is_complete() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (dir, manifest) = sample_record(root);
        fs::remove_file(dir.join(RECEIPT)).unwrap();
        let native = b"steam.exe,1;1;0\nsteamclient64.dll,3;1;0\nVERSION=3\n";
        fs::write(dir.join(INSTALLED), native).unwrap();
        assert!(is_installed(root));
        let (next, _) = runtime_fixture(2);
        for extra in [None, Some((PENDING, "1")), Some((RECEIPT, "DASH1=invalid"))] {
            if let Some((name, content)) = extra {
                fs::write(dir.join(name), content).unwrap();
            }
            assert!(!ownership::owned(root));
            assert!(install_packages(
                root, &next, |_| false, |_, _| panic!("started setup"),
                |_, _| panic!("modified cache"),
            ).is_err());
            assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"1");
            assert_eq!(fs::read(dir.join(INSTALLED)).unwrap(), native);
            assert_eq!(fs::read(dir.join(MANIFEST)).unwrap(), manifest.as_bytes());
            assert!(!dir.join(INDEX).exists());
        }
    }

    #[test]
    fn runtime_ownership_checks_ancestors_and_foreign_files_before_creating_a_cache() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("real");
        let root = parent.join("steam-runtime");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("keep"), b"mine").unwrap();
        let (raw, _) = runtime_fixture(1);
        let reject = |path: &Path| {
            assert!(install_packages(
                path, &raw, |_| false, |_, _| panic!("started setup"),
                |_, _| panic!("modified cache"),
            ).is_err());
        };
        reject(&root);
        assert_eq!(fs::read(root.join("keep")).unwrap(), b"mine");
        assert!(!root.join("package").exists());
        let link = temp.path().join("alias");
        if std::os::windows::fs::symlink_dir(&parent, &link).is_ok() {
            reject(&link.join("missing"));
            assert!(!parent.join("missing").exists());
            let (dir, _) = sample_record(&root);
            assert!(ownership::owned(&root));
            assert!(!ownership::owned(&link.join("steam-runtime")));
            reject(&link.join("steam-runtime"));
            assert!(!dir.join(PENDING).exists());
        }
    }

    #[test]
    fn runtime_ownership_rechecks_a_new_destination_after_acquisition() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (raw, zip) = runtime_fixture(1);
        let result = install_packages(
            &root, &raw, |_| false, |_, _| {},
            |_, part| {
                fs::write(root.join("steam.exe"), b"other").unwrap();
                fs::write(part, &zip).map_err(|_| DISK_FAILED)
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"other");
        assert!(!root.join("steamclient64.dll").exists());
        assert!(!ownership::owned(&root));
    }

    #[test]
    fn runtime_ownership_rechecks_foreign_package_metadata_after_acquisition() {
        let (raw, zip) = runtime_fixture(1);
        for name in [ownership::OWNER, INDEX] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("steam-runtime");
            let path = root.join("package").join(name);
            let result = install_packages(
                &root,
                &raw,
                |_| false,
                |_, _| {},
                |_, part| {
                    fs::write(&path, b"other").unwrap();
                    fs::write(part, &zip).map_err(|_| DISK_FAILED)
                },
            );
            assert!(result.is_err(), "{name}");
            assert_eq!(fs::read(path).unwrap(), b"other");
            assert!(!root.join("steam.exe").exists());
            assert!(!root.join("steamclient64.dll").exists());
            assert!(!ownership::owned(&root));
        }
    }

    #[test]
    fn runtime_ownership_fresh_publication_never_replaces_a_late_destination() {
        for metadata in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("steam-runtime");
            let mut setup = ownership::Setup::begin(&root).unwrap();
            let dir = root.join("package");
            ownership::mark_pending(&dir.join(PENDING)).unwrap();
            setup.before_publication().unwrap();
            let dest = if metadata { dir.join(INDEX) } else { root.join("steam.exe") };
            fs::write(&dest, b"other").unwrap();
            if metadata {
                assert!(setup.publish_metadata(&dest, b"new").is_err());
            } else {
                let staged = temp.path().join("source");
                fs::write(&staged, b"new").unwrap();
                assert!(setup.publish_file(&staged, &dest).is_err());
            }
            drop(setup);
            assert!(!ownership::owned(&root));
            assert!(ownership::Setup::begin(&root).is_err());
            assert_eq!(fs::read(dest).unwrap(), b"other");
        }
    }

    #[test]
    fn runtime_ownership_resumes_an_interrupted_first_publication_without_conflicts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let mut setup = ownership::Setup::begin(&root).unwrap();
        ownership::mark_pending(&root.join("package").join(PENDING)).unwrap();
        setup.before_publication().unwrap();
        let image = root.join("steam.exe");
        let staged = temp.path().join("source");
        fs::write(&staged, b"partial").unwrap();
        setup.publish_file(&staged, &image).unwrap();
        drop(setup);
        assert!(ownership::owned(&root));
        assert!(!is_installed(&root));
        let (raw, zip) = runtime_fixture(1);
        install_packages(
            &root,
            &raw,
            |_| false,
            |_, _| {},
            |_, part| fs::write(part, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        assert!(is_installed(&root));
        assert_eq!(fs::read(image).unwrap(), b"1");
    }

    #[test]
    fn runtime_ownership_resumes_one_interrupted_pending_write_without_rewriting() {
        let (raw, zip) = runtime_fixture(1);
        let (_, packages) = wire::packages(&raw).unwrap();
        for (marked, bytes) in [(false, ""), (true, "1")] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("steam-runtime");
            let dir = root.join("package");
            fs::create_dir_all(&dir).unwrap();
            let writing = dir.join("ab4-191aeba05a030bcd.writing");
            fs::write(&writing, bytes).unwrap();
            let pending = dir.join(PENDING);
            // Deny replacement until the acquisition callback. A correct
            // marker must survive a retry without even changing its file ID.
            let guard = marked.then(|| {
                fs::write(&pending, b"1").unwrap();
                File::options().read(true).share_mode(FILE_SHARE_READ).open(&pending).unwrap()
            });
            let part = dir.join(&packages[0].file);
            fs::write(&part, &zip[..3]).unwrap();
            install_with(
                &root,
                &raw,
                |_| false,
                |_| {},
                |archive, _, _| {
                    assert_eq!(&archive[0].1, &part);
                    assert_eq!(fs::read(&part).unwrap(), &zip[..3]);
                    assert_eq!(fs::read(&pending).unwrap(), b"1");
                    drop(guard);
                    File::options().append(true).open(&part).unwrap().write_all(&zip[3..]).unwrap();
                    Ok(vec![File::open(&part).unwrap()])
                },
            )
            .unwrap();
            assert_eq!(fs::read(writing).unwrap(), bytes.as_bytes());
            assert!(ownership::owned(&root));
            assert!(is_installed(&root));
        }
    }

    #[test]
    fn runtime_ownership_rejects_ambiguous_writing_files() {
        for (name, bytes) in [
            ("other.writing", ""),
            ("1-2-3.writing", "1"),
            ("01-2.writing", "1"),
            ("1-02.writing", "1"),
            ("1-A.writing", ""),
            ("0-1.writing", ""),
            ("100000000-1.writing", ""),
            ("1-2.writing", "0"),
            ("1-2.writing", "11"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("package");
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(name), bytes).unwrap();
            assert!(ownership::check_destination(temp.path()).is_err(), "{name}");
        }
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("package");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("1-a.writing"), b"").unwrap();
        fs::write(dir.join("2-b.writing"), b"1").unwrap();
        assert!(ownership::check_destination(temp.path()).is_err());
    }

    #[test]
    fn runtime_ownership_never_trusts_a_stale_directory_binding_alone() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (raw, zip) = runtime_fixture(1);
        install_packages(
            &root,
            &raw,
            |_| false,
            |_, _| {},
            |_, part| fs::write(part, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        let dir = root.join("package");
        fs::remove_file(dir.join(RECEIPT)).unwrap();
        fs::write(
            dir.join(INSTALLED),
            b"steam.exe,1;1;0\nsteamclient64.dll,3;1;0\nVERSION=3\n",
        )
        .unwrap();
        assert!(ownership::owned(&root)); // The original DASH index still exists.
        fs::remove_file(dir.join(INDEX)).unwrap();
        assert!(is_installed(&root));
        assert!(!ownership::owned(&root));
        let (new, _) = runtime_fixture(2);
        assert!(install_packages(
            &root,
            &new,
            |_| false,
            |_, _| panic!("started setup"),
            |_, _| panic!("modified cache"),
        )
        .is_err());
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"1");
        assert_eq!(fs::read(dir.join(MANIFEST)).unwrap(), raw.as_bytes());
    }

    #[test]
    fn runtime_ownership_resumes_archives_without_claiming_abandoned_staging() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let dir = root.join("package");
        let staging = dir.join(".tmpAb123C");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("keep"), b"old").unwrap();
        let (raw, zip) = runtime_fixture(1);
        let (_, packages) = wire::packages(&raw).unwrap();
        fs::write(dir.join(&packages[0].file), zip).unwrap();
        assert!(ownership::check_destination(&root).is_err());
        fs::write(dir.join(PENDING), b"1").unwrap();
        assert!(!ownership::owned(&root));
        install_packages(
            &root,
            &raw,
            |_| false,
            |_, _| {},
            |_, _| panic!("the full archive is already cached"),
        )
        .unwrap();
        assert!(ownership::owned(&root));
        assert_eq!(fs::read(staging.join("keep")).unwrap(), b"old");
    }

    #[test]
    fn runtime_ownership_follows_a_self_update_but_not_a_copied_binding() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let other = temp.path().join("second");
        let (raw, zip) = runtime_fixture(1);
        install_packages(
            &first, &raw, |_| false, |_, _| {},
            |_, part| fs::write(part, &zip).map_err(|_| DISK_FAILED),
        ).unwrap();
        let dir = first.join("package");
        assert!(ownership::owned(&first));
        fs::create_dir(&other).unwrap();
        let (copied, _) = sample_record(&other);
        assert!(ownership::owned(&other)); // Original DASH receipt, before directory bindings.
        fs::copy(dir.join(ownership::OWNER), copied.join(ownership::OWNER)).unwrap();
        assert!(!ownership::owned(&other));
        let (new, _) = runtime_fixture(2);
        fs::write(dir.join(MANIFEST), new).unwrap();
        assert!(ownership::owned(&first));
        fs::remove_file(dir.join(ownership::OWNER)).unwrap();
        assert!(ownership::owned(&first)); // Legacy DASH index and private receipt agree.
        fs::write(dir.join(INDEX), b"{}").unwrap();
        assert!(!ownership::owned(&first));
    }

    #[test]
    fn buffered_readiness_checks_the_tail_and_respects_receipt_precedence() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (dir, raw) = sample_record(root);
        let receipt = dir.join(RECEIPT);
        let original = fs::read_to_string(&receipt).unwrap();
        let extra = "bin/other,1;1;0\r\n".repeat(8192);
        fs::write(&receipt, format!("{extra}{original}")).unwrap();
        assert_eq!(installed_version(root).as_deref(), Some("1"));
        assert_eq!(read_record(root, Inventory::Core).unwrap().entries.len(), 2);
        assert_eq!(complete_install(root).unwrap().1.len(), 8194);

        for bad in [
            format!("{original}{extra}").into_bytes(),
            original.replace("DASH1=", "DASH1=x").into_bytes(),
            [original.as_bytes(), &[0xff]].concat(),
        ] {
            fs::write(&receipt, bad).unwrap();
            assert!(!is_installed(root));
            assert!(complete_install(root).is_none());
        }
        fs::write(
            dir.join(INSTALLED),
            "steam.exe,1;1;0\nsteamclient64.dll,3;1;0\nVERSION=3\n",
        )
        .unwrap();
        assert!(is_installed(root));
        // A valid but incomplete DASH inventory must not defer to a stale
        // Valve list just because none of its rows is a core image.
        fs::write(&receipt, format!("{extra}{}", format_receipt(&raw, &[]))).unwrap();
        assert!(!is_installed(root));
        assert!(complete_install(root).is_none());
    }

    #[test]
    fn live_self_update_never_relaxes_cold_launch_or_link_checks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (dir, _) = sample_record(root);
        let exe = root.join("steam.exe");
        assert!(is_installed(root));
        assert!(!published_for_live_client(root));
        fs::write(&exe, b"updated").unwrap();
        assert!(!is_installed(root));
        assert!(live_files_present(root));
        fs::write(dir.join(PENDING), b"1").unwrap();
        assert!(!live_files_present(root));
        fs::remove_file(dir.join(PENDING)).unwrap();
        let alias = root.join("alias");
        fs::hard_link(&exe, &alias).unwrap();
        assert!(!live_files_present(root));
        fs::remove_file(alias).unwrap();
        fs::write(&exe, b"").unwrap();
        assert!(!live_files_present(root));
        fs::write(&exe, b"updated").unwrap();
        fs::remove_file(dir.join(RECEIPT)).unwrap();
        assert!(!live_files_present(root));
    }

    #[test]
    fn managed_runtime_requires_complete_metadata_and_matching_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("package");
        fs::create_dir(&dir).unwrap();
        let (manifest, zip) = runtime_fixture(1);
        let archive = dir.join("old.zip");
        fs::write(&archive, zip).unwrap();
        let entries = extract_zip_safe(&archive, root).unwrap();
        assert!(!is_installed(root));
        fs::write(dir.join(MANIFEST), manifest).unwrap();
        fs::write(dir.join(INSTALLED), "steam.exe,1;1;0\r\n").unwrap();
        assert!(!is_installed(root));
        let mut legacy = format_receipt("", &entries);
        legacy.truncate(legacy.rfind("DASH1=").unwrap());
        legacy.push_str("OSVER=20\r\nVERSION=3\r\n");
        fs::write(dir.join(INSTALLED), legacy).unwrap();
        assert!(is_installed(root)); // Existing installs have no DASH-specific success marker.
        fs::write(root.join("steamclient64.dll"), b"d").unwrap();
        assert!(!is_installed(root));
        fs::write(root.join("steamclient64.dll"), b"dll").unwrap();
        File::options()
            .write(true)
            .open(dir.join(INSTALLED))
            .unwrap()
            .set_len(MAX_INSTALLED_BYTES + 1)
            .unwrap();
        assert!(!is_installed(root));
    }

    #[test]
    fn managed_update_blocks_writers_and_recovers_after_interrupted_publication() {
        use std::cell::Cell;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let (first, zip) = runtime_fixture(1);
        let ignore = |_, _| {};
        let never =
            |_: &Package, _: &Path| -> Result<(), &'static str> { panic!("unexpected download") };
        assert_eq!(
            install_packages(&root, &first, |_| true, ignore, never),
            Err(BUSY)
        );
        assert!(!root.exists());
        install_packages(
            &root,
            &first,
            |_| false,
            ignore,
            |_, part| fs::write(part, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        assert!(is_installed(&root));

        let (next, zip) = runtime_fixture(2);
        let writer = Cell::new(false);
        let result = install_packages(
            &root,
            &next,
            |_| writer.get(),
            ignore,
            |_, part| {
                fs::write(part, &zip).unwrap();
                writer.set(true);
                Ok(())
            },
        );
        assert_eq!(result, Err(BUSY));
        assert!(is_installed(&root));
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), b"1");

        // A writer appears after extraction, before publishing the metadata.
        let busy = |root: &Path| fs::read(root.join("steam.exe")).unwrap() == b"2";
        assert_eq!(
            install_packages(&root, &next, busy, ignore, never),
            Err(BUSY)
        );
        assert!(!is_installed(&root));
        assert_eq!(local_manifest_version(&root).as_deref(), Some("1"));
        install_packages(&root, &next, |_| false, ignore, never).unwrap();
        assert!(is_installed(&root));
        assert_eq!(local_manifest_version(&root).as_deref(), Some("2"));
    }

    #[test]
    fn managed_runtime_reuses_preloaded_packages_and_publishes_in_manifest_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        let (_, first) = runtime_fixture(1);
        let (_, second) = runtime_fixture(2);
        let entry = |name: &str, data: &[u8]| {
            format!(
                r#""{name}" {{ "file" "{name}.zip.1234567890123456789012345678901234567890" "size" "{}" "sha2" "{}" }}"#,
                data.len(),
                hex_lower(&Sha256::digest(data))
            )
        };
        let raw = format!(
            r#""win64" {{ "version" "7" {} {} {} }}"#,
            entry("aa", &first),
            entry("bb", &second),
            entry("steam_win64", &first)
        );
        let (_, packages) = parse_manifest(&raw).unwrap();
        let last = &packages.last().unwrap().sha256;
        let expected = if last == &hex_lower(&Sha256::digest(&first)) {
            b"1"
        } else {
            b"2"
        };
        let cache = root.join("package");
        fs::create_dir_all(&cache).unwrap();
        let path = cache.join(&packages.iter().find(|p| p.name == "aa").unwrap().file);
        fs::write(&path, first).unwrap();
        let reports = std::cell::RefCell::new(Vec::new());
        let mut calls = 0;
        install_packages(
            &root,
            &raw,
            |_| false,
            |n, total| reports.borrow_mut().push((n, total)),
            |pkg, file| {
                calls += 1;
                assert_eq!(pkg.name, "bb");
                fs::write(file, &second).map_err(|_| DISK_FAILED)
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(*reports.borrow(), [(0, 2), (1, 2), (2, 2)]);
        assert_eq!(fs::read(root.join("steam.exe")).unwrap(), expected);
        assert!(path.exists());
        assert!(cache.join(INSTALLED).is_file());
        assert!(cache.join(RECEIPT).is_file());
        assert!(packages.iter().all(|pkg| cache.join(&pkg.file).is_file()));
        assert_eq!(local_manifest_version(&root).as_deref(), Some("7"));
    }

    #[test]
    fn valve_installed_format_matches_lf_sha1_and_crlf_output() {
        use sha1::{Digest as _, Sha1};
        let entries = vec![
            ExtractedEntry {
                rel_path: r"bin\".into(),
                size: -1,
                mtime: 100,
                crc32: 0,
            },
            ExtractedEntry {
                rel_path: "steam.exe".into(),
                size: 1234,
                mtime: 200,
                crc32: 5678,
            },
        ];
        let out = format_valve_installed(&entries);
        assert!(out.contains("\r\n"));
        let idx = out.rfind("SHA1=").unwrap();
        let expected_lf = "bin\\,-1;100;0\nsteam.exe,1234;200;5678\nOSVER=20\nVERSION=3\n";
        let expected_sha1 = Sha1::digest(expected_lf.as_bytes())
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<String>();
        assert_eq!(out[idx + 5..].trim(), expected_sha1);
    }

    #[test]
    fn runtime_crc32_is_incremental_for_stored_and_deflated_packages() {
        let bytes = (0..100_001).map(|i| (i * 43) as u8).collect::<Vec<_>>();
        assert_eq!(
            !bytes.chunks(257).fold(u32::MAX, crc32_update),
            crc32(&bytes)
        );
        assert_eq!(!crc32_update(u32::MAX, b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn managed_runtime_recovers_a_later_archive_name_after_interruption() {
        let (_, zip) = runtime_fixture(1);
        let raw = format!(
            r#""win64" {{ "version" "7" {} {} }}"#,
            archive_entry("aa", &zip),
            archive_entry("steam_win64", &zip)
        );
        let (_, packages) = wire::packages(&raw).unwrap();
        let corrupt = vec![0; zip.len()];
        for first in [None, Some(&zip[..3]), Some(corrupt.as_slice())] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("steam-runtime");
            let cache = root.join("package");
            fs::create_dir_all(&cache).unwrap();
            fs::write(cache.join(PENDING), b"1").unwrap();
            if let Some(first) = first {
                fs::write(cache.join(&packages[0].file), first).unwrap();
            }
            fs::write(cache.join(&packages[1].file), &zip).unwrap();
            let reports = std::cell::RefCell::new(Vec::new());
            install_packages(
                &root,
                &raw,
                |_| false,
                |n, total| reports.borrow_mut().push((n, total)),
                |_, _| panic!("the other name already has the complete archive"),
            )
            .unwrap();
            assert_eq!(*reports.borrow(), [(0, 1), (1, 1)]);
            assert!(is_installed(&root));
            for pkg in &packages {
                assert_eq!(fs::read(cache.join(&pkg.file)).unwrap(), zip);
            }
        }
    }

    #[test]
    fn managed_runtime_reuses_an_unchanged_archive_for_a_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        let (_, zip) = runtime_fixture(1);
        let original = archive_entry("steam_win64", &zip);
        let first = format!(r#""win64" {{ "version" "1" {original} }}"#);
        install_packages(
            &root,
            &first,
            |_| false,
            |_, _| {},
            |_, path| fs::write(path, &zip).map_err(|_| DISK_FAILED),
        )
        .unwrap();
        let next = format!(
            r#""win64" {{ "version" "2" {} {original} }}"#,
            archive_entry("aa", &zip)
        );
        install_packages(
            &root,
            &next,
            |_| false,
            |_, _| {},
            |_, _| panic!("the unchanged package is still cached"),
        )
        .unwrap();
        assert_eq!(local_manifest_version(&root).as_deref(), Some("2"));
        for pkg in wire::packages(&next).unwrap().1 {
            assert_eq!(fs::read(root.join("package").join(pkg.file)).unwrap(), zip);
        }
    }

    #[test]
    fn managed_runtime_checks_archive_alias_size_hash_and_link_count() {
        let (_, zip) = runtime_fixture(1);
        let raw = format!(
            r#""win64" {{ "version" "7" {} {} }}"#,
            archive_entry("aa", &zip),
            archive_entry("steam_win64", &zip)
        );
        let (_, packages) = wire::packages(&raw).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        let cache = root.join("package");
        fs::create_dir_all(&cache).unwrap();
        let alias = cache.join(&packages[1].file);
        for invalid in [vec![0; zip.len()], [&zip[..], b"x"].concat()] {
            fs::write(&alias, &invalid).unwrap();
            let mut calls = 0;
            let result = install_packages(
                &root,
                &raw,
                |_| false,
                |done, _| assert_eq!(done, 0),
                |_, _| {
                    calls += 1;
                    Err(DOWNLOAD_FAILED)
                },
            );
            assert_eq!(result, Err(DOWNLOAD_FAILED));
            assert_eq!(calls, 1);
            assert_eq!(fs::read(&alias).unwrap(), invalid);
        }
        fs::write(&alias, &zip).unwrap();
        let shared = dir.path().join("shared");
        fs::hard_link(&alias, &shared).unwrap();
        assert_eq!(
            install_packages(
                &root,
                &raw,
                |_| false,
                |_, _| {},
                |_, _| panic!("shared file"),
            ),
            Err(DISK_FAILED)
        );
        assert_eq!(fs::read(&shared).unwrap(), zip);
        assert!(!is_installed(&root));
    }

    #[test]
    fn managed_runtime_discards_invalid_cached_packages() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("cached.part");
        let (manifest, zip) = runtime_fixture(1);
        let (_, packages) = parse_manifest(&manifest).unwrap();
        fs::write(&path, vec![0u8; zip.len()]).unwrap();
        assert!(!cached_package(&path, &packages[0]).unwrap());
        assert!(!path.exists());
        fs::write(&path, zip).unwrap();
        assert!(cached_package(&path, &packages[0]).unwrap());
    }
}
