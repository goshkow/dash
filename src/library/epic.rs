use super::*;
mod recovery;
pub(super) use recovery::recover;
use std::collections::{BTreeSet, HashSet};
fn region(eg: &Path, r: &mut Report) {
    let conf = json(&eg.join("settings/app-settings.json"));
    r.region.epic = ["countryCode", "country"]
        .iter()
        .find_map(|k| Country::parse(text(&conf[*k])));
}
fn accepts_item(g: &Game, item: Option<&str>) -> bool {
    item.is_none_or(|key| {
        g.epic_licenses().all(|other| other == key)
            && g.uid
                .strip_prefix("epic:")
                .and_then(epic_item)
                .is_none_or(|old| old == key)
    })
}
pub(crate) fn game_index(games: &mut Vec<Game>, title: &str, app: &str) -> usize {
    let item = epic_item(app);
    index_matching(games, 0, title, Store::Epic, format!("epic:{app}"), |g| {
        accepts_item(g, item)
    })
}
fn add(
    r: &mut Report,
    title: &str,
    app: &str,
    folder: PathBuf,
    size: u64,
    time: u32,
) -> Option<usize> {
    if app.is_empty() || title.is_empty() || app.len() > 320 {
        return None;
    }
    let id = game_index(&mut r.games, title, app);
    let g = &mut r.games[id];
    // LauncherInstalled.dat may only have the artifact name, while EGL v2 has
    // namespace:item:artifact. Keep one launch target and the best local metadata.
    let mut target = Target::Epic(app.to_owned());
    let mut size = size;
    if let Some(idx) = g.sources.iter().position(|s| {
        matches!(&s.target,
        Target::Epic(old) if old == app || ((!app.contains(':') || !old.contains(':'))
            && old.rsplit(':').next()==app.rsplit(':').next()))
    }) {
        if folder.as_os_str().is_empty() {
            g.time = g.time.max(time);
            return Some(id);
        }
        let old = g.sources.remove(idx);
        if !app.contains(':') {
            target = old.target;
        }
        if size == 0 {
            size = old.bytes;
        }
    }
    attach(
        g,
        Launch {
            target,
            dir: folder,
            bytes: size,
        },
    );
    g.time = g.time.max(time);
    Some(id)
}
fn library_cache(prod: &Path) -> Option<PathBuf> {
    latest(files(&prod.join("account")).map(|p| p.join("library-cache.json")))
}
fn is_item(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("item"))
}
pub(super) fn sources(eg: &Path, base: &Path, watch: &mut Vec<PathBuf>, preview: bool) {
    watch.push(eg.join("installations.jsonl"));
    watch.push(eg.join("cache/disk-size-cache.json"));
    watch.push(eg.join("settings/app-settings.json"));
    if let Some(path) = library_cache(&eg.join("cache/prod")) {
        if preview {
            watch.push(path.with_file_name("playtime-cache.json"));
            watch.push(path.with_file_name("collection-items-EGS_STATIC_FAV_COLLECTION.json"));
        }
        watch.push(path);
    }
    watch.push(base.join("UnrealEngineLauncher/LauncherInstalled.dat"));
    watch.extend(files(&base.join("EpicGamesLauncher/Data/Manifests")).filter(|p| is_item(p)));
}
// EGL v2 appends a row on every installation change. The last row wins,
// including an incomplete or removed installation. A missing storefront
// cache should not make existing files disappear from an authorized library.
fn installation_rows(
    log: &str,
) -> impl DoubleEndedIterator<Item = serde_json::Result<(String, Value)>> + '_ {
    log.lines().filter_map(|line| {
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            return None;
        }
        let row = match serde_json::from_str::<Value>(line) {
            Ok(row) => row,
            Err(error) => return Some(Err(error)),
        };
        let parts = ["namespace", "itemId", "artifactId"].map(|k| text(&row[k]));
        if parts.iter().any(|s| s.is_empty() || s.contains(':'))
            || row["platform"]
                .as_str()
                .is_some_and(|s| !s.eq_ignore_ascii_case("Windows"))
        {
            return None;
        }
        Some(Ok((parts.join(":"), row)))
    })
}
fn installation_records(eg: &Path) -> HashMap<String, PathBuf> {
    let mut records = HashMap::new();
    for (key, row) in installation_rows(&read(&eg.join("installations.jsonl"))).flatten() {
        let dir = PathBuf::from(text(&row["dir"]));
        let rec = if row["complete"] == true && dir.is_absolute() {
            dir
        } else {
            PathBuf::new()
        };
        records.insert(key, rec);
    }
    // The append-only log may contain hundreds of obsolete paths for one
    // artifact. Only its final record is relevant, including a tombstone.
    for dir in records.values_mut() {
        if !dir.as_os_str().is_empty() && !dir.is_dir() {
            dir.clear();
        }
    }
    records
}

fn cache_app(key: &Value) -> Option<String> {
    let parts = ["namespaceId", "itemId", "appName"].map(|k| text(&key[k]));
    parts
        .iter()
        .all(|s| !s.is_empty() && !s.contains(':'))
        .then(|| parts.join(":"))
}

fn disk_sizes(cache: &Value) -> HashMap<String, u64> {
    let mut sizes = HashMap::new();
    for entry in cache["entries"].as_array().into_iter().flatten() {
        if let Some(app) = cache_app(&entry["app_id"]) {
            let size = entry["bytes"].as_f64().unwrap_or_default() as u64;
            sizes.entry(app).or_insert(size);
        }
    }
    sizes
}

