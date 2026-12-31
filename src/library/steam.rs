use super::*;
use std::collections::{BTreeSet, HashSet};
mod folders;
pub(super) use folders::{libraries, manifest, manifests};
const BASE: u64 = 76561197960265728;
pub(crate) const COMMON_REDISTRIBUTABLES: u32 = 228980;

// Valve's text files have one key per line. Only retain the whitelisted statistics below.
pub(super) fn visit<'a>(source: &'a str, mut field: impl FnMut(&[&str], &str, &'a str)) {
    let mut stack = vec![];
    let mut pending = "";
    for line in source.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.starts_with('{') {
            stack.push(pending);
            continue;
        }
        if line.starts_with('}') {
            stack.pop();
            continue;
        }
        let Some(line) = line.strip_prefix('"') else {
            continue;
        };
        let Some((key, rest)) = line.split_once('"') else {
            continue;
        };
        if let Some(value) = rest
            .trim()
            .strip_prefix('"')
            .and_then(|v| v.rsplit_once('"'))
        {
            field(&stack, key, value.0)
        } else {
            pending = key;
        }
    }
}

// Keep the identity check shared between the startup scan, build detection
// and the worker's preflight. A move can leave another copy in common/.
#[derive(Default)]
struct CopyFields<'a> {
    app: Option<&'a str>,
    folder: Option<&'a str>,
    flags: Option<&'a str>,
    build: Option<&'a str>,
    mounted: Option<&'a str>,
    requested: Option<&'a str>,
    duplicate: bool,
    duplicate_language: bool,
}

impl<'a> CopyFields<'a> {
    fn declared_dir(&self, root: &Path) -> Option<PathBuf> {
        let name = self.folder?;
        if name.is_empty() || name.contains(['\\', '/', ':']) || matches!(name, "." | "..") {
            return None;
        }
        Some(root.join("steamapps/common").join(name))
    }

    fn observe(&mut self, stack: &[&str], key: &str, value: &'a str) {
        let Some((root, parents)) = stack.split_first() else {
            return;
        };
        if !root.eq_ignore_ascii_case("AppState") {
            return;
        }
        if let [section] = parents {
            if !key.eq_ignore_ascii_case("language") {
                return;
            }
            let field = if section.eq_ignore_ascii_case("MountedConfig") {
                &mut self.mounted
            } else if section.eq_ignore_ascii_case("UserConfig") {
                &mut self.requested
            } else {
                return;
            };
            self.duplicate_language |= field.replace(value).is_some();
        } else if parents.is_empty() {
            let field = if key.eq_ignore_ascii_case("appid") {
                &mut self.app
            } else if key.eq_ignore_ascii_case("installdir") {
                &mut self.folder
            } else if key.eq_ignore_ascii_case("StateFlags") {
                &mut self.flags
            } else if key.eq_ignore_ascii_case("buildid") {
                &mut self.build
            } else {
                return;
            };
            self.duplicate |= field.replace(value).is_some();
        }
    }

    fn candidate(&self, root: &Path, id: u32) -> Option<ManifestCopy> {
        if self.duplicate || self.app?.parse::<u32>().ok()? != id {
            return None;
        }
        let flags = self.flags?.parse::<u32>().ok()?;
        let directory = if flags & 4 != 0 && self.folder.is_some() {
            Some(self.declared_dir(root)?)
        } else {
            None
        };
        Some(ManifestCopy {
            directory,
            flags,
            has_build: self
                .build
                .is_some_and(|s| s.parse::<u64>().is_ok_and(|n| n > 0)),
        })
    }

    fn checked(self, dir: &Path, id: u32) -> Option<(&'a str, Option<&'static str>)> {
        let build = self.build?;
        if self.duplicate
            || id == 0
            || self.app?.parse::<u32>().ok()? != id
            || !self
                .folder?
                .eq_ignore_ascii_case(dir.file_name()?.to_str()?)
            || self.flags?.parse::<u32>().ok()? & 4 == 0
            || build.parse::<u64>().ok()? == 0
        {
            return None;
        }
        // A pending user choice may not be installed yet. Preserve mounted
        // files first, using UserConfig for manifests that omit MountedConfig.
        let language = if self.duplicate_language {
            None
        } else {
            [self.mounted, self.requested]
                .into_iter()
                .flatten()
                .find_map(crate::install::language::manifest_language)
        };
        Some((build, language))
    }
}

pub(super) fn installed_metadata(dir: &Path, id: u32) -> Option<(String, Option<&'static str>)> {
    let common = dir.parent()?;
    if id == 0
        || !common.file_name()?.to_str()?.eq_ignore_ascii_case("common")
        || !crate::install::is_local_folder(dir)
    {
        return None;
    }
    let path = common.parent()?.join(format!("appmanifest_{id}.acf"));
    let text = manifest(&path)?;
    let mut fields = CopyFields::default();
    visit(&text, |s, k, v| fields.observe(s, k, v));
    fields
        .checked(dir, id)
        .map(|(build, language)| (build.to_owned(), language))
}

