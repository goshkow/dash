use super::*;
fn locations(eg: &Path, r: &mut Report) -> Vec<PathBuf> {
    let conf = json(&eg.join("settings/app-settings.json"));
    r.region.epic = ["countryCode", "country"]
        .iter()
        .find_map(|k| Country::parse(text(&conf[*k])));
    let mut loc =
        vec![PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Epic Games")];
    let path = PathBuf::from(text(&conf["defaultInstallDir"]));
    if path.is_absolute() {
        loc.push(path)
    }
    loc
}
fn add(r: &mut Report, title: &str, app: &str, folder: PathBuf, size: u64, time: u32) {
    if app.is_empty() || title.is_empty() || app.len() > 320 {
        return;
    }
    let id = index(&mut r.games, 0, title, Store::Epic, format!("epic:{app}"));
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
            return;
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
}
fn library_cache(prod: &Path) -> Option<PathBuf> {
    latest(files(&prod.join("account")).map(|p| p.join("library-cache.json")))
}
pub(super) fn sources(eg: &Path, base: &Path, watch: &mut Vec<PathBuf>) {
    watch.push(eg.join("installations.jsonl"));
    watch.push(eg.join("cache/disk-size-cache.json"));
    watch.push(eg.join("settings/app-settings.json"));
    if let Some(path) = library_cache(&eg.join("cache/prod")) {
        watch.push(path.with_file_name("playtime-cache.json"));
        watch.push(path.with_file_name("collection-items-EGS_STATIC_FAV_COLLECTION.json"));
        watch.push(path);
    }
    watch.push(base.join("UnrealEngineLauncher/LauncherInstalled.dat"));
    watch.extend(
        files(&base.join("EpicGamesLauncher/Data/Manifests"))
            .filter(|p| p.extension().is_some_and(|e| e == "item")),
    );
}
pub(super) fn load(r: &mut Report, eg: &Path, base: &Path) {
    let prod = eg.join("cache/prod");
    let cache = json(&eg.join("cache/disk-size-cache.json"));
    let folders = locations(eg, r);
    let mut installations = HashMap::new();
    for line in read(&eg.join("installations.jsonl")).lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let full = format!(
            "{}:{}:{}",
            text(&row["namespace"]),
            text(&row["itemId"]),
            text(&row["artifactId"])
        );
        let path = PathBuf::from(text(&row["dir"]));
        let folder = if row["complete"] == true && path.is_absolute() && path.is_dir() {
            path
        } else {
            PathBuf::new()
        };
        installations.insert(full, folder);
    }
    let art_cache = json(&prod.join("product-art-cache.json"));
    if let Some(path) = library_cache(&prod) {
        let library = json(&path);
        let played = json(&path.with_file_name("playtime-cache.json"));
        let fav = json(&path.with_file_name("collection-items-EGS_STATIC_FAV_COLLECTION.json"));
        for item in library["items"].as_array().into_iter().flatten() {
            if item["recordType"] != "APPLICATION" || item["owned"] != true {
                continue;
            }
            let key = &item["appId"];
            let title = text(&item["title"]);
            let name = text(&key["appName"]);
            let app = format!(
                "{}:{}:{}",
                text(&key["namespaceId"]),
                text(&key["itemId"]),
                name
            );
            if name.is_empty() || title.is_empty() {
                continue;
            }
            let seconds = played["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| text(&v["artifactId"]).eq_ignore_ascii_case(name))
                .filter_map(|v| v["totalTime"].as_u64())
                .sum::<u64>();
            let size = cache["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|e| e["app_id"] == *key)
                .and_then(|e| e["bytes"].as_f64())
                .unwrap_or_default() as u64;
            let dir = installations.get(&app).cloned().unwrap_or_else(|| {
                folders
                    .iter()
                    .flat_map(|f| [f.join(name), f.join(title)])
                    .find(|p| p.join(".egstore").is_dir())
                    .unwrap_or_default()
            });
            let size = if dir.as_os_str().is_empty() { 0 } else { size };
            add(r, title, &app, dir, size, (seconds / 60) as u32);
            let Some(g) = r.games.iter_mut().find(|g| {
                g.sources
                    .iter()
                    .any(|s| s.target == Target::Epic(app.clone()))
            }) else {
                continue;
            };
            if fav["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|f| f["catalogId"] == key["itemId"])
            {
                r.favorites.push(g.uid.clone());
            }
            g.epic_slug = text(&item["productSlug"]).to_string();
            if g.epic_slug.is_empty() && title.eq_ignore_ascii_case("Fortnite") {
                g.epic_slug = "fortnite".into();
            }
            if g.key == "custom" {
                let slug = title.to_lowercase().replace(' ', "-");
                if let Some((_, entry)) = art_cache["entries"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .find(|(k, _)| k.ends_with(&format!(":{slug}")))
                {
                    g.epic_slug = slug.clone();
                    // Localize known public art only. Original links come from Epic's product cache.
                    let urls = ["portraitUrl", "landscapeUrl", "logoUrl"]
                        .map(|field| text(&entry["art"][field]).to_string());
                    if !urls[0].is_empty() {
                        g.key = art::remote(format!("epic-{slug}"), urls);
                    }
                }
            }
        }
    }
    let mut manifests: Vec<_> = files(&base.join("EpicGamesLauncher/Data/Manifests"))
        .filter(|p| p.extension().is_some_and(|e| e == "item"))
        .map(|p| json(&p))
        .collect();
    let installed = json(&base.join("UnrealEngineLauncher/LauncherInstalled.dat"));
    for entry in installed["InstallationList"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if !manifests.iter().any(|m| m["AppName"] == entry["AppName"]) {
            manifests.push(entry.clone())
        }
    }
    for m in manifests {
        let name = text(&m["AppName"]);
        let dir = PathBuf::from(text(&m["InstallLocation"]));
        if !dir.is_dir()
            || m["bIsIncompleteInstall"] == true
            || (!m["MainGameAppName"].is_null() && m["MainGameAppName"] != name)
        {
            continue;
        }
        let title = if m["DisplayName"].is_string() {
            text(&m["DisplayName"])
        } else {
            dir.file_name().and_then(|n| n.to_str()).unwrap_or(name)
        };
        let ns = m["CatalogNamespace"]
            .as_str()
            .unwrap_or_else(|| text(&m["NamespaceId"]));
        let item = m["CatalogItemId"]
            .as_str()
            .unwrap_or_else(|| text(&m["ItemId"]));
        let app = if ns.is_empty() || item.is_empty() {
            name.into()
        } else {
            format!("{ns}:{item}:{name}")
        };
        let size = m["InstallSize"].as_u64().unwrap_or_default();
        add(r, title, &app, dir.clone(), size, 0);
    }
}
