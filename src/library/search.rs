//! Public catalogue lookups only. No account IDs or credentials are sent.
use super::*;
use std::sync::{Mutex, OnceLock};

#[derive(Default, Debug, Clone)]
pub struct Match {
    pub title: String,
    pub steam: Option<(u32, String)>,
    pub epic: bool,
    pub image: String,
}
#[derive(Default, Clone)]
pub struct Results {
    pub rows: Vec<Match>,
    pub steam_ok: bool,
    pub epic_ok: bool,
}
fn encoded(q: &str) -> String {
    url::form_urlencoded::byte_serialize(q.as_bytes()).collect()
}
pub fn epic_uri(title: &str, slug: &str) -> String {
    let slug = match crate::model::normalize(title).as_str() {
        "deadbydaylight" => "dead-by-daylight",
        "thewitcher3wildhunt" | "thewitcher3" => "the-witcher-3-wild-hunt",
        "alanwake2" => "alan-wake-2",
        "fortnite" => "fortnite",
        "cyberpunk2077" => "cyberpunk-2077",
        "reddeadredemption2" => "red-dead-redemption-2",
        "alanwake" => "alan-wake",
        _ => slug.trim_end_matches("/home"),
    };
    if !slug.is_empty() && slug.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        format!("com.epicgames.launcher://store/product/{slug}")
    } else {
        format!("com.epicgames.launcher://store/browse?q={}", encoded(title))
    }
}
struct Product {
    slug: String,
    key: String,
    title: String,
    image: String,
}
fn epic_index() -> Option<Vec<Product>> {
    // Public community index, cached for a day. It has no trustworthy regional price.
    let path = data_path().join("epic-catalog.json");
    let fresh = path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age.as_secs() < 86400);
    let parse = |bytes: &[u8]| -> Option<Vec<Product>> {
        let json: Value = serde_json::from_slice(bytes).ok()?;
        let entries: Vec<_> = json
            .as_array()?
            .iter()
            .filter_map(|row| {
                let v = &row[1];
                let name = v["name"].as_str()?.trim();
                if v["type"] != "game" || name.is_empty() || name.len() > 320 {
                    return None;
                }
                Some(Product {
                    slug: text(&v["href"])
                        .split_once("/p/")
                        .map(|(_, v)| v.split(['?', '#', '/']).next().unwrap_or_default())
                        .unwrap_or_default()
                        .into(),
                    key: crate::model::normalize(name),
                    title: name.into(),
                    image: text(&v["image"]).into(),
                })
            })
            .collect();
        (!entries.is_empty()).then_some(entries)
    };
    if !fresh {
        if let Some(buf) = native::fetch(
            "raw.githubusercontent.com",
            "/Ephellon/game-store-catalog/main/epic/!.json",
            false,
        ) {
            if let Some(rows) = parse(&buf) {
                let _ = fs::create_dir_all(data_path());
                let _ = fs::write(&path, buf);
                return Some(rows);
            }
        }
    }
    parse(&fs::read(path).ok()?)
}
#[derive(Default)]
struct Index {
    keys: std::sync::Arc<std::collections::HashSet<String>>,
    items: Option<Vec<Product>>,
    loaded: Option<std::time::Instant>,
}
static INDEX: OnceLock<Mutex<Index>> = OnceLock::new();
fn products() -> Option<std::sync::MutexGuard<'static, Index>> {
    let mut index = INDEX.get_or_init(Default::default).lock().ok()?;
    if index
        .loaded
        .is_none_or(|stamp| stamp.elapsed().as_secs() >= 86400)
    {
        if let Some(items) = epic_index() {
            index.keys = std::sync::Arc::new(items.iter().map(|p| p.key.clone()).collect());
            index.items = Some(items);
            index.loaded = Some(std::time::Instant::now());
        }
    }
    Some(index)
}
pub fn catalog_keys() -> std::sync::Arc<std::collections::HashSet<String>> {
    products()
        .map(|index| index.keys.clone())
        .unwrap_or_default()
}
fn epic(q: &str) -> Option<Vec<Match>> {
    let index = products()?;
    let mut rows: Vec<_> = index
        .items
        .as_ref()?
        .iter()
        .filter(|row| row.key.contains(q))
        .collect();
    rows.sort_by_key(|row| (!row.key.starts_with(q), row.key.len()));
    Some(
        rows.into_iter()
            .take(32)
            .map(|p| Match {
                title: p.title.clone(),
                epic: true,
                image: p.image.clone(),
                steam: None,
            })
            .collect(),
    )
}
fn steam(q: &str, cc: &str) -> Option<Vec<Match>> {
    let path = format!("/api/storesearch/?term={}&cc={cc}&l=russian", encoded(q));
    let data: Value =
        serde_json::from_slice(&native::fetch("store.steampowered.com", &path, false)?).ok()?;
    Some(
        data["items"]
            .as_array()?
            .iter()
            .filter_map(|v| {
                if v["type"] != "app" {
                    return None;
                }
                let id = u32::try_from(v["id"].as_u64()?).ok()?;
                let title = v["name"].as_str()?.to_owned();
                let cost = network::steam_amount(
                    cc,
                    &v["price"]["final"],
                    text(&v["price"]["currency"]),
                    "",
                )
                .unwrap_or_else(|| "В Steam".into());
                let pic = text(&v["tiny_image"]);
                let base = pic.rsplit_once('/').map(|(s, _)| s).unwrap_or_default();
                let image = if base.is_empty() {
                    String::new()
                } else {
                    format!("{base}/header.jpg")
                };
                Some(Match {
                    title,
                    steam: Some((id, cost)),
                    epic: false,
                    image,
                })
            })
            .collect(),
    )
}
pub fn counterpart(title: &str, steam_id: u32, region: Region) -> (u32, String) {
    let key = crate::model::normalize(title);
    let id = if steam_id != 0 {
        steam_id
    } else {
        steam(title, region.steam())
            .into_iter()
            .flatten()
            .find(|r| crate::model::normalize(&r.title) == key)
            .and_then(|r| r.steam)
            .map_or(0, |p| p.0)
    };
    (id, slug(title).unwrap_or_default())
}
pub fn slug(title: &str) -> Option<String> {
    let key = crate::model::normalize(title);
    let index = products()?;
    index
        .items
        .as_ref()?
        .iter()
        .find(|p| p.key == key && !p.slug.is_empty())
        .map(|p| p.slug.clone())
}
#[cfg(test)]
pub fn find(text: &str, region: Region) -> Results {
    find_stream(text, region, |_| {})
}
pub fn find_stream(text: &str, region: Region, publish: impl Fn(&Results)) -> Results {
    let cc = region.steam();
    let key = crate::model::normalize(text);
    if key.is_empty() {
        return Results::default();
    }
    let (steam, epic) = std::thread::scope(|s| {
        let a = s.spawn(|| steam(text, cc));
        let e = epic(&key);
        (a.join().unwrap_or(None), e)
    });
    let mut out = Results {
        steam_ok: steam.is_some(),
        epic_ok: epic.is_some(),
        rows: steam.unwrap_or_default(),
    };
    let epic_keys = catalog_keys();
    for r in &mut out.rows {
        r.epic |= epic_keys.contains(&crate::model::normalize(&r.title));
    }
    for row in epic.unwrap_or_default() {
        if let Some(both) = out
            .rows
            .iter_mut()
            .find(|r| crate::model::normalize(&r.title) == crate::model::normalize(&row.title))
        {
            both.epic = true;
            if both.image.is_empty() {
                both.image = row.image;
            }
        } else {
            out.rows.push(row)
        }
    }
    // Prefer a complete title when Steam's substring query returned only DLC.
    if !out
        .rows
        .iter()
        .any(|r| r.steam.is_some() && crate::model::normalize(&r.title) == key)
    {
        if let Some(exact) = out
            .rows
            .iter_mut()
            .find(|r| r.epic && crate::model::normalize(&r.title) == key && r.title != text)
        {
            if let Some(steam_hit) = steam_by_title(&exact.title, cc, &key) {
                exact.steam = steam_hit.steam;
                if !steam_hit.image.is_empty() {
                    exact.image = steam_hit.image;
                }
            }
        }
    }
    out.rows.sort_by_key(|p| {
        let v = crate::model::normalize(&p.title);
        (v != key, !v.starts_with(&key), !v.contains(&key), v.len())
    });
    publish(&out);
    let ids: Vec<_> = out
        .rows
        .iter()
        .filter_map(|r| r.steam.as_ref().map(|s| s.0))
        .collect();
    for item in network::browse_items(&ids, cc) {
        if let Some(r) = out
            .rows
            .iter_mut()
            .find(|r| r.steam.as_ref().is_some_and(|s| item["appid"] == s.0))
        {
            if let Some(url) = network::asset(&item, &["main_capsule", "header", "small_capsule"]) {
                r.image = url;
            }
        }
    }
    out
}

pub(super) fn steam_by_title(title: &str, cc: &str, key: &str) -> Option<Match> {
    steam(title, cc)?
        .into_iter()
        .find(|hit| crate::model::normalize(&hit.title) == key)
}