#[derive(Default)]
struct AppInfo {
    names: HashMap<u32, String>,
    tags: HashMap<u32, Vec<u32>>,
}

impl AppInfo {
    // Dictionaries are per shard. Find each record boundary once, so neither
    // names nor tag lists can come from the following app.
    fn parse(&mut self, b: &[u8]) {
        let header = b"appinfo\0appid\0common\0";
        let mut name_key = None;
        let mut tag = None;
        if let Some(dict) = b.windows(header.len()).position(|r| r == header) {
            for (i, key) in b[dict..].split(|c| *c == 0).take(12000).enumerate() {
                match key {
                    b"name" if name_key.is_none() => name_key = Some(i as u32),
                    b"store_tags" if tag.is_none() => {
                        let mut marker = [0u8; 5];
                        marker[1..].copy_from_slice(&(i as u32).to_le_bytes());
                        tag = Some(marker);
                    }
                    _ => {}
                }
                if name_key.is_some() && tag.is_some() {
                    break;
                }
            }
        }
        let name_key = name_key.unwrap_or(3);
        let starts = b.windows(14).enumerate().filter_map(|(off, r)| {
            (r.starts_with(&[2, 1, 0, 0, 0]) && r[9..] == [0, 2, 0, 0, 0]).then_some(off)
        });
        let mut previous = None;
        for end in starts.chain(std::iter::once(b.len())) {
            let Some(start) = previous.replace(end) else {
                continue;
            };
            let data = &b[start..end];
            if data.len() < 14 {
                continue;
            }
            let id = u32::from_le_bytes(data[5..9].try_into().unwrap());
            if let Some(name) = Self::game_name(data, name_key) {
                self.names.insert(id, name.to_owned());
            }
            let Some(pos) = tag.and_then(|key| data.windows(5).position(|s| s == key)) else {
                continue;
            };
            let list: Vec<_> = data[pos + 5..]
                .chunks_exact(9)
                .take(24)
                .take_while(|r| r[0] == 2)
                .map(|r| u32::from_le_bytes(r[5..9].try_into().unwrap()))
                .filter(|v| *v > 0)
                .collect();
            if !list.is_empty() {
                self.tags.insert(id, list);
            }
        }
    }

    fn game_name(data: &[u8], key: u32) -> Option<&str> {
        if data.get(14) != Some(&1) || data.get(15..19)? != key.to_le_bytes() {
            return None;
        }
        let end = data[19..].iter().take(256).position(|v| *v == 0)?;
        let after = &data[20 + end..];
        let common = &after[..after.len().min(160)];
        if !common
            .windows(6)
            .any(|s| s == b"\0Game\0" || s == b"\0Demo\0")
        {
            return None;
        }
        std::str::from_utf8(&data[19..19 + end]).ok()
    }
}

// One process-local snapshot of public titles and tags. Never retain profile
// data or infer licenses here. Account updates often rescan the same shards.
type Shards = Vec<(PathBuf, u64, SystemTime)>;
type AppInfoCache = std::sync::Mutex<Option<(Shards, std::sync::Arc<AppInfo>)>>;

fn appinfo_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    files(&root.join("appcache/appinfo")).filter(|f| f.extension().is_some_and(|s| s == "vdf"))
}

fn app_info(root: &Path, cache: &AppInfoCache) -> std::sync::Arc<AppInfo> {
    let mut shards: Shards = appinfo_files(root)
        .filter_map(|path| {
            let meta = path.metadata().ok()?;
            Some((path, meta.len(), meta.modified().ok()?))
        })
        .collect();
    shards.sort_unstable();
    if let Some((_, info)) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(files, _)| files == &shards)
    {
        return info.clone();
    }
    let mut info = AppInfo::default();
    let mut stable = true;
    for (path, len, modified) in &shards {
        let Ok(b) = fs::read(path) else {
            stable = false;
            continue;
        };
        stable &= b.len() as u64 == *len
            && path.metadata().and_then(|m| m.modified()).ok() == Some(*modified);
        if b.starts_with(&[42, 68, 86, 7]) {
            info.parse(&b);
        }
    }
    let info = std::sync::Arc::new(info);
    if stable && info.names.len() + info.tags.len() <= 200_000 {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((shards, info.clone()));
    }
    info
}

