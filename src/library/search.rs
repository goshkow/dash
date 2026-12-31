//! Public catalogue lookups only. No account IDs or credentials are sent.
use super::*;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

#[derive(Default, Debug, Clone)]
pub struct Match {
    pub title: String,
    pub steam: Option<(u32, String)>,
    pub epic: bool,
    pub epic_slug: String,
    pub ambiguous: bool,
    pub image: String,
}
#[derive(Default, Clone)]
pub struct Results {
    pub rows: Vec<Match>,
    pub steam_ok: bool,
    pub epic_ok: bool,
}
// Keep word boundaries: "red dead" and "reddead" can produce different hits.
pub(crate) fn cache_key(query: &str) -> String {
    query.trim().to_lowercase()
}
fn encoded(q: &str) -> String {
    url::form_urlencoded::byte_serialize(q.as_bytes()).collect()
}
pub fn epic_uri(title: &str, slug: &str) -> String {
    // A title alone does not identify a product or edition. Opening a link
    // must not block the UI while the public catalogue is loading.
    if let Some(slug) = crate::epic_product::normalized_slug(slug) {
        format!("https://store.epicgames.com/ru/p/{slug}")
    } else {
        format!("https://store.epicgames.com/ru/browse?q={}", encoded(title))
    }
}
#[test]
fn epic_links_preserve_the_selected_edition_and_never_guess_from_a_title() {
    assert_eq!(
        epic_uri("Alan Wake II", "/p/other--deluxe/home"),
        "https://store.epicgames.com/ru/p/other--deluxe"
    );
    for unknown in ["", "other--", "../other", "other?ref=123"] {
        assert_eq!(
            epic_uri("Fortnite", unknown),
            "https://store.epicgames.com/ru/browse?q=Fortnite"
        );
    }
    assert!(epic_uri("Title & DLC", "").ends_with("?q=Title+%26+DLC"));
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
    keys: std::sync::Arc<HashSet<String>>,
    items: Option<Vec<Product>>,
    loaded: Option<std::time::Instant>,
    retry_at: Option<std::time::Instant>,
}

// Exclude names shared by several product pages even if only one of them
// makes the first page of search results.
fn unique_keys(items: &[Product]) -> HashSet<String> {
    let mut pages = HashMap::new();
    let mut conflicts = HashSet::new();
    for product in items {
        if !product.slug.is_empty()
            && pages
                .insert(&product.key, &product.slug)
                .is_some_and(|old| !old.eq_ignore_ascii_case(&product.slug))
        {
            conflicts.insert(&product.key);
        }
    }
    items
        .iter()
        .filter(|p| !conflicts.contains(&p.key))
        .map(|p| p.key.clone())
        .collect()
}

static INDEX: OnceLock<Mutex<Index>> = OnceLock::new();
fn products() -> Option<std::sync::MutexGuard<'static, Index>> {
    let mut index = INDEX.get_or_init(Default::default).lock().ok()?;
    if index
        .retry_at
        .is_some_and(|t| t > std::time::Instant::now())
    {
        return Some(index);
    }
    if index
        .loaded
        .is_none_or(|stamp| stamp.elapsed().as_secs() >= 86400)
    {
        if let Some(items) = epic_index() {
            index.keys = std::sync::Arc::new(unique_keys(&items));
            index.items = Some(items);
            index.loaded = Some(std::time::Instant::now());
            index.retry_at = None;
        } else {
            // Different rows share the same optional index. Back off as a
            // group if the community mirror is offline.
            index.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
        }
    }
    Some(index)
}
pub fn catalog_keys() -> std::sync::Arc<std::collections::HashSet<String>> {
    products()
        .map(|index| index.keys.clone())
        .unwrap_or_default()
}
fn epic_hits<'a>(items: &'a [Product], text: &str, key: &str) -> Vec<&'a Product> {
    // Keep the original contiguous match first. Incomplete titles can have
    // words missing in the middle or the series and subtitle in reverse.
    let words: Vec<_> = text
        .split_whitespace()
        .map(crate::model::normalize)
        .filter(|s| !s.is_empty())
        .collect();
    let loose = words.len() > 1 && words.iter().any(|s| s.chars().count() > 1);
    let mut rows: Vec<_> = items
        .iter()
        .filter(|p| p.key.contains(key) || loose && words.iter().all(|w| p.key.contains(w)))
        .collect();
    rows.sort_by_cached_key(|p| (!p.key.starts_with(key), !p.key.contains(key), p.key.len()));
    rows
}
fn epic(text: &str, key: &str) -> Option<Vec<Match>> {
    let index = products()?;
    let rows = epic_hits(index.items.as_ref()?, text, key);
    Some(
        rows.into_iter()
            .take(32)
            .map(|p| Match {
                title: p.title.clone(),
                epic: true,
                epic_slug: p.slug.clone(),
                ambiguous: !index.keys.contains(&p.key),
                image: p.image.clone(),
                steam: None,
            })
            .collect(),
    )
}
fn steam(q: &str, cc: &str) -> Option<Vec<Match>> {
    steam_search(q, cc, false)
}