fn manifest_app(m: &Value) -> Option<String> {
    let name = text(&m["AppName"]);
    if name.is_empty() || name.contains(':') {
        return None;
    }
    let field = |a: &str, b: &str| {
        m[a].as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| text(&m[b]))
    };
    let ns = field("CatalogNamespace", "NamespaceId");
    let item = field("CatalogItemId", "ItemId");
    if ns.is_empty() || item.is_empty() {
        Some(name.into())
    } else {
        Some(format!("{ns}:{item}:{name}"))
    }
}

const COMPONENTS_ERROR: &str = "Не удалось прочитать состав игры. Проверьте выбранные компоненты в Epic Games Launcher и повторите обновление";
type Components = Result<Option<BTreeSet<String>>, &'static str>;

fn components(value: Option<&Value>) -> Components {
    let Some(value) = value else { return Ok(None) };
    let tags = value
        .as_array()
        .filter(|v| v.len() <= 4096)
        .ok_or(COMPONENTS_ERROR)?;
    let mut selected = BTreeSet::new();
    for value in tags {
        let tag = value.as_str().ok_or(COMPONENTS_ERROR)?;
        // [""] explicitly selects the base game, while [] specifies no filter.
        if tag.len() > 4096
            || tag.chars().any(char::is_control)
            || (!tag.is_empty() && tag.trim().is_empty())
        {
            return Err(COMPONENTS_ERROR);
        }
        selected.insert(tag.to_owned());
    }
    // A recorded [] requests all packages. No record means the DASH
    // installation's own selection still applies.
    Ok(Some(selected))
}

fn client_metadata(path: &Path, limit: u64) -> Result<String, &'static str> {
    use std::io::Read;
    let mut data = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_string(&mut data))
        .map_err(|_| COMPONENTS_ERROR)?;
    if data.len() as u64 > limit {
        return Err(COMPONENTS_ERROR);
    }
    Ok(data)
}

// Only the installer needs the selection. Keep the startup index independent
// of the size and number of optional components in historical records.
#[derive(PartialEq, Eq)]
pub(crate) enum ClientInstallation {
    Missing,
    // Another valid directory may remain registered after DASH moved its copy.
    Elsewhere,
    // A removal, partial install or conflict must not fall through to a leftover sidecar.
    Inactive,
    // LauncherInstalled.dat identifies a path, not a component selection.
    Located(String),
    Current {
        tags: Option<BTreeSet<String>>,
        exe: String,
        version: String,
    },
}
impl ClientInstallation {
    pub(crate) fn blocks_change(&self, inherited: bool) -> bool {
        // Only a genuinely absent client record allows conversion of an
        // inherited tag set. A partial install, move or conflict is ambiguous.
        match self {
            Self::Missing | Self::Elsewhere => false,
            Self::Current { .. } => true,
            Self::Inactive | Self::Located(_) => inherited,
        }
    }

    pub(crate) fn tags(self) -> Option<BTreeSet<String>> {
        match self {
            Self::Current { tags, .. } => tags,
            _ => None,
        }
    }

    fn entry(self, app: &str, dir: &Path, index: Option<&Path>) -> Option<(String, String)> {
        match self {
            Self::Inactive | Self::Elsewhere => None,
            Self::Missing => recovery::entry(app, dir, index, None),
            Self::Located(version) => recovery::entry(app, dir, None, Some(("", &version))),
            Self::Current { exe, version, .. } if !exe.is_empty() && !version.is_empty() => {
                Some((exe, version))
            }
            Self::Current { exe, version, .. } => {
                recovery::entry(app, dir, None, Some((&exe, &version)))
            }
        }
    }
}

pub(crate) fn client_installation(
    app: &str,
    dir: &Path,
) -> Result<ClientInstallation, &'static str> {
    let eg = local().join("com.epicgames.eglv2");
    let base = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join("Epic");
    client_installation_at(app, dir, &eg, &base)
}

pub(crate) fn installed_entry(app: &str, dir: &Path) -> Option<(String, String)> {
    client_installation(app, dir)
        .ok()?
        .entry(app, dir, recovery::index_path().as_deref())
}

#[cfg(test)]
pub(crate) fn installed_tags(app: &str, dir: &Path) -> Components {
    Ok(client_installation(app, dir)?.tags())
}

#[cfg(test)]
fn installed_tags_at(app: &str, dir: &Path, eg: &Path, base: &Path) -> Components {
    Ok(client_installation_at(app, dir, eg, base)?.tags())
}

fn same_installation_dir(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .iter()
            .map(|s| s.to_string_lossy().to_lowercase())
            .eq(right.iter().map(|s| s.to_string_lossy().to_lowercase()))
}

// LauncherInstalled.dat may be the only remaining client record. Only a
// qualified catalog match may provide identity for a bare .egstore manifest.
fn launcher_installation(app: &str, dir: &Path, base: &Path) -> ClientInstallation {
    use ClientInstallation::{Inactive, Located, Missing};
    let path = base.join("UnrealEngineLauncher/LauncherInstalled.dat");
    let Some(data) = client_metadata(&path, 4 * 1024 * 1024).ok() else {
        return Missing;
    };
    let Ok(data) = serde_json::from_str::<Value>(data.trim_start_matches('\u{feff}')) else {
        return Missing;
    };
    let mut found = Missing;
    for row in data["InstallationList"].as_array().into_iter().flatten() {
        if manifest_app(row).as_deref() != Some(app) {
            continue;
        }
        if found != Missing
            || !crate::install::epic::matches_item(app, row)
            || !same_installation_dir(Path::new(text(&row["InstallLocation"])), dir)
        {
            return Inactive;
        }
        found = Located(text(&row["AppVersion"]).into());
    }
    found
}

