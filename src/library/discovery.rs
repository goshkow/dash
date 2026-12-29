//! Detect installed games without running the binaries or scanning user documents.
use super::*;
use std::collections::{HashMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Prefix};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::ApplicationModel::Core::AppListEntry;
use windows::Management::Deployment::PackageManager;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

mod gaming_root;
mod gog;
mod unity_title;
mod xbox;
pub(super) use gaming_root::custom_roots;
pub(crate) use gog::gog_working_dir;

fn fixed_drive(letter: u8) -> bool {
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    unsafe { GetDriveTypeW(root.as_ptr()) == 3 }
}

pub(crate) fn roots() -> Vec<PathBuf> {
    let drives = unsafe { GetLogicalDrives() };
    let mut dirs = Vec::new();
    for letter in b'C'..=b'Z' {
        if drives & (1 << (letter - b'A')) == 0 || !fixed_drive(letter) {
            continue;
        }
        let root = format!("{}:\\", letter as char);
        for name in [
            "Games",
            "GOG Games",
            "XboxGames",
            "Игры",
            "EA Games",
            "Origin Games",
            r"Program Files\EA Games",
            r"Program Files (x86)\Origin Games",
        ] {
            dirs.push(Path::new(&root).join(name));
        }
    }
    dirs
}

fn ordinary(p: &Path) -> Option<fs::Metadata> {
    p.symlink_metadata()
        .ok()
        .filter(|m| m.file_attributes() & 0x400 == 0)
}

fn ordinary_dir(p: &Path) -> bool {
    ordinary(p).is_some_and(|m| m.is_dir())
}

fn ordinary_file(p: &Path) -> bool {
    ordinary(p).is_some_and(|m| m.is_file())
}

const ROOT_ENTRIES: usize = 512;
const MAX_CANDIDATES: usize = 4096;

fn child_dirs(root: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .take(ROOT_ENTRIES)
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            (meta.is_dir() && meta.file_attributes() & 0x400 == 0).then_some(entry)
        })
}

fn on_fixed_drive(root: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = root.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    root.is_absolute()
        && root.file_name().is_some()
        && fixed_drive(letter)
        && !root.components().any(|c| matches!(c, Component::ParentDir))
}

// Do not open UNC paths or traverse a junction supplied by launcher metadata.
pub(super) fn local_dir(root: &Path) -> bool {
    on_fixed_drive(root)
        && root
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .all(ordinary_dir)
}
fn path_key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().replace('/', r"\").to_lowercase())
}

pub(crate) const MAX_FOLDERS: usize = 16;

pub(crate) fn valid_search_folder(path: &Path) -> bool {
    on_fixed_drive(path) && crate::install::is_local_folder(path)
}

pub(crate) fn same_folder(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}

// Never enumerate a platform folder twice just because it was also picked
// in Settings. Explicit roots always pass the stricter picker checks.
pub(super) fn extra_roots(defaults: &[PathBuf], custom: &[PathBuf]) -> Vec<PathBuf> {
    if custom.is_empty() {
        return Vec::new();
    }
    let mut seen: HashSet<_> = defaults.iter().map(|p| path_key(p)).collect();
    custom
        .iter()
        .take(MAX_FOLDERS)
        .filter(|p| seen.insert(path_key(p)) && valid_search_folder(p))
        .cloned()
        .collect()
}

// An installer can finish copying files after we saw the empty game folder.
// On NTFS, a parent's directory listing may still contain the child's old
// timestamp. Read attributes on the child itself without following links.
pub(super) fn hash_search_folders(custom: &[PathBuf], hash: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    for root in extra_roots(&[], custom) {
        root.hash(hash);
        ordinary(&root).map(|m| m.last_write_time()).hash(hash);
        let mut children: Vec<_> = child_dirs(&root)
            .map(|entry| {
                let stamp = ordinary(&entry.path()).map(|m| m.last_write_time());
                (entry.file_name(), stamp)
            })
            .collect();
        children.sort_unstable();
        children.hash(hash);
    }
}

fn game_exe(file: &Path) -> Option<String> {
    if !file.extension()?.eq_ignore_ascii_case("exe") || !ordinary_file(file) {
        return None;
    }
    let stem = normalize(file.file_stem()?.to_str()?);
    if stem.len() < 2
        || matches!(
            stem.as_str(),
            "cmd"
                | "powershell"
                | "pwsh"
                | "mshta"
                | "rundll32"
                | "regsvr32"
                | "explorer"
                | "wscript"
                | "cscript"
                | "steam"
                | "galaxyclient"
                | "dosbox"
                | "scummvm"
        )
        || [
            "setup",
            "unins",
            "install",
            "crash",
            "helper",
            "launcher",
            "update",
            "redist",
            "reporter",
            "benchmark",
            "editor",
            "server",
            "anticheat",
            "prereq",
            "bootstrap",
            "patcher",
            "diagnostic",
            "config",
            "uplay",
            "supporttool",
            "modmanager",
            "unitycrashhandler",
        ]
        .iter()
        .any(|bad| stem.contains(bad))
    {
        return None;
    }
    Some(stem)
}

// Trust only explicit aliases already used for exact library matches. Folder
// names such as «Алан Уэйк II» can differ from the English executable.
fn same_game(folder: &str, exe: &str) -> bool {
    if folder == exe {
        return true;
    }
    static TITLES: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    let titles = TITLES.get_or_init(|| {
        let mut titles = HashMap::new();
        for g in catalog() {
            let aliases = fixtures::aliases(g.key);
            if !aliases.is_empty() {
                titles.insert(normalize(&g.title), g.key);
                for alias in aliases {
                    titles.insert(normalize(alias), g.key);
                }
            }
        }
        titles
    });
    titles
        .get(folder)
        .is_some_and(|id| titles.get(exe) == Some(id))
}

fn declared_exe(root: &Path, value: &str) -> Option<PathBuf> {
    let path = Path::new(value.trim().trim_matches('"'));
    if path.as_os_str().is_empty() {
        return None;
    }
    let candidate = root.join(path);
    if !path_key(&candidate).starts_with(path_key(root)) {
        return None;
    }
    let mut resolved = root.to_owned();
    let mut parts = candidate
        .components()
        .skip(root.components().count())
        .peekable();
    while let Some(c) = parts.next() {
        let Component::Normal(name) = c else {
            return None;
        };
        let n = name.to_str()?;
        if n.contains([':', '"', '<', '>', '|', '*', '?']) || n.ends_with(['.', ' ']) {
            return None;
        }
        resolved.push(name);
        if parts.peek().is_some() && !ordinary_dir(&resolved) {
            return None;
        }
    }
    game_exe(&resolved)?;
    Some(resolved)
}

