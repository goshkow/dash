use super::*;
use std::collections::{BTreeSet, HashSet};
const BASE: u64 = 76561197960265728;

// Valve's text files have one key per line. Only retain the whitelisted statistics below.
pub(super) fn visit(source: &str, mut field: impl FnMut(&[&str], &str, &str)) {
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

// The per-file key dictionary changes between appinfo shards. A tag list is a
// binary KeyValues object of int32 entries, ordered by Steam's relevance.
fn read_tags(b: &[u8], tags: &mut HashMap<u32, Vec<u32>>) {
    let header = b"appinfo\0appid\0common\0";
    let Some(dict) = b.windows(header.len()).position(|r| r == header) else {
        return;
    };
    let Some(idx) = b[dict..]
        .split(|c| *c == 0)
        .take(12000)
        .position(|k| k == b"store_tags")
    else {
        return;
    };
    let mut tag = [0u8; 5];
    tag[1..].copy_from_slice(&(idx as u32).to_le_bytes());
    let mut starts: Vec<_> = b
        .windows(14)
        .enumerate()
        .filter(|(_, r)| r.starts_with(&[2, 1, 0, 0, 0]) && r[9..] == [0, 2, 0, 0, 0])
        .map(|(off, _)| off)
        .collect();
    starts.push(b.len());
    for range in starts.windows(2) {
        let data = &b[range[0]..range[1]];
        if data.len() < 14 {
            continue;
        }
        let id = u32::from_le_bytes(data[5..9].try_into().unwrap());
        let Some(pos) = data.windows(5).position(|s| s == tag) else {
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
            tags.insert(id, list);
        }
    }
}
fn app_names(root: &Path, tags: &mut HashMap<u32, Vec<u32>>) -> HashMap<u32, String> {
    // Split appinfo format 0x0756442a. Use only appid/common/name records for games.
    let mut names = HashMap::new();
    for file in
        files(&root.join("appcache/appinfo")).filter(|f| f.extension().is_some_and(|s| s == "vdf"))
    {
        let Ok(b) = fs::read(file) else { continue };
        if !b.starts_with(&[42, 68, 86, 7]) {
            continue;
        }
        read_tags(&b, tags);
        let prefix = b"appinfo\0appid\0common\0";
        let name_key = b
            .windows(prefix.len())
            .position(|r| r == prefix)
            .and_then(|d| {
                b[d..]
                    .split(|c| *c == 0)
                    .take(1000)
                    .position(|k| k == b"name")
            })
            .unwrap_or(3) as u32;
        for (off, _) in b
            .windows(5)
            .enumerate()
            .filter(|(_, tag)| *tag == [2, 1, 0, 0, 0])
        {
            let Some(data) = b.get(off..).filter(|s| s.len() > 21) else {
                continue;
            };
            if data[9..15] != [0, 2, 0, 0, 0, 1] || data[15..19] != name_key.to_le_bytes() {
                continue;
            }
            let id = u32::from_le_bytes(data[5..9].try_into().unwrap());
            let Some(end) = data[19..].iter().take(256).position(|v| *v == 0) else {
                continue;
            };
            let after = &data[20 + end..];
            let common = &after[..after.len().min(160)];
            if !common
                .windows(6)
                .any(|s| s == b"\0Game\0" || s == b"\0Demo\0")
            {
                continue;
            }
            if let Ok(name) = std::str::from_utf8(&data[19..19 + end]) {
                names.insert(id, name.to_owned());
            }
        }
    }
    names
}

pub(super) fn artwork(root: &Path, id: u32, g: &mut Game) {
    let folder = root.join("appcache/librarycache").join(id.to_string());
    let mut pics: [Option<PathBuf>; 3] = Default::default();
    for path in files(&folder).flat_map(|p| files(&p)) {
        match path.file_name().and_then(|s| s.to_str()).unwrap_or("") {
            "library_capsule.jpg"
            | "library_600x900_russian.jpg"
            | "library_capsule_russian.jpg"
            | "library_600x900.jpg"
            | "library_600x900.png" => pics[0] = Some(path),
            "library_hero.jpg" => pics[1] = Some(path),
            "logo.png" => pics[2] = Some(path),
            _ => {}
        }
    }
    if g.key == "custom" {
        g.key = art::register(format!("steam-{id}"), pics);
    }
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
                earned: award["bAchieved"].as_bool().unwrap_or(false),
            });
        }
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
pub(super) fn libraries(root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![root.to_owned()];
    visit(
        &read(&root.join("steamapps/libraryfolders.vdf")),
        |_, k, v| {
            if k == "path" {
                let path = PathBuf::from(v.replace("\\\\", "\\"));
                if path.is_absolute() && !libs.contains(&path) {
                    libs.push(path);
                }
            }
        },
    );
    libs
}
pub(super) fn sources(root: &Path, active: u32, watch: &mut Vec<PathBuf>) {
    let user = profile(root, active);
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
    watch.push(root.join("steamapps/libraryfolders.vdf"));
    for lib in libraries(root) {
        watch.extend(
            files(&lib.join("steamapps")).filter(|p| p.extension().is_some_and(|s| s == "acf")),
        );
    }
}
fn collection_ids(value: &Value) -> impl Iterator<Item = u32> + '_ {
    value.as_array().into_iter().flatten().filter_map(|v| {
        v.as_u64()
            .and_then(|i| u32::try_from(i).ok())
            .or_else(|| v.as_str()?.parse().ok())
    })
}
pub(super) fn load(r: &mut Report, root: &Path, active: u32) {
    let user = profile(root, active);
    let libs = libraries(root);
    let mut installed = HashMap::new();
    let mut tags = HashMap::new();
    let mut names = app_names(root, &mut tags);
    let mut ids = BTreeSet::new();
    for lib in libs {
        for file in
            files(&lib.join("steamapps")).filter(|p| p.extension().is_some_and(|s| s == "acf"))
        {
            let (mut id, mut title, mut bytes, mut folder, mut flags, mut played) =
                (0, String::new(), 0, PathBuf::new(), 0, 0);
            visit(&read(&file), |stack, k, v| {
                if stack.len() == 1 {
                    match k {
                        "appid" => id = v.parse::<u32>().unwrap_or_default(),
                        "name" => title = v.into(),
                        "SizeOnDisk" => bytes = v.parse().unwrap_or_default(),
                        "installdir" => folder = lib.join("steamapps/common").join(v),
                        "StateFlags" => flags = v.parse::<u32>().unwrap_or_default(),
                        "LastPlayed" => played = v.parse::<u64>().unwrap_or_default(),
                        _ => {}
                    }
                }
            });
            if id == 0 || id == 228980 || title.is_empty() || flags & 4 == 0 || !folder.is_dir() {
                continue;
            }
            names.insert(id, title);
            ids.insert(id);
            installed.insert(id, (folder, bytes, played));
        }
    }
    r.user = profile_id(&user);
    let mut activity = HashMap::<u32, Activity>::new();
    let mut contacts = HashMap::<u32, (String, String)>::new();
    visit(&read(&user.join("config/localconfig.vdf")), |s, k, v| {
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
    if let Some((name, hash)) = contacts.remove(&account_id(&user)) {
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
    for suffix in ["modified.json", "json"] {
        let col = json(&user.join(format!(
            "config/cloudstorage/cloud-storage-namespace-1.{suffix}"
        )));
        for row in col.as_array().into_iter().flatten() {
            let key = text(&row[0]);
            if !key.starts_with("user-collections.") || !seen.insert(key.to_owned()) {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(text(&row[1]["value"])) else {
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
                for &id in &ids {
                    if (!installed_filter || installed.contains_key(&id))
                        && !removed.contains(&id)
                        && names
                            .get(&id)
                            .is_some_and(|n| n.to_lowercase().contains(&search))
                        && !added.contains(&id)
                    {
                        added.push(id);
                    }
                }
            }
            ids.extend(&added);
            collections.push((name.to_owned(), key.ends_with(".favorite"), added));
        }
    }
    let mut uid = HashMap::new();
    for id in ids {
        if id == 0 || id == 228980 {
            continue;
        }
        let title = names.get(&id).cloned().or_else(|| {
            r.games
                .iter()
                .find(|g| g.steam == id)
                .map(|g| g.title.clone())
        });
        let Some(title) = title else { continue };
        let i = index(
            &mut r.games,
            id,
            &title,
            Store::Steam,
            format!("steam:{id}"),
        );
        let g = &mut r.games[i];
        let (dir, bytes, last) = installed.remove(&id).unwrap_or_default();
        attach(
            g,
            Launch {
                target: Target::Steam(id),
                dir,
                bytes,
            },
        );
        let a = activity.remove(&id).unwrap_or_default();
        g.time = a.time;
        g.stamp = a.last.max(last);
        g.recent = a.recent;
        uid.insert(id, g.uid.clone());
        artwork(root, id, g);
        badges(&user, root, id, g);
    }
    for g in &mut r.games {
        if let Some(ids) = tags.remove(&g.steam) {
            g.tags = ids;
        }
    }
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
    let mut tags = HashMap::new();
    read_tags(&blob, &mut tags);
    assert!(!tags.contains_key(&42));
    assert_eq!(tags[&43], vec![1718]);
}