fn client_installation_at(
    app: &str,
    dir: &Path,
    eg: &Path,
    base: &Path,
) -> Result<ClientInstallation, &'static str> {
    use ClientInstallation::{Current, Inactive, Missing};
    if epic_item(app).is_none() || !dir.is_absolute() || !dir.is_dir() {
        return Ok(Inactive);
    }
    let log = eg.join("installations.jsonl");
    if eg.is_absolute() && log.try_exists().map_err(|_| COMPONENTS_ERROR)? {
        let data = client_metadata(&log, 64 * 1024 * 1024)?;
        for row in installation_rows(&data).rev() {
            let (key, row) = row.map_err(|_| COMPONENTS_ERROR)?;
            if key != app {
                continue;
            }
            // A removal, move or empty selection supersedes any legacy .item.
            if matches!(row.get("platform"), Some(value) if !value.is_string())
                || matches!(row.get("complete"), Some(value) if !value.is_boolean())
            {
                return Err(COMPONENTS_ERROR);
            }
            if row["complete"] != true {
                return Ok(Inactive);
            }
            let path = row["dir"]
                .as_str()
                .map(Path::new)
                .filter(|p| p.is_absolute())
                .ok_or(COMPONENTS_ERROR)?;
            return if same_installation_dir(path, dir) {
                Ok(Current {
                    tags: components(row.get("tags"))?,
                    exe: text(&row["launchExecutable"]).into(),
                    version: text(&row["version"]).into(),
                })
            } else {
                Ok(ClientInstallation::Elsewhere)
            };
        }
    }
    let manifests = base.join("EpicGamesLauncher/Data/Manifests");
    if !base.is_absolute() {
        return Ok(Missing);
    }
    if !manifests.try_exists().map_err(|_| COMPONENTS_ERROR)? {
        return Ok(launcher_installation(app, dir, base));
    }
    let mut selection = Missing;
    for entry in fs::read_dir(manifests).map_err(|_| COMPONENTS_ERROR)? {
        let path = entry.map_err(|_| COMPONENTS_ERROR)?.path();
        if !is_item(&path) {
            continue;
        }
        let data = client_metadata(&path, 4 * 1024 * 1024)?;
        let row: Value = serde_json::from_str(data.trim_start_matches('\u{feff}'))
            .map_err(|_| COMPONENTS_ERROR)?;
        if row["AppName"].as_str() != app.rsplit(':').next() {
            continue;
        }
        let same_dir = row["InstallLocation"]
            .as_str()
            .is_some_and(|p| same_installation_dir(Path::new(p), dir));
        if manifest_app(&row).as_deref() != Some(app) {
            if same_dir {
                return Ok(Inactive);
            }
            continue;
        }
        if row["bIsIncompleteInstall"] == true
            || (!row["MainGameAppName"].is_null() && row["MainGameAppName"] != row["AppName"])
        {
            return Ok(Inactive);
        }
        if !crate::install::epic::matches_item(app, &row) {
            return Err(COMPONENTS_ERROR);
        }
        if !same_dir {
            if selection != Missing
                || !row["InstallLocation"]
                    .as_str()
                    .is_some_and(|p| Path::new(p).is_absolute())
            {
                return Ok(Inactive);
            }
            selection = ClientInstallation::Elsewhere;
            continue;
        }
        let current = Current {
            tags: components(row.get("InstallTags"))?,
            exe: text(&row["LaunchExecutable"]).into(),
            version: text(&row["AppVersionString"]).into(),
        };
        if selection != Missing && selection != current {
            return Err(COMPONENTS_ERROR);
        }
        selection = current;
    }
    if selection == Missing {
        selection = launcher_installation(app, dir, base);
    }
    Ok(selection)
}