fn manifest_json(info: &Path, limit: u64) -> Option<Value> {
    use std::io::Read;
    if !ordinary_file(info) {
        return None;
    }
    let mut body = String::new();
    fs::File::open(info)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut body)
        .ok()?;
    if body.len() as u64 > limit {
        return None;
    }
    serde_json::from_str(body.trim_start_matches('\u{feff}')).ok()
}

// Offline GOG installs can have no registry key. Read only the primary file task
// of the base game, never a URL, a script or a command line from the manifest.
fn gog_manifest(root: &Path, info: &Path) -> Option<(String, PathBuf)> {
    let data = manifest_json(info, 512 * 1024)?;
    let title = data["name"].as_str()?.trim();
    if title.is_empty()
        || title.len() > 320
        || data
            .get("rootGameId")
            .is_some_and(|parent| *parent != data["gameId"])
    {
        return None;
    }
    let task = data["playTasks"].as_array()?.iter().find(|t| {
        t["type"] == "FileTask"
            && (t["isPrimary"] == true || t["isPrimary"] == "true")
            && t["arguments"].as_str().unwrap_or("").is_empty()
    })?;
    Some((title.into(), declared_exe(root, task["path"].as_str()?)?))
}

fn executable(root: &Path) -> Option<(String, PathBuf)> {
    find_executable(root, 512)
}

fn find_executable(root: &Path, root_limit: usize) -> Option<(String, PathBuf)> {
    const BIN_DIRS: [&str; 7] = ["bin", "x64", "x86", "Win64", "Win32", "game", "Binaries"];
    if !ordinary_dir(root) {
        return None;
    }
    let dir = root.file_name()?.to_str()?;
    let folder = normalize(dir);
    // Windows directory entries already carry attributes. One root walk can
    // find executables, installation manifests and available bin folders.
    let mut direct = Vec::new();
    let mut bins = [false; BIN_DIRS.len()];
    let mut projects = Vec::new();
    let mut manifests = 0;
    let mut items = entries(root);
    for (i, entry) in items.by_ref().take(root_limit).enumerate() {
        let Ok(m) = entry.metadata() else { continue };
        if m.file_attributes() & 0x400 != 0 {
            continue;
        }
        let name = entry.file_name();
        if m.is_dir() {
            if let Some(slot) = BIN_DIRS.iter().position(|n| name.eq_ignore_ascii_case(n)) {
                bins[slot] = true;
            }
            // Unreal games may use a project codename for the executable.
            if i < 128 && !name.eq_ignore_ascii_case("engine") {
                let path = entry.path();
                if ordinary_dir(&path.join("Binaries")) && ordinary_dir(&path.join("Content")) {
                    projects.push(path.join("Binaries/Win64"));
                }
            }
        } else if m.is_file() {
            let ext = Path::new(&name).extension();
            if ext.is_some_and(|s| s.eq_ignore_ascii_case("exe")) {
                direct.push(entry.path());
            } else if i < 128
                && manifests < 8
                && ext.is_some_and(|s| s.eq_ignore_ascii_case("info"))
                && name
                    .to_str()
                    .is_some_and(|n| n.to_ascii_lowercase().starts_with("goggame-"))
            {
                manifests += 1;
                if let Some(game) = gog_manifest(root, &entry.path()) {
                    return Some(game);
                }
            }
        }
    }
    // A folder outside the root scan budget can still hold the real game.
    let truncated = items.next().is_some();
    let mut folders = Vec::new();
    for (name, found) in BIN_DIRS.into_iter().zip(bins) {
        if !found && !truncated {
            continue;
        }
        let dir = root.join(name);
        if ordinary_dir(&dir) {
            folders.push(dir.clone());
            if matches!(name, "bin" | "Binaries") {
                for arch in ["x64", "x86", "Win64", "Win32"] {
                    folders.push(dir.join(arch));
                }
            }
        }
    }
    let mut candidates = Vec::new();
    let nested = folders
        .iter()
        .chain(&projects)
        .take(23)
        .filter(|p| ordinary_dir(p))
        .flat_map(|path| files(path).take(512));
    for p in direct.into_iter().chain(nested) {
        let Some(path) = p.parent() else { continue };
        let Some(stem) = game_exe(&p) else { continue };
        let Some(name) = p.file_stem().and_then(|v| v.to_str()) else {
            continue;
        };
        let matches = same_game(&folder, &stem);
        let data = path.join(format!("{name}_Data"));
        let unity = ordinary_dir(&data) && ordinary(&path.join("UnityPlayer.dll")).is_some();
        let shipping = path.ends_with("Binaries/Win64")
            && stem.strip_suffix("win64shipping").is_some_and(|prefix| {
                prefix == folder
                    || path
                        .parent()
                        .and_then(Path::parent)
                        .and_then(Path::file_name)
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| prefix == normalize(n))
            });
        if !matches && !unity && !shipping {
            continue;
        }
        let title = if matches || shipping { dir } else { name }.replace('_', " ");
        candidates.push((matches as u8 + unity as u8 + (shipping as u8) * 2, title, p));
    }
    candidates.sort_unstable();
    let (score, title, file) = candidates.pop()?;
    if candidates.last().is_some_and(|v| v.0 == score) {
        return None;
    }
    Some((title, file))
}

#[derive(Default)]
struct Registration {
    root: PathBuf,
    title: String,
    exe: String,
}

