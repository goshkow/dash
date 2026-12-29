//! Identify Epic installations independently of the signed-in account.
//! Neither a directory name nor a local sidecar authorizes a launch.
use super::*;
use crate::{accounts::epic::Library, install::epic::InstallHint};
use std::{
    collections::HashSet,
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

const MAX_MANIFEST: u64 = 64 * 1024 * 1024;
const MAX_INPUT: u64 = 256 * 1024 * 1024; // packed + decoded per scan

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp(u64, u64, u64);
fn stamp(file: &Path, limit: u64) -> Option<Stamp> {
    let m = file.symlink_metadata().ok()?;
    (m.is_file()
        && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && (1..=limit).contains(&m.len()))
    .then(|| Stamp(m.len(), m.last_write_time(), m.creation_time()))
}

fn bytes(path: &Path, expected: Stamp) -> Option<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file()
        || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || Stamp(m.len(), m.last_write_time(), m.creation_time()) != expected
    {
        return None;
    }
    let mut buffer = Vec::with_capacity(expected.0 as usize);
    file.take(expected.0 + 1).read_to_end(&mut buffer).ok()?;
    (buffer.len() as u64 == expected.0).then_some(buffer)
}

// Cache only metadata used for presence checks. Revalidate the license,
// version, and executable location outside the cache for every candidate.
fn inspect(manifest: &Path, budget: &mut u64) -> Option<InstallHint> {
    type Cache = HashMap<PathBuf, (Stamp, Option<InstallHint>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let version = stamp(manifest, MAX_MANIFEST)?;
    if let Some((_, hint)) = cache
        .lock()
        .ok()?
        .get(manifest)
        .filter(|(s, _)| *s == version)
    {
        return hint.clone();
    }
    *budget = budget.checked_sub(version.0)?;
    let data = bytes(manifest, version)?;
    // The compressed file length alone is not a bound on processing cost.
    if data.starts_with(&0x44be_c00cu32.to_le_bytes()) {
        let decoded = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?) as u64;
        *budget = budget.checked_sub(decoded)?;
    }
    let hint = InstallHint::read(&data);
    let mut cached = cache.lock().ok()?;
    if cached.len() >= 256 {
        cached.clear();
    }
    cached.insert(manifest.into(), (version, hint.clone()));
    hint
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Sidecar {
    format_version: u32,
    catalog_namespace: String,
    catalog_item_id: String,
    app_name: String,
}

// A downloaded but uncommitted BPS update is not a usable installation.
// Multiple sidecars can belong to DLC. Do not guess which one is the base game.
fn sidecar(dir: &Path) -> Option<(Option<String>, PathBuf)> {
    let meta = dir.join(".egstore");
    if !meta.symlink_metadata().is_ok_and(|m| m.is_dir()) || !discovery::local_dir(&meta) {
        return None;
    }
    let mut pair = None;
    let mut manifest = None;
    for (n, item) in fs::read_dir(&meta).ok()?.enumerate() {
        if n >= 64 {
            return None;
        }
        let path = item.ok()?.path();
        let name = path.file_name()?;
        if name.eq_ignore_ascii_case("bps") {
            return None;
        }
        if name.eq_ignore_ascii_case("pending")
            && (!discovery::local_dir(&path) || fs::read_dir(&path).ok()?.next().is_some())
        {
            return None;
        }
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("manifest"))
        {
            let stem = path.file_stem()?.to_str()?;
            if manifest.is_some()
                || stem.len() != 32
                || !stem.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return None;
            }
            manifest = Some(path);
            continue;
        }
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mancpn"))
        {
            continue;
        }
        if pair.is_some() {
            return None;
        }
        let stem = path.file_stem()?.to_str()?;
        if stem.len() != 32 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let raw = bytes(&path, stamp(&path, 32 * 1024)?)?;
        let row: Sidecar =
            serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw)).ok()?;
        let keys = [row.catalog_namespace, row.catalog_item_id, row.app_name];
        if row.format_version != 0
            || keys.iter().any(|k| {
                k.is_empty()
                    || k.len() > 128
                    || k.trim() != k
                    || k.contains(':')
                    || k.chars().any(char::is_control)
            })
        {
            return None;
        }
        pair = Some((keys.join(":"), path.with_extension("manifest")));
    }
    let manifest = manifest?;
    let key = match pair {
        Some((app, path)) if same_installation_dir(&path, &manifest) => Some(app),
        Some(_) => return None,
        None => None,
    };
    Some((key, manifest))
}