fn local_art(folder: &Path) -> [Option<PathBuf>; 3] {
    let mut pics: [Option<PathBuf>; 3] = Default::default();
    let mut scores = [0; 3];
    let mut consider = |path: PathBuf| {
        let Some(file) = path.file_name().and_then(|s| s.to_str()) else {
            return;
        };
        let Some((stem, "jpg" | "png" | "jpeg" | "webp" | "avif")) = file.rsplit_once('.') else {
            return;
        };
        let mut stem = stem;
        let mut score = 1;
        for _ in 0..2 {
            if let Some(s) = stem.strip_suffix("_2x") {
                score |= 8;
                stem = s;
            } else if let Some(s) = stem.strip_suffix("_russian") {
                score |= 4;
                stem = s;
            } else if let Some(s) = stem.strip_suffix("_english") {
                score |= 2;
                stem = s;
            }
        }
        let slot = match stem {
            "library_capsule" | "library_600x900" => 0,
            "library_hero" => 1,
            "logo" | "library_logo" => 2,
            _ => return,
        };
        if score > scores[slot] {
            scores[slot] = score;
            pics[slot] = Some(path);
        }
    };
    // Both layouts are in use. Inspect direct files and one level of
    // content-hash directories without trying to open each JPEG as a folder.
    for entry in entries(folder) {
        match entry.file_type() {
            Ok(t) if t.is_dir() => files(&entry.path()).for_each(&mut consider),
            Ok(t) if t.is_file() => consider(entry.path()),
            _ => {}
        }
    }
    pics
}

pub(super) fn artwork(root: &Path, id: u32, g: &mut Game) {
    if g.key != "custom" {
        return;
    }
    let folder = root.join("appcache/librarycache").join(id.to_string());
    let pics = local_art(&folder);
    g.key = art::register(format!("steam-{id}"), pics);
}

#[test]
fn local_art_prefers_large_steam_files_in_both_layouts() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path();
    fs::create_dir(folder.join("hash")).unwrap();
    for name in [
        "library_hero.jpg",
        "hash/library_hero_2x.jpg",
        "hash/logo.png",
        "library_capsule_russian_2x.jpg",
        "hash/library_capsule.jpg",
    ] {
        fs::write(folder.join(name), []).unwrap();
    }
    assert_eq!(
        local_art(folder),
        [
            Some(folder.join("library_capsule_russian_2x.jpg")),
            Some(folder.join("hash/library_hero_2x.jpg")),
            Some(folder.join("hash/logo.png")),
        ]
    );
}

fn badges(user: &Path, root: &Path, id: u32, g: &mut Game) {
    let rows = json(&user.join(format!("config/librarycache/{id}.json")));
    let Some(ach) = rows
        .as_array()
        .and_then(|a| a.iter().find(|row| row[0] == "achievements"))
        .map(|v| &v[1]["data"])
    else {
        return;
    };
    let total = ach["nTotal"].as_u64().unwrap_or_default();
    if total == 0 {
        return;
    }
    g.trophies = Some((
        ach["nAchieved"].as_u64().unwrap_or_default() as u32,
        total as u32,
    ));
    let folder = root.join("appcache/achievementscache").join(id.to_string());
    for name in ["vecHighlight", "vecUnachieved", "vecAchievedHidden"] {
        for award in ach[name].as_array().into_iter().flatten().take(10) {
            let earned = award["bAchieved"].as_bool().unwrap_or(false);
            if !earned && (award["bHidden"] == true || award["bHidden"] == 1) {
                g.awards.push(Award {
                    name: "Скрытое достижение".into(),
                    description: String::new(),
                    remote: None,
                    image: None,
                    earned: false,
                    percent: None,
                });
                continue;
            }
            let label = text(&award["strName"]);
            if label.is_empty() || g.awards.iter().any(|a| a.name == label) {
                continue;
            }
            let key = text(&award["strImage"])
                .rsplit('/')
                .next()
                .unwrap_or("")
                .split('.')
                .next()
                .unwrap_or("");
            let path = folder.join(key);
            let remote = if key.len() == 40 && key.bytes().all(|c| c.is_ascii_hexdigit()) {
                Some(format!("https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/{id}/{key}.jpg"))
            } else {
                None
            };
            g.awards.push(Award {
                percent: award["flAchieved"]
                    .as_f64()
                    .filter(|v| (0.0..=100.0).contains(v)),
                name: label.into(),
                description: text(&award["strDescription"]).into(),
                image: (remote.is_some() && path.is_file()).then_some(path),
                remote,
                earned,
            });
        }
    }
}
// Only touch the games selected by this scan. Split once for larger
// libraries, after edition matching, to keep ordering deterministic.
fn read_media(root: &Path, user: Option<&Path>, games: &mut [&mut Game]) {
    let read = |rows: &mut [&mut Game]| {
        for g in rows {
            artwork(root, g.steam, g);
            if let Some(user) = user {
                badges(user, root, g.steam, g);
            }
        }
    };
    if games.len() < 24 {
        return read(games);
    }
    let (a, b) = games.split_at_mut(games.len() / 2);
    let started = std::thread::scope(|scope| {
        let started = std::thread::Builder::new()
            .name("steam-local-media".into())
            .spawn_scoped(scope, || read(a))
            .is_ok();
        read(b);
        started
    });
    if !started {
        read(a);
    }
}