// Only inspect the product-specific machine installation keys, including
// the 32-bit view on 64-bit Windows. No account data or uninstall commands.
fn registered_games() -> Vec<Registration> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Registry::*;
    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let mut games = Vec::new();
    for (folder, path_key) in [
        (
            windows_sys::w!("SOFTWARE\\GOG.com\\Games"),
            windows_sys::w!("path"),
        ),
        (
            windows_sys::w!("SOFTWARE\\Ubisoft\\Launcher\\Installs"),
            windows_sys::w!("InstallDir"),
        ),
    ] {
        let mut handle = null_mut();
        if unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                folder,
                0,
                KEY_READ | KEY_WOW64_32KEY,
                &mut handle,
            )
        } != 0
        {
            continue;
        }
        let key = Key(handle);
        for i in 0..1024 {
            let mut item = [0u16; 256];
            let mut len = item.len() as u32;
            if unsafe {
                RegEnumKeyExW(
                    key.0,
                    i,
                    item.as_mut_ptr(),
                    &mut len,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            } != 0
            {
                break;
            }
            if len == 0 || len > 20 || !item[..len as usize].iter().all(|n| (48..=57).contains(n)) {
                continue;
            }
            let value = |name: *const u16| -> Option<String> {
                let mut data = [0u16; 2048];
                let mut size = std::mem::size_of_val(&data) as u32;
                if unsafe {
                    RegGetValueW(
                        key.0,
                        item.as_ptr(),
                        name,
                        RRF_RT_REG_SZ,
                        null_mut(),
                        data.as_mut_ptr().cast(),
                        &mut size,
                    )
                } != 0
                {
                    return None;
                }
                String::from_utf16(&data[..data.iter().position(|v| *v == 0)?]).ok()
            };
            if let Some(path) = value(path_key) {
                games.push(Registration {
                    root: PathBuf::from(path.trim().trim_matches('"')),
                    title: value(windows_sys::w!("gameName")).unwrap_or_default(),
                    exe: value(windows_sys::w!("exe")).unwrap_or_default(),
                });
            }
        }
    }
    games
}

// Windows directory entries already carry file size. Never open game content
// to measure it. An incomplete walk must not be cached as a complete size.
#[derive(Clone, Copy)]
struct Measurement {
    at: Instant,
    modified: u64,
    bytes: u64,
}
pub(super) struct SizeBudget {
    deadline: Option<Instant>,
    entries: usize,
}
impl SizeBudget {
    pub(super) fn new() -> Self {
        Self {
            deadline: None,
            entries: 150_000,
        }
    }
    pub(super) fn measure(&mut self, root: &Path) -> Option<u64> {
        static CACHE: OnceLock<Mutex<HashMap<PathBuf, Measurement>>> = OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        let modified = root.symlink_metadata().ok()?.last_write_time();
        let key = path_key(root);
        if let Some(m) = cache.lock().ok()?.get(&key).copied() {
            if m.modified == modified && m.at.elapsed() < Duration::from_secs(300) {
                return Some(m.bytes);
            }
        }
        let deadline = *self
            .deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(350));
        let mut dirs = vec![(root.to_owned(), 0u8)];
        let mut bytes = 0u64;
        while let Some((dir, depth)) = dirs.pop() {
            if depth > 20 || dirs.len() > 4096 || self.entries == 0 || Instant::now() >= deadline {
                return None;
            }
            for entry in fs::read_dir(dir).ok()? {
                self.entries = self.entries.checked_sub(1)?;
                if self.entries % 128 == 0 && Instant::now() >= deadline {
                    return None;
                }
                let entry = entry.ok()?;
                let m = entry.metadata().ok()?;
                if m.file_attributes() & 0x400 != 0 {
                    continue;
                }
                if m.is_dir() {
                    if dirs.len() >= 4096 {
                        return None;
                    }
                    dirs.push((entry.path(), depth + 1));
                } else if m.is_file() {
                    bytes = bytes.checked_add(m.len())?;
                }
            }
        }
        let mut cache = cache.lock().ok()?;
        if cache.len() >= 1024 {
            cache.clear()
        }
        cache.insert(
            key,
            Measurement {
                at: Instant::now(),
                modified,
                bytes,
            },
        );
        Some(bytes)
    }
}