fn roots(paths: &Sources) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(not(test))]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Epic Games"));
    }
    let conf = paths.epic.join("settings/app-settings.json");
    if let Some(data) = stamp(&conf, 1024 * 1024).and_then(|s| bytes(&conf, s)) {
        if let Ok(value) = serde_json::from_slice::<Value>(&data) {
            dirs.push(PathBuf::from(text(&value["defaultInstallDir"])));
        }
    }
    for p in &paths.roots {
        if p.ends_with("Games") || p.ends_with("Игры") {
            if let Some(drive) = p.parent().filter(|d| d.parent().is_none()) {
                for name in [
                    "Epic Games",
                    "EpicGames",
                    r"Program Files\Epic Games",
                    r"Program Files (x86)\Epic Games",
                ] {
                    dirs.push(drive.join(name));
                }
            }
            dirs.push(p.join("Epic Games"));
            dirs.push(p.to_owned());
        }
    }
    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(d.to_string_lossy().to_lowercase()) && discovery::local_dir(d));
    dirs
}

fn path_key(dir: &Path) -> String {
    dir.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}
mod history;
mod orphan;
pub(super) fn index_path() -> Option<PathBuf> {
    (!cfg!(any(test, feature = "previews"))).then(|| data_path().join("epic-libraries-v1.json"))
}

fn matches_build(
    hint: &InstallHint,
    dir: &Path,
    artifact: &str,
    pin: Option<&history::Pin>,
) -> bool {
    let identity = match pin.and_then(|p| p.alias_digest) {
        Some(expected) => expected == hint.digest,
        None => hint.artifact == artifact,
    };
    identity && hint.present(dir, pin.map(|p| p.version.as_str()))
}

// Re-read at import/commit, without the discovery cache. An orphaned manifest
// alone cannot identify a catalog item. Internal build aliases additionally
// require the original v2 directory identity and the exact manifest bytes.
pub(super) fn entry(
    app: &str,
    dir: &Path,
    index: Option<&Path>,
    client: Option<(&str, &str)>,
) -> Option<(String, String)> {
    let (_, artifact) = app.rsplit_once(':')?;
    let (key, file) = sidecar(dir)?;
    if key.as_deref().is_some_and(|k| k != app) {
        return None;
    }
    let pin = index
        .and_then(history::history)
        .and_then(|mut pins| pins.remove(app))
        .filter(|p| {
            // Revalidate the actual directory, including after a drive change.
            p.check_at(app, dir)
                .is_some_and(|f| same_installation_dir(&f, &file))
        });
    if client.is_none() && key.is_none() && pin.is_none() {
        return None;
    }
    let hint = InstallHint::read(&bytes(&file, stamp(&file, MAX_MANIFEST)?)?)?;
    if !matches_build(&hint, dir, artifact, pin.as_ref()) {
        return None;
    }
    if let Some((exe, version)) = client {
        if (!exe.is_empty() && !hint.matches_executable(exe))
            || (!version.is_empty() && !hint.present(dir, Some(version)))
        {
            return None;
        }
    }
    Some(hint.into_metadata())
}

