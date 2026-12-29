use super::{asset, browse_items, data_path};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const COVER: &[&str] = &["library_capsule_2x", "library_capsule"];
const HERO: &[&str] = &["library_hero_2x", "library_hero"];
const LOGO: &[&str] = &["library_logo_2x", "library_logo", "logo"];
const WIDE: &[&str] = &["main_capsule_2x", "header_2x", "main_capsule", "header"];

pub(super) fn card_image(item: &Value) -> Option<String> {
    asset(item, WIDE).or_else(|| asset(item, HERO))
}
// Only library heroes are designed for a separate logo. Store capsules
// already contain their own lettering.
pub(super) fn store_urls(item: &Value, id: u32) -> [Vec<String>; 3] {
    let mut urls = from_item(item, id).urls;
    if !HERO
        .iter()
        .any(|key| item["assets"][*key].as_str().is_some_and(|s| !s.is_empty()))
    {
        urls[2].clear();
    } else if urls[2].is_empty() {
        urls[2].push(app_url(id, "logo.png"));
    }
    urls
}

pub(crate) fn app_url(id: u32, file: &str) -> String {
    format!("https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{id}/{file}")
}

// Missing Steam slots often return a valid-looking placeholder on every
// request. Coalesce retries across Hero, Soft, logo and store-card workers,
// while still checking the disk before this short, process-local cooldown.
pub(super) fn retry_missing<T>(id: u64, fetch: impl FnOnce() -> Option<T>) -> Option<T> {
    use std::{
        collections::HashMap,
        sync::{LazyLock, Mutex},
        time::{Duration, Instant},
    };
    static MISSING: LazyLock<Mutex<HashMap<u64, Instant>>> = LazyLock::new(Default::default);
    let mut missing = MISSING.lock().unwrap_or_else(|e| e.into_inner());
    if missing
        .get(&id)
        .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
    {
        return None;
    }
    missing.remove(&id);
    drop(missing);
    let value = fetch();
    if value.is_none() {
        let mut missing = MISSING.lock().unwrap_or_else(|e| e.into_inner());
        if missing.len() >= 1024 {
            missing.clear();
        }
        missing.insert(id, Instant::now());
    }
    value
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct SteamArt {
    pub(crate) urls: [Vec<String>; 3],
    pub(crate) parent: Option<u32>,
}

fn from_item(item: &Value, id: u32) -> SteamArt {
    let list = |keys: &[&str]| {
        keys.iter()
            .filter_map(|&key| asset(item, &[key]))
            .collect::<Vec<_>>()
    };
    let mut hero = list(HERO);
    hero.extend(list(WIDE));
    let parent = item["parent_appid"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n != 0 && n != id);
    SteamArt {
        urls: [list(COVER), hero, list(LOGO)],
        parent,
    }
}

fn art_index(id: u32) -> PathBuf {
    data_path().join("art").join(format!("steam-{id}.json"))
}

pub(super) fn persist(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.persist(path)?;
    Ok(())
}

// The old index retained only the first matching URL (often a small capsule).
// Keep it as an offline fallback but let GetItems refresh it on the next miss.
pub(crate) fn cached_steam_art(id: u32) -> Option<(SteamArt, bool)> {
    let path = art_index(id);
    let meta = path.metadata().ok()?;
    if meta.len() > 64 * 1024 {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    if let Ok(art) = serde_json::from_slice(&bytes) {
        let fresh = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age.as_secs() < 7 * 86400);
        return Some((art, fresh));
    }
    let urls: [String; 3] = serde_json::from_slice(&bytes).ok()?;
    Some((
        SteamArt {
            urls: urls.map(|s| vec![s]),
            parent: None,
        },
        false,
    ))
}

pub(crate) fn steam_art(id: u32) -> Option<SteamArt> {
    let item = browse_items(&[id], "us")
        .into_iter()
        .find(|v| v["appid"].as_u64() == Some(id as u64))?;
    let art = from_item(&item, id);
    if art.parent.is_none() && art.urls.iter().all(Vec::is_empty) {
        return None;
    }
    if let Ok(data) = serde_json::to_vec(&art) {
        let _ = persist(&art_index(id), &data);
    }
    Some(art)
}

// Some publishers register only the client version of an asset. Use the
// existing public catalog fallback for these versioned names, never a URL
// supplied by the catalog itself.
pub(crate) fn hashed_art(id: u32, slot: usize) -> Vec<String> {
    const HOST: &str = "api.steamcmd.net";
    let path = format!("/v1/info/{id}");
    let key = super::document_key(HOST, &path);
    let file = data_path().join("store-v2").join(format!("{key:x}.json"));
    // The store often has no logo, even for major releases. If there is
    // no catalog entry on disk, ask Steam for public client metadata first.
    // Avoid waiting for a third-party service before trying the actual CDN.
    if slot == 2 && !file.exists() {
        if let Some(paths) = steam_client_logos(id) {
            return paths;
        }
    }
    // A client-only logo can outlive the 24-hour metadata TTL. Keep the
    // last validated paths if a refresh times out or returns an error page.
    // Price and account data never use this fallback.
    let current = super::storefront_cached(HOST, &path, || {
        let bytes = crate::native::fetch(HOST, &path, false)?;
        let response = serde_json::from_slice(&bytes).ok()?;
        client_assets(&response, id).map(|_| bytes)
    });
    client_art_or_cached(id, slot, current, || {
        super::read_document(&file, HOST, &path)
    })
}

// Only retain the logo filenames. No credentials, account state or raw
// application metadata are needed to render a wordmark.
fn pics_logo_data(id: u32, bytes: &[u8]) -> Option<Value> {
    fn field<'a>(
        node: &'a keyvalues_parser::Obj<'_>,
        name: &str,
    ) -> Option<&'a keyvalues_parser::Value<'a>> {
        let mut fields = node
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .flat_map(|(_, fields)| fields.iter());
        let first = fields.next()?;
        fields.next().is_none().then_some(first)
    }
    let raw = std::str::from_utf8(bytes)
        .ok()?
        .trim_end_matches('\0')
        .trim_start_matches('\u{feff}');
    let kv = keyvalues_parser::parse(raw).ok()?;
    if !kv.key.eq_ignore_ascii_case("appinfo") || !kv.bases.is_empty() {
        return None;
    }
    let root = kv.value.get_obj()?;
    if field(root, "appid")?.get_str()?.parse::<u32>().ok()? != id {
        return None;
    }
    let mut node = root;
    for key in ["common", "library_assets_full", "library_logo"] {
        node = field(node, key)?.get_obj()?;
    }
    let mut assets = serde_json::json!({"library_logo":{}});
    for variant in ["image2x", "image"] {
        let Some(locales) = field(node, variant).and_then(|v| v.get_obj()) else {
            continue;
        };
        for language in ["russian", "english"] {
            if let Some(file) = field(locales, language).and_then(|v| v.get_str()) {
                assets["library_logo"][variant][language] = Value::String(file.into());
            }
        }
    }
    (!client_urls(&assets, id, 2).is_empty()).then_some(assets)
}