fn xbox_game_package(root: &Path) -> bool {
    if !local_dir(root) {
        return false;
    }
    if ordinary_file(&root.join("MicrosoftGame.config")) {
        return true;
    }
    // Older Xbox Live UWP titles (e.g. Solitaire) predate MicrosoftGame.config.
    // This marker only classifies an installed package. The launch target must
    // still come from Windows, never a command or path from the JSON.
    let services = root.join("xboxservices.config");
    if !ordinary_file(&services) {
        return false;
    }
    let Some(data) = manifest_json(&services, 64 * 1024) else {
        return false;
    };
    let Some(scid) = data["PrimaryServiceConfigId"].as_str() else {
        return false;
    };
    data["TitleId"]
        .as_u64()
        .is_some_and(|id| id > 0 && id <= u32::MAX as u64)
        && scid.len() == 36
        && scid != "00000000-0000-0000-0000-000000000000"
        && scid.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn xbox_entries(
    requested: Option<&str>,
    mut visit: impl FnMut(PathBuf, String, AppListEntry, Option<PathBuf>) -> bool,
) {
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
    let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
    if let Ok(packages) =
        PackageManager::new().and_then(|mgr| mgr.FindPackagesByUserSecurityId(&Default::default()))
    {
        let mut installs = None;
        for pkg in packages {
            if pkg.IsFramework().unwrap_or(true)
                || pkg.IsResourcePackage().unwrap_or(true)
                || pkg.IsStub().unwrap_or(false)
            {
                continue;
            }
            let Ok(identity) = pkg.Id() else {
                continue;
            };
            let Ok(family) = identity.FamilyName() else {
                continue;
            };
            let family = family.to_string_lossy();
            if requested.is_some_and(|id| xbox::application(&family, id).is_none()) {
                continue;
            }
            // WindowsApps is often a junction for GDK games. Never follow it.
            // Match the real content by the registered name AND publisher.
            let installed = pkg
                .InstalledPath()
                .or_else(|_| pkg.EffectivePath())
                .ok()
                .map(|path| PathBuf::from(path.to_os_string()));
            let content = installed
                .iter()
                .cloned()
                .chain(
                    std::iter::once_with(|| pkg.EffectiveExternalPath())
                        .filter_map(|path| path.ok().map(|p| PathBuf::from(p.to_os_string()))),
                )
                .find(|path| xbox_game_package(path))
                .or_else(|| {
                    let name = identity.Name().ok()?.to_string_lossy();
                    let publisher = identity.Publisher().ok()?.to_string_lossy();
                    installs
                        .get_or_insert_with(|| gaming_root::Installs::scan(&roots()))
                        .find(&name, &publisher)
                        .map(Path::to_owned)
                });
            let (root, registration_only) = match content {
                Some(dir) => (dir, false),
                None if xbox::known_family(&family) => {
                    let Some(dir) = installed.filter(|path| on_fixed_drive(path)) else {
                        continue;
                    };
                    (dir, true)
                }
                None => continue,
            };
            let Ok(entries) = pkg
                .GetAppListEntries()
                .or_else(|_| pkg.GetAppListEntriesAsync().and_then(|op| op.get()))
            else {
                continue;
            };
            let Ok(count @ 1..=128) = entries.Size() else {
                continue;
            };
            let ids: Vec<_> = (0..count)
                .map(|i| {
                    entries
                        .GetAt(i)
                        .and_then(|e| e.AppUserModelId())
                        .map(|id| id.to_string_lossy())
                        .unwrap_or_default()
                })
                .collect();
            let selection = if registration_only {
                xbox::registered(&root, &family, &ids, requested.is_none())
            } else {
                xbox::select(&root, &family, &ids, requested.is_none())
            };
            let Some((index, cover)) = selection else {
                continue;
            };
            let Ok(entry) = entries.GetAt(index as u32) else {
                continue;
            };
            let id = &ids[index];
            if requested.is_some_and(|value| value != id)
                || !entry
                    .AppUserModelId()
                    .is_ok_and(|value| value.to_string_lossy() == *id)
            {
                continue;
            }
            if visit(root, id.clone(), entry, cover) {
                break;
            }
        }
    }
    if initialized {
        unsafe { RoUninitialize() }
    }
}

pub(crate) fn xbox_icon_path(root: &Path, aumid: &str) -> Option<PathBuf> {
    if !local_dir(root) {
        return None;
    }
    xbox::icon(root, aumid)
}

/// This registered app can stay open long after the actual game exits.
/// Keep its library tile and Windows activation, but never count it as play.
pub(crate) fn xbox_launcher(target: &Target) -> bool {
    matches!(target, Target::Xbox(id) if id.eq_ignore_ascii_case(xbox::MINECRAFT_LAUNCHER))
}

/// Resolve once during the background scan, never on an activity tick.
pub(crate) fn xbox_executable(dir: &Path, aumid: &str) -> Option<PathBuf> {
    if !local_dir(dir) {
        return None;
    }
    xbox::executable(dir, aumid)
}

pub fn launch_xbox(id: &str) -> bool {
    let mut ok = false;
    xbox_entries(Some(id), |_, _, entry, _| {
        ok = entry.LaunchAsync().and_then(|op| op.get()).unwrap_or(false);
        true
    });
    ok
}

pub(super) fn game_dirs(root: &Path) -> impl Iterator<Item = PathBuf> {
    child_dirs(root).map(|entry| entry.path())
}

// Preserve the original platform search budget. A large custom library must
// neither displace known games nor spend its budget on the same paths twice.
pub(super) fn candidates<T>(
    mut standard: impl Iterator<Item = T>,
    mut custom: impl Iterator<Item = T>,
    path: impl Fn(&T) -> &Path,
) -> impl Iterator<Item = T> {
    let mut seen = HashSet::new();
    let mut left = MAX_CANDIDATES;
    let mut extra = MAX_CANDIDATES;
    std::iter::from_fn(move || {
        let mut unseen = |item: &T| seen.insert(path_key(path(item)));
        if left > 0 {
            if let Some(item) = standard.find(&mut unseen) {
                left -= 1;
                return Some(item);
            }
            left = 0;
        }
        extra = extra.checked_sub(1)?;
        custom.find(unseen)
    })
}

// Users frequently keep per-launcher libraries under D:\Games. Descend
// exactly one level for known containers, never arbitrary subdirectories.
fn folder_candidates(root: &Path) -> impl Iterator<Item = Registration> {
    let shared = root
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("Games") || n == "Игры");
    game_dirs(root)
        .flat_map(move |dir| {
            let shelf = shared
                && dir.file_name().is_some_and(|name| {
                    [
                        "GOG",
                        "GOG Games",
                        "EA Games",
                        "Origin Games",
                        "Ubisoft",
                        "Ubisoft Connect",
                        "Amazon Games",
                        "itch",
                        "itch.io",
                    ]
                    .iter()
                    .any(|title| name.eq_ignore_ascii_case(title))
                });
            let nested = shelf.then(|| game_dirs(&dir));
            (!shelf)
                .then_some(dir)
                .into_iter()
                .chain(nested.into_iter().flatten())
        })
        .map(|root| Registration {
            root,
            ..Default::default()
        })
}

fn local_candidates(roots: &[PathBuf]) -> impl Iterator<Item = Registration> + '_ {
    roots
        .iter()
        .filter(|root| !root.ends_with("XboxGames") && local_dir(root))
        .flat_map(|root| folder_candidates(root))
}