pub(super) fn load(r: &mut Report, eg: &Path, base: &Path, preview_local_profile: bool) {
    let prod = eg.join("cache/prod");
    region(eg, r);
    let mut installations = installation_records(eg);
    // Without a current v2 installation, a linked account gets the entire
    // catalog from its own licenses. Keep tombstones for legacy matching.
    let installed = installations.values().any(|dir| dir.is_absolute());
    let sizes = if installed {
        disk_sizes(&json(&eg.join("cache/disk-size-cache.json")))
    } else {
        HashMap::new()
    };
    let cache = (installed || preview_local_profile)
        .then(|| library_cache(&prod))
        .flatten();
    if let Some(path) = cache {
        let art_cache = std::cell::OnceCell::new();
        let library = json(&path);
        // The latest launcher cache can belong to a different Epic identity.
        // Only a local preview imports its purchases, hours and favorites.
        let personal = |name: &str| {
            if preview_local_profile {
                json(&path.with_file_name(name))
            } else {
                Value::Null
            }
        };
        let played = personal("playtime-cache.json");
        let fav = personal("collection-items-EGS_STATIC_FAV_COLLECTION.json");
        let mut seconds = HashMap::<String, u64>::new();
        for row in played["items"].as_array().into_iter().flatten() {
            if let Some(total) = row["totalTime"].as_u64() {
                let entry = seconds
                    .entry(text(&row["artifactId"]).to_ascii_lowercase())
                    .or_default();
                *entry = entry.saturating_add(total);
            }
        }
        let favorites: std::collections::HashSet<_> = fav["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["catalogId"].as_str())
            .collect();
        for item in library["items"].as_array().into_iter().flatten() {
            if item["recordType"] != "APPLICATION" || item["owned"] != true {
                continue;
            }
            let key = &item["appId"];
            let title = text(&item["title"]);
            let name = text(&key["appName"]);
            let Some(app) = cache_app(key) else { continue };
            if title.is_empty() {
                continue;
            }
            // A title and a directory name do not establish which edition
            // is installed. Sidecars are matched after account discovery.
            // Retain the key so a legacy record cannot replace this path.
            let dir = installations
                .get_mut(&app)
                .map(std::mem::take)
                .unwrap_or_default();
            if !preview_local_profile && !dir.is_absolute() {
                continue;
            }
            let size = if dir.as_os_str().is_empty() {
                0
            } else {
                sizes.get(&app).copied().unwrap_or_default()
            };
            let time = seconds
                .get(&name.to_ascii_lowercase())
                .copied()
                .unwrap_or_default()
                / 60;
            let Some(idx) = add(r, title, &app, dir, size, time.min(u32::MAX as u64) as u32) else {
                continue;
            };
            let g = &mut r.games[idx];
            if favorites.contains(text(&key["itemId"])) {
                r.favorites.push(g.uid.clone());
            }
            if let Some(slug) = crate::epic_product::normalized_slug(text(&item["productSlug"])) {
                g.epic_slug = slug.to_owned();
            }
            if g.key == "custom" {
                let slug = title.to_lowercase().replace(' ', "-");
                let suffix = format!(":{slug}");
                let art = art_cache.get_or_init(|| json(&prod.join("product-art-cache.json")));
                if let Some((_, entry)) = art["entries"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .find(|(k, _)| k.ends_with(&suffix))
                {
                    // This cache identifies artwork by title, not a product or edition.
                    let urls = ["portraitUrl", "landscapeUrl", "logoUrl"]
                        .map(|field| text(&entry["art"][field]).to_string());
                    if !urls[0].is_empty() || !urls[1].is_empty() {
                        g.key = art::remote(format!("epic-{slug}"), urls);
                        art::remember_epic_icon(g.key, text(&entry["art"]["iconUrl"]));
                    }
                }
            }
        }
    }
    for (app, dir) in &installations {
        if dir.as_os_str().is_empty() || !dir.join(".egstore").is_dir() {
            continue;
        }
        let artifact = app.rsplit(':').next().unwrap_or_default();
        let title = dir.file_name().and_then(|v| v.to_str()).unwrap_or(artifact);
        let size = sizes.get(app).copied().unwrap_or_default();
        add(r, title, app, dir.clone(), size, 0);
    }
    // Migration can leave both kinds of legacy record behind. A v2 move
    // or removal supersedes the exact product and unqualified aliases, but
    // not a different catalog's game with the same artifact name.
    let artifacts: HashSet<_> = installations
        .keys()
        .filter_map(|s| s.rsplit(':').next())
        .collect();
    let superseded = |app: &str| installations.contains_key(app) || artifacts.contains(app);
    let mut manifests: Vec<_> = files(&base.join("EpicGamesLauncher/Data/Manifests"))
        .filter(|p| is_item(p))
        .map(|p| json(&p))
        .filter_map(|m| Some((manifest_app(&m)?, m)))
        .filter(|(app, _)| !superseded(app))
        .collect();
    let installed = json(&base.join("UnrealEngineLauncher/LauncherInstalled.dat"));
    for entry in installed["InstallationList"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(app) = manifest_app(entry) else {
            continue;
        };
        if !superseded(&app)
            && !manifests.iter().any(|(other, m)| {
                m["AppName"] == entry["AppName"]
                    && (other == &app || !other.contains(':') || !app.contains(':'))
            })
        {
            manifests.push((app, entry.clone()))
        }
    }
    for (app, m) in manifests {
        let name = text(&m["AppName"]);
        let dir = PathBuf::from(text(&m["InstallLocation"]));
        if !dir.is_absolute() || !dir.is_dir() || !crate::install::epic::matches_item(&app, &m) {
            continue;
        }
        let title = if m["DisplayName"].is_string() {
            text(&m["DisplayName"])
        } else {
            dir.file_name().and_then(|n| n.to_str()).unwrap_or(name)
        };
        let size = m["InstallSize"].as_u64().unwrap_or_default();
        add(r, title, &app, dir.clone(), size, 0);
    }
}

pub(super) fn from_account(report: &mut Report, lib: &crate::accounts::epic::Library) {
    if let Some(country) = Country::parse(&lib.country) {
        report.region.epic = Some(country);
    }
    let mut previous = HashMap::new();
    let mut removed_favorites = std::collections::HashSet::new();
    for (i, g) in report.games.iter_mut().enumerate() {
        let mut had_epic = false;
        g.sources.retain(|source| {
            if let Target::Epic(key) = &source.target {
                had_epic = true;
                previous.insert(key.clone(), i);
                source.dir.is_absolute()
            } else {
                true
            }
        });
        if had_epic {
            if g.sources.is_empty() {
                g.owned = false;
                g.drive = '-';
                g.gb = 0;
            } else {
                select(g, 0)
            }
            if g.sources
                .iter()
                .all(|s| matches!(s.target, Target::Epic(_)))
            {
                g.time = 0;
                g.stamp = 0;
                if !report.favorites.is_empty() {
                    removed_favorites.insert(g.uid.as_str());
                }
            }
        }
    }
    report
        .favorites
        .retain(|uid| !removed_favorites.contains(uid.as_str()));

    // Older launchers only stored the artifact. Never give one such install
    // to two different catalog items that happen to use the same artifact.
    if previous.keys().any(|app| !app.contains(':')) {
        let mut owners = HashMap::new();
        for item in &lib.games {
            let Some((_, artifact)) = item.app.rsplit_once(':') else {
                continue;
            };
            if previous.contains_key(artifact)
                && owners
                    .insert(artifact, &item.app)
                    .is_some_and(|other| other != &item.app)
            {
                previous.remove(artifact);
            }
        }
    }

    let mut index = None;
    for item in &lib.games {
        let artifact = item.app.rsplit(':').next().unwrap_or_default();
        let key = epic_item(&item.app);
        let legacy = previous
            .get(artifact)
            .copied()
            .filter(|&i| accepts_item(&report.games[i], key));
        let idx = previous
            .get(&item.app)
            .copied()
            .filter(|&i| accepts_item(&report.games[i], key))
            .or(legacy)
            .unwrap_or_else(|| {
                index
                    .get_or_insert_with(|| AccountIndex::new(&report.games, Store::Epic))
                    .find_or_add(
                        &mut report.games,
                        0,
                        &item.title,
                        format!("epic:{}", item.app),
                        |g| {
                            // An ambiguous legacy install remains visible on
                            // its own. A matching title cannot bind its path.
                            accepts_item(g, key)
                                && !g.sources.iter().any(|s| {
                                    matches!(&s.target, Target::Epic(old)
                                        if !old.contains(':') && !previous.contains_key(old))
                                })
                        },
                    )
            });
        let game = &mut report.games[idx];
        if game.steam == 0
            && game.uid.strip_prefix("epic:") == Some(item.app.as_str())
            && game.title != item.title
            && !item.title.trim().is_empty()
        {
            game.title.clone_from(&item.title);
            if let Some(index) = &mut index {
                index.add_name(idx, normalize(&game.title));
            }
        }
        let target = Target::Epic(item.app.clone());
        let installed = game
            .sources
            .iter()
            .position(|s| s.dir.is_absolute() && s.target == target)
            .or_else(|| {
                legacy.filter(|&i| i == idx)?;
                game.sources
                    .iter()
                    .position(|s| matches!(&s.target, Target::Epic(key) if key == artifact))
            });
        if let Some(slot) = installed {
            // Only a unique legacy artifact may adopt a full catalog ID.
            game.sources[slot].target = target;
            select(game, slot);
        } else {
            attach(
                game,
                Launch {
                    target,
                    dir: Default::default(),
                    bytes: 0,
                },
            );
        }
        if game.key == "custom"
            && (!item.cover.is_empty() || !item.hero.is_empty() || !item.icon.is_empty())
        {
            let hash=std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default(),&item.app);
            game.key = art::remote(
                format!("epic-{hash:x}"),
                [item.cover.clone(), item.hero.clone(), item.logo.clone()],
            );
        } else if game.key.starts_with("epic-") {
            // The local Epic product cache may contain only one orientation.
            art::complete_epic(game.key, [&item.cover, &item.hero, &item.logo]);
        }
        art::remember_epic_icon(game.key, &item.icon);
    }
}
#[test]
fn account_index_agrees_with_linear_epic_matching() {
    use crate::accounts::epic::{GameLicense, Library};
    let mut report = Report {
        games: catalog(),
        ..Default::default()
    };
    let mut expected = report.games.clone();
    let mut lib = Library::default();
    let mut seed = 42u32;
    let titles = [
        "Orbit",
        "Orbit Standard Edition",
        "AW2",
        "КС 2",
        "GTA V",
        "!",
        "Arc",
    ];
    for _ in 0..192 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let app = format!("ns:{}:{}", (seed >> 8) % 18, (seed >> 16) % 4);
        let title = titles[seed as usize % titles.len()];
        let i = game_index(&mut expected, title, &app);
        let game = &mut expected[i];
        if game.steam == 0 && game.uid == format!("epic:{app}") {
            game.title = title.into();
        }
        attach(
            game,
            Launch {
                target: Target::Epic(app.clone()),
                dir: Default::default(),
                bytes: 0,
            },
        );
        lib.games.push(GameLicense {
            app,
            title: title.into(),
            ..Default::default()
        });
    }
    from_account(&mut report, &lib);
    assert_eq!(report.games.len(), expected.len());
    for (got, want) in report.games.iter().zip(&expected) {
        assert_eq!(got.uid, want.uid);
        assert_eq!(got.title, want.title);
        assert!(got
            .sources
            .iter()
            .map(|s| &s.target)
            .eq(want.sources.iter().map(|s| &s.target)));
    }
}