fn steam_client_logos(id: u32) -> Option<Vec<String>> {
    use std::{sync::Mutex, time::Duration};
    // Never queue a catalog of CM logins behind a single missing image.
    static READER: Mutex<()> = Mutex::new(());
    let path = data_path().join("art").join(format!("wordmark-{id}.json"));
    let cached = path
        .metadata()
        .ok()
        .filter(|m| m.len() <= 4096)
        .and_then(|m| {
            let file: Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
            let urls = client_urls(&file, id, 2);
            let fresh = m.modified().ok()?.elapsed().ok()? < Duration::from_secs(7 * 86400);
            (!urls.is_empty()).then_some((urls, fresh))
        });
    if let Some((urls, true)) = &cached {
        return Some(urls.clone());
    }
    let fetch = || {
        let _reader = READER.try_lock().ok()?;
        let data = crate::install::public_game_info(id)?;
        let files = pics_logo_data(id, &data)?;
        let _ = persist(&path, &serde_json::to_vec(&files).ok()?);
        Some(client_urls(&files, id, 2))
    };
    retry_missing(0xfafe_0000_0000_0000 | id as u64, fetch).or_else(|| cached.map(|(urls, _)| urls))
}

fn client_assets(data: &Value, id: u32) -> Option<&Value> {
    let assets = &data["data"][id.to_string()]["common"]["library_assets_full"];
    assets
        .as_object()
        .is_some_and(|o| !o.is_empty())
        .then_some(assets)
}