fn add_folders(
    r: &mut Report,
    roots: &[PathBuf],
    registered: Vec<Registration>,
    sizes: &mut SizeBudget,
) {
    let mut existing = Vec::new();
    let mut shortcuts = HashMap::new();
    for (i, g) in r.games.iter().enumerate() {
        for source in g.sources.iter().filter(|s| s.dir.is_absolute()) {
            if let Target::File(path) = &source.target {
                shortcuts.insert(path_key(path), i);
            } else {
                existing.push(path_key(&source.dir));
            }
        }
    }
    let ignored: HashSet<_> = r
        .prefs
        .ignored_installs
        .iter()
        .filter_map(|t| match t {
            Target::File(path) => Some(path_key(path)),
            _ => None,
        })
        .collect();
    let registered = registered.into_iter().filter(|reg| local_dir(&reg.root));
    let custom = extra_roots(roots, r.prefs.search_folders());
    let standard = registered.chain(local_candidates(roots));
    for reg in candidates(standard, local_candidates(&custom), |reg| &reg.root) {
        let dir = reg.root;
        let key = path_key(&dir);
        if existing
            .iter()
            .any(|path| path.starts_with(&key) || key.starts_with(path))
        {
            continue;
        }
        // An Epic game with missing/ambiguous ownership or a pending update
        // must not fall through to a guessed, unauthenticated local shortcut.
        if dir.join("MicrosoftGame.config").exists()
            || dir
                .join(".egstore")
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() || m.file_attributes() & 0x400 != 0)
        {
            continue;
        }
        let declared = declared_exe(&dir, &reg.exe).and_then(|path| {
            let title = if reg.title.trim().is_empty() {
                dir.file_name()?.to_str()?
            } else {
                reg.title.trim()
            };
            Some((title.to_owned(), path))
        });
        let Some((title, path)) = declared.or_else(|| executable(&dir)) else {
            continue;
        };
        let file_key = path_key(&path);
        if ignored.contains(&file_key) {
            continue;
        }
        // A shortcut like D:\Games\Demo.exe doesn't own all subfolders.
        // Resolve its slot here since attaching a second copy prepends a source.
        if let Some(&i) = shortcuts.get(&file_key) {
            let game = &mut r.games[i];
            if let Some(source) = game
                .sources
                .iter_mut()
                .find(|source| matches!(&source.target, Target::File(p) if path_key(p) == file_key))
            {
                if let Some(size) = sizes.measure(&dir) {
                    source.bytes = size;
                    select(game, 0);
                }
            }
            existing.push(key);
            continue;
        }
        if shortcuts.keys().any(|path| path.starts_with(&key)) {
            continue;
        }
        let id = index(
            &mut r.games,
            0,
            &title,
            Store::Local,
            format!("file:{}", path.display()),
        );
        // Preserve the path-based identity and never let a product string
        // choose a launch target, merge unrelated games, or rename a shortcut.
        let game = &mut r.games[id];
        if game.sources.is_empty() && game.uid.starts_with("file:") && reg.title.trim().is_empty() {
            if let Some(product) = unity_title::read(&path) {
                game.title = product;
            }
        }
        attach_file(&mut r.games, id, path);
        let game = &mut r.games[id];
        if let Some(size) = sizes.measure(&dir) {
            game.sources[0].bytes = size;
            select(game, 0);
        }
        existing.push(key);
    }
}
struct XboxGame {
    dir: PathBuf,
    app: String,
    title: String,
    cover: Option<PathBuf>,
}

fn xbox_title(app: &str, display: Option<String>) -> Option<String> {
    let title = display.as_deref().map(str::trim).unwrap_or_default();
    if title.is_empty()
        || title.to_ascii_lowercase().starts_with("ms-resource:")
        || title.chars().any(char::is_control)
    {
        return xbox::known_title(app).map(str::to_owned);
    }
    Some(title.to_owned())
}

fn xbox_games() -> Vec<XboxGame> {
    let mut games = Vec::new();
    xbox_entries(None, |dir, app, entry, cover| {
        let display = entry
            .DisplayInfo()
            .and_then(|i| i.DisplayName())
            .ok()
            .map(|name| name.to_string_lossy());
        if let Some(title) = xbox_title(&app, display) {
            games.push(XboxGame {
                dir,
                app,
                title,
                cover,
            });
        }
        false
    });
    games
}

fn add_xbox(r: &mut Report, games: Vec<XboxGame>, sizes: &mut SizeBudget) {
    let mut seen = HashSet::new();
    for XboxGame {
        dir,
        app,
        title,
        cover,
    } in games
    {
        let target = Target::Xbox(app.clone());
        if title.trim().is_empty()
            || r.prefs
                .ignored_installs
                .iter()
                .any(|t| matches!(t, Target::Xbox(id) if app.eq_ignore_ascii_case(id)))
            || !seen.insert(app.to_ascii_lowercase())
        {
            continue;
        }
        if let Some(exe) = xbox_executable(&dir, &app) {
            r.xbox_executables.insert(target.clone(), exe);
        }
        let id = index(&mut r.games, 0, &title, Store::Local, format!("xbox:{app}"));
        if r.games[id].key == "custom" && cover.is_some() {
            r.games[id].key = art::register(format!("xbox-{app}"), [cover, None, None]);
        }
        attach(
            &mut r.games[id],
            Launch {
                target,
                bytes: if local_dir(&dir) {
                    sizes.measure(&dir).unwrap_or_default()
                } else {
                    0
                },
                dir,
            },
        );
    }
}

pub(super) struct XboxScan(std::thread::JoinHandle<Vec<XboxGame>>);

// Only plain game metadata crosses the WinRT worker boundary. Start this
// once the active profile has opted in, before reading Steam and Epic.
pub(super) fn prepare(paths: &Sources, prefs: &Prefs) -> Option<XboxScan> {
    if paths.roots.is_empty() || prefs.disable_discovery {
        return None;
    }
    std::thread::Builder::new()
        .name("library-xbox".into())
        .spawn(xbox_games)
        .ok()
        .map(XboxScan)
}