#[derive(Default)]
struct Activity {
    time: u32,
    recent: u32,
    last: u64,
}

fn account_id(user: &Path) -> u32 {
    user.file_name()
        .and_then(|n| n.to_str()?.parse::<u32>().ok())
        .unwrap_or_default()
}

pub(super) fn profile_id(user: &Path) -> u64 {
    match account_id(user) {
        0 => 0,
        id => BASE + u64::from(id),
    }
}

pub(super) fn profile(root: &Path, active: u32) -> PathBuf {
    let users = root.join("userdata");
    let dir = users.join(active.to_string());
    if active != 0 && dir.is_dir() {
        dir
    } else {
        latest(
            files(&users)
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str()?.parse::<u32>().ok())
                        .is_some()
                })
                .map(|p| p.join("config/localconfig.vdf")),
        )
        .and_then(|p| Some(p.parent()?.parent()?.to_owned()))
        .unwrap_or(users.join("0"))
    }
}
// An incomplete transfer can exist before common/<game> is created. For
// installed copies keep the expected directory so each poll can revalidate it.
#[derive(Default)]
pub(super) struct ManifestCopy {
    pub(super) directory: Option<PathBuf>,
    flags: u32,
    has_build: bool,
}

impl ManifestCopy {
    pub(super) fn pending_update(&self) -> bool {
        self.flags & 6 == 6
    }

    fn active(&self) -> bool {
        const RUNNING: u32 = 8192;
        const PAUSED: u32 = 512;
        const UPDATING: u32 = 1024 | 65536 | 131072 | 262144 | 524288;
        self.flags & RUNNING != 0 && self.directory.is_some()
            || self.flags & PAUSED == 0 && self.flags & UPDATING != 0
    }

    // A tie-breaker for duplicate manifests only. These hints never certify
    // ownership, a launch entry or the integrity of any installed file.
    pub(super) fn preferred_to(&self, first: &Self, live: impl FnOnce() -> bool) -> bool {
        // A closed client leaves its running flags in the ACF. A real
        // download may still be creating the game directory.
        if self.active() != first.active() && live() {
            return self.active();
        }
        match (&self.directory, &first.directory) {
            (Some(dir), Some(old)) => {
                // Probe one entry only, after both paths passed is_local_folder.
                // Never cache emptiness across snapshots of an unchanged ACF.
                let populated = |path: &Path| {
                    fs::read_dir(path).is_ok_and(|mut it| matches!(it.next(), Some(Ok(_))))
                };
                (populated(dir), self.has_build) > (populated(old), first.has_build)
            }
            (Some(_), None) => true,
            _ => false,
        }
    }
}

pub(super) fn tracked_manifest(root: &Path, id: u32, text: &str) -> Option<ManifestCopy> {
    let mut fields = CopyFields::default();
    let mut name = "";
    visit(text, |stack, k, v| {
        fields.observe(stack, k, v);
        if stack.len() == 1 && stack[0].eq_ignore_ascii_case("AppState") && k == "name" {
            name = v;
        }
    });
    if name.is_empty() {
        return None;
    }
    fields.candidate(root, id)
}
// A diagnostic can inspect the local client. A DASH scan and its change
// watcher must both follow the selected owner, even after Steam switches users.
fn scoped_profile(root: &Path, active: u32, profile_scope: Option<u64>) -> Option<PathBuf> {
    match profile_scope {
        None => Some(profile(root, active)),
        Some(id) => id
            .checked_sub(BASE)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n != 0)
            .map(|n| root.join("userdata").join(n.to_string()))
            .filter(|p| crate::install::is_local_folder(p)),
    }
}