fn steam_search(q: &str, cc: &str, catalog_title: bool) -> Option<Vec<Match>> {
    let path = format!("/api/storesearch/?term={}&cc={cc}&l=russian", encoded(q));
    let data: Value = if catalog_title {
        network::storefront_get("store.steampowered.com", &path)?
    } else {
        serde_json::from_slice(&native::fetch("store.steampowered.com", &path, false)?).ok()?
    };
    Some(
        data["items"]
            .as_array()?
            .iter()
            .filter_map(|v| {
                if v["type"] != "app" {
                    return None;
                }
                let id = u32::try_from(v["id"].as_u64()?).ok()?;
                if !is_steam_game_id(id) {
                    return None;
                }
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
                    image,
                    ..Default::default()
                })
            })
            .collect(),
    )
}
pub fn counterpart(title: &str, steam_id: u32, region: Region) -> (u32, String) {
    let id = if !region.includes(Store::Steam) || steam_id != 0 && !is_steam_game_id(steam_id) {
        0
    } else if steam_id != 0 {
        steam_id
    } else {
        steam_by_title(title, region.steam(), &crate::model::normalize(title))
            .and_then(|r| r.steam)
            .map_or(0, |p| p.0)
    };
    (
        id,
        if region.includes(Store::Epic) {
            slug(title).unwrap_or_default()
        } else {
            String::new()
        },
    )
}
pub fn slug(title: &str) -> Option<String> {
    let key = crate::model::normalize(title);
    let index = products()?;
    if !index.keys.contains(&key) {
        return None;
    }
    index
        .items
        .as_ref()?
        .iter()
        .find(|p| p.key == key && !p.slug.is_empty())
        .map(|p| p.slug.clone())
}
// Dedupe within each provider as well as across the two searches. The Steam
// entry carries the app id and price, Epic can supply missing capsule art.
fn combine(
    steam: Option<Vec<Match>>,
    epic: Option<Vec<Match>>,
    epic_keys: &HashSet<String>,
) -> Results {
    let mut result = Results {
        steam_ok: steam.is_some(),
        epic_ok: epic.is_some(),
        rows: Vec::new(),
    };
    let rows = steam
        .into_iter()
        .flatten()
        .chain(epic.into_iter().flatten())
        .map(|item| (crate::model::normalize(&item.title), item))
        .filter(|(key, _)| !key.is_empty())
        .collect::<Vec<_>>();
    // Merge a name only when it maps to at most one product per store.
    // Otherwise keep the explicit IDs and never infer a checkout counterpart.
    let mut ambiguous = HashSet::new();
    let mut apps = HashMap::new();
    let mut pages = HashMap::new();
    for (key, item) in &rows {
        if item.ambiguous
            || item
                .steam
                .as_ref()
                .is_some_and(|(id, _)| apps.insert(key, *id).is_some_and(|old| old != *id))
            || (!item.epic_slug.is_empty()
                && pages
                    .insert(key, &item.epic_slug)
                    .is_some_and(|old| !old.eq_ignore_ascii_case(&item.epic_slug)))
        {
            ambiguous.insert(key.clone());
        }
    }
    let mut seen = HashMap::<_, usize>::new();
    for (key, mut item) in rows {
        item.ambiguous = ambiguous.contains(&key);
        item.epic |= !item.ambiguous && epic_keys.contains(&key);
        let edition = item.ambiguous.then(|| {
            (
                item.steam.as_ref().map(|p| p.0),
                item.epic_slug.to_ascii_lowercase(),
            )
        });
        let identity = (key, edition);
        if let Some(&n) = seen.get(&identity) {
            let existing = &mut result.rows[n];
            existing.epic |= item.epic;
            if existing.epic_slug.is_empty() {
                existing.epic_slug = item.epic_slug;
            }
            if existing.image.is_empty() {
                existing.image = item.image;
            }
        } else {
            seen.insert(identity, result.rows.len());
            result.rows.push(item);
        }
    }
    result
}
#[cfg(test)]
pub fn find(text: &str, region: Region) -> Results {
    find_stream(text, region, |_| {})
}
pub fn find_stream(text: &str, region: Region, publish: impl Fn(&Results)) -> Results {
    let use_steam = region.includes(Store::Steam);
    let use_epic = region.includes(Store::Epic);
    let key = crate::model::normalize(text);
    if key.is_empty() {
        return Results::default();
    }
    let (steam, epic) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            if use_steam {
                steam(text, region.steam())
            } else {
                Some(vec![])
            }
        });
        let e = if use_epic {
            epic(text, &key)
        } else {
            Some(vec![])
        };
        (a.join().unwrap_or(None), e)
    });
    let epic_keys = if use_epic && use_steam {
        catalog_keys()
    } else {
        Default::default()
    };
    let mut out = combine(steam, epic, &epic_keys);
    // Prefer a complete title when Steam's substring query returned only DLC.
    if use_steam
        && !out
            .rows
            .iter()
            .any(|r| r.steam.is_some() && crate::model::normalize(&r.title) == key)
    {
        if let Some(exact) = out.rows.iter_mut().find(|r| {
            r.epic && !r.ambiguous && crate::model::normalize(&r.title) == key && r.title != text
        }) {
            if let Some(steam_hit) = steam_by_title(&exact.title, region.steam(), &key) {
                exact.steam = steam_hit.steam;
                if !steam_hit.image.is_empty() {
                    exact.image = steam_hit.image;
                }
            }
        }
    }
    out.rows.sort_by_cached_key(|p| {
        let v = crate::model::normalize(&p.title);
        (v != key, !v.starts_with(&key), !v.contains(&key), v.len())
    });
    publish(&out);
    let ids: Vec<_> = out
        .rows
        .iter()
        .filter_map(|r| r.steam.as_ref().map(|s| s.0))
        .collect();
    if ids.is_empty() {
        return out;
    }
    for item in network::browse_items(&ids, region.steam()) {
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
    let mut hits = steam_search(title, cc, true)?
        .into_iter()
        .filter(|hit| crate::model::normalize(&hit.title) == key);
    let first = hits.next()?;
    let id = first.steam.as_ref()?.0;
    hits.all(|hit| hit.steam.is_some_and(|p| p.0 == id))
        .then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn epic_words_can_skip_a_subtitle_without_changing_title_identity() {
        let items =
            ["Wild — The Hunt", "Wild", "Wild Hunt Deluxe", "Wild Hunt"].map(|title| Product {
                slug: String::new(),
                key: crate::model::normalize(title),
                title: title.into(),
                image: String::new(),
            });
        let titles = |q| {
            epic_hits(&items, q, &crate::model::normalize(q))
                .into_iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles("wild HUNT"),
            ["Wild Hunt", "Wild Hunt Deluxe", "Wild — The Hunt"]
        );
        assert_eq!(titles("hunt wild").len(), 3);
        assert_eq!(titles("wildhunt").len(), 2);
        assert_ne!(cache_key("wild hunt"), cache_key("wildhunt"));
        assert_eq!(cache_key("  Wild Hunt "), cache_key("wild hunt"));
        assert!(titles("wild wolf").is_empty());
    }

    #[test]
    fn search_coalesces_normalized_hits_without_losing_source() {
        let one = Match {
            title: "Game® II".into(),
            steam: Some((107, "195 ₴".into())),
            ..Default::default()
        };
        let two = Match {
            title: "Game II Standard Edition".into(),
            image: "cover".into(),
            epic: true,
            epic_slug: "game-ii".into(),
            ..Default::default()
        };
        let result = combine(
            Some(vec![one.clone(), one]),
            Some(vec![two.clone(), two]),
            &Default::default(),
        );
        assert_eq!(result.rows.len(), 1);
        assert!(result.rows[0].epic);
        assert_eq!(result.rows[0].steam, Some((107, "195 ₴".into())));
        assert_eq!(result.rows[0].image, "cover");
        assert_eq!(result.rows[0].epic_slug, "game-ii");
        assert!(!result.rows[0].ambiguous);
    }

    #[test]
    fn same_title_keeps_distinct_checkout_pages_and_steam_ids() {
        let steam = |id| Match {
            title: "Orbit".into(),
            steam: Some((id, "10 EUR".into())),
            ..Default::default()
        };
        let epic = |slug: &str| Match {
            title: "Orbit".into(),
            epic: true,
            epic_slug: slug.to_owned(),
            ..Default::default()
        };
        let result = combine(
            Some(vec![steam(101), steam(101), steam(102)]),
            Some(vec![epic("base"), epic("complete"), epic("base")]),
            &HashSet::from(["orbit".into()]),
        );
        assert_eq!(result.rows.len(), 4);
        assert!(result
            .rows
            .iter()
            .all(|row| row.ambiguous && row.epic != row.steam.is_some()));
        assert_eq!(result.rows[2].epic_slug, "base");
        assert_eq!(result.rows[3].epic_slug, "complete");
        let result = combine(
            Some(vec![steam(101)]),
            Some(vec![epic("complete"), epic("base")]),
            &Default::default(),
        );
        assert_eq!(result.rows.len(), 3);
        assert!(!result.rows[0].epic);
        assert_eq!(result.rows[1].epic_slug, "complete");
        assert_eq!(result.rows[2].epic_slug, "base");
    }

    #[test]
    fn ambiguity_is_detected_before_truncating_the_epic_results() {
        let product = |key: &str, slug: &str| Product {
            slug: slug.into(),
            key: key.into(),
            title: key.into(),
            image: String::new(),
        };
        let keys = unique_keys(&[
            product("orbit", "orbit-classic"),
            product("orbit", "orbit-remake"),
            product("terra", "terra"),
            product("terra", "TERRA"),
        ]);
        assert_eq!(keys, HashSet::from(["terra".into()]));
    }
    #[test]
    fn missing_provider_does_not_drop_the_other() {
        let item = Match {
            title: "Terrarium".into(),
            epic: true,
            ..Default::default()
        };
        let result = combine(None, Some(vec![item]), &Default::default());
        assert!(!result.steam_ok && result.epic_ok && result.rows.len() == 1);
        assert!(result.rows[0].steam.is_none());
    }
}