pub(super) fn load(
    r: &mut Report,
    paths: &Sources,
    licenses: Option<&crate::accounts::epic::Library>,
    xbox: Option<XboxScan>,
) {
    let roots = &paths.roots;
    let mut sizes = SizeBudget::new();
    if roots.is_empty() {
        add_folders(r, &[], Vec::new(), &mut sizes);
        epic::recover(r, licenses, paths, &mut sizes);
        return;
    }
    let mut dirs = roots.to_vec();
    // Keep platform subfolders out of roots(), also used by the disk picker.
    for drive in roots
        .iter()
        .filter(|p| p.ends_with("Games"))
        .filter_map(|p| p.parent())
        .filter(|drive| drive.parent().is_none())
    {
        for folder in [
            r"Program Files (x86)\GOG Galaxy\Games",
            r"Program Files\GOG Galaxy\Games",
            r"Program Files (x86)\Ubisoft\Ubisoft Game Launcher\games",
            r"Program Files\Ubisoft\Ubisoft Game Launcher\games",
        ] {
            dirs.push(drive.join(folder));
        }
    }
    add_folders(r, &dirs, registered_games(), &mut sizes);
    let games = xbox
        .and_then(|job| job.0.join().ok())
        .unwrap_or_else(xbox_games);
    add_xbox(r, games, &mut sizes);
    epic::recover(r, licenses, paths, &mut sizes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_search_folders_keep_independent_budgets_for_unique_games() {
        let standard = (0..=MAX_CANDIDATES).map(|i| PathBuf::from(format!("D:/Games/{i}")));
        let custom = (0..MAX_CANDIDATES)
            .map(|i| PathBuf::from(format!("d:/games/{i}")))
            .chain((0..=MAX_CANDIDATES).map(|i| PathBuf::from(format!("E:/Library/{i}"))));
        let games: Vec<_> = candidates(standard, custom, PathBuf::as_path).collect();
        assert_eq!(games.len(), MAX_CANDIDATES * 2);
        assert_eq!(games[0], Path::new("D:/Games/0"));
        assert_eq!(games[MAX_CANDIDATES], Path::new("E:/Library/0"));
        assert!(games[MAX_CANDIDATES..]
            .iter()
            .all(|p| p.starts_with("E:/Library")));
    }

    #[test]
    fn xbox_resource_labels_keep_minecraft_separate_from_its_launcher() {
        let bedrock = "Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game";
        let launcher = "Microsoft.4297127D64EC6_8wekyb3d8bbwe!Minecraft";
        let mut r = Report::default();
        let games = [bedrock, launcher]
            .into_iter()
            .map(|id| XboxGame {
                dir: PathBuf::new(),
                app: id.to_owned(),
                title: xbox_title(id, Some("ms-resource:DisplayName".into())).unwrap(),
                cover: None,
            })
            .collect();
        add_xbox(&mut r, games, &mut SizeBudget::new());
        assert_eq!(r.games.len(), 2);
        assert_eq!(r.games[0].title, "Minecraft for Windows");
        assert_eq!(r.games[1].title, "Minecraft Launcher");
        assert_eq!(
            xbox_title(launcher, None).as_deref(),
            Some("Minecraft Launcher")
        );
        assert_eq!(xbox_title("other!App", Some("  ".into())), None);
        assert_eq!(
            xbox_title("other!App", Some("  Игра ".into())).as_deref(),
            Some("Игра")
        );
    }

    #[test]
    fn local_unity_title_changes_only_the_display_of_a_discovered_executable() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Demo-2.0");
        fs::create_dir_all(dir.join("Demo_Data")).unwrap();
        let path = dir.join("Demo.exe");
        fs::write(&path, b"fixture").unwrap();
        fs::write(dir.join("UnityPlayer.dll"), b"fixture").unwrap();
        fs::write(
            dir.join("Demo_Data/app.info"),
            b"Publisher\nDemo Adventure\n",
        )
        .unwrap();
        let mut report = Report::default();
        add_folders(
            &mut report,
            &[root.path().into()],
            Vec::new(),
            &mut SizeBudget::new(),
        );
        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].title, "Demo Adventure");
        assert_eq!(report.games[0].uid, format!("file:{}", path.display()));
        let mut custom = Report::default();
        add_file(&mut custom.games, "My demo", path);
        add_folders(
            &mut custom,
            &[root.path().into()],
            Vec::new(),
            &mut SizeBudget::new(),
        );
        assert_eq!(custom.games.len(), 1);
        assert_eq!(custom.games[0].title, "My demo");
    }

    #[test]
    fn xbox_results_keep_other_sources_and_respect_ignored_packages() {
        let temp = tempfile::tempdir().unwrap();
        let local = temp.path().join("Sample.exe");
        fs::write(&local, b"local").unwrap();
        let dir = temp.path().join("Xbox");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("game.bin"), b"fixture").unwrap();
        let mut r = Report::default();
        let i = add_file(&mut r.games, "Sample", local.clone());
        r.prefs
            .ignored_installs
            .push(Target::Xbox("Ignored".into()));
        let games = [
            ("Ignored", "Other"),
            ("Empty", " "),
            ("ID", "Sample"),
            ("ID", "Sample"),
        ]
        .into_iter()
        .map(|(app, title)| XboxGame {
            dir: dir.clone(),
            app: app.into(),
            title: title.into(),
            cover: None,
        })
        .collect();
        add_xbox(&mut r, games, &mut SizeBudget::new());
        assert_eq!(r.games.len(), 1);
        let sources = &r.games[i].sources;
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].target, Target::Xbox("ID".into()));
        assert_eq!(sources[0].bytes, 7);
        assert_eq!(sources[1].target, Target::File(local));
    }

    #[test]
    fn xbox_recognizes_gdk_and_legacy_uwp_game_packages_only() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let services = root.join("xboxservices.config");
        fs::write(root.join("AppxManifest.xml"), "<Package/>").unwrap();
        assert!(!xbox_game_package(root));
        let valid = serde_json::json!({
            "TitleId": 12345678,
            "PrimaryServiceConfigId": "12345678-abcd-4321-9876-1234567890AB",
        });
        fs::write(&services, format!("\u{feff}{valid}")).unwrap();
        assert!(xbox_game_package(root));
        for (field, value) in [
            ("TitleId", serde_json::json!(0)),
            ("TitleId", serde_json::json!(4294967296u64)),
            ("TitleId", serde_json::json!("game.exe")),
            ("PrimaryServiceConfigId", serde_json::Value::Null),
            ("PrimaryServiceConfigId", serde_json::json!("invalid")),
            (
                "PrimaryServiceConfigId",
                serde_json::json!("00000000-0000-0000-0000-000000000000"),
            ),
        ] {
            let mut bad = valid.clone();
            bad[field] = value;
            fs::write(&services, bad.to_string()).unwrap();
            assert!(!xbox_game_package(root));
        }
        fs::write(&services, format!("{valid}{}", " ".repeat(64 * 1024))).unwrap();
        assert!(!xbox_game_package(root));
        fs::write(&services, "{").unwrap();
        assert!(!xbox_game_package(root));
        fs::write(root.join("MicrosoftGame.config"), "<Game/>").unwrap();
        assert!(xbox_game_package(root));
    }

    #[test]
    fn shared_library_scans_only_known_containers_and_exact_game_aliases() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Games");
        let alan = "GOG/Алан Уэйк II/Win64/AlanWake2.exe";
        let other = "ea games/Sample/bin/x86/Sample.exe";
        for path in [
            alan,
            other,
            "GOG/Алан Уэйк II/Win64/AlanWake.exe",
            "GOG/Алан Уэйк II/Win64/AlanWake2Launcher.exe",
            "Ubisoft/Alias/Win32/Another.exe",
            "GOG Games/Alan Wake 3/AlanWake2.exe",
            "GOG/GOG Games/Deep/Deep.exe",
            "Unrelated/Example/Example.exe",
        ] {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"fixture").unwrap();
        }
        let mut r = Report {
            games: catalog(),
            ..Default::default()
        };
        add_folders(
            &mut r,
            std::slice::from_ref(&root),
            Vec::new(),
            &mut SizeBudget::new(),
        );
        let installed: Vec<_> = r.games.iter().filter(|g| g.owned).collect();
        assert_eq!(installed.len(), 2);
        assert!(installed
            .iter()
            .any(|g| g.key == "aw2" && g.sources[0].target == Target::File(root.join(alan))));
        assert!(installed
            .iter()
            .any(|g| g.title == "Sample" && g.sources[0].target == Target::File(root.join(other))));
    }

    #[test]
    fn loose_shortcut_does_not_hide_siblings_or_displace_manual_source_size() {
        let t = tempfile::tempdir().unwrap();
        let loose = t.path().join("Loose.exe");
        fs::write(&loose, b"x").unwrap();
        let cd = t.path().join("Disc");
        let gog = t.path().join("Digital");
        for dir in [&cd, &gog] {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("Sample.exe"), b"bin").unwrap();
        }
        fs::write(cd.join("files.dat"), b"ten").unwrap();
        fs::write(gog.join("files.dat"), b"five!").unwrap();
        let mut r = Report::default();
        add_file(&mut r.games, "Loose", loose);
        let id = add_file(&mut r.games, "Sample", cd.join("Sample.exe"));
        let registered = [gog.clone(), cd.clone()].map(|root| Registration {
            root,
            title: "Sample".into(),
            exe: "Sample.exe".into(),
        });
        add_folders(
            &mut r,
            &[t.path().into()],
            registered.into(),
            &mut SizeBudget::new(),
        );
        let sources = &r.games[id].sources;
        assert_eq!(r.games.len(), 2);
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].target, Target::File(gog.join("Sample.exe")));
        assert_eq!(sources[0].bytes, 8);
        assert_eq!(sources[1].target, Target::File(cd.join("Sample.exe")));
        assert_eq!(sources[1].bytes, 6);
    }

    #[test]
    fn root_scan_keeps_nested_candidates_and_refuses_equal_matches() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Sample");
        let nested = root.join("bin/Win64/Sample.exe");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::write(&nested, b"nested").unwrap();
        fs::write(root.join("SampleLauncher.exe"), b"ignore").unwrap();
        assert_eq!(executable(&root).unwrap().1, nested);
        // Simulate a very large folder; no known subdirectory was returned
        // inside the enumeration budget, so explicit probes are required.
        assert_eq!(find_executable(&root, 0).unwrap().1, nested);
        let direct = root.join("Sample.EXE");
        fs::write(&direct, b"direct").unwrap();
        assert!(executable(&root).is_none());
        fs::create_dir(root.join("Sample_Data")).unwrap();
        fs::write(root.join("UnityPlayer.dll"), b"unity").unwrap();
        assert_eq!(executable(&root).unwrap().1, direct);
    }

    #[test]
    fn primary_file_must_belong_to_installed_game() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Sample");
        fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin/rpg.exe");
        fs::write(&exe, b"game").unwrap();
        fs::write(root.join("unins000.exe"), b"skip").unwrap();
        fs::write(t.path().join("outside.exe"), b"skip").unwrap();
        let file = root.join("goggame-42.info");
        fs::write(&file,br#"{"gameId":"42","name":"Example Game","playTasks":[{"isPrimary":true,"type":"URLTask","path":"https://example.com"},{"isPrimary":true,"type":"FileTask","path":"bin/rpg.exe"}]}"#).unwrap();
        assert_eq!(
            executable(&root).unwrap(),
            ("Example Game".into(), exe.clone())
        );
        for invalid in [
            "../outside.exe",
            r"bin\..\..\outside.exe",
            "unins000.exe",
            "https://example.com",
            "bin/rpg.exe /switch",
            r"\\host\share\game.exe",
            "file:malware.exe",
        ] {
            assert!(declared_exe(&root, invalid).is_none());
        }
        assert_eq!(declared_exe(&root, exe.to_str().unwrap()), Some(exe));
    }

    #[test]
    fn game_roots_are_measured_once_across_duplicate_sources() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Example");
        fs::create_dir_all(root.join("bin/x64")).unwrap();
        fs::create_dir_all(root.join("data")).unwrap();
        let exe = root.join("bin/x64/rpg.exe");
        fs::write(&exe, b"game").unwrap();
        fs::write(root.join("data/base.pak"), b"abcde").unwrap();
        let entry = Registration {
            root: root.clone(),
            title: "RPG".into(),
            exe: "bin/x64/rpg.exe".into(),
        };
        let mut report = Report::default();
        let mut sizes = SizeBudget::new();
        add_folders(&mut report, &[t.path().into()], vec![entry], &mut sizes);
        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].sources.len(), 1);
        assert_eq!(report.games[0].sources[0].target, Target::File(exe));
        assert_eq!(report.games[0].sources[0].bytes, 9);
        sizes.entries = 0;
        assert_eq!(sizes.measure(&root), Some(9));
        assert_eq!(sizes.measure(&root.join("data")), None);
    }

    #[test]
    fn unreal_project_subdirectory_does_not_override_an_existing_installation() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("My Title");
        let project = dir.join("Phoenix");
        fs::create_dir_all(project.join("Binaries/Win64")).unwrap();
        fs::create_dir_all(project.join("Content/Paks")).unwrap();
        let exe = project.join("Binaries/Win64/Phoenix-Win64-Shipping.exe");
        fs::write(&exe, b"game").unwrap();
        fs::write(
            project.join("Binaries/Win64/CrashReportClient.exe"),
            b"skip",
        )
        .unwrap();
        assert_eq!(executable(&dir), Some(("My Title".to_owned(), exe)));
        let mut report = Report::default();
        let id = index(
            &mut report.games,
            42,
            "My Title",
            Store::Steam,
            "steam:42".into(),
        );
        attach(
            &mut report.games[id],
            Launch {
                target: Target::Steam(42),
                dir,
                bytes: 19,
            },
        );
        add_folders(
            &mut report,
            &[t.path().into()],
            Vec::new(),
            &mut SizeBudget::new(),
        );
        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[id].sources.len(), 1);
        assert_eq!(report.games[id].sources[0].bytes, 19);
    }
    #[test]
    fn bounded_scan_respects_exclusions_and_existing_entries() {
        let base = tempfile::tempdir().unwrap();
        let roots = [base.path().to_path_buf()];
        for name in [
            "AlanWake2/AlanWake2.exe",
            "AlanWake2/uninstall.exe",
            "Setup/Setup.exe",
            "Other/Editor.exe",
            "Other/Unknown.exe",
            "Game-Win64/Demo.exe",
            "Game-Win64/UnityPlayer.dll",
        ] {
            let file = base.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"fixture").unwrap();
        }
        fs::create_dir(base.path().join("Game-Win64/Demo_Data")).unwrap();
        let mut r = Report {
            games: catalog(),
            ..Default::default()
        };
        add_folders(&mut r, &roots, Vec::new(), &mut SizeBudget::new());
        add_folders(&mut r, &roots, Vec::new(), &mut SizeBudget::new());
        assert_eq!(r.games.iter().filter(|g| g.owned).count(), 2);
        let g = r.games.iter().find(|g| g.key == "aw2").unwrap();
        assert_eq!(g.sources.len(), 1);
        let mut next = Report::default();
        next.prefs
            .ignored_installs
            .push(g.sources[0].target.clone());
        add_folders(&mut next, &roots, Vec::new(), &mut SizeBudget::new());
        assert_eq!(next.games.len(), 1);
        assert_eq!(next.games[0].title, "Demo");
    }
    #[test]
    #[ignore = "requires DASH_TEST_RUNNING_XBOX and one already running Xbox game"]
    fn running_xbox_matches_current_library() {
        let app = std::env::var("DASH_TEST_RUNNING_XBOX")
            .ok()
            .filter(|id| !id.is_empty())
            .expect("set DASH_TEST_RUNNING_XBOX to the registered game AUMID");
        let target = Target::Xbox(app);
        let mut report = Report {
            games: catalog(),
            ..Default::default()
        };
        let paths = Sources::detect();
        let xbox = prepare(&paths, &report.prefs);
        load(&mut report, &paths, None, xbox);

        let mut installs = report
            .games
            .iter()
            .flat_map(|game| game.sources.iter().map(move |source| (game, source)))
            .filter(|(_, source)| source.target == target);
        let (game, source) = installs.next().expect("Xbox game not detected");
        assert!(installs.next().is_none(), "duplicate Xbox installation");
        assert!(!game.uid.is_empty() && source.dir.is_absolute());
        assert!(
            report
                .xbox_executables
                .get(&target)
                .is_some_and(|exe| exe.starts_with(&source.dir) && exe.is_file()),
            "missing Xbox executable in the installation"
        );

        // Use the entire discovered library so competing sources still count.
        // Never print the package, paths or process details, even on failure.
        let index =
            crate::native::activity_index::Index::new(&report.games, &report.xbox_executables);
        let active = index.sample();
        assert!(active.len() == 1, "expected exactly one active game");
        assert!(
            active.iter().any(|entry| entry.matches(&game.uid, source)),
            "active game does not match the installed Xbox source"
        );
        println!("Xbox activity matched");
    }

    #[test]
    #[ignore = "read local game folders"]
    fn installed_games_without_shortcuts() {
        let mut report = Report {
            games: catalog(),
            ..Default::default()
        };
        let paths = Sources::detect();
        let xbox = prepare(&paths, &report.prefs);
        load(&mut report, &paths, None, xbox);
        println!(
            "Detected {} local installations",
            report.games.iter().filter(|g| g.owned).count()
        );
        let probe = |game: &Game| {
            assert!(game.available(Some(Store::Local), true));
            if std::env::var_os("DASH_TEST_LOCAL_ART").is_some() {
                let dimensions =
                    art::local_icons::probe_icon(game).expect("missing local game icon");
                println!("Local icon {}x{}", dimensions.0, dimensions.1);
            }
        };
        if let Ok(title) = std::env::var("DASH_EPIC_TITLE") {
            let dir = PathBuf::from(std::env::var_os("DASH_EPIC_DIR").unwrap());
            let artifact = std::env::var("DASH_EPIC_ARTIFACT").unwrap();
            let games = report
                .games
                .iter()
                .filter(|g| g.owned && g.matches_name(&title))
                .collect::<Vec<_>>();
            assert_eq!(games.len(), 1, "expected exactly one installed Epic copy");
            let game = games[0];
            assert_eq!(game.title, title);
            assert!(game.epic_licenses().next().is_none());
            assert!(game
                .sources
                .iter()
                .any(|s| s.dir == dir && s.target == Target::Epic(artifact.clone())));
            assert!(!game
                .sources
                .iter()
                .any(|s| matches!(s.target, Target::File(_))));
            println!(
                "Detected Epic installation {} without granting a licence",
                game.title
            );
        }
        if let Ok(wanted) = std::env::var("DASH_TEST_LOCAL_GAME") {
            let game = report
                .games
                .iter()
                .find(|g| g.matches_name(&wanted) && g.available(Some(Store::Local), true))
                .expect("local game not detected");
            probe(game);
        }
        if let Ok(apps) = std::env::var("DASH_TEST_XBOX_APP") {
            let mut uids = HashSet::new();
            for app in apps.split(';') {
                let target = Target::Xbox(app.to_owned());
                let found: Vec<_> = report
                    .games
                    .iter()
                    .filter(|g| g.sources.iter().any(|s| s.target == target))
                    .collect();
                assert_eq!(found.len(), 1, "expected exactly one card per Xbox game");
                assert!(uids.insert(found[0].uid.clone()));
                assert!(!found[0].title.is_empty());
                if std::env::var_os("DASH_TEST_XBOX_EXE").is_some() {
                    let exe = report
                        .xbox_executables
                        .get(&target)
                        .expect("package executable");
                    assert!(exe.is_absolute() && exe.is_file());
                    println!(
                        "Xbox executable {}",
                        exe.file_name().unwrap().to_string_lossy()
                    );
                }
                probe(found[0]);
            }
        }
    }
}