pub(in crate::library) fn recover(
    report: &mut Report,
    licenses: Option<&Library>,
    paths: &Sources,
    sizes: &mut discovery::SizeBudget,
) {
    let empty = Library::default();
    let licenses = licenses.unwrap_or(&empty);
    // Never update a signed-in profile's recovery history from a disk-only scan.
    let path = (!licenses.games.is_empty()).then(index_path).flatten();
    recover_at(report, licenses, paths, path.as_deref(), sizes)
}
fn recover_at(
    report: &mut Report,
    licenses: &Library,
    paths: &Sources,
    index: Option<&Path>,
    sizes: &mut discovery::SizeBudget,
) {
    if report.prefs.disable_discovery
        || (paths.roots.is_empty() && report.prefs.search_folders().is_empty())
    {
        return;
    }
    let owned: HashSet<_> = licenses.games.iter().map(|g| g.app.as_str()).collect();
    let mut wanted = HashMap::new();
    let mut in_use: HashSet<_> = report.removed_epic.iter().map(|d| path_key(d)).collect();
    let mut reported = HashMap::new();
    for (i, g) in report.games.iter().enumerate() {
        for (slot, s) in g.sources.iter().enumerate() {
            if s.dir.is_absolute() {
                in_use.insert(path_key(&s.dir));
            }
            if let Target::Epic(key) = &s.target {
                if owned.contains(key.as_str()) && epic_item(key).is_some() {
                    if s.dir.is_absolute() && s.bytes > 0 {
                        reported.insert(key.as_str(), (s.dir.as_path(), s.bytes));
                    }
                    wanted
                        .entry(key.clone())
                        .and_modify(|v| *v = None)
                        .or_insert_with(|| s.dir.as_os_str().is_empty().then_some((i, slot)));
                }
            }
        }
    }
    wanted.retain(|_, v| v.is_some());
    let mut budget = MAX_INPUT;
    let Some((blocked, previous)) =
        history::current(paths, &owned, &reported, index, &mut budget, &mut in_use)
    else {
        return;
    };
    let mut blocked = blocked;
    let mut bare = orphan::Candidates::default();
    let mut found = BTreeMap::<String, Option<(PathBuf, PathBuf, Option<history::Pin>)>>::new();
    let mut consider = |app: String, dir: PathBuf, file: PathBuf, pin: Option<history::Pin>| {
        if wanted.contains_key(&app) && !in_use.contains(&path_key(&dir)) {
            found
                .entry(app)
                .and_modify(|v| {
                    if !v
                        .as_ref()
                        .is_some_and(|(old, _, _)| same_installation_dir(old, &dir))
                    {
                        *v = None;
                    }
                })
                .or_insert(Some((dir, file, pin)));
        }
    };
    // discovery::roots provides one Games path per local fixed drive.
    let disks: Vec<_> = paths
        .roots
        .iter()
        .filter(|p| p.ends_with("Games"))
        .filter_map(|p| p.parent())
        .collect();
    let mut probes = 128;
    for (app, entry) in previous {
        bare.reserve(&app);
        bare.reserve_dir(&entry.dir);
        if wanted.contains_key(&app) {
            if let Some((dir, file)) = entry.locate(&app, &disks, &mut probes) {
                bare.reserve_dir(&dir);
                consider(app, dir, file, Some(entry));
            }
        }
    }
    let defaults = roots(paths);
    let custom = discovery::extra_roots(&defaults, report.prefs.search_folders());
    let standard = defaults.iter().flat_map(|p| discovery::game_dirs(p));
    let extra = custom.iter().flat_map(|p| discovery::game_dirs(p));
    for dir in discovery::candidates(standard, extra, PathBuf::as_path) {
        match sidecar(&dir) {
            Some((Some(app), file)) => {
                bare.reserve(&app);
                consider(app, dir, file, None);
            }
            Some((None, file)) if !in_use.contains(&path_key(&dir)) => bare.push(dir, file),
            _ => {}
        }
    }
    if found.is_empty() && bare.is_empty() {
        return;
    }
    let legacy = paths.classic.join("EpicGamesLauncher/Data/Manifests");
    if legacy.try_exists().unwrap_or(true) && !crate::install::is_local_folder(&legacy) {
        return;
    }
    let mut remaining = 32 * 1024 * 1024u64;
    for (n, p) in files(&legacy).filter(|p| is_item(p)).enumerate() {
        let Some(info) = stamp(&p, 4 * 1024 * 1024) else {
            return;
        };
        let Some(next) = remaining.checked_sub(info.0) else {
            return;
        };
        remaining = next;
        if n >= 1024 {
            return;
        }
        let Ok(raw) = client_metadata(&p, 4 * 1024 * 1024) else {
            return;
        };
        let Ok(row) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
            return;
        };
        bare.reserve_client(&row);
        if let Some(key) = manifest_app(&row) {
            blocked.insert(key);
        }
    }
    // Never assign one installation to multiple licenses, even if an old
    // index contains two entries with the same artifact in different catalogs.
    let mut by_path = HashSet::new();
    let mut ambiguous = HashSet::new();
    for (dir, _, _) in found.values().flatten() {
        let path = path_key(&dir);
        if !by_path.insert(path.clone()) {
            ambiguous.insert(path);
        }
    }
    let mut modified = BTreeSet::new();
    for (app, pair) in found {
        let Some((dir, file, pin)) = pair else {
            continue;
        };
        let Some((_, artifact)) = app.rsplit_once(':') else {
            continue;
        };
        if ambiguous.contains(&path_key(&dir))
            || report.prefs.ignored_installs.iter().any(|target| {
                matches!(target, Target::Epic(id)
                    if id.eq_ignore_ascii_case(&app) || id.eq_ignore_ascii_case(artifact))
            })
            || blocked.contains(&app)
            || blocked.contains(artifact)
            || !inspect(&file, &mut budget)
                .is_some_and(|hint| matches_build(&hint, &dir, artifact, pin.as_ref()))
        {
            continue;
        }
        let Some((i, slot)) = wanted[&app] else {
            continue;
        };
        let g = &mut report.games[i];
        if g.sources
            .get(slot)
            .is_none_or(|s| s.target != Target::Epic(app) || !s.dir.as_os_str().is_empty())
        {
            continue;
        }
        // A size carried by the exact installed revision is preferable to
        // another walk. Otherwise share the bounded discovery budget.
        let size = pin.map_or(0, |p| p.size);
        g.sources[slot].bytes = if (1..=1 << 50).contains(&size) {
            size
        } else {
            sizes.measure(&dir).unwrap_or_default()
        };
        g.sources[slot].dir = dir;
        modified.insert(i);
    }
    if !bare.is_empty() && bare.reserve_launcher(&paths.classic).is_some() {
        for app in &blocked {
            bare.reserve(app);
        }
        bare.apply(report, licenses, &mut modified, &mut budget, sizes);
    }
    // select() swaps slots. Apply every artifact first and then pick the
    // earliest installed source in the user's original order, exactly once.
    for i in modified {
        let g = &mut report.games[i];
        let first = g
            .sources
            .iter()
            .position(|s| s.dir.is_absolute())
            .unwrap_or_default();
        select(g, first);
    }
}

#[cfg(test)]
mod tests;