#[test]
fn same_named_epic_assets_in_distinct_catalogs_stay_separate() {
    use crate::accounts::epic::{GameLicense, Library};
    let mut report = Report::default();
    add(&mut report, "Orbit", "win", "D:/Games/Orbit".into(), 123, 0);
    report.favorites = vec!["epic:win".into(), "steam:42".into()];
    let lib = Library {
        games: ["first:base:win", "second:base:win", "first:other:win"]
            .into_iter()
            .map(|app| GameLicense {
                app: app.into(),
                title: "Orbit".into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    from_account(&mut report, &lib);
    from_account(&mut report, &lib);
    assert_eq!(report.games.len(), 4);
    assert!(report.games.iter().all(|g| g.sources.len() == 1));
    assert_eq!(
        report.games[0].sources[0].target,
        Target::Epic("win".into())
    );
    assert!(report.games[0].installed());
    assert!(report
        .games
        .iter()
        .skip(1)
        .all(|g| g.sources[0].dir.as_os_str().is_empty()));
    assert_eq!(report.favorites, ["steam:42"]);
    assert_eq!(report.games[2].epic_licenses().next(), Some("second:base"));
}

#[test]
fn same_title_merges_but_unowned_local_licenses_do_not_leak() {
    use crate::accounts::epic::{GameLicense, Library};
    let mut report = Report::default();
    let idx = index(
        &mut report.games,
        55,
        "Example",
        Store::Steam,
        "steam:55".into(),
    );
    attach(
        &mut report.games[idx],
        Launch {
            target: Target::Steam(55),
            dir: Default::default(),
            bytes: 0,
        },
    );
    add(
        &mut report,
        "Example",
        "game",
        "D:/Games/Example".into(),
        123,
        400,
    );
    add(&mut report, "Foreign", "other", Default::default(), 0, 1);
    let account = Library {
        country: "CA".into(),
        games: vec![GameLicense {
            title: "Example".into(),
            app: "ns:id:game".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    from_account(&mut report, &account);
    from_account(&mut report, &account);
    assert_eq!(report.games.len(), 2);
    assert_eq!(report.games[0].sources.len(), 2);
    assert_eq!(report.games[0].sources[0].bytes, 123);
    assert!(!report.games[1].owned);
    assert_eq!(report.region.epic(), "ca");
}

#[test]
fn legacy_launcher_does_not_hide_a_different_catalogs_artifact() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Orbit");
    let other = tmp.path().join("OrbitBeta");
    let manifests = tmp.path().join("EpicGamesLauncher/Data/Manifests");
    let unreal = tmp.path().join("UnrealEngineLauncher");
    for path in [&dir, &other, &manifests, &unreal] {
        fs::create_dir_all(path).unwrap();
    }
    let item = serde_json::json!({"AppName":"win","DisplayName":"Orbit","CatalogNamespace":"one",
        "CatalogItemId":"base","InstallLocation":dir,"InstallSize":123});
    fs::write(manifests.join("orbit.item"), item.to_string()).unwrap();
    let entries = serde_json::json!({"InstallationList":[
        {"AppName":"win","NamespaceId":"one","ItemId":"base","InstallLocation":dir},
        {"AppName":"win","NamespaceId":"two","ItemId":"base","InstallLocation":other,"DisplayName":"Orbit"}
    ]});
    fs::write(unreal.join("LauncherInstalled.dat"), entries.to_string()).unwrap();
    let mut report = Report::default();
    load(&mut report, tmp.path(), tmp.path(), false);
    assert_eq!(report.games.len(), 2);
    assert_eq!(report.games[0].sources[0].bytes, 123);
    assert_eq!(
        report.games[1].sources[0].target,
        Target::Epic("two:base:win".into())
    );
    assert_eq!(report.games[1].sources[0].dir, other);
}

#[test]
fn v2_cache_joins_by_catalog_key_and_scopes_personal_stats() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Orbit");
    let account = tmp.path().join("cache/prod/account/example");
    fs::create_dir_all(dir.join(".egstore")).unwrap();
    fs::create_dir_all(&account).unwrap();
    let install = serde_json::json!({"namespace":"ns","itemId":"id","artifactId":"game",
        "platform":"Windows","complete":true,"dir":dir});
    fs::write(tmp.path().join("installations.jsonl"), install.to_string()).unwrap();
    let library = serde_json::json!({"items":[{"recordType":"APPLICATION","owned":true,"title":"Orbit",
        "productSlug":"/p/orbit--deluxe/home",
        "appId":{"namespaceId":"ns","itemId":"id","appName":"game","platform":"Windows"}}]});
    fs::write(account.join("library-cache.json"), library.to_string()).unwrap();
    fs::write(
        tmp.path().join("cache/prod/product-art-cache.json"),
        r#"{"entries":{"base:orbit":{}}}"#,
    )
    .unwrap();
    let sizes = serde_json::json!({"entries":[
        {"app_id":{"namespaceId":"other","itemId":"id","appName":"game"},"bytes":404},
        {"app_id":{"namespaceId":"ns","itemId":"id","appName":"game"},"bytes":321.0}
    ]});
    fs::write(
        tmp.path().join("cache/disk-size-cache.json"),
        sizes.to_string(),
    )
    .unwrap();
    let play = serde_json::json!({"items":[{"artifactId":"Game","totalTime":65},{"artifactId":"GAME","totalTime":55}]});
    fs::write(account.join("playtime-cache.json"), play.to_string()).unwrap();
    let fav = serde_json::json!({"items":[{"catalogId":"id"}]});
    fs::write(
        account.join("collection-items-EGS_STATIC_FAV_COLLECTION.json"),
        fav.to_string(),
    )
    .unwrap();
    for preview in [true, false] {
        let mut report = Report::default();
        load(&mut report, tmp.path(), tmp.path(), preview);
        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].sources[0].bytes, 321);
        assert_eq!(report.games[0].epic_slug, "orbit--deluxe");
        assert_eq!(report.games[0].time, if preview { 2 } else { 0 });
        assert_eq!(!report.favorites.is_empty(), preview);
    }
}

#[test]
fn v2_move_or_removal_supersedes_legacy_paths_without_hiding_other_catalogs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = root.join("Old");
    let moved = root.join("Новый каталог");
    let other = root.join("Other");
    let items = root.join("EpicGamesLauncher/Data/Manifests");
    let launcher = root.join("UnrealEngineLauncher");
    for path in [&old, &moved, &other, &items, &launcher] {
        fs::create_dir_all(path).unwrap();
    }
    fs::create_dir(moved.join(".egstore")).unwrap();
    let item = serde_json::json!({"AppName":"win","CatalogNamespace":"ns","CatalogItemId":"id",
        "InstallLocation":old, "LaunchExecutable":"Old.exe","AppVersionString":"1",
        "DisplayName":"Orbit", "LaunchCommand":"discard"});
    let manifest = items.join("Orbit.ITEM");
    fs::write(&manifest, format!("\u{feff}{item}")).unwrap();
    let entries = serde_json::json!({"InstallationList":[
        {"AppName":"win","InstallLocation":old},
        {"AppName":"win","NamespaceId":"other","ItemId":"id","InstallLocation":other}
    ]});
    fs::write(launcher.join("LauncherInstalled.dat"), entries.to_string()).unwrap();

    let entry = |path: &Path| {
        client_installation_at("ns:id:win", path, root, root)
            .unwrap()
            .entry("ns:id:win", path, None)
    };
    assert_eq!(entry(&old), Some(("Old.exe".into(), "1".into())));
    let mut row = serde_json::json!({"namespace":"ns","itemId":"id","artifactId":"win",
        "complete":true, "platform":"Windows", "dir":moved, "version":"2",
        "launchExecutable":"New.exe","launchCommand":"discard too"});
    let file = root.join("installations.jsonl");
    let paths = || {
        let mut r = Report::default();
        load(&mut r, root, root, false);
        r.games
            .into_iter()
            .flat_map(|g| g.sources.into_iter())
            .map(|s| s.dir)
            .collect::<Vec<_>>()
    };
    // A machine with only classic installs must still see both catalogs
    // even when a large, unrelated v2 library cache is present.
    let cache = root.join("cache/prod/account/other");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("library-cache.json"), r#"{"items":[]}"#).unwrap();
    let initial = paths();
    assert!(initial.contains(&old) && initial.contains(&other));
    let current = format!("{row}\n");
    fs::write(&file, &current).unwrap();
    assert_eq!(paths(), [moved.clone(), other.clone()]);
    assert_eq!(entry(&old), None);
    assert_eq!(entry(&moved), Some(("New.exe".into(), "2".into())));
    row["complete"] = false.into();
    fs::write(&file, format!("{current}{row}\n")).unwrap();
    assert_eq!(paths(), [other.clone()]);
    assert_eq!(entry(&old), None);
    assert_eq!(entry(&moved), None);
    fs::remove_file(manifest).unwrap();
    assert_eq!(paths(), [other]);
}

#[test]
fn v2_install_survives_missing_store_cache_and_later_incomplete_invalidates() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Example");
    fs::create_dir_all(dir.join(".egstore")).unwrap();
    let mut row = serde_json::json!({"namespace":"ns","itemId":"id","artifactId":"game",
        "platform":"Windows","complete":true,"dir":dir,"version":"42","launchExecutable":"Game.exe"});
    let file = tmp.path().join("installations.jsonl");
    let records = format!("{{\"entries\":1}}\n{row}\n{row}\n");
    fs::write(&file, &records).unwrap();
    let mut r = Report::default();
    load(&mut r, tmp.path(), tmp.path(), false);
    assert_eq!(r.games.len(), 1);
    assert_eq!(r.games[0].sources.len(), 1);
    assert_eq!(r.games[0].sources[0].dir, dir);
    row["complete"] = false.into();
    fs::write(file, format!("{records}{row}\n")).unwrap();
    let mut r = Report::default();
    load(&mut r, tmp.path(), tmp.path(), false);
    assert!(r.games.is_empty());
}