pub(super) fn sources(source: &Sources, watch: &mut Vec<PathBuf>, profile_scope: Option<u64>) {
    let root = &source.steam;
    if let Some(user) = scoped_profile(root, source.active, profile_scope) {
        let id = profile_id(&user);
        if id != 0 {
            watch.push(Region::market_path(id));
        }
        watch.push(user.join("config/localconfig.vdf"));
        for suffix in ["modified.json", "json"] {
            watch.push(user.join(format!(
                "config/cloudstorage/cloud-storage-namespace-1.{suffix}"
            )));
        }
    }
    watch.push(root.join("steamapps/libraryfolders.vdf"));
    watch.push(root.join("config/libraryfolders.vdf"));
    watch.extend(appinfo_files(root));
    for lib in libraries(source) {
        watch.push(lib.join("steamapps/common"));
        watch.extend(manifests(&lib).map(|(_, path)| path));
    }
}
fn collection_ids(value: &Value) -> impl Iterator<Item = u32> + '_ {
    value.as_array().into_iter().flatten().filter_map(|v| {
        v.as_u64()
            .and_then(|i| u32::try_from(i).ok())
            .or_else(|| v.as_str()?.parse().ok())
    })
}
pub(super) fn load(
    r: &mut Report,
    root: &Path,
    active: u32,
    libs: &[PathBuf],
    history: Option<&Path>,
    profile_scope: Option<u64>,
) {
    let user = scoped_profile(root, active, profile_scope);
    let mut installed = HashMap::new();
    // At most one client check, only for duplicates with different activity.
    let client = std::cell::OnceCell::new();
    let live = || {
        *client.get_or_init(|| {
            !cfg!(any(test, feature = "previews")) && native::steam_client::downloads_may_run(root)
        })
    };
    static INFO: AppInfoCache = std::sync::Mutex::new(None);
    let info = app_info(root, &INFO);
    let mut names = HashMap::new();
    let mut verified = Vec::new();
    let mut ids = BTreeSet::new();
    for lib in libs {
        // Remember each library with a valid copy, including secondaries.
        let mut need_valid_copy = history.is_some();
        for (id, file) in manifests(lib) {
            if !is_steam_game_id(id) {
                continue;
            }
            let (mut title, mut bytes, mut played) = (String::new(), 0, 0);
            let Some(text) = manifest(&file) else {
                continue;
            };
            let mut fields = CopyFields::default();
            visit(&text, |stack, k, v| {
                fields.observe(stack, k, v);
                if stack.len() == 1 && stack[0].eq_ignore_ascii_case("AppState") {
                    match k {
                        "name" => title = v.into(),
                        "SizeOnDisk" => bytes = v.parse().unwrap_or_default(),
                        "LastPlayed" => played = v.parse::<u64>().unwrap_or_default(),
                        _ => {}
                    }
                }
            });
            let Some(copy) = fields.candidate(lib, id) else {
                continue;
            };
            let Some(folder) = copy
                .directory
                .as_ref()
                .filter(|dir| !title.is_empty() && crate::install::is_local_folder(dir))
            else {
                continue;
            };
            if need_valid_copy {
                verified.push(lib.as_path());
                need_valid_copy = false;
            }
            if installed
                .get(&id)
                .is_some_and(|(first, _, _, _)| !copy.preferred_to(first, live))
            {
                continue;
            }
            names.insert(id, title);
            ids.insert(id);
            let language = fields
                .checked(folder, id)
                .and_then(|(_, code)| code)
                .map(|code| {
                    std::sync::Arc::new(SteamCopyLanguage {
                        app: id,
                        dir: folder.clone(),
                        code,
                    })
                });
            installed.insert(id, (copy, bytes, played, language));
        }
    }
    if let Some(path) = history {
        folders::remember(path, &verified);
    }
    let name_for = |id: &u32| names.get(id).or_else(|| info.names.get(id));
    r.user = user.as_deref().map(profile_id).unwrap_or_default();
    let mut activity = HashMap::<u32, Activity>::new();
    let mut contacts = HashMap::<u32, (String, String)>::new();
    let config = user
        .as_ref()
        .map(|u| read(&u.join("config/localconfig.vdf")))
        .unwrap_or_default();
    visit(&config, |s, k, v| {
        let s = if s
            .first()
            .is_some_and(|k| k.eq_ignore_ascii_case("UserLocalConfigStore"))
        {
            &s[1..]
        } else {
            s
        };
        if (s.is_empty()
            && (k.eq_ignore_ascii_case("StoreCountryCode")
                || k.eq_ignore_ascii_case("WalletCountry")))
            || (s.len() == 1
                && s[0].eq_ignore_ascii_case("FamilyGroup")
                && k.eq_ignore_ascii_case("country")
                && r.region.steam.is_none())
        {
            if let Some(country) = Country::parse(v) {
                r.region.steam = Some(country);
            }
        }
        if s.len() == 5 && s[3].eq_ignore_ascii_case("apps") && s[2].eq_ignore_ascii_case("Steam") {
            let Ok(id) = s[4].parse() else { return };
            let a = activity.entry(id).or_default();
            match k {
                "Playtime" => a.time = v.parse().unwrap_or(0),
                "Playtime2wks" => a.recent = v.parse().unwrap_or(0),
                "LastPlayed" => a.last = v.parse().unwrap_or(0),
                _ => {}
            }
            if a.time > 0 || a.last > 0 {
                ids.insert(id);
            }
        } else if s == ["friends"] && k == "PersonaName" {
            r.name = v.to_owned();
        } else if s.len() == 2 && s[0] == "friends" {
            if let Ok(n) = s[1].parse::<u32>() {
                // Authenticated scans replace local contacts with live data.
                // Keep the owner's portrait without probing every friend's files.
                if profile_scope.is_some() && BASE + n as u64 != r.user {
                    return;
                }
                let c = contacts.entry(n).or_default();
                if k == "name" {
                    c.0 = v.into()
                } else if k == "avatar" {
                    c.1 = v.into()
                }
            }
        }
    });
    let cached_avatar = |hash: &str| {
        if hash.len() != 40 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        ["_full", "_medium", ""]
            .into_iter()
            .flat_map(|size| {
                let cache = root.join("appcache/avatarcache");
                let file = format!("{hash}{size}.jpg");
                [cache.join(&hash[..2]).join(&file), cache.join(file)]
            })
            .find(|path| path.is_file())
    };
    if let Some((name, hash)) = user
        .as_deref()
        .and_then(|u| contacts.remove(&account_id(u)))
    {
        if r.name.trim().is_empty() {
            r.name = name;
        }
        r.avatar = cached_avatar(&hash);
    }
    for (n, (name, avatar)) in contacts {
        if name.is_empty() {
            continue;
        }
        let face = cached_avatar(&avatar)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        r.contacts.push(Contact {
            last_played: Default::default(),
            played: Default::default(),
            id: BASE + n as u64,
            name,
            avatar: face,
            app: 0,
            game: String::new(),
            availability: Availability::Unknown,
            detail: String::new(),
            linked_steam: None,
            photo_url: if avatar.len() == 40
                && avatar.bytes().all(|c| c.is_ascii_hexdigit())
                && avatar.bytes().any(|c| c != b'0')
            {
                format!("https://avatars.fastly.steamstatic.com/{avatar}_medium.jpg")
            } else {
                String::new()
            },
            minutes: 0,
            store: Store::Steam,
        });
    }
    r.contacts.sort_by_cached_key(|f| f.name.to_lowercase());
    let mut collections = vec![];
    let mut seen = HashSet::new();
    // modified.json is a delta. A missing or unreadable base must not
    // look like an authoritative request to erase all imported shelves.
    let mut complete = user.is_some();
    for suffix in ["modified.json", "json"] {
        let Some(user) = user.as_deref() else { break };
        let path = user.join(format!("config/cloudstorage/cloud-storage-namespace-1.{suffix}"));
        let col = json(&path);
        let Some(rows) = col.as_array() else {
            complete &= suffix == "modified.json" && matches!(path.try_exists(), Ok(false));
            continue;
        };
        for row in rows {
            let key = text(&row[0]);
            if !key.starts_with("user-collections.") || !seen.insert(key.to_owned()) {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(text(&row[1]["value"])) else {
                if row[1].get("value").is_some() {
                    complete = false;
                }
                continue;
            };
            let name = text(&v["name"]);
            let hidden =
                key.ends_with(".hidden") || text(&v["id"]) == "hidden" || hidden_name(name);
            if name.is_empty() && !hidden {
                continue;
            }
            let removed: HashSet<_> = collection_ids(&v["removed"]).collect();
            let mut added: Vec<u32> = collection_ids(&v["added"])
                .filter(|id| !removed.contains(id))
                .collect();
            if hidden {
                r.hidden_steam.extend(added);
                continue;
            }
            let spec = &v["filterSpec"];
            let search = text(&spec["strSearchText"]).trim().to_lowercase();
            // The local client stores dynamic installed shelves without an 'added' list.
            let installed_filter =
                spec["filterGroups"][1]["rgOptions"]
                    .as_array()
                    .is_some_and(|options| {
                        options.contains(&Value::from(1)) && options.contains(&Value::from(2))
                    });
            if installed_filter && search.is_empty() && name.to_lowercase().contains("установ")
                || installed_filter
                    && search.is_empty()
                    && name.to_lowercase().contains("installed")
            {
                continue; // DASH already pins the live installed shelf.
            }
            if installed_filter || !search.is_empty() {
                let mut included: HashSet<_> = added.iter().copied().collect();
                for &id in &ids {
                    if (!installed_filter || installed.contains_key(&id))
                        && !removed.contains(&id)
                        && name_for(&id).is_some_and(|n| {
                            search.is_empty() || n.to_lowercase().contains(&search)
                        })
                        && included.insert(id)
                    {
                        added.push(id);
                    }
                }
            }
            ids.extend(&added);
            collections.push((name.to_owned(), key.ends_with(".favorite"), added));
        }
    }
    r.steam_collections_loaded = complete;
    let mut uid = HashMap::with_capacity(ids.len());
    // ids is a set. Only the original report can contain an earlier match.
    let mut existing = HashMap::new();
    for (i, game) in r.games.iter().enumerate().filter(|(_, g)| g.steam != 0) {
        existing.entry(game.steam).or_insert(i);
    }
    let mut index = None;
    for id in ids {
        if !is_steam_game_id(id) {
            continue;
        }
        let i = if let Some(&i) = existing.get(&id) {
            i
        } else {
            let Some(title) = name_for(&id) else { continue };
            index
                .get_or_insert_with(|| AccountIndex::new(&r.games, Store::Steam))
                .find_or_add(&mut r.games, id, title, format!("steam:{id}"), |_| true)
        };
        let g = &mut r.games[i];
        g.steam = id;
        let (copy, bytes, last, language) = installed.remove(&id).unwrap_or_default();
        g.steam_copy_language = language;
        attach(
            g,
            Launch {
                target: Target::Steam(id),
                dir: copy.directory.unwrap_or_default(),
                bytes,
            },
        );
        let a = activity.remove(&id).unwrap_or_default();
        g.time = a.time;
        // LastPlayed in an ACF belongs to the machine, not necessarily
        // to the DASH account when the personal Steam client changed owner.
        g.stamp = match user.as_deref() {
            Some(path) if profile_scope.is_some() && account_id(path) != active => a.last,
            Some(_) => a.last.max(last),
            None => 0,
        };
        g.recent = a.recent;
        uid.insert(id, g.uid.clone());
    }
    for g in &mut r.games {
        if let Some(ids) = info.tags.get(&g.steam) {
            g.tags.clone_from(ids);
        }
    }
    let mut media = r
        .games
        .iter_mut()
        .filter(|g| uid.get(&g.steam) == Some(&g.uid))
        .collect::<Vec<_>>();
    read_media(root, user.as_deref(), &mut media);
    for (name, fav, list) in collections {
        let items: Vec<_> = list.iter().filter_map(|id| uid.get(id).cloned()).collect();
        if fav {
            r.favorites = items;
        } else if !items.is_empty() {
            let folded = false;
            r.groups.push(SavedShelf {
                name,
                items,
                folded,
                ..Default::default()
            })
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn nested_vdf() {
        let mut captured = vec![];
        super::visit(
            "\"root\"\n{\n \"a\" \"1\"\n \"child\"\n {\n \"b\" \"two words\"\n }\n}",
            |stack, k, v| captured.push((stack.len(), k.to_string(), v.to_string())),
        );
        assert_eq!(
            captured,
            vec![
                (1, "a".into(), "1".into()),
                (2, "b".into(), "two words".into())
            ]
        );
    }
}

#[test]
fn scan_caches_language_only_for_the_matching_installed_copy() {
    let temp = tempfile::tempdir().unwrap();
    let apps = temp.path().join("steamapps");
    let game = apps.join("common/Game");
    fs::create_dir_all(&game).unwrap();
    let file = apps.join("appmanifest_42.acf");
    fs::write(
        &file,
        r#""AppState"
{
    "appid" "42"
    "name" "Game"
    "installdir" "Game"
    "StateFlags" "4"
    "buildid" "1"
    "UserConfig"
    {
        "language" "german"
    }
}"#,
    )
    .unwrap();
    let mut report = Report::default();
    load(
        &mut report,
        temp.path(),
        0,
        &[temp.path().to_owned()],
        None,
        None,
    );
    let language = report.games[0].steam_copy_language.as_ref().unwrap();
    assert_eq!(language.app, 42);
    assert_eq!(language.dir, game);
    assert_eq!(language.code, "german");
    fs::rename(file, apps.join("appmanifest_24.acf")).unwrap();
    let mut report = Report::default();
    load(
        &mut report,
        temp.path(),
        0,
        &[temp.path().to_owned()],
        None,
        None,
    );
    assert!(report.games.iter().all(|g| g.steam_copy_language.is_none()));
}

#[test]
fn appinfo_tags_are_bounded_by_next_app_and_use_dictionary() {
    let mut blob = b"appinfo\0appid\0common\0name\0store_tags\0".to_vec();
    for id in [42u32, 43] {
        blob.extend([2, 1, 0, 0, 0]);
        blob.extend(id.to_le_bytes());
        blob.extend([0, 2, 0, 0, 0]);
        if id == 43 {
            blob.extend([0, 4, 0, 0, 0, 2, 9, 0, 0, 0]);
            blob.extend(1718u32.to_le_bytes());
        }
    }
    let mut info = AppInfo::default();
    info.parse(&blob);
    assert!(!info.tags.contains_key(&42));
    assert_eq!(info.tags[&43], vec![1718]);
}

#[test]
fn local_steam_editions_can_claim_a_shared_title_only_once() {
    let temp = tempfile::tempdir().unwrap();
    let apps = temp.path().join("steamapps");
    let mut report = Report::default();
    index(
        &mut report.games,
        0,
        "Test editions",
        Store::Epic,
        "epic:shared".into(),
    );
    for id in [187654321u32, 187654322] {
        fs::create_dir_all(apps.join("common").join(id.to_string())).unwrap();
        fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!(
                r#""AppState"
{{
    "appid" "{id}"
    "name" "Test editions"
    "installdir" "{id}"
    "StateFlags" "4"
}}"#
            ),
        )
        .unwrap();
    }
    load(
        &mut report,
        temp.path(),
        0,
        &[temp.path().to_owned()],
        None,
        None,
    );
    assert_eq!(report.games.len(), 2);
    assert_eq!(report.games[0].uid, "epic:shared");
    for (game, id) in report.games.iter().zip([187654321, 187654322]) {
        assert_eq!(game.steam, id);
        assert_eq!(game.sources.len(), 1);
        assert_eq!(game.sources[0].target, Target::Steam(id));
    }
}

#[test]
fn profile_scan_keeps_installations_but_only_reads_own_current_progress() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let apps = root.join("steamapps");
    let config = root.join("userdata/11/config");
    fs::create_dir_all(config.join("librarycache")).unwrap();
    fs::write(
        config.join("localconfig.vdf"),
        r#""friends"
{
"PersonaName" "Local"
"12"
{
"name" "Friend"
}
}"#,
    )
    .unwrap();
    let ids = 45000000u32..45000026;
    for (n, id) in ids.clone().enumerate() {
        fs::create_dir_all(apps.join("common").join(id.to_string())).unwrap();
        fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!(
                r#""AppState"
{{
"appid" "{id}"
"name" "Game {id}"
"installdir" "{id}"
"StateFlags" "4"
"LastPlayed" "111"
}}"#
            ),
        )
        .unwrap();
        fs::write(
            config.join(format!("librarycache/{id}.json")),
            serde_json::json!([["achievements",{"data":{"nTotal":30,"nAchieved": n}}]]).to_string(),
        )
        .unwrap();
    }
    let scan = |scope| {
        let mut r = Report::default();
        load(&mut r, root, 11, &[root.to_owned()], None, scope);
        assert_eq!(r.games.len(), ids.len());
        assert!(r.games.iter().all(|game| game.installed()));
        r
    };
    let local = scan(None);
    assert_eq!(local.contacts.len(), 1);
    assert_eq!(local.name, "Local");
    let linked = scan(Some(BASE + 11));
    assert!(linked.contacts.is_empty());
    for (n, game) in linked.games.iter().enumerate() {
        assert_eq!(game.steam, ids.start + n as u32);
        assert_eq!(game.trophies, Some((n as u32, 30)));
        assert_eq!(game.stamp, 111);
    }
    for owner in [0, BASE + 12] {
        let other = scan(Some(owner));
        assert_eq!(other.user, 0);
        assert!(other.name.is_empty() && other.contacts.is_empty());
        assert!(other
            .games
            .iter()
            .all(|game| game.stamp == 0 && game.trophies.is_none()));
    }
    fs::remove_file(config.join("librarycache/45000000.json")).unwrap();
    assert!(scan(Some(BASE + 11)).games[0].trophies.is_none());
}

