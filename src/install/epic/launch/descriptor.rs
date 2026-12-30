//! Launch can reuse just the executable descriptor of an authenticated
//! BuildPatch manifest. The grant, mirrors and exchange code are never cached.
use super::super::{
    authorized_assets, checked, checked_selected_manifest, launch_file, load_manifest,
    partial_file, pending, selection::Mode, source_url, AssetManifest, DownloadManifest, Duration,
    Element, Entry, EpicGames, Instant, Packages, Result, MAX_MANIFEST, NO_ENTRY,
};
use super::Deadline;
use std::{fs, io::Read, path::Path, sync::Mutex};
mod disk;

#[derive(Clone, PartialEq, Eq)]
pub(in crate::install::epic) struct Descriptor {
    pub(in crate::install::epic) entry: Entry,
    pub(in crate::install::epic) size: u64,
    pub(in crate::install::epic) hash: String,
}

impl Descriptor {
    fn read(m: &DownloadManifest) -> Result<Self> {
        if m.launch_command.len() > 32767 || m.launch_exe_string.len() > 32767 {
            return Err(NO_ENTRY);
        }
        let entry = Entry {
            exe: m.launch_exe_string.clone(),
            args: m.launch_command.clone(),
            working: String::new(),
        };
        let rel = entry.validate()?;
        let file = launch_file(m, &rel).ok_or(NO_ENTRY)?;
        let size = u64::try_from(file.size()).map_err(|_| NO_ENTRY)?;
        if size == 0
            || file.file_hash.len() != 40
            || !file.file_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(NO_ENTRY);
        }
        Ok(Self {
            entry,
            size,
            hash: file.file_hash.clone(),
        })
    }
}

const CAPACITY: usize = 32;
const TTL: Duration = Duration::from_secs(24 * 3600);
struct Slot {
    key: String,
    inserted: Instant,
    info: Descriptor,
}

static CACHE: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

fn store(key: &str, info: Descriptor) {
    if let Ok(mut slots) = CACHE.lock() {
        slots.retain(|s| s.key != key && s.inserted.elapsed() < TTL);
        if slots.len() >= CAPACITY {
            slots.remove(0);
        }
        slots.push(Slot {
            key: key.to_owned(),
            inserted: Instant::now(),
            info,
        });
    }
}

pub(in crate::install::epic) fn remember(key: &str, m: &DownloadManifest, raw: Vec<u8>) {
    if let Ok(info) = Descriptor::read(m) {
        store(key, info);
        if let Some(root) = disk::root() {
            disk::save(root, key, raw);
        }
    }
}

fn bytes(path: &Path, budget: &mut u64, deadline: Deadline) -> Option<Vec<u8>> {
    deadline.check().ok()?;
    let handle = partial_file(path, false).ok()??;
    let len = handle.metadata().ok()?.len();
    if len == 0 || len > *budget {
        return None;
    }
    *budget -= len;
    let mut handle = handle.take(len + 1);
    let mut buf = Vec::with_capacity(len as usize);
    loop {
        deadline.check().ok()?;
        if handle
            .by_ref()
            .take(256 * 1024)
            .read_to_end(&mut buf)
            .ok()?
            == 0
        {
            break;
        }
    }
    deadline.check().ok()?;
    (buf.len() as u64 == len).then_some(buf)
}

// Only raw BuildPatch bytes are cached. Both callers revalidate them against
// the current account's authorized build, digest and mirror before use.
fn cached_bytes(root: &Path, key: &str, deadline: Deadline) -> Option<Vec<u8>> {
    let path = disk::lookup(root, key)?;
    let mut budget = MAX_MANIFEST as u64;
    bytes(&path, &mut budget, deadline)
}

pub(in crate::install::epic) fn install_manifest(key: &str) -> Option<Vec<u8>> {
    cached_bytes(&disk::root()?, key, Deadline::start())
}

fn verified(data: &[u8], asset: &Element, url: &url::Url) -> Option<Descriptor> {
    let (m, _, _) = checked_selected_manifest(
        data,
        &asset.app_name,
        asset,
        url.clone(),
        Mode::Existing(&Packages::default()),
    )
    .ok()??;
    Descriptor::read(&m).ok()
}

// Imported Windows installations may already have the exact bytes in .egstore.
// Bound work on stale directories. No executable, argument or URL from a local
// .item or launcher record is trusted for a launch.
fn local(
    dir: &Path,
    asset: &Element,
    url: &url::Url,
    deadline: Deadline,
) -> Option<(Descriptor, Vec<u8>)> {
    deadline.check().ok()?;
    let store = checked(dir, Path::new(".egstore")).ok()?;
    let mut budget = MAX_MANIFEST as u64;
    // Directory order is unrelated to build age. Old patches or DLC could
    // exhaust both budgets before the current manifest, forcing a download.
    // The timestamp is just a hint. Only the authenticated digest selects it.
    let mut files: Vec<_> = fs::read_dir(&store)
        .ok()?
        .take(128)
        .take_while(|_| deadline.check().is_ok())
        .flatten()
        .filter_map(|f| {
            let path = f.path();
            if !path.extension()?.eq_ignore_ascii_case("manifest") {
                return None;
            }
            let meta = f.metadata().ok()?;
            meta.is_file().then(|| (meta.modified().ok(), path))
        })
        .collect();
    files.sort_unstable_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, path) in files.into_iter().take(8) {
        let Some(data) = bytes(&path, &mut budget, deadline) else {
            continue;
        };
        if let Some(info) = verified(&data, asset, url) {
            return Some((info, data));
        }
    }
    None
}

fn reuse_before(
    meta: &AssetManifest,
    app: &str,
    account: &str,
    dir: &Path,
    deadline: Deadline,
    cache: Option<&Path>,
) -> Option<Descriptor> {
    deadline.check().ok()?;
    // Match the same first advertised build as load_manifest. A different
    // account, title, version or hash must never hit the old descriptor.
    let name = app.rsplit_once(':')?.1;
    let asset = meta.elements.iter().find(|e| e.app_name == name)?;
    let url = asset
        .manifests
        .iter()
        .take(4)
        .find_map(|m| source_url(m.uri.clone()))?;
    let key = pending::key(Some(account), app, asset)?;
    if let Ok(slots) = CACHE.lock() {
        if let Some(slot) = slots
            .iter()
            .find(|s| s.key == key && s.inserted.elapsed() < TTL)
        {
            return Some(slot.info.clone());
        }
    }
    let cached = cache.and_then(|root| {
        let data = cached_bytes(root, &key, deadline)?;
        verified(&data, asset, &url)
    });
    let info = if let Some(cached) = cached {
        cached
    } else {
        let (info, raw) = local(dir, asset, &url, deadline)?;
        if let Some(root) = cache {
            disk::save(root.to_path_buf(), &key, raw);
        }
        info
    };
    deadline.check().ok()?;
    store(&key, info.clone());
    Some(info)
}

pub(in crate::install::epic) async fn descriptor(
    api: &mut EpicGames,
    app: &str,
    account: &str,
    dir: &Path,
    deadline: Deadline,
) -> Result<Descriptor> {
    deadline.check()?;
    let meta = authorized_assets(api, app).await?;
    if let Some(info) = reuse_before(&meta, app, account, dir, deadline, disk::root().as_deref()) {
        return Ok(info);
    }
    deadline.check()?;
    let download = load_manifest(
        meta,
        app,
        Some(account),
        Mode::Existing(&Packages::default()),
        |_| None, // reuse_before already checked the launch cache.
    )
    .await?;
    deadline.check()?;
    Descriptor::read(&download.manifest)
}

#[cfg(test)]
mod tests;