#[test]
fn inherited_components_require_absence_of_all_client_records() {
    use ClientInstallation::*;
    assert!(!Missing.blocks_change(true));
    assert!(Inactive.blocks_change(true));
    assert!(Located("1".into()).blocks_change(true));
    assert!(!Inactive.blocks_change(false));
    assert!(!Located("1".into()).blocks_change(false));
    let active = Current {
        tags: None,
        exe: "Game.exe".into(),
        version: "1".into(),
    };
    assert!(active.blocks_change(true) && active.blocks_change(false));
}

#[test]
fn installed_tags_use_the_latest_windows_record_even_after_removal_or_move() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("Orbit");
    let moved = root.join("OrbitBeta");
    let manifests = root.join("EpicGamesLauncher/Data/Manifests");
    for path in [&dir, &moved, &manifests] {
        fs::create_dir_all(path).unwrap();
    }
    let item = serde_json::json!({"AppName":"win","CatalogNamespace":"ns","CatalogItemId":"id",
        "InstallLocation":dir,"InstallTags":["legacy"]});
    fs::write(manifests.join("orbit.item"), item.to_string()).unwrap();
    let row = serde_json::json!({"namespace":"ns","itemId":"id","artifactId":"win","platform":"Windows",
        "complete":true,"dir":dir,"tags":["","Voice.RU","Voice.RU"]});
    let mut previous = row.clone();
    previous["tags"] = serde_json::json!(["previous"]);
    let mut other = row.clone();
    other["itemId"] = "other".into();
    other["tags"] = serde_json::json!(["other"]);
    let mut mac = previous.clone();
    mac["platform"] = "Mac".into();
    let log = root.join("installations.jsonl");
    let tags = |path: &Path| installed_tags_at("ns:id:win", path, root, root);
    let write = |last: &Value| {
        fs::write(
            &log,
            format!("\u{feff}{previous}\n{last}\n{other}\n{mac}\n"),
        )
        .unwrap()
    };
    write(&row);
    assert_eq!(
        tags(&dir),
        Ok(Some(BTreeSet::from(["".into(), "Voice.RU".into()])))
    );
    assert_eq!(tags(&moved), Ok(None));
    let mut last = row;
    last["dir"] = serde_json::json!(moved);
    last["tags"] = serde_json::json!([""]);
    write(&last);
    assert_eq!(tags(&moved), Ok(Some(BTreeSet::from(["".into()]))));
    assert_eq!(tags(&dir), Ok(None));
    last["complete"] = false.into();
    write(&last);
    assert_eq!(tags(&moved), Ok(None));
    assert_eq!(tags(&dir), Ok(None));
}