#[test]
fn appinfo_reuses_stable_shards_and_reloads_changed_titles() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("appcache/appinfo");
    fs::create_dir_all(&dir).unwrap();
    let shard = dir.join("fixture.vdf");
    let cache = AppInfoCache::default();
    let write = |title: &str| {
        let mut bytes = vec![42, 68, 86, 7];
        bytes.extend(b"appinfo\0appid\0common\0other\0name\0");
        for id in [101u32, 102] {
            bytes.extend([2, 1, 0, 0, 0]);
            bytes.extend(id.to_le_bytes());
            bytes.extend([0, 2, 0, 0, 0, 1, 4, 0, 0, 0]);
            bytes.extend(title.as_bytes());
            bytes.push(0);
            if id == 102 {
                bytes.extend(b"\0Game\0");
            }
        }
        fs::write(&shard, bytes).unwrap();
    };
    write("First");
    let first = app_info(temp.path(), &cache);
    assert!(!first.names.contains_key(&101));
    assert_eq!(first.names[&102], "First");
    assert!(std::sync::Arc::ptr_eq(
        &first,
        &app_info(temp.path(), &cache)
    ));
    write("Updated");
    let updated = app_info(temp.path(), &cache);
    assert_eq!(updated.names[&102], "Updated");
    assert_eq!(first.names[&102], "First");
    let mut watch = vec![];
    let fixture = Sources {
        roots: vec![],
        steam: temp.path().to_owned(),
        steam_history: None,
        active: 0,
        epic: temp.path().join("EGL"),
        classic: temp.path().join("OldEpic"),
    };
    sources(&fixture, &mut watch, None);
    assert!(watch.contains(&shard));
    fs::write(&shard, [42, 68, 86, 7, 2, 1, 0]).unwrap();
    assert!(app_info(temp.path(), &cache).names.is_empty());
}