fn client_art_or_cached(
    id: u32,
    slot: usize,
    current: Option<Value>,
    cached: impl FnOnce() -> Option<Value>,
) -> Vec<String> {
    let urls = |data: Value| client_assets(&data, id).map(|a| client_urls(a, id, slot));
    current
        .and_then(urls)
        .or_else(|| cached().and_then(urls))
        .unwrap_or_default()
}

fn client_urls(assets: &Value, id: u32, slot: usize) -> Vec<String> {
    let entry = &assets[["library_capsule", "library_hero", "library_logo"][slot]];
    let mut urls = Vec::new();
    for size in ["image2x", "image"] {
        for lang in ["russian", "english"] {
            let Some(file) = entry[size][lang].as_str() else {
                continue;
            };
            if file.len() < 150
                && !file.contains("..")
                && !file.starts_with('/')
                && file
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
                && matches!(
                    file.rsplit_once('.').map(|s| s.1),
                    Some("png" | "jpg" | "jpeg" | "webp" | "avif")
                )
            {
                urls.push(app_url(id, file));
            }
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steam_client_only_logos_preserve_resolution_and_identity() {
        let doc = br#""appinfo" { "appid" "42" "common" { "library_assets_full" {
            "library_logo" { "image2x" { "english" "abc/logo_2x.png" "russian" "../bad.png" }
             "image" { "russian" "xyz/logo.png" "english" "https://example.com/x.png" } } } } }"#;
        assert!(pics_logo_data(43, doc).is_none());
        let data = pics_logo_data(42, doc).unwrap();
        assert_eq!(
            client_urls(&data, 42, 2),
            vec![app_url(42, "abc/logo_2x.png"), app_url(42, "xyz/logo.png")]
        );
    }

    #[test]
    fn missing_url_cooldown_does_not_block_a_different_variant() {
        let id = 0xffc0_ffee_4141_1010;
        assert_eq!(retry_missing(id, || None::<u8>), None);
        assert_eq!(
            retry_missing(id, || panic!("duplicate download")),
            None::<u8>
        );
        assert_eq!(retry_missing(id + 1, || Some(4)), Some(4));
    }

    #[test]
    fn heroes_and_cards_prefer_their_own_double_size_asset() {
        let v = json!({
        "appid":42, "parent_appid":17, "assets":{
            "asset_url_format":"steam/apps/42/${FILENAME}",
            "library_hero":"a/h.jpg", "library_hero_2x":"a/h2.jpg",
            "library_capsule":"b/p.jpg", "library_capsule_2x":"b/p2.jpg",
            "library_logo":"c/l.png", "main_capsule":"d/m.jpg",
            "main_capsule_2x":"d/m2.jpg", "header":"e/header.jpg"
        }});
        let urls = from_item(&v, 42);
        assert_eq!(urls.parent, Some(17));
        assert_eq!(urls.urls[0][0], app_url(42, "b/p2.jpg"));
        assert_eq!(store_urls(&v, 42)[2][0], app_url(42, "c/l.png"));
        assert_eq!(card_image(&v), Some(app_url(42, "d/m2.jpg")));
        assert_eq!(
            urls.urls[1],
            ["a/h2.jpg", "a/h.jpg", "d/m2.jpg", "d/m.jpg", "e/header.jpg"]
                .map(|file| app_url(42, file))
        );
    }

    #[test]
    fn no_poster_does_not_hide_the_hero_or_add_a_logo_to_a_header() {
        let mut v =
            json!({"appid":8,"parent_appid":8,"assets":{"library_hero_2x":"hash/hero.jpg"}});
        assert_eq!(from_item(&v, 8).parent, None);
        assert!(store_urls(&v, 8)[0].is_empty());
        assert_eq!(card_image(&v), Some(app_url(8, "hash/hero.jpg")));
        v["assets"] = json!({"header_2x":"hash/header.jpg","library_logo":"hash/logo.png"});
        assert_eq!(store_urls(&v, 8)[1][0], app_url(8, "hash/header.jpg"));
        assert!(store_urls(&v, 8)[2].is_empty());
    }

    #[test]
    fn missing_store_hero_can_use_only_safe_versioned_client_files() {
        let assets = json!({"library_hero":{
            "image2x":{"russian":"../bad.jpg","english":"a/hero_2x.jpg"},
            "image":{"russian":"a/hero_ru.jpg","english":"https://other.invalid/img.jpg"}
        }});
        assert_eq!(
            client_urls(&assets, 12, 1),
            [app_url(12, "a/hero_2x.jpg"), app_url(12, "a/hero_ru.jpg")]
        );
        assert!(client_urls(&assets, 12, 2).is_empty());
    }

    #[test]
    fn client_logo_keeps_valid_versioned_paths_on_metadata_failure() {
        let saved = || {
            Some(json!({"data":{"42":{"common":{"library_assets_full":{
                "library_logo":{"image2x":{"english":"version/logo_2x.png"},
                                "image":{"russian":"../bad.png"}}
            }}}}}))
        };
        for reply in [None, Some(json!({"status":"error"}))] {
            assert_eq!(
                client_art_or_cached(42, 2, reply, saved),
                [app_url(42, "version/logo_2x.png")]
            );
        }
        assert!(client_art_or_cached(44, 2, None, saved).is_empty());
        assert!(client_art_or_cached(42, 2, None, || None).is_empty());
    }

    #[test]
    fn broken_cached_art_is_replaced_once_and_failed_downloads_are_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.img");
        let check = |path: &Path, _: Option<&[u8]>| (fs::read(path).ok()? == b"ok").then_some(1);
        fs::write(&path, b"broken").unwrap();
        assert_eq!(
            super::super::cached_picture(&path, 77, check, || None),
            None
        );
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        assert_eq!(
            super::super::cached_picture(&path, 77, check, || Some((b"ok".to_vec(), 1))),
            Some(1)
        );
        assert_eq!(
            super::super::cached_picture(&path, 77, check, || panic!("duplicate download")),
            Some(1)
        );
    }

    #[test]
    fn epic_falls_back_to_real_landscape_before_a_thumbnail() {
        let v = json!({"keyImages":[
            {"type":"OfferImageWide", "url":"https://cdn1.epicgames.com.invalid/forged.jpg"},
            {"type":"Thumbnail", "url":"https://cdn1.epicgames.com/t.jpg"},
            {"type":"DieselStoreFrontWide", "url":"https://cdn2.unrealengine.com/w.jpg"},
            {"type":"DieselGameBoxTall", "url":"https://cdn1.epicgames.com/p.jpg"}
        ]});
        assert_eq!(
            super::super::epic_wide(&v).next(),
            Some("https://cdn2.unrealengine.com/w.jpg")
        );
        assert_eq!(
            super::super::epic_poster(&v),
            Some("https://cdn1.epicgames.com/p.jpg")
        );
    }
}