#[test]
fn installed_tags_legacy_match_the_directory_and_full_catalog_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("Orbit");
    let manifests = root.join("EpicGamesLauncher/Data/Manifests");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&manifests).unwrap();
    let mut item = serde_json::json!({"AppName":"win","NamespaceId":"ns","ItemId":"id",
        "InstallLocation":dir,"InstallTags":["core"]});
    let write =
        |item: &Value| fs::write(manifests.join("orbit.item"), format!("\u{feff}{item}")).unwrap();
    let tags = |app, path: &Path| installed_tags_at(app, path, root, root);
    write(&item);
    assert_eq!(
        tags("ns:id:win", &dir),
        Ok(Some(BTreeSet::from(["core".into()])))
    );
    for app in ["other:id:win", "ns:other:win", "ns:id:beta", "win"] {
        assert_eq!(tags(app, &dir), Ok(None));
    }
    assert_eq!(tags("ns:id:win", root), Ok(None));
    item["InstallTags"] = serde_json::json!(["core", false]);
    write(&item);
    assert!(tags("ns:id:win", &dir).is_err());
    item["bIsIncompleteInstall"] = true.into();
    write(&item);
    assert_eq!(tags("ns:id:win", &dir), Ok(None));
}

#[test]
fn client_ownership_survives_absent_tags_and_different_windows_path_case() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("Игры Orbit");
    let spelled = root.join("ИГРЫ ORBIT");
    let manifests = root.join("EpicGamesLauncher/Data/Manifests");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&manifests).unwrap();
    let owned = || {
        matches!(
            client_installation_at("ns:id:win", &dir, root, root).unwrap(),
            ClientInstallation::Current { .. }
        )
    };
    let tags = || installed_tags_at("ns:id:win", &dir, root, root).unwrap();
    assert!(!owned());
    let mut item = serde_json::json!({"AppName":"win","NamespaceId":"ns","ItemId":"id",
        "InstallLocation":spelled});
    let save_item = |row: &Value| fs::write(manifests.join("orbit.item"), row.to_string()).unwrap();
    save_item(&item);
    assert!(owned());
    assert_eq!(tags(), None);
    item["InstallTags"] = serde_json::json!(["voice"]);
    save_item(&item);
    assert_eq!(tags(), Some(BTreeSet::from(["voice".into()])));

    // The latest v2 record wins even when there are no tags on that record.
    let mut row = serde_json::json!({"namespace":"ns","itemId":"id","artifactId":"win",
        "platform":"Windows","complete":true,"dir":spelled});
    let save = |row: &Value| fs::write(root.join("installations.jsonl"), row.to_string()).unwrap();
    save(&row);
    assert!(owned());
    assert_eq!(tags(), None);
    row["tags"] = serde_json::json!([]);
    save(&row);
    assert!(owned());
    assert_eq!(tags(), Some(BTreeSet::new()));
    row["complete"] = false.into();
    save(&row);
    assert!(!owned());
    assert_eq!(tags(), None);
}

#[test]
fn installed_tags_invalid_selection_never_defaults_to_all_optional_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut row = serde_json::json!({"namespace":"ns","itemId":"id","artifactId":"win",
        "complete":true,"dir":root});
    let read = |row: &Value| {
        fs::write(root.join("installations.jsonl"), row.to_string()).unwrap();
        installed_tags_at("ns:id:win", root, root, root)
    };
    assert_eq!(read(&row), Ok(None));
    row["tags"] = serde_json::json!([]);
    assert_eq!(read(&row), Ok(Some(BTreeSet::new())));
    for bad in [
        Value::Null,
        serde_json::json!("core"),
        serde_json::json!(["ok", 1]),
        serde_json::json!([" "]),
        serde_json::json!(["bad\nname"]),
        serde_json::json!(["x".repeat(4097)]),
        serde_json::json!(vec!["x"; 4097]),
    ] {
        row["tags"] = bad;
        assert_eq!(read(&row), Err(COMPONENTS_ERROR));
    }
}

#[test]
#[ignore = "Read-only lookup of a named EGL v2 installation"]
fn installed_epic_metadata() {
    use crate::accounts::epic::{GameLicense, Library};

    let wanted = std::env::var("DASH_TEST_EPIC_APP").expect("DASH_TEST_EPIC_APP");
    let root = local().join("com.epicgames.eglv2");
    let (app, dir) = installation_records(&root)
        .into_iter()
        .find(|(k, dir)| k.rsplit(':').next() == Some(&wanted) && dir.is_absolute())
        .unwrap();
    let (exe, version) = installed_entry(&app, &dir).unwrap();
    assert!(dir.join(exe).is_file() && !version.is_empty());
    let account = Library {
        games: vec![GameLicense {
            app: app.clone(),
            title: wanted,
            ..Default::default()
        }],
        ..Default::default()
    };
    let target = Target::Epic(app);
    for preview in [true, false] {
        let mut r = Report::default();
        load(&mut r, &root, &PathBuf::new(), preview);
        if !preview {
            from_account(&mut r, &account);
        }
        let count = r
            .games
            .iter()
            .flat_map(|g| &g.sources)
            .filter(|s| s.target == target)
            .count();
        assert_eq!(count, 1, "preview={preview}");
        assert!(
            r.games.iter().any(|g| {
                g.owned
                    && g.installed()
                    && g.sources
                        .first()
                        .is_some_and(|s| s.target == target && s.dir == dir)
            }),
            "expected the installed EGL v2 copy as primary source, preview={preview}"
        );
    }
}
